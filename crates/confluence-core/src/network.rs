//! The networks a chat can belong to, and which one a chat counts as.

use crate::model::{Chat, Protocol};

/// One network the application knows by name.
pub struct Network {
    /// Id as it is stored in `Chat::network` after `normalize`.
    pub id: &'static str,
    pub name: &'static str,
    /// Name of its symbolic icon (data/icons/hicolor/symbolic/apps).
    pub icon: &'static str,
    /// Colour of its badge, `#rrggbb`. At least 3:1 against white, which is
    /// the colour of the glyph on it.
    pub color: &'static str,
}

/// Icon of a network that is not in the table, and of the `All` tab.
pub const GENERIC_ICON: &str = "confluence-chat-symbolic";
/// Colour of a network that is not in the table.
pub const GENERIC_COLOR: &str = "#5e5c64";
/// Mark of a Beeper account in the accounts page (not a network).
pub const BEEPER_COLOR: &str = "#9141ac";

/// In tab order: the three the application links by itself, then the rest
/// by name.
pub const NETWORKS: &[Network] = &[
    Network { id: "whatsapp", name: "WhatsApp", icon: "confluence-whatsapp-symbolic", color: "#26a269" },
    Network { id: "telegram", name: "Telegram", icon: "confluence-telegram-symbolic", color: "#3584e4" },
    Network { id: "matrix", name: "Matrix", icon: "confluence-matrix-symbolic", color: "#3d3846" },
    Network { id: "bluesky", name: "Bluesky", icon: "confluence-bluesky-symbolic", color: "#1c71d8" },
    Network { id: "discord", name: "Discord", icon: "confluence-discord-symbolic", color: "#613583" },
    Network { id: "googlechat", name: "Google Chat", icon: "confluence-googlechat-symbolic", color: "#1b7a4f" },
    Network { id: "gmessages", name: "Google Messages", icon: "confluence-gmessages-symbolic", color: "#1a5fb4" },
    Network { id: "gvoice", name: "Google Voice", icon: "confluence-gvoice-symbolic", color: "#0f6e7c" },
    Network { id: "groupme", name: "GroupMe", icon: "confluence-groupme-symbolic", color: "#0b7a9c" },
    Network { id: "imessage", name: "iMessage", icon: "confluence-imessage-symbolic", color: "#2a8f45" },
    Network { id: "instagram", name: "Instagram", icon: "confluence-instagram-symbolic", color: "#b5154f" },
    Network { id: "irc", name: "IRC", icon: "confluence-irc-symbolic", color: "#5e5c64" },
    Network { id: "line", name: "LINE", icon: "confluence-line-symbolic", color: "#3a853a" },
    Network { id: "linkedin", name: "LinkedIn", icon: "confluence-linkedin-symbolic", color: "#15539e" },
    Network { id: "facebook", name: "Messenger", icon: "confluence-facebook-symbolic", color: "#813d9c" },
    Network { id: "signal", name: "Signal", icon: "confluence-signal-symbolic", color: "#2a62c9" },
    Network { id: "slack", name: "Slack", icon: "confluence-slack-symbolic", color: "#8f5400" },
    Network { id: "sms", name: "SMS", icon: "confluence-sms-symbolic", color: "#63452c" },
    Network { id: "twitter", name: "X", icon: "confluence-twitter-symbolic", color: "#241f31" },
    Network { id: "zulip", name: "Zulip", icon: "confluence-zulip-symbolic", color: "#a51d2d" },
];

/// The id a bridge reports (`protocol.id` of its state event, or the name
/// in a user id of `beeper.local`), as the id the table uses. An id the
/// table does not have comes back unchanged, in lower case: it gets a tab
/// of its own.
///
/// The spellings are those the bridges report: `…go` and `…cloud` are Beeper's
/// own builds of a bridge, `sh-` marks a self-hosted one, and some bridges
/// split one network by transport.
pub fn normalize(id: &str) -> String {
    let id = id.trim().to_ascii_lowercase();
    let id = id.strip_prefix("sh-").unwrap_or(&id);
    match id {
        "whatsappgo" | "whatsappcloud" | "mautrix-whatsapp" => "whatsapp",
        "facebookgo" => "facebook",
        "instagramgo" => "instagram",
        "slackgo" => "slack",
        "discordgo" => "discord",
        "imessagego" | "imessagecloud" | "imessage-sms" | "imessage-ios" | "imessage-nosip" | "imessagego-sms" => {
            "imessage"
        }
        "gmessages-sms" | "gmessages-rcs" => "gmessages",
        "android-sms" => "sms",
        // Only spellings a bridge is known to report are listed.
        other => other,
    }
    .to_string()
}

/// The table's entry for a normalised id.
pub fn known(id: &str) -> Option<&'static Network> {
    NETWORKS.iter().find(|n| n.id == id)
}

/// The network a chat counts as, for tabs, badges, the conversation header,
/// notifications and the choice of formats when sending: WhatsApp and Telegram
/// accounts are their own network whatever the chat says; a Matrix chat is the
/// network its bridge reports, or `matrix`; the demo account follows the
/// Matrix rule, so that tabs can be tested offline.
pub fn effective_network(protocol: Protocol, chat: &Chat) -> String {
    match protocol {
        Protocol::Whatsapp => "whatsapp".into(),
        Protocol::Telegram => "telegram".into(),
        Protocol::Matrix | Protocol::Demo => match chat.network.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => normalize(id),
            _ => "matrix".into(),
        },
    }
}

/// Display name of a network id: the table's, or the id with its first
/// letter in upper case.
pub fn display_name(id: &str) -> String {
    match known(id) {
        Some(n) => n.name.to_string(),
        None => {
            let mut chars = id.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/// Where a network's tab stands: the table's order, then unknown ids by
/// name. Sort tabs by this key.
pub fn tab_key(id: &str) -> (usize, String) {
    match NETWORKS.iter().position(|n| n.id == id) {
        Some(at) => (at, String::new()),
        None => (NETWORKS.len(), id.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network_of(protocol: Protocol, network: Option<&str>) -> String {
        effective_network(protocol, &Chat { network: network.map(str::to_string), ..Chat::default() })
    }

    #[test]
    fn a_chat_belongs_to_the_network_it_really_comes_from() {
        for network in [None, Some("signal"), Some("")] {
            assert_eq!(network_of(Protocol::Whatsapp, network), "whatsapp");
            assert_eq!(network_of(Protocol::Telegram, network), "telegram");
        }
        for protocol in [Protocol::Matrix, Protocol::Demo] {
            assert_eq!(network_of(protocol, Some("whatsapp")), "whatsapp");
            assert_eq!(network_of(protocol, Some("instagramgo")), "instagram");
            assert_eq!(network_of(protocol, Some("Carrier-Pigeon")), "carrier-pigeon");
            assert_eq!(network_of(protocol, None), "matrix");
            assert_eq!(network_of(protocol, Some(" ")), "matrix");
        }
    }

    #[test]
    fn every_spelling_of_a_bridge_leads_to_a_network_of_the_table() {
        let spellings = [
            ("facebookgo", "facebook"),
            ("instagramgo", "instagram"),
            ("slackgo", "slack"),
            ("discordgo", "discord"),
            ("imessagego", "imessage"),
            ("imessagecloud", "imessage"),
            ("imessage-sms", "imessage"),
            ("imessage-ios", "imessage"),
            ("imessage-nosip", "imessage"),
            ("imessagego-sms", "imessage"),
            ("gmessages-sms", "gmessages"),
            ("gmessages-rcs", "gmessages"),
            ("android-sms", "sms"),
            ("sh-whatsapp", "whatsapp"),
            ("sh-discordgo", "discord"),
            (" WhatsApp ", "whatsapp"),
        ];
        for (spelling, id) in spellings {
            assert_eq!(normalize(spelling), id, "{spelling}");
            assert!(known(id).is_some(), "{id}");
        }
        for network in NETWORKS {
            assert_eq!(normalize(network.id), network.id);
        }
        assert_eq!(normalize("Carrier-Pigeon"), "carrier-pigeon");
        assert!(known("carrier-pigeon").is_none());
    }

    #[test]
    fn the_table_is_in_tab_order() {
        assert_eq!(NETWORKS.iter().take(3).map(|n| n.id).collect::<Vec<_>>(), ["whatsapp", "telegram", "matrix"]);
        let names: Vec<String> = NETWORKS.iter().skip(3).map(|n| n.name.to_lowercase()).collect();
        assert!(names.is_sorted(), "{names:?}");
        let mut ids: Vec<&str> = NETWORKS.iter().map(|n| n.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), NETWORKS.len());

        let mut tabs = ["zulip", "yo", "matrix", "aol", "signal", "whatsapp"];
        tabs.sort_by_key(|id| tab_key(id));
        assert_eq!(tabs, ["whatsapp", "matrix", "signal", "zulip", "aol", "yo"]);
    }

    #[test]
    fn a_network_without_an_entry_is_named_after_its_id() {
        assert_eq!(display_name("facebook"), "Messenger");
        assert_eq!(display_name("carrier-pigeon"), "Carrier-pigeon");
        assert_eq!(display_name(""), "");
    }

    /// Contrast of a colour with white, as WCAG 2 defines it.
    fn contrast(color: &str) -> f64 {
        let hex = color.strip_prefix('#').filter(|hex| hex.len() == 6).unwrap_or_else(|| panic!("{color}"));
        let value = u32::from_str_radix(hex, 16).unwrap_or_else(|_| panic!("{color}"));
        let channel = |shift: u32| {
            let c = f64::from((value >> shift) & 0xff) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let luminance = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
        1.05 / (luminance + 0.05)
    }

    #[test]
    fn a_white_glyph_can_be_seen_on_every_colour() {
        assert!((contrast("#000000") - 21.0).abs() < 0.01 && (contrast("#ffffff") - 1.0).abs() < 0.01);
        for color in NETWORKS.iter().map(|n| n.color).chain([GENERIC_COLOR, BEEPER_COLOR]) {
            assert!(contrast(color) >= 3.0, "{color}: {:.2}", contrast(color));
        }
    }
}
