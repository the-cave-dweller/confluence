//! Names, icons and colours of the networks, for accounts and for chats. The
//! table itself is the one all the programs share.

use confluence_core::model::{Account, Chat, Protocol};
use confluence_core::network::{GENERIC_COLOR, GENERIC_ICON, NETWORKS, Network, effective_network, known};
use gtk::gdk;

use crate::i18n::tr;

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

/// The icon of the network a chat counts as, by its id.
pub fn icon_of(id: &str) -> &'static str {
    known(id).map_or(GENERIC_ICON, |network| network.icon)
}

/// The style class that fills a widget with the colour of a network.
pub fn class_of(id: &str) -> String {
    format!("network-{}", known(id).map_or("other", |network| network.id))
}

/// The style sheet with those classes.
pub fn css() -> String {
    let colors = NETWORKS.iter().map(|network| (network.id, network.color)).chain([("", GENERIC_COLOR)]);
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
        // With two of them the name says nothing.
        let two = [beeper("a"), beeper("c")];
        assert_eq!(short_label(&two[1], &two), "@c:Beeper.com");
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
