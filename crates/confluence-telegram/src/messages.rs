//! What the user does to messages that are there: reacting, editing, deleting
//! and pinning them, and asking who has seen one.
//!
//! The server is asked first, and what it says is shown. Some of its answers
//! say nothing of what changed; what follows from those is shown here, since
//! the device that asks gets no news of it.

use std::sync::Arc;

use anyhow::{Context, Error, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::background::Errand;
use crate::ids::{ChatRef, MessageRef, Thread};
use crate::link::Link;
use crate::peers::{self, Kind};
use crate::shared::{Shared, check, now_ms};
use crate::store::bit;
use crate::{caps, convert, entities, errors, info, manage, media, updates, words};

/// Messages in one request.
pub const AT_ONCE: usize = 100;
/// The first message of a supergroup says that it was made, and stays.
const FIRST: i32 = 1;
/// People in one answer about who reacted, and how many are asked for in all.
const REACTED: i32 = 50;
const REACTED_IN_ALL: usize = 200;

/// The chat of Telegram's that has a message, and its number there.
pub fn place(shared: &Shared, to: ChatRef, id: MessageRef) -> Result<(i64, i32)> {
    match id {
        MessageRef::Plain(id) => Ok((to.peer, id)),
        // Its chat is still there, although nobody can write to it.
        MessageRef::Old(id) => Ok((shared.store.origin(to.peer)?.context(words::NO_SUCH_MESSAGE)?.peer, id)),
        MessageRef::Scheduled(_) => Err(Error::msg(words::NOT_FOR_THIS_KIND)),
    }
}

/// A message as the daemon shows it.
fn shown(shared: &Shared, chat: i64, id: MessageRef) -> Option<Message> {
    shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string())
}

fn refusal(sentence: &str) -> Error {
    Refused(sentence.into()).into()
}

// Reacting

/// The own reactions to a message, the oldest first.
fn own_reactions(shared: &Shared, chat: i64, id: i32) -> Vec<String> {
    match check("reading the own reactions", shared.store.chosen(chat, id)) {
        Some(chosen) => chosen.split(' ').filter(|name| !name.is_empty()).map(str::to_string).collect(),
        // Stored by an earlier version, or never told.
        None => {
            let all = shown(shared, chat, id.into()).map(|m| m.reactions).unwrap_or_default();
            all.into_iter().filter(|r| r.mine).map(|r| r.emoji).collect()
        }
    }
}

/// What the own reactions are once this one was pressed: one that is there goes
/// away, and one that is not takes the place of the oldest when there are as
/// many as one person may have.
fn after_pressing(mut own: Vec<String>, pressed: &str, most: usize) -> Vec<String> {
    // The same sign comes with and without the mark that gives it colours.
    let bare = |name: &str| name.trim_end_matches('\u{fe0f}').to_string();
    own.retain(|name| name != convert::PAID_REACTION);
    if pressed.is_empty() {
        return Vec::new();
    }
    let before = own.len();
    own.retain(|name| bare(name) != bare(pressed));
    if own.len() == before {
        own.push(pressed.to_string());
        own.drain(..own.len().saturating_sub(most.max(1)));
    }
    own
}

/// The server wants all of them each time.
fn react_request(shared: &Shared, chat: i64, id: i32, pressed: &str) -> Result<messages::SendReaction> {
    // It would cost something, which nobody was asked about.
    ensure!(pressed != convert::PAID_REACTION, Refused(words::NOT_THIS_REACTION.into()));
    let most = shared.config().pick(shared.is_premium()).reactions_each;
    let all = after_pressing(own_reactions(shared, chat, id), pressed, most as usize);
    Ok(messages::SendReaction {
        big: false,
        add_to_recent: false,
        peer: shared.input(chat)?,
        msg_id: id,
        reaction: Some(all.iter().flat_map(|name| convert::reaction(name)).collect()),
    })
}

/// Adds or takes away a reaction; with an empty one all of them go.
pub async fn react(shared: &Arc<Shared>, link: &Link, chat: i64, id: i32, pressed: &str) -> Result<()> {
    match link.call(&react_request(shared, chat, id, pressed)?).await {
        Ok(answer) => {
            updates::apply(shared, &answer, |u| matches!(u, tl::enums::Update::MessageReactions(_)));
            Ok(())
        }
        // It is that way already.
        Err(e) if e.is("MESSAGE_NOT_MODIFIED") => Ok(()),
        Err(e) => Err(errors::refused(e)),
    }
}

// Opening

/// Tells that a message was listened to, or what is in it looked at.
pub async fn open(shared: &Shared, link: &Link, to: ChatRef, id: MessageRef) -> Result<()> {
    let (peer, number) = place(shared, to, id)?;
    let ids = vec![number];
    let result = match shared.input_channel(peer)? {
        Some(channel) => link.call(&channels::ReadMessageContents { channel, id: ids }).await.map(drop),
        None => link.call(&messages::ReadMessageContents { id: ids }).await.map(drop),
    };
    result.map_err(errors::refused)?;
    check("saving a message", shared.store.set_opened(to.peer, id));
    // This device gets no news of it.
    shared.host.message_played(&shared.account, &to.peer.to_string(), &id.to_string());
    Ok(())
}

// Deleting

#[derive(Debug, PartialEq)]
enum Deletion {
    /// People, bots and basic groups, whose messages share one numbering.
    Common(messages::DeleteMessages),
    Channel(channels::DeleteMessages),
    Scheduled(messages::DeleteScheduledMessages),
}

impl Deletion {
    async fn ask(&self, link: &Link) -> Result<(), InvocationError> {
        match self {
            Deletion::Common(r) => link.call(r).await.map(drop),
            Deletion::Channel(r) => link.call(r).await.map(drop),
            Deletion::Scheduled(r) => link.call(r).await.map(drop),
        }
    }
}

/// What to ask to delete messages, and which go with each request.
fn deletions(
    shared: &Shared,
    to: ChatRef,
    ids: &[MessageRef],
    for_everyone: bool,
) -> Result<Vec<(Deletion, Vec<MessageRef>)>> {
    let channel = shared.input_channel(to.peer)?;
    let of = |wanted: fn(&MessageRef) -> bool| ids.iter().copied().filter(wanted).collect::<Vec<_>>();
    let plain = of(|id| matches!(id, MessageRef::Plain(_)));
    ensure!(for_everyone || channel.is_none() || plain.is_empty(), Refused(words::ONLY_FOR_EVERYONE.into()));
    let number = |id: &MessageRef| match id {
        MessageRef::Plain(id) | MessageRef::Old(id) | MessageRef::Scheduled(id) => *id,
    };
    let common = |id| Deletion::Common(messages::DeleteMessages { revoke: for_everyone, id });
    let mut all = Vec::new();
    for ids in plain.chunks(AT_ONCE) {
        let id = ids.iter().map(number).collect();
        let request = match channel.clone() {
            Some(channel) => Deletion::Channel(channels::DeleteMessages { channel, id }),
            None => common(id),
        };
        all.push((request, ids.to_vec()));
    }
    // What was said in the group before is counted as it was there.
    for ids in of(|id| matches!(id, MessageRef::Old(_))).chunks(AT_ONCE) {
        all.push((common(ids.iter().map(number).collect()), ids.to_vec()));
    }
    for ids in of(|id| matches!(id, MessageRef::Scheduled(_))).chunks(AT_ONCE) {
        let request = messages::DeleteScheduledMessages {
            peer: shared.input(to.peer)?,
            id: ids.iter().map(number).collect(),
        };
        all.push((Deletion::Scheduled(request), ids.to_vec()));
    }
    Ok(all)
}

/// Deletes messages, for everybody or for this account only.
pub async fn delete(
    shared: &Arc<Shared>,
    link: &Link,
    to: ChatRef,
    ids: &[MessageRef],
    for_everyone: bool,
) -> Result<()> {
    let stays = |id: &MessageRef| peers::as_channel(to.peer).is_some() && *id == MessageRef::Plain(FIRST);
    let (first, ids): (Vec<_>, Vec<_>) = ids.iter().copied().partition(stays);
    for (request, ids) in deletions(shared, to, &ids, for_everyone)? {
        match request.ask(link).await {
            Ok(()) => {}
            // They are not there any more.
            Err(e) if e.is("MESSAGE_ID_INVALID") || e.is("MESSAGE_IDS_EMPTY") => {}
            Err(e) if e.is("MESSAGE_DELETE_FORBIDDEN") => return Err(refusal(words::TOO_LATE_TO_DELETE)),
            Err(e) => return Err(errors::refused(e)),
        }
        updates::gone(shared, to.peer, &ids);
    }
    ensure!(first.is_empty(), Refused(words::TOO_LATE_TO_DELETE.into()));
    Ok(())
}

// Editing

/// The formatting of a text that was changed without a word about it: whatever
/// lies wholly in what stayed the same at the beginning or at the end.
fn kept_formatting(before: &str, formatting: &[TextEntity], after: &str) -> Vec<TextEntity> {
    let (old, new): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
    let shorter = old.len().min(new.len());
    let front = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let back = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a == b).count().min(shorter - front);
    let kept = |e: &TextEntity| {
        let (start, end) = (e.start as usize, e.start as usize + e.len as usize);
        if end <= front {
            return Some(e.clone());
        }
        (start >= old.len() - back && end <= old.len())
            .then(|| TextEntity { start: (start + new.len() - old.len()) as u32, ..e.clone() })
    };
    formatting.iter().filter_map(kept).collect()
}

/// The hour a message waits for, in seconds.
fn hour(shared: &Shared, to: ChatRef, id: MessageRef) -> Result<Option<i32>> {
    let MessageRef::Scheduled(_) = id else { return Ok(None) };
    let sent = shared.store.token_of(to.peer, &id.to_string())?.and_then(|token| token.at);
    let at = sent.or_else(|| shown(shared, to.peer, id).map(|m| m.ts)).context(words::NO_SUCH_MESSAGE)?;
    Ok(Some(i32::try_from(at / 1000)?))
}

/// What to ask to give a message another text, and the formatting it has then.
fn edit_request(
    shared: &Shared,
    to: ChatRef,
    id: MessageRef,
    body: &str,
    formatting: Option<&[TextEntity]>,
) -> Result<(messages::EditMessage, Vec<TextEntity>)> {
    let formatting = match (formatting, shown(shared, to.peer, id)) {
        (Some(formatting), _) => formatting.to_vec(),
        (None, Some(Message { content: Content::Text { body: before }, entities, .. })) => {
            kept_formatting(&before, &entities, body)
        }
        (None, Some(Message { content: Content::Media(m), entities, .. })) => {
            kept_formatting(m.caption.as_deref().unwrap_or_default(), &entities, body)
        }
        (None, _) => Vec::new(),
    };
    let schedule_date = hour(shared, to, id)?;
    let (peer, id) = match id {
        MessageRef::Scheduled(id) => (to.peer, id),
        id => place(shared, to, id)?,
    };
    let request = messages::EditMessage {
        no_webpage: false,
        invert_media: false,
        peer: shared.input(peer)?,
        id,
        message: Some(body.to_string()),
        media: None,
        reply_markup: None,
        entities: entities::sent(shared, body, &formatting, shared.may_send_custom_emoji(peer)),
        schedule_date,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: None,
    };
    Ok((request, formatting))
}

/// Gives a message another text; that of a file is its caption.
pub async fn edit(
    shared: &Arc<Shared>,
    link: &Link,
    to: ChatRef,
    id: MessageRef,
    body: &str,
    formatting: Option<&[TextEntity]>,
) -> Result<()> {
    let (mut request, mut formatting) = edit_request(shared, to, id, body, formatting)?;
    let mut answer = link.call(&request).await;
    if matches!(&answer, Err(e) if e.is("ENTITY_BOUNDS_INVALID")) && request.entities.take().is_some() {
        log::warn!("[telegram] the server did not take the formatting of an edit, it goes without");
        formatting.clear();
        answer = link.call(&request).await;
    }
    match answer {
        Ok(answer) => updates::keep_edit(shared, to.peer, id, body, formatting, &answer),
        // It says so already.
        Err(e) if e.is("MESSAGE_NOT_MODIFIED") => {}
        Err(e) if e.is("MESSAGE_EDIT_TIME_EXPIRED") => {
            // What was known of the time there is was not true.
            info::changed(shared, to.peer);
            return Err(refusal(words::TOO_LATE_TO_EDIT));
        }
        Err(e) if e.is("MESSAGE_EMPTY") => return Err(refusal(words::EMPTY_MESSAGE)),
        Err(e) => return Err(errors::refused(e)),
    }
    Ok(())
}

// Pinning

/// What is to become of a message above its chat.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub id: MessageRef,
    pub pinned: bool,
    pub notify: bool,
    /// Not for the other side.
    pub only_me: bool,
}

fn pin_request(shared: &Shared, to: ChatRef, pin: Pin) -> Result<messages::UpdatePinnedMessage> {
    let (peer, id) = place(shared, to, pin.id)?;
    Ok(messages::UpdatePinnedMessage {
        silent: !pin.notify,
        unpin: !pin.pinned,
        // Only with somebody else there are two sides.
        pm_oneside: pin.only_me && peer > 0 && peer != shared.me(),
        peer: shared.input(peer)?,
        id,
    })
}

fn not_pinned(e: InvocationError) -> Error {
    if e.is("PIN_RESTRICTED") || e.is("BOT_ONESIDE_NOT_AVAIL") {
        return refusal(words::NOT_PINNED_HERE);
    }
    errors::refused(e)
}

pub async fn pin(shared: &Arc<Shared>, link: &Link, to: ChatRef, pin: Pin) -> Result<()> {
    use tl::enums::Update as U;
    let told = match link.call(&pin_request(shared, to, pin)?).await {
        Ok(answer) => {
            updates::apply(shared, &answer, |u| matches!(u, U::PinnedMessages(_) | U::PinnedChannelMessages(_)))
        }
        // It is that way already.
        Err(e) if e.is("CHAT_NOT_MODIFIED") => false,
        Err(e) => return Err(not_pinned(e)),
    };
    if !told {
        updates::pinned(shared, to.peer, &[pin.id], pin.pinned);
    }
    Ok(())
}

/// Takes all pins off a chat, or off a part of one.
pub async fn unpin_all(shared: &Arc<Shared>, link: &Link, to: ChatRef) -> Result<()> {
    let top_msg_id = match to.thread {
        None => None,
        Some(Thread::Message(root)) => Some(root),
        Some(Thread::Person(_)) => return Err(Error::msg(words::NOT_FOR_THIS_KIND)),
    };
    let request = messages::UnpinAllMessages { peer: shared.input(to.peer)?, top_msg_id, saved_peer_id: None };
    manage::in_pieces(|| link.call(&request)).await.map_err(not_pinned)?;
    // What was asked about the chat names the old ones.
    info::changed(shared, to.peer);
    if top_msg_id.is_none() {
        updates::all_unpinned(shared, to.peer);
    }
    // Which of them were in a part of the chat is not known here, nor whether
    // somebody has pinned another one since.
    shared.errand(Errand::Pinned(to.peer));
    Ok(())
}

// Who has seen it

/// Who can be asked about having read a message.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Readers {
    /// The server does not tell.
    Unknown,
    /// Nobody has, which is known without asking.
    Nobody,
    Person,
    Group,
}

fn readers(shared: &Shared, chat: i64, id: MessageRef, message: &Message, now: Timestamp) -> Readers {
    let (Some(peer), MessageRef::Plain(id)) = (shared.peer(chat), id) else { return Readers::Unknown };
    if !message.outgoing || chat == shared.me() || chat == caps::SERVICE_CHAT || peer.bot {
        return Readers::Unknown;
    }
    let config = shared.config();
    let allowed = config.pick(shared.is_premium());
    let younger = |window: u32| now - message.ts < i64::from(window) * 1000;
    match peer.kind {
        Kind::User if id > check("reading a chat", shared.store.chat(chat)).read_out => Readers::Nobody,
        Kind::User if allowed.read_date_window.is_none_or(younger) => Readers::Person,
        Kind::Group | Kind::Supergroup => {
            let few = peer.members.is_some_and(|n| n.unsigned_abs() <= allowed.seen_by_members);
            if few && younger(allowed.seen_by_window) { Readers::Group } else { Readers::Unknown }
        }
        _ => Readers::Unknown,
    }
}

fn receipt(shared: &Shared, user: i64, at: i32) -> Receipt {
    Receipt {
        user: user.to_string(),
        name: shared.person(user),
        avatar: shared.peer(user).and_then(|peer| media::avatar(shared, &peer)),
        ts: (at > 0).then(|| i64::from(at) * 1000),
        emoji: None,
    }
}

/// When the other side of a private chat read a message. It may keep that to
/// itself, or the account does.
fn read_by_person(
    shared: &Shared,
    chat: i64,
    answer: Result<tl::enums::OutboxReadDate, InvocationError>,
) -> Option<Vec<Receipt>> {
    match answer {
        Ok(tl::enums::OutboxReadDate::Date(read)) => Some(vec![receipt(shared, chat, read.date)]),
        Err(e) if e.is("MESSAGE_NOT_READ_YET") => Some(Vec::new()),
        Err(e) => {
            log::info!("[telegram] asking when a message was read: {e}");
            None
        }
    }
}

fn read_by_members(
    shared: &Shared,
    answer: Result<Vec<tl::enums::ReadParticipantDate>, InvocationError>,
) -> Option<Vec<Receipt>> {
    match answer {
        Ok(all) => {
            let one = |tl::enums::ReadParticipantDate::Date(r): &_| receipt(shared, r.user_id, r.date);
            Some(all.iter().map(one).collect())
        }
        Err(e) => {
            log::info!("[telegram] asking who has read a message: {e}");
            None
        }
    }
}

async fn ask_readers(shared: &Shared, link: &Link, chat: i64, msg_id: i32, whom: Readers) -> Option<Vec<Receipt>> {
    let peer = shared.input(chat).ok()?;
    match whom {
        Readers::Unknown => None,
        Readers::Nobody => Some(Vec::new()),
        Readers::Person => {
            read_by_person(shared, chat, link.call_now(&messages::GetOutboxReadDate { peer, msg_id }).await)
        }
        Readers::Group => {
            read_by_members(shared, link.call_now(&messages::GetMessageReadParticipants { peer, msg_id }).await)
        }
    }
}

/// Who reacted in the chat with one person, which needs no question.
fn reacted_between_two(shared: &Shared, chat: i64, reactions: &[Reaction]) -> Vec<Receipt> {
    let of = |r: &Reaction| {
        let me = r.mine.then(|| shared.me());
        let them = (r.count > u32::from(r.mine)).then_some(chat);
        let emoji = Some(r.emoji.clone());
        me.into_iter().chain(them).map(move |who| (who, emoji.clone())).collect::<Vec<_>>()
    };
    let all = reactions.iter().flat_map(of);
    all.map(|(who, emoji)| Receipt { emoji, ..receipt(shared, who, 0) }).collect()
}

fn take_reactions(shared: &Shared, list: &tl::types::messages::MessageReactionsList) -> Vec<Receipt> {
    shared.learn(&list.users, &list.chats);
    let one = |tl::enums::MessagePeerReaction::Reaction(r): &_| {
        let emoji = convert::emoji(&r.reaction);
        Receipt { emoji, ..receipt(shared, peers::of(&r.peer_id), r.date) }
    };
    list.reactions.iter().map(one).collect()
}

async fn ask_reactions(shared: &Shared, link: &Link, chat: i64, id: i32) -> Vec<Receipt> {
    let Ok(peer) = shared.input(chat) else { return Vec::new() };
    let mut request = messages::GetMessageReactionsList { peer, id, reaction: None, offset: None, limit: REACTED };
    let mut all = Vec::new();
    while all.len() < REACTED_IN_ALL {
        let tl::enums::messages::MessageReactionsList::List(list) = match link.call_now(&request).await {
            Ok(list) => list,
            Err(e) => {
                log::info!("[telegram] asking who reacted to a message: {e}");
                break;
            }
        };
        all.extend(take_reactions(shared, &list));
        request.offset = list.next_offset;
        if request.offset.is_none() || list.reactions.is_empty() {
            break;
        }
    }
    all.truncate(REACTED_IN_ALL);
    all
}

/// Everything there is to know about one message.
pub async fn info(shared: &Shared, link: &Link, to: ChatRef, id: MessageRef) -> Result<MessageInfo> {
    let message = shown(shared, to.peer, id).context(words::NO_SUCH_MESSAGE)?;
    let (chat, number) = place(shared, to, id)?;
    let whom = readers(shared, to.peer, id, &message, now_ms());
    let listed = shared.store.flags(to.peer, id)? & bit::LISTED != 0;
    let reacted = async {
        match (message.reactions.is_empty(), listed) {
            (true, _) => Vec::new(),
            (false, true) => ask_reactions(shared, link, chat, number).await,
            (false, false) if chat > 0 => reacted_between_two(shared, chat, &message.reactions),
            (false, false) => Vec::new(),
        }
    };
    let (read, reactions) = tokio::join!(ask_readers(shared, link, chat, number, whom), reacted);
    // Of these the server says who played them.
    let plays = matches!(&message.content, Content::Media(m) if matches!(m.kind, MediaKind::Voice | MediaKind::Video));
    let (edited, forwards) = shared.store.facts(to.peer, id)?;
    Ok(MessageInfo {
        account: shared.account.clone(),
        chat: to.to_string(),
        message: id.to_string(),
        sent: Some(message.ts),
        delivered: None,
        played: read.clone().filter(|_| plays && whom == Readers::Group),
        read,
        remaining: None,
        reactions,
        edited: edited.map(|at| i64::from(at) * 1000),
        views: message.views,
        forwards: forwards.and_then(|n| u32::try_from(n).ok()),
        author: None,
    })
}
