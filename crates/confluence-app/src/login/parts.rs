//! What the pages of the "add account" dialog are made of.

use adw::prelude::*;

use super::steps;
use crate::i18n::tr;
use crate::network;

/// The code for a phone, and the least of it on a window with little room.
const QR: i32 = 280;
const LEAST_QR: i32 = 180;
/// What there is beside it: the edge of the card and of the page.
const BESIDE_QR: i32 = 2 * (12 + 12);

/// A page as high as what is on it.
pub fn page(title: &str, tag: &str, child: &impl IsA<gtk::Widget>) -> adw::NavigationPage {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_propagate_natural_height(true);
    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(420);
    clamp.set_margin_top(12);
    clamp.set_margin_bottom(24);
    clamp.set_margin_start(12);
    clamp.set_margin_end(12);
    clamp.set_child(Some(child));
    clamp.add_css_class("linking");
    scroll.set_child(Some(&clamp));
    view.set_content(Some(&scroll));
    let page = adw::NavigationPage::new(&view, title);
    page.set_tag(Some(tag));
    page
}

/// How high a page is that has this width. The scrolled part of it only knows
/// how high it would be without its texts broken into lines.
pub fn height(page: &adw::NavigationPage, width: i32) -> Option<i32> {
    let view = page.child().and_downcast::<adw::ToolbarView>()?;
    let scroll = view.content().and_downcast::<gtk::ScrolledWindow>()?;
    let content = scroll.child()?.first_child()?;
    let natural = |widget: &gtk::Widget, width: i32| widget.measure(gtk::Orientation::Vertical, width).1;
    let bars = natural(view.upcast_ref(), -1) - natural(scroll.upcast_ref(), -1);
    Some(bars + natural(&content, width))
}

/// Has `grown` called when there is more on a page than before.
pub fn when_grown(page: &adw::NavigationPage, grown: impl Fn() + 'static) {
    let scroll = page.child().and_downcast::<adw::ToolbarView>().and_then(|view| view.content());
    if let Some(scroll) = scroll.and_downcast::<gtk::ScrolledWindow>() {
        scroll.vadjustment().connect_upper_notify(move |_| grown());
    }
}

/// A network to choose, in its colour.
pub fn choice(of: &str, title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.add_css_class("network-row");
    row.add_prefix(&network::circle(of, ""));
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_activatable(true);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    row
}

/// What the page of a network begins with.
pub fn head(of: &str, title: &str, help: &str) -> gtk::Box {
    let head = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let circle = network::circle(of, "large");
    circle.set_margin_bottom(6);
    head.append(&circle);
    let title = wrapped(title);
    title.add_css_class("title-2");
    head.append(&title);
    head.append(&hint(help));
    head
}

pub fn pill(label: &str, suggested: bool) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("pill");
    if suggested {
        button.add_css_class("suggested-action");
    }
    button.set_halign(gtk::Align::Center);
    button
}

pub fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 18)
}

pub fn group(rows: &[&dyn AsRef<gtk::Widget>]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    for row in rows {
        group.add(row.as_ref());
    }
    group
}

pub fn wrapped(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_justify(gtk::Justification::Center);
    label
}

/// The same, less loud.
pub fn hint(text: &str) -> gtk::Label {
    let label = wrapped(text);
    label.add_css_class("dim-label");
    label
}

/// The steps of a way to link an account, with their numbers. `at` is the one
/// the user is at; without it none of them stands out.
pub fn steps(steps: &[&'static str], at: Option<usize>) -> gtk::Box {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 10);
    list.set_accessible_role(gtk::AccessibleRole::List);
    for (place, words) in steps.iter().enumerate() {
        let done = at.is_some_and(|at| place < at);
        let later = at.is_some_and(|at| place > at);
        let circle: gtk::Widget = if done {
            gtk::Image::from_icon_name("object-select-symbolic").upcast()
        } else {
            gtk::Label::new(Some(&(place + 1).to_string())).upcast()
        };
        circle.add_css_class("step-circle");
        circle.set_valign(gtk::Align::Center);
        let label = gtk::Label::new(Some(tr(words)));
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        let row = gtk::Box::builder().spacing(12).accessible_role(gtk::AccessibleRole::ListItem).build();
        for (is, class) in [(done, "done"), (later, "later")] {
            if is {
                row.add_css_class(class);
            }
        }
        row.append(&circle);
        row.append(&label);
        list.append(&row);
    }
    list
}

/// A QR code on a white card, dark on white whatever the theme. `room` is how
/// wide the page is, and `how` says what to do with it to who cannot see it.
pub fn qr_card(data: &str, room: i32, how: &str) -> gtk::Widget {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return wrapped(data).upcast();
    };
    let width = code.width();
    let cells = code.to_colors();
    let side = if room > 0 { (room - BESIDE_QR).clamp(LEAST_QR, QR) } else { QR };
    let area = gtk::DrawingArea::builder().accessible_role(gtk::AccessibleRole::Img).build();
    area.set_content_width(side);
    area.set_content_height(side);
    area.update_property(&[gtk::accessible::Property::Label(how)]);
    area.set_draw_func(move |_, cr, w, h| {
        // Scanners expect four modules without anything around it. The edge of
        // the card is about two of them.
        let total = width as f64 + 4.0;
        let side = (w.min(h) as f64 / total).floor().max(1.0);
        let drawn = side * width as f64;
        let (left, top) = (((w as f64 - drawn) / 2.0).floor(), ((h as f64 - drawn) / 2.0).floor());
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for (i, cell) in cells.iter().enumerate() {
            if *cell == qrcode::Color::Dark {
                cr.rectangle(left + (i % width) as f64 * side, top + (i / width) as f64 * side, side, side);
            }
        }
        let _ = cr.fill();
    });
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("qr-card");
    card.set_halign(gtk::Align::Center);
    card.append(&area);
    card.upcast()
}

/// A code to be typed somewhere else, each character in a box of its own.
pub fn code_boxes(code: &str, how: &str) -> gtk::Box {
    let all = gtk::Box::builder().spacing(12).accessible_role(gtk::AccessibleRole::Group).build();
    all.set_halign(gtk::Align::Center);
    all.add_css_class("code-boxes");
    all.update_property(&[gtk::accessible::Property::Label(&dashed(code)), gtk::accessible::Property::Description(how)]);
    for group in steps::groups(code) {
        let boxes = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        for character in group.chars() {
            let character = gtk::Label::new(Some(&character.to_string()));
            character.add_css_class("code-box");
            boxes.append(&character);
        }
        all.append(&boxes);
    }
    all
}

/// A code in one line, the way WhatsApp asks for it.
pub fn dashed(code: &str) -> String {
    steps::groups(code).join("-")
}
