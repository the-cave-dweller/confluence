//! Toasts, each on the surface it is about. A dialog and the conversation
//! have an overlay of their own: one of the window's would come up behind the
//! dialog, or over the field being written in.

use std::rc::Rc;

use gtk::prelude::*;

/// Tells the user something in passing.
pub type Toast = Rc<dyn Fn(String)>;

/// How long one stays, in seconds.
pub const USUAL: u32 = 5;
/// For what the user already knows and only wants confirmed.
pub const BRIEF: u32 = 2;

/// A toast that shows `text` as it is. Much of what toasts tell comes from
/// the daemon and the networks, where `&` and `<` are ordinary characters
/// and not markup.
fn plain(text: &str, seconds: u32) -> adw::Toast {
    let toast = adw::Toast::new(text);
    toast.set_use_markup(false);
    toast.set_timeout(seconds);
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

/// Shows texts on an overlay while it is on screen, and gives them to
/// `beneath` otherwise: what was asked for from a dialog can end after it
/// was closed.
pub fn over(overlay: &adw::ToastOverlay, seconds: u32, beneath: Toast) -> Toast {
    let (shown, weak) = (on(overlay, seconds), overlay.downgrade());
    Rc::new(move |text| {
        if weak.upgrade().is_some_and(|o| o.is_mapped()) { shown(text) } else { beneath(text) }
    })
}
