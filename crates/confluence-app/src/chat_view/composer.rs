//! What a message is written with: a field in one piece with its buttons, and
//! over it the message that is answered or changed.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::model::{EnterSends, Message};

use crate::bubbles::{self, QuoteColor};
use crate::i18n::tr;

/// How high the field gets before it scrolls: six lines, and part of the next
/// one.
const FIELD_HEIGHT: i32 = 160;
/// Height of a row of the composer.
pub const ROW: i32 = 44;
/// Room between the edge of the field and its text.
const EDGE: i32 = 12;
/// In a narrower window the button that attaches gives its room to the text.
const ROOM_FOR_ATTACH: i32 = 380;

/// For how many frames the field is looked after once its text is another.
const FRAMES: u32 = 3;

/// Whether Enter sends what is written. If not, it begins a new line.
pub fn enter_sends(choice: EnterSends, wide: bool, held: gdk::ModifierType) -> bool {
    if held.contains(gdk::ModifierType::CONTROL_MASK) {
        return true;
    }
    if held.contains(gdk::ModifierType::SHIFT_MASK) {
        return false;
    }
    match choice {
        EnterSends::Auto => wide,
        EnterSends::On => true,
        EnterSends::Off => false,
    }
}

/// Whether a key that goes up goes on to the last message: only from a field
/// with nothing in it, not even a space.
pub fn edits_last(held: gdk::ModifierType, written: &str) -> bool {
    use gdk::ModifierType as M;
    written.is_empty() && !held.intersects(M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK)
}

/// Whether there is room for the button that attaches, in a window this wide.
pub fn shows_attach(written: bool, width: i32) -> bool {
    !written || width >= ROOM_FOR_ATTACH
}

/// A button inside the field.
pub fn side(button: &impl IsA<gtk::Widget>) {
    button.set_valign(gtk::Align::End);
    for class in ["flat", "circular", "side"] {
        button.add_css_class(class);
    }
}

/// The message that is answered or changed, over what is written.
pub struct ReplyBar {
    pub root: gtk::Box,
    pub close: gtk::Button,
    picture: adw::Bin,
    name: gtk::Label,
    text: gtk::Label,
    color: QuoteColor,
}

impl ReplyBar {
    pub fn new() -> ReplyBar {
        let line = |class: &str| {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.add_css_class(class);
            label
        };
        let (name, text) = (line("caption-heading"), line("caption"));
        let words = gtk::Box::new(gtk::Orientation::Vertical, 0);
        words.set_valign(gtk::Align::Center);
        words.append(&name);
        words.append(&text);
        let picture = adw::Bin::new();
        picture.set_visible(false);
        let about = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        about.add_css_class("about");
        about.set_hexpand(true);
        about.set_valign(gtk::Align::Center);
        about.append(&picture);
        about.append(&words);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some(tr("Cancel")));
        close.set_valign(gtk::Align::Center);
        close.add_css_class("flat");
        close.add_css_class("circular");
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        root.add_css_class("reply-bar");
        root.append(&about);
        root.append(&close);
        root.set_visible(false);
        let color = QuoteColor::new(&about, &name);
        ReplyBar { root, close, picture, name, text, color }
    }

    /// `title` is what is done with the message, and `sender` what messages call
    /// who wrote it, unless that is the user.
    pub fn show(&self, title: &str, m: &Message, sender: Option<&str>) {
        self.name.set_text(title);
        self.text.set_text(&bubbles::one_line(&bubbles::summary(m)));
        self.color.is_of(sender);
        let picture = bubbles::small_picture_of(m);
        self.picture.set_visible(picture.is_some());
        self.picture.set_child(picture.as_ref());
        self.root.set_visible(true);
    }

    pub fn hide(&self) {
        self.root.set_visible(false);
    }

    pub fn is_shown(&self) -> bool {
        self.root.is_visible()
    }
}

/// Has the text begin at the top again once the field is as high as it needs. A
/// line more is scrolled to while there is no room for it yet, and the text does
/// not notice the room that it gets then.
fn settles(entry: &gtk::TextView) {
    let waits = Rc::new(Cell::new(0));
    let look = {
        let entry = entry.downgrade();
        move || {
            if waits.replace(FRAMES) > 0 {
                return;
            }
            let Some(entry) = entry.upgrade() else { return };
            let waits = waits.clone();
            entry.add_tick_callback(move |entry, _| {
                if let Some(at) = entry.vadjustment() {
                    let height = f64::from(entry.height());
                    if at.page_size() < height {
                        at.set_page_size(height);
                    }
                    let last = (at.upper() - height).max(0.0);
                    let buffer = entry.buffer();
                    // The room under the last line is seen with it.
                    if last == 0.0 || buffer.iter_at_mark(&buffer.get_insert()).is_end() {
                        at.set_value(last);
                    }
                }
                waits.set(waits.get() - 1);
                if waits.get() > 0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
    };
    entry.buffer().connect_changed({
        let look = look.clone();
        move |_| look()
    });
    if let Some(at) = entry.vadjustment() {
        at.connect_changed(move |_| look());
    }
}

/// The field, and what holds it.
pub fn field() -> (gtk::Overlay, gtk::TextView) {
    let entry = gtk::TextView::new();
    entry.set_wrap_mode(gtk::WrapMode::WordChar);
    entry.set_accepts_tab(false);
    entry.set_top_margin(EDGE);
    entry.set_bottom_margin(EDGE);
    entry.set_left_margin(4);
    entry.set_right_margin(EDGE);
    entry.update_property(&[gtk::accessible::Property::Label(tr("Message"))]);
    let scroll = gtk::ScrolledWindow::new();
    // A bar at its side would need more than a line of height.
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
    scroll.set_propagate_natural_height(true);
    scroll.set_min_content_height(ROW);
    scroll.set_max_content_height(FIELD_HEIGHT);
    scroll.set_child(Some(&entry));
    scroll.add_css_class("composer-entry");
    settles(&entry);

    let hint = gtk::Label::new(Some(tr("Message")));
    hint.add_css_class("dim-label");
    hint.set_can_target(false);
    hint.set_ellipsize(pango::EllipsizeMode::End);
    hint.set_halign(gtk::Align::Start);
    hint.set_valign(gtk::Align::Start);
    hint.set_margin_top(EDGE);
    hint.set_margin_start(4);
    // Nothing is written while the buffer is empty, unless a keyboard still
    // holds back what it makes of the letters.
    let shows = {
        let hint = hint.downgrade();
        move |entry: &gtk::TextView, composing: bool| {
            if let Some(hint) = hint.upgrade() {
                hint.set_visible(entry.buffer().char_count() == 0 && !composing);
            }
        }
    };
    let (weak, show) = (entry.downgrade(), shows.clone());
    entry.buffer().connect_changed(move |_| {
        if let Some(entry) = weak.upgrade() {
            show(&entry, false);
        }
    });
    entry.connect_preedit_changed(move |entry, composing| shows(entry, !composing.is_empty()));

    let over = gtk::Overlay::new();
    over.set_child(Some(&scroll));
    over.add_overlay(&hint);
    over.set_hexpand(true);
    (over, entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_up_leads_to_the_last_message_from_an_empty_field() {
        let none = gdk::ModifierType::empty();
        assert!(edits_last(none, "") && edits_last(gdk::ModifierType::LOCK_MASK, ""));
        // In a text it goes a line up, and with another key it is a shortcut.
        assert!(!edits_last(none, "a") && !edits_last(none, " ") && !edits_last(none, "\n"));
        assert!(!edits_last(gdk::ModifierType::ALT_MASK, "") && !edits_last(gdk::ModifierType::SHIFT_MASK, ""));
    }

    #[test]
    fn enter_does_what_was_chosen() {
        let none = gdk::ModifierType::empty();
        let (ctrl, shift) = (gdk::ModifierType::CONTROL_MASK, gdk::ModifierType::SHIFT_MASK);
        for (choice, wide, sends) in [
            (EnterSends::Auto, true, true),
            // A phone has no other way to a second line.
            (EnterSends::Auto, false, false),
            (EnterSends::On, true, true),
            (EnterSends::On, false, true),
            (EnterSends::Off, true, false),
            (EnterSends::Off, false, false),
        ] {
            assert_eq!(enter_sends(choice, wide, none), sends, "{choice:?}, wide {wide}");
            // Whatever was chosen, there is a key for each.
            assert!(enter_sends(choice, wide, ctrl), "{choice:?}, wide {wide}");
            assert!(!enter_sends(choice, wide, shift), "{choice:?}, wide {wide}");
        }
        // What else is held changes nothing.
        assert!(enter_sends(EnterSends::Auto, true, gdk::ModifierType::LOCK_MASK));
        assert!(!enter_sends(EnterSends::Auto, false, gdk::ModifierType::LOCK_MASK));
    }

    #[test]
    fn the_text_gets_the_room_of_the_button_that_attaches() {
        assert!(shows_attach(false, 360) && shows_attach(true, 380) && shows_attach(true, 700));
        assert!(!shows_attach(true, 379));
    }
}
