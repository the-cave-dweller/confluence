//! What is sent: the requests that carry it, and finding it again in what the
//! server says.
//!
//! # Sending
//!
//! A message that did not go is never a dead end, and none arrives twice:
//!
//! - One number for each name the daemon has for a message. It follows from
//!   the name, so that every try carries the same one and the server drops all
//!   but the first.
//! - No connection is reported and not waited for: the daemon keeps what waits
//!   to be sent.
//! - A pause the server asks for comes back with its end.
//! - "This number was used already" is success: an earlier try arrived.
//! - A message whose answer got lost is found again by its number, when the
//!   server tells it, or by what it says, once the server has told that it is
//!   there. Its words alone prove nothing: the same may come from the phone.
//! - Nothing is tried again here. The exceptions are formatting the server does
//!   not take, a permit that ran out and an upload it let go of, once each.

use anyhow::{Result, bail};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use confluence_core::model::*;

use crate::ids::{ChatRef, MessageRef, Thread};
use crate::link::Link;
use crate::shared::{Shared, chat_id, check, message_id};
use crate::store::{Token, bit};
use crate::{caps, convert, entities, errors, replies, words};

/// How far the clocks of the server and of this device may be apart, in
/// milliseconds, when it comes to what was sent before something else.
const CLOCKS_APART: i64 = 5000;
/// Own messages of a chat that are looked at to find one again.
const LOOKED_AT: u32 = 100;

// Requests

/// A request that carries a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Text(Box<tl::functions::messages::SendMessage>),
    Media(Box<tl::functions::messages::SendMedia>),
    Album(Box<tl::functions::messages::SendMultiMedia>),
}

impl Request {
    pub async fn send(&self, link: &Link) -> Result<tl::enums::Updates, InvocationError> {
        match self {
            Request::Text(r) => link.call_now(&**r).await,
            Request::Media(r) => link.call_now(&**r).await,
            Request::Album(r) => link.call_now(&**r).await,
        }
    }

    /// Makes plain text of a formatted one. Returns whether it was.
    pub fn drop_entities(&mut self) -> bool {
        match self {
            Request::Text(r) => r.entities.take(),
            Request::Media(r) => r.entities.take(),
            Request::Album(r) => {
                let each = r.multi_media.iter_mut().map(|tl::enums::InputSingleMedia::Media(m)| m.entities.take());
                // All of them, not only up to the first that has some.
                each.fold(None, |any, one| any.or(one))
            }
        }
        .is_some()
    }
}

/// What a message answers and which part of its chat it goes to.
pub fn reply(shared: &Shared, to: &ChatRef, options: &SendOptions) -> Result<Option<tl::enums::InputReplyTo>> {
    let thread = match to.thread {
        None => None,
        Some(Thread::Message(root)) => Some(root),
        Some(Thread::Person(_)) => bail!(words::NOT_FOR_THIS_KIND),
    };
    let answered = options.reply_to.as_deref().map(message_id).transpose()?;
    // What answers nothing in a thread answers the message that opened it.
    let Some(reply_to_msg_id) = answered.or(thread) else { return Ok(None) };
    let elsewhere = replies::elsewhere(to, options).filter(|_| answered.is_some()).map(chat_id).transpose()?;
    if let Some(chat) = elsewhere
        && (caps::is_protected(shared, chat)
            || check("reading a message", shared.store.flags(chat, reply_to_msg_id)) & bit::PROTECTED != 0)
    {
        return Err(errors::not_sent(fail::NOT_ALLOWED, words::NO_FORWARDING));
    }
    let reply = tl::types::InputReplyToMessage {
        reply_to_msg_id,
        top_msg_id: thread,
        reply_to_peer_id: elsewhere.map(|chat| shared.input(chat)).transpose()?,
        quote_text: options.quote.clone().filter(|q| answered.is_some() && !q.is_empty()),
        quote_entities: None,
        quote_offset: None,
        monoforum_peer_id: None,
        todo_item_id: None,
        poll_option: None,
        quote_rich: None,
    };
    Ok(Some(reply.into()))
}

/// When a message is to be delivered, as the server counts.
pub fn schedule_date(options: &SendOptions) -> Option<i32> {
    options.at.map(|at| i32::try_from(at / 1000).unwrap_or(i32::MAX))
}

pub fn text_request(
    shared: &Shared,
    to: &ChatRef,
    body: &str,
    formatting: &[TextEntity],
    options: &SendOptions,
    random_id: i64,
) -> Result<tl::functions::messages::SendMessage> {
    Ok(tl::functions::messages::SendMessage {
        no_webpage: options.no_preview,
        silent: options.silent,
        background: false,
        clear_draft: true,
        noforwards: false,
        update_stickersets_order: false,
        invert_media: false,
        allow_paid_floodskip: false,
        peer: shared.input(to.peer)?,
        reply_to: reply(shared, to, options)?,
        message: body.to_string(),
        random_id,
        reply_markup: None,
        entities: entities::sent(shared, body, formatting, shared.may_send_custom_emoji(to.peer)),
        schedule_date: schedule_date(options),
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
        rich_message: None,
    })
}

/// The message that carries a file, with its caption.
pub fn media_request(
    shared: &Shared,
    to: &ChatRef,
    media: tl::enums::InputMedia,
    caption: &str,
    formatting: &[TextEntity],
    options: &SendOptions,
    random_id: i64,
) -> Result<tl::functions::messages::SendMedia> {
    Ok(tl::functions::messages::SendMedia {
        silent: options.silent,
        background: false,
        clear_draft: true,
        noforwards: false,
        // The pack of a sticker that is used moves up, as it does in other apps.
        update_stickersets_order: true,
        invert_media: false,
        allow_paid_floodskip: false,
        peer: shared.input(to.peer)?,
        reply_to: reply(shared, to, options)?,
        media,
        message: caption.to_string(),
        random_id,
        reply_markup: None,
        entities: entities::sent(shared, caption, formatting, shared.may_send_custom_emoji(to.peer)),
        schedule_date: schedule_date(options),
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    })
}

/// A text, with the preview that was chosen for it if there is one.
pub fn text(
    shared: &Shared,
    to: &ChatRef,
    body: &str,
    formatting: &[TextEntity],
    options: &SendOptions,
    random_id: i64,
) -> Result<Request> {
    let chosen = options.preview.as_ref().filter(|p| !options.no_preview && !p.url.is_empty());
    let Some(preview) = chosen else {
        return Ok(Request::Text(text_request(shared, to, body, formatting, options, random_id)?.into()));
    };
    let page = tl::types::InputMediaWebPage {
        force_large_media: false,
        force_small_media: false,
        // The text goes also without the page.
        optional: true,
        url: preview.url.clone(),
    };
    Ok(Request::Media(media_request(shared, to, page.into(), body, formatting, options, random_id)?.into()))
}

// Answers

/// What came out of sending something.
pub struct Sent {
    pub id: i32,
    /// The message as the server stored it, unless it only gave its number.
    pub message: Option<tl::enums::Message>,
    /// What it says of a text it only gave a number to.
    pub short: Option<Short>,
    pub date: i32,
    /// Whether it waits on the server for its hour.
    pub scheduled: bool,
}

/// The parts of a sent text that only the server knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Short {
    pub entities: Vec<tl::enums::MessageEntity>,
    pub media: Option<tl::enums::MessageMedia>,
    pub ttl_period: Option<i32>,
}

impl Sent {
    /// The daemon's name for it from now on.
    pub fn name(&self) -> String {
        if self.scheduled { MessageRef::Scheduled(self.id) } else { MessageRef::Plain(self.id) }.to_string()
    }
}

/// Finds the message sent with `random` among the changes it caused.
pub fn find_sent(answer: &tl::enums::Updates, random: i64) -> Option<Sent> {
    use tl::enums::{Update as U, Updates as A};
    let updates = match answer {
        A::UpdateShortSentMessage(s) => {
            let short = Short {
                entities: s.entities.clone().unwrap_or_default(),
                media: s.media.clone(),
                ttl_period: s.ttl_period,
            };
            return Some(Sent { id: s.id, message: None, short: Some(short), date: s.date, scheduled: false });
        }
        A::Updates(u) => &u.updates,
        A::Combined(u) => &u.updates,
        _ => return None,
    };
    let id = updates.iter().find_map(|u| match u {
        U::MessageId(u) if u.random_id == random => Some(u.id),
        _ => None,
    })?;
    let message = updates.iter().find_map(|u| {
        let (message, scheduled) = match u {
            U::NewMessage(u) => (&u.message, false),
            U::NewChannelMessage(u) => (&u.message, false),
            U::NewScheduledMessage(u) => (&u.message, true),
            _ => return None,
        };
        matches!(message, tl::enums::Message::Message(m) if m.id == id).then(|| (message.clone(), scheduled))
    });
    let scheduled = message.as_ref().is_some_and(|(_, scheduled)| *scheduled);
    Some(Sent { id, message: message.map(|(message, _)| message), short: None, date: 0, scheduled })
}

/// Same, for what left with this token.
pub fn sent_with(answer: &tl::enums::Updates, token: &Token) -> Option<Sent> {
    let sent = find_sent(answer, token.random_id)?;
    // A number alone does not say what it counts.
    let scheduled = sent.scheduled || (sent.message.is_none() && token.at.is_some());
    Some(Sent { scheduled, ..sent })
}

/// What a message says, to know it again by.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Text(String),
    /// The server makes its own file of a photo.
    Photo { caption: String },
    /// Same, a film of most of them.
    Gif { caption: String },
    File { caption: String, size: u64 },
    Sticker { size: i64 },
    /// Nothing that could tell it from others.
    Else,
}

impl Said {
    fn is(&self, content: &Content) -> bool {
        // The server cuts the blanks around a text.
        let same = |a: &str, b: Option<&str>| a.trim() == b.unwrap_or_default().trim();
        match (self, content) {
            (Said::Text(said), Content::Text { body }) => same(said, Some(body)),
            (Said::Photo { caption }, Content::Media(m)) => {
                m.kind == MediaKind::Image && same(caption, m.caption.as_deref())
            }
            (Said::Gif { caption }, Content::Media(m)) => {
                matches!(m.kind, MediaKind::Image | MediaKind::Video) && same(caption, m.caption.as_deref())
            }
            (Said::File { caption, size }, Content::Media(m)) => {
                m.size == Some(*size) && same(caption, m.caption.as_deref())
            }
            (Said::Sticker { size }, Content::Media(m)) => {
                m.kind == MediaKind::Sticker && m.size == u64::try_from(*size).ok()
            }
            _ => false,
        }
    }
}

/// Picks the message that an earlier try became, among own messages of its chat
/// given by number, time and content. The server has said that it arrived, so
/// it is one of those: of several that say the same it is the oldest that no
/// other name claims, and whichever is taken, none gets lost.
fn pick(
    shared: &Shared,
    chat: i64,
    token: &Token,
    said: &Said,
    candidates: impl Iterator<Item = (i32, Timestamp, Content)>,
) -> Option<i32> {
    candidates
        .filter(|(_, ts, content)| *ts >= token.first_try - CLOCKS_APART && said.is(content))
        .map(|(id, ..)| id)
        .filter(|id| {
            let claimed = check("reading a sent message", shared.store.token_of(chat, &id.to_string()));
            claimed.is_none_or(|t| t.local_id == token.local_id)
        })
        .min()
}

/// Same, among messages the server has just given.
pub fn match_sent(
    shared: &Shared,
    chat: i64,
    token: &Token,
    said: &Said,
    candidates: &[tl::types::Message],
) -> Option<i32> {
    let own = candidates.iter().filter(|m| m.out || chat == shared.me());
    let own = own.map(|m| (m.id, i64::from(m.date) * 1000, convert::body(&m.message, m.media.as_ref()).content));
    pick(shared, chat, token, said, own)
}

/// Same, among those that are here already.
pub fn match_known(shared: &Shared, chat: i64, token: &Token, said: &Said) -> Option<i32> {
    let ids = check("reading the own messages", shared.store.newest_out(chat, LOOKED_AT));
    let known = ids.into_iter().filter_map(|id| {
        let message = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string())?;
        Some((id, message.ts, message.content))
    });
    pick(shared, chat, token, said, known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Bench, bench, doc, document_media, photo_media, sticker_doc, text as message};

    const ANA: i64 = 5;

    fn options() -> SendOptions {
        SendOptions::default()
    }

    fn message_reply(to: Option<tl::enums::InputReplyTo>) -> tl::types::InputReplyToMessage {
        let Some(tl::enums::InputReplyTo::Message(to)) = to else { panic!("{to:?}") };
        to
    }

    #[tokio::test]
    async fn text_request_carries_the_token_reply_and_flags() {
        let b = bench("text-request");
        let to = ChatRef::parse("5").unwrap();
        let bold = [TextEntity { start: 0, len: 2, kind: "bold".into(), ..Default::default() }];
        let with = SendOptions { reply_to: Some("10".into()), quote: Some("a part".into()), ..options() };
        let r = text_request(&b.shared, &to, "hi there", &bold, &with, 77).unwrap();
        assert_eq!((r.message.as_str(), r.random_id, r.clear_draft), ("hi there", 77, true));
        assert!(!r.silent && !r.no_webpage && r.schedule_date.is_none());
        assert_eq!(r.entities.as_ref().map(Vec::len), Some(1));
        assert!(matches!(&r.peer, tl::enums::InputPeer::User(u) if u.user_id == ANA && u.access_hash == 50));
        let reply = message_reply(r.reply_to);
        assert_eq!((reply.reply_to_msg_id, reply.top_msg_id, reply.quote_text.as_deref()), (10, None, Some("a part")));

        // Nothing to answer, and a quote of nothing.
        let quote = SendOptions { quote: Some("a part".into()), ..options() };
        assert!(text_request(&b.shared, &to, "hi", &[], &quote, 77).unwrap().reply_to.is_none());
        // One of the daemon's own names, and a chat nobody knows.
        let wrong = SendOptions { reply_to: Some("local-1".into()), ..options() };
        assert!(text_request(&b.shared, &to, "hi", &[], &wrong, 77).is_err());
        assert!(text_request(&b.shared, &6.into(), "hi", &[], &options(), 77).is_err());
    }

    #[tokio::test]
    async fn a_thread_is_written_to_through_its_first_message() {
        let b = bench("text-thread");
        let to = ChatRef::parse("-1000000000009/77").unwrap();
        let r = text_request(&b.shared, &to, "hi", &[], &options(), 1).unwrap();
        assert!(matches!(&r.peer, tl::enums::InputPeer::Channel(c) if c.channel_id == 9));
        let opened = message_reply(r.reply_to);
        assert_eq!((opened.reply_to_msg_id, opened.top_msg_id), (77, Some(77)));
        let with = SendOptions { reply_to: Some("80".into()), ..options() };
        let answer = message_reply(reply(&b.shared, &to, &with).unwrap());
        assert_eq!((answer.reply_to_msg_id, answer.top_msg_id), (80, Some(77)));
        assert!(reply(&b.shared, &ChatRef::parse("-1000000000009/p5").unwrap(), &options()).is_err());
    }

    #[tokio::test]
    async fn silent_and_no_preview_reach_the_request() {
        let b = bench("text-flags");
        let with = SendOptions { silent: true, no_preview: true, at: Some(1_700_000_000_900), ..options() };
        let r = text_request(&b.shared, &ANA.into(), "hi", &[], &with, 1).unwrap();
        assert_eq!((r.silent, r.no_webpage, r.schedule_date), (true, true, Some(1_700_000_000)));
        // No preview also when one was chosen before.
        let page = LinkPreview { url: "https://example.org".into(), ..Default::default() };
        let with = SendOptions { preview: Some(page), ..with };
        let request = text(&b.shared, &ANA.into(), "https://example.org", &[], &with, 1).unwrap();
        assert!(matches!(request, Request::Text(_)));
        let file = media_request(&b.shared, &ANA.into(), tl::enums::InputMedia::Empty, "", &[], &with, 1).unwrap();
        assert_eq!((file.silent, file.schedule_date), (true, Some(1_700_000_000)));
    }

    #[tokio::test]
    async fn a_chosen_preview_goes_as_web_page_media() {
        let b = bench("text-preview");
        let page = LinkPreview { url: "https://example.org/a".into(), ..Default::default() };
        let with = SendOptions { preview: Some(page), reply_to: Some("10".into()), ..options() };
        let bold = [TextEntity { start: 0, len: 4, kind: "bold".into(), ..Default::default() }];
        let request = text(&b.shared, &ANA.into(), "look https://example.org/a", &bold, &with, 77).unwrap();
        let Request::Media(r) = &request else { panic!("{request:?}") };
        let tl::enums::InputMedia::WebPage(page) = &r.media else { panic!() };
        assert_eq!((page.url.as_str(), page.optional), ("https://example.org/a", true));
        assert_eq!((r.message.as_str(), r.random_id), ("look https://example.org/a", 77));
        assert_eq!(message_reply(r.reply_to.clone()).reply_to_msg_id, 10);

        // The server did not take the formatting: the same message, plain.
        let mut plain = request.clone();
        assert!(plain.drop_entities() && !plain.drop_entities());
        let Request::Media(plain) = plain else { panic!() };
        assert_eq!(tl::functions::messages::SendMedia { entities: r.entities.clone(), ..*plain }, **r);
    }

    #[tokio::test]
    async fn media_request_carries_the_token_and_the_reply() {
        let b = bench("file-request");
        let token = b.shared.store.token("local-1", 0, "5", None, 1).unwrap();
        let with = SendOptions { reply_to: Some("10".into()), quote: Some("a part".into()), ..options() };
        let bold = [TextEntity { start: 0, len: 4, kind: "bold".into(), ..Default::default() }];
        let file = tl::types::InputMediaDice { emoticon: "x".into() }.into();
        let r = media_request(&b.shared, &ANA.into(), file, "look", &bold, &with, token.random_id).unwrap();
        assert_eq!((r.message.as_str(), r.random_id, r.clear_draft), ("look", token.random_id, true));
        assert_eq!(r.entities.as_ref().map(Vec::len), Some(1));
        assert!(matches!(&r.media, tl::enums::InputMedia::Dice(_)));
        let to = message_reply(r.reply_to);
        assert_eq!((to.reply_to_msg_id, to.quote_text.as_deref()), (10, Some("a part")));
    }

    #[tokio::test]
    async fn reply_reaches_send_file() {
        let b = bench("file-reply");
        let request = |reply_to: Option<&str>| {
            let with = SendOptions { reply_to: reply_to.map(str::to_string), ..options() };
            media_request(&b.shared, &ANA.into(), tl::enums::InputMedia::Empty, "look", &[], &with, 77)
        };
        assert_eq!(message_reply(request(Some("10")).unwrap().reply_to).reply_to_msg_id, 10);
        let plain = request(None).unwrap();
        assert!(plain.reply_to.is_none() && plain.message == "look");
        assert!(request(Some("local-1")).is_err());
    }

    #[test]
    fn the_sent_message_is_found_in_the_answer() {
        let new = |id| tl::types::UpdateNewMessage { message: message(id, 5, "x").into(), pts: 1, pts_count: 1 }.into();
        let number = |id, random_id| tl::types::UpdateMessageId { id, random_id }.into();
        let answer = |updates| {
            tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 }.into()
        };
        let several = answer(vec![number(7, 1), number(8, 2), new(7), new(8)]);
        let sent = find_sent(&several, 2).unwrap();
        assert_eq!(sent.name(), "8");
        assert!(matches!(sent.message, Some(tl::enums::Message::Message(m)) if m.id == 8));
        assert!(find_sent(&several, 3).is_none());
        // One that waits for its hour.
        let later = tl::types::UpdateNewScheduledMessage { message: message(8, 5, "x").into() }.into();
        assert_eq!(find_sent(&answer(vec![number(8, 2), later]), 2).unwrap().name(), "s8");
    }

    fn own(id: i32, body: &str) -> tl::types::Message {
        let mut m = message(id, ANA, body);
        m.out = true;
        m
    }

    /// The number of a message whose answer got lost, first tried so many
    /// seconds after the messages of these tests start.
    fn lost(b: &Bench, local_id: &str, second: i64) -> Token {
        let first = b.shared.store.token(local_id, 0, "5", None, (1_700_000_000 + second) * 1000).unwrap();
        b.shared.store.mark_left(local_id).unwrap();
        Token { left: true, ..first }
    }

    #[tokio::test]
    async fn two_equal_texts_pair_in_order() {
        let b = bench("lost-pairs");
        let said = Said::Text("ok ".into());
        let (one, two) = (lost(&b, "local-1", 10), lost(&b, "local-2", 11));
        // Newest first, as the server lists them.
        let there = [own(12, "ok"), own(11, "ok"), own(10, "no"), message(13, ANA, "ok")];
        assert_eq!(match_sent(&b.shared, ANA, &one, &said, &there), Some(11));
        b.shared.store.settle("local-1", 0, "11").unwrap();
        assert_eq!(match_sent(&b.shared, ANA, &two, &said, &there), Some(12));
        // Asked again, the first keeps its own.
        assert_eq!(match_sent(&b.shared, ANA, &one, &said, &there), Some(11));
    }

    #[tokio::test]
    async fn claimed_messages_are_skipped() {
        let b = bench("lost-claimed");
        let said = Said::Text("ok".into());
        lost(&b, "local-1", 10);
        b.shared.store.settle("local-1", 0, "11").unwrap();
        let two = lost(&b, "local-2", 11);
        assert_eq!(match_sent(&b.shared, ANA, &two, &said, &[own(11, "ok")]), None);
        assert_eq!(match_sent(&b.shared, ANA, &two, &said, &[own(11, "ok"), own(12, "ok")]), Some(12));
        // Nor is one that was there before the first try, but for what the
        // clocks may differ.
        let late = lost(&b, "local-3", 30);
        assert_eq!(match_sent(&b.shared, ANA, &late, &said, &[own(24, "ok")]), None);
        assert_eq!(match_sent(&b.shared, ANA, &late, &said, &[own(25, "ok")]), Some(25));
    }

    #[tokio::test]
    async fn files_are_known_again_by_what_they_are() {
        let b = bench("lost-files");
        let with = |id, caption: &str, media| {
            let mut m = own(id, caption);
            m.media = Some(media);
            m
        };
        let film = |id, size| document_media(tl::types::Document { size, ..doc(id, "video/mp4", Vec::new()) });
        let there = [
            with(11, "look", film(1, 500)),
            with(12, "look", film(2, 1000)),
            with(13, "", film(3, 1000)),
            with(14, "look", photo_media(4, Vec::new())),
            with(15, "", document_media(sticker_doc(5, "image/webp"))),
            own(16, "look"),
            with(17, "wave", document_media(doc(6, "video/mp4", vec![tl::enums::DocumentAttribute::Animated]))),
        ];
        let token = lost(&b, "local-1", 10);
        let found = |said: Said| match_sent(&b.shared, ANA, &token, &said, &there);
        assert_eq!(found(Said::File { caption: "look".into(), size: 1000 }), Some(12));
        assert_eq!(found(Said::File { caption: "look".into(), size: 7 }), None);
        assert_eq!(found(Said::Photo { caption: "look".into() }), Some(14));
        // The server has made a film of it.
        assert_eq!(found(Said::Gif { caption: "wave".into() }), Some(17));
        assert_eq!(found(Said::Sticker { size: 1000 }), Some(15));
        assert_eq!(found(Said::Sticker { size: 7 }), None);
        assert_eq!(found(Said::Text("look".into())), Some(16));
    }
}
