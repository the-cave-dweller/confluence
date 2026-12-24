//! The folders of the account.
//!
//! A folder names some chats one by one, leaves out others, and takes in the
//! rest by rule: groups, say, unless they are silent. The server sends the
//! rules, and which chats they hold is worked out here, again each time a chat
//! changes. A folder that was shared has no rules, only chats. The first of
//! them all, with every chat, is not told: an interface has it anyway. It keeps
//! its place among the others, which the server wants back in every new order.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::{Chat, Folder};
use grammers_tl_types as tl;
use tl::enums::{DialogFilter as Filter, InputPeer};
use tl::{Deserializable, Serializable};

use crate::link::{Link, explain, is_network};
use crate::peers::{self, Kind, Peer, flag};
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::SideStore;
use crate::{caps, errors, manage, words};

/// How often to ask which folders the server proposes, in milliseconds.
const PROPOSALS_EVERY: i64 = 24 * 3600 * 1000;
/// The first number a folder may have: 0 has every chat, and 1 is the archive.
const FIRST_ID: i32 = 2;
/// What the names of proposals start with, which are no folders yet.
const PROPOSAL: &str = "suggested:";

// Rows of the store's `state`.
const PROPOSALS: &str = "folders_suggested";
const PROPOSALS_ASKED: &str = "folders_suggested_at";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folders {
    /// In their order, the one with every chat among them.
    real: Vec<Filter>,
    proposed: Vec<Filter>,
}

impl Folders {
    /// What the server said last, as it is kept.
    pub fn load(store: &SideStore) -> Self {
        let real = check("reading the folders", store.folders());
        let proposed = check("reading the folders", store.answer(PROPOSALS));
        Folders {
            real: real.iter().filter_map(|body| Filter::from_bytes(body).ok()).collect(),
            proposed: proposed.and_then(|body| Vec::from_bytes(&body).ok()).unwrap_or_default(),
        }
    }

    fn save(&self, store: &SideStore) -> Result<()> {
        let real: Vec<_> = self.real.iter().map(|f| (number(f), f.to_bytes())).collect();
        store.set_folders(&real)?;
        store.set_answer(PROPOSALS, &self.proposed.to_bytes())
    }

    fn find(&self, id: i32) -> Option<&Filter> {
        self.real.iter().find(|f| number(f) == id && !matches!(f, Filter::Default))
    }

    /// Puts a folder in the place of the one with its number, or behind all.
    fn put(&mut self, filter: Filter) {
        match self.real.iter_mut().find(|f| number(f) == number(&filter)) {
            Some(old) => *old = filter,
            None => self.real.push(filter),
        }
    }

    /// Orders them like these numbers. What is not among them goes behind.
    fn sort(&mut self, order: &[i32]) {
        let place = |f: &Filter| order.iter().position(|id| *id == number(f)).unwrap_or(order.len());
        self.real.sort_by_key(place);
    }

    /// The lowest number that none of them has.
    fn free_id(&self) -> i32 {
        (FIRST_ID..).find(|id| self.find(*id).is_none()).unwrap_or(FIRST_ID)
    }

    /// How many there are, the one with every chat aside.
    fn count(&self) -> usize {
        self.real.iter().filter(|f| !matches!(f, Filter::Default)).count()
    }

    /// Those that hold a chat, by their names.
    fn holding(&self, chat: &Facts) -> Vec<String> {
        self.real.iter().filter(|f| contains(f, chat)).map(|f| number(f).to_string()).collect()
    }
}

fn number(filter: &Filter) -> i32 {
    match filter {
        Filter::Default => 0,
        Filter::Filter(f) => f.id,
        Filter::Chatlist(f) => f.id,
    }
}

fn title(filter: &Filter) -> Option<&tl::types::TextWithEntities> {
    let tl::enums::TextWithEntities::Entities(title) = match filter {
        Filter::Default => return None,
        Filter::Filter(f) => &f.title,
        Filter::Chatlist(f) => &f.title,
    };
    Some(title)
}

// Which chats are in it

/// What the rules tell chats apart by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Contact,
    Stranger,
    Group,
    Channel,
    Bot,
}

/// What the rules go by.
#[derive(Clone, Debug)]
struct Facts {
    chat: i64,
    me: i64,
    class: Class,
    muted: bool,
    archived: bool,
    /// Also when the user marked it so.
    unread: bool,
    /// Whether a message that mentions me waits there.
    mentioned: bool,
}

impl Facts {
    fn of(chat: &Chat, peer: &Peer, me: i64) -> Self {
        let class = match peer.kind {
            Kind::User if peer.bot => Class::Bot,
            Kind::User if peer.is(flag::CONTACT) => Class::Contact,
            Kind::User => Class::Stranger,
            Kind::Group | Kind::Supergroup => Class::Group,
            Kind::Channel => Class::Channel,
        };
        Facts {
            chat: peer.id,
            me,
            class,
            muted: chat.muted,
            archived: chat.archived,
            unread: chat.unread > 0 || chat.marked_unread,
            mentioned: chat.mentions > 0,
        }
    }

    fn is(&self, peer: &InputPeer) -> bool {
        let id = match peer {
            InputPeer::PeerSelf => self.me,
            InputPeer::User(p) => p.user_id,
            InputPeer::Chat(p) => -p.chat_id,
            InputPeer::Channel(p) => peers::channel(p.channel_id),
            _ => return false,
        };
        id == self.chat
    }

    fn is_among(&self, peers: &[InputPeer]) -> bool {
        peers.iter().any(|p| self.is(p))
    }
}

/// Whether the rules of a folder take in this sort of chat.
fn selects(filter: &tl::types::DialogFilter, class: Class) -> bool {
    match class {
        Class::Contact => filter.contacts,
        Class::Stranger => filter.non_contacts,
        Class::Group => filter.groups,
        Class::Channel => filter.broadcasts,
        Class::Bot => filter.bots,
    }
}

fn contains(filter: &Filter, chat: &Facts) -> bool {
    match filter {
        // It holds everything, which nobody needs to be told.
        Filter::Default => false,
        Filter::Chatlist(f) => chat.is_among(&f.include_peers) || chat.is_among(&f.pinned_peers),
        Filter::Filter(f) if chat.is_among(&f.exclude_peers) => false,
        Filter::Filter(f) if chat.is_among(&f.include_peers) || chat.is_among(&f.pinned_peers) => true,
        // Whoever is called finds the chat, silent or read as it may be.
        Filter::Filter(f) => {
            selects(f, chat.class)
                && (!f.exclude_muted || !chat.muted || chat.mentioned)
                && (!f.exclude_read || chat.unread || chat.mentioned)
                && (!f.exclude_archived || !chat.archived)
        }
    }
}

/// The folders that hold a chat, from what is written in it.
pub fn holding(shared: &Shared, chat: &Chat, peer: &Peer) -> Vec<String> {
    let folders = lock(&shared.folders).clone();
    if folders.real.is_empty() { Vec::new() } else { folders.holding(&Facts::of(chat, peer, shared.me())) }
}

// Telling the daemon

/// The words for what the rules take in and leave out.
type Rules = [(&'static str, fn(&mut tl::types::DialogFilter) -> &mut bool)];

const TAKES_IN: &Rules = &[
    ("contacts", |f| &mut f.contacts),
    ("strangers", |f| &mut f.non_contacts),
    ("groups", |f| &mut f.groups),
    ("channels", |f| &mut f.broadcasts),
    ("bots", |f| &mut f.bots),
];
const LEAVES_OUT: &Rules = &[
    ("muted", |f| &mut f.exclude_muted),
    ("read", |f| &mut f.exclude_read),
    ("archived", |f| &mut f.exclude_archived),
];

/// The words for the rules that are on.
fn words_of(filter: &tl::types::DialogFilter, rules: &Rules) -> Vec<String> {
    let mut filter = filter.clone();
    rules.iter().filter(|(_, rule)| *rule(&mut filter)).map(|(word, _)| word.to_string()).collect()
}

fn shown(folders: &Folders, account: &str) -> Vec<Folder> {
    let one = |filter: &Filter, id: String, suggested: bool| {
        let (include, exclude) = match filter {
            Filter::Filter(f) => (words_of(f, TAKES_IN), words_of(f, LEAVES_OUT)),
            _ => (Vec::new(), Vec::new()),
        };
        let icon = match filter {
            Filter::Default => return None,
            Filter::Filter(f) => f.emoticon.clone(),
            Filter::Chatlist(f) => f.emoticon.clone(),
        };
        let (account, kind) = (account.to_string(), "folder".to_string());
        let name = title(filter)?.text.clone();
        Some(Folder {
            account,
            id,
            name,
            icon,
            kind,
            editable: !suggested,
            include,
            exclude,
            suggested,
            ..Folder::default()
        })
    };
    let real = folders.real.iter().filter_map(|f| one(f, number(f).to_string(), false));
    let proposed = folders.proposed.iter().enumerate();
    let proposed = proposed.filter_map(|(n, f)| one(f, format!("{PROPOSAL}{n}"), true));
    real.chain(proposed).zip(0..).map(|(folder, position)| Folder { position, ..folder }).collect()
}

/// Tells the daemon which folders there are.
pub fn tell(shared: &Shared) {
    let folders = lock(&shared.folders).clone();
    shared.host.folders(&shared.account, shown(&folders, &shared.account));
}

/// Changes the folders kept here, and shows it.
fn change(shared: &Shared, change: impl FnOnce(&mut Folders)) {
    {
        let mut known = lock(&shared.folders);
        let mut folders = Folders::clone(&known);
        change(&mut folders);
        if folders == **known {
            return;
        }
        check("saving the folders", folders.save(&shared.store));
        *known = Arc::new(folders);
    }
    tell(shared);
    // Each chat says which of them hold it.
    caps::describe_all(shared);
}

/// Takes over what was done to the folders on another device. Returns whether
/// they have to be asked for.
pub fn arrived(shared: &Shared, update: &tl::enums::Update) -> bool {
    use tl::enums::Update as U;
    match update {
        U::DialogFilter(u) => change(shared, |f| match &u.filter {
            Some(filter) => f.put(filter.clone()),
            None => f.real.retain(|f| number(f) != u.id || matches!(f, Filter::Default)),
        }),
        U::DialogFilterOrder(u) => change(shared, |f| f.sort(&u.order)),
        U::DialogFilters => return true,
        _ => {}
    }
    false
}

/// Takes over an answer of the server; `proposed` when it was asked for that
/// too.
fn keep(shared: &Shared, real: Vec<Filter>, proposed: Option<Vec<tl::enums::DialogFilterSuggested>>) {
    change(shared, |f| {
        f.real = real;
        if let Some(proposed) = proposed {
            let filter = |tl::enums::DialogFilterSuggested::Suggested(s)| s.filter;
            f.proposed = proposed.into_iter().map(filter).collect();
        }
    });
}

pub async fn fetch(shared: &Shared, link: &Link) -> Result<()> {
    // An answer from before a change would undo it here.
    let _turn = shared.arranging.lock().await;
    let request = tl::functions::messages::GetDialogFilters {};
    let tl::enums::messages::DialogFilters::Filters(answer) = link.call(&request).await.map_err(explain)?;
    let asked = shared.store.number(PROPOSALS_ASKED)?.unwrap_or(0);
    let mut proposed = None;
    if !(0..PROPOSALS_EVERY).contains(&(now_ms() - asked)) {
        match link.call(&tl::functions::messages::GetSuggestedDialogFilters {}).await {
            Ok(answer) => proposed = Some(answer),
            Err(e) if is_network(&e) => return Err(explain(e)),
            Err(e) => log::info!("[telegram] asking which folders are proposed: {e}"),
        }
        shared.store.set_number(PROPOSALS_ASKED, now_ms())?;
    }
    keep(shared, answer.filters, proposed);
    Ok(())
}

// Changing them

fn update_request(id: i32, filter: Option<&Filter>) -> tl::functions::messages::UpdateDialogFilter {
    tl::functions::messages::UpdateDialogFilter { id, filter: filter.cloned() }
}

/// The number of a folder that is here.
fn known(folders: &Folders, name: &str) -> Result<(i32, Filter)> {
    let filter = name.parse().ok().and_then(|id| Some((id, folders.find(id)?.clone())));
    filter.with_context(|| Refused(words::NO_SUCH_FOLDER.into()))
}

/// The same folder with a chat put into it or taken out. Out of one whose rules
/// would take it in again it has to be kept by name.
fn with_member(filter: &Filter, chat: &Facts, peer: InputPeer, member: bool, room: usize) -> Result<Filter> {
    let mut filter = filter.clone();
    let (include, pinned) = match &mut filter {
        Filter::Default => return Ok(filter),
        Filter::Filter(f) => {
            f.exclude_peers.retain(|p| !chat.is(p));
            if !member && selects(f, chat.class) {
                f.exclude_peers.push(peer.clone());
            }
            (&mut f.include_peers, &mut f.pinned_peers)
        }
        Filter::Chatlist(f) => (&mut f.include_peers, &mut f.pinned_peers),
    };
    if !member {
        include.retain(|p| !chat.is(p));
        pinned.retain(|p| !chat.is(p));
    } else if !chat.is_among(include) && !chat.is_among(pinned) {
        ensure!(include.len() + pinned.len() < room, Refused(words::FOLDER_FULL.into()));
        include.push(peer);
    }
    Ok(filter)
}

/// Puts a chat into a folder or takes it out.
pub async fn set_member(shared: &Shared, link: &Link, chat: i64, folder: &str, member: bool) -> Result<()> {
    let _turn = shared.arranging.lock().await;
    let (id, filter) = known(&lock(&shared.folders).clone(), folder)?;
    let new = member_change(shared, &filter, chat, member)?;
    if new == filter {
        return Ok(());
    }
    manage::agreed(link.call(&update_request(id, Some(&new))).await.map_err(errors::refused)?)?;
    change(shared, |f| f.put(new));
    Ok(())
}

fn member_change(shared: &Shared, filter: &Filter, chat: i64, member: bool) -> Result<Filter> {
    let peer = shared.peer(chat).context(words::CHAT_UNKNOWN)?;
    let shown = shared.host.get_chat(&shared.account, &chat.to_string()).unwrap_or_default();
    let facts = Facts::of(&shown, &peer, shared.me());
    let room = shared.config().pick(shared.is_premium()).chats_in_folder;
    with_member(filter, &facts, shared.input(chat)?, member, room as usize)
}

/// A folder nobody has filled yet.
fn blank(id: i32) -> tl::types::DialogFilter {
    tl::types::DialogFilter {
        contacts: false,
        non_contacts: false,
        groups: false,
        broadcasts: false,
        bots: false,
        exclude_muted: false,
        exclude_read: false,
        exclude_archived: false,
        title_noanimate: false,
        id,
        title: tl::types::TextWithEntities { text: String::new(), entities: Vec::new() }.into(),
        emoticon: None,
        color: None,
        pinned_peers: Vec::new(),
        include_peers: Vec::new(),
        exclude_peers: Vec::new(),
    }
}

/// What the server is to have of a folder once it is what the user wants. Its
/// chats are those it had, or those of the proposal it is made from.
fn edited(folders: &Folders, wanted: &Folder, room: usize) -> Result<Filter> {
    let mut filter = if wanted.id.is_empty() {
        ensure!(folders.count() < room, Refused(words::FOLDERS_FULL.into()));
        let proposal = folders.proposed.iter().find(|f| title(f).is_some_and(|t| t.text == wanted.name));
        let base = proposal.filter(|_| wanted.suggested).cloned();
        base.unwrap_or_else(|| blank(0).into())
    } else {
        known(folders, &wanted.id)?.1
    };
    let name = match title(&filter) {
        // Emoji drawn by somebody stay in a name that stays.
        Some(old) if old.text == wanted.name => old.clone(),
        _ => tl::types::TextWithEntities { text: wanted.name.clone(), entities: Vec::new() },
    };
    match &mut filter {
        Filter::Filter(f) => {
            if wanted.id.is_empty() {
                f.id = folders.free_id();
            }
            (f.title, f.emoticon) = (name.into(), wanted.icon.clone());
            for (rules, on) in [(TAKES_IN, &wanted.include), (LEAVES_OUT, &wanted.exclude)] {
                rules.iter().for_each(|(word, rule)| *rule(f) = on.iter().any(|on| on == word));
            }
            let empty = words_of(f, TAKES_IN).is_empty() && f.include_peers.is_empty() && f.pinned_peers.is_empty();
            ensure!(!empty, Refused(words::FOLDER_EMPTY.into()));
        }
        Filter::Chatlist(f) => {
            let ruled = !wanted.include.is_empty() || !wanted.exclude.is_empty();
            ensure!(!ruled, Refused(words::NO_RULES_IN_SHARED.into()));
            (f.title, f.emoticon) = (name.into(), wanted.icon.clone());
        }
        Filter::Default => {}
    }
    Ok(filter)
}

/// Takes over a folder that was changed or made here.
fn kept(folders: &mut Folders, filter: Filter, made_from: Option<&str>) {
    if let Some(name) = made_from {
        folders.proposed.retain(|f| title(f).is_none_or(|t| t.text != name));
    }
    folders.put(filter);
}

/// Changes a folder, or makes one when it has no number yet. Returns its
/// number.
pub async fn edit(shared: &Shared, link: &Link, wanted: &Folder) -> Result<String> {
    let _turn = shared.arranging.lock().await;
    let room = shared.config().pick(shared.is_premium()).folders;
    let filter = edited(&lock(&shared.folders).clone(), wanted, room as usize)?;
    let id = number(&filter);
    manage::agreed(link.call(&update_request(id, Some(&filter))).await.map_err(errors::refused)?)?;
    let made_from = (wanted.id.is_empty() && wanted.suggested).then_some(wanted.name.as_str());
    change(shared, |f| kept(f, filter, made_from));
    Ok(id.to_string())
}

/// Whether a folder can go just like that. One that somebody else shared goes
/// with a question about its chats, which is not asked here.
fn deletable(folders: &Folders, name: &str) -> Result<i32> {
    let (id, filter) = known(folders, name)?;
    let joined = matches!(&filter, Filter::Chatlist(f) if !f.has_my_invites);
    ensure!(!joined, Refused(words::FOLDER_STAYS.into()));
    Ok(id)
}

/// Deletes a folder. Its chats stay.
pub async fn delete(shared: &Shared, link: &Link, folder: &str) -> Result<()> {
    let _turn = shared.arranging.lock().await;
    let id = deletable(&lock(&shared.folders).clone(), folder)?;
    manage::agreed(link.call(&update_request(id, None)).await.map_err(errors::refused)?)?;
    change(shared, |f| f.real.retain(|f| number(f) != id));
    Ok(())
}

/// The whole order when these come in this one: what is not named goes behind,
/// and the folder with every chat keeps its place.
fn ordered(folders: &Folders, names: &[String]) -> Vec<i32> {
    let mut order: Vec<i32> = Vec::new();
    let named = names.iter().filter_map(|name| name.parse().ok());
    let all = folders.real.iter().map(number).filter(|id| *id != 0);
    for id in named.filter(|id| folders.find(*id).is_some()).chain(all) {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    if let Some(place) = folders.real.iter().position(|f| matches!(f, Filter::Default)) {
        order.insert(place.min(order.len()), 0);
    }
    order
}

pub async fn order(shared: &Shared, link: &Link, names: &[String]) -> Result<()> {
    let _turn = shared.arranging.lock().await;
    let order = ordered(&lock(&shared.folders).clone(), names);
    let request = tl::functions::messages::UpdateDialogFiltersOrder { order: order.clone() };
    manage::agreed(link.call(&request).await.map_err(errors::refused)?)?;
    change(shared, |f| f.sort(&order));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use confluence_core::backend::Host;

    use super::*;
    use crate::link::tests::silent_link;
    use crate::peers::channel;
    use crate::tests::{ANA, Bench, bench};
    use crate::updates::handle;

    fn facts(class: Class) -> Facts {
        Facts { chat: ANA, me: 1, class, muted: false, archived: false, unread: false, mentioned: false }
    }

    fn ana() -> InputPeer {
        tl::types::InputPeerUser { user_id: ANA, access_hash: 50 }.into()
    }

    fn trip() -> InputPeer {
        tl::types::InputPeerChannel { channel_id: 9, access_hash: 90 }.into()
    }

    fn named(id: i32, name: &str) -> tl::types::DialogFilter {
        let title = tl::types::TextWithEntities { text: name.into(), entities: Vec::new() }.into();
        tl::types::DialogFilter { title, ..blank(id) }
    }

    fn list(id: i32, name: &str, include_peers: Vec<InputPeer>) -> tl::types::DialogFilterChatlist {
        let f = named(id, name);
        tl::types::DialogFilterChatlist {
            has_my_invites: true,
            title_noanimate: false,
            id,
            title: f.title,
            emoticon: None,
            color: None,
            pinned_peers: Vec::new(),
            include_peers,
        }
    }

    fn proposal(filter: tl::types::DialogFilter) -> tl::enums::DialogFilterSuggested {
        tl::types::DialogFilterSuggested { filter: filter.into(), description: "why".into() }.into()
    }

    /// Whether a folder of groups with this changed holds a group like this.
    fn holds(rule: impl FnOnce(&mut tl::types::DialogFilter), like: impl FnOnce(&mut Facts)) -> bool {
        let mut filter = tl::types::DialogFilter { groups: true, ..blank(2) };
        rule(&mut filter);
        let mut chat = facts(Class::Group);
        like(&mut chat);
        contains(&filter.into(), &chat)
    }

    #[test]
    fn an_excluded_chat_is_never_in() {
        assert!(!holds(|f| f.exclude_peers = vec![ana()], |_| {}));
        assert!(!holds(|f| (f.exclude_peers, f.include_peers) = (vec![ana()], vec![ana()]), |_| {}));
        assert!(holds(|f| f.exclude_peers = vec![trip()], |_| {}));
    }

    #[test]
    fn a_named_chat_is_always_in() {
        let away = |f: &mut tl::types::DialogFilter| {
            (f.groups, f.exclude_muted, f.exclude_read, f.exclude_archived) = (false, true, true, true);
        };
        let like = |c: &mut Facts| (c.muted, c.archived) = (true, true);
        for pinned in [false, true] {
            let name = |f: &mut tl::types::DialogFilter| {
                away(f);
                *(if pinned { &mut f.pinned_peers } else { &mut f.include_peers }) = vec![ana()];
            };
            assert!(holds(name, like));
        }
        assert!(!holds(away, like));
        // The chat with oneself has a name of its own.
        let me = Facts { chat: 1, ..facts(Class::Stranger) };
        let with_me = tl::types::DialogFilter { include_peers: vec![InputPeer::PeerSelf], ..blank(2) }.into();
        assert!(contains(&with_me, &me) && !contains(&with_me, &facts(Class::Stranger)));
    }

    #[test]
    fn only_the_selected_kinds_are_in() {
        let all = [Class::Contact, Class::Stranger, Class::Group, Class::Channel, Class::Bot];
        for ((_, rule), selected) in TAKES_IN.iter().zip(all) {
            let mut filter = blank(2);
            *rule(&mut filter) = true;
            let filter = filter.into();
            assert_eq!(all.map(|class| contains(&filter, &facts(class))), all.map(|class| class == selected));
        }
        assert!(!contains(&Filter::Default, &facts(Class::Contact)));
    }

    #[test]
    fn silent_chats_stay_out_unless_they_call() {
        assert!(holds(|f| f.exclude_muted = true, |_| {}));
        assert!(!holds(|f| f.exclude_muted = true, |c| (c.muted, c.unread) = (true, true)));
        assert!(holds(|f| f.exclude_muted = true, |c| (c.muted, c.mentioned) = (true, true)));
        assert!(holds(|_| {}, |c| c.muted = true));
    }

    #[test]
    fn read_chats_stay_out_unless_marked_or_called() {
        assert!(!holds(|f| f.exclude_read = true, |_| {}));
        assert!(holds(|f| f.exclude_read = true, |c| c.unread = true));
        assert!(holds(|f| f.exclude_read = true, |c| c.mentioned = true));
        // A mark set by hand counts as unread.
        let peer = Peer { id: channel(9), kind: Kind::Supergroup, ..Peer::default() };
        let marked = Chat { marked_unread: true, ..Chat::default() };
        assert!(Facts::of(&marked, &peer, 1).unread && !Facts::of(&Chat::default(), &peer, 1).unread);
    }

    #[test]
    fn the_archive_stays_out_when_it_is_left_out() {
        assert!(!holds(|f| f.exclude_archived = true, |c| (c.archived, c.mentioned) = (true, true)));
        assert!(holds(|_| {}, |c| c.archived = true));
    }

    impl Bench {
        fn told_folders(&self) -> Vec<Folder> {
            self.host.folders_told().pop().unwrap_or_default()
        }

        fn in_folders(&self, chat: i64) -> Vec<String> {
            self.host.get_chat("", &chat.to_string()).unwrap().folders
        }
    }

    #[tokio::test]
    async fn folders_reach_the_service_in_order() {
        let b = bench("folders");
        let work = tl::types::DialogFilter {
            contacts: true,
            bots: true,
            exclude_read: true,
            emoticon: Some("💼".into()),
            ..named(5, "Work")
        };
        keep(&b.shared, vec![Filter::Default, work.into(), list(3, "Shared", vec![ana()]).into()], None);
        let told = b.told_folders();
        let line = |f: &Folder| (f.id.clone(), f.name.clone(), f.position, f.kind.clone(), f.editable);
        let folder = |id: &str, name: &str, position| (id.into(), name.into(), position, "folder".into(), true);
        assert_eq!(told.iter().map(line).collect::<Vec<_>>(), [folder("5", "Work", 0), folder("3", "Shared", 1)]);
        assert_eq!((told[0].icon.as_deref(), told[0].account.as_str()), (Some("💼"), "tg-1"));
        assert_eq!((told[0].include.join(" "), told[0].exclude.join(" ")), ("contacts bots".into(), "read".into()));
        // The same again is no news, another order and another folder are.
        let same = lock(&b.shared.folders).real.clone();
        keep(&b.shared, same, None);
        assert!(b.host.folders_told().is_empty());
        handle(&b.shared, &tl::types::UpdateDialogFilterOrder { order: vec![3, 0, 5] }.into());
        let names = |b: &Bench| b.told_folders().into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(&b), ["Shared", "Work"]);
        let one = |id, filter: Option<tl::types::DialogFilter>| {
            tl::types::UpdateDialogFilter { id, filter: filter.map(Into::into) }.into()
        };
        handle(&b.shared, &one(2, Some(named(2, "New"))));
        assert_eq!(names(&b), ["Shared", "Work", "New"]);
        handle(&b.shared, &one(5, Some(named(5, "Job"))));
        assert_eq!(names(&b), ["Shared", "Job", "New"]);
        handle(&b.shared, &one(3, None));
        assert_eq!(names(&b), ["Job", "New"]);
        // All of it is there again after a restart.
        assert_eq!(Folders::load(&b.shared.store), *lock(&b.shared.folders).clone());
        assert_eq!(number(&lock(&b.shared.folders).real[0]), 0);
    }

    #[tokio::test]
    async fn a_chat_lists_its_folders() {
        let b = bench("in-folders");
        let forum = channel(9);
        for chat in [ANA, forum] {
            b.shared.store.set_filled(chat).unwrap();
            b.shared.update_chat(chat, |_| {});
        }
        let people = tl::types::DialogFilter { non_contacts: true, ..named(2, "People") };
        let loud = tl::types::DialogFilter { groups: true, exclude_muted: true, ..named(4, "Loud") };
        let both = tl::types::DialogFilter { include_peers: vec![ana(), trip()], ..named(3, "Both") };
        keep(&b.shared, vec![Filter::Default, people.into(), loud.into(), both.into()], None);
        assert_eq!((b.in_folders(ANA).join(" "), b.in_folders(forum).join(" ")), ("2 3".into(), "4 3".into()));
        // They follow whatever changes about the chat.
        b.shared.store.count_waiting(forum, 1, 0).unwrap();
        b.shared.update_chat(forum, |c| c.muted = true);
        assert_eq!(b.in_folders(forum), ["4", "3"]);
        b.shared.store.count_waiting(forum, -1, 0).unwrap();
        b.shared.update_chat(forum, |c| c.muted = true);
        assert_eq!(b.in_folders(forum), ["3"]);
        let ana = Peer { flags: flag::CONTACT, ..b.shared.peer(ANA).unwrap() };
        b.shared.learn_peer(&ana);
        assert_eq!(b.in_folders(ANA), ["3"]);
    }

    #[tokio::test]
    async fn a_proposal_is_marked_and_holds_no_chat() {
        let b = bench("proposal");
        b.shared.update_chat(ANA, |_| {});
        let people = tl::types::DialogFilter { non_contacts: true, ..named(0, "Personal") };
        keep(&b.shared, vec![Filter::Default, named(2, "Mine").into()], Some(vec![proposal(people)]));
        let told = b.told_folders();
        let [mine, proposed] = told.as_slice() else { panic!("{told:?}") };
        assert!(!mine.suggested && mine.editable);
        assert_eq!((proposed.id.as_str(), proposed.name.as_str(), proposed.position), ("suggested:0", "Personal", 1));
        assert!(proposed.suggested && !proposed.editable);
        assert!(b.in_folders(ANA).is_empty());
        // Nor can one be put into it.
        assert!(known(&lock(&b.shared.folders).clone(), "suggested:0").is_err());
        // Not asked for again, they stay what they were.
        keep(&b.shared, vec![named(2, "Mine").into()], None);
        assert_eq!(b.told_folders().len(), 2);
    }

    #[tokio::test]
    async fn adding_a_chat_edits_include_peers() {
        let b = bench("folder-add");
        let filter = tl::types::DialogFilter { exclude_peers: vec![ana(), trip()], ..named(2, "Mine") }.into();
        let new = member_change(&b.shared, &filter, ANA, true).unwrap();
        let expected =
            tl::types::DialogFilter { include_peers: vec![ana()], exclude_peers: vec![trip()], ..named(2, "Mine") };
        assert_eq!(new, expected.into());
        assert_eq!(update_request(2, Some(&new)).filter, Some(new.clone()));
        // It is there already.
        assert_eq!(member_change(&b.shared, &new, ANA, true).unwrap(), new);
        // The chat with oneself goes by another name.
        let Filter::Filter(own) = member_change(&b.shared, &new, 1, true).unwrap() else { panic!("another kind") };
        assert_eq!(own.include_peers, [ana(), InputPeer::PeerSelf]);
        let e = with_member(&new, &facts(Class::Group), ana(), true, 1);
        assert_eq!(e.unwrap(), new);
        let other = Facts { chat: channel(9), ..facts(Class::Group) };
        let e = with_member(&new, &other, trip(), true, 1).unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>().unwrap().0, words::FOLDER_FULL);
    }

    #[tokio::test]
    async fn removing_an_included_chat_excludes_it_when_a_rule_takes_it() {
        let b = bench("folder-remove");
        let remove = |filter: tl::types::DialogFilter| {
            let Filter::Filter(f) = member_change(&b.shared, &filter.into(), ANA, false).unwrap() else { panic!() };
            (f.include_peers, f.pinned_peers, f.exclude_peers)
        };
        let named = || tl::types::DialogFilter { include_peers: vec![ana(), trip()], ..named(2, "Mine") };
        assert_eq!(remove(named()), (vec![trip()], vec![], vec![]));
        // Also when it is not there at the moment: it would come back.
        let ruled = tl::types::DialogFilter { non_contacts: true, exclude_read: true, ..named() };
        assert_eq!(remove(ruled), (vec![trip()], vec![], vec![ana()]));
        let pinned = tl::types::DialogFilter { pinned_peers: vec![ana()], groups: true, ..blank(2) };
        assert_eq!(remove(pinned), (vec![], vec![], vec![]));
    }

    fn wanted(id: &str, name: &str, include: &[&str]) -> Folder {
        let include = include.iter().map(|w| w.to_string()).collect();
        Folder { id: id.into(), name: name.into(), include, ..Folder::default() }
    }

    fn refusal<T>(result: Result<T>) -> String {
        result.err().and_then(|e| e.downcast_ref::<Refused>().map(|r| r.0.clone())).expect("nothing was refused")
    }

    #[tokio::test]
    async fn changes_to_folders_go_one_after_another() {
        let b = bench("folder-turns");
        keep(&b.shared, vec![named(2, "Mine").into()], None);
        let (link, _pool) = silent_link();
        let started = async |change: std::pin::Pin<&mut dyn Future<Output = Result<()>>>| {
            assert!(tokio::time::timeout(Duration::from_millis(50), change).await.is_err());
        };
        {
            let mut first = Box::pin(set_member(&b.shared, &link, ANA, "2", true));
            started(first.as_mut()).await;
            assert_eq!(link.outstanding(), 1);
            // What the others start from would be without the first chat.
            let names = ["2".to_string()];
            let mut second = Box::pin(set_member(&b.shared, &link, channel(9), "2", true));
            let mut third = Box::pin(order(&b.shared, &link, &names));
            let mut fourth = Box::pin(fetch(&b.shared, &link));
            started(second.as_mut()).await;
            started(third.as_mut()).await;
            started(fourth.as_mut()).await;
            assert_eq!(link.outstanding(), 1);
            // The first is over. The next one goes, and only that.
            drop(first);
            assert_eq!(link.outstanding(), 0);
            started(second.as_mut()).await;
            started(third.as_mut()).await;
            assert_eq!(link.outstanding(), 1);
        }
        // Nobody keeps the turn of a change that was given up.
        assert!(b.shared.arranging.try_lock().is_ok());
    }

    #[test]
    fn a_new_folder_takes_the_lowest_free_id() {
        let real = vec![Filter::Default, named(2, "A").into(), named(4, "B").into()];
        let folders = Folders { real, proposed: Vec::new() };
        let new = edited(&folders, &wanted("", "C", &["groups"]), 10).unwrap();
        assert_eq!(new, tl::types::DialogFilter { groups: true, ..named(3, "C") }.into());
        let nothing = Folders::default();
        assert_eq!(number(&edited(&nothing, &wanted("", "C", &["groups"]), 10).unwrap()), 2);
        // The one with every chat does not count.
        assert_eq!(refusal(edited(&folders, &wanted("", "C", &["groups"]), 2)), words::FOLDERS_FULL);
        assert!(edited(&folders, &wanted("", "C", &["groups"]), 3).is_ok());
        assert_eq!(refusal(edited(&folders, &wanted("", "C", &[]), 10)), words::FOLDER_EMPTY);

        // One that is there keeps its number, its chats and what is not shown.
        let known = tl::types::DialogFilter {
            contacts: true,
            exclude_muted: true,
            color: Some(4),
            include_peers: vec![ana()],
            ..named(4, "B")
        };
        let folders = Folders { real: vec![known.clone().into()], proposed: Vec::new() };
        let change =
            Folder { exclude: vec!["archived".into()], icon: Some("🏠".into()), ..wanted("4", "D", &["bots"]) };
        let expected = tl::types::DialogFilter {
            contacts: false,
            bots: true,
            exclude_muted: false,
            exclude_archived: true,
            emoticon: Some("🏠".into()),
            title: named(4, "D").title,
            ..known
        };
        assert_eq!(edited(&folders, &change, 1).unwrap(), expected.into());
        assert_eq!(refusal(edited(&folders, &wanted("7", "D", &["bots"]), 10)), words::NO_SUCH_FOLDER);
    }

    #[tokio::test]
    async fn a_shared_folder_stays_shared() {
        let b = bench("folder-shared");
        let real = vec![list(3, "Shared", vec![ana(), trip()]).into()];
        let folders = Folders { real: real.clone(), proposed: Vec::new() };
        let renamed = Folder { icon: Some("🏠".into()), ..wanted("3", "Ours", &[]) };
        let expected =
            tl::types::DialogFilterChatlist { emoticon: Some("🏠".into()), ..list(3, "Ours", vec![ana(), trip()]) };
        assert_eq!(edited(&folders, &renamed, 10).unwrap(), expected.into());
        for ruled in [wanted("3", "Ours", &["groups"]), Folder { exclude: vec!["read".into()], ..renamed }] {
            assert_eq!(refusal(edited(&folders, &ruled, 10)), words::NO_RULES_IN_SHARED);
        }
        let without = member_change(&b.shared, &real[0], ANA, false).unwrap();
        assert_eq!(without, list(3, "Shared", vec![trip()]).into());
        // Mine may go. One I joined asks about its chats first.
        assert_eq!(deletable(&folders, "3").unwrap(), 3);
        let joined = tl::types::DialogFilterChatlist { has_my_invites: false, ..list(3, "Shared", vec![ana()]) };
        let folders = Folders { real: vec![joined.into()], proposed: Vec::new() };
        assert_eq!(refusal(deletable(&folders, "3")), words::FOLDER_STAYS);
        assert_eq!(refusal(deletable(&folders, "0")), words::NO_SUCH_FOLDER);
    }

    #[test]
    fn a_proposal_becomes_a_folder_with_its_chats() {
        let people = tl::types::DialogFilter {
            contacts: true,
            include_peers: vec![ana()],
            exclude_peers: vec![trip()],
            ..named(0, "Personal")
        };
        let mut folders = Folders { real: vec![Filter::Default], proposed: vec![people.clone().into()] };
        let shown = shown(&folders, "tg-1").pop().unwrap();
        let accepted = Folder { id: String::new(), ..shown };
        let new = edited(&folders, &accepted, 10).unwrap();
        assert_eq!(new, tl::types::DialogFilter { id: 2, ..people }.into());
        // One somebody makes under that name has nothing to do with it.
        let Filter::Filter(own) = edited(&folders, &wanted("", "Personal", &["bots"]), 10).unwrap() else { panic!() };
        assert!(own.include_peers.is_empty());
        kept(&mut folders, new.clone(), Some("Personal"));
        assert_eq!(folders, Folders { real: vec![Filter::Default, new], proposed: Vec::new() });
    }

    #[test]
    fn an_order_is_whole_and_leaves_the_first_one_where_it_is() {
        let of = |real: Vec<Filter>| Folders { real, proposed: Vec::new() };
        let mut folders = of(vec![Filter::Default, named(2, "A").into(), named(3, "B").into(), named(4, "C").into()]);
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let order = ordered(&folders, &names(&["4", "suggested:0", "9", "0", "2"]));
        assert_eq!(order, [0, 4, 2, 3]);
        folders.sort(&order);
        assert_eq!(folders.real.iter().map(number).collect::<Vec<_>>(), order);
        // Where the user has put it behind another one it stays there.
        let folders = of(vec![named(2, "A").into(), Filter::Default, named(3, "B").into()]);
        assert_eq!(ordered(&folders, &names(&["3", "2"])), [3, 0, 2]);
        assert_eq!(ordered(&of(vec![named(2, "A").into()]), &names(&["2"])), [2]);
    }
}
