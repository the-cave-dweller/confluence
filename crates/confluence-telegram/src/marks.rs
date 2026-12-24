//! What stands around a message: where it came from, whose title its sender
//! has, how often it was seen, its address and what may be done with it.

use confluence_core::model::*;
use grammers_tl_types as tl;

use crate::ids::{ChatRef, MessageRef, Thread};
use crate::origin::{self, Place};
use crate::peers::{self, Kind, flag};
use crate::shared::Shared;
use crate::{caps, replies};

/// Who stands for all authors that hide themselves, in the chat with oneself.
const HIDDEN_AUTHORS: i64 = 2_666_000;

/// Why a message may not be shown, where that holds for every program. What is
/// said to one kind of telephone only is not for this one.
pub fn withheld(m: &tl::types::Message) -> Option<&str> {
    m.restriction_reason.iter().flatten().find_map(|tl::enums::RestrictionReason::Reason(r)| {
        (r.platform == "all").then_some(r.text.as_str()).filter(|text| !text.is_empty())
    })
}

/// When something sent at this second goes away.
pub fn expiry(date: i32, after: Option<i32>) -> Option<Timestamp> {
    after.filter(|after| *after > 0).map(|after| (i64::from(date) + i64::from(after)) * 1000)
}

/// Adds all of it to a message.
pub fn put(shared: &Shared, at: Place, m: &tl::types::Message, message: &mut Message) {
    let count = |n: i32| u32::try_from(n).ok();
    message.forwarded = m.fwd_from.as_ref().map(|tl::enums::MessageFwdHeader::Header(h)| forwarded(shared, at.chat, h));
    message.sender_tag = tag(shared, m);
    message.views = m.views.and_then(count);
    if let Some(tl::enums::MessageReplies::Replies(r)) = &m.replies {
        message.replies = count(r.replies);
        message.thread = answers(shared, at, r);
    }
    message.protected = m.noforwards || caps::is_protected(shared, at.chat);
    message.no_forward = matches!(
        &m.media,
        Some(tl::enums::MessageMedia::Photo(tl::types::MessageMediaPhoto { ttl_seconds: Some(_), .. })
            | tl::enums::MessageMedia::Document(tl::types::MessageMediaDocument { ttl_seconds: Some(_), .. }))
    );
    message.silent = m.silent;
    message.effect = m.effect.map(|id| id.to_string());
    if at.chat == shared.me() {
        message.origin = m.saved_peer_id.as_ref().map(peers::of).map(|from| match from {
            HIDDEN_AUTHORS => "anonymous".into(),
            from => from.to_string(),
        });
    }
    message.expires = expiry(m.date, m.ttl_period);
    message.link = address(shared, at, m.reply_to.as_ref());
    message.note = m.factcheck.as_ref().and_then(|tl::enums::FactCheck::Check(check)| {
        let tl::enums::TextWithEntities::Entities(text) = check.text.as_ref().filter(|_| !check.need_check)?;
        Some(text.text.clone())
    });
}

/// Where a message was before somebody passed it on.
fn forwarded(shared: &Shared, chat: i64, h: &tl::types::MessageFwdHeader) -> Forwarded {
    let author = replies::author(shared, h);
    if h.imported {
        // From another program: nothing here knows that chat.
        return Forwarded { name: author, ..Default::default() };
    }
    let name = match (author, &h.post_author) {
        (Some(name), Some(by)) if !by.is_empty() => Some(format!("{name} ({by})")),
        (name, _) => name,
    };
    let own = (chat == shared.me()).then_some(()).and(h.saved_from_peer.as_ref().zip(h.saved_from_msg_id));
    let post = h.from_id.as_ref().zip(h.channel_post);
    let place = own.or(post).map(|(peer, id)| origin::place(shared, peers::of(peer), id));
    Forwarded {
        name,
        chat: place.map(|p| p.chat.to_string()),
        message: place.map(|p| p.id.to_string()),
        many: false,
    }
}

/// The tag or title of the sender, or the bot that wrote it for him.
fn tag(shared: &Shared, m: &tl::types::Message) -> Option<String> {
    let said = |s: &Option<String>| s.clone().filter(|s| !s.is_empty());
    let bot = || {
        let name = shared.peer(m.via_bot_id?)?.username?;
        Some(format!("via @{name}"))
    };
    said(&m.from_rank).or_else(|| said(&m.post_author)).or_else(bot)
}

/// The chat that holds the answers to a message: what is under a post, or
/// under a message of a group without topics.
fn answers(shared: &Shared, at: Place, r: &tl::types::MessageReplies) -> Option<String> {
    let MessageRef::Plain(id) = at.id else { return None };
    let plain = || shared.peer(at.chat).is_some_and(|p| p.kind == Kind::Supergroup && !p.is(flag::FORUM));
    (r.comments || (r.replies > 0 && plain()))
        .then(|| ChatRef { peer: at.chat, thread: Some(Thread::Message(id)) }.to_string())
}

/// The topic a message of a forum is in; `None` for the general one.
fn topic(reply_to: Option<&tl::enums::MessageReplyHeader>) -> Option<i32> {
    match reply_to {
        Some(tl::enums::MessageReplyHeader::Header(h)) if h.forum_topic => h.reply_to_top_id.or(h.reply_to_msg_id),
        _ => None,
    }
}

/// The address of a message. Only what is in a channel or supergroup has one.
fn address(shared: &Shared, at: Place, reply_to: Option<&tl::enums::MessageReplyHeader>) -> Option<String> {
    let MessageRef::Plain(id) = at.id else { return None };
    let number = peers::as_channel(at.chat)?;
    let chat = match shared.peer(at.chat)?.username {
        Some(name) => name,
        None => format!("c/{number}"),
    };
    let topic = topic(reply_to).map(|topic| format!("/{topic}")).unwrap_or_default();
    Some(format!("https://t.me/{chat}{topic}/{id}"))
}
