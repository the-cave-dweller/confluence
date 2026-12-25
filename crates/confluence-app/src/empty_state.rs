//! What a page shows while it has nothing: a picture, what that means, and what
//! to do about it.

use gtk::prelude::*;

/// Across, the circle and the two small bubbles at its edge.
const CIRCLE: i32 = 112;
const BUBBLES: [i32; 2] = [28, 20];

fn circle(class: &str, size: i32, icon: &str, icon_size: i32) -> gtk::Image {
    let image = gtk::Image::from_icon_name(icon);
    image.set_pixel_size(icon_size);
    image.set_size_request(size, size);
    image.add_css_class(class);
    image
}

/// `icon` in a circle with two small bubbles that say something, a title, and
/// a line of help under it.
pub fn empty_state(icon: &str, title: &str, help: Option<&str>) -> gtk::Box {
    let middle = circle("empty-circle", CIRCLE, icon, 48);
    middle.set_halign(gtk::Align::Center);
    middle.set_valign(gtk::Align::Center);
    // The bubbles go a little over the edge of the circle.
    let room = gtk::Box::new(gtk::Orientation::Vertical, 0);
    room.set_size_request(CIRCLE + 16, CIRCLE + 8);
    let picture = gtk::Overlay::new();
    picture.set_child(Some(&room));
    picture.set_halign(gtk::Align::Center);
    picture.add_overlay(&middle);
    let places = [
        (gtk::Align::End, gtk::Align::Start, "confluence-chat-symbolic"),
        (gtk::Align::Start, gtk::Align::End, "confluence-sticker-symbolic"),
    ];
    for (size, (across, along, icon)) in BUBBLES.into_iter().zip(places) {
        let bubble = circle("empty-bubble", size, icon, 14);
        bubble.set_halign(across);
        bubble.set_valign(along);
        bubble.set_margin_start(if across == gtk::Align::Start { 14 } else { 0 });
        picture.add_overlay(&bubble);
    }

    let line = |text: &str, class: &str| {
        let label = gtk::Label::new(Some(text));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_justify(gtk::Justification::Center);
        label.add_css_class(class);
        label
    };
    let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
    column.set_halign(gtk::Align::Center);
    column.set_valign(gtk::Align::Center);
    column.set_vexpand(true);
    column.set_margin_start(24);
    column.set_margin_end(24);
    column.append(&picture);
    let title = line(title, "title-3");
    title.set_margin_top(12);
    column.append(&title);
    if let Some(help) = help {
        column.append(&line(help, "dim-label"));
    }
    column
}
