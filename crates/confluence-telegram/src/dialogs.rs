//! The chat list and history: what was missed while away and what is older.

use std::sync::Arc;

use anyhow::{Result, bail};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::Serializable;

use crate::background::Errand;
use crate::ids::{ChatRef, MessageRef, Thread};
use crate::link::{Link, explain, is_network};
use crate::manage::{ARCHIVE, in_pieces, mark_request};
use crate::peers::{self, Kind};
use crate::shared::{Shared, check, now_ms};
use crate::store::{Line, seen};
use crate::{caps, drafts, errors, info, mute, origin, screen, updates, words};

const PAGE: i32 = 100;
/// Pages of the chat list that are looked at again, at most.
const MAX_PAGES: u32 = 5;
/// Chats that get their latest messages right after linking.
const FILLED_AT_FIRST: usize = 40;
const FIRST_MESSAGES: i32 = 30;
/// Pages of missed messages fetched per chat.
const MAX_MISSED_PAGES: usize = 5;
/// Missed messages of one chat that raise a notification.
const MAX_NOTIFIED: usize = 10;
/// Chats changed this long before the last sync are looked at again, in
/// seconds.
const OVERLAP: i64 = 24 * 3600;
/// After being away for longer than this the whole list is read again.
const LONG_AWAY: i64 = 24 * 3600;

// Rows of the store's `state`.
/// When the whole list was read last.
const WALKED: &str = "walked";
/// From when on messages were news when that began.
const WALK_SINCE: &str = "walk_since";
/// Where in each folder it goes on, while it is being read.
const OFFSETS: [(i32, &str); 2] = [(0, "sync_offset_0"), (ARCHIVE, "sync_offset_1")];

/// What the list says of one page, reduced to what every answer has.
struct Page {
    dialogs: Vec<tl::enums::Dialog>,
    messages: Vec<tl::enums::Message>,
    chats: Vec<tl::enums::Chat>,
    users: Vec<tl::enums::User>,
}

/// Messages of an answer, once the people in it are known.
pub fn take_messages(shared: &Shared, answer: tl::enums::messages::Messages) -> Vec<tl::enums::Message> {
    use tl::enums::messages::Messages as M;
    let (messages, chats, users) = match answer {
        M::Messages(m) => (m.messages, m.chats, m.users),
        M::Slice(m) => (m.messages, m.chats, m.users),
        M::ChannelMessages(m) => (m.messages, m.chats, m.users),
        M::NotModified(_) => return Vec::new(),
    };
    shared.learn(&users, &chats);
    messages
}

/// Where in the chat list a page starts: behind a chat, by its newest message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Offset {
    date: i32,
    id: i32,
    /// Zero for the start.
    chat: i64,
}

impl Offset {
    fn to_bytes(self) -> Vec<u8> {
        [&self.date.to_le_bytes()[..], &self.id.to_le_bytes(), &self.chat.to_le_bytes()].concat()
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (date, rest) = bytes.split_first_chunk()?;
        let (id, rest) = rest.split_first_chunk()?;
        let chat = i64::from_le_bytes(rest.try_into().ok()?);
        Some(Offset { date: i32::from_le_bytes(*date), id: i32::from_le_bytes(*id), chat })
    }
}

fn position(message: &tl::enums::Message) -> Option<(i64, i32, i32)> {
    match message {
        tl::enums::Message::Message(m) => Some((peers::of(&m.peer_id), m.id, m.date)),
        tl::enums::Message::Service(m) => Some((peers::of(&m.peer_id), m.id, m.date)),
        tl::enums::Message::Empty(_) => None,
    }
}

/// Tells the server what was read here. Without network it goes out with the
/// next connection.
pub async fn flush_reads(shared: &Shared, link: &Link) -> Result<()> {
    for (chat, until) in shared.store.owed_reads()? {
        let channel = shared.peer(chat).filter(|p| peers::as_channel(p.id).is_some());
        let result = match channel {
            Some(p) => {
                let Some(channel) = p.input_channel() else { continue };
                link.call(&tl::functions::channels::ReadHistory { channel, max_id: until }).await.map(|_| ())
            }
            None => {
                let Ok(peer) = shared.input(chat) else { continue };
                link.call(&tl::functions::messages::ReadHistory { peer, max_id: until }).await.map(|_| ())
            }
        };
        unless_later(result)?;
        shared.store.read_sent(chat, until)?;
    }
    for (chat, what) in shared.store.owed_seen()? {
        for one in [seen::MARK, seen::MENTIONS, seen::REACTIONS] {
            if what & one != 0 {
                unless_later(tell_seen(shared, link, chat, one).await)?;
                shared.store.seen_sent(chat, one)?;
            }
        }
    }
    Ok(())
}

/// What the server says to news of what was read. Only what may go better
/// later is a failure.
fn unless_later(result: Result<(), InvocationError>) -> Result<()> {
    match result {
        Err(e) if is_network(&e) || matches!(&e, InvocationError::Rpc(r) if r.code == 420) => Err(e.into()),
        // Left or deleted since: nobody waits for this one.
        Err(e) => {
            log::warn!("[telegram] marking a chat as read: {e}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// Tells the server that one of `seen` was seen in a chat.
async fn tell_seen(shared: &Shared, link: &Link, chat: i64, what: u32) -> Result<(), InvocationError> {
    let Ok(peer) = shared.input(chat) else { return Ok(()) };
    match what {
        seen::MENTIONS => {
            let request = tl::functions::messages::ReadMentions { peer, top_msg_id: None };
            in_pieces(|| link.call(&request)).await
        }
        seen::REACTIONS => {
            let request = tl::functions::messages::ReadReactions { peer, top_msg_id: None, saved_peer_id: None };
            in_pieces(|| link.call(&request)).await
        }
        _ => match mark_request(shared, chat, false) {
            Ok(request) => link.call(&request).await.map(|_| ()),
            Err(_) => Ok(()),
        },
    }
}

async fn read_defaults(shared: &Shared, link: &Link) -> Result<()> {
    use tl::enums::InputNotifyPeer as N;
    let mut news = false;
    for (peer, kind) in
        [(N::InputNotifyUsers, Kind::User), (N::InputNotifyChats, Kind::Group), (N::InputNotifyBroadcasts, Kind::Channel)]
    {
        let settings = link.call(&tl::functions::account::GetNotifySettings { peer }).await?;
        news |= shared.set_muted_by_default(kind, mute::silence(&settings, now_ms()).is_some_and(|s| s.0));
    }
    if news {
        caps::describe_all(shared);
    }
    Ok(())
}

// The chat list

/// A page of the list, and whether there is no more of it.
async fn list(
    shared: &Shared,
    link: &Link,
    folder: i32,
    offset: Offset,
    exclude_pinned: bool,
) -> Result<Option<(Page, bool)>> {
    let request = tl::functions::messages::GetDialogs {
        exclude_pinned,
        folder_id: Some(folder),
        offset_date: offset.date,
        offset_id: offset.id,
        offset_peer: shared.input(offset.chat).unwrap_or(tl::enums::InputPeer::Empty),
        limit: PAGE,
        hash: 0,
    };
    use tl::enums::messages::Dialogs as D;
    Ok(match link.call(&request).await? {
        D::Dialogs(d) => {
            Some((Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users }, true))
        }
        D::Slice(d) => Some((Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users }, false)),
        D::NotModified(_) => None,
    })
}

/// Where the page behind this one starts, if there is one. `end`: the last chat
/// on it that has a date.
fn following(shared: &Shared, page: &Page, complete: bool, from: Offset, end: Option<Offset>) -> Option<Offset> {
    if complete || page.dialogs.len() < PAGE as usize {
        return None;
    }
    match end {
        Some(end) => Some(end).filter(|end| *end != from && shared.input(end.chat).is_ok()),
        // Nothing but pinned chats. Without those it starts over.
        None => (from == Offset::default() && page.dialogs.iter().any(is_pinned)).then_some(from),
    }
}

fn is_pinned(dialog: &tl::enums::Dialog) -> bool {
    matches!(dialog, tl::enums::Dialog::Dialog(d) if d.pinned)
}

fn offset_row(folder: i32) -> &'static str {
    OFFSETS[usize::from(folder == ARCHIVE)].1
}

/// Notes where the whole list goes on, or that this folder is through.
fn go_on(shared: &Shared, folder: i32, next: Option<Offset>) -> Result<()> {
    match next {
        Some(next) => {
            shared.store.set_answer(offset_row(folder), &next.to_bytes())?;
            shared.errand(Errand::Walk(folder));
        }
        None => {
            shared.store.forget(offset_row(folder))?;
            if unfinished(shared)?.is_empty() {
                shared.store.set_number(WALKED, now_ms() / 1000)?;
            }
        }
    }
    Ok(())
}

/// The folders whose whole list is not through yet.
fn unfinished(shared: &Shared) -> Result<Vec<i32>> {
    let mut left = Vec::new();
    for (folder, row) in OFFSETS {
        if shared.store.answer(row)?.is_some() {
            left.push(folder);
        }
    }
    Ok(left)
}

/// Whether the whole list has to be read, from its start: once after signing
/// in, and after being away for long. In seconds.
fn needs_walk(last: Option<i64>, now: i64, walked: bool, under_way: bool) -> bool {
    last.is_none_or(|last| now - last > LONG_AWAY) || (!walked && !under_way)
}

/// Brings the chat list up to date and queues what it shows to be missing. The
/// first page comes right away; what is behind it one page at a time, when the
/// whole list is due.
pub async fn sync(shared: &Arc<Shared>, link: &Link) -> Result<()> {
    flush_reads(shared, link).await?;
    read_defaults(shared, link).await?;
    let started = now_ms() / 1000;
    let last = shared.store.number("synced")?;
    // The first time everything is history.
    let since = last.map_or(i64::MAX, |last| last - OVERLAP);
    let under_way = unfinished(shared)?;
    let whole = needs_walk(last, started, shared.store.number(WALKED)?.is_some(), !under_way.is_empty());
    if whole {
        shared.store.set_number(WALK_SINCE, last.map_or(started, |last| last - OVERLAP))?;
    }
    let mut to_fill = Vec::new();
    let mut next = Vec::new();
    for (folder, _) in OFFSETS {
        let mut offset = Some(Offset::default());
        for page in 0..if whole { 1 } else { MAX_PAGES } {
            let Some(from) = offset else { break };
            let Some((answer, complete)) = list(shared, link, folder, from, page > 0).await? else { break };
            let end = apply(shared, &answer, folder, since, &mut to_fill);
            offset = following(shared, &answer, complete, from, end);
            if !whole && offset.is_some_and(|o| o.chat != 0 && i64::from(o.date) < since) {
                break;
            }
        }
        next.push((folder, offset));
        read_pins(shared, link, folder).await?;
    }
    // Missed messages first: as history they would not be announced.
    queue_gaps(shared)?;
    for (i, chat) in to_fill.into_iter().enumerate() {
        if last.is_some() || i < FILLED_AT_FIRST {
            shared.errand(Errand::Fill(chat));
        }
    }
    shared.store.set_number("synced", started)?;
    if whole {
        // Both are noted before one of them may be through.
        for (folder, offset) in &next {
            shared.store.set_answer(offset_row(*folder), &offset.unwrap_or_default().to_bytes())?;
        }
        next.into_iter().try_for_each(|(folder, offset)| go_on(shared, folder, offset))
    } else {
        under_way.into_iter().for_each(|folder| shared.errand(Errand::Walk(folder)));
        Ok(())
    }
}

/// Fetches the messages that chats got while away. Returns which these are.
fn queue_gaps(shared: &Shared) -> Result<Vec<i64>> {
    let gaps = shared.store.gaps()?;
    gaps.iter().for_each(|chat| shared.errand(Errand::CatchUp(*chat)));
    Ok(gaps)
}

/// Reads one more page of the whole list, and queues the one behind it.
pub async fn walk(shared: &Arc<Shared>, link: &Link, folder: i32) -> Result<()> {
    let kept = shared.store.answer(offset_row(folder))?;
    let Some(from) = kept.as_deref().and_then(Offset::from_bytes) else { return Ok(()) };
    let since = shared.store.number(WALK_SINCE)?.unwrap_or(i64::MAX);
    let Some((page, complete)) = list(shared, link, folder, from, true).await? else {
        return go_on(shared, folder, None);
    };
    let mut to_fill = Vec::new();
    let end = apply(shared, &page, folder, since, &mut to_fill);
    let gaps = queue_gaps(shared)?;
    // The others get their messages when somebody looks at them.
    to_fill.into_iter().filter(|chat| gaps.contains(chat)).for_each(|chat| shared.errand(Errand::Fill(chat)));
    go_on(shared, folder, following(shared, &page, complete, from, end))
}

// Pinned chats and the archive

/// Asks for the pinned chats of a folder, which come in their order.
async fn read_pins(shared: &Arc<Shared>, link: &Link, folder: i32) -> Result<()> {
    let request = tl::functions::messages::GetPinnedDialogs { folder_id: folder };
    let tl::enums::messages::PeerDialogs::Dialogs(d) = link.call(&request).await?;
    let page = Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users };
    keep_pins(shared, &page, folder);
    Ok(())
}

fn keep_pins(shared: &Arc<Shared>, page: &Page, folder: i32) {
    apply(shared, page, folder, i64::MAX, &mut Vec::new());
    let chat = |d: &tl::enums::Dialog| match d {
        tl::enums::Dialog::Dialog(d) => Some(peers::of(&d.peer)),
        _ => None,
    };
    let pins: Vec<i64> = page.dialogs.iter().filter_map(chat).collect();
    take_pins(shared, folder, &pins);
}

/// Same, when nothing else is asked for.
pub async fn fetch_pins(shared: &Arc<Shared>, link: &Link, folder: i32) -> Result<()> {
    read_pins(shared, link, folder).await?;
    queue_gaps(shared).map(|_| ())
}

/// These are the pinned chats of a folder now, the one on top first.
pub fn take_pins(shared: &Shared, folder: i32, pins: &[i64]) {
    let mut concerned = check("reading the pinned chats", shared.store.pins(folder));
    check("saving the pinned chats", shared.store.set_pins(folder, pins));
    concerned.retain(|chat| !pins.contains(chat));
    concerned.extend(pins);
    for chat in concerned {
        shared.update_known_chat(chat, |c| c.pinned = pins.contains(&chat));
    }
}

/// A chat was pinned, which puts it on top, or is pinned no more.
pub fn pinned(shared: &Shared, chat: i64, folder: i32, pinned: bool) {
    let mut pins = check("reading the pinned chats", shared.store.pins(folder));
    if !pinned {
        pins.retain(|p| *p != chat);
    } else if !pins.contains(&chat) {
        pins.insert(0, chat);
    }
    take_pins(shared, folder, &pins);
    // The daemon may have it as pinned from before the order was known.
    shared.update_known_chat(chat, |c| c.pinned = pinned);
}

/// A chat went to the archive or came back, where it is not pinned any more.
pub fn moved(shared: &Shared, chat: i64, folder: i32) {
    let before = check("reading a chat", shared.store.listed(chat)).folder;
    if before != folder {
        check("saving a chat", shared.store.set_folder(chat, folder));
        shared.update_known_chat(chat, |c| c.pinned = false);
        // The others close up.
        let pins = check("reading the pinned chats", shared.store.pins(before));
        take_pins(shared, before, &pins);
    }
    shared.update_known_chat(chat, |c| c.archived = folder == ARCHIVE);
}

/// Shows the chats of a page. What came to a chat after `since`, in seconds, is
/// news; the rest is history. Returns the newest message of the last one that
/// is not pinned, where the next page starts.
fn apply(shared: &Arc<Shared>, page: &Page, folder: i32, since: i64, to_fill: &mut Vec<i64>) -> Option<Offset> {
    shared.learn(&page.users, &page.chats);
    let mut end = None;
    for dialog in &page.dialogs {
        let tl::enums::Dialog::Dialog(d) = dialog else { continue };
        let chat = peers::of(&d.peer);
        let top = page.messages.iter().find(|m| position(m).is_some_and(|p| (p.0, p.1) == (chat, d.top_message)));
        if !d.pinned
            && let Some((chat, id, date)) = top.and_then(position)
        {
            end = Some(Offset { date, id, chat });
        }
        if let Err(e) = show(shared, d, top, folder, since, to_fill) {
            log::error!("[telegram] saving a chat: {e:#}");
        }
    }
    end
}

fn show(
    shared: &Arc<Shared>,
    d: &tl::types::Dialog,
    top: Option<&tl::enums::Message>,
    folder: i32,
    since: i64,
    to_fill: &mut Vec<i64>,
) -> Result<()> {
    let chat = peers::of(&d.peer);
    let Some(peer) = shared.peer(chat).filter(|p| !p.gone) else { return Ok(()) };
    let known = shared.store.newest(chat)?;
    let state = shared.store.chat(chat)?;
    // Something read here that the server had not heard of yet is newer.
    let current = state.read_in <= d.read_inbox_max_id;
    if current {
        // First of all: a bot that has written something was started.
        shared.store.set_counted(chat, d.top_message.max(state.counted))?;
    }
    let disappearing = d.ttl_period.and_then(|s| u32::try_from(s).ok()).filter(|s| *s > 0);
    if info::kept(shared, chat).is_some_and(|(full, stale)| !stale && full.ttl() != disappearing) {
        // It has changed since that was asked for, and nobody said so.
        shared.store.mark_stale(chat)?;
    }
    let count = |n: i32| n.max(0) as u32;
    let line = Line {
        top: d.top_message,
        top_date: top.and_then(position).map(|p| p.2),
        folder,
        pinned: d.pinned,
        marked: d.unread_mark,
        mentions: count(d.unread_mentions_count),
        reactions: count(d.unread_reactions_count),
        ttl: disappearing.unwrap_or(0),
        notify: d.notify_settings.to_bytes(),
    };
    shared.store.list_chat(chat, &line)?;
    drafts::listed(shared, chat, d.draft.as_ref());
    shared.update_chat(chat, |c| {
        c.name = shared.chat_name(&peer);
        c.kind = peer.kind.chat();
        c.pinned = d.pinned;
        c.archived = folder == ARCHIVE;
        if current {
            c.unread = count(d.unread_count);
        }
    });
    if current {
        shared.store.read_in(chat, d.read_inbox_max_id)?;
    }
    updates::read_there(shared, chat, d.read_outbox_max_id);
    match known {
        // What is missing is fetched, and only then announced.
        Some(known) if known < d.top_message => shared.store.open_gap(chat, known)?,
        Some(_) => {}
        None if d.unread_count > 0 && line.top_date.map_or(0, i64::from) >= since => {
            shared.store.open_gap(chat, d.read_inbox_max_id)?;
            to_fill.push(chat);
        }
        None => {
            if let Some(top) = top {
                updates::keep_history(shared, std::slice::from_ref(top));
            }
            to_fill.push(chat);
        }
    }
    Ok(())
}

/// Shows one chat as the server has it now.
pub async fn refresh(shared: &Arc<Shared>, link: &Link, chat: i64) -> Result<()> {
    let peer = tl::types::InputDialogPeer { peer: shared.input(chat)? }.into();
    let tl::enums::messages::PeerDialogs::Dialogs(d) =
        link.call(&tl::functions::messages::GetPeerDialogs { peers: vec![peer] }).await?;
    let folder = d.dialogs.iter().find_map(|d| match d {
        tl::enums::Dialog::Dialog(d) => d.folder_id,
        _ => None,
    });
    let page = Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users };
    let mut to_fill = Vec::new();
    apply(shared, &page, folder.unwrap_or(0), 0, &mut to_fill);
    queue_gaps(shared)?;
    to_fill.into_iter().for_each(|chat| shared.errand(Errand::Fill(chat)));
    Ok(())
}

/// A stretch of history, as the server counts it: so many messages, the newest
/// of them so many places away from one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    offset_id: i32,
    offset_date: i32,
    add_offset: i32,
    limit: i32,
}

impl Window {
    /// The end of the history.
    fn newest(limit: i32) -> Self {
        Self::older_than(0, limit)
    }

    /// Older than this message; zero for the end.
    fn older_than(id: i32, limit: i32) -> Self {
        Window { offset_id: id, offset_date: 0, add_offset: 0, limit }
    }

    /// With this message in the middle. A window for one has that one.
    fn around(id: i32, limit: i32) -> Self {
        Window { add_offset: -(limit / 2).max(1), ..Self::older_than(id, limit) }
    }
}

/// Asks for a window of the history, of what is newer than `after` in it.
fn history_request(peer: tl::enums::InputPeer, window: Window, after: i32) -> tl::functions::messages::GetHistory {
    let Window { offset_id, offset_date, add_offset, limit } = window;
    tl::functions::messages::GetHistory {
        peer,
        offset_id,
        offset_date,
        add_offset,
        limit,
        max_id: 0,
        min_id: after,
        hash: 0,
    }
}

/// Same for what is under one message: a topic, or the comments of a post.
fn thread_request(peer: tl::enums::InputPeer, root: i32, window: Window) -> tl::functions::messages::GetReplies {
    let Window { offset_id, offset_date, add_offset, limit } = window;
    tl::functions::messages::GetReplies {
        peer,
        msg_id: root,
        offset_id,
        offset_date,
        add_offset,
        limit,
        max_id: 0,
        min_id: 0,
        hash: 0,
    }
}

/// The messages of a window that are newer than `after`, newest first.
async fn history(
    shared: &Shared,
    link: &Link,
    chat: i64,
    window: Window,
    after: i32,
) -> Result<Vec<tl::enums::Message>> {
    let request = history_request(shared.input(chat)?, window, after);
    Ok(take_messages(shared, link.call(&request).await.map_err(explain)?))
}

/// The latest messages of a chat, newest first, without a word to anybody.
/// Whoever asks for them does not wait for the server.
pub async fn latest(shared: &Shared, link: &Link, chat: i64, limit: i32) -> Result<Vec<tl::enums::Message>> {
    let request = history_request(shared.input(chat)?, Window::newest(limit), 0);
    Ok(take_messages(shared, link.call_now(&request).await.map_err(explain)?))
}

/// Fetches the latest messages of a chat that has none or one.
pub async fn fill(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    // Gone since it was to be filled, a chat would come back with it.
    if shared.store.chat(chat)?.filled || !shared.knows_chat(chat) {
        return Ok(());
    }
    let messages = history(shared, link, chat, Window::newest(FIRST_MESSAGES), 0).await?;
    updates::keep_history(shared, &messages);
    shared.store.set_filled(chat)
}

/// Fetches what a chat got while there was no connection.
pub async fn catch_up(shared: &Arc<Shared>, link: &Link, chat: i64) -> Result<()> {
    let Some(from) = shared.store.chat(chat)?.gap_from else { return Ok(()) };
    let mut missed = Vec::new();
    let mut before = 0;
    for page in 0..MAX_MISSED_PAGES {
        let messages = history(shared, link, chat, Window::older_than(before, PAGE), from).await?;
        let Some(oldest) = messages.iter().filter_map(position).map(|p| p.1).min() else { break };
        missed.extend(messages);
        before = oldest;
        if page + 1 == MAX_MISSED_PAGES {
            log::info!("[telegram] a chat got more messages than are fetched at once");
        }
    }
    announce(shared, &missed);
    shared.store.close_gap(chat)
}

/// Stores missed messages, given newest first, and announces the last ones. Not
/// those that were there already when the whole list was last read.
pub fn announce(shared: &Arc<Shared>, missed: &[tl::enums::Message]) {
    let since = check("reading the chat list", shared.store.number(WALK_SINCE)).unwrap_or(0);
    for (age, message) in missed.iter().enumerate().rev() {
        let news = position(message).is_some_and(|p| i64::from(p.2) >= since);
        updates::receive(shared, message, news && age < MAX_NOTIFIED);
    }
}

/// Fetches messages older than the ones here. Returns whether there may be
/// more.
pub async fn older(shared: &Shared, link: &Link, chat: i64, limit: u32) -> Result<bool> {
    let (own, before) = older_requests(shared, chat, limit)?;
    if let Some(own) = own {
        let messages = take_messages(shared, link.call(&own).await.map_err(explain)?);
        updates::keep_history(shared, &messages);
        // Deleted ones leave no trace, so a short page is not the last one.
        if !messages.is_empty() {
            return Ok(true);
        }
    }
    let Some(before) = before else { return Ok(false) };
    let messages = match link.call(&before).await {
        Ok(answer) => take_messages(shared, answer),
        // Whoever joined later never was in the group.
        Err(e) if matches!(&e, grammers_client::InvocationError::Rpc(r) if matches!(r.code, 400 | 403)) => {
            log::info!("[telegram] the messages of a group from before it grew stay hidden: {e}");
            return Ok(false);
        }
        Err(e) => return Err(explain(e)),
    };
    updates::keep_history(shared, &messages);
    Ok(!messages.is_empty())
}

/// What to ask for older messages: the chat itself, unless its first message
/// is here, and then the group it was before.
fn older_requests(
    shared: &Shared,
    chat: i64,
    limit: u32,
) -> Result<(Option<tl::functions::messages::GetHistory>, Option<tl::functions::messages::GetHistory>)> {
    let limit = limit.clamp(1, 100) as i32;
    let oldest = shared.store.oldest(chat)?.unwrap_or(0);
    let page = |peer, from| history_request(peer, Window::older_than(from, limit), 0);
    let before = origin::before(shared, chat)?.map(|(group, from)| page(group, from));
    let own = match &before {
        Some(_) if oldest == 1 => None,
        _ => Some(page(shared.input(chat)?, oldest)),
    };
    Ok((own, before))
}

/// What to ask for the messages around one.
#[derive(Debug, PartialEq)]
enum Around {
    History(tl::functions::messages::GetHistory),
    Thread(tl::functions::messages::GetReplies),
}

/// `None` when the message is in no history the server has.
fn around_request(shared: &Shared, to: ChatRef, id: MessageRef, limit: u32) -> Result<Option<Around>> {
    let limit = limit.clamp(1, 100) as i32;
    Ok(match (id, to.thread) {
        // What waits for its hour is in no history yet.
        (MessageRef::Scheduled(_), _) => None,
        (MessageRef::Old(id), None) => {
            let group = origin::before(shared, to.peer)?.map(|(group, _)| group);
            group.map(|group| Around::History(history_request(group, Window::around(id, limit), 0)))
        }
        (MessageRef::Plain(id), None) => {
            Some(Around::History(history_request(shared.input(to.peer)?, Window::around(id, limit), 0)))
        }
        (MessageRef::Plain(id), Some(Thread::Message(root))) => {
            Some(Around::Thread(thread_request(shared.input(to.peer)?, root, Window::around(id, limit))))
        }
        _ => bail!(words::NOT_FOR_THIS_KIND),
    })
}

/// Fetches the messages around one. Returns whether it is still there.
pub async fn around(shared: &Shared, link: &Link, to: ChatRef, id: MessageRef, limit: u32) -> Result<bool> {
    let Some(request) = around_request(shared, to, id, limit)? else { return Ok(false) };
    let answer = match &request {
        Around::History(request) => link.call(request).await,
        Around::Thread(request) => link.call(request).await,
    };
    let messages = match answer {
        Ok(answer) => take_messages(shared, answer),
        Err(e) if e.is("MSG_ID_INVALID") || e.is("MESSAGE_ID_INVALID") => return Ok(false),
        Err(e) => return Err(errors::refused(e)),
    };
    // It may lie far from all that is here.
    let shown = updates::keep_window(shared, &messages);
    screen::handed(shared, to.peer, &shown);
    let (_, id) = id.filed()?;
    Ok(messages.iter().filter_map(position).any(|p| p.1 == id))
}

/// Asks for one message again, for a fresh permit to download its file. `None`
/// when the server has it no more.
pub async fn message(shared: &Shared, link: &Link, chat: i64, id: MessageRef) -> Result<Option<tl::enums::Message>> {
    let (old, id) = id.filed()?;
    let ids = vec![tl::types::InputMessageId { id }.into()];
    let messages = by_name(shared, link, chat, old, ids).await?;
    Ok(messages.into_iter().find(|m| position(m).is_some_and(|p| p.1 == id)))
}

/// Asks for some messages of a chat, or of the group it was before. Whoever
/// asks does not wait for the server when it wants a pause.
pub async fn by_name(
    shared: &Shared,
    link: &Link,
    chat: i64,
    old: bool,
    id: Vec<tl::enums::InputMessage>,
) -> Result<Vec<tl::enums::Message>> {
    // The group before counted together with all other chats.
    let channel = if old { None } else { shared.input_channel(chat)? };
    let answer = match channel {
        Some(channel) => link.call_now(&tl::functions::channels::GetMessages { channel, id }).await,
        None => link.call_now(&tl::functions::messages::GetMessages { id }).await,
    };
    Ok(take_messages(shared, answer.map_err(explain)?))
}

#[cfg(test)]
pub mod testing {
    use super::*;

    type Ask = Option<tl::functions::messages::GetHistory>;

    /// What would be asked for older messages: of the chat, and of the group it
    /// was before.
    pub fn older_requests(shared: &Shared, chat: i64, limit: u32) -> (Ask, Ask) {
        super::older_requests(shared, chat, limit).unwrap()
    }

    /// Shows a dialog the way a sync does.
    pub fn show_dialog(shared: &Arc<Shared>, d: tl::types::Dialog, top: Vec<tl::enums::Message>, first: bool) -> Vec<i64> {
        let page = Page { dialogs: vec![d.into()], messages: top, chats: Vec::new(), users: Vec::new() };
        let mut to_fill = Vec::new();
        apply(shared, &page, 0, if first { i64::MAX } else { 0 }, &mut to_fill);
        to_fill
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use confluence_core::backend::{Host, Refused};
    use confluence_core::model::Chat;

    use super::*;
    use crate::link::tests::{rpc, scripted, silent_link};
    use crate::tests::messages::found;
    use crate::tests::{ANA, Bench, bench, dialog, draft, text, user};
    use crate::updates::handle;

    /// People from 100 on, each with one message of that number.
    fn page(b: &Bench, chats: std::ops::Range<i64>) -> Page {
        let users: Vec<tl::enums::User> = chats.clone().map(|id| user(id, "x").into()).collect();
        b.shared.learn(&users, &[]);
        let line = |id: i64| tl::enums::Dialog::from(dialog(id, id as i32, id as i32, 0));
        let messages = chats.clone().map(|id| text(id as i32, id, "x").into()).collect();
        Page { dialogs: chats.map(line).collect(), messages, chats: Vec::new(), users }
    }

    fn shown(b: &Bench, chat: i64) -> Chat {
        b.host.get_chat("", &chat.to_string()).unwrap()
    }

    fn at(chat: i64) -> Offset {
        Offset { date: 1_700_000_000 + chat as i32, id: chat as i32, chat }
    }

    #[tokio::test]
    async fn the_offset_is_the_last_dated_dialog() {
        let b = bench("offset");
        let mut p = page(&b, 100..200);
        let end = apply(&b.shared, &p, 0, i64::MAX, &mut Vec::new());
        assert_eq!(end, Some(at(199)));
        // The last ones came without their message.
        p.messages.truncate(90);
        let end = apply(&b.shared, &p, 0, i64::MAX, &mut Vec::new());
        assert_eq!(following(&b.shared, &p, false, Offset::default(), end), Some(at(189)));
        // One that is kept goes on after a restart.
        let trip = Offset { date: 1_700_000_000, id: 7, chat: peers::channel(9) };
        assert_eq!(Offset::from_bytes(&trip.to_bytes()), Some(trip));
        assert_eq!(Offset::from_bytes(&[0; 3]), None);
    }

    #[tokio::test]
    async fn a_short_page_ends_the_sync() {
        let b = bench("short-page");
        let next = |p: &Page, complete, from| {
            let end = apply(&b.shared, p, 0, i64::MAX, &mut Vec::new());
            following(&b.shared, p, complete, from, end)
        };
        let full = page(&b, 100..200);
        assert_eq!(next(&full, false, Offset::default()), Some(at(199)));
        assert_eq!(next(&page(&b, 100..199), false, Offset::default()), None);
        assert_eq!(next(&full, true, Offset::default()), None);
        // Nor does one go on for ever that brings nothing new.
        assert_eq!(next(&full, false, at(199)), None);
        // A page of pinned chats is not the end of the others.
        let mut pins = full;
        for d in &mut pins.dialogs {
            let tl::enums::Dialog::Dialog(d) = d else { continue };
            d.pinned = true;
        }
        assert_eq!(next(&pins, false, Offset::default()), Some(Offset::default()));
        assert_eq!(next(&pins, false, at(100)), None);
    }

    #[tokio::test]
    async fn the_whole_list_is_read_once_and_goes_on_after_a_restart() {
        let mut b = bench("walk");
        for offset in [Some(at(ANA)), None] {
            go_on(&b.shared, 0, Some(at(ANA))).unwrap();
            go_on(&b.shared, 1, offset).unwrap();
        }
        let walks = [0, 1, 0].map(|folder| Some(Errand::Walk(folder)));
        assert_eq!(walks, [(); 3].map(|_| b.errands.try_recv().ok()));
        assert_eq!((unfinished(&b.shared).unwrap(), b.shared.store.number(WALKED).unwrap()), (vec![0], None));
        go_on(&b.shared, 0, None).unwrap();
        assert!(unfinished(&b.shared).unwrap().is_empty() && b.shared.store.number(WALKED).unwrap().is_some());

        let day = LONG_AWAY;
        // Last sync and now, whether it was read, and whether it is under way.
        assert!(needs_walk(None, day, false, false) && needs_walk(Some(day), day, false, false));
        assert!(!needs_walk(Some(day), day, false, true) && !needs_walk(Some(1), day, true, false));
        assert!(needs_walk(Some(1), day + 2, true, false) && needs_walk(Some(1), day + 2, false, true));
    }

    #[tokio::test]
    async fn what_was_there_before_the_walk_is_history() {
        let b = bench("walk-history");
        let unread = |chat: i64, top: i32| tl::types::Dialog { unread_count: 2, ..dialog(chat, top, 1, 2) };
        let show = |d: tl::types::Dialog, since| {
            let top = text(d.top_message, ANA, "x").into();
            let p = Page { dialogs: vec![d.into()], messages: vec![top], chats: Vec::new(), users: Vec::new() };
            apply(&b.shared, &p, 0, since, &mut Vec::new());
            b.shared.store.gaps().unwrap()
        };
        assert!(show(unread(ANA, 10), 1_700_000_011).is_empty());
        b.shared.forget(ANA);
        assert_eq!(show(unread(ANA, 11), 1_700_000_011), [ANA]);
        // Of what is fetched then, only what is news is announced.
        b.shared.store.set_number(WALK_SINCE, 1_700_000_011).unwrap();
        announce(&b.shared, &[text(11, ANA, "new").into(), text(10, ANA, "old").into()]);
        assert_eq!(b.notified(), ["11"]);
    }

    #[tokio::test]
    async fn the_dialog_fills_mark_mentions_and_timer() {
        let b = bench("dialog-says");
        let d = tl::types::Dialog {
            unread_mark: true,
            unread_mentions_count: 2,
            unread_reactions_count: 3,
            ttl_period: Some(86_400),
            draft: Some(draft("not sent", 1_700_000_000)),
            ..dialog(ANA, 12, 12, 0)
        };
        testing::show_dialog(&b.shared, d, vec![text(12, ANA, "last").into()], true);
        let ana = shown(&b, ANA);
        assert_eq!((ana.marked_unread, ana.unread, ana.mentions, ana.unseen_reactions), (true, 0, 2, 3));
        assert_eq!((ana.disappearing, ana.draft.as_deref()), (Some(86_400), Some("not sent")));
        assert_eq!(b.shared.store.listed(ANA).unwrap().folder, 0);
        // All of it is over with the next one that does not say so.
        testing::show_dialog(&b.shared, dialog(ANA, 12, 12, 0), vec![text(12, ANA, "last").into()], true);
        let ana = shown(&b, ANA);
        assert_eq!((ana.marked_unread, ana.mentions, ana.unseen_reactions, ana.draft), (false, 0, 0, None));
        assert_eq!(ana.disappearing, None);
    }

    #[tokio::test]
    async fn the_mark_is_written_and_read_back() {
        let b = bench("mark");
        b.shared.update_chat(ANA, |_| {});
        let request = mark_request(&b.shared, ANA, true).unwrap();
        let tl::enums::InputDialogPeer::Peer(asked) = request.peer else { panic!("another peer") };
        assert_eq!((request.unread, asked.peer), (true, b.shared.input(ANA).unwrap()));
        updates::mark_unread(&b.shared, ANA, true);
        let ana = shown(&b, ANA);
        // It is a mark, and no message to count.
        assert_eq!((ana.marked_unread, ana.unread), (true, 0));
        let peer = tl::types::DialogPeer { peer: peers::testing::peer(ANA) };
        handle(
            &b.shared,
            &tl::types::UpdateDialogUnreadMark { unread: false, peer: peer.into(), saved_peer_id: None }.into(),
        );
        assert!(!shown(&b, ANA).marked_unread);
    }

    #[tokio::test]
    async fn reading_clears_the_mark() {
        let b = bench("mark-read");
        b.shared.update_chat(ANA, |_| {});
        updates::mark_unread(&b.shared, ANA, true);
        b.shared.store.owe_read(ANA).unwrap();
        b.shared.update_chat(ANA, |_| {});
        assert!(!shown(&b, ANA).marked_unread);
        assert_eq!(b.shared.store.owed_seen().unwrap(), [(ANA, seen::MARK)]);
        // It stays owed for as long as the server says nothing.
        let (link, _pool) = silent_link();
        assert!(tokio::time::timeout(Duration::from_millis(50), flush_reads(&b.shared, &link)).await.is_err());
        assert_eq!(b.shared.store.owed_seen().unwrap(), [(ANA, seen::MARK)]);
        // A refusal is an answer, a pause is none.
        assert!(unless_later(Err(rpc(400, "PEER_ID_INVALID"))).is_ok());
        assert!(unless_later(Err(rpc(420, "FLOOD_WAIT_5"))).is_err());
    }

    /// The pinned chats, by their places.
    fn pins(b: &Bench) -> Vec<(i64, Option<u32>)> {
        let all = [ANA, 6, 7].map(|id| shown(b, id));
        let mut pins: Vec<_> = all.iter().filter(|c| c.pinned).map(|c| (c.id.parse().unwrap(), c.pin_order)).collect();
        pins.sort_by_key(|p| p.1);
        pins
    }

    fn three(name: &str) -> Bench {
        let b = bench(name);
        b.shared.learn(&[user(6, "Leo").into(), user(7, "Eva").into()], &[]);
        [ANA, 6, 7].into_iter().for_each(|id| b.shared.update_chat(id, |_| {}));
        b
    }

    fn pin(peer: i64, pinned: bool) -> tl::enums::Update {
        let peer = tl::types::DialogPeer { peer: peers::testing::peer(peer) }.into();
        tl::types::UpdateDialogPinned { pinned, folder_id: None, peer }.into()
    }

    #[tokio::test]
    async fn pinned_order_comes_from_the_server() {
        let b = three("pins");
        // One that is pinned here only.
        b.shared.update_chat(ANA, |c| c.pinned = true);
        take_pins(&b.shared, 0, &[ANA]);
        let line = |id| tl::enums::Dialog::from(tl::types::Dialog { pinned: true, ..dialog(id, 1, 1, 0) });
        let messages = vec![text(1, 7, "x").into(), text(1, 6, "x").into()];
        let page = Page { dialogs: vec![line(7), line(6)], messages, chats: Vec::new(), users: Vec::new() };
        keep_pins(&b.shared, &page, 0);
        assert_eq!(pins(&b), [(7, Some(0)), (6, Some(1))]);
        let ana = shown(&b, ANA);
        assert_eq!((ana.pinned, ana.pin_order), (false, None));
    }

    #[tokio::test]
    async fn a_new_pin_is_first() {
        let b = three("new-pin");
        for chat in [ANA, 6, 7] {
            handle(&b.shared, &pin(chat, true));
        }
        assert_eq!(pins(&b), [(7, Some(0)), (6, Some(1)), (ANA, Some(2))]);
        // Told twice, as the answer and as news, it stays where it is.
        handle(&b.shared, &pin(ANA, true));
        assert_eq!(pins(&b), [(7, Some(0)), (6, Some(1)), (ANA, Some(2))]);
        handle(&b.shared, &pin(6, false));
        assert_eq!(pins(&b), [(7, Some(0)), (ANA, Some(1))]);
    }

    #[tokio::test]
    async fn an_order_update_reorders() {
        let mut b = three("reorder");
        take_pins(&b.shared, 0, &[ANA, 6]);
        while b.errands.try_recv().is_ok() {}
        let order = |ids: &[i64]| {
            let peer = |id: &i64| tl::types::DialogPeer { peer: peers::testing::peer(*id) }.into();
            Some(ids.iter().map(peer).collect())
        };
        let news = |folder_id, order| tl::types::UpdatePinnedDialogs { folder_id, order }.into();
        handle(&b.shared, &news(None, order(&[7, ANA])));
        assert_eq!(pins(&b), [(7, Some(0)), (ANA, Some(1))]);
        // Without the order it has to be asked for.
        handle(&b.shared, &news(Some(1), None));
        assert_eq!(b.errands.try_recv().ok(), Some(Errand::Pins(1)));
        assert_eq!(pins(&b).len(), 2);
    }

    #[test]
    fn a_full_list_has_its_sentence() {
        let e = errors::refused(rpc(400, "PINNED_DIALOGS_TOO_MUCH"));
        assert_eq!(e.downcast_ref::<Refused>().unwrap().0, "The limit of pinned chats is reached");
    }

    fn history_of(chat: i64, id: &str, b: &Bench) -> tl::functions::messages::GetHistory {
        let asked = around_request(&b.shared, chat.into(), MessageRef::parse(id).unwrap(), 50).unwrap();
        let Some(Around::History(request)) = asked else { panic!("{asked:?}") };
        request
    }

    #[tokio::test]
    async fn the_newest_window_starts_at_the_end() {
        let b = bench("window-newest");
        let r = history_request(b.shared.input(ANA).unwrap(), Window::newest(FIRST_MESSAGES), 0);
        assert_eq!((r.offset_id, r.offset_date, r.add_offset, r.limit, r.min_id, r.max_id), (0, 0, 0, 30, 0, 0));
    }

    #[tokio::test]
    async fn the_window_around_a_message_has_it_in_the_middle() {
        let b = bench("window-around");
        let r = history_of(ANA, "40", &b);
        assert_eq!((r.offset_id, r.add_offset, r.limit), (40, -25, 50));
        assert_eq!(r.peer, b.shared.input(ANA).unwrap());
        // Under one message it is the same.
        let to = ChatRef::parse("-1000000000009/77").unwrap();
        let asked = around_request(&b.shared, to, 80.into(), 500).unwrap();
        let Some(Around::Thread(r)) = asked else { panic!("{asked:?}") };
        assert_eq!((r.msg_id, r.offset_id, r.add_offset, r.limit), (77, 80, -50, 100));
        // What waits for its hour is nowhere yet, and there was no group.
        for id in ["s40", "g40"] {
            assert_eq!(around_request(&b.shared, ANA.into(), MessageRef::parse(id).unwrap(), 50).unwrap(), None);
        }
    }

    #[tokio::test]
    async fn a_window_of_any_size_has_its_message() {
        use tl::Deserializable;
        let b = bench("window-small");
        // What the server does with a history of a hundred messages.
        let link = scripted(|_, request| {
            let r = tl::functions::messages::GetHistory::from_bytes(&request[4..]).unwrap();
            let first = (101 - r.offset_id + r.add_offset).max(0) as usize;
            let all = (1..=100).rev().map(|id| text(id, ANA, "x").into());
            found(all.skip(first).take(r.limit as usize).collect())
        });
        for limit in [1, 2, 3, 50] {
            assert!(around(&b.shared, &link, ANA.into(), 40.into(), limit).await.unwrap(), "{limit}");
        }
        assert_eq!(link.asked().len(), 4);
    }

    #[tokio::test]
    async fn the_window_before_a_message_ends_with_it() {
        let b = bench("window-older");
        updates::keep_history(&b.shared, &[text(40, ANA, "x").into()]);
        let r = testing::older_requests(&b.shared, ANA, 50).0.unwrap();
        assert_eq!((r.offset_id, r.add_offset, r.limit), (40, 0, 50));
    }

    #[tokio::test]
    async fn a_window_leaves_the_gap_marks_alone() {
        let b = bench("window-gap");
        updates::keep_history(&b.shared, &[text(90, ANA, "b").into(), text(80, ANA, "a").into()]);
        b.shared.store.open_gap(ANA, 90).unwrap();
        let before = b.shared.store.chat(ANA).unwrap();
        let link = scripted(|_, _| found(vec![text(41, ANA, "z").into(), text(40, ANA, "y").into()]));
        assert!(around(&b.shared, &link, ANA.into(), 40.into(), 50).await.unwrap());
        let state = b.shared.store.chat(ANA).unwrap();
        assert_eq!((state.gap_from, state.filled, state.read_in), (before.gap_from, before.filled, before.read_in));
        // Paging back goes on where the history that is here ends.
        assert_eq!(testing::older_requests(&b.shared, ANA, 50).0.unwrap().offset_id, 80);
        assert_eq!(b.shared.store.newest(ANA).unwrap(), Some(90));
        assert!(b.host.get_message("", "5", "40").is_some());
    }

    #[tokio::test]
    async fn a_missing_target_is_false() {
        let b = bench("window-missing");
        let ask = async |link: Link| around(&b.shared, &link, ANA.into(), 40.into(), 50).await;
        let others = || found(vec![text(41, ANA, "z").into(), text(39, ANA, "y").into()]);
        assert!(!ask(scripted(move |_, _| others())).await.unwrap());
        assert!(!ask(scripted(|_, _| Err(rpc(400, "MSG_ID_INVALID")))).await.unwrap());
        let e = ask(scripted(|_, _| Err(rpc(400, "CHANNEL_PRIVATE")))).await.unwrap_err();
        assert!(e.downcast_ref::<Refused>().is_some());
        // Without a connection nobody knows.
        assert!(ask(crate::link::tests::dead_link()).await.is_err());
    }

    #[tokio::test]
    async fn an_album_at_the_edge() {
        let b = bench("window-album");
        let of = |id| tl::enums::Message::from(tl::types::Message { grouped_id: Some(77), ..text(id, ANA, "") });
        // Its other pictures are outside of the window.
        let link = scripted(move |_, _| found(vec![text(41, ANA, "z").into(), of(40), of(39)]));
        assert!(around(&b.shared, &link, ANA.into(), 40.into(), 50).await.unwrap());
        assert_eq!(b.host.get_message("", "5", "39").unwrap().album.as_deref(), Some("77"));
        assert!(b.host.get_message("", "5", "38").is_none());
    }
}
