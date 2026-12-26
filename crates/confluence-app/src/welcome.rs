//! What the whole window shows while there is no account: what this program is
//! for, and the networks to begin with.

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;

use crate::empty_state::Empty;
use crate::i18n::tr;
use crate::network;

/// The networks in the order most people look for them.
const NETWORKS: [(&str, &str); 4] =
    [("whatsapp", "WhatsApp"), ("telegram", "Telegram"), (network::BEEPER, "Beeper"), ("matrix", "Matrix")];

/// The page. It says what `banner` says, and `add` is told of the network whose
/// account is to be linked.
pub fn page(menu: &gio::Menu, banner: &adw::Banner, add: impl Fn(&'static str) + 'static) -> adw::ToolbarView {
    let menu_button = gtk::MenuButton::new();
    menu_button.set_icon_name("open-menu-symbolic");
    menu_button.set_tooltip_text(Some(tr("Menu")));
    menu_button.set_menu_model(Some(menu));
    let header = adw::HeaderBar::new();
    header.pack_end(&menu_button);

    let says = adw::Banner::new("");
    says.set_use_markup(false);
    for property in ["title", "revealed"] {
        banner.bind_property(property, &says, property).sync_create().build();
    }

    let empty = Empty::of_networks(
        "confluence-chat-symbolic",
        ["whatsapp", "telegram"],
        tr("All your chats, together"),
        tr("WhatsApp, Telegram, Matrix and Beeper in one place, with the same stickers."),
    );
    empty.root.set_vexpand(false);
    let rows = gtk::ListBox::new();
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.add_css_class("boxed-list");
    let add = Rc::new(add);
    for (id, name) in NETWORKS {
        let row = adw::ActionRow::new();
        row.add_css_class("network-row");
        row.set_title(tr(name));
        row.set_activatable(true);
        row.add_prefix(&network::circle(id, ""));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let add = add.clone();
        row.connect_activated(move |_| add(id));
        rows.append(&row);
    }
    let column = gtk::Box::new(gtk::Orientation::Vertical, 24);
    column.set_valign(gtk::Align::Center);
    column.append(&empty.root);
    column.append(&rows);
    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(420);
    for side in ["margin-top", "margin-bottom", "margin-start", "margin-end"] {
        clamp.set_property(side, 12);
    }
    clamp.set_child(Some(&column));
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&clamp));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&says);
    body.append(&scroll);

    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    view
}
