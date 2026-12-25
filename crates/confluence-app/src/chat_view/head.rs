//! The header of the conversation: the picture and the name of the chat, and
//! under it a line that is always there, so that nothing moves when it says
//! something else. A tap on it opens the page about the chat, where there is one.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use gtk::gdk;
use confluence_core::model::*;
use confluence_core::network::display_name;

use crate::chat_row::list_time;
use crate::i18n::{tr, trf, trn};
use crate::{network, tabs};

const FACE: i32 = 36;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Plain,
    /// Somebody does something now.
    Lively,
    /// Nothing goes in or out.
    Trouble,
}

impl Tone {
    fn class(self) -> &'static str {
        match self {
            Tone::Plain => "dim-label",
            Tone::Lively => "accent",
            Tone::Trouble => "warning",
        }
    }
}

/// Whether nothing goes in or out of a chat: its account is not connected, or
/// what connects that account to the network of the chat is not.
fn is_offline(chat: &Chat, account: &Account, network: &str) -> bool {
    let bridge = account.bridges.iter().find(|bridge| bridge.network == network && chat.network.is_some());
    account.state != AccountState::Online || bridge.is_some_and(|bridge| !bridge.connected)
}

/// The network of a chat, and through which account it comes where that is not
/// plain to see.
fn through(chat: &Chat, account: &Account, accounts: &[Account], network: &str) -> String {
    let name = display_name(network);
    let label = network::short_label(account, accounts);
    if tabs::is_bridged(chat, accounts) {
        return format!("{name} · {}", trf("via {}", &label));
    }
    let alike = accounts.iter().filter(|other| other.protocol == account.protocol).count();
    if alike > 1 { format!("{name} · {label}") } else { name }
}

/// The network of a chat, by its id, and what to say of it where there is room:
/// its name and the account, whether that is plain to see or not.
pub fn connection(chat: &Chat, accounts: &[Account]) -> Option<(String, String)> {
    let account = accounts.iter().find(|a| a.id == chat.account)?;
    let network = tabs::network_of(chat, accounts)?;
    let (name, told) = (display_name(&network), through(chat, account, accounts, &network));
    let told = if told == name { format!("{name} · {}", network::short_label(account, accounts)) } else { told };
    Some((network, told))
}

/// Who is there: whether the other one is, or how many they are.
pub fn presence(chat: &Chat, details: &ChatDetails) -> Option<String> {
    if chat.kind != ChatKind::Direct {
        return details.member_count.filter(|count| *count > 0).map(|count| trn("1 member", "{} members", count as usize));
    }
    match (details.online, details.last_seen) {
        (Some(true), _) => Some(tr("online").to_string()),
        (_, Some(ts)) if ts > 0 => Some(trf("last seen {}", &list_time(ts))),
        _ => None,
    }
}

/// The line under the name. What somebody does goes before anything else,
/// `activity` being empty when nobody does anything, and that nothing goes
/// through goes before where it would go.
pub fn status(activity: &str, chat: &Chat, accounts: &[Account], details: Option<&ChatDetails>) -> (String, Tone) {
    if !activity.is_empty() {
        return (activity.to_string(), Tone::Lively);
    }
    let known = accounts.iter().find(|a| a.id == chat.account).zip(tabs::network_of(chat, accounts));
    let Some((account, network)) = known else { return (String::new(), Tone::Plain) };
    if is_offline(chat, account, &network) {
        return (tr("Offline").to_string(), Tone::Trouble);
    }
    let through = through(chat, account, accounts, &network);
    // The end of the line may have no room.
    match details.and_then(|details| presence(chat, details)) {
        Some(presence) => (format!("{presence} · {through}"), Tone::Plain),
        None => (through, Tone::Plain),
    }
}

pub struct Head {
    pub root: adw::Bin,
    /// All of it, by itself or in the button.
    whole: gtk::Box,
    button: gtk::Button,
    face: adw::Avatar,
    /// The file the picture came from.
    picture: RefCell<Option<String>>,
    name: gtk::Label,
    status: gtk::Label,
    tone: Cell<Tone>,
}

impl Head {
    pub fn new() -> Head {
        let label = |classes: &[&str]| {
            let label = gtk::Label::new(None);
            label.set_xalign(0.0);
            // As high without a text as with one.
            label.set_single_line_mode(true);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            classes.iter().for_each(|class| label.add_css_class(class));
            label
        };
        let face = adw::Avatar::new(FACE, None, true);
        face.set_valign(gtk::Align::Center);
        let name = label(&["heading"]);
        let status = label(&["caption", Tone::Plain.class()]);
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lines.set_valign(gtk::Align::Center);
        lines.set_hexpand(true);
        lines.append(&name);
        lines.append(&status);
        let whole = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        whole.append(&face);
        whole.append(&lines);
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("chat-head");
        button.set_tooltip_text(Some(tr("Details")));
        button.set_action_name(Some("chat.details"));
        // Whoever is writing goes on writing.
        button.set_focus_on_click(false);
        let root = adw::Bin::new();
        root.set_hexpand(true);
        root.set_child(Some(&whole));
        Head { root, whole, button, face, picture: RefCell::default(), name, status, tone: Cell::new(Tone::Plain) }
    }

    /// Whether there is a page about the chat to open from here. Without one
    /// this is no button.
    pub fn set_opens(&self, opens: bool) {
        if self.button.child().is_some() == opens {
            return;
        }
        if opens {
            self.root.set_child(Some(&self.button));
            self.button.set_child(Some(&self.whole));
        } else {
            self.button.set_child(gtk::Widget::NONE);
            self.root.set_child(Some(&self.whole));
        }
    }

    pub fn show(&self, chat: &Chat, (status, tone): (String, Tone)) {
        self.name.set_text(&chat.name);
        self.face.set_text(Some(&chat.name));
        if *self.picture.borrow() != chat.avatar {
            let texture = chat.avatar.as_deref().and_then(|path| gdk::Texture::from_filename(path).ok());
            self.face.set_custom_image(texture.as_ref());
            *self.picture.borrow_mut() = chat.avatar.clone();
        }
        self.status.set_text(&status);
        let before = self.tone.replace(tone);
        if before != tone {
            self.status.remove_css_class(before.class());
            self.status.add_css_class(tone.class());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    fn chat(network: Option<&str>, kind: ChatKind) -> Chat {
        Chat { account: "a".into(), id: "c".into(), network: network.map(str::to_string), kind, ..Chat::default() }
    }

    #[test]
    fn who_writes_goes_before_the_trouble_and_that_before_the_network() {
        let one = |state| [Account { state, ..account("a", Protocol::Matrix) }];
        let direct = chat(None, ChatKind::Direct);
        let online = ChatDetails { online: Some(true), ..Default::default() };
        let (up, down) = (one(AccountState::Online), one(AccountState::Offline));
        let typing = ("typing…".to_string(), Tone::Lively);
        assert_eq!(status("typing…", &direct, &up, Some(&online)), typing);
        assert_eq!(status("typing…", &direct, &down, Some(&online)), typing);
        let offline = (tr("Offline").to_string(), Tone::Trouble);
        assert_eq!(status("", &direct, &down, Some(&online)), offline);
        for state in [AccountState::Connecting, AccountState::NeedsLogin, AccountState::Error { message: "x".into() }] {
            assert_eq!(status("", &direct, &one(state), None), offline);
        }
        let there = (format!("{} · Matrix", tr("online")), Tone::Plain);
        assert_eq!(status("", &direct, &up, Some(&online)), there);
        assert_eq!(status("", &direct, &up, None), ("Matrix".to_string(), Tone::Plain));
        // Before the accounts are known there is nothing to say.
        assert_eq!(status("", &direct, &[], None), (String::new(), Tone::Plain));
    }

    #[test]
    fn a_chat_says_through_which_account_it_comes() {
        let beeper = Account { label: "@a:beeper.com".into(), ..account("a", Protocol::Matrix) };
        let whatsapp = chat(Some("whatsapp"), ChatKind::Direct);
        let line = |chat: &Chat, accounts: &[Account]| status("", chat, accounts, None).0;
        let bridged = format!("WhatsApp · {}", trf("via {}", tr("Beeper")));
        assert_eq!(line(&whatsapp, std::slice::from_ref(&beeper)), bridged);
        // An account of another network changes nothing, one of the same does.
        let own = chat(None, ChatKind::Direct);
        assert_eq!(line(&own, &[account("a", Protocol::Matrix), account("b", Protocol::Whatsapp)]), "Matrix");
        assert_eq!(line(&own, &[account("a", Protocol::Matrix), account("b", Protocol::Matrix)]), "Matrix · a@example");

        // The account is connected, and its bridge to that network is not.
        let bridge = |connected| BridgeState { network: "whatsapp".into(), connected, ..Default::default() };
        let with = |connected| [Account { bridges: vec![bridge(connected)], ..beeper.clone() }];
        assert_eq!(line(&whatsapp, &with(true)), bridged);
        assert_eq!(line(&whatsapp, &with(false)), tr("Offline"));
        assert_eq!(line(&own, &with(false)), "Matrix");
    }

    #[test]
    fn where_there_is_room_the_account_is_always_told() {
        let beeper = Account { label: "@a:beeper.com".into(), ..account("a", Protocol::Matrix) };
        let own = chat(None, ChatKind::Direct);
        let of = |chat: &Chat, accounts: &[Account]| connection(chat, accounts).map(|(network, text)| format!("{network}: {text}"));
        assert_eq!(of(&own, &[account("a", Protocol::Matrix)]).as_deref(), Some("matrix: Matrix · a@example"));
        assert_eq!(of(&own, &[account("a", Protocol::Matrix), account("b", Protocol::Matrix)]).as_deref(), Some("matrix: Matrix · a@example"));
        let bridged = format!("whatsapp: WhatsApp · {}", trf("via {}", tr("Beeper")));
        assert_eq!(of(&chat(Some("whatsapp"), ChatKind::Direct), &[beeper]), Some(bridged));
        assert_eq!(of(&own, &[]), None);
    }

    #[test]
    fn a_group_says_how_many_they_are_and_a_person_when_they_were_there() {
        let group = chat(None, ChatKind::Group);
        let direct = chat(None, ChatKind::Direct);
        let of = |count| ChatDetails { member_count: count, online: Some(true), ..Default::default() };
        assert_eq!(presence(&group, &of(Some(4))), Some(trf("{} members", "4")));
        assert_eq!(presence(&group, &of(Some(1))).as_deref(), Some(tr("1 member")));
        assert_eq!((presence(&group, &of(Some(0))), presence(&group, &of(None))), (None, None));
        let seen = |online, last_seen| ChatDetails { online, last_seen, ..Default::default() };
        assert_eq!(presence(&direct, &seen(Some(true), Some(5000))).as_deref(), Some(tr("online")));
        assert_eq!(presence(&direct, &seen(Some(false), Some(5000))), Some(trf("last seen {}", &list_time(5000))));
        assert_eq!((presence(&direct, &seen(Some(false), None)), presence(&direct, &seen(None, None))), (None, None));
    }
}
