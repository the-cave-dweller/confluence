//! Turns what arrives into chats and messages.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use grammers_tl_types as tl;
use confluence_core::model::*;

use crate::background::Errand;
use crate::ids::{ChatRef, MessageRef, Thread};
use crate::origin::{self, Place};
use crate::outgoing::Sent;
use crate::peers::{self, Kind, Peer, Status};
use crate::shared::{Doing, Shared, check, lock, now_ms};
use crate::store::{Entry, Token};
use crate::{caps, config, contacts, convert, dialogs, drafts, focus, folders, info, manage, mute, stickers};

/// Prepares a message for the side store and, unless it has nothing to show,
/// for the daemon. What only this device knows about it is kept.
fn compose(shared: &Shared, message: &tl::enums::Message) -> Option<(Entry, Option<Message>)> {
    let me = shared.me();
    let base = |at: Place| Message {
        account: shared.account.clone(),
        chat: at.chat.to_string(),
        id: at.id.to_string(),
        sender: String::new(),
        sender_name: String::new(),
        outgoing: false,
        ts: 0,
        content: Content::Deleted,
        reply_to: None,
        reactions: Vec::new(),
        status: Delivery::Sent,
        edited: false,
        played: false,
        error: None,
        mention: false,
        order: at.order,
        frozen: is_old(at.id),
        replaces: None,
        ..Default::default()
    };
    let author = |from: &Option<tl::enums::Peer>, chat: i64, out: bool| match from {
        Some(p) => peers::of(p),
        None if out && chat > 0 => me,
        None => chat,
    };
    let status = |Place { chat, id, .. }: Place| {
        // What was said in the group before has been read long ago.
        let id = id.plain().unwrap_or(0);
        if chat == me || id <= check("reading a chat", shared.store.chat(chat)).read_out {
            Delivery::Read
        } else {
            Delivery::Sent
        }
    };
    match message {
        tl::enums::Message::Empty(_) => None,
        tl::enums::Message::Message(m) => {
            let at = origin::place(shared, shared.chat_with(&m.peer_id)?, m.id);
            let chat = at.chat;
            let out = m.out || chat == me;
            let from = author(&m.from_id, chat, out);
            let mut body = if m.rich_message.is_some() && m.message.is_empty() && m.media.is_none() {
                convert::body("", Some(&tl::enums::MessageMedia::Unsupported))
            } else {
                convert::body(&m.message, m.media.as_ref())
            };
            let before = shared.host.get_message(&shared.account, &chat.to_string(), &at.id.to_string());
            if let Content::Media(media) = &mut body.content {
                place_files(shared, chat, at.id, media, body.media.as_deref(), body.preview.as_deref());
                if let Some(Message { content: Content::Media(old), .. }) = &before {
                    let stored = check("reading a message", shared.store.media(chat, at.id));
                    let same = stored.as_deref().and_then(convert::file_id) == body.media.as_deref().and_then(convert::file_id);
                    if same {
                        // Converted stickers are no longer what the server says.
                        if media.kind == MediaKind::Sticker && old.path.is_some() {
                            media.mime = old.mime.clone();
                        }
                        media.path = old.path.clone().or(media.path.take());
                        media.thumbnail = media.thumbnail.take().or(old.thumbnail.clone());
                    }
                }
            }
            // Listened to: by the other side when it is an own one.
            let voice = matches!(&body.content, Content::Media(m) if m.kind == MediaKind::Voice);
            let played = before.as_ref().is_some_and(|b| b.played) || (voice && !m.media_unread);
            let reactions = before.map(|b| b.reactions).unwrap_or_default();
            // A name of the group before goes with whatever it names.
            let named = |name: String| if is_old(at.id) { format!("g{name}") } else { name };
            let entry = Entry { chat, id: m.id, out, media: body.media, old: is_old(at.id), apart: false };
            let message = Message {
                sender: from.to_string(),
                sender_name: if from == me { own_name(shared) } else { shared.person(from) },
                outgoing: out,
                ts: i64::from(m.date) * 1000,
                content: body.content,
                reply_to: convert::reply_to(m.reply_to.as_ref()).map(named),
                album: m.grouped_id.map(|group| named(group.to_string())),
                reactions: convert::reactions(m.reactions.as_ref(), &reactions),
                status: if out { status(at) } else { Delivery::Sent },
                edited: m.edit_date.is_some() && !m.edit_hide,
                played,
                mention: m.mentioned,
                pinned: m.pinned,
                ..base(at)
            };
            Some((entry, Some(message)))
        }
        tl::enums::Message::Service(m) => {
            let at = origin::place(shared, shared.chat_with(&m.peer_id)?, m.id);
            let chat = at.chat;
            let from = author(&m.from_id, chat, m.out);
            let channel = shared.peer(chat).is_some_and(|p| p.kind == Kind::Channel);
            let content =
                convert::action(&m.action, from, channel, &shared.person(from), &|id| shared.person(id));
            let content = origin::notice(shared, at, &m.action, content);
            let entry = Entry { chat, id: m.id, out: m.out, media: None, old: is_old(at.id), apart: false };
            let message = content.map(|content| {
                let call = matches!(content, Content::Call { .. });
                let person = if from == me { own_name(shared) } else { shared.person(from) };
                Message {
                    sender: if call { from } else { chat }.to_string(),
                    sender_name: if call { person } else { String::new() },
                    outgoing: call && m.out,
                    ts: i64::from(m.date) * 1000,
                    content,
                    status: Delivery::Read,
                    ..base(at)
                }
            });
            Some((entry, message))
        }
    }
}

/// Whether a message is from the group that its chat was before.
fn is_old(id: MessageRef) -> bool {
    matches!(id, MessageRef::Old(_))
}

/// The name of a stored message.
fn name_of(entry: &Entry) -> MessageRef {
    if entry.old { MessageRef::Old(entry.id) } else { MessageRef::Plain(entry.id) }
}

fn own_name(shared: &Shared) -> String {
    shared.peer(shared.me()).map(|p| p.name).unwrap_or_default()
}

/// Fills in the files of a message that are here already.
fn place_files(
    shared: &Shared,
    chat: i64,
    id: MessageRef,
    media: &mut Media,
    stored: Option<&[u8]>,
    preview: Option<&[u8]>,
) {
    let Some(file) = stored.and_then(convert::file_id) else { return };
    if let Some(preview) = preview {
        let path = shared.media_dir().join(format!("thumb-{file}.jpg"));
        if path.exists() || std::fs::write(&path, preview).is_ok() {
            media.thumbnail = Some(path.to_string_lossy().into_owned());
        }
    }
    if media.kind != MediaKind::Sticker {
        return;
    }
    let moves = !convert::drawable(&media.mime);
    let known = check("reading a sticker", shared.store.sticker(file)).and_then(|s| s.path);
    // Files of the library may go away; the ones made here stay.
    if let Some(path) = known.filter(|p| Path::new(p).starts_with(shared.media_dir()) && Path::new(p).exists()) {
        media.path = Some(path);
        media.mime = "image/webp".into();
    }
    if moves {
        let path = crate::media::sticker_thumbnail(shared, file);
        if path.exists() {
            media.thumbnail = Some(path.to_string_lossy().into_owned());
        } else {
            shared.errand(Errand::Thumbnail { chat, id });
        }
    }
}

/// Whether a message calls the user, who has not seen it yet.
fn is_call(message: &tl::enums::Message) -> bool {
    matches!(message, tl::enums::Message::Message(m) if m.mentioned && m.media_unread)
}

/// Stores a message that arrived just now or was missed while away.
pub fn receive(shared: &Arc<Shared>, message: &tl::enums::Message, notify: bool) {
    origin::heard(shared, message);
    let notify = notify && !is_copy(shared, message);
    let calls = is_call(message);
    let _guard = lock(&shared.messages);
    let Some((entry, message)) = compose(shared, message) else { return };
    let (chat, id, old) = (entry.chat, entry.id, entry.old);
    if !shared.knows_chat(chat) && shared.peer(chat).is_some_and(|p| p.is_out()) {
        // The last words of a chat that was deleted do not bring it back.
        return;
    }
    let fresh = check("saving a message", shared.store.add(&[entry])).first() == Some(&true);
    let Some(mut message) = message else { return };
    let ours = if fresh { sent_as(shared, chat, &mut message) } else { None };
    let known = check("reading a chat", shared.store.chat(chat));
    let (read, counted) = known.marks(old);
    let unread = fresh && !message.outgoing && id > read;
    if !known.filled && !shared.knows_chat(chat) {
        shared.errand(Errand::Fill(chat));
    }
    if unread && id > counted && calls {
        check("saving a chat", shared.store.count_waiting(chat, 1, 0));
    }
    shared.update_chat(chat, |c| {
        if unread && id > counted {
            c.unread += 1;
        }
    });
    if fresh && id > counted {
        let store = &shared.store;
        check("saving a chat", if old { store.set_old_counted(chat, id) } else { store.set_counted(chat, id) });
    }
    if fresh && !message.outgoing && let Ok(from) = message.sender.parse() {
        shared.done(chat, from);
    }
    if fresh
        && !old
        && matches!(&message.content, Content::Media(m) if m.kind == MediaKind::Sticker && !convert::drawable(&m.mime))
    {
        // Older ones are converted when they come into view.
        shared.sticker_errand(stickers::Errand::Animate { chat, id });
    }
    let worthy = match &message.content {
        Content::Notice { .. } | Content::Service(_) => false,
        Content::Call { missed, .. } => *missed,
        _ => true,
    };
    let number = message.id.clone();
    shared.host.upsert_message(message, notify && unread && worthy);
    if let Some(token) = ours {
        report(shared, &token, &number);
    }
}

/// Whether a message is the copy of a channel's post in the group that talks
/// about it. The channel says it when it is a chat here too.
fn is_copy(shared: &Shared, message: &tl::enums::Message) -> bool {
    let tl::enums::Message::Message(m) = message else { return false };
    let Some(tl::enums::MessageFwdHeader::Header(forward)) = &m.fwd_from else { return false };
    let Some(from) = forward.saved_from_peer.as_ref().map(peers::of) else { return false };
    let group = peers::of(&m.peer_id);
    let linked = match caps::linked_channel(shared, group) {
        Some(channel) => channel == from,
        // Not asked about the group yet. The copies come in the name of the
        // channel itself.
        None => {
            let linked = shared.peer(group).is_some_and(|p| p.kind == Kind::Supergroup && p.is(peers::flag::LINKED));
            linked && m.from_id.as_ref().map(peers::of) == Some(from)
        }
    };
    linked && shared.knows_chat(from)
}

// What was sent from here

/// Whether a message is one that was sent from here and whose number is known
/// already. It takes the place of what the daemon shows for it.
fn sent_as(shared: &Shared, chat: i64, message: &mut Message) -> Option<Token> {
    if !message.outgoing {
        return None;
    }
    let token = check("reading a sent message", shared.store.token_of(chat, &message.id))?;
    message.replaces = Some(token.local_id.clone());
    Some(token)
}

/// Tells the daemon what became of a message, unless `send` still waits for
/// the answer and will do so.
fn report(shared: &Shared, token: &Token, number: &str) {
    if !shared.is_sending(&token.local_id) {
        shared.host.send_outcome(&shared.account, &token.chat, &token.local_id, Some(number), None);
    }
}

/// The server names the message that something sent from here became. Told only
/// to whoever sent it, so nothing else needs to be compared: the same words
/// from another device are another message.
fn numbered(shared: &Shared, id: i32, random_id: i64) {
    let _guard = lock(&shared.messages);
    let token = check("reading a sent message", shared.store.token_by_random(random_id));
    let Some(token) = token.filter(|t| t.sent_id.is_none()) else { return };
    // What waits for its hour has a number of another kind.
    let number = if token.at.is_some() { MessageRef::Scheduled(id) } else { MessageRef::Plain(id) }.to_string();
    check("saving a sent message", shared.store.settle(&token.local_id, token.part, &number));
    if token.at.is_some() {
        return report(shared, &token, &number);
    }
    // The message itself comes next, unless it is here.
    let Ok(to) = ChatRef::parse(&token.chat) else { return };
    if shared.host.get_message(&shared.account, &to.peer.to_string(), &number).is_some() {
        put_in_place(shared, to.peer, id, &token.local_id, None);
        report(shared, &token, &number);
    }
}

/// Shows a message that is here in the place of the one the daemon shows for
/// it, with the file it was sent from.
fn put_in_place(shared: &Shared, chat: i64, id: i32, local_id: &str, path: Option<&str>) {
    let known = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string());
    let Some(mut message) = known else { return };
    message.replaces = Some(local_id.to_string());
    message.order = i64::from(id);
    if let (Content::Media(m), Some(path)) = (&mut message.content, path) {
        m.path.get_or_insert_with(|| path.to_string());
    }
    shared.host.upsert_message(message, false);
}

/// Same, for a message found while nothing else happens to its chat.
pub fn found(shared: &Shared, chat: i64, id: i32, local_id: &str, path: Option<&str>) {
    let _guard = lock(&shared.messages);
    put_in_place(shared, chat, id, local_id, path);
}

/// Stores a page of history, which the server lists newest first.
pub fn keep_history(shared: &Shared, messages: &[tl::enums::Message]) {
    keep(shared, messages, |_, _| {});
}

/// Same for what a search found, which says nothing about the messages in
/// between. Returns what there is to show, in the order it came; `pinned`: that
/// was what the search was for.
pub fn keep_found(shared: &Shared, messages: &[tl::enums::Message], pinned: bool) -> Vec<Message> {
    let mut found = keep(shared, messages, |entry, message| {
        entry.apart = true;
        if let Some(message) = message {
            message.pinned |= pinned;
        }
    });
    // It was put in the order of the history.
    found.reverse();
    found
}

/// Returns what was shown, the oldest first.
fn keep(
    shared: &Shared,
    messages: &[tl::enums::Message],
    note: impl Fn(&mut Entry, &mut Option<Message>),
) -> Vec<Message> {
    messages.iter().for_each(|m| origin::heard(shared, m));
    let _guard = lock(&shared.messages);
    let mut composed: Vec<_> = messages.iter().filter_map(|m| compose(shared, m)).collect();
    composed.iter_mut().for_each(|(entry, message)| note(entry, message));
    // The daemon shows messages of the same second in the order it got them,
    // and Telegram numbers those of a chat in the order they were sent.
    composed.sort_by_key(|(entry, _)| (!entry.old, entry.id));
    let (entries, mut shown): (Vec<_>, Vec<_>) = composed.into_iter().unzip();
    let fresh = check("saving messages", shared.store.add(&entries));
    let mut ours = Vec::new();
    for ((entry, message), _) in entries.iter().zip(&mut shown).zip(fresh).filter(|(_, fresh)| *fresh) {
        if let Some(message) = message
            && let Some(token) = sent_as(shared, entry.chat, message)
        {
            ours.push((token, message.id.clone()));
        }
    }
    let shown: Vec<Message> = shown.into_iter().flatten().collect();
    if let Some(chat) = entries.first() {
        shared.update_chat(chat.chat, |_| {});
        shared.host.upsert_messages(shown.clone());
    }
    for (token, number) in ours {
        report(shared, &token, &number);
    }
    shown
}

/// Stores the outcome of sending a message, with the file it was sent from and
/// the name the daemon had for it.
pub fn keep_sent(shared: &Shared, message: &tl::enums::Message, path: Option<String>, local_id: Option<&str>) {
    let _guard = lock(&shared.messages);
    let Some((entry, Some(mut message))) = compose(shared, message) else { return };
    check("saving a message", shared.store.add(std::slice::from_ref(&entry)));
    if let (Content::Media(m), Some(path)) = (&mut message.content, path) {
        m.path = Some(path);
        if m.kind == MediaKind::Sticker {
            // Sent from a WebP, whatever Telegram made of it.
            m.mime = "image/webp".into();
        }
    }
    message.replaces = local_id.map(str::to_string);
    shared.update_chat(entry.chat, |_| {});
    shared.host.upsert_message(message, false);
}

fn edited(shared: &Shared, message: &tl::enums::Message) {
    let _guard = lock(&shared.messages);
    let Some((entry, message)) = compose(shared, message) else { return };
    // An edit of something older than what is here.
    if !check("reading a message", shared.store.has(entry.chat, name_of(&entry))) {
        return;
    }
    // Which says nothing of what lies between the message and the others.
    check("saving a message", shared.store.add(&[Entry { apart: true, ..entry }]));
    if let Some(message) = message {
        shared.host.upsert_message(message, false);
    }
}

/// Shows a text of my own that the server only gave a number to.
pub fn keep_text(shared: &Shared, chat: i64, sent: &Sent, text: Message) {
    let me = shared.me();
    let entry = Entry { chat, id: sent.id, out: true, ..Entry::default() };
    check("saving a message", shared.store.add(&[entry]));
    let read = chat == me || sent.id <= check("reading a chat", shared.store.chat(chat)).read_out;
    shared.update_chat(chat, |_| {});
    shared.host.upsert_message(
        Message {
            account: shared.account.clone(),
            chat: chat.to_string(),
            id: sent.id.to_string(),
            sender: me.to_string(),
            sender_name: shared.peer(me).map(|p| p.name).unwrap_or_default(),
            outgoing: true,
            ts: if sent.date > 0 { i64::from(sent.date) * 1000 } else { now_ms() },
            status: if read { Delivery::Read } else { Delivery::Sent },
            order: i64::from(sent.id),
            ..text
        },
        false,
    );
}

/// Shows the changes of this sort that an answer carries right away, and tells
/// whether there were any. The same news also comes with the others.
pub fn apply(shared: &Arc<Shared>, answer: &tl::enums::Updates, wanted: fn(&tl::enums::Update) -> bool) -> bool {
    shared.learn_from(answer);
    let updates = match answer {
        tl::enums::Updates::Updates(u) => u.updates.as_slice(),
        tl::enums::Updates::Combined(u) => u.updates.as_slice(),
        tl::enums::Updates::UpdateShort(u) => std::slice::from_ref(&u.update),
        _ => &[],
    };
    let mut any = false;
    for update in updates.iter().filter(|u| wanted(u)) {
        handle(shared, update);
        any = true;
    }
    any
}

/// Shows an own message the way the server has it after an edit, or with the
/// text it was given when the answer does not say.
pub fn keep_edit(shared: &Arc<Shared>, chat: i64, id: i32, body: &str, answer: &tl::enums::Updates) {
    use tl::enums::Update as U;
    if !apply(shared, answer, |u| matches!(u, U::EditMessage(_) | U::EditChannelMessage(_))) {
        change(shared, chat, id, |m| {
            match &mut m.content {
                // The text of a file is its caption.
                Content::Media(info) => info.caption = Some(body.to_string()).filter(|c| !c.is_empty()),
                content => *content = Content::Text { body: body.to_string() },
            }
            m.edited = true;
        });
    }
}

/// Same, of all that somebody wrote in a supergroup or channel.
pub fn deleted_from(shared: &Shared, chat: i64, user: i64) {
    let (name, user) = (chat.to_string(), user.to_string());
    let all = check("reading the messages", shared.store.until(chat, i32::MAX));
    // What was said before the group grew is not deleted with it.
    let own = all.into_iter().filter(|id| matches!(id, MessageRef::Plain(_)));
    for id in own {
        let message = shared.host.get_message(&shared.account, &name, &id.to_string());
        if message.is_some_and(|m| m.sender == user) {
            remove(shared, chat, id);
        }
    }
}

/// Removes messages that were deleted for everybody. Those outside channels
/// may come without their chat.
pub fn deleted(shared: &Shared, chat: Option<i64>, ids: &[i32]) {
    ids.iter().filter_map(|id| locate(shared, chat, *id)).for_each(|(chat, id)| remove(shared, chat, id));
}

fn remove(shared: &Shared, chat: i64, id: MessageRef) {
    if !check("reading a message", shared.store.has(chat, id)) {
        return;
    }
    let (name, number) = (chat.to_string(), id.to_string());
    let theirs = shared.host.get_message(&shared.account, &name, &number).filter(|m| !m.outgoing);
    let state = check("reading a chat", shared.store.chat(chat));
    let in_the_count = id.filed().is_ok_and(|(old, id)| {
        let (read, counted) = state.marks(old);
        id > read && id <= counted
    });
    if let Some(theirs) = theirs.filter(|_| in_the_count) {
        if theirs.mention {
            check("saving a chat", shared.store.count_waiting(chat, -1, 0));
        }
        shared.update_known_chat(chat, |c| c.unread = c.unread.saturating_sub(1));
    }
    shared.host.remove_message(&shared.account, &name, &number);
    check("deleting a message", shared.store.delete_message(chat, id));
}

/// The chat and the name of a message that came as a number, with its chat if
/// it is one of a channel.
fn locate(shared: &Shared, chat: Option<i64>, id: i32) -> Option<(i64, MessageRef)> {
    match chat {
        Some(chat) => Some((chat, id.into())),
        None => check("reading a message", shared.store.chat_of(id)),
    }
}

/// Changes a stored message in place.
pub fn change(shared: &Shared, chat: i64, id: impl Into<MessageRef>, change: impl FnOnce(&mut Message)) {
    let id = id.into();
    let _guard = lock(&shared.messages);
    let Some(old) = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string()) else { return };
    let mut new = old.clone();
    change(&mut new);
    if new != old {
        // Those stored by earlier versions have none.
        new.order = origin::order(shared, chat, id);
        shared.host.upsert_message(new, false);
    }
}

fn read_here(shared: &Shared, chat: i64, until: i32, left: i32) {
    let at = origin::place(shared, chat, until);
    if is_old(at.id) {
        // Read before the group became a supergroup, whose messages the server
        // counts apart.
        let read = check("saving a chat", shared.store.read_old(at.chat, until));
        return shared.update_known_chat(at.chat, |c| c.unread = c.unread.saturating_sub(read));
    }
    if until < check("reading a chat", shared.store.chat(chat)).read_in {
        return;
    }
    check("saving a chat", shared.store.read_in(chat, until));
    if let Some(newest) = check("reading a chat", shared.store.newest(chat)) {
        check("saving a chat", shared.store.set_counted(chat, newest));
    }
    shared.update_known_chat(chat, |c| c.unread = left.max(0) as u32);
}

pub fn read_there(shared: &Shared, chat: i64, until: i32) {
    for id in check("saving a chat", shared.store.read_out(chat, until)) {
        change(shared, chat, id, |m| m.status = Delivery::Read);
    }
}

fn react(shared: &Shared, u: &tl::types::UpdateMessageReactions) {
    let tl::enums::MessageReactions::Reactions(news) = &u.reactions;
    let unseen = |r: &tl::enums::MessagePeerReaction| {
        let tl::enums::MessagePeerReaction::Reaction(r) = r;
        r.unread && !r.my
    };
    if news.recent_reactions.iter().flatten().any(unseen) {
        // Somebody reacted to a message of mine. How many of these wait is
        // told with the chat only.
        shared.errand(Errand::Refresh(peers::of(&u.peer)));
    }
    change(shared, peers::of(&u.peer), u.msg_id, |m| m.reactions = convert::reactions(Some(&u.reactions), &m.reactions));
}

/// Voice messages that were listened to: here by this account on another
/// device, there by the other side. The same news come for mentions and
/// reactions that were seen.
fn played(shared: &Shared, channel: Option<i64>, ids: &[i32]) {
    let _guard = lock(&shared.messages);
    // Where how many still wait has to be asked for: of a message that is not
    // here nobody knows what it was.
    let mut ask = BTreeSet::new();
    for (chat, id) in ids.iter().filter_map(|id| locate(shared, channel, *id)) {
        let (name, number) = (chat.to_string(), id.to_string());
        let Some(message) = shared.host.get_message(&shared.account, &name, &number) else {
            ask.insert(chat);
            continue;
        };
        let voice = matches!(&message.content, Content::Media(m) if m.kind == MediaKind::Voice);
        if voice {
            shared.host.message_played(&shared.account, &name, &number);
        }
        let waiting = check("reading a chat", shared.store.listed(chat));
        if message.mention && !message.outgoing && waiting.mentions > 0 {
            check("saving a chat", shared.store.count_waiting(chat, -1, 0));
            shared.update_known_chat(chat, |_| {});
        } else if message.outgoing && !voice && waiting.reactions > 0 {
            // How many reactions the message had is not known here.
            ask.insert(chat);
        }
    }
    for chat in ask {
        let waiting = check("reading a chat", shared.store.listed(chat));
        if waiting.mentions > 0 || waiting.reactions > 0 {
            shared.errand(Errand::Refresh(chat));
        }
    }
}

/// What an action is to those who see it; `Err` for what is none of these.
fn kind_of(action: &tl::enums::SendMessageAction) -> Result<Option<Doing>, ()> {
    use tl::enums::SendMessageAction as A;
    Ok(Some(match action {
        A::SendMessageCancelAction => return Ok(None),
        A::SendMessageTypingAction => Doing::Typing,
        // Bots that write as they think.
        A::SendMessageTextDraftAction(_) | A::SendMessageRichMessageDraftAction(_) => Doing::Typing,
        A::SendMessageRecordAudioAction | A::SendMessageUploadAudioAction(_) => Doing::RecordingVoice,
        A::SendMessageRecordRoundAction | A::SendMessageUploadRoundAction(_) => Doing::RecordingVideo,
        A::SendMessageUploadPhotoAction(_) => Doing::SendingPhoto,
        A::SendMessageRecordVideoAction | A::SendMessageUploadVideoAction(_) => Doing::SendingVideo,
        A::SendMessageUploadDocumentAction(_) => Doing::SendingFile,
        A::SendMessageChooseStickerAction => Doing::ChoosingSticker,
        A::SendMessageGamePlayAction => Doing::Playing,
        _ => return Err(()),
    }))
}

fn doing(shared: &Arc<Shared>, chat: i64, root: Option<i32>, user: i64, action: &tl::enums::SendMessageAction) {
    if user != shared.me()
        && let Ok(what) = kind_of(action)
    {
        shared.doing(shared.part(chat, root), user, what);
    }
}

fn notify_settings(shared: &Shared, u: &tl::types::UpdateNotifySettings) {
    use tl::enums::NotifyPeer as N;
    let kind = match &u.peer {
        N::Peer(p) => return mute::arrived(shared, peers::of(&p.peer).into(), &u.notify_settings),
        N::NotifyForumTopic(p) => {
            let topic = ChatRef { peer: peers::of(&p.peer), thread: Some(Thread::Message(p.top_msg_id)) };
            return mute::arrived(shared, topic, &u.notify_settings);
        }
        N::NotifyUsers => Kind::User,
        N::NotifyChats => Kind::Group,
        N::NotifyBroadcasts => Kind::Channel,
        N::NotifyCommunity(_) => return,
    };
    let muted = mute::silence(&u.notify_settings, now_ms()).is_some_and(|(muted, _)| muted);
    if shared.set_muted_by_default(kind, muted) {
        caps::describe_all(shared);
    }
}

/// Carries out one update. The people and chats it mentions are known by now.
pub fn handle(shared: &Arc<Shared>, update: &tl::enums::Update) {
    use tl::enums::Update as U;
    if let Some(peer) = info::concerned(update) {
        info::changed(shared, peer);
    }
    match update {
        U::MessageId(u) => numbered(shared, u.id, u.random_id),
        U::NewMessage(u) => receive(shared, &u.message, true),
        U::NewChannelMessage(u) => receive(shared, &u.message, true),
        U::EditMessage(u) => edited(shared, &u.message),
        U::EditChannelMessage(u) => edited(shared, &u.message),
        U::DeleteMessages(u) => deleted(shared, None, &u.messages),
        U::DeleteChannelMessages(u) => deleted(shared, Some(peers::channel(u.channel_id)), &u.messages),
        U::MessageReactions(u) => react(shared, u),
        U::ReadHistoryInbox(u) => read_here(shared, peers::of(&u.peer), u.max_id, u.still_unread_count),
        U::ReadChannelInbox(u) => read_here(shared, peers::channel(u.channel_id), u.max_id, u.still_unread_count),
        U::ReadHistoryOutbox(u) => read_there(shared, peers::of(&u.peer), u.max_id),
        U::ReadChannelOutbox(u) => read_there(shared, peers::channel(u.channel_id), u.max_id),
        U::ReadMessagesContents(u) => played(shared, None, &u.messages),
        U::ChannelReadMessagesContents(u) => played(shared, Some(peers::channel(u.channel_id)), &u.messages),
        U::UserTyping(u) => doing(shared, u.user_id, u.top_msg_id, u.user_id, &u.action),
        U::ChatUserTyping(u) => doing(shared, -u.chat_id, None, peers::of(&u.from_id), &u.action),
        U::ChannelUserTyping(u) => {
            doing(shared, peers::channel(u.channel_id), u.top_msg_id, peers::of(&u.from_id), &u.action);
        }
        U::UserStatus(u) => focus::seen(shared, u.user_id, Status::of(&u.status)),
        U::Config => config::changed(shared),
        U::PeerBlocked(u) => manage::set_blocked(shared, peers::of(&u.peer_id), u.blocked),
        U::PeerHistoryTtl(u) => {
            let (chat, after) = (peers::of(&u.peer), u.ttl_period.and_then(|s| u32::try_from(s).ok()));
            check("saving a chat", shared.store.set_ttl(chat, after.unwrap_or(0)));
            shared.update_known_chat(chat, |_| {});
        }
        U::ChatDefaultBannedRights(u) => {
            if let Some(peer) = shared.peer(peers::of(&u.peer)) {
                let default_banned = Some(peers::bans(&u.default_banned_rights).0);
                shared.learn_peer(&Peer { default_banned, ..peer });
            }
        }
        U::NotifySettings(u) => notify_settings(shared, u),
        U::UserName(u) => {
            if let Some(mut peer) = shared.peer(u.user_id) {
                let name = peers::full_name(Some(&u.first_name), Some(&u.last_name));
                if !name.is_empty() {
                    let part = |name: &str| Some(name.to_string()).filter(|n| !n.is_empty());
                    peer.name = name;
                    (peer.first, peer.last) = (part(&u.first_name), part(&u.last_name));
                    peer.username = peers::username(&None, &Some(u.usernames.clone()));
                    peer.names = peers::names(Some(&u.usernames));
                    shared.learn_peer(&peer);
                }
            }
        }
        U::User(_) | U::ContactsReset => contacts::reset(shared),
        // How many ask to join shows on the page of the chat.
        U::PendingJoinRequests(u) => info::tell(shared, peers::of(&u.peer)),
        U::DialogPinned(u) => {
            if let Some(chat) = peers::of_dialog(&u.peer) {
                dialogs::pinned(shared, chat, u.folder_id.unwrap_or(0), u.pinned);
            }
        }
        U::PinnedDialogs(u) => {
            let folder = u.folder_id.unwrap_or(0);
            match &u.order {
                Some(order) => {
                    let pins: Vec<i64> = order.iter().filter_map(peers::of_dialog).collect();
                    dialogs::take_pins(shared, folder, &pins);
                }
                None => shared.errand(Errand::Pins(folder)),
            }
        }
        U::FolderPeers(u) => {
            for tl::enums::FolderPeer::Peer(p) in &u.folder_peers {
                dialogs::moved(shared, peers::of(&p.peer), p.folder_id);
            }
        }
        U::DialogFilter(_) | U::DialogFilterOrder(_) | U::DialogFilters => {
            if folders::arrived(shared, update) {
                shared.errand(Errand::Folders);
            }
        }
        U::DraftMessage(u) => drafts::arrived(shared, u),
        // The mark of one of many chats in one is not that of the whole.
        U::DialogUnreadMark(u) if u.saved_peer_id.is_none() => {
            if let Some(chat) = peers::of_dialog(&u.peer) {
                mark_unread(shared, chat, u.unread);
            }
        }
        U::Channel(u) => changed(shared, peers::channel(u.channel_id)),
        U::Chat(u) => changed(shared, -u.chat_id),
        U::ChatParticipantDelete(u) if u.user_id == shared.me() => manage::put_out(shared, -u.chat_id),
        U::ChatParticipants(u) => {
            if let tl::enums::ChatParticipants::Forbidden(p) = &u.participants
                && p.self_participant.is_none()
            {
                manage::put_out(shared, -p.chat_id);
            }
        }
        U::ChannelAvailableMessages(u) => hidden(shared, peers::channel(u.channel_id), u.available_min_id),
        U::FavedStickers => shared.sticker_errand(stickers::Errand::Favorites),
        U::RecentStickers => shared.sticker_errand(stickers::Errand::Recents),
        U::StickerSets(_) | U::NewStickerSet(_) => shared.sticker_errand(stickers::Errand::Packs),
        _ => {}
    }
}

/// The user marked a chat as unread, or took that back. It has no unread
/// messages because of it.
pub fn mark_unread(shared: &Shared, chat: i64, unread: bool) {
    check("saving a chat", shared.store.set_marked(chat, unread));
    shared.update_known_chat(chat, |_| {});
}

/// The history of a channel was cleared for this account, up to this message.
fn hidden(shared: &Shared, chat: i64, last: i32) {
    let gone = check("reading the messages", shared.store.until(chat, last));
    gone.into_iter().for_each(|id| remove(shared, chat, id));
}

/// Shows what became of a group or channel, one the account has just joined
/// included.
fn changed(shared: &Shared, chat: i64) {
    if shared.knows_chat(chat) {
        shared.update_chat(chat, |_| {});
    } else if shared.peer(chat).is_some_and(|p| !p.is_out()) {
        shared.errand(Errand::Refresh(chat));
    }
}
