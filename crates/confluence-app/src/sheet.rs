//! A few choices about something on screen: a sheet from below on a phone,
//! in reach of the thumb, and a popover beside it on a wide window.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;

use crate::fit;

/// Width of a sheet where there is room for it.
const WIDTH: i32 = 640;

/// A choice: an icon and what it does.
pub fn row(icon: &str, label: &str) -> gtk::Button {
    let image = gtk::Image::from_icon_name(icon);
    let text = gtk::Label::new(Some(label));
    text.set_xalign(0.0);
    text.set_hexpand(true);
    text.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.append(&image);
    content.append(&text);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button.add_css_class("sheet-row");
    button
}

/// Marks the choice that is in force.
pub fn tick(row: &gtk::Button) {
    if let Some(content) = row.child().and_downcast::<gtk::Box>() {
        content.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        row.update_state(&[gtk::accessible::State::Selected(Some(true))]);
    }
}

/// Shows a few choices at `anchor`, each with an icon, its words and whether it
/// is in force. `chosen` is told the place of the one that is picked.
pub fn choose(anchor: &impl IsA<gtk::Widget>, choices: &[(&str, String, bool)], chosen: impl Fn(usize) + 'static) {
    let (column, chosen) = (column(), Rc::new(chosen));
    for (at, (icon, label, is_on)) in choices.iter().enumerate() {
        let row = row(icon, label);
        if *is_on {
            tick(&row);
        }
        let chosen = chosen.clone();
        row.connect_clicked(move |row| {
            dismiss(row);
            chosen(at);
        });
        column.append(&row);
    }
    open(anchor, None, column.upcast_ref(), || {});
}

/// A column of choices, for `open`.
pub fn column() -> gtk::Box {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    column.add_css_class("sheet-column");
    column
}

/// Shows `content` about `anchor`, at a point of it when one is given.
/// `closed` is called when it goes. What is in there closes it with `dismiss`.
pub fn open(anchor: &impl IsA<gtk::Widget>, at: Option<(f64, f64)>, content: &gtk::Widget, closed: impl Fn() + 'static) {
    if !fit::is_wide() {
        let dialog = adw::Dialog::new();
        dialog.set_presentation_mode(adw::DialogPresentationMode::BottomSheet);
        // Over the whole width of a phone, and as high as what is in it.
        dialog.set_content_width(WIDTH);
        dialog.add_css_class("sheet");
        // On a low window the last choices are reached by scrolling.
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(content));
        dialog.set_child(Some(&scroll));
        dialog.connect_closed(move |_| closed());
        dialog.present(Some(anchor));
        return;
    }
    let had_focus = anchor.root().and_then(|root| root.focus()).map(|widget| widget.downgrade());
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    popover.set_child(Some(content));
    if let Some((x, y)) = at {
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    }
    popover.connect_closed(move |popover| {
        // The focus goes with what is in it, and the keyboard would reach nothing.
        // It goes back to where it was, unless something else has it by now.
        let is_lost = |root: &gtk::Root| root.focus().is_none_or(|focus| focus.is_ancestor(popover));
        let root = popover.root().filter(is_lost);
        // One parented by hand has to be detached by hand too.
        popover.unparent();
        if let Some(root) = root
            && let Some(widget) = had_focus.as_ref().and_then(|widget| widget.upgrade())
            && widget.root().as_ref() == Some(&root)
            && widget.is_mapped()
        {
            root.set_focus(Some(&widget));
        }
        closed();
    });
    popover.popup();
}

/// Has a sheet take the height of `content`, once that shows something else: it
/// keeps the one it opened with. A popover does so by itself, and the dialog
/// that one may be over is not to change.
pub fn refit(content: &impl IsA<gtk::Widget>) {
    if content.ancestor(gtk::Popover::static_type()).is_some() {
        return;
    }
    if let Some(dialog) = content.ancestor(adw::Dialog::static_type()).and_downcast::<adw::Dialog>() {
        let (_, height, ..) = content.measure(gtk::Orientation::Vertical, content.width());
        dialog.set_content_height(height);
    }
}

/// Closes what `from` is in.
pub fn dismiss(from: &impl IsA<gtk::Widget>) {
    if let Some(popover) = from.ancestor(gtk::Popover::static_type()).and_downcast::<gtk::Popover>() {
        popover.popdown();
    } else if let Some(dialog) = from.ancestor(adw::Dialog::static_type()).and_downcast::<adw::Dialog>() {
        dialog.close();
    }
}
