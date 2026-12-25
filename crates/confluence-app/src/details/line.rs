//! A text on the page about a chat that can be changed where it stands.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib, pango};

use crate::i18n::tr;
use crate::motion;

const PENCIL: &str = "document-edit-symbolic";

/// What it is written in.
enum Field {
    /// One line.
    Name(gtk::Entry),
    /// Several.
    Text(gtk::TextView),
}

impl Field {
    fn widget(&self) -> &gtk::Widget {
        match self {
            Field::Name(entry) => entry.upcast_ref(),
            Field::Text(view) => view.upcast_ref(),
        }
    }

    fn text(&self) -> String {
        match self {
            Field::Name(entry) => entry.text().trim().to_string(),
            Field::Text(view) => {
                let buffer = view.buffer();
                buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).trim().to_string()
            }
        }
    }

    fn fill(&self, text: &str) {
        match self {
            Field::Name(entry) => entry.set_text(text),
            Field::Text(view) => view.buffer().set_text(text),
        }
    }
}

/// What is asked for when a text was written that takes the place of the one
/// there was. Nothing when it says the same, and a name is never empty.
fn change(before: &str, written: &str, may_be_empty: bool) -> Option<String> {
    let written = written.trim();
    (written != before.trim() && (may_be_empty || !written.is_empty())).then(|| written.to_string())
}

type Save = Box<dyn Fn(String)>;

pub struct Line {
    pub root: gtk::Stack,
    text: gtk::Label,
    beside: adw::Bin,
    pencil: gtk::Button,
    field: Field,
    value: RefCell<String>,
    may: Cell<bool>,
    busy: Cell<bool>,
    save: RefCell<Option<Save>>,
    me: Weak<Line>,
}

impl Line {
    /// The name of a chat, in the middle of the page. `change` says what the
    /// pencil is for.
    pub fn name(change: &str) -> Rc<Line> {
        let text = gtk::Label::new(None);
        text.add_css_class("title-2");
        text.set_justify(gtk::Justification::Center);
        let entry = gtk::Entry::new();
        let line = Line::new(text, Field::Name(entry.clone()), entry.upcast_ref(), change);
        line.root.set_halign(gtk::Align::Fill);
        let weak = line.me.clone();
        entry.connect_activate(move |_| {
            if let Some(line) = weak.upgrade() {
                line.accept();
            }
        });
        line
    }

    /// A text that can go on in more lines, and be marked to be copied.
    pub fn text(change: &str) -> Rc<Line> {
        let text = gtk::Label::new(None);
        text.set_xalign(0.0);
        text.set_hexpand(true);
        text.set_selectable(true);
        let view = gtk::TextView::new();
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_accepts_tab(false);
        view.set_top_margin(8);
        view.set_bottom_margin(8);
        view.set_left_margin(8);
        view.set_right_margin(8);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_min_content_height(72);
        scroll.set_max_content_height(180);
        scroll.set_child(Some(&view));
        scroll.add_css_class("card");
        scroll.set_overflow(gtk::Overflow::Hidden);
        Line::new(text, Field::Text(view), scroll.upcast_ref(), change)
    }

    fn new(text: gtk::Label, field: Field, around: &gtk::Widget, change: &str) -> Rc<Line> {
        text.set_wrap(true);
        text.set_wrap_mode(pango::WrapMode::WordChar);
        let pencil = gtk::Button::from_icon_name(PENCIL);
        pencil.set_tooltip_text(Some(change));
        for class in ["flat", "circular", "pencil"] {
            pencil.add_css_class(class);
        }
        let beside = adw::Bin::new();
        beside.set_valign(gtk::Align::Center);
        let shown = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        shown.set_halign(if text.is_selectable() { gtk::Align::Fill } else { gtk::Align::Center });
        shown.append(&text);
        shown.append(&beside);

        let cancel = gtk::Button::with_label(tr("Cancel"));
        let accept = gtk::Button::with_label(tr("Accept"));
        accept.add_css_class("suggested-action");
        let answers = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        answers.set_halign(gtk::Align::End);
        answers.append(&cancel);
        answers.append(&accept);
        let written = gtk::Box::new(gtk::Orientation::Vertical, 8);
        written.add_css_class("changing");
        written.append(around);
        written.append(&answers);

        let root = gtk::Stack::new();
        root.set_vhomogeneous(false);
        root.set_hhomogeneous(false);
        root.set_hexpand(true);
        root.add_named(&shown, Some("shown"));
        root.add_named(&written, Some("written"));

        let line = Rc::new_cyclic(|me| Line {
            root,
            text,
            beside,
            pencil,
            field,
            value: RefCell::default(),
            may: Cell::new(false),
            busy: Cell::new(false),
            save: RefCell::default(),
            me: me.clone(),
        });
        let weak = line.me.clone();
        line.pencil.connect_clicked(move |_| {
            if let Some(line) = weak.upgrade() {
                line.write();
            }
        });
        let weak = line.me.clone();
        cancel.connect_clicked(move |_| {
            if let Some(line) = weak.upgrade() {
                line.leave();
            }
        });
        let weak = line.me.clone();
        accept.connect_clicked(move |_| {
            if let Some(line) = weak.upgrade() {
                line.accept();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = line.me.clone();
        // It would close all of the page otherwise.
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(line) if key == gdk::Key::Escape => {
                line.leave();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        line.field.widget().add_controller(keys);
        line
    }

    /// `save` is told of a text that was written. Whoever that is says how it
    /// ends with `settle`.
    pub fn on_save(&self, save: impl Fn(String) + 'static) {
        *self.save.borrow_mut() = Some(Box::new(save));
    }

    /// Shows what the service says. While something else is asked for, that
    /// stays.
    pub fn show(&self, value: &str) {
        *self.value.borrow_mut() = value.to_string();
        if !self.busy.get() {
            self.text.set_text(value);
        }
    }

    /// Whether the user may change it.
    pub fn offer(&self, may: bool) {
        self.may.set(may);
        self.dress();
        if !may && self.is_open() {
            self.leave();
        }
    }

    fn dress(&self) {
        let there = self.may.get() || self.busy.get();
        if self.beside.child().is_some() != there {
            self.beside.set_child(there.then_some(&self.pencil));
        }
    }

    /// While the service is asked, something turns in the pencil. That stays, as
    /// it has the focus.
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        if busy {
            // A new one each time: a spinner that was out of sight for a while
            // does not draw anything any more.
            self.pencil.set_child(Some(&motion::busy(16)));
        } else {
            self.pencil.set_icon_name(PENCIL);
        }
        self.dress();
    }

    fn is_open(&self) -> bool {
        self.root.visible_child_name().as_deref() == Some("written")
    }

    fn write(&self) {
        if self.busy.get() {
            return;
        }
        self.field.fill(&self.value.borrow());
        self.root.set_visible_child_name("written");
        self.field.widget().grab_focus();
    }

    /// Goes back to the text as it is.
    fn leave(&self) {
        self.root.set_visible_child_name("shown");
        self.pencil.grab_focus();
    }

    fn accept(&self) {
        let wanted = change(&self.value.borrow(), &self.field.text(), matches!(self.field, Field::Text(_)));
        self.leave();
        let Some(wanted) = wanted else { return };
        self.set_busy(true);
        self.text.set_text(&wanted);
        if let Some(save) = self.save.borrow().as_ref() {
            save(wanted);
        }
    }

    /// The service answered: this is the text from now on, or without one the
    /// one there was stays.
    pub fn settle(&self, now: Option<String>) {
        self.set_busy(false);
        if let Some(now) = now {
            *self.value.borrow_mut() = now;
        }
        self.text.set_text(&self.value.borrow());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_text_is_asked_for() {
        assert_eq!(change("Family", "The family", false).as_deref(), Some("The family"));
        assert_eq!(change("Family", "  The family \n", false).as_deref(), Some("The family"));
        assert_eq!(change("Family", " Family ", false), None);
        // A group has a name, and may have no topic.
        assert_eq!(change("Family", "  ", false), None);
        assert_eq!(change("Dinners", "", true).as_deref(), Some(""));
        assert_eq!(change("", " ", true), None);
    }
}
