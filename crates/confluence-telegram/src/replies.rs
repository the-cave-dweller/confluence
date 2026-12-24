//! What a message shows of the one it answers, also when that one is not here.
//!
//! The daemon draws a quote from an original it has. For the others the server
//! is asked, all of a chat at once and only for the lines of the quote: an
//! original from far back does not become part of the history, where it would
//! stand alone.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::Result;
use confluence_core::model::*;
use grammers_tl_types as tl;

use crate::background::{Errand, retry_after};
use crate::ids::{ChatRef, MessageRef};
use crate::link::Link;
use crate::origin::{self, Place};
use crate::shared::{Shared, check, lock};
use crate::{convert, dialogs, peers, updates, words};

/// How long to collect before asking.
const COLLECTING: Duration = Duration::from_millis(300);
/// Messages the server gives at once.
const AT_ONCE: usize = 100;
/// Characters of the original that are kept.
const LINES: usize = 200;

/// By chat, messages whose original has to be asked for.
#[derive(Default)]
pub struct Wanted(HashMap<i64, Waiting>);

#[derive(Default)]
struct Waiting {
    answers: HashSet<MessageRef>,
    /// Whether they will be asked for in a moment.
    due: bool,
}

fn want(shared: &Shared, chat: i64, answer: MessageRef) {
    let mut wanted = lock(&shared.wanted);
    let waiting = wanted.0.entry(chat).or_default();
    waiting.answers.insert(answer);
    if !std::mem::replace(&mut waiting.due, true) {
        shared.errand_after(COLLECTING, Errand::Originals(chat));
    }
}

// What the message says

/// The author of something that comes from elsewhere, as far as it is told.
pub fn author(shared: &Shared, from: &tl::types::MessageFwdHeader) -> Option<String> {
    let name = || from.from_id.as_ref().map(|p| shared.name_in_a_message(peers::of(p)));
    from.from_name.clone().filter(|n| !n.is_empty()).or_else(name)
}

fn kind_of(media: &tl::enums::MessageMedia) -> Option<MediaKind> {
    match convert::body("", Some(media)).content {
        Content::Media(m) => Some(m.kind),
        _ => None,
    }
}

/// The lines of a quote.
pub fn preview_of(original: &Message) -> ReplyPreview {
    let cut = |text: &str| text.chars().take(LINES).collect::<String>();
    let (text, kind, thumbnail) = match &original.content {
        Content::Text { body } | Content::Notice { body } => (cut(body), None, None),
        Content::Media(m) => {
            let picture = m.path.clone().filter(|_| m.kind == MediaKind::Image);
            let seen = m.thumbnail.clone().or(picture).filter(|_| !m.view_once);
            (m.caption.as_deref().map(cut).unwrap_or_default(), Some(m.kind), seen)
        }
        other => (cut(&other.preview()), None, None),
    };
    ReplyPreview { sender_name: original.sender_name.clone(), text, kind, thumbnail, ..Default::default() }
}

fn stored(shared: &Shared, chat: &str, id: &str) -> Option<Message> {
    shared.host.get_message(&shared.account, chat, id)
}

/// The one answer of a poll, or the one line of a checklist, that is answered.
fn item(shared: &Shared, original: Place, h: &tl::types::MessageReplyHeader) -> Option<String> {
    if h.todo_item_id.is_none() && h.poll_option.is_none() {
        return None;
    }
    let body = check("reading a message", shared.store.body(original.chat, original.id))?;
    let text = |t: &tl::enums::TextWithEntities| {
        let tl::enums::TextWithEntities::Entities(t) = t;
        t.text.clone()
    };
    match (convert::decode(&body).ok()?, h.todo_item_id, &h.poll_option) {
        (tl::enums::MessageMedia::ToDo(m), Some(id), _) => {
            let tl::enums::TodoList::List(list) = m.todo;
            list.list.iter().find_map(|tl::enums::TodoItem::Item(i)| (i.id == id).then(|| text(&i.title)))
        }
        (tl::enums::MessageMedia::Poll(m), _, Some(option)) => {
            let tl::enums::Poll::Poll(poll) = m.poll;
            poll.answers.iter().find_map(|a| match a {
                tl::enums::PollAnswer::Answer(a) if a.option == *option => Some(text(&a.text)),
                _ => None,
            })
        }
        _ => None,
    }
}

/// The name of the message that the one at `at` answers and what is known of
/// it. The rest is asked for; `before` is what was here until now.
pub fn quoted(
    shared: &Shared,
    at: Place,
    header: Option<&tl::enums::MessageReplyHeader>,
    before: Option<&Message>,
) -> (Option<String>, Option<ReplyPreview>) {
    use tl::enums::MessageReplyHeader as H;
    let h = match header {
        None => return (None, None),
        Some(H::Header(h)) => h,
        Some(H::MessageReplyStoryHeader(s)) => {
            let sender_name = shared.name_in_a_message(peers::of(&s.peer));
            return (None, Some(ReplyPreview { sender_name, text: words::STORY.into(), ..Default::default() }));
        }
    };
    let old = matches!(at.id, MessageRef::Old(_));
    let elsewhere = h.reply_to_peer_id.as_ref().map(peers::of).filter(|chat| *chat != at.chat);
    let kind = h.reply_media.as_ref().and_then(kind_of);
    let from = h.reply_from.as_ref().map(|tl::enums::MessageFwdHeader::Header(from)| from);
    let sender_name = from.and_then(|from| author(shared, from)).unwrap_or_default();
    let quote = h.quote_text.clone().filter(|q| h.quote && !q.is_empty());

    let Some(id) = h.reply_to_msg_id else {
        // Of one that cannot be reached there is what came with the answer.
        let known = from.is_some() || kind.is_some();
        let chat = elsewhere.map(|chat| chat.to_string());
        let gone = ReplyPreview { sender_name, kind, chat, gone: true, ..Default::default() };
        return (None, known.then_some(gone));
    };
    if let Some(chat) = elsewhere {
        let there = origin::place(shared, chat, id);
        let (chat, id) = (there.chat.to_string(), there.id.to_string());
        let mut preview = stored(shared, &chat, &id).map(|m| preview_of(&m)).unwrap_or_default();
        if preview.sender_name.is_empty() {
            preview.sender_name = sender_name;
        }
        if preview.text.is_empty() {
            preview.text = h.quote_text.clone().unwrap_or_default().chars().take(LINES).collect();
        }
        preview.kind = preview.kind.or(kind);
        let preview = keep_known(ReplyPreview { quote, chat: Some(chat), ..preview }, &id, before);
        if is_blank(&preview) {
            want(shared, at.chat, at.id);
        }
        return (Some(id), Some(preview));
    }
    // Every message of a topic points at the message that opened it.
    if h.forum_topic && h.reply_to_top_id.is_none() {
        return (None, None);
    }
    let there = Place { id: if old { MessageRef::Old(id) } else { id.into() }, ..at };
    let id = there.id.to_string();
    let quote = quote.or_else(|| item(shared, there, h));
    if check("reading a message", shared.store.has(there.chat, there.id)) {
        // The daemon has the rest, and looks only where nothing is said.
        let whole = |quote| {
            let known = stored(shared, &there.chat.to_string(), &id).map(|m| preview_of(&m)).unwrap_or_default();
            ReplyPreview { quote: Some(quote), ..known }
        };
        return (Some(id.clone()), quote.map(whole));
    }
    let preview = keep_known(ReplyPreview { quote, ..Default::default() }, &id, before);
    if is_blank(&preview) {
        want(shared, at.chat, at.id);
    }
    (Some(id), Some(preview).filter(|p| *p != ReplyPreview::default()))
}

/// Whether nothing is known of the original.
fn is_blank(p: &ReplyPreview) -> bool {
    p.sender_name.is_empty() && p.text.is_empty() && p.kind.is_none() && !p.gone
}

/// What was found out about the original before, when that is more.
fn keep_known(now: ReplyPreview, id: &str, before: Option<&Message>) -> ReplyPreview {
    let known = before.filter(|b| b.reply_to.as_deref() == Some(id)).and_then(|b| b.reply.clone());
    match known {
        Some(known) if is_blank(&now) && known.chat == now.chat => ReplyPreview { quote: now.quote, ..known },
        _ => now,
    }
}

/// What an own message shows of the one it answers, until the server says it.
pub fn of_sent(shared: &Shared, to: &ChatRef, options: &SendOptions) -> Option<ReplyPreview> {
    let id = options.reply_to.as_deref()?;
    let chat = elsewhere(to, options);
    if chat.is_none() && options.quote.is_none() {
        return None;
    }
    let there = chat.map_or_else(|| to.peer.to_string(), str::to_string);
    let known = stored(shared, &there, id).map(|m| preview_of(&m)).unwrap_or_default();
    Some(ReplyPreview { quote: options.quote.clone(), chat: chat.map(str::to_string), ..known })
}

/// The chat of the answered message, when it is not the one written in.
pub fn elsewhere<'a>(to: &ChatRef, options: &'a SendOptions) -> Option<&'a str> {
    options.reply_chat.as_deref().filter(|chat| !chat.is_empty() && ChatRef::parse(chat).ok().as_ref() != Some(to))
}

// Asking

/// Asks for the messages that these answer. Whoever answers is named and not
/// the original, which may be in a chat that nobody here is in.
fn asked_for(answers: &[(MessageRef, Message)]) -> Vec<tl::enums::InputMessage> {
    let number = |(id, _): &(MessageRef, Message)| id.filed().ok().map(|(_, id)| id);
    answers.iter().filter_map(number).map(|id| tl::types::InputMessageReplyTo { id }.into()).collect()
}

/// Completes the quotes of a chat. What cannot be asked for now is asked for
/// again with the next ones.
pub async fn fetch(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    let Some(waiting) = lock(&shared.wanted).0.remove(&chat) else { return Ok(()) };
    let (mut before, mut own) = (Vec::new(), Vec::new());
    for id in waiting.answers {
        let Some(answer) = stored(shared, &chat.to_string(), &id.to_string()) else { continue };
        if let Some(original) = original_of(shared, &answer) {
            // It came with the same page. Without a word of it the daemon
            // looks by itself.
            if answer.reply.is_some() {
                show(shared, chat, id, Some(&original));
            }
        } else if matches!(id, MessageRef::Old(_)) {
            before.push((id, answer));
        } else {
            own.push((id, answer));
        }
    }
    for (old, answers) in [(true, before), (false, own)] {
        for (done, some) in answers.chunks(AT_ONCE).enumerate() {
            match dialogs::by_name(shared, link, chat, old, asked_for(some)).await {
                Ok(originals) => take(shared, chat, some, &originals),
                Err(e) => {
                    if retry_after(&e).is_some() {
                        let left = answers[done * AT_ONCE..].iter().map(|(id, _)| *id);
                        lock(&shared.wanted).0.entry(chat).or_default().answers.extend(left);
                    }
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// Where the message that this one answers is.
fn place_of_original(answer: &Message) -> Option<(String, String)> {
    let chat = answer.reply.as_ref().and_then(|r| r.chat.clone()).unwrap_or_else(|| answer.chat.clone());
    Some((chat, answer.reply_to.clone()?))
}

fn original_of(shared: &Shared, answer: &Message) -> Option<Message> {
    let (chat, id) = place_of_original(answer)?;
    stored(shared, &chat, &id)
}

/// Finds the original of each message in what the server gave. None of them is
/// stored.
pub fn take(
    shared: &Shared,
    chat: i64,
    answers: &[(MessageRef, Message)],
    originals: &[tl::enums::Message],
) {
    let shown: Vec<Message> = originals.iter().filter_map(|m| updates::shown(shared, m)).collect();
    for (id, answer) in answers {
        let place = place_of_original(answer);
        let original = shown.iter().find(|m| place.as_ref().is_some_and(|(chat, id)| *chat == m.chat && *id == m.id));
        show(shared, chat, *id, original);
    }
}

/// Puts what is known of the original into the message that answers it.
fn show(shared: &Shared, chat: i64, answer: MessageRef, original: Option<&Message>) {
    updates::change(shared, chat, answer, |m| {
        let known = m.reply.take().unwrap_or_default();
        m.reply = Some(match original {
            Some(original) => ReplyPreview { quote: known.quote, chat: known.chat, ..preview_of(original) },
            None => ReplyPreview {
                sender_name: known.sender_name,
                kind: known.kind,
                chat: known.chat,
                gone: true,
                ..Default::default()
            },
        });
    });
}
