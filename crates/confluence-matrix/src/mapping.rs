//! Pure conversion of Matrix events into the protocol-neutral model.
//!
//! Works on the event JSON: bridges and older clients send fields that a
//! strict parser rejects, and one odd event must not hide a conversation. Only
//! message contents go through the typed SDK structures.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use serde_json::Value;
use confluence_core::model::{Content, Delivery, Media, MediaKind, Message, ReplyPreview, Timestamp, fail};
use confluence_core::network;

use crate::caps::RoomFeatures;
use crate::links::{Edit, ReactionRow};

/// What the conversion needs to know about the room.
pub struct RoomContext<'a> {
    pub account: &'a str,
    pub chat: &'a str,
    pub me: &'a str,
    /// One-to-one chat: membership and room detail changes are left out, since
    /// bridges produce them on their own.
    pub direct: bool,
    /// Bridge bot, whose service events are left out.
    pub bot: Option<&'a str>,
    pub names: &'a HashMap<String, String>,
}

impl RoomContext<'_> {
    pub fn name(&self, user: &str) -> String {
        self.names.get(user).cloned().unwrap_or_else(|| localpart(user).to_string())
    }
}

#[derive(Debug, PartialEq)]
pub enum Mapped {
    Message {
        message: Box<Message>,
        /// Newest edit, when the server attached it to the original.
        edit: Option<Edit>,
        /// The message of the account that this one was sent instead of, after
        /// its bridge had failed with it.
        again: Option<String>,
        /// What an older client says of the message that this one answers.
        fallback: Option<ReplyPreview>,
    },
    Edit(Edit),
    Reaction(ReactionRow),
    Redaction {
        target: String,
        /// Id of the redaction itself, when the account made it: a bridge may
        /// say later that it failed.
        own: Option<String>,
        /// Nothing is to be left of the message.
        hidden: bool,
    },
    Status(Report),
    Ignored,
}

/// What a bridge says became of an event of the account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub target: String,
    /// Transaction id of the target, when the bridge knows it.
    pub token: Option<String>,
    pub status: Option<Delivery>,
    pub outcome: Option<Outcome>,
    /// When the message disappears.
    pub expires: Option<Timestamp>,
    /// Whom it reached, by their ids.
    pub reached: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Accepted,
    /// `code` is one of `model::fail`, and `detail` the bridge's own words.
    Failed { code: &'static str, detail: Option<String> },
    /// A failure that the bridge has no name for. Whether something reached
    /// the other network depends on whether it is connected.
    Unnamed { detail: Option<String> },
}

pub fn localpart(user: &str) -> &str {
    user.trim_start_matches('@').split(':').next().unwrap_or(user)
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Users whose display names the conversion of this event will look up.
pub fn mentioned_users(event: &Value) -> impl Iterator<Item = &str> {
    let member = (text(event, "type") == Some("m.room.member")).then(|| text(event, "state_key")).flatten();
    let content = event.get("content").unwrap_or(&Value::Null);
    let answered = only_mention(content).filter(|_| content.get(QUOTE).is_some());
    let quoted = text(content, "body").and_then(quoted_fallback).map(|(user, _)| user);
    text(event, "sender").into_iter().chain(member).chain(answered).chain(quoted)
}

/// `undecryptable` marks an event whose key is missing.
pub fn map_event(ctx: &RoomContext, event: &Value, undecryptable: bool) -> Mapped {
    let (Some(kind), Some(id), Some(sender)) = (text(event, "type"), text(event, "event_id"), text(event, "sender"))
    else {
        return Mapped::Ignored;
    };
    let ts = event.get("origin_server_ts").and_then(Value::as_i64).unwrap_or(0);
    let null = Value::Null;
    let content = event.get("content").unwrap_or(&null);
    let relation = content.get("m.relates_to").unwrap_or(&null);
    let relation_target = text(relation, "event_id");

    if event.get("state_key").is_some() {
        return match state_notice(ctx, event, kind, sender, content) {
            Some(body) => message(ctx, event, id, sender, ts, Content::Notice { body }, None),
            None => Mapped::Ignored,
        };
    }
    if kind == "m.room.redaction" {
        // Moved into the content in room version 11.
        return match text(event, "redacts").or_else(|| text(content, "redacts")) {
            Some(target) => Mapped::Redaction {
                target: target.to_string(),
                own: (sender == ctx.me).then(|| id.to_string()),
                hidden: marked(content, NO_PLACEHOLDER),
            },
            None => Mapped::Ignored,
        };
    }

    let shown = matches!(kind, "m.room.message" | "m.room.encrypted" | "m.sticker");
    if let Some(redaction) = event.pointer("/unsigned/redacted_because") {
        return if !shown {
            Mapped::Ignored
        } else if marked(redaction.get("content").unwrap_or(&null), NO_PLACEHOLDER) {
            Mapped::Redaction { target: id.to_string(), own: None, hidden: true }
        } else {
            message(ctx, event, id, sender, ts, Content::Deleted, None)
        };
    }
    if undecryptable || kind == "m.room.encrypted" {
        // Relations stay readable: an encrypted edit is not a message.
        if text(relation, "rel_type") == Some("m.replace") {
            return Mapped::Ignored;
        }
        let content = Content::Unsupported { description: "Encrypted message, waiting for its key".into() };
        return message(ctx, event, id, sender, ts, content, reply_target(relation));
    }

    match kind {
        "m.reaction" => match (relation_target, text(relation, "key")) {
            (Some(target), Some(key)) => Mapped::Reaction(ReactionRow {
                id: id.to_string(),
                target: target.to_string(),
                sender: sender.to_string(),
                key: key.to_string(),
            }),
            _ => Mapped::Ignored,
        },
        // Any member of a room can send this event; only its bridge knows what
        // became of a message.
        "com.beeper.message_send_status" if ctx.bot != Some(sender) => Mapped::Ignored,
        "com.beeper.message_send_status" => match relation_target {
            Some(target) => Mapped::Status(report(target, content, ts)),
            None => Mapped::Ignored,
        },
        _ => {
            if text(relation, "rel_type") == Some("m.replace") {
                return edit(ctx, event).map_or(Mapped::Ignored, Mapped::Edit);
            }
            let reply_to = reply_target(relation);
            let Some(converted) = message_content(ctx, kind, sender, content, reply_to.is_some()) else {
                return Mapped::Ignored;
            };
            let Mapped::Message { mut message, .. } = message(ctx, event, id, sender, ts, converted, reply_to) else {
                return Mapped::Ignored;
            };
            message.mention = !message.outgoing && names_user(content, ctx.me);
            message.reply = message.reply_to.as_ref().and_then(|_| quote_preview(ctx, content));
            let fallback = message.reply_to.as_ref().and_then(|_| quoted_fallback(text(content, "body")?));
            let fallback = fallback.map(|(user, said)| ReplyPreview {
                sender_name: ctx.name(user),
                text: short(&said),
                ..Default::default()
            });
            // From anybody else it would hide a message of the account.
            let again = content.pointer("/com.beeper.message_send_retry/original_event_id").and_then(Value::as_str);
            let again = again.filter(|_| message.outgoing).map(str::to_string);
            let edit = event
                .pointer("/unsigned/m.relations/m.replace")
                .and_then(|replacement| edit(ctx, replacement))
                .filter(|edit| edit.target == id && edit.sender == sender);
            Mapped::Message { message, edit, again, fallback }
        }
    }
}

/// Mark on a redaction after which nothing is shown in place of the message.
pub const NO_PLACEHOLDER: &str = "com.beeper.dont_render_redacted_placeholder";
/// Copy of the answered message that a bridge or a program of Beeper puts in
/// an answer.
pub const QUOTE: &str = "com.beeper.quote";
/// Characters of an answered message that are shown, and that are sent.
const SHOWN_QUOTE: usize = 200;
const SENT_QUOTE: usize = 500;

fn marked(content: &Value, key: &str) -> bool {
    content.get(key).and_then(Value::as_bool) == Some(true)
}

pub fn short(text: &str) -> String {
    text.chars().take(SHOWN_QUOTE).collect()
}

/// The user a message mentions, when it is a single one.
fn only_mention(content: &Value) -> Option<&str> {
    match content.pointer("/m.mentions/user_ids")?.as_array()?.as_slice() {
        [user] => user.as_str(),
        _ => None,
    }
}

/// What the answer itself tells of the message it answers.
fn quote_preview(ctx: &RoomContext, content: &Value) -> Option<ReplyPreview> {
    let quote = content.get(QUOTE).filter(|quote| quote.is_object())?;
    let kind = match text(quote, "msgtype") {
        Some("m.image") => Some(MediaKind::Image),
        Some("m.video") => Some(MediaKind::Video),
        Some("m.audio") => Some(MediaKind::Audio),
        Some("m.file") => Some(MediaKind::File),
        Some("m.sticker") => Some(MediaKind::Sticker),
        _ => None,
    };
    let body = text(quote, "body").unwrap_or_default();
    // Without a name of its own, the text of a file is its name.
    let captioned = text(quote, "filename").is_some_and(|name| name != body);
    let said = if kind.is_none() || captioned { short(body) } else { String::new() };
    let sender_name = only_mention(content).map(|user| ctx.name(user)).unwrap_or_default();
    Some(ReplyPreview { sender_name, text: said, kind, ..Default::default() })
}

/// The copy of a message that an answer to it carries through a bridge.
pub fn quote(original: &Value) -> Option<Value> {
    let content = original.get("content")?;
    // One that was edited is quoted as it reads now.
    let content = original
        .pointer("/unsigned/m.relations/m.replace/content/m.new_content")
        .filter(|new| new.get("body").is_some())
        .unwrap_or(content);
    let msgtype = match text(original, "type")? {
        "m.sticker" => "m.sticker",
        _ => text(content, "msgtype")?,
    };
    let body = text(content, "body")?;
    let body = strip_reply_fallback(body);
    let mut quote = serde_json::json!({"msgtype": msgtype, "body": body});
    if let Some(name) = content.get("filename") {
        quote["filename"] = name.clone();
    }
    if body.chars().count() > SENT_QUOTE {
        // The formatted text would say more than the plain one.
        quote["body"] = body.chars().take(SENT_QUOTE).collect::<String>().into();
    } else if let (Some(format), Some(formatted)) = (content.get("format"), content.get("formatted_body")) {
        quote["format"] = format.clone();
        quote["formatted_body"] = formatted.clone();
    }
    Some(quote)
}

/// Place of an event in the order of a Beeper server, which is the one its
/// programs compare: bridged messages have the time of the other network.
pub fn server_order(event: &Value) -> Option<i64> {
    event.pointer("/unsigned/com.beeper.hs.order").and_then(Value::as_i64)
}

/// The id a message had here before the server gave it one. Only the device
/// that sent it is told. What follows a `~` counts the times it was sent again.
fn token(event: &Value) -> Option<String> {
    let token = event.pointer("/unsigned/transaction_id").and_then(Value::as_str)?;
    Some(token.split('~').next().unwrap_or(token).to_string())
}

/// Whether an event is a message of its chat, as opposed to a change of one or
/// of the room.
pub fn makes_a_message(event: &Value) -> bool {
    let shown = matches!(
        text(event, "type"),
        Some(
            "m.room.message"
                | "m.room.encrypted"
                | "m.sticker"
                | "m.poll.start"
                | "org.matrix.msc3381.poll.start"
                | "m.call.invite"
        )
    );
    let edit = event.pointer("/content/m.relates_to/rel_type").and_then(Value::as_str) == Some("m.replace");
    shown && !edit && event.get("state_key").is_none()
}

/// Whether an event is something that somebody said, a change of it or a
/// reaction to something. Having deleted something is not, nor is a change of
/// the room.
pub fn is_said(event: &Value) -> bool {
    let said = matches!(
        text(event, "type"),
        Some(
            "m.room.message"
                | "m.room.encrypted"
                | "m.sticker"
                | "m.reaction"
                | "m.poll.start"
                | "org.matrix.msc3381.poll.start"
                | "m.poll.response"
                | "org.matrix.msc3381.poll.response"
                | "m.poll.end"
                | "org.matrix.msc3381.poll.end"
                | "m.location"
                | "m.beacon"
                | "org.matrix.msc3672.beacon"
                | "m.call.invite"
        )
    );
    said && event.get("state_key").is_none()
}

/// Whether a message makes its chat news again for Beeper's programs: one that
/// somebody else wrote.
pub fn counts(event: &Value, me: &str) -> bool {
    let content = event.get("content").unwrap_or(&Value::Null);
    let line = text(content, "msgtype") == Some("m.notice") && content.get("com.beeper.action_message").is_some();
    let hidden = content.get("com.beeper.exclude_from_timeline").and_then(Value::as_bool) == Some(true);
    let call = text(event, "type") == Some("m.call.invite");
    makes_a_message(event) && !call && !line && !hidden && text(event, "sender") != Some(me)
}

fn message(
    ctx: &RoomContext,
    event: &Value,
    id: &str,
    sender: &str,
    ts: Timestamp,
    content: Content,
    reply_to: Option<String>,
) -> Mapped {
    Mapped::Message {
        message: Box::new(Message {
            account: ctx.account.to_string(),
            chat: ctx.chat.to_string(),
            id: id.to_string(),
            sender: sender.to_string(),
            sender_name: ctx.name(sender),
            outgoing: sender == ctx.me,
            ts,
            content,
            reply_to,
            reactions: Vec::new(),
            status: Delivery::Sent,
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: server_order(event).unwrap_or(0),
            replaces: token(event).filter(|_| sender == ctx.me),
            ..Default::default()
        }),
        edit: None,
        again: None,
        fallback: None,
    }
}

/// Whether the sender chose to mention a user.
fn names_user(content: &Value, user: &str) -> bool {
    let named = content.pointer("/m.mentions/user_ids").and_then(Value::as_array);
    named.is_some_and(|users| users.iter().any(|named| named == user))
}

fn reply_target(relation: &Value) -> Option<String> {
    let replied = relation.pointer("/m.in_reply_to/event_id").and_then(Value::as_str);
    if text(relation, "rel_type") == Some("m.thread") {
        // Outside a thread view, a plain thread message answers the root.
        let fallback = relation.get("is_falling_back").and_then(Value::as_bool).unwrap_or(false);
        return replied.filter(|_| !fallback).or_else(|| text(relation, "event_id")).map(str::to_string);
    }
    replied.map(str::to_string)
}

/// Reads an `m.replace` event.
fn edit(ctx: &RoomContext, event: &Value) -> Option<Edit> {
    let content = event.get("content")?;
    let sender = text(event, "sender")?;
    let new = content.get("m.new_content")?;
    Some(Edit {
        id: text(event, "event_id").unwrap_or_default().to_string(),
        target: text(content.get("m.relates_to")?, "event_id")?.to_string(),
        sender: sender.to_string(),
        ts: event.get("origin_server_ts").and_then(Value::as_i64).unwrap_or(0),
        content: message_content(ctx, text(event, "type")?, sender, new, false)?,
        quiet: marked(content, "com.beeper.dont_render_edited"),
    })
}

fn report(target: &str, content: &Value, ts: Timestamp) -> Report {
    let mut report = Report {
        target: target.to_string(),
        token: text(content, "relates_to_txn_id").map(str::to_string),
        ..Default::default()
    };
    match text(content, "status") {
        Some("SUCCESS") => {
            // Without recipients it only says that the bridge passed it on.
            let reached = content.get("delivered_to_users").and_then(Value::as_array).into_iter().flatten();
            report.reached = reached.filter_map(Value::as_str).map(str::to_string).collect();
            report.status = (!report.reached.is_empty()).then_some(Delivery::Delivered);
            report.outcome = Some(Outcome::Accepted);
            // The other kinds of timer start when the message is read.
            let timer = content.get("disappearing_timer").filter(|timer| text(timer, "type") == Some("after_send"));
            let length = timer.and_then(|timer| timer.get("timer")).and_then(Value::as_i64).filter(|ms| *ms > 0);
            report.expires = length.and_then(|length| ts.checked_add(length));
        }
        Some(status @ ("FAIL_PERMANENT" | "FAIL_RETRIABLE")) => {
            report.status = Some(Delivery::Failed);
            report.outcome = Some(failure(status == "FAIL_RETRIABLE", content));
        }
        _ => {}
    }
    report
}

/// Why a bridge did not pass something on. `again`: it says that another try
/// may help, which does not mean that nothing has reached the other network.
fn failure(again: bool, content: &Value) -> Outcome {
    let words = ["message", "error"].iter().filter_map(|key| text(content, key)).find(|words| !words.trim().is_empty());
    let detail = words.map(str::to_string);
    let code = match (text(content, "reason").unwrap_or_default(), again) {
        ("m.event_too_old", _) => fail::EXPIRED,
        // The other network answered, and said no.
        ("m.foreign_network_error", _) => fail::BRIDGE_REFUSED,
        ("com.beeper.undecryptable_event", true) => fail::ENCRYPTION,
        ("m.bridge_unavailable", true) => fail::BRIDGE_DOWN,
        ("m.event_not_handled" | "", true) => return Outcome::Unnamed { detail },
        ("m.no_permission", false) => fail::NOT_ALLOWED,
        ("com.beeper.unsupported_event", false) => fail::KIND_NOT_ALLOWED,
        _ => fail::BRIDGE_REFUSED,
    };
    Outcome::Failed { code, detail }
}

fn message_content(ctx: &RoomContext, kind: &str, sender: &str, content: &Value, reply: bool) -> Option<Content> {
    let unsupported = |what: &str| Some(Content::Unsupported { description: what.to_string() });
    match kind {
        "m.room.message" => {}
        "m.sticker" => {
            let Ok(sticker) = serde_json::from_value::<StickerEventContent>(content.clone()) else {
                return unsupported("Sticker");
            };
            let mut media = Media { caption: None, ..empty_media(MediaKind::Sticker) };
            media.file_name = Some(sticker.body);
            media.mime = sticker.info.mimetype.unwrap_or_else(|| "image/webp".to_string());
            media.size = sticker.info.size.map(Into::into);
            media.width = pixels(sticker.info.width);
            media.height = pixels(sticker.info.height);
            return Some(Content::Media(media));
        }
        "m.poll.start" | "org.matrix.msc3381.poll.start" => {
            return poll(content).map(|body| Content::Text { body }).or_else(|| unsupported("Poll"));
        }
        "m.call.invite" => return unsupported("Call"),
        _ => return None,
    }

    let body = text(content, "body");
    let plain = |body: &str| {
        let body = if reply { strip_reply_fallback(body) } else { body };
        Some(Content::Text { body: body.to_string() })
    };
    let Ok(message) = serde_json::from_value::<MessageType>(content.clone()) else {
        return match body {
            Some(body) => plain(body),
            None => unsupported("Message"),
        };
    };
    match &message {
        MessageType::Text(_) | MessageType::Notice(_) | MessageType::ServerNotice(_) => plain(message.body()),
        MessageType::Emote(emote) => Some(Content::Text { body: format!("* {} {}", ctx.name(sender), emote.body) }),
        MessageType::Location(place) => Some(Content::Text { body: format!("📍 {}\n{}", place.body, place.geo_uri) }),
        MessageType::VerificationRequest(_) => unsupported("Verification request"),
        _ => match media(&message) {
            Some(media) => Some(Content::Media(media)),
            None => body.and_then(plain).or_else(|| unsupported("Message")),
        },
    }
}

fn empty_media(kind: MediaKind) -> Media {
    Media {
        kind,
        mime: String::new(),
        file_name: None,
        size: None,
        caption: None,
        duration_ms: None,
        width: None,
        height: None,
        waveform: Vec::new(),
        path: None,
        thumbnail: None,
        ..Default::default()
    }
}

fn pixels<T: Into<u64>>(value: Option<T>) -> Option<u32> {
    value.and_then(|v| u32::try_from(v.into()).ok()).filter(|v| *v > 0)
}

fn millis(value: Option<Duration>) -> Option<u64> {
    value.and_then(|d| u64::try_from(d.as_millis()).ok())
}

fn media(message: &MessageType) -> Option<Media> {
    let mut media = empty_media(MediaKind::File);
    let (file_name, caption) = match message {
        MessageType::Image(image) => {
            media.kind = MediaKind::Image;
            if let Some(info) = &image.info {
                media.mime = info.mimetype.clone().unwrap_or_default();
                media.size = info.size.map(Into::into);
                media.width = pixels(info.width);
                media.height = pixels(info.height);
            }
            (image.filename(), image.caption())
        }
        MessageType::Video(video) => {
            media.kind = MediaKind::Video;
            if let Some(info) = &video.info {
                media.mime = info.mimetype.clone().unwrap_or_default();
                media.size = info.size.map(Into::into);
                media.width = pixels(info.width);
                media.height = pixels(info.height);
                media.duration_ms = millis(info.duration);
            }
            (video.filename(), video.caption())
        }
        MessageType::Audio(audio) => {
            media.kind = if audio.voice.is_some() { MediaKind::Voice } else { MediaKind::Audio };
            if let Some(info) = &audio.info {
                media.mime = info.mimetype.clone().unwrap_or_default();
                media.size = info.size.map(Into::into);
                media.duration_ms = millis(info.duration);
            }
            if let Some(details) = &audio.audio {
                media.duration_ms = media.duration_ms.or(millis(Some(details.duration)));
                let samples: Vec<u64> = details.waveform.iter().map(|a| a.get().into()).collect();
                media.waveform = waveform_from_matrix(&samples);
            }
            (audio.filename(), audio.caption())
        }
        MessageType::File(file) => {
            if let Some(info) = &file.info {
                media.mime = info.mimetype.clone().unwrap_or_default();
                media.size = info.size.map(Into::into);
            }
            (file.filename(), file.caption())
        }
        _ => return None,
    };
    media.file_name = Some(file_name.to_string()).filter(|name| !name.is_empty());
    media.caption = caption.map(str::to_string).filter(|caption| !caption.is_empty());
    Some(media)
}

const WAVEFORM_SAMPLES: usize = 64;
/// Loudest value of a Matrix waveform (MSC3246).
const MATRIX_AMPLITUDE: u64 = 1024;

/// Matrix amplitudes (0–1024, any length) to at most 64 values of 0–100. Each
/// output keeps the peak of its slice so short sounds stay visible.
pub fn waveform_from_matrix(samples: &[u64]) -> Vec<u8> {
    let count = samples.len().min(WAVEFORM_SAMPLES);
    (0..count)
        .map(|i| {
            let slice = &samples[i * samples.len() / count..(i + 1) * samples.len() / count];
            let peak = slice.iter().copied().max().unwrap_or(0).min(MATRIX_AMPLITUDE);
            (peak * 100 / MATRIX_AMPLITUDE) as u8
        })
        .collect()
}

/// Where a message keeps its file and preview.
pub struct Sources {
    pub file: MediaSource,
    pub thumbnail: Option<MediaSource>,
}

pub fn sources(event: &Value) -> Option<Sources> {
    let content = event.get("content")?;
    if text(event, "type") == Some("m.sticker") {
        let sticker: StickerEventContent = serde_json::from_value(content.clone()).ok()?;
        return Some(Sources { file: sticker.source.into(), thumbnail: None });
    }
    let (file, thumbnail) = match serde_json::from_value::<MessageType>(content.clone()).ok()? {
        MessageType::Image(m) => (m.source, m.info.and_then(|i| i.thumbnail_source)),
        MessageType::Video(m) => (m.source, m.info.and_then(|i| i.thumbnail_source)),
        MessageType::Audio(m) => (m.source, None),
        MessageType::File(m) => (m.source, None),
        _ => return None,
    };
    Some(Sources { file, thumbnail })
}

/// Older clients quote the answered message in front of a reply.
fn strip_reply_fallback(body: &str) -> &str {
    if !body.starts_with("> <@") && !body.starts_with("> * <@") {
        return body;
    }
    let mut rest = body;
    while rest.starts_with('>') {
        rest = rest.split_once('\n').map_or("", |(_, rest)| rest);
    }
    rest.trim_start_matches('\n')
}

/// Who is quoted there, and the words.
fn quoted_fallback(body: &str) -> Option<(&str, String)> {
    let quoted = body.strip_prefix("> ")?;
    let (user, first) = quoted.strip_prefix("* ").unwrap_or(quoted).strip_prefix('<')?.split_once('>')?;
    let mut lines = first.lines();
    let mut said = vec![lines.next().unwrap_or_default().trim()];
    said.extend(lines.map_while(|line| line.strip_prefix('>')).map(str::trim));
    user.starts_with('@').then(|| (user, said.join("\n").trim().to_string()))
}

/// Text of a field in the shapes that extensible events have had.
fn extensible_text(value: &Value) -> Option<&str> {
    text(value, "org.matrix.msc1767.text")
        .or_else(|| text(value, "body"))
        .or_else(|| value.pointer("/m.text/0/body").and_then(Value::as_str))
}

fn poll(content: &Value) -> Option<String> {
    let poll = content.get("m.poll").or_else(|| content.get("org.matrix.msc3381.poll.start"))?;
    let mut lines = vec![format!("📊 {}", extensible_text(poll.get("question")?)?)];
    let answers = poll.get("answers").and_then(Value::as_array);
    lines.extend(answers.into_iter().flatten().filter_map(extensible_text).map(|answer| format!("• {answer}")));
    Some(lines.join("\n"))
}

fn state_notice(ctx: &RoomContext, event: &Value, kind: &str, sender: &str, content: &Value) -> Option<String> {
    // Bridges mark the changes they make while they set a room up.
    let hidden = content.get("com.beeper.exclude_from_timeline").and_then(Value::as_bool) == Some(true);
    if hidden || ctx.bot == Some(sender) {
        return None;
    }
    let who = ctx.name(sender);
    let null = Value::Null;
    match kind {
        "m.room.member" => {
            let target = text(event, "state_key")?;
            if ctx.bot == Some(target) {
                return None;
            }
            let previous =
                event.pointer("/unsigned/prev_content").or_else(|| event.get("prev_content")).unwrap_or(&null);
            membership_notice(ctx, &who, sender == target, target, content, previous)
        }
        "m.room.tombstone" => Some("This chat continues in another room".into()),
        _ if ctx.direct => None,
        "m.room.name" => Some(match text(content, "name").filter(|name| !name.is_empty()) {
            Some(name) => format!("{who} changed the group name to “{name}”"),
            None => format!("{who} removed the group name"),
        }),
        "m.room.topic" => Some(format!("{who} changed the group description")),
        "m.room.avatar" => Some(format!("{who} changed the group photo")),
        _ => None,
    }
}

fn membership_notice(
    ctx: &RoomContext,
    who: &str,
    own_change: bool,
    target: &str,
    content: &Value,
    previous: &Value,
) -> Option<String> {
    // The member list may not have the name of someone who has left.
    let target_name = text(content, "displayname")
        .or_else(|| text(previous, "displayname"))
        .map_or_else(|| ctx.name(target), str::to_string);
    let before = text(previous, "membership").unwrap_or("leave");
    match text(content, "membership")? {
        "join" if before == "join" => {
            let (old, new) = (text(previous, "displayname"), text(content, "displayname"));
            match (old, new) {
                (Some(old), Some(new)) if old != new && !ctx.direct => {
                    Some(format!("{old} changed their name to {new}"))
                }
                _ => None,
            }
        }
        "join" | "invite" if ctx.direct => None,
        "join" => Some(format!("{target_name} joined")),
        "invite" => Some(format!("{who} invited {target_name}")),
        "leave" => Some(match (own_change, before) {
            (true, "invite") => format!("{target_name} declined the invitation"),
            (true, _) => format!("{target_name} left"),
            (false, "ban") => format!("{who} unbanned {target_name}"),
            (false, "invite") => format!("{who} withdrew the invitation of {target_name}"),
            (false, _) => format!("{who} removed {target_name}"),
        }),
        "ban" => Some(format!("{who} banned {target_name}")),
        _ => None,
    }
}

/// A room's place in a bridged network, from its `m.bridge` state event.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bridge {
    pub network: Option<String>,
    pub bot: Option<String>,
    /// Whether the remote chat is one-to-one, when the bridge says so.
    pub direct: Option<bool>,
    /// What the bridge calls this kind of chat, when it says.
    pub kind: Option<String>,
    /// Address of the chat in its network.
    pub remote: Option<String>,
    /// The account has blocked the other side there.
    pub blocked: bool,
    /// Somebody unknown wrote, and the network waits for the account to accept.
    pub request: bool,
    /// The room is the one for talking to the bridge itself.
    pub service: bool,
    /// What the network takes, as far as the bridge says or it is known.
    pub features: Option<Arc<RoomFeatures>>,
    /// The room is where the account keeps notes for itself.
    pub notes: bool,
    /// The chat is the one the account has with itself in that network.
    pub own: bool,
    /// Seconds after which messages disappear.
    pub timer: Option<u32>,
}

impl Bridge {
    /// Whether the network has a request to write accepted by itself. Where it
    /// does not, an answer to it accepts.
    pub fn accepts_with_button(&self) -> bool {
        let requests = self.features.as_ref().and_then(|features| features.message_request.as_ref());
        requests.is_none_or(|requests| requests.accept_with_button >= 1)
    }
}

pub fn bridge(content: &Value) -> Option<Bridge> {
    let network = content.pointer("/protocol/id").and_then(Value::as_str).map(network::normalize)?;
    if network.is_empty() {
        return None;
    }
    let room_type = text(content, "com.beeper.room_type.v2").or_else(|| text(content, "com.beeper.room_type"));
    let room_type = room_type.filter(|kind| !kind.is_empty());
    let channel = content.get("channel").unwrap_or(&Value::Null);
    let remote = text(channel, "id").filter(|id| !id.is_empty());
    // The account there that the chat belongs to.
    let login = text(channel, "fi.mau.receiver").filter(|id| !id.is_empty());
    Some(Bridge {
        network: Some(network),
        bot: text(content, "bridgebot").map(str::to_string),
        direct: room_type.map(|kind| kind == "dm"),
        kind: room_type.map(str::to_string),
        remote: remote.map(str::to_string),
        own: remote.zip(login).is_some_and(|(remote, login)| is_user(remote, login)),
        blocked: marked(channel, "com.beeper.user_blocked"),
        request: marked(channel, "com.beeper.message_request"),
        service: marked(content, "com.beeper.is_bridge_bot_room"),
        ..Default::default()
    })
}

/// Whether the address of a chat is that of a user: some networks write the id
/// alone, others with their server after it or the kind of chat before it.
fn is_user(remote: &str, user: &str) -> bool {
    let id = remote.strip_prefix("user:").unwrap_or(remote);
    id == user || id.split_once('@').is_some_and(|(id, _)| id == user)
}

/// Server name of the bridges of a Beeper account.
const BRIDGES: &str = "beeper.local";

/// Whether a user of a Beeper account's rooms is the bot of a bridge: one of
/// Beeper's or of the user's own, or one that runs on a device. Anybody else in
/// a room can send what a bridge sends, so what a bridge says counts only when
/// it comes from one of these.
pub fn is_bridge_bot(user: &str) -> bool {
    let Some((name, server)) = user.strip_prefix('@').and_then(|user| user.split_once(':')) else { return false };
    match name.strip_suffix("bot") {
        Some("_bridge") => server.ends_with(&format!(".{BRIDGES}")) || server.ends_with(".localhost"),
        Some(bridge) => server == BRIDGES && is_bridge_name(bridge),
        None => false,
    }
}

/// Whether a user of a Beeper account's rooms is one that a bridge made for
/// somebody of another network, or the bot of the bridge itself. Nobody else
/// can have an id on those servers.
pub fn is_stand_in(user: &str) -> bool {
    let server = user.split_once(':').map_or("", |(_, server)| server);
    server == BRIDGES || server.ends_with(&format!(".{BRIDGES}")) || server.ends_with(".localhost")
}

fn is_bridge_name(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// The network that a bridge's bot, or somebody the bridge stands for, belongs
/// to by its user id. Only networks known by name: any other id says nothing.
pub fn network_of_user(user: &str) -> Option<String> {
    let (name, server) = user.strip_prefix('@')?.split_once(':')?;
    let bridge = if is_bridge_bot(user) { name.strip_suffix("bot")? } else { name.split_once('_')?.0 };
    if server != BRIDGES || !is_bridge_name(bridge) {
        return None;
    }
    let network = network::normalize(bridge);
    network::known(&network).map(|_| network)
}

/// What the other members tell of a room of a Beeper account whose bridge has
/// not described it yet.
pub fn bridge_of_members<'a>(others: impl Iterator<Item = &'a str> + Clone) -> Bridge {
    let bot = others.clone().find(|user| is_bridge_bot(user));
    let network = bot.into_iter().chain(others.clone()).find_map(network_of_user);
    // Alone with the user, the bot is the other side of the conversation.
    let alone = others.count() == 1;
    let bot = bot.filter(|_| network.is_some() && !alone).map(str::to_string);
    Bridge { bot, network, ..Default::default() }
}

/// Whether a chat is muted, and until when if that ends. `data` is Beeper's
/// `com.beeper.mute` of the room, and `rule` whether a push rule silences it.
pub fn mute(data: Option<&Value>, rule: bool, now: Timestamp) -> (bool, Option<Timestamp>) {
    match data.and_then(|content| content.get("muted_until")).and_then(Value::as_i64).unwrap_or(0) {
        ..0 => (true, None),
        // It says nothing, or the chat was unmuted where only this is known.
        0 => (rule, None),
        until if until > now => (true, Some(until)),
        // A rule cannot end, so the one written with this mute is still there.
        _ => (false, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names() -> HashMap<String, String> {
        [("@ana:x", "Ana"), ("@bob:x", "Bob"), ("@me:x", "Me")]
            .map(|(id, name)| (id.to_string(), name.to_string()))
            .into()
    }

    fn map_in(direct: bool, event: Value, undecryptable: bool) -> Mapped {
        map_with(Some("@bot:x"), direct, event, undecryptable)
    }

    fn map_with(bot: Option<&str>, direct: bool, event: Value, undecryptable: bool) -> Mapped {
        let names = names();
        let ctx = RoomContext { account: "matrix-1", chat: "!r:x", me: "@me:x", direct, bot, names: &names };
        map_event(&ctx, &event, undecryptable)
    }

    fn event(kind: &str, sender: &str, content: Value) -> Value {
        json!({"type": kind, "event_id": "$1", "sender": sender, "origin_server_ts": 1000, "content": content})
    }

    fn mapped(event: Value) -> Message {
        match map_in(false, event, false) {
            Mapped::Message { message, .. } => *message,
            other => panic!("not a message: {other:?}"),
        }
    }

    fn body(event: Value) -> String {
        match mapped(event).content {
            Content::Text { body } | Content::Notice { body } => body,
            other => panic!("no text: {other:?}"),
        }
    }

    fn media_of(content: Value) -> Media {
        match mapped(event("m.room.message", "@ana:x", content)).content {
            Content::Media(media) => media,
            other => panic!("not media: {other:?}"),
        }
    }

    #[test]
    fn plain_text() {
        let message = mapped(event("m.room.message", "@ana:x", json!({"msgtype": "m.text", "body": "hola"})));
        assert_eq!(message.id, "$1");
        assert_eq!(message.chat, "!r:x");
        assert_eq!(message.sender_name, "Ana");
        assert_eq!(message.ts, 1000);
        assert!(!message.outgoing);
        assert_eq!(message.content, Content::Text { body: "hola".into() });
        let own = mapped(event("m.room.message", "@me:x", json!({"msgtype": "m.text", "body": "x"})));
        assert!(own.outgoing);
        let stranger = mapped(event("m.room.message", "@zoe:x", json!({"msgtype": "m.text", "body": "x"})));
        assert_eq!(stranger.sender_name, "zoe");
    }

    #[test]
    fn emotes_and_unknown_message_types_keep_their_text() {
        assert_eq!(
            body(event("m.room.message", "@ana:x", json!({"msgtype": "m.emote", "body": "waves"}))),
            "* Ana waves"
        );
        assert_eq!(body(event("m.room.message", "@ana:x", json!({"msgtype": "org.new", "body": "hi"}))), "hi");
        // An image without its address is malformed, but its text is usable.
        assert_eq!(body(event("m.room.message", "@ana:x", json!({"msgtype": "m.image", "body": "pic"}))), "pic");
    }

    #[test]
    fn replies_lose_the_quoted_fallback() {
        let message = mapped(event(
            "m.room.message",
            "@ana:x",
            json!({
                "msgtype": "m.text",
                "body": "> <@bob:x> first\n> second\n\nanswer",
                "m.relates_to": {"m.in_reply_to": {"event_id": "$0"}},
            }),
        ));
        assert_eq!(message.reply_to.as_deref(), Some("$0"));
        assert_eq!(message.content, Content::Text { body: "answer".into() });
        assert_eq!(strip_reply_fallback("> my own quote\ntext"), "> my own quote\ntext");
    }

    #[test]
    fn thread_messages_answer_the_root_unless_they_reply() {
        let relation = json!({"rel_type": "m.thread", "event_id": "$root", "is_falling_back": true,
            "m.in_reply_to": {"event_id": "$last"}});
        assert_eq!(reply_target(&relation).as_deref(), Some("$root"));
        let relation = json!({"rel_type": "m.thread", "event_id": "$root", "m.in_reply_to": {"event_id": "$last"}});
        assert_eq!(reply_target(&relation).as_deref(), Some("$last"));
    }

    #[test]
    fn image_with_caption() {
        let media = media_of(json!({
            "msgtype": "m.image", "body": "look", "filename": "a.jpg", "url": "mxc://x/abc",
            "info": {"mimetype": "image/jpeg", "size": 10, "w": 640, "h": 480},
        }));
        assert_eq!(media.kind, MediaKind::Image);
        assert_eq!(media.caption.as_deref(), Some("look"));
        assert_eq!(media.file_name.as_deref(), Some("a.jpg"));
        assert_eq!((media.width, media.height, media.size), (Some(640), Some(480), Some(10)));
        assert_eq!(media.path, None);
    }

    #[test]
    fn voice_note() {
        let voice = json!({
            "msgtype": "m.audio", "body": "Voice message.ogg", "url": "mxc://x/abc",
            "info": {"mimetype": "audio/ogg", "duration": 3200},
            "org.matrix.msc1767.audio": {"duration": 3200, "waveform": [0, 512, 1024]},
            "org.matrix.msc3245.voice": {},
        });
        let media = media_of(voice.clone());
        assert_eq!(media.kind, MediaKind::Voice);
        assert_eq!(media.duration_ms, Some(3200));
        assert_eq!(media.waveform, vec![0, 50, 100]);
        assert_eq!(media.caption, None);

        let mut audio = voice;
        audio.as_object_mut().unwrap().remove("org.matrix.msc3245.voice");
        assert_eq!(media_of(audio).kind, MediaKind::Audio);
    }

    #[test]
    fn long_waveforms_keep_their_peaks() {
        let mut samples = vec![0; 1000];
        samples[999] = 5000;
        let waveform = waveform_from_matrix(&samples);
        assert_eq!(waveform.len(), 64);
        assert_eq!(waveform[63], 100);
        assert!(waveform[..63].iter().all(|v| *v == 0));
        assert!(waveform_from_matrix(&[]).is_empty());
    }

    #[test]
    fn sticker() {
        let content = json!({"body": "cat", "url": "mxc://x/s", "info": {"mimetype": "image/webp", "w": 5, "h": 6}});
        let sticker = event("m.sticker", "@ana:x", content);
        assert!(sources(&sticker).is_some());
        let Content::Media(media) = mapped(sticker).content else { panic!() };
        assert_eq!(media.kind, MediaKind::Sticker);
        assert_eq!(media.mime, "image/webp");
    }

    fn edit_event(target: &str) -> Value {
        json!({
            "type": "m.room.message", "event_id": "$e", "sender": "@ana:x", "origin_server_ts": 2000,
            "content": {
                "msgtype": "m.text", "body": "* new",
                "m.new_content": {"msgtype": "m.text", "body": "new"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": target},
            },
        })
    }

    #[test]
    fn edits() {
        let expected = Edit {
            id: "$e".into(),
            target: "$1".into(),
            sender: "@ana:x".into(),
            ts: 2000,
            content: Content::Text { body: "new".into() },
            quiet: false,
        };
        assert_eq!(map_in(false, edit_event("$1"), false), Mapped::Edit(expected.clone()));
        let mut quiet = edit_event("$1");
        quiet["content"]["com.beeper.dont_render_edited"] = json!(true);
        assert_eq!(map_in(false, quiet, false), Mapped::Edit(Edit { quiet: true, ..expected.clone() }));

        let mut original = event("m.room.message", "@ana:x", json!({"msgtype": "m.text", "body": "old"}));
        original["unsigned"] = json!({"m.relations": {"m.replace": edit_event("$1")}});
        let Mapped::Message { edit, .. } = map_in(false, original.clone(), false) else { panic!() };
        assert_eq!(edit, Some(expected));

        // Nobody else may change a message.
        original["sender"] = json!("@bob:x");
        let Mapped::Message { edit, .. } = map_in(false, original, false) else { panic!() };
        assert_eq!(edit, None);
    }

    #[test]
    fn redactions_in_both_shapes() {
        let expected = Mapped::Redaction { target: "$0".into(), own: None, hidden: false };
        let mut old = event("m.room.redaction", "@ana:x", json!({}));
        old["redacts"] = json!("$0");
        assert_eq!(map_in(false, old, false), expected);
        assert_eq!(map_in(false, event("m.room.redaction", "@ana:x", json!({"redacts": "$0"})), false), expected);
        // One of the account can be told apart when its bridge fails with it.
        let own = Mapped::Redaction { target: "$0".into(), own: Some("$1".into()), hidden: false };
        assert_eq!(map_in(false, event("m.room.redaction", "@me:x", json!({"redacts": "$0"})), false), own);
        // Nothing is to be left of some.
        let flagged = event("m.room.redaction", "@ana:x", json!({"redacts": "$0", NO_PLACEHOLDER: true}));
        let expected = Mapped::Redaction { target: "$0".into(), own: None, hidden: true };
        assert_eq!(map_in(false, flagged, false), expected);
    }

    fn reply_of(content: Value) -> (Option<ReplyPreview>, Option<ReplyPreview>) {
        let mut content = content;
        content["msgtype"] = json!("m.text");
        content["m.relates_to"] = json!({"m.in_reply_to": {"event_id": "$0"}});
        match map_in(false, event("m.room.message", "@ana:x", content), false) {
            Mapped::Message { message, fallback, .. } => (message.reply, fallback),
            other => panic!("not a message: {other:?}"),
        }
    }

    #[test]
    fn the_quote_of_the_bridge_is_the_preview() {
        let said = json!({"body": "yes", "m.mentions": {"user_ids": ["@bob:x"]},
            QUOTE: {"msgtype": "m.text", "body": "Pizza?"}});
        let expected = ReplyPreview { sender_name: "Bob".into(), text: "Pizza?".into(), ..Default::default() };
        assert_eq!(reply_of(said), (Some(expected), None));
        let photo = |body: &str| {
            reply_of(json!({"body": "nice", QUOTE: {"msgtype": "m.image", "body": body, "filename": "1.jpg"}})).0
        };
        let expected = ReplyPreview { kind: Some(MediaKind::Image), ..Default::default() };
        assert_eq!(photo("1.jpg"), Some(expected.clone()));
        assert_eq!(photo("Us"), Some(ReplyPreview { text: "Us".into(), ..expected }));
        // One without an end is not taken whole.
        let long = reply_of(json!({"body": "yes", QUOTE: {"msgtype": "m.text", "body": "ñ".repeat(9000)}})).0;
        assert_eq!(long.unwrap().text, "ñ".repeat(200));
    }

    #[test]
    fn the_old_fallback_is_the_preview() {
        let (quote, fallback) = reply_of(json!({"body": "> <@bob:x> Pizza?\n> Or pasta?\n\nyes"}));
        assert_eq!(quote, None);
        let text = "Pizza?\nOr pasta?".into();
        let expected = ReplyPreview { sender_name: "Bob".into(), text, ..Default::default() };
        assert_eq!(fallback, Some(expected));
        // Somebody may just write like that.
        assert_eq!(reply_of(json!({"body": "> something\n\nyes"})), (None, None));
    }

    #[test]
    fn an_outgoing_reply_carries_the_quote() {
        let text = |body: &str| {
            event("m.room.message", "@ana:x", json!({"msgtype": "m.text", "body": body,
                "format": "org.matrix.custom.html", "formatted_body": "<b>x</b>"}))
        };
        let expected = json!({"msgtype": "m.text", "body": "Pizza?", "format": "org.matrix.custom.html",
            "formatted_body": "<b>x</b>"});
        assert_eq!(quote(&text("Pizza?")), Some(expected));
        // What is too long is cut, and then the other form would say more.
        assert_eq!(quote(&text(&"ñ".repeat(900))), Some(json!({"msgtype": "m.text", "body": "ñ".repeat(500)})));
        assert_eq!(quote(&event("m.room.redacted", "@ana:x", json!({}))), None);
    }

    #[test]
    fn redacted_events() {
        let mut redacted = event("m.room.message", "@ana:x", json!({}));
        redacted["unsigned"] = json!({"redacted_because": {}});
        assert_eq!(mapped(redacted.clone()).content, Content::Deleted);
        redacted["type"] = json!("m.reaction");
        assert_eq!(map_in(false, redacted, false), Mapped::Ignored);
    }

    #[test]
    fn reactions() {
        let content = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$0", "key": "👍"}});
        assert_eq!(
            map_in(false, event("m.reaction", "@ana:x", content), false),
            Mapped::Reaction(ReactionRow {
                id: "$1".into(),
                target: "$0".into(),
                sender: "@ana:x".into(),
                key: "👍".into()
            })
        );
    }

    #[test]
    fn undecryptable_events() {
        let content = json!({"algorithm": "m.megolm.v1.aes-sha2", "session_id": "s"});
        let Mapped::Message { message, .. } = map_in(false, event("m.room.encrypted", "@ana:x", content), true) else {
            panic!()
        };
        assert!(matches!(message.content, Content::Unsupported { .. }));
        let content = json!({"m.relates_to": {"rel_type": "m.replace", "event_id": "$0"}});
        assert_eq!(map_in(false, event("m.room.encrypted", "@ana:x", content), true), Mapped::Ignored);
    }

    fn status_from(bot: Option<&str>, sender: &str, mut content: Value) -> Mapped {
        content["m.relates_to"] = json!({"rel_type": "m.reference", "event_id": "$0"});
        map_with(bot, false, event("com.beeper.message_send_status", sender, content), false)
    }

    fn bridge_says(content: Value) -> Report {
        match status_from(Some("@bot:x"), "@bot:x", content) {
            Mapped::Status(report) => report,
            other => panic!("no report: {other:?}"),
        }
    }

    fn why(status: &str, reason: &str) -> &'static str {
        match bridge_says(json!({"status": status, "reason": reason})).outcome {
            Some(Outcome::Failed { code, .. }) => code,
            other => panic!("no reason: {other:?}"),
        }
    }

    #[test]
    fn bridge_delivery_reports() {
        let report = bridge_says(json!({"status": "SUCCESS", "delivered_to_users": ["@ana:x"]}));
        assert_eq!((report.target.as_str(), report.status), ("$0", Some(Delivery::Delivered)));
        let report = bridge_says(json!({"status": "PENDING", "relates_to_txn_id": "local-1"}));
        assert_eq!((report.token.as_deref(), report.status, report.outcome), (Some("local-1"), None, None));
        let refused = json!({"status": "FAIL_PERMANENT", "message": " ", "error": "no such chat", "reason": "x"});
        let detail = Some("no such chat".to_string());
        let report = bridge_says(refused);
        assert_eq!(report.outcome, Some(Outcome::Failed { code: fail::BRIDGE_REFUSED, detail }));
        assert_eq!(report.status, Some(Delivery::Failed));
    }

    #[test]
    fn success_without_receivers_is_accepted() {
        for users in [json!(null), json!([])] {
            let report = bridge_says(json!({"status": "SUCCESS", "delivered_to_users": users}));
            assert_eq!((report.status, report.outcome), (None, Some(Outcome::Accepted)));
        }
        let timer = |kind: &str| json!({"status": "SUCCESS", "disappearing_timer": {"type": kind, "timer": 5000}});
        let sent = event("x", "x", json!({}))["origin_server_ts"].as_i64().unwrap();
        assert_eq!(bridge_says(timer("after_send")).expires, Some(sent + 5000));
        assert_eq!(bridge_says(timer("after_read")).expires, None);
        let endless = json!({"status": "SUCCESS", "disappearing_timer": {"type": "after_send", "timer": i64::MAX}});
        assert_eq!(bridge_says(endless).expires, None);
    }

    #[test]
    fn an_unavailable_bridge_is_bridge_down() {
        assert_eq!(why("FAIL_RETRIABLE", "m.bridge_unavailable"), fail::BRIDGE_DOWN);
        assert_eq!(why("FAIL_RETRIABLE", "com.beeper.undecryptable_event"), fail::ENCRYPTION);
        // Which it is depends on the network, that only the session knows.
        for content in [
            json!({"status": "FAIL_RETRIABLE", "reason": "m.event_not_handled", "message": "oops"}),
            json!({"status": "FAIL_RETRIABLE", "message": "oops"}),
        ] {
            assert_eq!(bridge_says(content).outcome, Some(Outcome::Unnamed { detail: Some("oops".into()) }));
        }
    }

    #[test]
    fn an_answer_of_the_other_network_is_final() {
        for status in ["FAIL_RETRIABLE", "FAIL_PERMANENT"] {
            assert_eq!(why(status, "m.foreign_network_error"), fail::BRIDGE_REFUSED);
            assert_eq!(why(status, "m.event_too_old"), fail::EXPIRED);
            assert_eq!(why(status, "org.example.other"), fail::BRIDGE_REFUSED);
        }
    }

    #[test]
    fn no_permission_is_not_allowed() {
        assert_eq!(why("FAIL_PERMANENT", "m.no_permission"), fail::NOT_ALLOWED);
        assert_eq!(why("FAIL_PERMANENT", "com.beeper.unsupported_event"), fail::KIND_NOT_ALLOWED);
        assert_eq!(why("FAIL_RETRIABLE", "m.no_permission"), fail::BRIDGE_REFUSED);
    }

    #[test]
    fn a_status_from_a_member_is_ignored() {
        // Only the bridge of the room is believed, and a room without one has none.
        for (bot, sender) in [(Some("@bot:x"), "@ana:x"), (Some("@bot:x"), "@me:x"), (None, "@bot:x")] {
            for content in [json!({"status": "FAIL_PERMANENT"}), json!({"status": "SUCCESS"})] {
                assert_eq!(status_from(bot, sender, content), Mapped::Ignored);
            }
        }
    }

    #[test]
    fn the_echo_of_a_retry_replaces_the_local_id() {
        let echo = |sender: &str, token: &str| {
            let mut event = event("m.room.message", sender, json!({"msgtype": "m.text", "body": "hi",
                "com.beeper.message_send_retry": {"original_event_id": "$0", "retry_count": 1}}));
            event["unsigned"] = json!({"transaction_id": token});
            match map_in(false, event, false) {
                Mapped::Message { message, again, .. } => (message.replaces, again),
                other => panic!("not a message: {other:?}"),
            }
        };
        let original = Some("$0".to_string());
        assert_eq!(echo("@me:x", "local-7"), (Some("local-7".into()), original.clone()));
        assert_eq!(echo("@me:x", "local-7~2"), (Some("local-7".into()), original));
        // Nobody else can take a message of the account away.
        assert_eq!(echo("@ana:x", "local-7~2"), (None, None));
    }

    #[test]
    fn places_are_read_whole() {
        let mut event = event("m.room.message", "@ana:x", json!({"msgtype": "m.text", "body": "hi"}));
        assert_eq!((server_order(&event), mapped(event.clone()).order), (None, 0));
        // More than a number with a fraction can hold.
        event["unsigned"] = json!({"com.beeper.hs.order": 9_007_199_254_740_993i64});
        assert_eq!(server_order(&event), Some(9_007_199_254_740_993));
        assert_eq!(mapped(event).order, 9_007_199_254_740_993);
    }

    #[test]
    fn only_messages_of_others_count() {
        let of = |kind: &str, sender: &str, content: Value| {
            let event = event(kind, sender, content);
            (makes_a_message(&event), counts(&event, "@me:x"))
        };
        let text = json!({"msgtype": "m.text", "body": "hi"});
        assert_eq!(of("m.room.message", "@ana:x", text.clone()), (true, true));
        assert_eq!(of("m.room.message", "@me:x", text), (true, false));
        assert_eq!(of("m.room.encrypted", "@ana:x", json!({})), (true, true));
        assert_eq!(of("m.sticker", "@ana:x", json!({})), (true, true));
        assert_eq!(of("m.poll.start", "@ana:x", json!({})), (true, true));
        let line = json!({"msgtype": "m.notice", "body": "x", "com.beeper.action_message": {"type": "call"}});
        assert_eq!(of("m.room.message", "@ana:x", line), (true, false));
        let hidden = json!({"msgtype": "m.text", "body": "x", "com.beeper.exclude_from_timeline": true});
        assert_eq!(of("m.room.message", "@ana:x", hidden), (true, false));
        for kind in ["m.reaction", "com.beeper.message_send_status", "m.room.redaction"] {
            assert_eq!(of(kind, "@ana:x", json!({})), (false, false), "{kind}");
        }
        assert!(!makes_a_message(&edit_event("$1")));
        let mut name = event("m.room.name", "@ana:x", json!({"name": "Trip"}));
        name["state_key"] = json!("");
        assert!(!makes_a_message(&name));
    }

    fn member(sender: &str, target: &str, content: Value, previous: Value) -> Value {
        let mut event = event("m.room.member", sender, content);
        event["state_key"] = json!(target);
        event["unsigned"] = json!({"prev_content": previous});
        event
    }

    #[test]
    fn membership_notices() {
        let join = json!({"membership": "join", "displayname": "Ana"});
        let leave = json!({"membership": "leave"});
        assert_eq!(body(member("@ana:x", "@ana:x", join.clone(), json!({}))), "Ana joined");
        assert_eq!(body(member("@ana:x", "@ana:x", leave.clone(), join.clone())), "Ana left");
        assert_eq!(body(member("@bob:x", "@ana:x", leave.clone(), join.clone())), "Bob removed Ana");
        assert_eq!(body(member("@bob:x", "@ana:x", json!({"membership": "invite"}), leave.clone())), "Bob invited Ana");
        let renamed = json!({"membership": "join", "displayname": "Anita"});
        assert_eq!(body(member("@ana:x", "@ana:x", renamed, join.clone())), "Ana changed their name to Anita");
        // A new avatar is not worth a line.
        let ignored = [
            map_in(false, member("@ana:x", "@ana:x", join.clone(), join.clone()), false),
            map_in(false, member("@bot:x", "@bot:x", join.clone(), json!({})), false),
            map_in(true, member("@ana:x", "@ana:x", join, json!({})), false),
        ];
        assert!(ignored.iter().all(|m| *m == Mapped::Ignored));
        let mut name = event("m.room.name", "@ana:x", json!({"name": "Trip"}));
        name["state_key"] = json!("");
        assert_eq!(body(name), "Ana changed the group name to “Trip”");
    }

    #[test]
    fn polls_become_text() {
        let content = json!({"org.matrix.msc3381.poll.start": {
            "question": {"org.matrix.msc1767.text": "When?"},
            "answers": [{"id": "1", "org.matrix.msc1767.text": "Now"}, {"id": "2", "org.matrix.msc1767.text": "Later"}],
        }});
        assert_eq!(body(event("org.matrix.msc3381.poll.start", "@ana:x", content)), "📊 When?\n• Now\n• Later");
    }

    #[test]
    fn malformed_and_unknown_events_are_ignored() {
        assert_eq!(map_in(false, json!({}), false), Mapped::Ignored);
        assert_eq!(map_in(false, json!([1]), false), Mapped::Ignored);
        assert_eq!(map_in(false, event("org.custom", "@ana:x", json!({"body": "x"})), false), Mapped::Ignored);
        assert_eq!(map_in(false, event("m.reaction", "@ana:x", json!({})), false), Mapped::Ignored);
    }

    #[test]
    fn beeper_room_data() {
        let mute = |data: Option<i64>, rule| {
            let data = data.map(|until| json!({"muted_until": until}));
            mute(data.as_ref(), rule, 100)
        };
        assert_eq!(mute(Some(-1), false), (true, None));
        assert_eq!(mute(Some(101), false), (true, Some(101)));
        assert_eq!(mute(Some(0), false), (false, None));
        assert_eq!(mute(None, false), (false, None));
        // Either place is enough, but the end of a mute is known only in one.
        assert_eq!(mute(None, true), (true, None));
        assert_eq!(mute(Some(0), true), (true, None));
        assert_eq!(mute(Some(101), true), (true, Some(101)));
        assert_eq!(mute(Some(99), true), (false, None));
        let hidden = json!({"membership": "join", "com.beeper.exclude_from_timeline": true});
        assert_eq!(map_in(false, member("@ana:x", "@ana:x", hidden, json!({})), false), Mapped::Ignored);
    }

    #[test]
    fn bridge_info() {
        let content = json!({"bridgebot": "@bot:x", "protocol": {"id": "whatsapp"}, "com.beeper.room_type": "dm"});
        let expected = Bridge {
            network: Some("whatsapp".into()),
            bot: Some("@bot:x".into()),
            direct: Some(true),
            kind: Some("dm".into()),
            ..Default::default()
        };
        assert_eq!(bridge(&content), Some(expected));
        assert_eq!(bridge(&json!({"protocol": {"id": "telegram"}})).unwrap().direct, None);
        // A group of direct messages carries both types; the newer one is exact.
        let content = json!({"protocol": {"id": "instagramgo"}, "com.beeper.room_type": "dm",
            "com.beeper.room_type.v2": "group_dm"});
        let group = bridge(&content).unwrap();
        assert_eq!((group.network.as_deref(), group.direct), (Some("instagram"), Some(false)));
        assert_eq!(bridge(&json!({})), None);
        assert_eq!(bridge(&json!({"protocol": {"id": " "}})), None);
        // One that has no name here keeps its own.
        let other = bridge(&json!({"protocol": {"id": "sh-Carrier-Pigeon"}})).unwrap();
        assert_eq!(other.network.as_deref(), Some("carrier-pigeon"));
    }

    #[test]
    fn the_bridge_gives_the_remote_address() {
        let content = |channel: Value| bridge(&json!({"protocol": {"id": "whatsapp"}, "channel": channel})).unwrap();
        let plain = content(json!({"id": "5215500000000@s.whatsapp.net", "displayname": "Ana"}));
        assert_eq!(plain.remote.as_deref(), Some("5215500000000@s.whatsapp.net"));
        assert!(!plain.blocked && !plain.request && !plain.service);
        assert_eq!(content(json!({"id": ""})).remote, None);
        let marked = content(json!({"com.beeper.user_blocked": true, "com.beeper.message_request": true}));
        assert!(marked.blocked && marked.request);
    }

    #[test]
    fn the_chat_with_oneself_there_is_known() {
        let own = |id: &str, login: &str| {
            let channel = json!({"id": id, "fi.mau.receiver": login});
            bridge(&json!({"protocol": {"id": "whatsapp"}, "channel": channel})).unwrap().own
        };
        assert!(own("5215500000000@s.whatsapp.net", "5215500000000"));
        assert!(own("user:1000", "1000") && own("0a-1b", "0a-1b"));
        assert!(!own("5215500000001@s.whatsapp.net", "5215500000000"));
        assert!(!own("5215500000000-1500000000@g.us", "5215500000000"));
        assert!(!own("channel:1000", "1000") && !own("", "") && !own("1000", ""));
    }

    #[test]
    fn bots_of_bridges_are_told_from_everybody_else() {
        let long = "a".repeat(32);
        for bot in [
            "@whatsappbot:beeper.local",
            "@discordgobot:beeper.local",
            "@sh-whatsapp2bot:beeper.local",
            &format!("@{long}bot:beeper.local"),
            "@_bridgebot:local-whatsapp.localhost",
            "@_bridgebot:ba_x.local-signal.localhost",
            "@_bridgebot:device.beeper.local",
        ] {
            assert!(is_bridge_bot(bot), "{bot}");
        }
        for other in [
            "@whatsapp_5215500000000:beeper.local",
            "@whatsapp_robot:beeper.local",
            "@whatsappbot:beeper.com",
            "@whatsappbot:beeper.local.example.org",
            "@whatsappbot:example.beeper.local",
            "@WhatsAppbot:beeper.local",
            "@bot:beeper.local",
            &format!("@a{long}bot:beeper.local"),
            "@_bridgebot:beeper.local",
            "@_bridgebot:localhost",
            "@_bridgebot:localhost.example.org",
            "@_bridgebot:notbeeper.local",
            "@bridgebot:local-whatsapp.localhost",
            "whatsappbot:beeper.local",
            "@whatsappbot",
            "",
        ] {
            assert!(!is_bridge_bot(other), "{other}");
        }
    }

    #[test]
    fn members_tell_the_network_until_the_bridge_does() {
        let of = |users: &[&str]| bridge_of_members(users.iter().copied());
        let network = |users: &[&str]| of(users).network;
        assert_eq!(network(&["@whatsappbot:beeper.local"]).as_deref(), Some("whatsapp"));
        assert_eq!(network(&["@telegram_123456:beeper.local"]).as_deref(), Some("telegram"));
        assert_eq!(network(&["@whatsapp_lid-5215500000000:beeper.local"]).as_deref(), Some("whatsapp"));
        assert_eq!(network(&["@discordgo_33745_a=20b:beeper.local"]).as_deref(), Some("discord"));
        assert_eq!(network(&["@sh-signalbot:beeper.local"]).as_deref(), Some("signal"));
        // Other servers, other people, and bridges without a name here.
        for user in [
            "@whatsappbot:beeper.com",
            "@telegram_123456:example.org",
            "@ana:beeper.com",
            "@telegram:beeper.local",
            "@carrierpigeonbot:beeper.local",
            "@carrierpigeon_1:beeper.local",
            "@_whatsapp_1:beeper.local",
            "@_bridgebot:local-whatsapp.localhost",
        ] {
            assert_eq!(of(&[user]), Bridge::default(), "{user}");
        }
        assert_eq!(of(&[]), Bridge::default());

        // The bot is left out of a chat with somebody, not of its own.
        let bot = Some("@signalbot:beeper.local".to_string());
        assert_eq!(of(&["@signal_a1:beeper.local", "@signalbot:beeper.local"]).bot, bot);
        assert_eq!(of(&["@signalbot:beeper.local"]).bot, None);
        assert_eq!(of(&["@carrierpigeon_1:beeper.local", "@carrierpigeonbot:beeper.local"]).bot, None);
    }

    #[test]
    fn mentions_of_the_user() {
        let mention = |sender: &str, mentions: Value| {
            let content = json!({"msgtype": "m.text", "body": "hi", "m.mentions": mentions});
            mapped(event("m.room.message", sender, content)).mention
        };
        assert!(mention("@ana:x", json!({"user_ids": ["@bob:x", "@me:x"]})));
        assert!(!mention("@ana:x", json!({"user_ids": ["@bob:x"]})));
        assert!(!mention("@ana:x", json!({"room": true})));
        assert!(!mention("@ana:x", json!("@me:x")));
        assert!(!mention("@me:x", json!({"user_ids": ["@me:x"]})));
    }
}
