//! The Settings dialog: an index, and beside it or over it the page that is
//! open. Everything applies at once. The controls show what the service has
//! and send it only what the user changes, one setting at a time.

mod accounts;
mod keeper;
mod media;
mod pages;
mod rows;
mod storage;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::{Event, Reply, Request, feature};
use confluence_core::model::{Account, ServiceStatus, Settings, StorageUsage};
use gtk::{glib, pango};
use serde_json::Value;

use crate::appearance::Theme;
use crate::cameras::{self, Camera};
use crate::client::Client;
use crate::i18n::tr;
use crate::sticker_sync::SyncRow;
use crate::toasts::{self, Toast};
use crate::window::MainWindow;
use crate::{motion, network};
use keeper::Keeper;
use rows::{Facts, Line, Row, Sheet};

pub use accounts::ask_recovery_key;
pub use rows::Page;

/// Below this width the index and the page take turns.
const NARROW: f64 = 600.0;

/// What there is to show, for every control to take its part.
pub struct View {
    settings: Settings,
    values: Value,
    status: ServiceStatus,
    usage: Option<Rc<StorageUsage>>,
    accounts: Vec<Account>,
    lines: Vec<Line>,
}

impl View {
    fn line(&self, row: &Row) -> Option<&Line> {
        self.lines.iter().find(|line| line.row == *row)
    }

    fn is_on(&self, row: &Row) -> bool {
        row.value(&self.values).as_bool().unwrap_or_default()
    }

    fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }
}

type Control = Rc<dyn Fn(&View)>;
/// The choices of a list: what each sets, and what it says.
type Choices = Vec<(Value, String)>;

/// A line of the index.
struct Entry {
    page: Page,
    row: gtk::ListBoxRow,
    summary: gtk::Label,
}

pub struct Dialog {
    dialog: adw::Dialog,
    split: adw::NavigationSplitView,
    index: gtk::ListBox,
    entries: RefCell<Vec<Entry>>,
    /// The side of the page: it goes on to one of an account.
    beside: adw::NavigationPage,
    nav: adw::NavigationView,
    page: Cell<Page>,
    /// What the page was built for.
    built: RefCell<Option<Sheet>>,
    /// What shows the settings on the page, and on the one it went on to.
    controls: RefCell<Vec<Control>>,
    further: RefCell<Vec<Control>>,
    /// The account whose page is open.
    account: RefCell<Option<String>>,
    /// Set while the program itself moves the controls.
    filling: Cell<bool>,
    keeper: Rc<Keeper>,
    accounts: RefCell<Vec<Account>>,
    usage: RefCell<Option<Rc<StorageUsage>>>,
    /// Whether the usage was asked for, and whether it changed since.
    asking: Cell<bool>,
    stale: Cell<bool>,
    /// The cameras there were when the page about them was opened.
    cameras: Rc<RefCell<Option<Vec<Camera>>>>,
    sync: RefCell<Option<Rc<SyncRow>>>,
    /// Restarts a service of an older version, on the page about it.
    restart: RefCell<Option<gtk::Button>>,
    client: Client,
    theme: Rc<Theme>,
    toast: Toast,
    window: Weak<MainWindow>,
    every_row: bool,
    me: Weak<Dialog>,
}

/// What an index line says under its name, for the pages that sum up.
fn summary(page: Page, facts: &Facts) -> Option<String> {
    let settings = facts.settings?;
    match page {
        Page::Notifications if !settings.notifications.enabled => Some(tr("Off").to_string()),
        Page::Notifications if !settings.service.background => Some(tr("Only while the window is open").to_string()),
        Page::Notifications => Some(tr("On").to_string()),
        Page::Media => Some(media::summary(settings)),
        Page::Storage => facts.usage.map(storage::taken),
        Page::Accounts => Some(accounts::summary(facts.accounts)),
        _ => None,
    }
}

/// A page with a header of its own.
fn framed(title: &str, content: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(content));
    adw::NavigationPage::new(&view, title)
}

impl Dialog {
    /// Opens the dialog over the window: on its index, or at a page. `known`
    /// are the settings the service told last.
    pub fn open(
        window: &Rc<MainWindow>,
        client: Client,
        theme: Rc<Theme>,
        accounts: &[Account],
        known: Option<(Settings, ServiceStatus)>,
        behind: Toast,
        page: Option<Page>,
    ) -> Rc<Dialog> {
        let index = gtk::ListBox::new();
        index.add_css_class("navigation-sidebar");
        let list = gtk::ScrolledWindow::new();
        list.set_hscrollbar_policy(gtk::PolicyType::Never);
        list.set_child(Some(&index));
        let nav = adw::NavigationView::new();
        let beside = adw::NavigationPage::new(&nav, tr("Settings"));
        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&framed(tr("Settings"), &list)));
        split.set_content(Some(&beside));
        split.set_min_sidebar_width(240.0);
        split.set_max_sidebar_width(270.0);
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&split));
        let dialog = adw::Dialog::new();
        dialog.set_title(tr("Settings"));
        dialog.set_content_width(820);
        dialog.set_content_height(640);
        dialog.set_size_request(300, 300);
        dialog.set_child(Some(&overlay));
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            NARROW,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        dialog.add_breakpoint(narrow);
        let toast = toasts::over(&overlay, toasts::USUAL, behind);

        let this = Rc::new_cyclic(|me: &Weak<Dialog>| {
            let weak = me.clone();
            let keeper = Keeper::new(client.clone(), toast.clone(), move || {
                if let Some(this) = weak.upgrade() {
                    this.refresh();
                }
            });
            Dialog {
                dialog,
                split,
                index,
                entries: RefCell::default(),
                beside,
                nav,
                page: Cell::new(Page::General),
                built: RefCell::default(),
                controls: RefCell::default(),
                further: RefCell::default(),
                account: RefCell::default(),
                filling: Cell::new(false),
                keeper,
                accounts: RefCell::new(accounts.to_vec()),
                usage: RefCell::default(),
                asking: Cell::new(false),
                stale: Cell::new(false),
                cameras: Rc::default(),
                sync: RefCell::default(),
                restart: RefCell::default(),
                client,
                theme,
                toast,
                window: Rc::downgrade(window),
                every_row: std::env::var_os("CONFLUENCE_SHOW_ALL_ROWS").is_some_and(|v| v == "1"),
                me: me.clone(),
            }
        });
        let weak = this.me.clone();
        this.index.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let page = this.entries.borrow().iter().find(|entry| entry.row == *row).map(|entry| entry.page);
            this.go(page);
        });
        let weak = this.me.clone();
        this.split.connect_collapsed_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.mark();
            }
        });
        let weak = this.me.clone();
        this.nav.connect_popped(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.further.take();
                this.account.take();
                this.keep_focus();
            }
        });
        if let Some((settings, status)) = known {
            this.keeper.told(&settings, status);
        }
        this.go(page);
        this.ask();
        this.dialog.present(Some(&window.window));
        this
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.dialog.connect_closed(move |_| f());
    }

    /// Shows a page, or the index with the first one beside it.
    pub fn go(&self, page: Option<Page>) {
        self.turn_to(page.unwrap_or(Page::General));
        self.split.set_show_content(page.is_some());
        self.keep_focus();
        // Files may have come since.
        if page == Some(Page::Storage) {
            self.ask_usage();
        }
    }

    /// Has the keys go to the dialog. What had the focus may be a row or a page
    /// that is gone, and then not even Escape would come here.
    fn keep_focus(&self) {
        let weak = self.me.clone();
        glib::idle_add_local_once(move || {
            let Some((this, window)) = weak.upgrade().and_then(|this| this.window.upgrade().map(|window| (this, window))) else { return };
            let on_top = window.window.visible_dialog().is_some_and(|top| top == this.dialog);
            let inside = GtkWindowExt::focus(&window.window).is_some_and(|focus| focus.is_ancestor(&this.dialog));
            if on_top && !inside {
                this.split.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }

    /// The connection to the service came up or went down, or the lists of
    /// a new one are in.
    pub fn service_changed(&self, accounts: &[Account]) {
        *self.accounts.borrow_mut() = accounts.to_vec();
        self.refresh();
        self.ask();
    }

    pub fn set_accounts(&self, accounts: &[Account]) {
        *self.accounts.borrow_mut() = accounts.to_vec();
        if let Some(sync) = self.sync.borrow().as_ref() {
            sync.set_accounts(accounts);
        }
        self.refresh();
    }

    /// A conversation has another name, or its files are to stay.
    pub fn chats_changed(&self) {
        if self.page.get() == Page::Storage {
            self.refresh();
        }
    }

    /// Every event of the service comes by here.
    pub fn on_event(&self, event: &Event) {
        match event {
            Event::Settings { settings, status } => self.keeper.told(settings, status.clone()),
            Event::MediaRemoved { .. } => self.ask_usage(),
            Event::StickerSync { status } => {
                if let Some(sync) = self.sync.borrow().as_ref() {
                    sync.show(status.clone());
                }
            }
            Event::Call { .. } => self.ask_calls(),
            _ => {}
        }
    }

    /// Asks the service for what the pages show.
    fn ask(&self) {
        self.keeper.ask();
        self.ask_usage();
        if let Some(sync) = self.sync.borrow().as_ref() {
            sync.ask();
        }
    }

    /// Asks for what the files take. Once more when something changes until
    /// the answer is here.
    fn ask_usage(&self) {
        if !self.client.has(feature::STORAGE) {
            return;
        }
        if self.asking.replace(true) {
            self.stale.set(true);
            return;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::StorageUsage).await;
            let Some(this) = weak.upgrade() else { return };
            this.asking.set(false);
            match reply {
                Ok(Reply::Storage { usage, .. }) => this.usage_is(usage),
                Ok(_) => {}
                Err(e) => log::warn!("[ui] asking what the files take: {e:#}"),
            }
            if this.stale.replace(false) {
                this.ask_usage();
            }
        });
    }

    fn usage_is(&self, usage: StorageUsage) {
        *self.usage.borrow_mut() = Some(Rc::new(usage));
        self.refresh();
    }

    /// Finds out which cameras there are. None of them is opened.
    fn look_for_cameras(&self) {
        let weak = self.me.clone();
        glib::spawn_future_local(async move {
            let there = cameras::list().await;
            if let Some(this) = weak.upgrade() {
                *this.cameras.borrow_mut() = Some(there);
                this.refresh();
            }
        });
    }

    /// Whether the service can be restarted now: a call would end with it.
    fn ask_calls(&self) {
        let Some(restart) = self.restart.borrow().clone() else { return };
        let client = self.client.clone();
        glib::spawn_future_local(async move {
            let calls = client.request(Request::ListCalls).await;
            restart.set_sensitive(matches!(calls, Ok(Reply::Calls { calls }) if calls.is_empty()));
        });
    }

    /// Everything that decides which rows there are, as it is now.
    fn facts<T>(&self, settings: Option<&Settings>, f: impl FnOnce(&Facts) -> T) -> T {
        let own = if settings.is_none() { self.keeper.shown().and_then(|shown| serde_json::from_value(shown).ok()) } else { None };
        let (features, accounts, usage) = (self.client.features(), self.accounts.borrow(), self.usage.borrow().clone());
        f(&Facts {
            features: features.as_deref(),
            settings: settings.or(own.as_ref()),
            accounts: &accounts,
            usage: usage.as_deref(),
            cameras: self.cameras.borrow().as_ref().map(Vec::len),
            every_row: self.every_row,
        })
    }

    /// Shows what there is now, in the index and on the page.
    fn refresh(&self) {
        let shown = self.keeper.shown();
        let settings: Settings = shown.clone().and_then(|shown| serde_json::from_value(shown).ok()).unwrap_or_default();
        let known = shown.is_some().then_some(&settings);
        let (sheet, there, mut lines) = self.facts(known, |facts| {
            self.fill_index(facts);
            let (page, account) = (self.page.get(), self.account.borrow());
            let lines = account.as_deref().map(|id| facts.account(id)).unwrap_or_default();
            (facts.sheet(page), facts.pages().contains(&page), lines)
        });
        let same = match (&*self.built.borrow(), &sheet) {
            // The others take what comes and goes as it is.
            (Some(Sheet::Rows(built)), Sheet::Rows(lines)) if self.page.get() == Page::Notifications => {
                built.iter().map(|line| &line.row).eq(lines.iter().map(|line| &line.row))
            }
            (Some(Sheet::Rows(_)), Sheet::Rows(_)) => true,
            (built, sheet) => built.as_ref() == Some(sheet),
        };
        if !same || !there {
            return self.turn_to(self.page.get());
        }
        let Sheet::Rows(more) = sheet else { return };
        lines.extend(more);
        let view = View {
            values: shown.unwrap_or_default(),
            settings,
            status: self.keeper.status(),
            usage: self.usage.borrow().clone(),
            accounts: self.accounts.borrow().clone(),
            lines,
        };
        let controls: Vec<Control> = self.controls.borrow().iter().chain(self.further.borrow().iter()).cloned().collect();
        let before = self.filling.replace(true);
        for control in controls {
            control(&view);
        }
        self.filling.set(before);
        // Some of the rows may have left.
        self.keep_focus();
    }

    fn fill_index(&self, facts: &Facts) {
        let pages = facts.pages();
        let same = self.entries.borrow().iter().map(|entry| entry.page).eq(pages.iter().copied());
        if !same {
            self.index.remove_all();
            let entries: Vec<Entry> = pages.into_iter().map(|page| self.entry(page)).collect();
            for entry in &entries {
                self.index.append(&entry.row);
            }
            *self.entries.borrow_mut() = entries;
            self.mark();
        }
        for entry in self.entries.borrow().iter() {
            let text = summary(entry.page, facts).filter(|_| facts.sheet(entry.page) != Sheet::Older).unwrap_or_default();
            entry.summary.set_text(&text);
            entry.summary.set_visible(!text.is_empty());
        }
    }

    fn entry(&self, page: Page) -> Entry {
        let label = |lines| {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_lines(lines);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label
        };
        // What is downloaded takes some words, for each connection.
        let (name, summary) = (label(2), label(4));
        name.set_text(page.title());
        summary.add_css_class("caption");
        summary.add_css_class("dim-label");
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_valign(gtk::Align::Center);
        text.set_hexpand(true);
        text.append(&name);
        text.append(&summary);
        let further = gtk::Image::from_icon_name("go-next-symbolic");
        further.add_css_class("dim-label");
        self.split.bind_property("collapsed", &further, "visible").sync_create().build();
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.add_css_class("settings-entry");
        content.append(&gtk::Image::from_icon_name(page.icon()));
        content.append(&text);
        content.append(&further);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&content));
        Entry { page, row, summary }
    }

    /// Marks the open page in the index, when both are on screen.
    fn mark(&self) {
        let alone = self.split.is_collapsed();
        self.index.set_selection_mode(if alone { gtk::SelectionMode::None } else { gtk::SelectionMode::Single });
        let open = self.entries.borrow().iter().find(|entry| entry.page == self.page.get()).map(|entry| entry.row.clone());
        if !alone {
            self.index.select_row(open.as_ref());
        }
    }

    /// Builds a page and shows it: the first one when the index does not have
    /// it.
    fn turn_to(&self, page: Page) {
        self.controls.take();
        self.further.take();
        self.account.take();
        self.sync.take();
        self.restart.take();
        let (page, sheet) = self.facts(None, |facts| {
            let there = facts.pages();
            let page = if there.contains(&page) { page } else { there[0] };
            (page, facts.sheet(page))
        });
        self.page.set(page);
        *self.built.borrow_mut() = Some(sheet.clone());
        let content: gtk::Widget = match sheet {
            Sheet::Away => self.status_page("network-offline-symbolic", tr("Background service not reachable")).upcast(),
            Sheet::Older => return self.show_older(),
            Sheet::Waiting => {
                let busy = motion::busy(32);
                busy.set_halign(gtk::Align::Center);
                busy.set_valign(gtk::Align::Center);
                busy
            }
            Sheet::Rows(_) => match page {
                Page::General => self.general(),
                Page::Notifications => self.notifications(),
                Page::Media => self.media(),
                Page::Storage => self.storage(),
                Page::Privacy => self.privacy(),
                Page::Appearance => return self.show_page(&framed(page.title(), &self.theme.page())),
                Page::Accounts => self.accounts_page(),
            }
            .upcast(),
        };
        self.show_page(&framed(page.title(), &content));
    }

    fn show_page(&self, content: &adw::NavigationPage) {
        // The focus of the page that leaves would go on to some row of the new
        // one, which scrolls down to it.
        if let Some(window) = self.window.upgrade()
            && GtkWindowExt::focus(&window.window).is_some_and(|focus| focus.is_ancestor(&self.nav))
        {
            GtkWindowExt::set_focus(&window.window, None::<&gtk::Widget>);
        }
        self.nav.replace(std::slice::from_ref(content));
        self.beside.set_title(self.page.get().title());
        self.mark();
        self.refresh();
        self.keep_focus();
    }

    fn status_page(&self, icon: &str, title: &str) -> adw::StatusPage {
        let status = adw::StatusPage::new();
        status.set_icon_name(Some(icon));
        status.set_title(title);
        status
    }

    /// What there is instead of a page while the service is one that was
    /// running before the program was updated.
    fn show_older(&self) {
        let status = self.status_page("view-refresh-symbolic", tr("The background service is from an older version"));
        status.set_description(Some(tr("Restart it to use these settings. Messages are not lost.")));
        let restart = gtk::Button::with_label(tr("Restart the service"));
        restart.add_css_class("pill");
        restart.add_css_class("suggested-action");
        restart.set_halign(gtk::Align::Center);
        // Until it says that no call is under way.
        restart.set_sensitive(false);
        let client = self.client.clone();
        restart.connect_clicked(move |button| {
            button.set_sensitive(false);
            client.replace_daemon();
        });
        status.set_child(Some(&restart));
        *self.restart.borrow_mut() = Some(restart);
        self.show_page(&framed(self.page.get().title(), &status));
        self.ask_calls();
    }

    /// Goes on from the page to another one, which `fill` puts together.
    fn go_on(&self, title: &str, fill: impl FnOnce(&Dialog) -> gtk::Widget) {
        let before = self.controls.take();
        let content = fill(self);
        *self.further.borrow_mut() = self.controls.replace(before);
        self.nav.push(&framed(title, &content));
        self.refresh();
    }

    /// Has something shown now and whenever it changes.
    fn bind(&self, control: impl Fn(&View) + 'static) {
        self.controls.borrow_mut().push(Rc::new(control));
    }

    /// A group that is there while one of its rows is.
    fn group(&self, title: &str, rows: &[Row]) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        group.set_title(title);
        let (shown, rows) = (group.clone(), rows.to_vec());
        self.bind(move |view| shown.set_visible(rows.iter().any(|row| view.line(row).is_some())));
        group
    }

    /// Has a row come and go, and say what it waits for. `usual` is what it
    /// says otherwise.
    fn follow(&self, row: &Row, widget: &(impl IsA<gtk::Widget> + IsA<glib::Object>), usual: &str) {
        let (row, widget, usual) = (row.clone(), widget.clone().upcast::<gtk::Widget>(), usual.to_string());
        self.bind(move |view| {
            let line = view.line(&row);
            widget.set_visible(line.is_some());
            widget.set_sensitive(line.is_some_and(|line| !line.greyed));
            widget.set_property("subtitle", line.and_then(|line| line.note).unwrap_or(&usual));
        });
    }

    fn switch(&self, row: Row, title: &str, usual: &str) -> adw::SwitchRow {
        let widget = adw::SwitchRow::new();
        // An account has a name of its own, which is not markup.
        widget.set_use_markup(false);
        widget.set_title(title);
        self.follow(&row, &widget, usual);
        let (shown, of) = (widget.clone(), row.clone());
        self.bind(move |view| shown.set_active(view.is_on(&of)));
        let weak = self.me.clone();
        widget.connect_active_notify(move |widget| {
            if let Some(this) = weak.upgrade() {
                this.change(&row, widget.is_active().into());
            }
        });
        widget
    }

    /// A list to choose from. `choices` gives what there is for a value, which
    /// is always among them.
    fn choice(&self, row: Row, title: &str, choices: impl Fn(&Value) -> Choices + 'static) -> adw::ComboRow {
        let widget = adw::ComboRow::new();
        widget.set_title(title);
        self.follow(&row, &widget, "");
        let listed: Rc<RefCell<Choices>> = Rc::default();
        let (shown, of, known) = (widget.clone(), row.clone(), listed.clone());
        self.bind(move |view| {
            let value = of.value(&view.values);
            let now = choices(&value);
            if *known.borrow() != now {
                let names: Vec<&str> = now.iter().map(|(_, name)| name.as_str()).collect();
                shown.set_model(Some(&gtk::StringList::new(&names)));
                *known.borrow_mut() = now;
            }
            let at = known.borrow().iter().position(|(other, _)| *other == value);
            shown.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |at| at as u32));
        });
        let weak = self.me.clone();
        widget.connect_selected_notify(move |widget| {
            let Some(this) = weak.upgrade() else { return };
            let chosen = listed.borrow().get(widget.selected() as usize).map(|(value, _)| value.clone());
            if let Some(chosen) = chosen {
                this.change(&row, chosen);
            }
        });
        widget
    }

    /// The user moved a control. What deletes files is asked about first.
    fn change(&self, row: &Row, value: Value) {
        if self.filling.get() {
            return;
        }
        let in_force = row.value(&self.keeper.shown().unwrap_or_default());
        let Some(question) = storage::question(row, &in_force, &value) else {
            return self.keeper.change(row.path(), value);
        };
        let (weak, path) = (self.me.clone(), row.path());
        self.confirm(&question.heading, &question.body, tr("Delete"), move |sure| {
            let Some(this) = weak.upgrade() else { return };
            if sure {
                this.keeper.change(path.clone(), value.clone());
            } else {
                // The control goes back to what is in force.
                this.refresh();
            }
        });
    }

    /// Asks before something that cannot be undone. `Cancel` is what a key
    /// or a tap beside it chooses.
    fn confirm(&self, heading: &str, body: &str, yes: &str, answered: impl Fn(bool) + 'static) -> adw::AlertDialog {
        let alert = adw::AlertDialog::new(Some(heading), Some(body));
        alert.add_responses(&[("cancel", tr("Cancel")), ("yes", yes)]);
        alert.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        alert.connect_response(None, move |_, response| answered(response == "yes"));
        alert.present(Some(&self.dialog));
        // The last answer would have the focus, and with it the Return key.
        if let Some(cancel) = alert.default_widget() {
            cancel.grab_focus();
        }
        alert
    }
}

/// A row that opens something, with where it leads at its end.
fn leading(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

/// The colour of a network with its icon, for the start of a row.
fn badge(account: &Account) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(network::icon(account.protocol));
    icon.add_css_class("network-circle");
    icon.add_css_class(&network::class_of(account.protocol.as_str()));
    icon.set_valign(gtk::Align::Center);
    icon
}

#[cfg(test)]
mod tests {
    use confluence_core::model::{AccountState, Protocol, StorageClass, StorageItem};

    use super::*;
    use crate::network::tests::account;

    #[test]
    fn the_index_sums_up_what_is_set() {
        let mut settings = Settings::default();
        let mut accounts = vec![account("a", Protocol::Matrix)];
        let items = [(StorageClass::Images, 3_000_000), (StorageClass::History, 1_000_000)];
        let items = items.map(|(class, bytes)| StorageItem { class, bytes, files: 1, clearable: true }).to_vec();
        let usage = StorageUsage { items, ..Default::default() };
        let of = |page, settings: &Settings, accounts: &[Account], usage| {
            summary(page, &Facts { features: Some(&[]), settings: Some(settings), accounts, usage, cameras: None, every_row: false })
        };
        assert_eq!(of(Page::Notifications, &settings, &accounts, None).unwrap(), tr("On"));
        settings.service.background = false;
        assert_eq!(of(Page::Notifications, &settings, &accounts, None).unwrap(), tr("Only while the window is open"));
        settings.notifications.enabled = false;
        assert_eq!(of(Page::Notifications, &settings, &accounts, None).unwrap(), tr("Off"));

        assert_eq!(of(Page::Storage, &settings, &accounts, Some(&usage)).unwrap(), "4 MB");
        assert_eq!(of(Page::Storage, &settings, &accounts, None), None, "it is not known yet");

        assert_eq!(of(Page::Accounts, &settings, &accounts, None).unwrap(), tr("1 account"));
        accounts.push(Account { state: AccountState::NeedsLogin, ..account("b", Protocol::Telegram) });
        let attention = format!("{} · {}", tr("{} accounts").replace("{}", "2"), tr("1 needs attention"));
        assert_eq!(of(Page::Accounts, &settings, &accounts, None).unwrap(), attention);
        for page in [Page::General, Page::Privacy, Page::Appearance] {
            assert_eq!(of(page, &settings, &accounts, Some(&usage)), None);
        }
        // Nothing is known of an older service.
        let older = Facts { features: Some(&[]), settings: None, accounts: &accounts, usage: None, cameras: None, every_row: false };
        assert!(Page::ALL.iter().all(|page| summary(*page, &older).is_none()));
    }
}
