//! Toasts, each on the surface it is about. A dialog and the conversation
//! have an overlay of their own: one of the window's would come up behind the
//! dialog, or over the field being written in.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::fit::Snug;
use crate::i18n::tr;

/// Tells the user something in passing.
pub type Toast = Rc<dyn Fn(String)>;

/// Tells the user of something that the second argument does something about.
type Offer = Rc<dyn Fn(String, Box<dyn Fn()>)>;

/// That takes back what is told.
pub type Undoable = Offer;

/// That tries once more what failed.
pub type Repeatable = Offer;

/// How long one stays, in seconds.
pub const USUAL: u32 = 5;
/// For what the user already knows and only wants confirmed.
pub const BRIEF: u32 = 2;
/// Lines a text has at most.
const LINES: i32 = 4;

/// A toast that shows `text` as it is. Much of what toasts tell comes from
/// the daemon and the networks, where `&` and `<` are ordinary characters
/// and not markup.
fn plain(text: &str, seconds: u32) -> adw::Toast {
    let toast = adw::Toast::new(text);
    toast.set_use_markup(false);
    toast.set_timeout(seconds);
    // A phone has no room for most of them in one line, where the toast would
    // cut them off.
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
    label.set_lines(LINES);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label.add_css_class("heading");
    // Its button takes no focus. When a dialog closes, the focus could end up
    // there, and a toast that has it never leaves.
    label.connect_map(|label| {
        let mut widget = label.clone().upcast::<gtk::Widget>();
        while let Some(above) = widget.parent() {
            if above.is::<adw::ToastOverlay>() {
                return widget.set_can_focus(false);
            }
            widget = above;
        }
    });
    // As such it would want all of it in one line as soon as it is told how
    // high the toast is, and leave no room for the buttons.
    toast.set_custom_title(Some(&Snug::new(&label)));
    toast
}

/// Shows texts on an overlay.
pub fn on(overlay: &adw::ToastOverlay, seconds: u32) -> Toast {
    // What is inside the overlay holds this: a strong reference would keep
    // a closed dialog alive.
    let overlay = overlay.downgrade();
    Rc::new(move |text| {
        if let Some(overlay) = overlay.upgrade() {
            overlay.add_toast(plain(&text, seconds));
        }
    })
}

/// Shows texts on an overlay with a button.
fn with_button(overlay: &adw::ToastOverlay, seconds: u32, label: &'static str) -> Offer {
    let overlay = overlay.downgrade();
    Rc::new(move |text, does| {
        let Some(overlay) = overlay.upgrade() else { return };
        let toast = plain(&text, seconds);
        toast.set_button_label(Some(tr(label)));
        toast.connect_button_clicked(move |_| does());
        overlay.add_toast(toast);
    })
}

/// Shows texts on an overlay with a button that takes back what they tell.
pub fn undoable(overlay: &adw::ToastOverlay, seconds: u32) -> Undoable {
    with_button(overlay, seconds, "Undo")
}

/// Shows on an overlay what failed, with a button that tries it once more.
/// While the overlay is not on screen, `beneath` shows it.
pub fn repeatable(overlay: &adw::ToastOverlay, seconds: u32, beneath: Option<Repeatable>) -> Repeatable {
    let (shown, weak) = (with_button(overlay, seconds, "Try again"), overlay.downgrade());
    Rc::new(move |text, again| match &beneath {
        Some(beneath) if !weak.upgrade().is_some_and(|o| o.is_mapped()) => beneath(text, again),
        _ => shown(text, again),
    })
}

/// Shows a text on an overlay that was only just put on screen, as soon as it
/// is there.
pub fn once_there(overlay: &adw::ToastOverlay, seconds: u32, text: &str) {
    if overlay.is_mapped() {
        return overlay.add_toast(plain(text, seconds));
    }
    let text = Cell::new(Some(text.to_string()));
    overlay.connect_map(move |overlay| {
        if let Some(text) = text.take() {
            overlay.add_toast(plain(&text, seconds));
        }
    });
}

/// Shows texts on an overlay while it is on screen, and gives them to
/// `beneath` otherwise: what was asked for from a dialog can end after it
/// was closed.
pub fn over(overlay: &adw::ToastOverlay, seconds: u32, beneath: Toast) -> Toast {
    let (shown, weak) = (on(overlay, seconds), overlay.downgrade());
    Rc::new(move |text| {
        if weak.upgrade().is_some_and(|o| o.is_mapped()) { shown(text) } else { beneath(text) }
    })
}
