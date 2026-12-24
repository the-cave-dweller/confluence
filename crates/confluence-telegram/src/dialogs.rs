//! The chat list and history: what was missed while away and what is older.

use std::sync::Arc;

use anyhow::Result;
use grammers_tl_types as tl;

use crate::background::Errand;
use crate::ids::MessageRef;
use crate::link::{Link, explain, is_network};
use crate::peers::{self, Kind};
use crate::shared::{Shared, now_ms, silenced};
use crate::{info, origin, updates};

const PAGE: i32 = 100;
/// Pages of the chat list read the first time, and at most later.
const MAX_PAGES: u32 = 5;
/// Chats that get their latest messages right after linking.
const FILLED_AT_FIRST: usize = 40;
const FIRST_MESSAGES: i32 = 30;
/// Pages of missed messages fetched per chat.
const MAX_MISSED_PAGES: usize = 5;
/// Missed messages of one chat that raise a notification.
const MAX_NOTIFIED: usize = 10;
/// Chats changed this long before the last sync are looked at again.
const OVERLAP: i64 = 24 * 3600;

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
        match result {
            Err(e) if is_network(&e) || matches!(&e, grammers_client::InvocationError::Rpc(r) if r.code == 420) => {
                return Err(e.into());
            }
            // Left or deleted since: nobody waits for this one.
            Err(e) => log::warn!("[telegram] marking a chat as read: {e}"),
            Ok(()) => {}
        }
        shared.store.read_sent(chat, until)?;
    }
    Ok(())
}

/// Takes back a mark set by hand on another device.
pub async fn unmark(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    if shared.store.marked(chat)? {
        let peer = tl::types::InputDialogPeer { peer: shared.input(chat)? }.into();
        link.call(&tl::functions::messages::MarkDialogUnread { unread: false, parent_peer: None, peer }).await?;
        shared.store.set_marked(chat, false)?;
    }
    Ok(())
}

async fn read_defaults(shared: &Shared, link: &Link) -> Result<()> {
    use tl::enums::InputNotifyPeer as N;
    for (peer, kind) in
        [(N::InputNotifyUsers, Kind::User), (N::InputNotifyChats, Kind::Group), (N::InputNotifyBroadcasts, Kind::Channel)]
    {
        let settings = link.call(&tl::functions::account::GetNotifySettings { peer }).await?;
        shared.set_muted_by_default(kind, silenced(&settings).unwrap_or(false));
    }
    Ok(())
}

/// Brings the chat list up to date and queues what it shows to be missing.
pub async fn sync(shared: &Arc<Shared>, link: &Link) -> Result<()> {
    flush_reads(shared, link).await?;
    read_defaults(shared, link).await?;
    let started = now_ms() / 1000;
    let last = shared.store.number("synced")?;
    let mut to_fill = Vec::new();
    for folder in [0, 1] {
        let mut offset = (0, 0, tl::enums::InputPeer::Empty);
        for page in 0..MAX_PAGES {
            let request = tl::functions::messages::GetDialogs {
                exclude_pinned: page > 0,
                folder_id: Some(folder),
                offset_date: offset.0,
                offset_id: offset.1,
                offset_peer: offset.2.clone(),
                limit: PAGE,
                hash: 0,
            };
            use tl::enums::messages::Dialogs as D;
            let (answer, complete) = match link.call(&request).await? {
                D::Dialogs(d) => {
                    (Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users }, true)
                }
                D::Slice(d) => {
                    (Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users }, false)
                }
                D::NotModified(_) => break,
            };
            let end = apply(shared, &answer, folder == 1, last.is_none(), &mut to_fill);
            let Some((chat, id, date)) = end.filter(|_| !complete) else { break };
            if last.is_some_and(|last| i64::from(date) < last - OVERLAP) {
                break;
            }
            let Ok(peer) = shared.input(chat) else { break };
            offset = (date, id, peer);
        }
    }
    // Missed messages first: as history they would not be announced.
    for chat in shared.store.gaps()? {
        shared.errand(Errand::CatchUp(chat));
    }
    for (i, chat) in to_fill.into_iter().enumerate() {
        if last.is_some() || i < FILLED_AT_FIRST {
            shared.errand(Errand::Fill(chat));
        }
    }
    shared.store.set_number("synced", started)
}

/// Shows the chats of a page. Returns the newest message of the last one that
/// is not pinned, where the next page starts.
fn apply(
    shared: &Arc<Shared>,
    page: &Page,
    archived: bool,
    first: bool,
    to_fill: &mut Vec<i64>,
) -> Option<(i64, i32, i32)> {
    shared.learn(&page.users, &page.chats);
    let mut end = None;
    for dialog in &page.dialogs {
        let tl::enums::Dialog::Dialog(d) = dialog else { continue };
        let chat = peers::of(&d.peer);
        let top = page.messages.iter().find(|m| position(m).is_some_and(|p| (p.0, p.1) == (chat, d.top_message)));
        if !d.pinned && let Some(position) = top.and_then(position) {
            end = Some(position);
        }
        if let Err(e) = show(shared, d, top, archived, first, to_fill) {
            log::error!("[telegram] saving a chat: {e:#}");
        }
    }
    end
}

fn show(
    shared: &Arc<Shared>,
    d: &tl::types::Dialog,
    top: Option<&tl::enums::Message>,
    archived: bool,
    first: bool,
    to_fill: &mut Vec<i64>,
) -> Result<()> {
    let chat = peers::of(&d.peer);
    let Some(peer) = shared.peer(chat).filter(|p| !p.gone) else { return Ok(()) };
    let known = shared.store.newest(chat)?;
    let state = shared.store.chat(chat)?;
    let muted = silenced(&d.notify_settings).unwrap_or_else(|| shared.muted_by_default(peer.kind));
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
    shared.update_chat(chat, |c| {
        c.name = shared.chat_name(&peer);
        c.kind = peer.kind.chat();
        c.muted = muted;
        c.pinned = d.pinned;
        c.archived = archived;
        c.disappearing = disappearing;
        if current {
            c.unread = (d.unread_count.max(0) as u32).max(u32::from(d.unread_mark));
        }
    });
    shared.store.set_marked(chat, d.unread_mark)?;
    if current {
        shared.store.read_in(chat, d.read_inbox_max_id)?;
    }
    updates::read_there(shared, chat, d.read_outbox_max_id);
    match known {
        // What is missing is fetched, and only then announced.
        Some(known) if known < d.top_message => shared.store.open_gap(chat, known)?,
        Some(_) => {}
        None if !first && d.unread_count > 0 => {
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
    let archived = d.dialogs.iter().any(|d| matches!(d, tl::enums::Dialog::Dialog(d) if d.folder_id == Some(1)));
    let page = Page { dialogs: d.dialogs, messages: d.messages, chats: d.chats, users: d.users };
    let mut to_fill = Vec::new();
    apply(shared, &page, archived, false, &mut to_fill);
    for chat in shared.store.gaps()? {
        shared.errand(Errand::CatchUp(chat));
    }
    to_fill.into_iter().for_each(|chat| shared.errand(Errand::Fill(chat)));
    Ok(())
}

fn history_request(
    peer: tl::enums::InputPeer,
    before: i32,
    after: i32,
    limit: i32,
) -> tl::functions::messages::GetHistory {
    tl::functions::messages::GetHistory {
        peer,
        offset_id: before,
        offset_date: 0,
        add_offset: 0,
        limit,
        max_id: 0,
        min_id: after,
        hash: 0,
    }
}

/// A page of messages before `before` (zero for the end) and after `after`,
/// newest first.
async fn history(
    shared: &Shared,
    link: &Link,
    chat: i64,
    before: i32,
    after: i32,
    limit: i32,
) -> Result<Vec<tl::enums::Message>> {
    let request = history_request(shared.input(chat)?, before, after, limit);
    Ok(take_messages(shared, link.call(&request).await.map_err(explain)?))
}

/// The latest messages of a chat, newest first, without a word to anybody.
/// Whoever asks for them does not wait for the server.
pub async fn latest(shared: &Shared, link: &Link, chat: i64, limit: i32) -> Result<Vec<tl::enums::Message>> {
    let request = history_request(shared.input(chat)?, 0, 0, limit);
    Ok(take_messages(shared, link.call_now(&request).await.map_err(explain)?))
}

/// Fetches the latest messages of a chat that has none or one.
pub async fn fill(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    if shared.store.chat(chat)?.filled {
        return Ok(());
    }
    let messages = history(shared, link, chat, 0, 0, FIRST_MESSAGES).await?;
    updates::keep_history(shared, &messages);
    shared.store.set_filled(chat)
}

/// Fetches what a chat got while there was no connection.
pub async fn catch_up(shared: &Arc<Shared>, link: &Link, chat: i64) -> Result<()> {
    let Some(from) = shared.store.chat(chat)?.gap_from else { return Ok(()) };
    let mut missed = Vec::new();
    let mut before = 0;
    for page in 0..MAX_MISSED_PAGES {
        let messages = history(shared, link, chat, before, from, PAGE).await?;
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

/// Stores missed messages, given newest first, and announces the last ones.
pub fn announce(shared: &Arc<Shared>, missed: &[tl::enums::Message]) {
    for (age, message) in missed.iter().enumerate().rev() {
        updates::receive(shared, message, age < MAX_NOTIFIED);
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
    let before = origin::before(shared, chat)?.map(|(group, from)| history_request(group, from, 0, limit));
    let own = match &before {
        Some(_) if oldest == 1 => None,
        _ => Some(history_request(shared.input(chat)?, oldest, 0, limit)),
    };
    Ok((own, before))
}

/// Asks for one message again, for a fresh permit to download its file. `None`
/// when the server has it no more.
pub async fn message(shared: &Shared, link: &Link, chat: i64, id: MessageRef) -> Result<Option<tl::enums::Message>> {
    let (old, id) = id.filed()?;
    let ids = vec![tl::types::InputMessageId { id }.into()];
    // The group before counted together with all other chats.
    let channel = if old { None } else { shared.input_channel(chat)? };
    let answer = match channel {
        Some(channel) => link.call_now(&tl::functions::channels::GetMessages { channel, id: ids }).await,
        None => link.call_now(&tl::functions::messages::GetMessages { id: ids }).await,
    };
    let messages = take_messages(shared, answer.map_err(explain)?);
    Ok(messages.into_iter().find(|m| position(m).is_some_and(|p| p.1 == id)))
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
        apply(shared, &page, false, first, &mut to_fill);
        to_fill
    }
}
