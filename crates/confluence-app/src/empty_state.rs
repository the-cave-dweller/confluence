//! What a page shows while it has nothing: a picture, what that means, and what
//! to do about it.

use gtk::prelude::*;

use crate::network;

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

/// What the two bubbles beside a circle show: something that was said, and a
/// sticker.
const SAID: [&str; 2] = ["confluence-chat-symbolic", "confluence-sticker-symbolic"];

/// `middle` with the two bubbles at its edge.
fn picture(middle: &gtk::Image, bubbles: [gtk::Image; 2]) -> gtk::Overlay {
    middle.set_halign(gtk::Align::Center);
    middle.set_valign(gtk::Align::Center);
    // The bubbles go a little over the edge of the circle.
    let room = gtk::Box::new(gtk::Orientation::Vertical, 0);
    room.set_size_request(CIRCLE + 16, CIRCLE + 8);
    let picture = gtk::Overlay::new();
    picture.set_child(Some(&room));
    picture.set_halign(gtk::Align::Center);
    picture.add_overlay(middle);
    let places = [(gtk::Align::End, gtk::Align::Start), (gtk::Align::Start, gtk::Align::End)];
    for (bubble, (across, along)) in bubbles.into_iter().zip(places) {
        bubble.set_halign(across);
        bubble.set_valign(along);
        bubble.set_margin_start(if across == gtk::Align::Start { 14 } else { 0 });
        picture.add_overlay(&bubble);
    }
    picture
}

/// A page with nothing in it. What it says can change.
pub struct Empty {
    pub root: gtk::Box,
    middle: gtk::Image,
    title: gtk::Label,
}

impl Empty {
    fn with(middle: gtk::Image, bubbles: [gtk::Image; 2], title: &str, help: Option<&str>) -> Empty {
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
        column.append(&picture(&middle, bubbles));
        let title = line(title, "title-3");
        title.set_margin_top(12);
        column.append(&title);
        if let Some(help) = help {
            column.append(&line(help, "dim-label"));
        }
        Empty { root: column, middle, title }
    }

    /// `icon` in a circle with two small bubbles that say something, a title,
    /// and a line of help under it.
    pub fn new(icon: &str, title: &str, help: Option<&str>) -> Empty {
        let mut said = BUBBLES.into_iter().zip(SAID).map(|(size, icon)| circle("empty-bubble", size, icon, 14));
        let bubbles = [said.next().unwrap(), said.next().unwrap()];
        Empty::with(circle("empty-circle", CIRCLE, icon, 48), bubbles, title, help)
    }

    /// The same with two networks in the bubbles.
    pub fn of_networks(icon: &str, networks: [&str; 2], title: &str, help: &str) -> Empty {
        Empty::with(circle("empty-circle", CIRCLE, icon, 48), networks.map(|id| network::circle(id, "tiny")), title, Some(help))
    }

    /// Something that can be done about it.
    pub fn offer(&self, label: &str) -> gtk::Button {
        let button = gtk::Button::with_label(label);
        button.add_css_class("pill");
        button.set_halign(gtk::Align::Center);
        button.set_margin_top(12);
        self.root.append(&button);
        button
    }

    pub fn set_title(&self, title: &str) {
        self.title.set_text(title);
    }

    pub fn set_icon(&self, icon: &str) {
        self.middle.set_icon_name(Some(icon));
    }

    /// The page for a place that may be too low for it.
    pub fn scrolling(&self) -> gtk::ScrolledWindow {
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&self.root));
        self.root.set_margin_top(12);
        self.root.set_margin_bottom(12);
        scroll
    }
}

/// The same for one that stays as it is.
pub fn empty_state(icon: &str, title: &str, help: Option<&str>) -> gtk::Box {
    Empty::new(icon, title, help).root
}
