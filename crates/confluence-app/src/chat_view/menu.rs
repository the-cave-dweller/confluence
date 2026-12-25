//! The menu of the open conversation. What the service cannot do is not in
//! there.

use gtk::prelude::*;
use gtk::gio;
use confluence_core::ipc::feature;

use crate::chat_menu::{self, Span};
use crate::i18n::tr;

/// What the menu has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Offers {
    /// To search in the chat, and to look at its media.
    search: bool,
    mute: Option<Mute>,
    keep: bool,
    /// The page about the chat.
    details: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mute {
    For,
    NoMore,
}

impl Offers {
    pub fn of(muted: bool, details: bool, has: impl Fn(&str) -> bool) -> Offers {
        let mute = if muted { Mute::NoMore } else { Mute::For };
        Offers { search: has(feature::SEARCH), mute: has(feature::MUTE).then_some(mute), keep: has(feature::STORAGE), details }
    }
}

pub fn build(offers: Offers) -> gio::Menu {
    let menu = gio::Menu::new();
    if offers.search {
        menu.append(Some(tr("Search in this chat")), Some("chat.search"));
        menu.append(Some(tr("Media")), Some("chat.media"));
    }
    match offers.mute {
        Some(Mute::For) => {
            let spans = gio::Menu::new();
            for (at, span) in Span::ALL.into_iter().enumerate() {
                let item = gio::MenuItem::new(Some(span.label()), None);
                item.set_action_and_target_value(Some("chat.mute"), Some(&(at as i32).to_variant()));
                spans.append_item(&item);
            }
            menu.append_submenu(Some(chat_menu::label(chat_menu::Entry::Mute)), &spans);
        }
        Some(Mute::NoMore) => menu.append(Some(chat_menu::label(chat_menu::Entry::Unmute)), Some("chat.unmute")),
        None => {}
    }
    if offers.keep {
        menu.append(Some(tr("Keep the media of this conversation")), Some("chat.keep-media"));
    }
    if offers.details {
        menu.append(Some(tr("Details")), Some("chat.details"));
    }
    menu.append(Some(tr("Appearance")), Some("app.appearance"));
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The actions of the entries, in their order. One that opens others says
    /// how many.
    fn actions(offers: Offers) -> Vec<String> {
        let menu = build(offers);
        let of = |at| {
            let spans = menu.item_link(at, gio::MENU_LINK_SUBMENU).map(|spans| format!("{} more", spans.n_items()));
            let action = menu.item_attribute_value(at, gio::MENU_ATTRIBUTE_ACTION, None).and_then(|action| action.get::<String>());
            action.or(spans).unwrap_or_default()
        };
        (0..menu.n_items()).map(of).collect()
    }

    #[test]
    fn only_what_the_service_can_do_is_in_the_menu() {
        let all = Offers::of(false, true, |_| true);
        assert_eq!(actions(all), ["chat.search", "chat.media", "3 more", "chat.keep-media", "chat.details", "app.appearance"]);
        assert_eq!(actions(Offers::of(true, true, |_| true))[2], "chat.unmute");
        assert_eq!(actions(Offers::of(true, false, |_| false)), ["app.appearance"]);
        assert_eq!(actions(Offers::of(false, false, |name| name == feature::MUTE)), ["3 more", "app.appearance"]);
    }
}
