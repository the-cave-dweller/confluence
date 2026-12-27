//! Names, icons and colours of the networks, for accounts and for chats. The
//! table itself is the one all the programs share.

use confluence_core::model::{Account, Chat, Protocol};
use confluence_core::network::{BEEPER_COLOR, GENERIC_COLOR, GENERIC_ICON, NETWORKS, Network, effective_network, known};
use gtk::gdk;
use gtk::prelude::*;

use crate::i18n::tr;

/// What an account of Beeper goes by beside the networks. No chat is of it:
/// they are of the networks it leads to.
pub const BEEPER: &str = "beeper";

/// The network an account of this kind connects to. The demo account has one
/// of its own, which is in no table.
fn entry(protocol: Protocol) -> Option<&'static Network> {
    match protocol {
        Protocol::Demo => None,
        _ => known(&effective_network(protocol, &Chat::default())),
    }
}

pub fn name(protocol: Protocol) -> &'static str {
    entry(protocol).map_or_else(|| tr("Demo"), |network| network.name)
}

/// The name the user knows a network by: a Matrix account on Beeper's
/// server is Beeper to them.
pub fn name_for(protocol: Protocol, accounts: &[Account]) -> &'static str {
    let beeper = accounts.iter().any(|a| a.protocol == protocol && is_beeper(a));
    if beeper { tr("Beeper") } else { name(protocol) }
}

pub fn is_beeper(account: &Account) -> bool {
    account.protocol == Protocol::Matrix && account.label.to_lowercase().ends_with(":beeper.com")
}

/// The network of one account, by the name the user knows it by.
pub fn account_name(account: &Account) -> &'static str {
    if is_beeper(account) { tr("Beeper") } else { name(account.protocol) }
}

/// What to call an account beside others: its address, or "Beeper" when that
/// says which one it is.
pub fn short_label(account: &Account, accounts: &[Account]) -> String {
    let only = accounts.iter().filter(|a| is_beeper(a)).count() <= 1;
    if is_beeper(account) && only { tr("Beeper").to_string() } else { account.label.clone() }
}

/// What to call an account in a sentence: its network, or its address where
/// there are several accounts of it.
pub fn short_name(account: &Account, accounts: &[Account]) -> String {
    let only = accounts.iter().filter(|a| id_of(a) == id_of(account)).count() <= 1;
    if only { account_name(account).to_string() } else { account.label.clone() }
}

pub fn icon(protocol: Protocol) -> &'static str {
    entry(protocol).map_or("applications-science-symbolic", |network| network.icon)
}

pub fn color(protocol: Protocol) -> &'static str {
    entry(protocol).map_or(GENERIC_COLOR, |network| network.color)
}

/// The colour of a network as it can be told from what is behind a text of the
/// colour `text`: some are nearly black, and hard to see on a dark window.
pub fn readable(color: gdk::RGBA, text: gdk::RGBA) -> gdk::RGBA {
    let light = |c: gdk::RGBA| 0.299 * c.red() + 0.587 * c.green() + 0.114 * c.blue();
    if light(text) < 0.5 || light(color) > 0.4 {
        return color;
    }
    let lighter = |part: f32| part + (1.0 - part) * 0.45;
    gdk::RGBA::new(lighter(color.red()), lighter(color.green()), lighter(color.blue()), color.alpha())
}

/// The network of an account, as the functions below know it.
pub fn id_of(account: &Account) -> &'static str {
    if is_beeper(account) { BEEPER } else { account.protocol.as_str() }
}

/// The icon of a network in a circle of its colour. `size` is one of the
/// classes for that, or nothing for the usual one.
pub fn circle(id: &str, size: &str) -> gtk::Image {
    let icon = gtk::Image::from_icon_name(if id == Protocol::Demo.as_str() { icon(Protocol::Demo) } else { icon_of(id) });
    for class in ["network-circle", &class_of(id), size].into_iter().filter(|class| !class.is_empty()) {
        icon.add_css_class(class);
    }
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon
}

/// The icon of the network a chat counts as, by its id.
pub fn icon_of(id: &str) -> &'static str {
    if id == BEEPER {
        return "confluence-beeper-symbolic";
    }
    known(id).map_or(GENERIC_ICON, |network| network.icon)
}

/// The style class that fills a widget with the colour of a network.
pub fn class_of(id: &str) -> String {
    let of = known(id).map(|network| network.id).or((id == BEEPER).then_some(BEEPER));
    format!("network-{}", of.unwrap_or("other"))
}

/// The style sheet with those classes.
pub fn css() -> String {
    let colors = NETWORKS.iter().map(|network| (network.id, network.color)).chain([(BEEPER, BEEPER_COLOR), ("", GENERIC_COLOR)]);
    colors.map(|(id, color)| format!(".{} {{ background-color: {color}; }}\n", class_of(id))).collect()
}

/// The networks with a linked account, each once, in the order linked.
pub fn linked(accounts: &[Account]) -> Vec<Protocol> {
    let mut out = Vec::new();
    for account in accounts {
        if !out.contains(&account.protocol) {
            out.push(account.protocol);
        }
    }
    out
}

/// Those that take a sticker by itself. The WhatsApp in ARTON takes packs.
pub fn for_stickers(accounts: &[Account]) -> Vec<Protocol> {
    let some: Vec<Account> = accounts.iter().filter(|a| a.id != confluence_core::model::NATIVE_WHATSAPP).cloned().collect();
    linked(&some)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An account that is connected.
    pub fn account(id: &str, protocol: Protocol) -> Account {
        serde_json::from_value(serde_json::json!({
            "id": id, "protocol": protocol, "label": format!("{id}@example"), "display_name": null,
            "state": { "state": "online" },
        }))
        .unwrap()
    }

    #[test]
    fn a_network_looks_the_same_for_an_account_and_for_a_chat() {
        for protocol in [Protocol::Matrix, Protocol::Whatsapp, Protocol::Telegram] {
            let id = effective_network(protocol, &Chat::default());
            assert_eq!(icon(protocol), icon_of(&id));
            assert_eq!(name(protocol), confluence_core::network::display_name(&id));
        }
        assert_eq!(name(Protocol::Demo), tr("Demo"));
        assert_eq!(icon_of("carrier-pigeon"), GENERIC_ICON);
    }

    #[test]
    fn an_account_of_beeper_goes_by_that_name() {
        let beeper = |id: &str| Account { label: format!("@{id}:Beeper.com"), ..account(id, Protocol::Matrix) };
        let other = account("b", Protocol::Matrix);
        let accounts = [beeper("a"), other.clone()];
        assert_eq!((account_name(&accounts[0]), account_name(&other)), (tr("Beeper"), "Matrix"));
        assert_eq!(short_label(&accounts[0], &accounts), tr("Beeper"));
        assert_eq!(short_label(&other, &accounts), "b@example");
        assert_eq!(name_for(Protocol::Matrix, &accounts), tr("Beeper"));
        assert_eq!(name_for(Protocol::Matrix, &accounts[1..]), "Matrix");
        assert_eq!((short_name(&accounts[0], &accounts), short_name(&other, &accounts)), (tr("Beeper").into(), "Matrix".into()));
        // With two of them the name says nothing.
        let two = [beeper("a"), beeper("c")];
        assert_eq!(short_label(&two[1], &two), "@c:Beeper.com");
        assert_eq!(short_name(&two[1], &two), "@c:Beeper.com");
        // It has a mark of its own, which is no network's.
        assert_eq!((id_of(&two[0]), id_of(&other)), (BEEPER, "matrix"));
        assert_eq!(class_of(BEEPER), "network-beeper");
        assert_ne!(icon_of(BEEPER), icon_of("matrix"));
        assert!(css().contains(&format!(".network-beeper {{ background-color: {BEEPER_COLOR}; }}")));
    }

    #[test]
    fn a_dark_colour_is_lighter_on_a_dark_window() {
        let (white, black) = (gdk::RGBA::WHITE, gdk::RGBA::BLACK);
        let matrix = gdk::RGBA::parse(color(Protocol::Matrix)).unwrap();
        assert_eq!(readable(matrix, black), matrix);
        let seen = readable(matrix, white);
        assert!(seen.red() > 0.5 && seen.green() > 0.5 && seen.blue() > 0.5, "{seen}");
        let telegram = gdk::RGBA::parse(color(Protocol::Telegram)).unwrap();
        assert_eq!(readable(telegram, white), telegram);
        assert_eq!(color(Protocol::Demo), GENERIC_COLOR);
    }

    #[test]
    fn every_network_has_its_colour() {
        let sheet = css();
        for network in NETWORKS {
            assert!(sheet.contains(&format!(".{} {{ background-color: {}; }}", class_of(network.id), network.color)), "{sheet}");
        }
        assert!(sheet.contains(&format!(".{} {{ background-color: {GENERIC_COLOR}; }}", class_of("carrier-pigeon"))), "{sheet}");
    }
}
