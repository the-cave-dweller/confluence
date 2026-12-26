//! Choosing the conversation a message is forwarded to, of any account.

use adw::prelude::*;
use gtk::{gdk, glib};
use confluence_core::ipc::Request;
use confluence_core::model::*;
use confluence_core::network::effective_network;

use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::network;
use crate::toasts::Toast;
use crate::transfers::Key;

/// A conversation to forward to.
#[derive(Clone, Debug)]
struct Place {
    chat: Chat,
    /// The account it belongs to, where more than one could be meant.
    account: String,
    icon: &'static str,
}

/// Every conversation of every account, in the order of the chat list: the
/// pinned ones, then the most recent. Archived ones come last.
fn places(accounts: &[Account], chats: Vec<Chat>) -> Vec<Place> {
    let mut places: Vec<Place> = chats
        .into_iter()
        .filter_map(|chat| {
            let account = accounts.iter().find(|a| a.id == chat.account)?;
            let icon = network::icon_of(&effective_network(account.protocol, &chat));
            Some(Place { chat, account: if accounts.len() > 1 { account.label.clone() } else { String::new() }, icon })
        })
        .collect();
    places.sort_by_key(|p| (p.chat.archived, !p.chat.pinned, std::cmp::Reverse(p.chat.last_ts)));
    places
}

fn matches(place: &Place, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || place.chat.name.to_lowercase().contains(&query)
}

fn row(place: &Place) -> gtk::ListBoxRow {
    let avatar = adw::Avatar::new(36, Some(&place.chat.name), true);
    if let Some(face) = place.chat.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok()) {
        avatar.set_custom_image(Some(&face));
    }
    let line = |text: &str, class: &str| {
        let label = gtk::Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.add_css_class(class);
        label
    };
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_valign(gtk::Align::Center);
    text.set_hexpand(true);
    text.append(&line(&place.chat.name, "heading"));
    if !place.account.is_empty() {
        let account = line(&place.account, "caption");
        account.add_css_class("dim-label");
        text.append(&account);
    }
    let mark = gtk::Image::from_icon_name(place.icon);
    mark.add_css_class("dim-label");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.append(&avatar);
    content.append(&text);
    content.append(&mark);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row
}

/// Shows the conversations over `parent`. The message goes to the one that is
/// chosen.
pub fn show(
    parent: &impl IsA<gtk::Widget>,
    client: Client,
    accounts: &[Account],
    chats: Vec<Chat>,
    (account, chat, message): Key,
    toast: Toast,
) {
    let places = places(accounts, chats);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("navigation-sidebar");
    for place in &places {
        list.append(&row(place));
    }
    let none = gtk::Label::new(Some(tr("No results")));
    none.add_css_class("dim-label");
    none.set_margin_top(24);
    list.set_placeholder(Some(&none));
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some(tr("Search")));
    search.set_hexpand(true);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&list));
    let above = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    above.add_css_class("toolbar");
    above.append(&search);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.add_top_bar(&above);
    view.set_content(Some(&scroll));
    let dialog = adw::Dialog::new();
    dialog.set_title(tr("Forward to…"));
    dialog.set_content_width(400);
    dialog.set_content_height(560);
    dialog.set_child(Some(&view));

    let known = std::rc::Rc::new(places);
    let (shown, of) = (known.clone(), search.downgrade());
    list.set_filter_func(move |row| {
        let query = of.upgrade().map(|search| search.text()).unwrap_or_default();
        shown.get(row.index() as usize).is_some_and(|place| matches(place, &query))
    });
    let of = list.downgrade();
    search.connect_search_changed(move |_| {
        if let Some(list) = of.upgrade() {
            list.invalidate_filter();
        }
    });
    let of = dialog.downgrade();
    search.connect_stop_search(move |_| {
        if let Some(dialog) = of.upgrade() {
            dialog.close();
        }
    });
    let of = dialog.downgrade();
    list.connect_row_activated(move |_, row| {
        let Some(to) = known.get(row.index() as usize) else { return };
        let request = Request::Forward {
            account: account.clone(),
            chat: chat.clone(),
            message: message.clone(),
            to_account: to.chat.account.clone(),
            to_chat: to.chat.id.clone(),
        };
        if let Some(dialog) = of.upgrade() {
            dialog.close();
        }
        let (client, toast) = (client.clone(), toast.clone());
        // Its file may have to come first.
        glib::spawn_future_local(async move {
            match client.request(request).await {
                Ok(_) => toast(tr("Sent").to_string()),
                Err(e) => toast(explain(&e, "Could not forward the message")),
            }
        });
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, protocol: Protocol) -> Account {
        serde_json::from_value(serde_json::json!({
            "id": id, "protocol": protocol, "label": format!("{id}@example"), "display_name": null,
            "state": { "state": "online" },
        }))
        .unwrap()
    }

    fn chat(account: &str, name: &str, ts: Timestamp) -> Chat {
        Chat { account: account.into(), id: name.into(), name: name.into(), last_ts: ts, ..Default::default() }
    }

    #[test]
    fn every_chat_of_every_account_is_there_in_the_order_of_the_list() {
        let accounts = [account("a", Protocol::Matrix), account("b", Protocol::Whatsapp)];
        let chats = vec![
            chat("a", "Old", 10),
            Chat { archived: true, ..chat("a", "Archived", 90) },
            Chat { network: Some("signal".into()), ..chat("a", "New", 30) },
            Chat { pinned: true, ..chat("b", "Pinned", 5) },
            Chat { network: Some("something".into()), ..chat("a", "Odd", 1) },
            // Its account is not there any more.
            chat("gone", "Lost", 99),
        ];
        let found = places(&accounts, chats);
        let names: Vec<&str> = found.iter().map(|p| p.chat.name.as_str()).collect();
        assert_eq!(names, ["Pinned", "New", "Old", "Odd", "Archived"]);
        let icons: Vec<&str> = found.iter().map(|p| p.icon).collect();
        assert_eq!(icons[..4], [
            "confluence-whatsapp-symbolic",
            "confluence-signal-symbolic",
            "confluence-matrix-symbolic",
            confluence_core::network::GENERIC_ICON,
        ]);
        assert_eq!(found[0].account, "b@example");
        // With one account there is nothing to tell apart.
        assert_eq!(places(&accounts[..1], vec![chat("a", "x", 1)])[0].account, "");
    }

    #[test]
    fn a_chat_is_found_by_any_part_of_its_name() {
        let accounts = [account("a", Protocol::Matrix)];
        let place = &places(&accounts, vec![chat("a", "Familia Núñez", 1)])[0];
        assert!(matches(place, "") && matches(place, "  ") && matches(place, "NÚÑ") && matches(place, " fam"));
        assert!(!matches(place, "ana"));
    }
}
