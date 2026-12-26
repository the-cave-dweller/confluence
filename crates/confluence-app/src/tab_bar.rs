//! The row of tabs of the chat list with the toggles beside them, and the row
//! of accounts of a tab that several share.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{glib, pango};
use confluence_core::model::Account;
use confluence_core::network::{GENERIC_ICON, display_name};

use crate::i18n::tr;
use crate::network;
use crate::tabs::{Choice, Overview};

/// How much of the neighbours is left in sight beside the tab that is
/// brought into view.
const BESIDE: f64 = 28.0;
/// How far one step of a mouse wheel takes the row.
const STEP: f64 = 60.0;

/// What the user asked for.
pub enum Pick {
    Tab(Option<String>),
    Account(Option<String>),
    Unread(bool),
    Groups(bool),
}

/// A button of the row. What it stands for is its key: a network or an
/// account, `None` for all of them.
struct Button {
    key: Option<String>,
    button: gtk::ToggleButton,
    name: gtk::Label,
    count: gtk::Label,
}

/// Buttons of which one is on, in a line that scrolls sideways.
struct Line {
    scroll: gtk::ScrolledWindow,
    /// What scrolls: the buttons, and what else there is after them.
    content: gtk::Box,
    /// Holds the buttons, and nothing else.
    line: gtk::Box,
    buttons: Rc<RefCell<Vec<Button>>>,
    /// The one that is on, to tell when another comes into view. `None` while
    /// what is chosen has no button.
    on: RefCell<Option<Option<String>>>,
}

pub struct TabBar {
    pub root: gtk::Box,
    tabs: Line,
    accounts: Line,
    divider: gtk::Separator,
    unread: gtk::ToggleButton,
    groups: gtk::ToggleButton,
    /// Set while the program shows a choice, which is not the user's.
    filling: Cell<bool>,
    picked: Box<dyn Fn(Pick)>,
    me: Weak<TabBar>,
}

/// A button that shows `name`, for `count` after it, and `icon` before it.
fn button(icon: Option<&str>) -> (gtk::ToggleButton, gtk::Label, gtk::Label) {
    // What is seen is smaller than what a finger has to hit.
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    face.add_css_class("face");
    face.set_valign(gtk::Align::Center);
    if let Some(icon) = icon {
        face.append(&gtk::Image::from_icon_name(icon));
    }
    let name = gtk::Label::new(None);
    name.set_ellipsize(pango::EllipsizeMode::End);
    name.set_width_chars(1);
    name.set_max_width_chars(24);
    let count = gtk::Label::new(None);
    count.add_css_class("unread-badge");
    count.set_valign(gtk::Align::Center);
    count.set_visible(false);
    face.append(&name);
    face.append(&count);
    let button = gtk::ToggleButton::new();
    button.set_child(Some(&face));
    button.add_css_class("flat");
    (button, name, count)
}

impl Line {
    fn new() -> Line {
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.append(&line);
        let view = gtk::Viewport::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        // The names are whole, and what does not fit is scrolled to.
        view.set_hscroll_policy(gtk::ScrollablePolicy::Natural);
        view.set_child(Some(&content));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        scroll.set_hexpand(true);
        scroll.set_child(Some(&view));
        // A mouse has one wheel, and this only goes sideways.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let adjustment = scroll.hadjustment();
        wheel.connect_scroll(move |wheel, _, dy| {
            if dy == 0.0 || adjustment.upper() <= adjustment.page_size() {
                return glib::Propagation::Proceed;
            }
            let step = if wheel.unit() == gtk::gdk::ScrollUnit::Wheel { STEP } else { 1.0 };
            adjustment.set_value(adjustment.value() + dy * step);
            glib::Propagation::Stop
        });
        scroll.add_controller(wheel);
        Line { scroll, content, line, buttons: Rc::default(), on: RefCell::new(None) }
    }

    /// Has one button for each key, in this order. The ones that are there
    /// already stay, and with them the focus and the place of the row.
    fn hold(&self, keys: &[Option<String>], make: impl Fn(&Option<String>) -> Button) {
        let mut buttons = self.buttons.borrow_mut();
        if buttons.iter().map(|b| &b.key).eq(keys) {
            return;
        }
        for button in buttons.iter() {
            self.line.remove(&button.button);
        }
        let mut old = std::mem::take(&mut *buttons);
        for key in keys {
            let at = old.iter().position(|b| b.key == *key);
            let button = at.map(|at| old.swap_remove(at)).unwrap_or_else(|| make(key));
            // One group: with one on, the others are off.
            button.button.set_group(buttons.first().map(|first: &Button| &first.button));
            self.line.append(&button.button);
            buttons.push(button);
        }
    }

    /// Turns on the button of `key`, and brings it into view when it is
    /// another than before.
    fn turn_on(&self, key: &Option<String>) {
        for button in self.buttons.borrow().iter() {
            button.button.set_active(button.key == *key);
        }
        let on = self.buttons.borrow().iter().find(|b| b.key == *key).map(|b| b.button.clone());
        // The tab of the last time is chosen before the lists are in, and its
        // button comes with them: it is another one then.
        let before = self.on.replace(on.is_some().then(|| key.clone()));
        let Some(on) = on.filter(|_| before.as_ref() != Some(key)) else { return };
        // The focus goes along, and does not stay on the one that was left.
        let focus = self.line.root().and_then(|root| root.focus());
        if focus.is_some_and(|focus| focus.is_ancestor(&self.line)) {
            on.grab_focus();
        }
        self.reveal();
    }

    /// Scrolls to the button that is on, once the row has its size.
    fn reveal(&self) {
        let (buttons, line) = (Rc::downgrade(&self.buttons), self.line.downgrade());
        let laid_out = Cell::new(false);
        self.scroll.add_tick_callback(move |scroll, _| {
            // The first turn comes before the sizes are worked out.
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            // This waits for as long as the row is hidden, and another one may
            // be on by then.
            if let (Some(buttons), Some(line)) = (buttons.upgrade(), line.upgrade())
                && let Some(on) = buttons.borrow().iter().find(|b| b.button.is_active())
                && let Some(place) = on.button.compute_bounds(&line)
            {
                let (from, to) = (f64::from(place.x()), f64::from(place.x() + place.width()));
                let row = scroll.hadjustment();
                // The focus has the toolkit scroll here too, slowly and only as
                // far as the edge: to set the value ends that, `clamp_page` does not.
                row.set_value(row.value().max(to + BESIDE - row.page_size()).min(from - BESIDE));
            }
            glib::ControlFlow::Break
        });
    }
}

impl TabBar {
    pub fn new(picked: impl Fn(Pick) + 'static) -> Rc<TabBar> {
        let (tabs, accounts) = (Line::new(), Line::new());
        // The toggles go after the tabs, and scroll with them.
        let divider = gtk::Separator::new(gtk::Orientation::Vertical);
        let toggle = |text: &'static str| {
            let (button, name, _) = button(None);
            name.set_text(tr(text));
            button
        };
        let (unread, groups) = (toggle("Unread"), toggle("Groups"));
        tabs.content.append(&divider);
        tabs.content.append(&unread);
        tabs.content.append(&groups);
        accounts.scroll.add_css_class("accounts");
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("network-tabs");
        root.append(&tabs.scroll);
        root.append(&accounts.scroll);
        // Until there is something to choose from.
        root.set_visible(false);

        let this = Rc::new_cyclic(|me| TabBar {
            root,
            tabs,
            accounts,
            divider,
            unread,
            groups,
            filling: Cell::new(false),
            picked: Box::new(picked),
            me: me.clone(),
        });
        for (button, pick) in [(&this.unread, Pick::Unread as fn(bool) -> Pick), (&this.groups, Pick::Groups)] {
            let weak = this.me.clone();
            button.connect_toggled(move |button| {
                if let Some(this) = weak.upgrade() {
                    this.pick(pick(button.is_active()));
                }
            });
        }
        this
    }

    fn pick(&self, pick: Pick) {
        if !self.filling.get() {
            (self.picked)(pick);
        }
    }

    fn choice_button(&self, key: &Option<String>, icon: Option<&str>, pick: fn(Option<String>) -> Pick) -> Button {
        let (button, name, count) = button(icon);
        let (weak, of) = (self.me.clone(), key.clone());
        button.connect_toggled(move |button| {
            if let Some(this) = weak.upgrade()
                && button.is_active()
            {
                this.pick(pick(of.clone()));
            }
        });
        Button { key: key.clone(), button, name, count }
    }

    /// Shows what there is to choose from, and what is chosen.
    pub fn show(&self, overview: &Overview, choice: &Choice, accounts: &[Account]) {
        self.filling.set(true);
        let has_tabs = overview.has_tabs();
        self.tabs.line.set_visible(has_tabs);
        self.divider.set_visible(has_tabs);
        self.unread.set_active(choice.unread);
        self.groups.set_active(choice.groups);

        let mut keys = vec![None];
        keys.extend(overview.tabs.iter().map(|tab| Some(tab.network.clone())));
        self.tabs.hold(&keys, |key| {
            let icon = key.as_deref().map_or(GENERIC_ICON, network::icon_of);
            let button = self.choice_button(key, Some(icon), Pick::Tab);
            button.name.set_text(&key.as_deref().map_or_else(|| tr("All").to_string(), display_name));
            button
        });
        let counts = std::iter::once(overview.unread).chain(overview.tabs.iter().map(|tab| tab.unread));
        for (button, unread) in self.tabs.buttons.borrow().iter().zip(counts) {
            button.count.set_text(&if unread > 99 { "99+".to_string() } else { unread.to_string() });
            button.count.set_visible(unread > 0);
        }
        self.tabs.turn_on(&choice.tab);

        let sharing = overview.sharing(choice.tab.as_deref());
        self.accounts.scroll.set_visible(!sharing.is_empty());
        let keys: Vec<Option<String>> = std::iter::once(None).chain(sharing.iter().cloned().map(Some)).collect();
        self.accounts.hold(&keys, |key| self.choice_button(key, None, Pick::Account));
        for button in self.accounts.buttons.borrow().iter() {
            let account = button.key.as_ref().and_then(|id| accounts.iter().find(|a| a.id == *id));
            button.name.set_text(&account.map_or_else(|| tr("All").to_string(), |a| network::short_label(a, accounts)));
        }
        self.accounts.turn_on(&choice.account);
        self.filling.set(false);
    }

    /// The row changed its place or its width.
    pub fn moved(&self) {
        self.tabs.reveal();
    }
}
