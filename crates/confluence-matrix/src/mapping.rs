//! Pure conversion of Matrix events into the protocol-neutral model.
//!
//! Works on the event JSON: bridges and older clients send fields that a
//! strict parser rejects, and one odd event must not hide a conversation. Only
//! message contents go through the typed SDK structures.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use matrix_sdk::ruma::OwnedMxcUri;
use serde_json::{Value, json};
use confluence_core::model::{
    Content, Delivery, LinkPreview, Media, MediaKind, Message, ReplyPreview, ServiceLine, TextEntity, Timestamp, fail,
};
use confluence_core::network;

use crate::caps::{RoomFeatures, TIMER};
use crate::links::{Edit, ReactionRow};
use crate::{calls, format, say};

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
    /// The chat is one of another network.
    pub bridged: bool,
    pub names: &'a HashMap<String, String>,
}

impl RoomContext<'_> {
    pub fn name(&self, user: &str) -> String {
        self.names.get(user).cloned().unwrap_or_else(|| localpart(user).to_string())
    }

    /// What a mention of somebody reads as. Whoever a bridge stands for keeps
    /// the name that the bridge wrote.
    fn mention(&self, user: &str) -> Option<String> {
        self.names.get(user).filter(|_| !is_stand_in(user)).cloned()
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
        /// Milliseconds after which it disappears once it was read.
        timer: Option<i64>,
        /// The call that it is the entry of.
        ring: Option<Box<calls::Ring>>,
    },
    /// An event that says more than one thing.
    Several(Vec<Mapped>),
    /// What became of a call.
    Call(calls::Step),
    /// A file that could be opened once was.
    Viewed(String),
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
    /// Milliseconds after which it does once it was read.
    pub timer: Option<i64>,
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

/// The id of the event that a message comes from: one with several lines
/// gives more than one message.
pub fn event_of(message: &str) -> &str {
    message.split_once('#').map_or(message, |(event, _)| event)
}

/// Who sent a message, without the name it was sent under.
pub fn author(sender: &str) -> &str {
    let server = sender.find(':').unwrap_or(sender.len());
    sender[server..].find('#').map_or(sender, |end| &sender[..server + end])
}

pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Users whose display names the conversion of this event will look up.
pub fn mentioned_users(event: &Value) -> impl Iterator<Item = &str> {
    let member = (text(event, "type") == Some("m.room.member")).then(|| text(event, "state_key")).flatten();
    let content = event.get("content").unwrap_or(&Value::Null);
    let answered = only_mention(content).filter(|_| content.get(QUOTE).is_some());
    let quoted = text(content, "body").and_then(quoted_fallback).map(|(user, _)| user);
    let named = content.pointer("/m.mentions/user_ids").and_then(Value::as_array).into_iter().flatten();
    let named = named.filter_map(Value::as_str).take(MENTIONS);
    // Those a change of the rules of a room is about.
    let levels = (text(event, "type") == Some("m.room.power_levels")).then(|| content.get("users")).flatten();
    let levels = levels.and_then(Value::as_object).into_iter().flatten().map(|(user, _)| user.as_str());
    let people = text(event, "sender").into_iter().chain(text(content, SET_BY)).chain(member);
    people.chain(answered).chain(quoted).chain(named).chain(levels)
}

/// People of one message whose names are looked up.
const MENTIONS: usize = 50;

/// `locked` is what to say of an event whose key is missing.
pub fn map_event(ctx: &RoomContext, event: &Value, locked: Option<&str>) -> Mapped {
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
        let line = |(place, line): (usize, ServiceLine)| {
            // Each is a message of its own, and the first one is the event.
            let id = if place == 0 { id.to_string() } else { format!("{id}#{place}") };
            let actor = line.actor.clone().unwrap_or_default();
            message(ctx, event, &id, &actor, ts, Content::Service(line), None)
        };
        let lines = lines(ctx, event, kind, sender, content);
        let mut lines: Vec<Mapped> = lines.into_iter().enumerate().map(line).collect();
        return match lines.len() {
            0 => Mapped::Ignored,
            1 => lines.remove(0),
            _ => Mapped::Several(lines),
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
    if locked.is_some() || kind == "m.room.encrypted" {
        // Relations stay readable: an encrypted edit is not a message.
        if text(relation, "rel_type") == Some("m.replace") {
            return Mapped::Ignored;
        }
        let content = Content::Unsupported { description: locked.unwrap_or(say::KEY_AWAITED).into() };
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
            if let Some(step) = calls::step(ctx, kind, sender, content, ts) {
                return Mapped::Call(step);
            }
            if let Some(target) = relation_target.filter(|_| ctx.bridged && is_spent(content)) {
                return Mapped::Viewed(target.to_string());
            }
            let reply_to = reply_target(relation);
            let Some(said) = message_content(ctx, kind, sender, content, reply_to.is_some()) else {
                return Mapped::Ignored;
            };
            let Mapped::Message { mut message, .. } = message(ctx, event, id, sender, ts, said.content, reply_to) else {
                return Mapped::Ignored;
            };
            message.entities = said.entities;
            message.preview = link_preview(content);
            let line = matches!(message.content, Content::Service(_));
            let nudged = marked(content, "com.beeper.nudge") && !ctx.direct;
            message.mention = !line && !message.outgoing && (nudged || names_user(content, ctx.me));
            let profile = content.get(PROFILE).unwrap_or(&null);
            if let Some(name) = filled(profile, "displayname") {
                message.sender_name = name.to_string();
            }
            if let Some(name) = filled(profile, "id") {
                // Its picture is another one, and it is not told together with
                // what came under another name.
                message.sender = format!("{sender}#{name}");
            }
            let (after_sending, timer) = lifetime(content.get("com.beeper.disappearing_timer"));
            message.expires = after_sending.and_then(|length| ts.checked_add(length));
            let ring = calls::ring(ctx, kind, id, sender, content, ts).map(Box::new);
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
            Mapped::Message { message, edit, again, fallback, timer, ring }
        }
    }
}

/// Whether an event says that a file cannot be opened again.
fn is_spent(content: &Value) -> bool {
    let inner = || content.as_object()?.values().find_map(|value| value.get("remaining_count"));
    content.get("remaining_count").or_else(inner).and_then(Value::as_u64) == Some(0)
}

/// Of a message that disappears: how long after it was sent, and how long
/// after it was read.
fn lifetime(timer: Option<&Value>) -> (Option<i64>, Option<i64>) {
    let length = timer.and_then(|timer| timer.get("timer")).and_then(Value::as_i64).filter(|ms| *ms > 0);
    match timer.and_then(|timer| text(timer, "type")) {
        Some("after_send") => (length, None),
        Some("after_read" | "after_read_by_recipient") => (None, length),
        _ => (None, None),
    }
}

/// Mark on a redaction after which nothing is shown in place of the message.
pub const NO_PLACEHOLDER: &str = "com.beeper.dont_render_redacted_placeholder";
/// Copy of the answered message that a bridge or a program of Beeper puts in
/// an answer.
pub const QUOTE: &str = "com.beeper.quote";
/// Name and picture of a message, when it was not sent under the usual ones.
const PROFILE: &str = "com.beeper.per_message_profile";
/// What a bridge found out about the addresses in a text. Beside it, the name
/// that other programs have for the same.
pub const PREVIEWS: &str = "com.beeper.linkpreviews";
const PLAIN_PREVIEWS: &str = "m.url_previews";
/// Mark of a line that a bridge writes about what happened in a chat.
const ACTION: &str = "com.beeper.action_message";
/// What a bridge puts in place of a file that it has not fetched yet.
pub const UNRESOLVED: &str = "com.beeper.unresolved_media";
/// Who changed something that the bot of a bridge had to write.
const SET_BY: &str = "fi.mau.bridge.set_by";
/// Mark of what is not for being shown.
const HIDDEN: &str = "com.beeper.exclude_from_timeline";
/// The level from which somebody is an administrator of a room.
const ADMIN_LEVEL: i64 = 50;

/// Characters of an answered message that are shown, and that are sent.
const SHOWN_QUOTE: usize = 200;
const SENT_QUOTE: usize = 500;

fn marked(content: &Value, key: &str) -> bool {
    content.get(key).and_then(Value::as_bool) == Some(true)
}

/// A text that says something.
fn filled<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    text(value, key).filter(|text| !text.trim().is_empty())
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
                | "m.rtc.notification"
                | "org.matrix.msc4075.rtc.notification"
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
                | "m.rtc.notification"
                | "org.matrix.msc4075.rtc.notification"
        )
    );
    said && event.get("state_key").is_none()
}

/// Whether a message makes its chat news again for Beeper's programs: one that
/// somebody else wrote.
pub fn counts(event: &Value, me: &str) -> bool {
    let content = event.get("content").unwrap_or(&Value::Null);
    let line = text(content, "msgtype") == Some("m.notice") && content.get(ACTION).is_some();
    let hidden = marked(content, HIDDEN);
    let call = text(event, "type").is_some_and(|kind| calls::STARTS.contains(&kind));
    makes_a_message(event) && !call && !line && !hidden && text(event, "sender") != Some(me)
}

pub fn message(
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
        timer: None,
        ring: None,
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
    let said = message_content(ctx, text(event, "type")?, sender, new, false)?;
    Some(Edit {
        id: text(event, "event_id").unwrap_or_default().to_string(),
        target: text(content.get("m.relates_to")?, "event_id")?.to_string(),
        sender: sender.to_string(),
        ts: event.get("origin_server_ts").and_then(Value::as_i64).unwrap_or(0),
        content: said.content,
        entities: Some(said.entities),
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
            let (after_sending, after_reading) = lifetime(content.get("disappearing_timer"));
            report.expires = after_sending.and_then(|length| ts.checked_add(length));
            report.timer = after_reading;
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

/// What a message holds: its formatting is that of the text, or of what
/// stands under its file.
struct Said {
    content: Content,
    entities: Vec<TextEntity>,
}

impl From<Content> for Said {
    fn from(content: Content) -> Self {
        Self { content, entities: Vec::new() }
    }
}

fn message_content(ctx: &RoomContext, kind: &str, sender: &str, content: &Value, reply: bool) -> Option<Said> {
    let unsupported = |what: &str| Some(Said::from(Content::Unsupported { description: what.to_string() }));
    let plain = |body: &str| {
        let (body, entities) = written(ctx, content, body, reply);
        Said { content: Content::Text { body }, entities }
    };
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
            return Some(Content::Media(media).into());
        }
        "m.poll.start" | "org.matrix.msc3381.poll.start" => {
            return poll(content).map(|body| Content::Text { body }.into()).or_else(|| unsupported("Poll"));
        }
        kind if calls::STARTS.contains(&kind) => return Some(calls::entry(calls::is_video(content)).into()),
        // Of what nobody here knows, the words are enough.
        _ => return filled(content, "body").map(plain),
    }

    let body = text(content, "body");
    let spoken = matches!(text(content, "msgtype"), Some("m.notice" | "m.text"));
    if let Some(action) = content.get(ACTION).filter(|action| spoken && action.is_object()) {
        if marked(content, HIDDEN) {
            return None;
        }
        if text(action, "type") == Some("call") {
            return Some(calls::entry(text(action, "call_type") == Some("video")).into());
        }
        // The sentence is the one of the bridge.
        let line = ServiceLine {
            kind: "other".into(),
            actor: Some(sender.to_string()),
            actor_name: Some(ctx.name(sender)),
            text: body?.to_string(),
            ..Default::default()
        };
        return Some(Content::Service(line).into());
    }
    let Ok(message) = serde_json::from_value::<MessageType>(resolved(content).into_owned()) else {
        return body.map(plain);
    };
    match &message {
        MessageType::Text(_) | MessageType::Notice(_) | MessageType::ServerNotice(_) => Some(plain(message.body())),
        MessageType::Emote(emote) => {
            let (said, entities) = written(ctx, content, &emote.body, reply);
            let who = format!("* {} ", ctx.name(sender));
            let entities = format::shifted(entities, who.chars().count());
            Some(Said { content: Content::Text { body: format!("{who}{said}") }, entities })
        }
        MessageType::Location(place) => {
            Some(Content::Text { body: format!("📍 {}\n{}", place.body, place.geo_uri) }.into())
        }
        MessageType::VerificationRequest(_) => unsupported("Verification request"),
        _ => match media(&message) {
            Some(mut media) => {
                describe(&mut media, content);
                let caption = media.caption.take().map(|caption| written(ctx, content, &caption, false));
                let (caption, entities) = caption.unwrap_or_default();
                media.caption = Some(caption).filter(|caption| !caption.is_empty());
                Some(Said { content: Content::Media(media), entities })
            }
            None => body.filter(|body| !body.trim().is_empty()).map(plain),
        },
    }
}

/// The words of a message and their formatting. `body` is the plain form.
fn written(ctx: &RoomContext, content: &Value, body: &str, reply: bool) -> (String, Vec<TextEntity>) {
    let html = text(content, "format") == Some("org.matrix.custom.html");
    let html = text(content, "formatted_body").filter(|_| html);
    let read = html.and_then(|html| format::from_html(html, &|user| ctx.mention(user)));
    let (said, entities) = read.filter(|(said, _)| !said.is_empty()).unwrap_or_else(|| {
        let body = if reply { strip_reply_fallback(body) } else { body };
        (body.to_string(), Vec::new())
    });
    // The name it was sent under, for programs that do not know of such names.
    let profile = content.get(PROFILE).filter(|profile| marked(profile, "has_fallback"));
    let front = profile.and_then(|profile| filled(profile, "displayname")).map(|name| format!("{name}: "));
    match front.filter(|front| said.starts_with(front)) {
        Some(front) => format::without_front(&said, entities, front.chars().count()),
        None => (said, entities),
    }
}

/// What a file is besides its kind, which bridges tell in fields of their own.
fn describe(media: &mut Media, content: &Value) {
    let video = media.kind == MediaKind::Video;
    let info = content.get("info").unwrap_or(&Value::Null);
    media.gif = video && marked(info, "fi.mau.gif");
    media.round = video && content.get("org.matrix.msc3245.voice").is_some();
    media.view_once = is_view_once(content);
}

/// Whether the file of a message can be opened a single time.
pub fn is_view_once(content: &Value) -> bool {
    content.pointer("/com.beeper.view_limited/count").and_then(Value::as_u64) == Some(1)
}

/// The content of a message, with something in the place of a file that its
/// bridge has not fetched yet.
fn resolved(content: &Value) -> std::borrow::Cow<'_, Value> {
    let absent = content.get("url").is_none() && content.get("file").is_none();
    if !absent || content.get(UNRESOLVED).is_none() {
        return std::borrow::Cow::Borrowed(content);
    }
    let mut content = content.clone();
    content["url"] = "mxc://unresolved.invalid/file".into();
    std::borrow::Cow::Owned(content)
}

/// The first address of a message that something is known of.
fn first_preview(content: &Value) -> Option<&Value> {
    let known = content.get(PREVIEWS).or_else(|| content.get(PLAIN_PREVIEWS))?;
    known.as_array()?.first().filter(|preview| preview.is_object())
}

/// What the message itself tells of an address in it.
fn link_preview(content: &Value) -> Option<LinkPreview> {
    let known = first_preview(content)?;
    let own = |key: &str| filled(known, key).map(|text| text.trim().to_string());
    let url = own("matched_url").or_else(|| own("matrix:matched_url")).or_else(|| own("og:url"))?;
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = host.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let preview = LinkPreview {
        site: own("og:site_name").or_else(|| Some(host.to_string())).filter(|site| !site.is_empty()),
        title: own("og:title"),
        description: own("og:description"),
        image: None,
        url,
    };
    let shown = preview.title.is_some() || preview.description.is_some() || preview_picture(content).is_some();
    shown.then_some(preview)
}

/// The picture of the address in a message, unless it is a big one or nothing
/// says how big it is.
pub fn preview_picture(content: &Value) -> Option<MediaSource> {
    let known = first_preview(content)?;
    let size = ["matrix:image:size", "og:image:size"].iter().find_map(|key| known.get(key)?.as_u64());
    size.filter(|size| *size <= LARGEST_PREVIEW)?;
    let address = text(known, "og:image").filter(|address| OwnedMxcUri::from(*address).is_valid());
    let locked = ["beeper:image:encryption", "matrix:image:encryption"].iter().find_map(|key| known.get(key));
    if let Some(mut file) = locked.filter(|file| file.is_object()).cloned() {
        if let Some(address) = address.filter(|_| file.get("url").is_none()) {
            file["url"] = address.into();
        }
        let file: EncryptedFile = serde_json::from_value(file).ok()?;
        return Some(MediaSource::Encrypted(Box::new(file)));
    }
    address.map(|address| MediaSource::Plain(address.into()))
}

/// Largest picture of an address that is fetched, in bytes.
pub const LARGEST_PREVIEW: u64 = 1 << 20;

/// What a message says of an address in it, as the programs of Beeper read it.
/// `picture` is where the server has it, with its size.
pub fn preview_content(preview: &LinkPreview, picture: Option<(MediaSource, u64)>) -> Value {
    let mut content = json!({"matched_url": preview.url, "og:url": preview.url});
    let known = [
        ("og:title", &preview.title),
        ("og:description", &preview.description),
        ("og:site_name", &preview.site),
    ];
    for (key, value) in known {
        if let Some(value) = value {
            content[key] = value.clone().into();
        }
    }
    match picture {
        Some((MediaSource::Plain(address), size)) => {
            content["og:image"] = address.to_string().into();
            content["matrix:image:size"] = size.into();
        }
        Some((MediaSource::Encrypted(file), size)) => {
            content["beeper:image:encryption"] = serde_json::to_value(file).unwrap_or_default();
            content["matrix:image:size"] = size.into();
        }
        None => {}
    }
    content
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
    if content.get(UNRESOLVED).is_some() && content.get("url").is_none() && content.get("file").is_none() {
        return None;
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

/// What a change of the room reads as: no line, one, or one for each person it
/// is about.
fn lines(ctx: &RoomContext, event: &Value, kind: &str, sender: &str, content: &Value) -> Vec<ServiceLine> {
    // Bridges mark the changes they make while they set a room up.
    if marked(content, HIDDEN) {
        return Vec::new();
    }
    // What its bot does is no news, unless it does it for somebody.
    let own = ctx.bot == Some(sender);
    let told = matches!(kind, "m.room.name" | "m.room.avatar" | "m.room.topic" | TIMER);
    let actor = text(content, SET_BY).filter(|actor| own && told && ctx.bot != Some(actor));
    let Some(actor) = actor.or((!own).then_some(sender)) else { return Vec::new() };
    let line = |kind: &str, text: &str| ServiceLine {
        kind: kind.into(),
        actor: Some(actor.to_string()),
        actor_name: Some(ctx.name(actor)),
        text: text.into(),
        ..Default::default()
    };
    let one = |kind: &str, text: &str| vec![line(kind, text)];
    let with = |kind: &str, value: String, text: &str| vec![ServiceLine { value: Some(value), ..line(kind, text) }];
    let null = Value::Null;
    let previous = event.pointer("/unsigned/prev_content").or_else(|| event.get("prev_content"));
    match kind {
        "m.room.member" => {
            let Some(target) = text(event, "state_key").filter(|target| ctx.bot != Some(target)) else {
                return Vec::new();
            };
            member_line(ctx, line, target, content, previous.unwrap_or(&null)).into_iter().collect()
        }
        "m.room.tombstone" => one("migrated", say::MOVED),
        "m.room.encryption" => one("encryption", say::ENCRYPTED),
        "m.room.pinned_events" => {
            let count = |content: &Value| content.get("pinned").and_then(Value::as_array).map_or(0, Vec::len);
            match count(content).cmp(&previous.map_or(0, count)) {
                std::cmp::Ordering::Greater => one("pinned", say::PINNED),
                std::cmp::Ordering::Less => one("other", say::UNPINNED),
                std::cmp::Ordering::Equal => Vec::new(),
            }
        }
        TIMER => {
            let length = |content: &Value| content.get("timer").and_then(Value::as_i64).unwrap_or(0).max(0) / 1000;
            // A bridge writes it again as it was.
            if previous.map_or(0, length) == length(content) {
                return Vec::new();
            }
            with("timer", length(content).to_string(), say::NEW_TIMER)
        }
        // The rest is of groups: the network of a chat with one person has no
        // name, picture or rules of it.
        _ if ctx.direct => Vec::new(),
        "m.room.create" => one("created", say::CREATED),
        "m.room.name" => match filled(content, "name") {
            Some(name) => with("renamed", name.to_string(), say::RENAMED),
            None => one("other", say::NAME_REMOVED),
        },
        "m.room.topic" => one("description", say::NEW_DESCRIPTION),
        "m.room.avatar" => match filled(content, "url").is_some() || content.get("file").is_some() {
            true => one("picture", say::NEW_PICTURE),
            false => one("picture_removed", say::PICTURE_REMOVED),
        },
        "m.room.power_levels" => {
            // The first rules are those the room was made with.
            let Some(previous) = previous.filter(|_| previous != Some(content)) else { return Vec::new() };
            let lines = levels_lines(ctx, line, content, previous);
            if lines.is_empty() { one("settings", say::NEW_SETTINGS) } else { lines }
        }
        "m.room.join_rules" | "m.room.history_visibility" | "m.room.guest_access" => match previous {
            Some(previous) if previous != content => one("settings", say::NEW_SETTINGS),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Who became an administrator, and who is none any more.
fn levels_lines(
    ctx: &RoomContext,
    line: impl Fn(&str, &str) -> ServiceLine,
    content: &Value,
    previous: &Value,
) -> Vec<ServiceLine> {
    let users = |content: &Value| content.get("users").and_then(Value::as_object).cloned().unwrap_or_default();
    let admin = |content: &Value, user: &str| {
        let level = |value: Option<&Value>| value.and_then(Value::as_i64);
        let own = level(content.get("users").and_then(|users| users.get(user)));
        own.or_else(|| level(content.get("users_default"))).unwrap_or(0) >= ADMIN_LEVEL
    };
    let people: std::collections::BTreeSet<String> =
        users(content).into_iter().chain(users(previous)).map(|(user, _)| user).collect();
    let people = people.iter().filter(|user| ctx.bot != Some(user.as_str()));
    let changed = people.filter_map(|user| {
        let (kind, text) = match (admin(previous, user), admin(content, user)) {
            (false, true) => ("promoted", say::PROMOTED),
            (true, false) => ("demoted", say::DEMOTED),
            _ => return None,
        };
        Some(ServiceLine { targets: vec![ctx.name(user)], ..line(kind, text) })
    });
    changed.collect()
}

fn member_line(
    ctx: &RoomContext,
    line: impl Fn(&str, &str) -> ServiceLine,
    target: &str,
    content: &Value,
    previous: &Value,
) -> Option<ServiceLine> {
    // A bridge says why it brings the members of a room up to date.
    if content.get("com.beeper.change_reason").is_some() {
        return None;
    }
    // The member list may not have the name of someone who has left.
    let name = filled(content, "displayname")
        .or_else(|| filled(previous, "displayname"))
        .map_or_else(|| ctx.name(target), str::to_string);
    let before = text(previous, "membership").unwrap_or("leave");
    // Somebody does it alone, or it is done to them.
    let alone = |kind: &str, text: &str| Some(ServiceLine { actor_name: Some(name.clone()), ..line(kind, text) });
    let done = |kind: &str, text: &str| Some(ServiceLine { targets: vec![name.clone()], ..line(kind, text) });
    let own_change = line("", "").actor.as_deref() == Some(target);
    match text(content, "membership")? {
        "join" if before == "join" => {
            let (old, new) = (filled(previous, "displayname")?, filled(content, "displayname")?);
            (old != new && !ctx.direct).then(|| ServiceLine {
                actor_name: Some(old.to_string()),
                value: Some(new.to_string()),
                ..line("other", say::NEW_PERSON_NAME)
            })
        }
        "join" | "invite" if ctx.direct => None,
        "join" => alone("joined", say::JOINED),
        "invite" => done("added", say::ADDED),
        "leave" => match (own_change, before) {
            (true, "invite") => alone("other", say::INVITATION_DECLINED),
            (true, _) => alone("left", say::LEFT),
            (false, "ban") => done("other", say::UNBANNED),
            (false, "invite") => done("other", say::INVITATION_TAKEN_BACK),
            (false, _) => done("removed", say::REMOVED),
        },
        "ban" => done("removed", say::REMOVED),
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
        let (me, bridged) = ("@me:x", bot.is_some());
        let ctx = RoomContext { account: "matrix-1", chat: "!r:x", me, direct, bot, bridged, names: &names };
        map_event(&ctx, &event, undecryptable.then_some(say::KEY_AWAITED))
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
            Content::Text { body } => body,
            other => panic!("no text: {other:?}"),
        }
    }

    fn lines_in(direct: bool, event: Value) -> Vec<ServiceLine> {
        let one = |mapped: Mapped| match mapped {
            Mapped::Message { message, .. } => match message.content {
                Content::Service(line) => line,
                other => panic!("no line: {other:?}"),
            },
            other => panic!("not a message: {other:?}"),
        };
        match map_in(direct, event, false) {
            Mapped::Ignored => Vec::new(),
            Mapped::Several(several) => several.into_iter().map(one).collect(),
            mapped => vec![one(mapped)],
        }
    }

    /// The only line of an event: its kind, its text, and who and what is in
    /// the other fields.
    fn told(event: Value) -> (String, String, Option<String>, Vec<String>, Option<String>) {
        let mut lines = lines_in(false, event);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = lines.remove(0);
        (line.kind, line.text, line.actor_name, line.targets, line.value)
    }

    fn state(kind: &str, sender: &str, content: Value, previous: Value) -> Value {
        let mut event = event(kind, sender, content);
        event["state_key"] = json!("");
        if !previous.is_null() {
            event["unsigned"] = json!({"prev_content": previous});
        }
        event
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
            entities: Some(Vec::new()),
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
        // The other kinds start when the message is read.
        for kind in ["after_read", "after_read_by_recipient"] {
            let report = bridge_says(timer(kind));
            assert_eq!((report.expires, report.timer), (None, Some(5000)), "{kind}");
        }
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
        let invite = json!({"membership": "invite"});
        let ban = json!({"membership": "ban"});
        let of = |sender: &str, content: &Value, previous: &Value| {
            let (kind, text, actor, targets, value) =
                told(member(sender, "@ana:x", content.clone(), previous.clone()));
            assert_eq!(value, None);
            (kind, text, actor.unwrap(), targets.join(","))
        };
        let line = |kind: &str, text: &str, actor: &str, targets: &str| {
            (kind.to_string(), text.to_string(), actor.to_string(), targets.to_string())
        };
        assert_eq!(of("@ana:x", &join, &json!({})), line("joined", say::JOINED, "Ana", ""));
        assert_eq!(of("@ana:x", &leave, &join), line("left", say::LEFT, "Ana", ""));
        assert_eq!(of("@bob:x", &leave, &join), line("removed", say::REMOVED, "Bob", "Ana"));
        assert_eq!(of("@bob:x", &ban, &join), line("removed", say::REMOVED, "Bob", "Ana"));
        assert_eq!(of("@bob:x", &invite, &leave), line("added", say::ADDED, "Bob", "Ana"));
        assert_eq!(of("@bob:x", &leave, &ban), line("other", say::UNBANNED, "Bob", "Ana"));
        assert_eq!(of("@ana:x", &leave, &invite), line("other", say::INVITATION_DECLINED, "Ana", ""));
        assert_eq!(of("@bob:x", &leave, &invite), line("other", say::INVITATION_TAKEN_BACK, "Bob", "Ana"));

        let renamed = json!({"membership": "join", "displayname": "Anita"});
        let (kind, text, actor, targets, value) = told(member("@ana:x", "@ana:x", renamed.clone(), join.clone()));
        assert_eq!((kind.as_str(), text.as_str()), ("other", say::NEW_PERSON_NAME));
        assert_eq!((actor.as_deref(), targets.len(), value.as_deref()), (Some("Ana"), 0, Some("Anita")));

        // Neither a new picture of somebody, nor the bot, nor what its bridge
        // brings up to date, nor who comes into a chat with one person.
        let mut told_why = member("@ana:x", "@ana:x", leave, join.clone());
        told_why["content"]["com.beeper.change_reason"] = json!("sync");
        assert!(lines_in(false, told_why).is_empty());
        assert!(lines_in(false, member("@ana:x", "@ana:x", join.clone(), join.clone())).is_empty());
        assert!(lines_in(false, member("@bot:x", "@bot:x", join.clone(), json!({}))).is_empty());
        assert!(lines_in(true, member("@ana:x", "@ana:x", join.clone(), json!({}))).is_empty());
        assert!(lines_in(true, member("@ana:x", "@ana:x", renamed, join)).is_empty());
    }

    /// Changes of a room, with the kind and the text of the line of each.
    fn changes() -> Vec<(Value, &'static str, &'static str)> {
        let of = |kind: &str, content: Value, previous: Value| state(kind, "@ana:x", content, previous);
        let null = Value::Null;
        let pins = |ids: &[&str]| json!({"pinned": ids});
        vec![
            (of("m.room.create", json!({}), null.clone()), "created", say::CREATED),
            (of("m.room.name", json!({"name": "Trip"}), null.clone()), "renamed", say::RENAMED),
            (of("m.room.name", json!({"name": ""}), json!({"name": "Trip"})), "other", say::NAME_REMOVED),
            (of("m.room.topic", json!({"topic": "Trip"}), null.clone()), "description", say::NEW_DESCRIPTION),
            (of("m.room.avatar", json!({"url": "mxc://x/a"}), null.clone()), "picture", say::NEW_PICTURE),
            (of("m.room.avatar", json!({}), json!({"url": "mxc://x/a"})), "picture_removed", say::PICTURE_REMOVED),
            (of("m.room.pinned_events", pins(&["$1"]), null.clone()), "pinned", say::PINNED),
            (of("m.room.pinned_events", pins(&[]), pins(&["$1"])), "other", say::UNPINNED),
            (of("m.room.encryption", json!({"algorithm": "x"}), null.clone()), "encryption", say::ENCRYPTED),
            (of("m.room.tombstone", json!({"replacement_room": "!n:x"}), null), "migrated", say::MOVED),
            (of("m.room.join_rules", json!({"join_rule": "public"}), json!({"join_rule": "invite"})), "settings",
                say::NEW_SETTINGS),
            (of("m.room.history_visibility", json!({"history_visibility": "shared"}),
                json!({"history_visibility": "joined"})), "settings", say::NEW_SETTINGS),
            (of("m.room.guest_access", json!({"guest_access": "forbidden"}), json!({"guest_access": "can_join"})),
                "settings", say::NEW_SETTINGS),
            (of("m.room.power_levels", json!({"events_default": 50}), json!({"events_default": 0})), "settings",
                say::NEW_SETTINGS),
            (of(TIMER, json!({"type": "after_send", "timer": 86_400_000}), json!({})), "timer", say::NEW_TIMER),
        ]
    }

    #[test]
    fn every_state_event_has_a_kind() {
        for (event, kind, text) in changes() {
            let (told_kind, told_text, actor, targets, _) = told(event.clone());
            assert_eq!((told_kind.as_str(), told_text.as_str()), (kind, text), "{event}");
            assert_eq!((actor.as_deref(), targets.len()), (Some("Ana"), 0), "{event}");
        }
        // The value is told apart, and the time of a timer is in seconds.
        assert_eq!(told(state("m.room.name", "@ana:x", json!({"name": "Trip"}), json!({}))).4.as_deref(), Some("Trip"));
        let timer = |ms: i64, before: i64| state(TIMER, "@ana:x", json!({"timer": ms}), json!({"timer": before}));
        assert_eq!(told(timer(86_400_000, 0)).4.as_deref(), Some("86400"));
        assert_eq!(told(timer(0, 86_400_000)).4.as_deref(), Some("0"));
        // The first rules of a room, and the same ones again, are no change.
        let rules = json!({"users": {"@ana:x": 100}});
        for (content, previous) in [(rules.clone(), Value::Null), (rules.clone(), rules)] {
            assert!(lines_in(false, state("m.room.power_levels", "@ana:x", content, previous)).is_empty());
        }
        assert!(lines_in(false, timer(5000, 5000)).is_empty());
        assert!(lines_in(false, state("m.room.server_acl", "@ana:x", json!({}), json!({}))).is_empty());
        // The name and the picture of a chat with one person are theirs.
        for (event, kind, _) in changes() {
            let stays = ["pinned", "encryption", "migrated", "timer"].contains(&kind)
                || event["type"] == "m.room.pinned_events";
            assert_eq!(!lines_in(true, event.clone()).is_empty(), stays, "{event}");
        }
    }

    #[test]
    fn no_line_holds_a_name() {
        let join = json!({"membership": "join", "displayname": "Ana"});
        let mut events: Vec<Value> = changes().into_iter().map(|(event, ..)| event).collect();
        for content in ["join", "leave", "invite", "ban"] {
            let content = json!({"membership": content, "displayname": "Anita"});
            events.push(member("@bob:x", "@ana:x", content, join.clone()));
        }
        let levels = |level: i64| json!({"users": {"@bob:x": level}});
        events.push(state("m.room.power_levels", "@ana:x", levels(100), levels(0)));
        for line in events.into_iter().flat_map(|event| lines_in(false, event)) {
            for name in ["Ana", "Bob", "Trip", "@", "{"] {
                assert!(!line.text.contains(name), "{line:?}");
            }
        }
    }

    #[test]
    fn promotions_are_told_apart() {
        let change = |content: Value, previous: Value| {
            let lines = lines_in(false, state("m.room.power_levels", "@ana:x", content, previous));
            lines.into_iter().map(|line| (line.kind, line.targets.join(","))).collect::<Vec<_>>()
        };
        let users = |bob: i64, zoe: i64| json!({"users": {"@ana:x": 100, "@bob:x": bob, "@zoe:x": zoe}});
        let line = |kind: &str, target: &str| (kind.to_string(), target.to_string());
        assert_eq!(change(users(50, 0), users(0, 0)), [line("promoted", "Bob")]);
        assert_eq!(change(users(0, 0), users(100, 0)), [line("demoted", "Bob")]);
        // Two people at once are two lines, each a message of its own.
        assert_eq!(change(users(0, 50), users(50, 0)), [line("demoted", "Bob"), line("promoted", "zoe")]);
        let two = map_in(false, state("m.room.power_levels", "@ana:x", users(0, 50), users(50, 0)), false);
        let Mapped::Several(two) = two else { panic!("{two:?}") };
        let ids = two.iter().map(|one| match one {
            Mapped::Message { message, .. } => message.id.as_str(),
            other => panic!("not a message: {other:?}"),
        });
        assert_eq!(ids.collect::<Vec<_>>(), ["$1", "$1#1"]);
        assert_eq!((event_of("$1#1"), event_of("$1")), ("$1", "$1"));
        // Neither to more rights nor to fewer ones.
        assert_eq!(change(users(100, 0), users(50, 0)), [line("settings", "")]);
        // Everybody may be one from the start.
        let everybody = |level: i64| json!({"users_default": 50, "users": {"@bob:x": level}});
        assert_eq!(change(everybody(0), json!({"users_default": 50})), [line("demoted", "Bob")]);
    }

    #[test]
    fn the_bot_makes_no_noise() {
        for (mut event, kind, _) in changes() {
            event["sender"] = json!("@bot:x");
            assert!(lines_in(false, event.clone()).is_empty(), "{event}");
            // Unless it writes what somebody did in the other network.
            event["content"][SET_BY] = json!("@bob:x");
            let told = ["renamed", "description", "picture", "picture_removed", "timer"].contains(&kind)
                || event["type"] == "m.room.name";
            let lines = lines_in(false, event.clone());
            assert_eq!(lines.iter().map(|line| line.actor_name.as_deref()).collect::<Vec<_>>(),
                if told { vec![Some("Bob")] } else { vec![] }, "{event}");
        }
        for (mut event, ..) in changes() {
            event["content"][HIDDEN] = json!(true);
            assert!(lines_in(false, event.clone()).is_empty(), "{event}");
        }
        let of = |event: Value| mentioned_users(&event).map(str::to_string).collect::<Vec<_>>();
        assert!(of(state("m.room.name", "@bot:x", json!({SET_BY: "@bob:x"}), json!({}))).contains(&"@bob:x".into()));
    }

    #[test]
    fn a_call_notice_is_a_call_entry() {
        let notice = |kind: &str, action: Value| {
            event("m.room.message", "@ana:x", json!({"msgtype": kind, "body": "Incoming call", ACTION: action}))
        };
        for (msgtype, call, video) in [("m.notice", "voice", false), ("m.text", "video", true)] {
            let message = mapped(notice(msgtype, json!({"type": "call", "call_type": call})));
            assert_eq!(message.content, calls::entry(video));
            assert!(message.buttons.is_empty());
        }
        // Any other is what the bridge says, as a line.
        let timer = mapped(notice("m.notice", json!({"type": "disappearing_timer", "timer": 5})));
        let Content::Service(line) = &timer.content else { panic!("{timer:?}") };
        assert_eq!((line.kind.as_str(), line.text.as_str()), ("other", "Incoming call"));
        assert_eq!(line.actor_name.as_deref(), Some("Ana"));
        let mut hidden = notice("m.notice", json!({"type": "call"}));
        hidden["content"][HIDDEN] = json!(true);
        assert_eq!(map_in(false, hidden, false), Mapped::Ignored);
    }

    #[test]
    fn a_preview_is_read() {
        let of = |previews: Value| {
            let content = json!({"msgtype": "m.text", "body": "see https://example.org/a", PREVIEWS: previews});
            mapped(event("m.room.message", "@ana:x", content)).preview
        };
        let whole = json!({"matched_url": "https://example.org/a", "og:title": "Title", "og:description": "Words",
            "og:site_name": "Example", "og:image": "mxc://x/p", "matrix:image:size": 1000});
        let expected = LinkPreview {
            url: "https://example.org/a".into(),
            site: Some("Example".into()),
            title: Some("Title".into()),
            description: Some("Words".into()),
            image: None,
        };
        assert_eq!(of(json!([whole])), Some(expected.clone()));
        assert!(matches!(preview_picture(&json!({PREVIEWS: [whole]})), Some(MediaSource::Plain(_))));
        // Without a name of its own, a page is told by its server.
        let mut nameless = whole.clone();
        nameless.as_object_mut().unwrap().remove("og:site_name");
        assert_eq!(of(json!([nameless])).unwrap().site.as_deref(), Some("example.org"));
        // Nothing is known, there is none, or it is no address.
        let url = "https://example.org/a";
        for nothing in [json!([]), json!([{"matched_url": url}]), json!([{"og:title": "x"}]), json!("x"),
            json!([{"matched_url": "javascript:x", "og:title": "x"}])]
        {
            assert_eq!(of(nothing.clone()), None, "{nothing}");
        }
        // A picture of an encrypted chat, and one that is too big.
        let key = json!({"kty": "oct", "key_ops": ["encrypt", "decrypt"], "alg": "A256CTR", "ext": true,
            "k": "aWF6-32KGYaC3A_FEUCk1Bt0JA37zP0wrStgmdCaW-0"});
        let file = json!({"url": "mxc://x/p", "key": key, "iv": "w+sE15fzSc0AAAAAAAAAAA", "v": "v2",
            "hashes": {"sha256": "fdSLu/YkRx3Wyh3KQabP3rd6+SFiKg5lsJZQHtkSAYA"}});
        let locked =
            json!({"matched_url": url, "og:title": "x", "beeper:image:encryption": file, "og:image:size": 1000});
        assert!(matches!(preview_picture(&json!({PREVIEWS: [locked]})), Some(MediaSource::Encrypted(_))));
        for size in [json!(LARGEST_PREVIEW + 1), json!(-1), json!(null)] {
            let mut big = whole.clone();
            big["matrix:image:size"] = size;
            assert!(preview_picture(&json!({PREVIEWS: [big]})).is_none());
            assert!(of(json!([big])).is_some());
        }
        // What is written here reads the same.
        let written = preview_content(&expected, Some((MediaSource::Plain("mxc://x/p".into()), 1000)));
        assert_eq!(of(json!([written])), Some(expected));
        assert!(preview_picture(&json!({PREVIEWS: [written]})).is_some());
    }

    #[test]
    fn a_message_profile_changes_the_name() {
        let of = |profile: Value, body: &str| {
            mapped(event("m.room.message", "@ana:x", json!({"msgtype": "m.text", "body": body, PROFILE: profile})))
        };
        let message = of(json!({"id": "bot 1", "displayname": "News", "has_fallback": true}), "News: hello");
        assert_eq!((message.sender_name.as_str(), message.sender.as_str()), ("News", "@ana:x#bot 1"));
        assert_eq!(author(&message.sender), "@ana:x");
        assert_eq!(message.content, Content::Text { body: "hello".into() });
        // The name stays when it is not said to be only for other programs.
        let message = of(json!({"id": "1", "displayname": "News"}), "News: hello");
        assert_eq!(message.content, Content::Text { body: "News: hello".into() });
        let message = of(json!({}), "hello");
        assert_eq!((message.sender_name.as_str(), message.sender.as_str()), ("Ana", "@ana:x"));
        for plain in ["@ana:x", "@a#b:x", "net:x:1", "", "@ana"] {
            assert_eq!(author(plain), plain);
        }
    }

    #[test]
    fn gif_and_round_flags() {
        let video = |info: Value| {
            json!({"msgtype": "m.video", "body": "a.mp4", "url": "mxc://x/v", "info": info})
        };
        let plain = media_of(video(json!({"mimetype": "video/mp4"})));
        assert!(!plain.gif && !plain.round);
        let gif = media_of(video(json!({"mimetype": "video/mp4", "fi.mau.gif": true})));
        assert!(gif.gif && !gif.round);
        let mut round = video(json!({"mimetype": "video/mp4"}));
        round["org.matrix.msc3245.voice"] = json!({});
        assert!(media_of(round).round);
        let picture = json!({"msgtype": "m.image", "body": "a", "url": "mxc://x/i", "info": {"fi.mau.gif": true}});
        assert!(!media_of(picture).gif);
    }

    #[test]
    fn view_once_is_marked() {
        let picture = |count: Value| {
            media_of(json!({"msgtype": "m.image", "body": "a", "url": "mxc://x/i",
                "com.beeper.view_limited": {"type": "view_once", "count": count}}))
        };
        assert!(picture(json!(1)).view_once);
        assert!(!picture(json!(2)).view_once && !picture(json!(null)).view_once);
        // Once it was opened, there is nothing to open.
        let update = json!({"m.relates_to": {"rel_type": "m.reference", "event_id": "$0"},
            "com.beeper.view_limited": {"remaining_count": 0}});
        let spent = map_in(false, event("com.beeper.view_limited_update", "@ana:x", update), false);
        assert_eq!(spent, Mapped::Viewed("$0".into()));
        // A file that the bridge has not fetched is there all the same.
        let waiting = json!({"msgtype": "m.image", "body": "a", UNRESOLVED: {"id": "1"},
            "info": {"mimetype": "image/jpeg"}});
        assert_eq!(media_of(waiting.clone()).path, None);
        assert!(sources(&event("m.room.message", "@ana:x", waiting)).is_none());
    }

    #[test]
    fn a_text_keeps_its_formatting() {
        let content = |msgtype: &str, body: &str, html: &str| {
            json!({"msgtype": msgtype, "body": body, "format": "org.matrix.custom.html", "formatted_body": html})
        };
        let said = |content: Value| {
            let message = mapped(event("m.room.message", "@ana:x", content));
            let Content::Text { body } = message.content else { panic!() };
            let entity = |e: TextEntity| (e.start, e.len, e.kind, e.value);
            (body, message.entities.into_iter().map(entity).collect::<Vec<_>>())
        };
        let bold = |start, len| vec![(start, len, "bold".to_string(), None)];
        assert_eq!(said(content("m.text", "a **b**", "a <b>b</b>")), ("a b".into(), bold(2, 1)));
        assert_eq!(said(content("m.emote", "waves", "<b>waves</b>")), ("* Ana waves".into(), bold(6, 5)));
        // Nothing in it, or another form: the plain text.
        assert_eq!(said(content("m.text", "plain", " ")), ("plain".into(), vec![]));
        let mut other = content("m.text", "plain", "<b>x</b>");
        other["format"] = json!("other");
        assert_eq!(said(other), ("plain".into(), vec![]));
        // A mention shows how the person is called here.
        let html = "<a href=\"https://matrix.to/#/@bob:x\">bobby</a> hi";
        let mention = vec![(0, 4, "mention".to_string(), Some("@bob:x".to_string()))];
        assert_eq!(said(content("m.text", "bobby hi", html)), ("@Bob hi".into(), mention));
    }

    #[test]
    fn a_caption_keeps_its_formatting() {
        let picture = json!({"msgtype": "m.image", "body": "look *here*", "filename": "a.jpg", "url": "mxc://x/i",
            "format": "org.matrix.custom.html", "formatted_body": "look <em>here</em>"});
        let message = mapped(event("m.room.message", "@ana:x", picture));
        let Content::Media(media) = &message.content else { panic!() };
        assert_eq!(media.caption.as_deref(), Some("look here"));
        let italic = TextEntity { start: 5, len: 4, kind: "italic".into(), ..Default::default() };
        assert_eq!(message.entities, [italic]);
    }

    #[test]
    fn an_unknown_event_without_text_is_nothing() {
        assert_eq!(body(event("org.custom", "@ana:x", json!({"body": "words"}))), "words");
        assert_eq!(map_in(false, event("org.custom", "@ana:x", json!({"x": 1})), false), Mapped::Ignored);
        assert_eq!(map_in(false, event("org.custom", "@ana:x", json!({"body": " "})), false), Mapped::Ignored);
        let unknown = event("m.room.message", "@ana:x", json!({"msgtype": "org.new"}));
        assert_eq!(map_in(false, unknown, false), Mapped::Ignored);
        let custom = state("org.custom", "@ana:x", json!({"body": "x"}), json!({}));
        assert_eq!(map_in(false, custom, false), Mapped::Ignored);
    }

    #[test]
    fn a_nudge_is_a_mention_in_a_group() {
        let nudge = json!({"msgtype": "m.text", "body": "!", "com.beeper.nudge": true});
        let nudge = event("m.room.message", "@ana:x", nudge);
        assert!(mapped(nudge.clone()).mention);
        let Mapped::Message { message, .. } = map_in(true, nudge, false) else { panic!() };
        assert!(!message.mention);
    }

    #[test]
    fn the_time_a_message_stays_is_read() {
        let of = |kind: &str| {
            let timer = json!({"type": kind, "timer": 5000});
            let content = json!({"msgtype": "m.text", "body": "x", "com.beeper.disappearing_timer": timer});
            match map_in(false, event("m.room.message", "@ana:x", content), false) {
                Mapped::Message { message, timer, .. } => (message.expires, timer),
                other => panic!("not a message: {other:?}"),
            }
        };
        assert_eq!(of("after_send"), (Some(6000), None));
        assert_eq!((of("after_read"), of("after_read_by_recipient")), ((None, Some(5000)), (None, Some(5000))));
        assert_eq!(of("other"), (None, None));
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
    fn malformed_events_are_ignored() {
        assert_eq!(map_in(false, json!({}), false), Mapped::Ignored);
        assert_eq!(map_in(false, json!([1]), false), Mapped::Ignored);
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
