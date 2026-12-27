//! What the chat list shows: the tab of a network, the toggles beside the
//! tabs, and the account that narrows a tab down.

use confluence_core::model::{Account, AccountState, Chat, ChatKind, InterfaceSettings};
use confluence_core::network::{display_name, effective_network, tab_key};

use crate::i18n::{tr, trf};
use crate::network;

/// The tab with every chat, as the settings call it.
const ALL: &str = "all";
/// With a single network, the toggles are worth their room from this many
/// chats on.
const ENOUGH: usize = 15;

pub fn is_unread(chat: &Chat) -> bool {
    chat.unread > 0 || chat.marked_unread
}

/// The network a chat counts as. `None` while its account is not known.
pub fn network_of(chat: &Chat, accounts: &[Account]) -> Option<String> {
    let account = accounts.iter().find(|a| a.id == chat.account)?;
    Some(effective_network(account.protocol, chat))
}

/// Whether a chat reaches its account through a bridge of another network.
pub fn is_bridged(chat: &Chat, accounts: &[Account]) -> bool {
    let Some(account) = accounts.iter().find(|a| a.id == chat.account) else { return false };
    let own = effective_network(account.protocol, &Chat::default());
    effective_network(account.protocol, chat) != own
}

/// What the user looks at in the chat list.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Choice {
    /// Id of a network; `None` is the tab with all of them.
    pub tab: Option<String>,
    pub unread: bool,
    pub groups: bool,
    /// The one account to show of a tab that several share.
    pub account: Option<String>,
}

impl Choice {
    /// As it was left the last time.
    pub fn remembered(settings: &InterfaceSettings) -> Choice {
        Choice {
            tab: Some(settings.tab.clone()).filter(|tab| !tab.is_empty() && tab != ALL),
            unread: settings.unread_only,
            groups: settings.groups_only,
            account: None,
        }
    }

    /// What the settings have to be told when the user changes `before` into
    /// this. `kept` is what they hold, once that is known. The list may have
    /// gone somewhere by itself since, which goes along: what comes back the
    /// next time is something that was on screen, and not a mixture. The
    /// account is not kept between runs.
    pub fn changes(&self, before: &Choice, kept: Option<&Choice>) -> Option<serde_json::Value> {
        let news = |same: fn(&Choice, &Choice) -> bool| !same(self, before) || !kept.is_some_and(|kept| same(self, kept));
        let mut changes = serde_json::Map::new();
        if news(|a, b| a.tab == b.tab) {
            changes.insert("tab".into(), self.tab.as_deref().unwrap_or(ALL).into());
        }
        if news(|a, b| a.unread == b.unread) {
            changes.insert("unread_only".into(), self.unread.into());
        }
        if news(|a, b| a.groups == b.groups) {
            changes.insert("groups_only".into(), self.groups.into());
        }
        (!changes.is_empty()).then(|| serde_json::json!({ "interface": changes }))
    }

    /// Whether the list has a chat of this network. Archived ones only show
    /// up when searched for. One that `stays` was opened, and does not go
    /// from under the user because it is read by that.
    pub fn shows(&self, chat: &Chat, network: Option<&str>, stays: bool) -> bool {
        !chat.archived && self.in_tab(network) && self.passes(chat, stays)
    }

    fn in_tab(&self, network: Option<&str>) -> bool {
        self.tab.is_none() || self.tab.as_deref() == network
    }

    /// Whether the archive has a chat of this network. The toggles are for the
    /// list, and leave it as it is.
    pub fn archives(&self, chat: &Chat, network: Option<&str>) -> bool {
        chat.archived && self.in_tab(network) && self.is_through(chat)
    }

    /// What the archive has.
    pub fn archived<'a>(&self, chats: impl IntoIterator<Item = &'a Chat>, accounts: &[Account]) -> Archived {
        let mut out = Archived::default();
        for chat in chats.into_iter().filter(|chat| chat.archived) {
            if self.archives(chat, network_of(chat, accounts).as_deref()) {
                out.chats += 1;
                out.unread += usize::from(is_unread(chat));
            }
        }
        out
    }

    fn is_through(&self, chat: &Chat) -> bool {
        self.account.as_ref().is_none_or(|account| *account == chat.account)
    }

    fn passes(&self, chat: &Chat, stays: bool) -> bool {
        self.is_through(chat)
            && (!self.unread || stays || is_unread(chat))
            && (!self.groups || chat.kind == ChatKind::Group)
    }

    /// The same, with as little changed as it takes for the list to have a
    /// chat that was opened from outside of it.
    pub fn revealing(mut self, chat: &Chat, network: Option<&str>, stays: bool) -> Choice {
        if chat.archived {
            return self;
        }
        if !self.in_tab(network) {
            self.tab = None;
            self.account = None;
        }
        if self.account.as_ref().is_some_and(|account| *account != chat.account) {
            self.account = None;
        }
        self.unread &= stays || is_unread(chat);
        self.groups &= chat.kind == ChatKind::Group;
        self
    }

    /// What the list says when it has nothing to show because of a toggle.
    pub fn nothing(&self) -> String {
        let name = self.tab.as_deref().map(display_name);
        match (self.unread, self.groups, name) {
            (true, true, Some(name)) => trf("No unread groups in {}", &name),
            (true, true, None) => tr("No unread groups").to_string(),
            (false, true, Some(name)) => trf("No groups in {}", &name),
            (false, true, None) => tr("No groups").to_string(),
            (_, false, Some(name)) => trf("No unread chats in {}", &name),
            (_, false, None) => tr("No unread chats").to_string(),
        }
    }
}

/// How many chats the archive has, and how many of those are unread, muted
/// ones too.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Archived {
    pub chats: usize,
    pub unread: usize,
}

/// A network with chats in the list.
#[derive(PartialEq, Eq, Debug)]
pub struct Tab {
    pub network: String,
    /// Unread chats that are not muted.
    pub unread: usize,
    /// The accounts with chats of this network.
    pub accounts: Vec<String>,
}

/// What there is to choose from.
#[derive(PartialEq, Eq, Debug, Default)]
pub struct Overview {
    /// In the order they are shown.
    pub tabs: Vec<Tab>,
    /// Unread chats that are not muted, of every network.
    pub unread: usize,
    /// Chats that are not archived.
    chats: usize,
    /// Networks with any chat, an archived one too.
    networks: usize,
}

impl Overview {
    pub fn of<'a>(accounts: &[Account], chats: impl IntoIterator<Item = &'a Chat>) -> Overview {
        let mut out = Overview::default();
        let mut archived: Vec<String> = Vec::new();
        for chat in chats {
            let network = network_of(chat, accounts);
            if chat.archived {
                archived.extend(network);
                continue;
            }
            let counts = usize::from(is_unread(chat) && !chat.muted);
            out.chats += 1;
            out.unread += counts;
            let Some(network) = network else { continue };
            let at = out.tabs.iter().position(|t| t.network == network).unwrap_or_else(|| {
                out.tabs.push(Tab { network, unread: 0, accounts: Vec::new() });
                out.tabs.len() - 1
            });
            let tab = &mut out.tabs[at];
            tab.unread += counts;
            if !tab.accounts.contains(&chat.account) {
                tab.accounts.push(chat.account.clone());
            }
        }
        out.tabs.sort_by_cached_key(|tab| tab_key(&tab.network));
        for tab in &mut out.tabs {
            // In the order they were linked.
            tab.accounts.sort_by_key(|id| accounts.iter().position(|a| a.id == *id));
        }
        archived.retain(|network| !out.tabs.iter().any(|t| t.network == *network));
        archived.sort_unstable();
        archived.dedup();
        out.networks = out.tabs.len() + archived.len();
        out
    }

    /// Whether there is anything to separate.
    pub fn has_tabs(&self) -> bool {
        self.tabs.len() > 1
    }

    pub fn has_toggles(&self) -> bool {
        self.has_tabs() || self.chats >= ENOUGH
    }

    /// The accounts that share a tab, when there are several.
    pub fn sharing(&self, tab: Option<&str>) -> &[String] {
        match self.tabs.iter().find(|t| Some(t.network.as_str()) == tab) {
            Some(tab) if self.has_tabs() && tab.accounts.len() > 1 => &tab.accounts,
            _ => &[],
        }
    }

    /// What is left of a choice: nothing is hidden by a tab or a toggle that
    /// is not there.
    pub fn settle(&self, mut choice: Choice) -> Choice {
        if !self.has_tabs() || !self.tabs.iter().any(|t| Some(&t.network) == choice.tab.as_ref()) {
            choice.tab = None;
        }
        choice.account = choice.account.filter(|account| self.sharing(choice.tab.as_deref()).contains(account));
        choice.unread &= self.has_toggles();
        choice.groups &= self.has_toggles();
        choice
    }

    /// Whether the chats carry the mark of their network. A search finds
    /// chats of all of them, whatever the tab is.
    pub fn marks(&self, choice: &Choice, searching: bool) -> bool {
        if searching {
            return self.networks > 1;
        }
        let tab = choice.tab.as_deref();
        self.has_tabs() && (tab.is_none() || !self.sharing(tab).is_empty())
    }

    /// The tab at a place, from zero, where the one with everything is.
    pub fn at(&self, place: usize) -> Option<Option<String>> {
        match place.checked_sub(1) {
            None => Some(None),
            Some(at) => self.tabs.get(at).map(|t| Some(t.network.clone())),
        }
    }

    /// The tab beside `tab`, and from the last one back to the first.
    pub fn beside(&self, tab: Option<&str>, forward: bool) -> Option<String> {
        let here = self.tabs.iter().position(|t| Some(t.network.as_str()) == tab).map_or(0, |at| at + 1);
        let all = self.tabs.len() + 1;
        let next = if forward { here + 1 } else { here + all - 1 } % all;
        self.at(next).flatten()
    }
}

/// What the header says of the connections: nothing while all is well.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Trouble {
    /// What it is about; empty when it is everything there is.
    pub names: String,
    pub state: &'static str,
}

impl Trouble {
    fn of_all(state: &'static str) -> Trouble {
        Trouble { names: String::new(), state }
    }

    pub fn text(&self) -> String {
        if self.names.is_empty() { self.state.to_string() } else { format!("{}: {}", self.names, self.state) }
    }
}

pub fn trouble(accounts: &[Account]) -> Trouble {
    let is = |state: AccountState| accounts.iter().filter(|a| a.state == state).count();
    let (offline, connecting) = (is(AccountState::Offline), is(AccountState::Connecting));
    if accounts.is_empty() {
        return Trouble::default();
    }
    if offline == accounts.len() {
        return Trouble::of_all(tr("Offline"));
    }
    if offline + connecting == accounts.len() {
        return Trouble::of_all(tr("Connecting…"));
    }
    let mut names: Vec<String> = Vec::new();
    for account in accounts {
        if account.state == AccountState::Offline {
            let name = network::account_name(account);
            // Two accounts of one network are told apart.
            let alone = accounts.iter().filter(|a| network::account_name(a) == name).count() == 1;
            names.push(if alone { name.to_string() } else { format!("{name} ({})", account.label) });
        } else if account.state == AccountState::Online {
            let mut down: Vec<String> = Vec::new();
            for bridge in account.bridges.iter().filter(|b| !b.connected) {
                let name = display_name(&bridge.network);
                if !down.contains(&name) {
                    down.push(name);
                }
            }
            // Its account is named once for all of them.
            if !down.is_empty() {
                names.push(format!("{} ({})", down.join(", "), network::short_label(account, accounts)));
            }
        }
    }
    if names.is_empty() { Trouble::default() } else { Trouble { names: names.join(" · "), state: tr("offline") } }
}

#[cfg(test)]
mod tests {
    use confluence_core::model::{BridgeState, Protocol};

    use super::*;
    use crate::network::tests::account;

    fn chat(account: &str, id: &str, network: &str) -> Chat {
        let network = Some(network.to_string()).filter(|n| !n.is_empty());
        Chat { account: account.into(), id: id.into(), network, ..Chat::default() }
    }

    fn unread(chat: Chat) -> Chat {
        Chat { unread: 2, ..chat }
    }

    fn group(chat: Chat) -> Chat {
        Chat { kind: ChatKind::Group, ..chat }
    }

    /// Two accounts: a WhatsApp one, and one with chats of several networks.
    fn linked() -> [Account; 2] {
        [account("wa", Protocol::Whatsapp), account("mx", Protocol::Matrix)]
    }

    fn chats() -> Vec<Chat> {
        vec![
            chat("mx", "room", ""),
            unread(chat("mx", "noor", "signal")),
            unread(group(chat("mx", "bridged", "carrier-pigeon"))),
            unread(group(chat("mx", "climbing", "whatsapp"))),
            unread(chat("wa", "ana", "")),
            Chat { muted: true, ..unread(group(chat("wa", "loud", ""))) },
            Chat { marked_unread: true, ..chat("wa", "later", "") },
            Chat { archived: true, ..unread(chat("mx", "old", "telegram")) },
        ]
    }

    fn names(overview: &Overview) -> Vec<&str> {
        overview.tabs.iter().map(|t| t.network.as_str()).collect()
    }

    fn shown(choice: &Choice, chats: &[Chat]) -> Vec<String> {
        let accounts = linked();
        chats.iter().filter(|c| choice.shows(c, network_of(c, &accounts).as_deref(), false)).map(|c| c.id.clone()).collect()
    }

    fn at(tab: &str) -> Choice {
        Choice { tab: Some(tab.into()), ..Choice::default() }
    }

    #[test]
    fn the_archive_follows_the_tab_and_not_the_toggles() {
        let accounts = linked();
        let mut chats = chats();
        chats.push(Chat { archived: true, muted: true, ..unread(chat("wa", "put away", "")) });
        chats.push(Chat { archived: true, marked_unread: true, ..chat("mx", "marked", "whatsapp") });
        chats.push(Chat { archived: true, ..chat("mx", "read", "whatsapp") });
        let of = |choice: &Choice| {
            let there = |c: &&Chat| choice.archives(c, network_of(c, &accounts).as_deref());
            let ids: Vec<String> = chats.iter().filter(there).map(|c| c.id.clone()).collect();
            let archived = choice.archived(&chats, &accounts);
            assert_eq!(archived.chats, ids.len());
            (ids, archived.unread)
        };
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        // Muted and marked ones count too, each once.
        assert_eq!(of(&Choice::default()), (ids(&["old", "put away", "marked", "read"]), 3));
        assert_eq!(of(&at("whatsapp")), (ids(&["put away", "marked", "read"]), 2));
        assert_eq!(of(&at("signal")), (Vec::new(), 0));
        let through = Choice { account: Some("mx".into()), unread: true, groups: true, ..at("whatsapp") };
        assert_eq!(of(&through), (ids(&["marked", "read"]), 1));
    }

    #[test]
    fn there_is_a_tab_for_each_network_with_chats() {
        let overview = Overview::of(&linked(), &chats());
        // In the order of the table, one it does not have at the end, and
        // none for a network with nothing but archived chats.
        assert_eq!(names(&overview), ["whatsapp", "matrix", "signal", "carrier-pigeon"]);
        assert!(overview.has_tabs() && overview.has_toggles());
        // The accounts in the order linked, whichever chat came first.
        assert_eq!(overview.sharing(Some("whatsapp")), ["wa", "mx"]);
        assert!(overview.sharing(Some("signal")).is_empty() && overview.sharing(None).is_empty());
    }

    #[test]
    fn a_tab_counts_its_unread_chats_that_are_not_muted() {
        let overview = Overview::of(&linked(), &chats());
        let counts: Vec<usize> = overview.tabs.iter().map(|t| t.unread).collect();
        // One marked by hand counts too, and an archived one does not.
        assert_eq!(counts, [3, 0, 1, 1]);
        assert_eq!(overview.unread, 5);
    }

    #[test]
    fn a_chat_of_an_account_not_known_yet_has_no_tab() {
        let overview = Overview::of(&linked()[1..], &[unread(chat("wa", "ana", "")), chat("mx", "room", "")]);
        assert_eq!(names(&overview), ["matrix"]);
        assert_eq!(overview.unread, 1);
        assert!(Choice::default().shows(&chat("wa", "ana", ""), None, false));
        assert!(!at("whatsapp").shows(&chat("wa", "ana", ""), None, false));
    }

    #[test]
    fn the_tab_and_the_toggles_work_together() {
        let chats = chats();
        let all = Choice::default();
        assert_eq!(shown(&all, &chats).len(), 7);
        assert_eq!(shown(&at("whatsapp"), &chats), ["climbing", "ana", "loud", "later"]);
        // Muted chats are unread as well.
        let unread = Choice { unread: true, ..at("whatsapp") };
        assert_eq!(shown(&unread, &chats), ["climbing", "ana", "loud", "later"]);
        assert_eq!(shown(&Choice { groups: true, ..unread.clone() }, &chats), ["climbing", "loud"]);
        assert_eq!(shown(&Choice { groups: true, account: Some("wa".into()), ..unread }, &chats), ["loud"]);
        assert_eq!(shown(&Choice { unread: true, ..at("matrix") }, &chats), [""; 0]);
        assert_eq!(shown(&Choice { groups: true, ..all.clone() }, &chats), ["bridged", "climbing", "loud"]);
        assert_eq!(shown(&Choice { unread: true, ..all }, &chats).len(), 6);
        // An archived chat is in no tab.
        assert_eq!(shown(&at("telegram"), &chats), [""; 0]);
    }

    #[test]
    fn a_channel_is_no_group() {
        let choice = Choice { groups: true, ..Choice::default() };
        assert!(!choice.shows(&Chat { kind: ChatKind::Channel, ..Chat::default() }, None, false));
    }

    #[test]
    fn a_chat_that_was_opened_stays_when_it_is_read() {
        let unread = Choice { unread: true, ..at("whatsapp") };
        let read = chat("wa", "ana", "");
        assert!(!unread.shows(&read, Some("whatsapp"), false));
        assert!(unread.shows(&read, Some("whatsapp"), true));
        // Being told of it once more changes nothing.
        assert_eq!(unread.clone().revealing(&read, Some("whatsapp"), true), unread);
        assert_eq!(unread.clone().revealing(&read, Some("whatsapp"), false), at("whatsapp"));
        // That is all it is kept for.
        assert!(!unread.shows(&read, Some("signal"), true));
        assert!(!Choice { groups: true, ..unread.clone() }.shows(&read, Some("whatsapp"), true));
        assert!(!Choice { account: Some("mx".into()), ..unread.clone() }.shows(&read, Some("whatsapp"), true));
        assert!(!unread.shows(&Chat { archived: true, ..read }, Some("whatsapp"), true));
    }

    #[test]
    fn what_is_remembered_is_what_changed() {
        let settings = InterfaceSettings { tab: "signal".into(), unread_only: true, ..InterfaceSettings::default() };
        let choice = Choice::remembered(&settings);
        assert_eq!(choice, Choice { unread: true, ..at("signal") });
        assert_eq!(Choice::remembered(&InterfaceSettings::default()), Choice::default());

        let from_there = |next: &Choice| next.changes(&choice, Some(&choice));
        let told = |changes: serde_json::Value| Some(serde_json::json!({ "interface": changes }));
        assert_eq!(from_there(&choice), None);
        let all = Choice { tab: None, ..choice.clone() };
        assert_eq!(from_there(&all), told(serde_json::json!({ "tab": "all" })));
        let groups = Choice { groups: true, unread: false, ..choice.clone() };
        assert_eq!(from_there(&groups), told(serde_json::json!({ "unread_only": false, "groups_only": true })));
        assert_eq!(from_there(&Choice { account: Some("mx".into()), ..choice.clone() }), None);
    }

    #[test]
    fn what_is_remembered_was_on_screen() {
        let told = |changes: serde_json::Value| Some(serde_json::json!({ "interface": changes }));
        // A chat of another tab was opened, and the list went to the tab with
        // everything. Then the user turned a toggle on.
        let (kept, moved) = (at("telegram"), Choice::default());
        let groups = Choice { groups: true, ..Choice::default() };
        assert_eq!(groups.changes(&moved, Some(&kept)), told(serde_json::json!({ "tab": "all", "groups_only": true })));
        // The tab where the list went to, chosen by the user as well.
        assert_eq!(moved.changes(&moved, Some(&kept)), told(serde_json::json!({ "tab": "all" })));
        // Back to the one that is kept: said all the same, since what is held
        // to be kept may be behind.
        assert_eq!(kept.changes(&moved, Some(&kept)), told(serde_json::json!({ "tab": "telegram" })));
        // Nobody knows yet what is kept.
        let all = serde_json::json!({ "tab": "all", "unread_only": false, "groups_only": true });
        assert_eq!(groups.changes(&moved, None), told(all));
    }

    #[test]
    fn a_remembered_tab_that_is_not_there_is_the_one_with_everything() {
        let overview = Overview::of(&linked(), &chats());
        assert_eq!(overview.settle(at("signal")), at("signal"));
        for gone in ["telegram", "slack"] {
            let left = overview.settle(Choice { unread: true, ..at(gone) });
            assert_eq!(left, Choice { unread: true, ..Choice::default() });
        }
        // The last chat of the tab went.
        let mut chats = chats();
        chats.retain(|c| c.id != "noor");
        assert_eq!(Overview::of(&linked(), &chats).settle(at("signal")), Choice::default());
        // An account that does not share the tab narrows nothing down.
        let of = |account: &str, tab: &str| Choice { account: Some(account.into()), ..at(tab) };
        assert_eq!(overview.settle(of("wa", "whatsapp")), of("wa", "whatsapp"));
        assert_eq!(overview.settle(of("gone", "whatsapp")), at("whatsapp"));
        assert_eq!(overview.settle(of("mx", "signal")), at("signal"));
    }

    #[test]
    fn with_one_network_there_is_nothing_to_choose() {
        let of = |count: usize| {
            let chats: Vec<Chat> = (0..count).map(|i| chat("wa", &i.to_string(), "")).collect();
            Overview::of(&linked(), &chats)
        };
        let few = of(14);
        assert!(!few.has_tabs() && !few.has_toggles());
        // Nothing stays hidden by what cannot be seen.
        assert_eq!(few.settle(Choice { unread: true, groups: true, ..at("whatsapp") }), Choice::default());
        let many = of(15);
        assert!(!many.has_tabs() && many.has_toggles());
        let left = many.settle(Choice { unread: true, ..at("whatsapp") });
        assert_eq!(left, Choice { unread: true, ..Choice::default() });
        assert!(!many.marks(&Choice::default(), false) && !many.marks(&Choice::default(), true));
    }

    #[test]
    fn a_chat_opened_from_outside_shows_in_the_list() {
        let accounts = linked();
        let chats = chats();
        let open = |choice: Choice, id: &str| {
            let chat = chats.iter().find(|c| c.id == id).unwrap();
            let network = network_of(chat, &accounts);
            let after = choice.revealing(chat, network.as_deref(), false);
            assert!(chat.archived || after.shows(chat, network.as_deref(), false), "{id}: {after:?}");
            after
        };
        // The tab has it: nothing changes.
        assert_eq!(open(at("signal"), "noor"), at("signal"));
        assert_eq!(open(at("signal"), "ana"), Choice::default());
        // Only what hides it goes.
        let toggled = Choice { unread: true, groups: true, ..at("signal") };
        assert_eq!(open(toggled.clone(), "climbing"), Choice { unread: true, groups: true, ..Choice::default() });
        assert_eq!(open(toggled.clone(), "room"), Choice::default());
        assert_eq!(open(toggled.clone(), "noor"), Choice { unread: true, ..at("signal") });
        let narrowed = Choice { account: Some("mx".into()), ..at("whatsapp") };
        assert_eq!(open(narrowed.clone(), "climbing"), narrowed);
        assert_eq!(open(narrowed, "ana"), at("whatsapp"));
        // No tab has an archived one.
        assert_eq!(open(toggled.clone(), "old"), toggled);
    }

    #[test]
    fn chats_are_marked_where_networks_mix() {
        let overview = Overview::of(&linked(), &chats());
        assert!(overview.marks(&Choice::default(), false));
        assert!(!overview.marks(&at("signal"), false));
        assert!(overview.marks(&at("signal"), true));
        // Two accounts share this one.
        assert!(overview.marks(&at("whatsapp"), false));
        // The other network has archived chats only, which a search finds.
        let mixed = [chat("wa", "ana", ""), Chat { archived: true, ..chat("mx", "old", "") }];
        let overview = Overview::of(&linked(), &mixed);
        assert!(!overview.marks(&Choice::default(), false) && overview.marks(&Choice::default(), true));
    }

    #[test]
    fn a_bridged_chat_is_not_of_its_accounts_own_network() {
        let accounts = linked();
        assert!(is_bridged(&chat("mx", "a", "signal"), &accounts));
        assert!(!is_bridged(&chat("mx", "a", ""), &accounts));
        // Whatever the chat says, that is what the account is.
        assert!(!is_bridged(&chat("wa", "a", "signal"), &accounts));
        assert!(!is_bridged(&chat("gone", "a", "signal"), &accounts));
    }

    #[test]
    fn the_tabs_follow_one_another() {
        let overview = Overview::of(&linked(), &chats());
        assert_eq!(overview.at(0), Some(None));
        assert_eq!(overview.at(1), Some(Some("whatsapp".into())));
        assert_eq!(overview.at(4), Some(Some("carrier-pigeon".into())));
        assert_eq!(overview.at(5), None);
        assert_eq!(overview.beside(None, true).as_deref(), Some("whatsapp"));
        assert_eq!(overview.beside(Some("whatsapp"), true).as_deref(), Some("matrix"));
        assert_eq!(overview.beside(Some("carrier-pigeon"), true), None);
        assert_eq!(overview.beside(None, false).as_deref(), Some("carrier-pigeon"));
        assert_eq!(overview.beside(Some("whatsapp"), false), None);
        assert_eq!(Overview::default().beside(None, true), None);
    }

    #[test]
    fn the_header_tells_what_is_offline() {
        let with = |id: &str, protocol, state| Account { state, ..account(id, protocol) };
        let bridge = |network: &str, connected| BridgeState { network: network.into(), connected, ..BridgeState::default() };
        let off = |names: &str| format!("{names}: {}", tr("offline"));
        let trouble = |accounts: &[Account]| super::trouble(accounts).text();
        assert_eq!(trouble(&[]), "");
        assert_eq!(trouble(&linked()), "");
        let offline = with("wa", Protocol::Whatsapp, AccountState::Offline);
        let connecting = with("tg", Protocol::Telegram, AccountState::Connecting);
        assert_eq!(trouble(std::slice::from_ref(&offline)), tr("Offline"));
        assert_eq!(trouble(std::slice::from_ref(&connecting)), tr("Connecting…"));
        assert_eq!(trouble(&[offline.clone(), connecting.clone()]), tr("Connecting…"));

        let matrix = account("mx", Protocol::Matrix);
        assert_eq!(trouble(&[matrix.clone(), connecting]), "");
        assert_eq!(trouble(&[matrix.clone(), offline.clone()]), off("WhatsApp"));
        let other = account("wa2", Protocol::Whatsapp);
        assert_eq!(trouble(&[matrix.clone(), offline.clone(), other]), off("WhatsApp (wa@example)"));

        // The bridges of an account, by its name, which is said once.
        let bridges = vec![bridge("telegram", true), bridge("whatsapp", false), bridge("discord", false), bridge("whatsapp", false)];
        let beeper = Account { label: "@me:beeper.com".into(), bridges, ..matrix };
        assert_eq!(trouble(std::slice::from_ref(&beeper)), off("WhatsApp, Discord (Beeper)"));
        // What is not of that account stands apart.
        let telegram = with("tg", Protocol::Telegram, AccountState::Offline);
        assert_eq!(trouble(&[telegram, beeper.clone()]), off("Telegram · WhatsApp, Discord (Beeper)"));
        // One that is offline itself knows nothing of them.
        let away = Account { state: AccountState::Offline, ..beeper };
        assert_eq!(trouble(&[away, account("tg", Protocol::Telegram)]), off("Beeper"));
    }

    #[test]
    fn an_empty_list_says_what_was_looked_for() {
        // Without a Spanish locale the source strings come back filled in.
        let unread = Choice { unread: true, ..at("whatsapp") };
        assert_eq!(unread.nothing(), trf("No unread chats in {}", "WhatsApp"));
        assert_eq!(Choice { tab: None, ..unread.clone() }.nothing(), tr("No unread chats"));
        assert_eq!(Choice { groups: true, ..unread.clone() }.nothing(), trf("No unread groups in {}", "WhatsApp"));
        assert_eq!(Choice { groups: true, unread: false, ..unread }.nothing(), trf("No groups in {}", "WhatsApp"));
    }
}
