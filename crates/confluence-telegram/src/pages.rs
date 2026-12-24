//! The page of a chat: who or what it is, what it allows, and what was shared
//! there.
//!
//! Most of it is in the full information, which `info` keeps. The rest takes
//! questions of its own, and is kept for a moment, since a page is asked for
//! again each time something on it changes. When an answer does not come, what
//! was known before stands in for it, or else it is left out: a page without its
//! counts is better than none.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::ids::MessageRef;
use crate::info::{self, Full};
use crate::link::{Link, Pauses, explain};
use crate::manage::is_refusal;
use crate::members::{self, MOST, PAGE_AGE};
use crate::peers::{self, Kind, Peer, ban, flag, forbids};
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::bit;
use crate::{caps, contacts, dialogs, errors, focus, invites, media, origin, updates, words};

/// People on the page itself.
const FIRST: usize = 50;
/// Chats somebody and I are both in.
const COMMON: i32 = 20;
const PINNED: i32 = 50;
/// How long the answers to the smaller questions hold.
const KEPT: Duration = Duration::from_secs(60);
/// Same, when one of them did not come: nobody asks at once again, which only
/// makes a pause of the server longer.
const KEPT_SHORT: Duration = Duration::from_secs(10);
/// How many pages they are remembered of, for when no others come.
const PAGES: usize = 20;
const DAY: i32 = 24 * 60;

// What is asked for apart

/// What a page shows that is not in the full information.
#[derive(Clone, Debug, Default, PartialEq)]
struct Parts {
    shared: Vec<SharedCount>,
    /// Newest first.
    pinned: Vec<String>,
    common: Vec<String>,
    /// The first people of a supergroup or channel; `None` when they are
    /// hidden.
    people: Option<Vec<Member>>,
    /// What I am called in a supergroup or channel.
    my_tag: Option<String>,
}

/// The parts of one page.
struct Known {
    since: Instant,
    /// How long it is shown without asking.
    holds: Duration,
    parts: Parts,
}

/// The parts of the pages that were open last.
#[derive(Default)]
pub struct Kept {
    parts: Mutex<HashMap<i64, Known>>,
    /// Held while they are asked for, so that whoever wants the same waits for
    /// it instead.
    asking: tokio::sync::Mutex<()>,
}

impl Kept {
    fn get(&self, chat: i64) -> Option<Parts> {
        let known = lock(&self.parts);
        known.get(&chat).filter(|k| k.since.elapsed() < k.holds).map(|k| k.parts.clone())
    }

    /// What was known last, however long ago.
    fn last(&self, chat: i64) -> Parts {
        lock(&self.parts).get(&chat).map(|k| k.parts.clone()).unwrap_or_default()
    }

    fn put(&self, chat: i64, parts: &Parts, holds: Duration) {
        let mut known = lock(&self.parts);
        known.insert(chat, Known { since: Instant::now(), holds, parts: parts.clone() });
        if known.len() > PAGES {
            let oldest = known.iter().min_by_key(|(_, k)| k.since).map(|(chat, _)| *chat);
            oldest.and_then(|chat| known.remove(&chat));
        }
    }

    /// Something about the chat is not what it was.
    pub fn outdate(&self, chat: i64) {
        if let Some(known) = lock(&self.parts).get_mut(&chat) {
            known.holds = Duration::ZERO;
        }
    }
}

/// What came of a question. A no of the server is an answer: there is nothing.
/// `None`, with a word in the log, when nobody could say.
fn told<T: Default>(what: &str, answer: Result<T, InvocationError>) -> Option<T> {
    match answer {
        Ok(answer) => Some(answer),
        Err(e) => {
            log::info!("[telegram] a page goes without {what}: {e}");
            is_refusal(&e).then(T::default)
        }
    }
}

/// The people of a page that could not be asked for: whoever was there before.
/// Not hidden is not the same as nobody.
fn people_before(peer: &Peer, full: &Full, before: Option<Vec<Member>>) -> Option<Vec<Member>> {
    people_request(peer, full, 1).map(|_| before.unwrap_or_default())
}

/// The parts of a page without asking anybody.
fn parts_before(shared: &Shared, peer: &Peer, full: &Full) -> Parts {
    let before = shared.pages.last(peer.id);
    Parts { people: people_before(peer, full, before.people), ..before }
}

async fn parts(shared: &Arc<Shared>, peer: &Peer, full: &Full) -> Parts {
    if let Some(parts) = shared.pages.get(peer.id) {
        return parts;
    }
    let _turn = shared.pages.asking.lock().await;
    if let Some(parts) = shared.pages.get(peer.id) {
        return parts;
    }
    let before = parts_before(shared, peer, full);
    let Ok(link) = shared.online() else { return before };
    let (counts, pinned, (people, my_tag), common) = tokio::join!(
        ask_counts(shared, &link, peer.id),
        ask_pinned(shared, &link, peer.id),
        ask_people_and_me(shared, &link, peer, full),
        ask_common(shared, &link, peer),
    );
    let whole = counts.is_some() && pinned.is_some() && people.is_some() && my_tag.is_some() && common.is_some();
    let parts = Parts {
        shared: counts.unwrap_or(before.shared),
        pinned: pinned.unwrap_or(before.pinned),
        common: common.unwrap_or(before.common),
        people: people.unwrap_or(before.people),
        my_tag: my_tag.unwrap_or(before.my_tag),
    };
    shared.pages.put(peer.id, &parts, if whole { KEPT } else { KEPT_SHORT });
    parts
}

// Media, links and files with their counts

fn filter_of(kind: SharedKind) -> tl::enums::MessagesFilter {
    use tl::enums::MessagesFilter as F;
    match kind {
        SharedKind::Media => F::InputMessagesFilterPhotoVideo,
        SharedKind::Documents => F::InputMessagesFilterDocument,
        SharedKind::Links => F::InputMessagesFilterUrl,
        SharedKind::Voice => F::InputMessagesFilterRoundVoice,
        SharedKind::Audio => F::InputMessagesFilterMusic,
        SharedKind::Gifs => F::InputMessagesFilterGif,
        SharedKind::Polls => F::InputMessagesFilterPoll,
    }
}

const KINDS: [SharedKind; 7] = [
    SharedKind::Media,
    SharedKind::Documents,
    SharedKind::Links,
    SharedKind::Voice,
    SharedKind::Audio,
    SharedKind::Gifs,
    SharedKind::Polls,
];

fn counters_request(peer: tl::enums::InputPeer) -> messages::GetSearchCounters {
    let filters = KINDS.map(filter_of).into();
    messages::GetSearchCounters { peer, saved_peer_id: None, top_msg_id: None, filters }
}

/// Adds up the counts of a chat and of the group it was before. What there is
/// none of is left out.
fn counts(answers: &[Vec<tl::enums::messages::SearchCounter>]) -> Vec<SharedCount> {
    let count = |kind: SharedKind| {
        let filter = filter_of(kind);
        let all = answers.iter().flatten().map(|tl::enums::messages::SearchCounter::Counter(c)| c);
        let count = all.filter(|c| c.filter == filter).map(|c| u32::try_from(c.count).unwrap_or(0)).sum();
        SharedCount { kind, count }
    };
    KINDS.into_iter().map(count).filter(|c| c.count > 0).collect()
}

/// The group that a supergroup was, when its messages are part of the chat.
fn before(shared: &Shared, chat: i64) -> Option<tl::enums::InputPeer> {
    check("reading what a group was", origin::before(shared, chat)).map(|(peer, _)| peer)
}

async fn ask_counts(shared: &Shared, link: &Link, chat: i64) -> Option<Vec<SharedCount>> {
    let mut answers = Vec::new();
    for peer in shared.input(chat).ok().into_iter().chain(before(shared, chat)) {
        answers.push(told("its counts", link.call_now(&counters_request(peer)).await)?);
    }
    Some(counts(&answers))
}

fn search(peer: tl::enums::InputPeer, filter: tl::enums::MessagesFilter, from: i32, limit: i32) -> messages::Search {
    messages::Search {
        peer,
        q: String::new(),
        from_id: None,
        saved_peer_id: None,
        saved_reaction: None,
        top_msg_id: None,
        filter,
        min_date: 0,
        max_date: 0,
        offset_id: from,
        add_offset: 0,
        limit,
        max_id: 0,
        min_id: 0,
        hash: 0,
    }
}

/// How many the server has in all of what was asked for.
fn total(answer: &tl::enums::messages::Messages) -> Option<u32> {
    use tl::enums::messages::Messages as M;
    match answer {
        M::Messages(m) => u32::try_from(m.messages.len()).ok(),
        M::Slice(m) => u32::try_from(m.count).ok(),
        M::ChannelMessages(m) => u32::try_from(m.count).ok(),
        M::NotModified(_) => None,
    }
}

/// One page of what was shared: of the chat, or of the group it was before.
#[derive(Clone, Debug, PartialEq)]
struct Ask {
    request: messages::Search,
    old: bool,
}

/// What to ask for next, as the page before said; `None` when a chat has no
/// earlier part.
fn shared_request(
    shared: &Shared,
    chat: i64,
    kind: SharedKind,
    cursor: Option<&str>,
    limit: u32,
) -> Result<Option<Ask>> {
    let cursor = cursor.map(MessageRef::parse).transpose().context(Refused(words::NOT_ACCEPTED.into()))?;
    let (old, from) = cursor.map_or(Ok((false, 0)), MessageRef::filed)?;
    let peer = if old { before(shared, chat) } else { Some(shared.input(chat)?) };
    let limit = limit.clamp(1, 100) as i32;
    Ok(peer.map(|peer| Ask { request: search(peer, filter_of(kind), from, limit), old }))
}

/// Takes a page in, stored like any other messages.
fn take_shared(shared: &Shared, old: bool, answer: tl::enums::messages::Messages) -> Found {
    let total = total(&answer);
    let found = dialogs::take_messages(shared, answer);
    // Of a page that shows nothing there may still be a next one.
    let last = found.iter().map(tl::enums::Message::id).min();
    let next = last.map(|id| if old { MessageRef::Old(id) } else { MessageRef::Plain(id) }.to_string());
    Found { messages: updates::keep_found(shared, &found, false), next, total, ..Found::default() }
}

/// A page of what was shared in a chat, newest first.
pub async fn shared_page(
    shared: &Shared,
    chat: i64,
    kind: SharedKind,
    cursor: Option<&str>,
    limit: u32,
) -> Result<Found> {
    ensure!(shared.knows_chat(chat), Refused(words::CHAT_UNKNOWN.into()));
    let mut page = Found::default();
    let mut next = shared_request(shared, chat, kind, cursor, limit)?;
    while let Some(ask) = next.take() {
        let answer = shared.online()?.call(&ask.request).await.map_err(errors::refused)?;
        page = take_shared(shared, ask.old, answer);
        if page.next.is_none() && !ask.old {
            // The chat goes on with the group it was before.
            next = shared_request(shared, chat, kind, Some("g0"), limit)?;
        }
    }
    // One part does not know of the other.
    let kept = shared.pages.get(chat).and_then(|parts| parts.shared.into_iter().find(|c| c.kind == kind));
    page.total = kept.map(|c| c.count).or(page.total.filter(|_| before(shared, chat).is_none()));
    Ok(page)
}

// Pinned messages

/// Stores the pinned messages of a chat and shows the newest above it. Returns
/// their ids, newest first.
fn take_pinned(shared: &Shared, chat: i64, answer: tl::enums::messages::Messages) -> Vec<String> {
    let mut found = dialogs::take_messages(shared, answer);
    found.sort_by_key(|m| std::cmp::Reverse(m.id()));
    let ids: Vec<String> = updates::keep_found(shared, &found, true).into_iter().map(|m| m.id).collect();
    if found.len() < PINNED as usize {
        // Those are all. Others were taken off while nobody was here.
        let known = check("reading the pinned messages", shared.store.flagged(chat, bit::PINNED));
        let over = |id: &MessageRef| matches!(id, MessageRef::Plain(_)) && !ids.contains(&id.to_string());
        for id in known.into_iter().filter(over) {
            check("saving a pinned message", shared.store.set_flag(chat, id, bit::PINNED, false));
            updates::change(shared, chat, id, |m| m.pinned = false);
        }
    }
    shared.update_known_chat(chat, |c| {
        c.pinned_message = ids.first().cloned().or(updates::pinned_before(c.pinned_message.take()));
    });
    ids
}

/// Asks which messages of a chat are pinned.
pub async fn find_pinned(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    let Some(peer) = shared.input(chat).ok().filter(|_| shared.knows_chat(chat)) else { return Ok(()) };
    let request = search(peer, tl::enums::MessagesFilter::InputMessagesFilterPinned, 0, PINNED);
    take_pinned(shared, chat, link.call_now(&request).await.map_err(explain)?);
    Ok(())
}

async fn ask_pinned(shared: &Shared, link: &Link, chat: i64) -> Option<Vec<String>> {
    // What is found puts a chat on the list, which only looking at it must not.
    let Some(peer) = shared.input(chat).ok().filter(|_| shared.knows_chat(chat)) else { return Some(Vec::new()) };
    let request = search(peer, tl::enums::MessagesFilter::InputMessagesFilterPinned, 0, PINNED);
    let answer = link.call_now(&request).await;
    told("its pinned messages", answer.map(|answer| take_pinned(shared, chat, answer)))
}

// People

fn common_request(peer: &Peer) -> Option<messages::GetCommonChats> {
    let person = peer.kind == Kind::User && !peer.bot && !peer.me && !peer.is(flag::DELETED);
    let user_id = peer.input_user().filter(|_| person)?;
    Some(messages::GetCommonChats { user_id, max_id: 0, limit: COMMON })
}

fn take_common(shared: &Shared, answer: &tl::enums::messages::Chats) -> Vec<String> {
    let chats = match answer {
        tl::enums::messages::Chats::Chats(a) => &a.chats,
        tl::enums::messages::Chats::Slice(a) => &a.chats,
    };
    shared.learn(&[], chats);
    chats.iter().filter_map(peers::from_chat).map(|p| p.id.to_string()).collect()
}

async fn ask_common(shared: &Shared, link: &Link, peer: &Peer) -> Option<Vec<String>> {
    let Some(request) = common_request(peer) else { return Some(Vec::new()) };
    let answer = link.call_now(&request).await;
    told("the groups in common", answer.map(|answer| take_common(shared, &answer)))
}

/// What to ask for to show the people of a supergroup or channel; `None` when
/// they are hidden from me.
fn people_request(peer: &Peer, full: &Full, limit: u32) -> Option<channels::GetParticipants> {
    let listed = matches!(peer.kind, Kind::Supergroup | Kind::Channel) && caps::sees_members(peer, Some(full));
    let recent = tl::enums::ChannelParticipantsFilter::ChannelParticipantsRecent;
    Some(members::list_request(peer.input_channel().filter(|_| listed)?, recent, 0, limit))
}

fn take_people(
    shared: &Shared,
    asked: &channels::GetParticipants,
    answer: &tl::enums::channels::ChannelParticipants,
) -> Vec<Member> {
    let mut people = members::take_list(shared, asked, answer).members;
    members::sort(&mut people);
    people
}

/// The first people; `None` when they are hidden from me.
async fn ask_people(
    shared: &Shared,
    link: &Link,
    peer: &Peer,
    full: &Full,
    limit: u32,
) -> Result<Option<Vec<Member>>, InvocationError> {
    let Some(request) = people_request(peer, full, limit) else { return Ok(None) };
    let answer = info::carefully(shared, link, &request, Pauses::Told).await;
    let answer = members::unless_hidden(answer).inspect_err(|e| {
        log::info!("[telegram] a page goes without its members: {e}");
    })?;
    Ok(answer.map(|answer| take_people(shared, &request, &answer)))
}

/// What I am called there. In a large supergroup I am rarely among the first
/// people, and where they are hidden never. `None` when nobody could say.
async fn ask_my_tag(shared: &Shared, link: &Link, peer: &Peer, people: &[Member]) -> Option<Option<String>> {
    if let Some(me) = people.iter().find(|m| m.me) {
        return Some(me.tag.clone());
    }
    let has_tags = peer.kind == Kind::Supergroup && !peer.is_out();
    let Some(request) = members::present_request(shared, peer.id, shared.me()).ok().filter(|_| has_tags) else {
        return Some(None);
    };
    let answer = info::carefully(shared, link, &request, Pauses::Told).await;
    let me = members::take_present(shared, answer);
    told("my tag", me.map(|me| me.and_then(|me| members::member(shared, &me).tag)))
}

/// Both, one after the other: the second is often in the first.
async fn ask_people_and_me(
    shared: &Shared,
    link: &Link,
    peer: &Peer,
    full: &Full,
) -> (Option<Option<Vec<Member>>>, Option<Option<String>>) {
    let people = ask_people(shared, link, peer, full, FIRST as u32).await.ok();
    let first = people.as_ref().and_then(Option::as_deref).unwrap_or_default();
    let my_tag = ask_my_tag(shared, link, peer, first).await;
    (people, my_tag)
}

// The page

fn some(text: &str) -> Option<String> {
    Some(text.to_string()).filter(|t| !t.is_empty())
}

fn count(n: i32) -> Option<u32> {
    u32::try_from(n).ok()
}

/// "1990-05-31", or "--05-31" without the year.
fn birthday(day: &tl::enums::Birthday) -> String {
    let tl::enums::Birthday::Birthday(b) = day;
    match b.year {
        Some(year) => format!("{year:04}-{:02}-{:02}", b.month, b.day),
        None => format!("--{:02}-{:02}", b.month, b.day),
    }
}

/// When a business is open: one line for each day it is, in its own time.
fn hours(open: &tl::enums::BusinessWorkHours) -> Option<String> {
    let tl::enums::BusinessWorkHours::Hours(open) = open;
    let mut days: [Vec<String>; 7] = Default::default();
    let clock = |minute: i32| format!("{:02}:{:02}", minute / 60, minute % 60);
    for tl::enums::BusinessWeeklyOpen::Open(span) in &open.weekly_open {
        let (mut start, end) = (span.start_minute.max(0), span.end_minute.min(8 * DAY));
        while start < end {
            let midnight = (start / DAY + 1) * DAY;
            // A night belongs to the day it begins on. Longer than a day is
            // several.
            let stop = if end - start <= DAY { end } else { midnight };
            let until = if stop > midnight { stop - midnight } else { stop - (midnight - DAY) };
            days[(start / DAY % 7) as usize].push(format!("{}–{}", clock(start % DAY), clock(until)));
            start = stop;
        }
    }
    let lines = words::DAYS.iter().zip(&days).filter(|(_, spans)| !spans.is_empty());
    let lines: Vec<String> = lines.map(|(day, spans)| words::fill(day, spans.join(", "))).collect();
    some(&lines.join("\n"))
}

fn business(full: &tl::types::UserFull) -> Vec<InfoRow> {
    let address = full.business_location.as_ref().map(|tl::enums::BusinessLocation::Location(l)| l.address.clone());
    let rows = [
        ("birthday", full.birthday.as_ref().map(birthday)),
        ("hours", full.business_work_hours.as_ref().and_then(hours)),
        ("address", address.filter(|a| !a.is_empty())),
    ];
    rows.into_iter().filter_map(|(key, value)| Some(InfoRow { key: key.into(), value: value? })).collect()
}

/// What I am there. An admin's own rights say what he may.
fn my_role(peer: &Peer) -> MemberRole {
    if peer.kind == Kind::User {
        MemberRole::default()
    } else if forbids(peer.banned, ban::VIEW) {
        MemberRole::Banned
    } else if peer.is_out() {
        MemberRole::Left
    } else if peer.is(flag::CREATOR) {
        MemberRole::Owner
    } else if peer.admin.is_some() {
        MemberRole::Admin
    } else if peer.banned.is_some_and(|bans| bans != 0) {
        MemberRole::Restricted
    } else {
        MemberRole::Member
    }
}

fn allowed_reactions(allowed: Option<&tl::enums::ChatReactions>) -> Vec<String> {
    use tl::enums::ChatReactions as R;
    match allowed {
        None | Some(R::None) => Vec::new(),
        Some(R::All(_)) => vec!["*".into()],
        Some(R::Some(some)) => some.reactions.iter().filter_map(caps::name_of_reaction).collect(),
    }
}

/// The settings that a chat of this kind has. `premium`: whether I may protect
/// the chat with a person.
fn settings(peer: &Peer, full: Option<&Full>, premium: bool) -> ChatSettings {
    let disappearing = full.map(|full| full.ttl().unwrap_or(0));
    if peer.kind == Kind::User {
        let protect = match full {
            Some(Full::User(u)) if u.noforwards_my_enabled || u.noforwards_peer_enabled => Some(true),
            Some(Full::User(_)) if premium && !peer.bot && !peer.me => Some(false),
            _ => None,
        };
        return ChatSettings { disappearing, protect, ..ChatSettings::default() };
    }
    let (channel, supergroup) = (peer.kind == Kind::Channel, peer.kind == Kind::Supergroup);
    let who = |bans: u32| if forbids(peer.default_banned, bans) { Who::Admins } else { Who::Everyone };
    let of_channel = match full {
        Some(Full::Channel(c)) => Some(c),
        _ => None,
    };
    let reactions = full.map(|full| match full {
        Full::Chat(c) => allowed_reactions(c.available_reactions.as_ref()),
        Full::Channel(c) => allowed_reactions(c.available_reactions.as_ref()),
        Full::User(_) => Vec::new(),
    });
    let slow_mode = of_channel.map(|c| c.slowmode_seconds.and_then(count).unwrap_or(0));
    ChatSettings {
        send: (!channel).then(|| who(ban::PLAIN)),
        edit_info: (!channel).then(|| who(ban::CHANGE_INFO)),
        add_members: (!channel).then(|| who(ban::INVITE)),
        approval: supergroup.then(|| peer.is(flag::JOIN_REQUEST)),
        slow_mode: slow_mode.filter(|_| supergroup),
        disappearing,
        history_for_new: of_channel.filter(|_| supergroup).map(|c| !c.hidden_prehistory),
        protect: Some(peer.is(flag::PROTECTED)),
        member_rights: (!channel).then(|| members::left(peer.default_banned.unwrap_or(0))),
        reactions,
        signatures: channel.then(|| peer.is(flag::SIGNATURES)),
        topics: supergroup.then(|| peer.is(flag::FORUM)),
        public_name: (supergroup || channel).then(|| peer.username.clone().unwrap_or_default()),
        ..ChatSettings::default()
    }
}

/// What the page of any chat has, whatever is known of it.
fn page(shared: &Shared, peer: &Peer, full: Option<&Full>, parts: Parts) -> ChatInfo {
    let name = |n: &peers::Name| PublicName { name: n.name.clone(), active: n.active, main: n.main };
    let base = ChatInfo {
        account: shared.account.clone(),
        chat: peer.id.to_string(),
        name: shared.chat_name(peer),
        username: peer.username.clone(),
        link: peer.username.as_ref().map(|name| format!("https://t.me/{name}")),
        names: peer.names.iter().map(name).collect(),
        my_role: my_role(peer),
        settings: settings(peer, full, shared.is_premium()),
        shared: parts.shared,
        pinned: parts.pinned,
        common: parts.common,
        // Nothing here is secret from the server.
        encryption: Some(Encryption { kind: "transport".into(), ..Encryption::default() }),
        ..ChatInfo::default()
    };
    match (peer.kind, full) {
        (Kind::User, Some(Full::User(full))) => person_page(shared, peer, Some(full), base),
        (Kind::User, _) => person_page(shared, peer, None, base),
        (_, full) => group_page(shared, peer, full, parts.people, ChatInfo { my_tag: parts.my_tag, ..base }),
    }
}

fn person_page(shared: &Shared, peer: &Peer, full: Option<&tl::types::UserFull>, base: ChatInfo) -> ChatInfo {
    let contact = peer.is(flag::CONTACT);
    let told = caps::has_presence(shared, peer) && !peer.is(flag::DELETED);
    let bot = full.and_then(|u| u.bot_info.as_ref()).filter(|_| peer.bot);
    let about = match bot {
        Some(tl::enums::BotInfo::Info(bot)) => bot.description.as_deref(),
        None => full.and_then(|u| u.about.as_deref()),
    };
    let note = full.and_then(|u| u.note.as_ref()).map(|tl::enums::TextWithEntities::Entities(note)| &note.text);
    let mine = |part: &Option<String>| part.clone().filter(|_| contact);
    ChatInfo {
        phone: peer.phone.clone(),
        about: about.and_then(some),
        in_contacts: (!peer.me).then_some(contact),
        first_name: mine(&peer.first),
        last_name: mine(&peer.last),
        note: note.filter(|_| contact).and_then(|note| some(note)),
        presence: peer.status.filter(|_| told).map(|status| focus::presence(status, now_ms())),
        business: full.map(business).unwrap_or_default(),
        common_count: full.filter(|_| told).and_then(|u| count(u.common_chats_count)),
        ..base
    }
}

/// `people`: the first ones, of a supergroup or channel.
fn group_page(
    shared: &Shared,
    peer: &Peer,
    full: Option<&Full>,
    people: Option<Vec<Member>>,
    base: ChatInfo,
) -> ChatInfo {
    let mut page = ChatInfo {
        members: peer.members.and_then(count),
        created: peer.created.map(|at| i64::from(at) * 1000),
        my_rights: members::admin_names(peer.admin.filter(|_| !peer.is_out()).unwrap_or(0)),
        main_link: full.and_then(|full| invites::kept_link(shared, full)),
        ..base
    };
    match full {
        Some(Full::Chat(c)) => {
            page.about = some(&c.about);
            page.requests = c.requests_pending.and_then(count);
            if let Some(all) = members::all_of_group(shared, c) {
                page.members = Some(all.len() as u32);
                page.admins = Some(all.iter().filter(|m| m.admin).count() as u32);
                page.online = Some(focus::online(shared, &caps::members(c)));
                page.my_tag = all.iter().find(|m| m.me).and_then(|me| me.tag.clone());
                page.first_members = Some(all.into_iter().take(FIRST).collect());
            }
        }
        Some(Full::Channel(c)) => {
            page.about = some(&c.about);
            page.members = c.participants_count.and_then(count).or(page.members);
            page.admins = c.admins_count.and_then(count);
            page.online = c.online_count.and_then(count);
            page.requests = c.requests_pending.and_then(count);
            page.first_members = people;
            // A channel has a group to talk about it, and the group its channel.
            let linked = c.linked_chat_id.map(|id| peers::channel(id).to_string());
            if peer.kind == Kind::Channel {
                page.children = linked.into_iter().collect();
            } else {
                page.parent = linked;
            }
        }
        _ => {}
    }
    page
}

/// The page of a chat from what is here, for a look at one I may not be in.
pub fn short(shared: &Shared, chat: i64) -> ChatInfo {
    let peer = shared.peer(chat).unwrap_or_else(|| Peer { id: chat, ..Peer::default() });
    let full = info::kept(shared, chat).map(|(full, _)| full);
    let people = full.as_ref().and_then(|full| parts_before(shared, &peer, full).people);
    let parts = Parts { people, ..Parts::default() };
    ChatInfo { picture: media::avatar(shared, &peer), ..page(shared, &peer, full.as_ref(), parts) }
}

/// The full information, or an old copy when there is no other.
async fn full_or_old(shared: &Arc<Shared>, chat: i64) -> Result<Full> {
    let answer = info::full(shared, chat, PAGE_AGE).await;
    answer.or_else(|e| match info::kept(shared, chat) {
        Some((full, _)) => {
            log::info!("[telegram] a page shows what was known before: {e:#}");
            Ok(full)
        }
        None => Err(e),
    })
}

/// The page of a chat.
pub async fn chat_info(shared: &Arc<Shared>, chat: i64) -> Result<ChatInfo> {
    let known = || shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()));
    let full = match full_or_old(shared, chat).await {
        // One I was put out of says nothing any more.
        Err(_) if known()?.is_out() => return Ok(short(shared, chat)),
        full => full?,
    };
    // The answer may have told more of it.
    let peer = known()?;
    let parts = parts(shared, &peer, &full).await;
    let picture = media::picture(shared, &peer);
    Ok(ChatInfo { picture, ..page(shared, &peer, Some(&full), parts) })
}

/// The few lines about a chat for those who do not know its page.
fn details(shared: &Shared, peer: &Peer, full: &Full, people: Option<Vec<Member>>) -> ChatDetails {
    let page = page(shared, peer, Some(full), Parts { people, ..Parts::default() });
    let mut members = match full {
        Full::Chat(c) => members::all_of_group(shared, c),
        _ => page.first_members,
    }
    .unwrap_or_default();
    members.truncate(MOST as usize);
    let presence = page.presence.unwrap_or_default();
    ChatDetails {
        account: page.account,
        chat: page.chat,
        topic: page.about,
        member_count: page.members,
        members,
        address: contacts::address_of(peer).filter(|_| peer.kind == Kind::User),
        online: presence.online,
        last_seen: presence.last_seen,
    }
}

pub async fn chat_details(shared: &Arc<Shared>, chat: i64) -> Result<ChatDetails> {
    let full = full_or_old(shared, chat).await?;
    let peer = shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()))?;
    let people = match shared.online() {
        Ok(link) => ask_people(shared, &link, &peer, &full, MOST).await.ok(),
        Err(_) => None,
    };
    let people = people.unwrap_or_else(|| parts_before(shared, &peer, &full).people);
    Ok(details(shared, &peer, &full, people))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use confluence_core::backend::Host;
    use tl::Serializable;

    use super::*;
    use crate::link::tests::{is_a, rpc, scripted};
    use crate::members::testing::{admin, creator, page as people_page, plain};
    use crate::peers::{channel, right};
    use crate::store::Origin;
    use crate::tests::{
        ANA, Bench, GROUP, ME, bench, channel_full, chat_full, group, in_group, supergroup, text, user, user_full,
    };

    const HOUR: i32 = 60;

    fn of_user(change: impl FnOnce(&mut tl::types::UserFull)) -> Full {
        let mut full = user_full(ANA);
        change(&mut full);
        Full::User(Box::new(full))
    }

    fn of_channel(change: impl FnOnce(&mut tl::types::ChannelFull)) -> Full {
        let mut full = channel_full(9);
        change(&mut full);
        Full::Channel(Box::new(full))
    }

    fn shown(b: &Bench, id: i64, full: &Full, parts: Parts) -> ChatInfo {
        page(&b.shared, &b.shared.peer(id).unwrap(), Some(full), parts)
    }

    fn peer(b: &Bench, id: i64) -> Peer {
        b.shared.peer(id).unwrap()
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    // A person

    fn ana() -> tl::types::User {
        let mut ana = user(ANA, "Ana");
        (ana.last_name, ana.username) = (Some("Ruiz".into()), Some("ana_r".into()));
        (ana.phone, ana.contact) = (Some("34600111222".into()), true);
        ana.status = Some(tl::types::UserStatusOffline { was_online: 1_700_000_000 }.into());
        ana
    }

    #[tokio::test]
    async fn the_page_of_a_person() {
        let b = bench("page-person");
        b.shared.learn(&[ana().into()], &[]);
        let full = of_user(|u| {
            u.about = Some("Climbing".into());
            u.common_chats_count = 3;
            u.birthday = Some(tl::types::Birthday { day: 31, month: 5, year: Some(1990) }.into());
            u.ttl_period = Some(86_400);
        });
        let count = SharedCount { kind: SharedKind::Links, count: 4 };
        let parts = Parts {
            shared: vec![count],
            pinned: strings(&["12", "7"]),
            common: vec![GROUP.to_string()],
            ..Parts::default()
        };
        let expected = ChatInfo {
            account: "tg-1".into(),
            chat: "5".into(),
            name: "Ana Ruiz".into(),
            phone: Some("+34600111222".into()),
            username: Some("ana_r".into()),
            about: Some("Climbing".into()),
            business: vec![InfoRow { key: "birthday".into(), value: "1990-05-31".into() }],
            link: Some("https://t.me/ana_r".into()),
            in_contacts: Some(true),
            first_name: Some("Ana".into()),
            last_name: Some("Ruiz".into()),
            presence: Some(Presence { last_seen: Some(1_700_000_000_000), online: Some(false), about: None }),
            settings: ChatSettings { disappearing: Some(86_400), ..ChatSettings::default() },
            common: vec!["-20".into()],
            common_count: Some(3),
            shared: vec![count],
            pinned: strings(&["12", "7"]),
            encryption: Some(Encryption { kind: "transport".into(), ..Encryption::default() }),
            ..ChatInfo::default()
        };
        assert_eq!(shown(&b, ANA, &full, parts), expected);
    }

    #[tokio::test]
    async fn a_bot_has_no_presence() {
        let b = bench("page-bot");
        let bot = tl::types::User { bot: true, ..ana() };
        b.shared.learn(&[bot.into()], &[]);
        let info = tl::types::BotInfo {
            has_preview_medias: false,
            user_id: Some(ANA),
            description: Some("Tells the time".into()),
            description_photo: None,
            description_document: None,
            commands: None,
            menu_button: None,
            privacy_policy_url: None,
            app_settings: None,
            verifier_settings: None,
        };
        let full = of_user(|u| (u.bot_info, u.common_chats_count) = (Some(info.into()), 2));
        let page = shown(&b, ANA, &full, Parts::default());
        assert_eq!((page.presence, page.common_count, page.about.as_deref()), (None, None, Some("Tells the time")));
        assert!(common_request(&peer(&b, ANA)).is_none());
    }

    #[tokio::test]
    async fn a_hidden_number_is_none() {
        let b = bench("page-number");
        b.shared.learn(&[tl::types::User { phone: None, contact: false, ..ana() }.into()], &[]);
        let page = shown(&b, ANA, &of_user(|_| {}), Parts::default());
        assert_eq!((page.phone, page.about, page.in_contacts), (None, None, Some(false)));
        // What I call somebody is of my address book.
        assert_eq!((page.first_name, page.last_name), (None, None));
    }

    #[tokio::test]
    async fn one_public_name_is_no_list() {
        let b = bench("page-names");
        b.shared.learn(&[ana().into()], &[]);
        assert!(shown(&b, ANA, &of_user(|_| {}), Parts::default()).names.is_empty());
        let one = |name: &str, active: bool, editable: bool| {
            let username = name.to_string();
            tl::types::Username { username, active, editable, deletable: false, expired: false }.into()
        };
        let several = vec![one("ana_r", true, true), one("ana", true, false), one("anita", false, false)];
        let mut ana = ana();
        (ana.username, ana.usernames) = (None, Some(several));
        b.shared.learn(&[ana.into()], &[]);
        let page = shown(&b, ANA, &of_user(|_| {}), Parts::default());
        let names: Vec<_> = page.names.iter().map(|n| (n.name.as_str(), n.active, n.main)).collect();
        assert_eq!(names, [("ana_r", true, true), ("ana", true, false), ("anita", false, false)]);
        assert_eq!(page.link.as_deref(), Some("https://t.me/ana_r"));
    }

    #[tokio::test]
    async fn a_note_is_on_the_page_of_a_contact() {
        let b = bench("page-note");
        let note = tl::types::TextWithEntities { text: "Met in Lugo".into(), entities: Vec::new() };
        let full = of_user(|u| u.note = Some(note.into()));
        b.shared.learn(&[ana().into()], &[]);
        assert_eq!(shown(&b, ANA, &full, Parts::default()).note.as_deref(), Some("Met in Lugo"));
        b.shared.learn(&[tl::types::User { contact: false, ..ana() }.into()], &[]);
        assert_eq!(shown(&b, ANA, &full, Parts::default()).note, None);
    }

    #[test]
    fn a_business_is_open_in_lines_of_days() {
        let told = |spans: &[(i32, i32)]| {
            let one = |(start_minute, end_minute): &(i32, i32)| {
                tl::types::BusinessWeeklyOpen { start_minute: *start_minute, end_minute: *end_minute }.into()
            };
            let weekly_open = spans.iter().map(one).collect();
            let timezone_id = "Europe/Madrid".to_string();
            hours(&tl::types::BusinessWorkHours { open_now: false, timezone_id, weekly_open }.into())
        };
        let tuesday = DAY;
        let split = [(9 * HOUR, 14 * HOUR), (16 * HOUR, 20 * HOUR + 30), (tuesday + 22 * HOUR, tuesday + 26 * HOUR)];
        assert_eq!(told(&split).as_deref(), Some("Monday: 09:00–14:00, 16:00–20:30\nTuesday: 22:00–02:00"));
        // Always is every day from end to end.
        let always = told(&[(0, 7 * DAY)]).unwrap();
        assert_eq!((always.lines().count(), always.lines().next()), (7, Some("Monday: 00:00–24:00")));
        assert_eq!(told(&[(6 * DAY + 23 * HOUR, 7 * DAY + HOUR)]).as_deref(), Some("Sunday: 23:00–01:00"));
        assert_eq!(told(&[]), None);
        let day = |year| birthday(&tl::types::Birthday { day: 3, month: 5, year }.into());
        assert_eq!((day(None), day(Some(1990))), ("--05-03".into(), "1990-05-03".into()));
    }

    // Groups and channels

    #[tokio::test]
    async fn members_are_ordered_owner_admins_names() {
        let b = bench("page-group");
        let people = [(6, "Zoe"), (7, "Bob"), (8, "Émile"), (10, "Eve")].map(|(id, name)| user(id, name).into());
        let trip = tl::types::Chat { participants_count: 9, date: 1_600_000_000, ..group(20, "Trip") };
        b.shared.learn(&people, &[trip.into()]);
        let mut full = chat_full(20, &[10, 8, 1]);
        let tl::enums::ChatParticipants::Participants(list) = &mut full.participants else { panic!() };
        let rank = Some("Cook".to_string());
        list.participants.extend([
            tl::types::ChatParticipantAdmin { user_id: 7, inviter_id: 6, date: 0, rank }.into(),
            tl::types::ChatParticipantCreator { user_id: 6, rank: None }.into(),
        ]);
        (full.about, full.requests_pending) = ("Where to".into(), Some(2));
        let page = shown(&b, GROUP, &Full::Chat(full.into()), Parts::default());
        let first = page.first_members.unwrap();
        let names: Vec<_> = first.iter().map(|m| (m.name.as_str(), m.role)).collect();
        let (owner, admin, member) = (MemberRole::Owner, MemberRole::Admin, MemberRole::Member);
        assert_eq!(names, [("Zoe", owner), ("Bob", admin), ("Émile", member), ("Eve", member), ("Me", member)]);
        assert_eq!(first[1].tag.as_deref(), Some("Cook"));
        assert_eq!((page.members, page.admins, page.requests), (Some(5), Some(2), Some(2)));
        assert_eq!((page.about.as_deref(), page.created), (Some("Where to"), Some(1_600_000_000_000)));
        assert_eq!(page.my_role, member);
    }

    #[tokio::test]
    async fn a_forbidden_list_is_none() {
        let b = bench("page-forbidden");
        b.shared.learn(&[], &[tl::types::Chat { participants_count: 9, ..group(20, "Trip") }.into()]);
        let mut full = chat_full(20, &[]);
        full.participants = tl::types::ChatParticipantsForbidden { chat_id: 20, self_participant: None }.into();
        let page = shown(&b, GROUP, &Full::Chat(full.into()), Parts::default());
        assert_eq!((page.first_members, page.admins, page.members), (None, None, Some(9)));
    }

    #[tokio::test]
    async fn subscribers_of_a_channel() {
        let b = bench("page-channel");
        let mut news = supergroup(9, "News");
        (news.megagroup, news.broadcast, news.username) = (false, true, Some("news".into()));
        news.admin_rights = Some(peers::admin_rights(right::POST | right::CHANGE_INFO));
        b.shared.learn(&[user(6, "Bob").into()], &[news.into()]);
        let full = of_channel(|c| {
            (c.participants_count, c.admins_count) = (Some(1200), Some(3));
            (c.can_view_participants, c.linked_chat_id) = (true, Some(8));
        });
        let request = people_request(&peer(&b, channel(9)), &full, 50).unwrap();
        assert_eq!((request.limit, request.offset), (50, 0));
        let answer = people_page(1200, vec![plain(6, None), admin(ANA, right::POST, Some("Editor")), creator(1)]);
        let people = take_people(&b.shared, &request, &answer);
        let page = shown(&b, channel(9), &full, Parts { people: Some(people), ..Parts::default() });
        let first: Vec<_> = page.first_members.unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(first, ["Me", "Ana", "Bob"]);
        assert_eq!((page.members, page.admins, page.my_role), (Some(1200), Some(3), MemberRole::Admin));
        assert_eq!((page.children, page.parent), (vec![channel(8).to_string()], None));
        assert_eq!(page.link.as_deref(), Some("https://t.me/news"));
        assert!(!page.my_rights.is_empty());
    }

    #[tokio::test]
    async fn hidden_members_give_none() {
        let b = bench("page-hidden");
        let trip = peer(&b, channel(9));
        let hidden = of_channel(|c| (c.can_view_participants, c.participants_hidden) = (true, true));
        assert!(people_request(&trip, &hidden, 50).is_none());
        let page = shown(&b, channel(9), &hidden, Parts::default());
        assert_eq!((page.first_members, page.my_tag), (None, None));
        assert!(people_request(&trip, &of_channel(|c| c.can_view_participants = true), 50).is_some());
        // The admins see who is in it anyway.
        let mine = Peer { admin: Some(right::BAN), ..trip };
        assert!(people_request(&mine, &hidden, 50).is_some());
    }

    #[tokio::test]
    async fn a_linked_group_names_its_channel() {
        let b = bench("page-linked");
        let full = of_channel(|c| (c.linked_chat_id, c.online_count) = (Some(8), Some(12)));
        let page = shown(&b, channel(9), &full, Parts::default());
        assert_eq!((page.parent, page.children.len(), page.online), (Some(channel(8).to_string()), 0, Some(12)));
    }

    #[test]
    fn what_i_am_there_follows_from_the_short_object() {
        let of = |change: fn(&mut Peer)| {
            let mut peer = Peer { id: channel(9), kind: Kind::Supergroup, ..Peer::default() };
            change(&mut peer);
            my_role(&peer)
        };
        assert_eq!(of(|_| {}), MemberRole::Member);
        assert_eq!(of(|p| p.flags = flag::CREATOR), MemberRole::Owner);
        assert_eq!(of(|p| p.admin = Some(right::PIN)), MemberRole::Admin);
        assert_eq!(of(|p| p.banned = Some(ban::MEDIA)), MemberRole::Restricted);
        assert_eq!(of(|p| p.banned = Some(ban::VIEW)), MemberRole::Banned);
        assert_eq!(of(|p| p.flags = flag::LEFT), MemberRole::Left);
    }

    // Settings

    #[test]
    fn settings_of_a_person() {
        let ana = Peer { id: ANA, ..Peer::default() };
        let timed = |protect| ChatSettings { disappearing: Some(0), protect, ..ChatSettings::default() };
        assert_eq!(settings(&ana, Some(&of_user(|_| {})), false), timed(None));
        assert_eq!(settings(&ana, Some(&of_user(|_| {})), true), timed(Some(false)));
        // Whichever of us two did it.
        let hers = of_user(|u| u.noforwards_peer_enabled = true);
        assert_eq!(settings(&ana, Some(&hers), false), timed(Some(true)));
        assert_eq!(settings(&ana, None, true), ChatSettings::default());
    }

    #[test]
    fn settings_of_a_basic_group() {
        let bans = ban::CHANGE_INFO | ban::PIN;
        let trip = Peer { id: GROUP, kind: Kind::Group, default_banned: Some(bans), ..Peer::default() };
        let mut full = chat_full(20, &[1]);
        full.available_reactions = Some(tl::types::ChatReactionsAll { allow_custom: false }.into());
        let expected = ChatSettings {
            send: Some(Who::Everyone),
            edit_info: Some(Who::Admins),
            add_members: Some(Who::Everyone),
            disappearing: Some(0),
            protect: Some(false),
            member_rights: Some(members::left(bans)),
            reactions: Some(strings(&["*"])),
            ..ChatSettings::default()
        };
        assert_eq!(settings(&trip, Some(&Full::Chat(full.into())), true), expected);
        assert!(!expected.member_rights.unwrap().contains(&"change_info".to_string()));
    }

    #[test]
    fn settings_of_a_supergroup() {
        let trip = Peer {
            id: channel(9),
            kind: Kind::Supergroup,
            default_banned: Some(ban::PLAIN | ban::INVITE),
            flags: flag::JOIN_REQUEST | flag::FORUM | flag::PROTECTED,
            username: Some("trip".into()),
            ..Peer::default()
        };
        let one = |emoji: &str| tl::types::ReactionEmoji { emoticon: emoji.into() }.into();
        let some = tl::types::ChatReactionsSome { reactions: vec![one("👍"), one("🔥")] };
        let full = of_channel(|c| {
            (c.slowmode_seconds, c.hidden_prehistory) = (Some(30), true);
            (c.ttl_period, c.available_reactions) = (Some(604_800), Some(some.into()));
        });
        let expected = ChatSettings {
            send: Some(Who::Admins),
            edit_info: Some(Who::Everyone),
            add_members: Some(Who::Admins),
            approval: Some(true),
            slow_mode: Some(30),
            disappearing: Some(604_800),
            history_for_new: Some(false),
            protect: Some(true),
            member_rights: Some(members::left(ban::PLAIN | ban::INVITE)),
            reactions: Some(strings(&["👍", "🔥"])),
            topics: Some(true),
            public_name: Some("trip".into()),
            ..ChatSettings::default()
        };
        assert_eq!(settings(&trip, Some(&full), false), expected);
        // What only the full object tells is not made up.
        let short = settings(&trip, None, false);
        assert_eq!((short.slow_mode, short.history_for_new, short.reactions), (None, None, None));
    }

    #[test]
    fn settings_of_a_channel() {
        let news = Peer { id: channel(9), kind: Kind::Channel, flags: flag::SIGNATURES, ..Peer::default() };
        let expected = ChatSettings {
            disappearing: Some(0),
            protect: Some(false),
            reactions: Some(Vec::new()),
            signatures: Some(true),
            public_name: Some(String::new()),
            ..ChatSettings::default()
        };
        assert_eq!(settings(&news, Some(&of_channel(|c| c.slowmode_seconds = Some(30))), false), expected);
    }

    // Media, pinned messages, groups in common

    fn counter(kind: SharedKind, count: i32) -> tl::enums::messages::SearchCounter {
        tl::types::messages::SearchCounter { inexact: false, filter: filter_of(kind), count }.into()
    }

    #[tokio::test]
    async fn counters_map_to_kinds_and_zero_is_dropped() {
        let b = bench("page-counts");
        let now = vec![counter(SharedKind::Links, 3), counter(SharedKind::Media, 120), counter(SharedKind::Polls, 0)];
        let of = |kind, count| SharedCount { kind, count };
        assert_eq!(counts(std::slice::from_ref(&now)), [of(SharedKind::Media, 120), of(SharedKind::Links, 3)]);
        // With those of the group it was before.
        let old = vec![counter(SharedKind::Media, 5), counter(SharedKind::Voice, 1)];
        let all = [of(SharedKind::Media, 125), of(SharedKind::Links, 3), of(SharedKind::Voice, 1)];
        assert_eq!(counts(&[now, old]), all);
        let request = counters_request(b.shared.input(ANA).unwrap());
        assert_eq!(request.filters.len(), 7);
        // Each kind is asked for in a way of its own.
        assert!(KINDS.iter().all(|kind| request.filters.iter().filter(|f| **f == filter_of(*kind)).count() == 1));
    }

    fn answer(messages: Vec<tl::types::Message>, count: i32) -> tl::enums::messages::Messages {
        let messages = messages.into_iter().map(Into::into).collect();
        tl::types::messages::MessagesSlice {
            inexact: false,
            count,
            next_rate: None,
            offset_id_offset: None,
            search_flood: None,
            messages,
            topics: Vec::new(),
            chats: Vec::new(),
            users: Vec::new(),
        }
        .into()
    }

    #[tokio::test]
    async fn shared_request_uses_the_filter_and_cursor() {
        let b = bench("page-shared");
        let ask = |chat, cursor, limit| shared_request(&b.shared, chat, SharedKind::Links, cursor, limit);
        let first = ask(ANA, None, 1000).unwrap().unwrap();
        assert_eq!((first.request.offset_id, first.request.limit, first.old), (0, 100, false));
        assert_eq!(first.request.filter, tl::enums::MessagesFilter::InputMessagesFilterUrl);
        // What it finds is stored, and shown newest first.
        let found = take_shared(&b.shared, false, answer(vec![text(30, ANA, "b"), text(12, ANA, "a")], 7));
        let ids: Vec<_> = found.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!((ids, found.next.as_deref(), found.total), (vec!["30", "12"], Some("12"), Some(7)));
        assert!(b.host.get_message("", "5", "12").is_some());
        // The history of the chat does not start there because of that.
        assert_eq!((b.shared.store.oldest(ANA).unwrap(), b.shared.store.newest(ANA).unwrap()), (None, None));
        assert_eq!(ask(ANA, Some("12"), 50).unwrap().unwrap().request.offset_id, 12);
        let last = take_shared(&b.shared, false, answer(Vec::new(), 7));
        assert!(last.messages.is_empty() && last.next.is_none());
        assert!(ask(ANA, Some("x"), 50).is_err());

        // A supergroup goes on with the group it was.
        let trip = channel(9);
        assert!(ask(trip, Some("g0"), 50).unwrap().is_none());
        b.keep_identity(true);
        b.shared.learn(&[], &[group(20, "Trip").into()]);
        b.shared.store.note_origin(trip, Origin { peer: GROUP, last: Some(40) }).unwrap();
        let old = ask(trip, Some("g30"), 50).unwrap().unwrap();
        assert_eq!((old.request.offset_id, old.old), (30, true));
        assert_eq!(old.request.peer, b.shared.input(GROUP).unwrap());
        let found = take_shared(&b.shared, true, answer(vec![in_group(25, 20, "x")], 1));
        assert_eq!((found.messages[0].id.as_str(), found.next.as_deref()), ("g25", Some("g25")));
    }

    #[tokio::test]
    async fn pinned_ids_are_newest_first() {
        let b = bench("page-pinned");
        b.shared.update_chat(ANA, |_| {});
        let found = vec![text(7, ANA, "a"), text(12, ANA, "b"), text(9, ANA, "c")];
        let ids = take_pinned(&b.shared, ANA, answer(found, 3));
        assert_eq!(ids, ["12", "9", "7"]);
        assert!(ids.iter().all(|id| b.host.get_message("", "5", id).unwrap().pinned));
        assert_eq!(b.host.get_chat("", "5").unwrap().pinned_message.as_deref(), Some("12"));
        assert!(take_pinned(&b.shared, ANA, answer(Vec::new(), 0)).is_empty());
        assert_eq!(b.host.get_chat("", "5").unwrap().pinned_message, None);
        // Before the search was made, the full information tells the newest.
        info::keep(&b.shared, ANA, &of_user(|u| u.pinned_msg_id = Some(12))).unwrap();
        assert_eq!(b.host.get_chat("", "5").unwrap().pinned_message.as_deref(), Some("12"));
    }

    #[tokio::test]
    async fn common_chats_become_ids() {
        let b = bench("page-common");
        let request = common_request(&peer(&b, ANA)).unwrap();
        assert_eq!((request.max_id, request.limit), (0, 20));
        let chats = vec![group(20, "Trip").into(), supergroup(8, "Climbers").into()];
        let ids = take_common(&b.shared, &tl::types::messages::Chats { chats }.into());
        assert_eq!(ids, [GROUP.to_string(), channel(8).to_string()]);
        assert_eq!(peer(&b, channel(8)).name, "Climbers");
        // Being looked at puts none of them on the list.
        assert!(b.host.get_chat("", &channel(8).to_string()).is_none());
        assert!(common_request(&peer(&b, ME)).is_none());
    }

    // What is kept

    #[tokio::test]
    async fn details_and_page_share_one_fetch() {
        let b = bench("page-once");
        // There is no connection, so anything that is asked for fails.
        let chat = channel(9);
        assert!(chat_details(&b.shared, chat).await.is_err() && chat_info(&b.shared, chat).await.is_err());
        let full = of_channel(|c| (c.about, c.participants_count) = ("Where to".into(), Some(40)));
        info::keep(&b.shared, chat, &full).unwrap();
        let short = chat_details(&b.shared, chat).await.unwrap();
        let page = chat_info(&b.shared, chat).await.unwrap();
        assert_eq!((short.topic.as_deref(), short.member_count), (Some("Where to"), Some(40)));
        assert_eq!((page.about, page.members), (short.topic, short.member_count));
        // A page that cannot be brought up to date shows what is known.
        info::changed(&b.shared, chat);
        assert_eq!(chat_info(&b.shared, chat).await.unwrap().members, Some(40));
    }

    #[tokio::test]
    async fn the_small_answers_hold_until_something_changes() {
        let b = bench("page-kept");
        let parts = Parts { pinned: strings(&["12"]), ..Parts::default() };
        b.shared.pages.put(ANA, &parts, KEPT);
        assert_eq!(b.shared.pages.get(ANA), Some(parts.clone()));
        assert_eq!(b.shared.pages.get(channel(9)), None);
        info::changed(&b.shared, ANA);
        assert_eq!(b.shared.pages.get(ANA), None);
        // They are still better than nothing.
        assert_eq!(b.shared.pages.last(ANA), parts);
        for chat in 100..100 + PAGES as i64 {
            b.shared.pages.put(chat, &Parts::default(), KEPT);
        }
        assert_eq!(b.shared.pages.last(ANA), Parts::default());
        assert_eq!(lock(&b.shared.pages.parts).len(), PAGES);
    }

    /// A supergroup whose people anybody in it sees.
    fn open() -> Full {
        of_channel(|c| (c.participants_count, c.can_view_participants) = (Some(300), true))
    }

    /// Answers for the page of a supergroup, but one that a test looks at.
    fn small_answer(request: &[u8]) -> Result<Vec<u8>, InvocationError> {
        if is_a::<messages::GetSearchCounters>(request) {
            return Ok(vec![counter(SharedKind::Links, 4)].to_bytes());
        }
        assert!(is_a::<messages::Search>(request));
        Ok(answer(Vec::new(), 0).to_bytes())
    }

    fn me_as(rank: Option<&str>) -> Vec<u8> {
        let (users, chats, rank) = (Vec::new(), Vec::new(), rank.map(String::from));
        let me = tl::types::ChannelParticipantSelf {
            via_request: false,
            user_id: ME,
            inviter_id: 7,
            date: 0,
            subscription_until_date: None,
            rank,
        };
        let me = tl::types::channels::ChannelParticipant { participant: me.into(), chats, users };
        tl::enums::channels::ChannelParticipant::from(me).to_bytes()
    }

    #[tokio::test]
    async fn people_nobody_could_ask_for_are_not_hidden() {
        let b = bench("page-unasked");
        let trip = channel(9);
        b.shared.learn(&[user(6, "Bob").into()], &[]);
        info::keep(&b.shared, trip, &open()).unwrap();
        b.shared.update_chat(trip, |_| {});
        // Without a connection, and without having seen anybody.
        assert_eq!(chat_info(&b.shared, trip).await.unwrap().first_members, Some(Vec::new()));
        assert_eq!(short(&b.shared, trip).first_members, Some(Vec::new()));

        let busy = Arc::new(AtomicBool::new(false));
        let is_busy = busy.clone();
        let link = Arc::new(scripted(move |_, request| {
            if is_busy.load(Ordering::Relaxed) {
                Err(rpc(420, "FLOOD_WAIT_30"))
            } else if is_a::<channels::GetParticipants>(request) {
                Ok(people_page(300, vec![plain(6, None)]).to_bytes())
            } else if is_a::<channels::GetParticipant>(request) {
                Ok(me_as(Some("Cook")))
            } else {
                small_answer(request)
            }
        }));
        b.shared.set_link(Some(link.clone()));
        let good = chat_info(&b.shared, trip).await.unwrap();
        assert_eq!(good.first_members.as_ref().unwrap()[0].name, "Bob");
        assert_eq!((good.shared[0].count, good.my_tag.as_deref()), (4, Some("Cook")));
        // While it holds nobody is asked.
        link.asked();
        assert_eq!(chat_info(&b.shared, trip).await.unwrap(), good);
        assert!(link.asked().is_empty());

        // The server wants a pause: the page is as it was, and nobody insists.
        busy.store(true, Ordering::Relaxed);
        b.shared.pages.outdate(trip);
        assert_eq!(chat_info(&b.shared, trip).await.unwrap(), good);
        assert_eq!(link.asked().len(), 4);
        assert_eq!(chat_info(&b.shared, trip).await.unwrap(), good);
        assert!(link.asked().is_empty());
        assert_eq!(chat_details(&b.shared, trip).await.unwrap().members, good.first_members.clone().unwrap());

        // The connection is gone.
        b.shared.set_link(None);
        b.shared.pages.outdate(trip);
        assert_eq!(chat_info(&b.shared, trip).await.unwrap(), good);
        assert_eq!(short(&b.shared, trip).first_members, good.first_members);
        // They were hidden since.
        info::keep(&b.shared, trip, &of_channel(|c| c.participants_hidden = true)).unwrap();
        assert_eq!(chat_info(&b.shared, trip).await.unwrap().first_members, None);
    }

    #[tokio::test]
    async fn a_no_of_the_server_is_an_answer() {
        let b = bench("page-no");
        let trip = channel(9);
        b.shared.learn(&[], &[]);
        info::keep(&b.shared, trip, &open()).unwrap();
        let before = Parts { people: Some(vec![members::person(&b.shared, 6)]), ..Parts::default() };
        b.shared.pages.put(trip, &before, Duration::ZERO);
        b.shared.set_link(Some(Arc::new(scripted(|_, _| Err(rpc(400, "CHAT_ADMIN_REQUIRED"))))));
        let page = chat_info(&b.shared, trip).await.unwrap();
        assert_eq!((page.first_members, page.my_tag, page.shared.len()), (None, None, 0));
        assert!(b.shared.pages.get(trip).is_some());
    }

    #[tokio::test]
    async fn my_tag_is_asked_for_where_i_am_not_in_the_list() {
        let b = bench("page-tag");
        let trip = channel(9);
        let first = Arc::new(Mutex::new(vec![plain(6, None)]));
        let list = first.clone();
        let link = Arc::new(scripted(move |_, request| {
            if is_a::<channels::GetParticipants>(request) {
                Ok(people_page(300, lock(&list).clone()).to_bytes())
            } else if is_a::<channels::GetParticipant>(request) {
                Ok(me_as(Some("Cook")))
            } else {
                small_answer(request)
            }
        }));
        b.shared.set_link(Some(link.clone()));
        let asked_for_me = || link.asked().iter().filter(|r| is_a::<channels::GetParticipant>(r)).count();
        let tag = async |full: &Full| parts(&b.shared, &peer(&b, trip), full).await.my_tag;
        assert_eq!((tag(&open()).await.as_deref(), asked_for_me()), (Some("Cook"), 1));
        // Where the members are hidden I am in no list at all.
        b.shared.pages.outdate(trip);
        let hidden = of_channel(|c| c.participants_hidden = true);
        assert_eq!((tag(&hidden).await.as_deref(), asked_for_me()), (Some("Cook"), 1));
        // The list says it, also that I have none.
        for mine in [Some("Guide"), None] {
            *lock(&first) = vec![plain(6, None), plain(ME, mine)];
            b.shared.pages.outdate(trip);
            assert_eq!((tag(&open()).await.as_deref(), asked_for_me()), (mine, 0));
        }
        // Nobody has a tag in a group he is not in, nor a subscriber of a channel.
        for change in [|p: &mut Peer| p.flags |= flag::LEFT, |p: &mut Peer| p.kind = Kind::Channel] {
            let mut other = peer(&b, trip);
            change(&mut other);
            b.shared.pages.outdate(trip);
            assert_eq!(parts(&b.shared, &other, &hidden).await.my_tag, None);
            assert_eq!(asked_for_me(), 0);
        }
    }

    #[tokio::test]
    async fn the_few_lines_have_everybody_in_a_basic_group() {
        let b = bench("page-details");
        b.shared.learn(&[ana().into()], &[group(20, "Trip").into()]);
        let everybody: Vec<i64> = (100..190).chain([1]).collect();
        let full = Full::Chat(chat_full(20, &everybody).into());
        assert_eq!(details(&b.shared, &peer(&b, GROUP), &full, None).members.len(), 91);
        let person = details(&b.shared, &peer(&b, ANA), &of_user(|_| {}), None);
        assert_eq!((person.address.as_deref(), person.online), (Some("@ana_r"), Some(false)));
        assert_eq!((person.last_seen, person.member_count), (Some(1_700_000_000_000), None));
    }
}
