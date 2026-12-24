//! Messages on their way out: how a text is written for the network, what the
//! tries to send one message share, and what the server says of it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use confluence_core::backend::SendFailed;
use confluence_core::model::{SendOptions, *};
use tokio::sync::{OwnedMutexGuard, oneshot};
use whatsapp_rust::ReachoutTimelock;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info;
use whatsapp_rust::wacore::reporting_token::generate_message_secret;
use whatsapp_rust::waproto::codec;

use crate::convert::{self, Action};
use crate::errors::{self, Failure};
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::{Entry, Token};
use crate::worker::take_over;
use crate::{jid, texts};

/// How long the tries to send a message share an id, in milliseconds.
pub const TOKEN_LASTS: i64 = 7 * 24 * 3600 * 1000;
/// How long the server keeps an uploaded file for a message that has not come,
/// at the least.
const UPLOAD_LASTS: i64 = 24 * 3600 * 1000;
/// How long the server gets to say that it has a message.
const ANSWER_WITHIN: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(20) };
/// How long it gets to say whether the account is restricted.
const RESTRICTION_WITHIN: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(10) };
/// Characters of the longest text.
pub const LONGEST: usize = 65_536;

/// A secret of one message.
pub fn new_secret() -> [u8; 32] {
    generate_message_secret()
}

/// Puts the secret into a message before it is sent. The library keeps one
/// that is there; one it makes itself is never told, and without it nobody's
/// vote or answer to the message can be read.
pub fn with_secret(mut message: wa::Message, secret: [u8; 32]) -> wa::Message {
    let mut beside = message.message_context_info.take().unwrap_or_default();
    beside.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(beside);
    message
}

// What is written

/// A text for a chat, with its marks and what it answers.
pub fn text_message(
    shared: &Shared,
    chat: &str,
    body: &str,
    entities: &[TextEntity],
    options: &SendOptions,
) -> Result<wa::Message> {
    let (text, context) = words(shared, chat, body, entities, options)?;
    if text.chars().count() > LONGEST {
        return Err(SendFailed::from(Failure::new(fail::TOO_LONG, texts::TOO_LONG)).into());
    }
    let timed = shared.store.timer(chat)? > 0;
    Ok(match context.or_else(|| timed.then(wa::ContextInfo::default)) {
        Some(context) => wa::Message::text_with_context(text, context),
        None => wa::Message::text(text),
    })
}

/// Words as WhatsApp has them, and what goes beside them: whom they name and
/// which message they answer.
pub fn words(
    shared: &Shared,
    chat: &str,
    body: &str,
    entities: &[TextEntity],
    options: &SendOptions,
) -> Result<(String, Option<wa::ContextInfo>)> {
    let mut entities = entities.to_vec();
    let (mut named, mut groups) = (Vec::new(), Vec::new());
    let mut all = false;
    for e in entities.iter_mut().filter(|e| e.kind == "mention") {
        match e.value.as_deref() {
            Some("all") => all = true,
            Some(group) if jid::kind(group) == ChatKind::Group => {
                let mut mention = wa::GroupMention::default();
                mention.group_jid = Some(group.to_string());
                mention.group_subject = Some(shared.chat_name(group));
                if !groups.contains(&mention) {
                    groups.push(mention);
                }
            }
            Some(person) => {
                e.value = address_in(shared, chat, person);
                named.extend(e.value.clone().filter(|address| !named.contains(address)));
            }
            None => {}
        }
    }
    let quoted = match &options.reply_to {
        Some(id) => quote(shared, options.reply_chat.as_deref().unwrap_or(chat), id, chat)?,
        None => None,
    };
    let text = to_marks(body, &entities);
    if quoted.is_none() && named.is_empty() && groups.is_empty() && !all {
        return Ok((text, None));
    }
    let mut context = quoted.unwrap_or_default();
    context.mentioned_jid = named;
    context.group_mentions = groups;
    context.non_jid_mentions = all.then_some(1);
    Ok((text, Some(context)))
}

/// The address of a person in a chat: groups know their members by one of the
/// two that each has, and a mention of the other tells nobody.
fn address_in(shared: &Shared, chat: &str, person: &str) -> Option<String> {
    let known = shared.canonical(&jid::parse(person)?);
    let hidden = check("reading a group", shared.store.addressing(chat)) == Some(true);
    Some(shared.store.lid_of(&known).filter(|_| hidden).unwrap_or(known))
}

/// What makes a message to `target` an answer to `id`, a message of `chat`.
pub fn quote(shared: &Shared, chat: &str, id: &str, target: &str) -> Result<Option<wa::ContextInfo>> {
    let Some(entry) = shared.store.entry(chat, id)? else { return Ok(None) };
    // Of an old message only what is shown of it was kept.
    let shown = || {
        let m = shared.host.get_message(&shared.account, chat, id)?;
        Some(wa::Message::text(match m.content {
            Content::Text { body } => to_marks(&body, &m.entities),
            other => other.preview(),
        }))
    };
    let kept = shared.store.message(chat, id).ok().flatten();
    let Some(quoted) = kept.or_else(shown) else { return Ok(None) };
    let address = |id: &str| jid::parse(id).with_context(|| format!("not a WhatsApp chat: {id}"));
    let (sender, chat, target) = (address(&entry.sender)?, address(chat)?, address(target)?);
    Ok(Some(build_quote_context_with_info(id, &sender, &chat, &target, &quoted)))
}

/// What goes on either side of a stretch of this kind.
fn mark(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "bold" => "*",
        "italic" => "_",
        "strike" => "~",
        "code" => "`",
        "pre" => "```",
        _ => return None,
    })
}

/// Writes the formatting of a text into it, which is all WhatsApp has for it.
/// What has no mark there stays plain, and so does what the other side would
/// not read as formatted: a part of a word.
pub fn to_marks(body: &str, entities: &[TextEntity]) -> String {
    let chars: Vec<char> = body.chars().collect();
    let within = |e: &TextEntity| {
        let start = (e.start as usize).min(chars.len());
        start..(start + e.len as usize).min(chars.len())
    };
    let written = |r: &Range<usize>| chars[r.clone()].iter().collect::<String>();
    let mut people: HashMap<usize, (usize, String)> = HashMap::new();
    let mut after: HashMap<usize, String> = HashMap::new();
    let mut quoted: HashSet<usize> = HashSet::new();
    for e in entities {
        let (place, value) = (within(e), e.value.as_deref().unwrap_or_default());
        match e.kind.as_str() {
            _ if place.is_empty() => {}
            "quote" => quoted.extend(place.filter(|at| *at == 0 || chars[at - 1] == '\n')),
            "link" if !value.is_empty() && !same_address(&written(&place), value) => {
                after.insert(place.end, format!(" ({value})"));
            }
            "mention" => {
                if let Some(who) = jid::parse(value) {
                    // A group is written with its whole address.
                    let address = if jid::kind(value) == ChatKind::Group { value } else { who.user_base() };
                    people.insert(place.start, (place.end, format!("@{address}")));
                }
            }
            _ => {}
        }
    }

    // Whatever is around something else first.
    let mut order: Vec<&TextEntity> = entities.iter().collect();
    order.sort_by_key(|e| (e.start, Reverse(e.len)));
    let mut marked: Vec<(Range<usize>, &str)> = Vec::new();
    for e in order {
        let Some(mark) = mark(&e.kind) else { continue };
        // A mark does not reach over the end of a line, but for a block.
        for place in if e.kind == "pre" { vec![within(e)] } else { lines(&chars, within(e)) } {
            let Some(place) = whole_words(&chars, place) else { continue };
            let in_the_way = marked.iter().any(|(other, kind)| {
                overlap(other, &place) && (kind.starts_with('`') || !holds(other, &place))
            });
            let cuts = |at: usize| people.iter().any(|(start, (end, _))| *start < at && at < *end);
            if !in_the_way && !cuts(place.start) && !cuts(place.end) {
                marked.push((place, mark));
            }
        }
    }

    let mut out = String::with_capacity(body.len());
    let mut at = 0;
    loop {
        out.extend(marked.iter().rev().filter(|(place, _)| place.end == at).map(|(_, mark)| *mark));
        out.extend(after.get(&at).map(String::as_str));
        if at == chars.len() {
            return out;
        }
        if quoted.contains(&at) {
            out.push_str("> ");
        }
        out.extend(marked.iter().filter(|(place, _)| place.start == at).map(|(_, mark)| *mark));
        match people.get(&at) {
            Some((end, person)) => {
                out.push_str(person);
                at = *end;
            }
            None => {
                out.push(chars[at]);
                at += 1;
            }
        }
    }
}

/// The formatting of a text that was changed without a word about it: it stays
/// on what is still there, and goes with whatever was changed inside it.
pub fn carried(before: &str, entities: &[TextEntity], after: &str) -> Vec<TextEntity> {
    let (old, new): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
    let front = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let back = old[front..].iter().rev().zip(new[front..].iter().rev()).take_while(|(a, b)| a == b).count();
    // Where the part that was changed ends in the one and in the other.
    let (old_end, new_end) = (old.len() - back, new.len() - back);
    let place = |e: &TextEntity| {
        let (start, end) = (e.start as usize, e.start as usize + e.len as usize);
        let named = e.kind == "mention";
        if start >= end || end > old.len() {
            return None;
        }
        if end <= front {
            // A word that got more letters has them formatted like the rest.
            let more = if end == front && !named { &new[front..new_end] } else { &[] };
            let more = more.iter().take_while(|c| c.is_alphanumeric() && new[end - 1].is_alphanumeric()).count();
            return Some(start..end + more);
        }
        if start >= old_end {
            let place = start - old_end + new_end..end - old_end + new_end;
            let more = if start == old_end && !named { &new[front..new_end] } else { &[] };
            let more = more.iter().rev().take_while(|c| c.is_alphanumeric() && new[new_end].is_alphanumeric()).count();
            return Some(place.start - more..place.end);
        }
        // More than one place was changed, and these words are between them.
        let words = &old[start..end];
        if let (Some(_), Some(at)) = (only(&old, words), only(&new, words)) {
            return Some(at..at + words.len());
        }
        let around = !named && start <= front && end >= old_end;
        // Of something else in its place there is nothing to keep.
        let left = front.saturating_sub(start) + end.saturating_sub(old_end);
        (around && 2 * left >= words.len()).then(|| start..end - old_end + new_end)
    };
    let moved = |e: &TextEntity| {
        let place = place(e)?;
        Some(TextEntity { start: place.start as u32, len: place.len() as u32, ..e.clone() })
    };
    entities.iter().filter_map(moved).collect()
}

/// Where some words stand in a text by themselves, when that is in one place.
fn only(text: &[char], words: &[char]) -> Option<usize> {
    let letter = |at: Option<usize>| at.and_then(|at| text.get(at)).is_some_and(|c| c.is_alphanumeric());
    let alone = |at: usize| !letter(at.checked_sub(1)) && !letter(Some(at + words.len()));
    let mut places = text.windows(words.len()).enumerate().filter(|(at, part)| *part == words && alone(*at));
    let place = places.next()?.0;
    places.next().is_none().then_some(place)
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn holds(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// The parts of a stretch that are on one line each.
fn lines(chars: &[char], place: Range<usize>) -> Vec<Range<usize>> {
    let mut start = place.start;
    let mut found = Vec::new();
    for line in chars[place].split(|c| *c == '\n') {
        found.push(start..start + line.len());
        start += line.len() + 1;
    }
    found
}

/// A stretch without the spaces at its ends, if it has only whole words.
fn whole_words(chars: &[char], place: Range<usize>) -> Option<Range<usize>> {
    let inside = &chars[place.clone()];
    let start = place.start + inside.iter().position(|c| !c.is_whitespace())?;
    let end = place.start + inside.iter().rposition(|c| !c.is_whitespace())? + 1;
    let letter = |at: Option<usize>| at.and_then(|at| chars.get(at)).is_some_and(|c| c.is_alphanumeric());
    (!letter(start.checked_sub(1)) && !letter(Some(end))).then_some(start..end)
}

/// Whether a text already says where its link goes.
fn same_address(text: &str, address: &str) -> bool {
    let bare = |s: &str| {
        let s = s.trim();
        let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
        s.trim_end_matches('/').to_lowercase()
    };
    bare(text) == bare(address)
}

// What the tries to send one message share

/// What `Token::extra` holds. The file has its key in it, so none of this is
/// ever printed.
#[derive(Default)]
pub struct Kept {
    /// When a file was uploaded, and a message that carries it.
    pub file: Option<(Timestamp, wa::Message)>,
    /// The message as it left, and the file it was made of.
    pub sent: Option<(wa::Message, Option<String>)>,
}

impl Kept {
    pub fn of(token: &Token) -> Self {
        let value: serde_json::Value =
            token.extra.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
        let message = |name: &str| {
            let bytes = STANDARD.decode(value[name]["message"].as_str()?).ok()?;
            codec::message_decode(&bytes).ok()
        };
        Kept {
            file: value["file"]["made"].as_i64().zip(message("file")),
            sent: message("sent").map(|m| (m, value["sent"]["path"].as_str().map(str::to_string))),
        }
    }

    pub fn encode(&self) -> String {
        let text = |m: &wa::Message| STANDARD.encode(codec::message_to_vec(m));
        let mut value = serde_json::Map::new();
        if let Some((made, message)) = &self.file {
            value.insert("file".into(), serde_json::json!({ "made": made, "message": text(message) }));
        }
        if let Some((message, path)) = &self.sent {
            value.insert("sent".into(), serde_json::json!({ "message": text(message), "path": path }));
        }
        serde_json::Value::Object(value).to_string()
    }

    /// The uploaded file, unless the server may have dropped it.
    pub fn fresh_file(&self) -> Option<wa::Message> {
        self.file.as_ref().filter(|(made, _)| now_ms() - made < UPLOAD_LASTS).map(|(_, message)| message.clone())
    }
}

/// A local id for what the service did not give one. Nothing in the service
/// goes by it.
pub fn made_up_id() -> String {
    new_secret()[..16].iter().fold(String::from(MADE_UP), |id, b| format!("{id}{b:02x}"))
}

const MADE_UP: &str = "own-";

/// The local id, when the service knows a message by it.
fn known_by(local: &str) -> Option<&str> {
    Some(local).filter(|id| !id.starts_with(MADE_UP))
}

// What the server says of it

/// Waits for what the server says of one message. Nobody waits any more when
/// this is gone.
pub struct Answer<'a> {
    shared: &'a Shared,
    id: String,
    said: oneshot::Receiver<Option<String>>,
}

impl Answer<'_> {
    /// `Some(None)` when the server has the message, `Some` of its code when it
    /// refuses it, and `None` when it says nothing or the connection went.
    pub async fn wait(mut self) -> Option<Option<String>> {
        tokio::time::timeout(ANSWER_WITHIN, &mut self.said).await.ok()?.ok()
    }
}

impl Drop for Answer<'_> {
    fn drop(&mut self) {
        lock(&self.shared.acks).remove(&self.id);
    }
}

impl Shared {
    /// The tries to send one message go one after another, and so do its
    /// upload ahead of time and its sending.
    pub async fn turn(&self, local: &str) -> OwnedMutexGuard<()> {
        let mine = {
            let mut turns = lock(&self.turns);
            turns.retain(|_, turn| turn.strong_count() > 0);
            turns.get(local).and_then(Weak::upgrade).unwrap_or_else(|| {
                let turn = Arc::default();
                turns.insert(local.to_string(), Arc::downgrade(&turn));
                turn
            })
        };
        mine.lock_owned().await
    }

    /// Begins to listen for what the server says of a message. The answer can
    /// come before the call that sends it returns.
    pub fn await_answer(&self, id: &str) -> Answer<'_> {
        let (tell, said) = oneshot::channel();
        lock(&self.acks).insert(id.to_string(), tell);
        Answer { shared: self, id: id.to_string(), said }
    }

    /// Hands what the server says of a message to who waits for it, if anybody
    /// does.
    pub fn answer(&self, id: &str, error: Option<&str>) -> bool {
        lock(&self.acks).remove(id).is_some_and(|tell| tell.send(error.map(str::to_string)).is_ok())
    }

    /// The connection is gone, and with it every answer that did not come.
    pub fn end_answers(&self) {
        lock(&self.acks).clear();
    }

    /// Something shows that the server has a message.
    pub fn arrived(self: &Arc<Self>, id: &str) {
        if !self.answer(id, None) {
            self.late_answer(id, None);
        }
    }

    /// Whether this is a message sent from here that the server has not
    /// confirmed.
    pub fn is_on_its_way(&self, id: &str) -> bool {
        check("reading a token", self.store.token_of(id)).is_some_and(|(_, token)| !token.acked)
    }

    /// The server says something of a message that nobody waits for any more.
    pub fn late_answer(self: &Arc<Self>, id: &str, error: Option<&str>) {
        let Some((local, token)) = check("reading a token", self.store.token_of(id)) else { return };
        // After its file was lost, what others say of the old one is no news.
        let Some((message, path)) = Kept::of(&token).sent.filter(|_| !token.acked) else { return };
        let Some(code) = error else {
            self.file_sent(&local, &message, path);
            return self.tell_outcome(&local, &token, None);
        };
        let (shared, failed) = (self.clone(), errors::answered(code, now_ms()));
        self.runtime.spawn(async move {
            let failed = shared.explained(failed).await;
            shared.tell_outcome(&local, &token, Some(failed));
        });
    }

    /// The file of an own message cannot be had: the server lost it, or never
    /// had all of it. The next try uploads it again.
    pub fn file_was_lost(&self, id: &str) {
        let Some((local, token)) = check("reading a token", self.store.token_of(id)) else { return };
        check("saving a token", self.store.token_refused(&local));
        self.tell_outcome(&local, &token, Some(Failure::new(fail::UPLOAD, texts::UPLOAD).into()));
    }

    fn tell_outcome(&self, local: &str, token: &Token, failed: Option<SendFailed>) {
        if let Some(local) = known_by(local) {
            self.host.send_outcome(&self.account, &token.chat, local, Some(&token.id), failed);
        }
    }

    /// Files a message the server has as the account's own, and shows it in
    /// the place of the one that waited.
    pub fn file_sent(&self, local: &str, message: &wa::Message, path: Option<String>) {
        // Read again: the chat may have another address by now.
        let Some(token) = check("reading a token", self.store.known_token(local)) else { return };
        if let Action::Show(mut body) = convert::action(message) {
            if let Content::Media(m) = &mut body.content {
                m.path = path.clone();
            }
            let chat = token.chat.as_str();
            // One that was sent before stays where it is.
            let sent = check("reading a message", self.store.entry(chat, &token.id)).map(|e| e.ts);
            let last = check("reading a chat", self.store.last_ts(chat));
            let entry = Entry {
                chat: chat.to_string(),
                id: token.id.clone(),
                wire_chat: chat.to_string(),
                sender: self.me().pn.unwrap_or_default(),
                from_me: true,
                // A message that came with a later time does not go below it.
                ts: sent.unwrap_or_else(|| last.map_or(now_ms(), |last| now_ms().max(last + 1))),
                proto: body.proto.clone(),
                order: self.order(chat, &token.id),
                secret: convert::secret(message).or(Some(token.secret)),
                kind: Some(body.kind.into()),
                ..Entry::default()
            };
            let added = check("recording a message", self.store.add(std::slice::from_ref(&entry)));
            if let (Some(false), Some(proto)) = (added.first(), &entry.proto) {
                // Sent again: its file has another address now.
                check("recording a message", self.store.set_proto(chat, &token.id, proto));
            }
            // A receipt can overtake the answer to the send.
            let reached = self.store.delivery(chat, &token.id, self.recipients(chat));
            self.update_chat(chat, |_| {});
            let mut m = self.compose(&entry, *body, reached.unwrap_or(Delivery::Sent));
            if let Some(before) = self.host.get_message(&self.account, chat, &token.id) {
                take_over(&mut m, before);
                if let Content::Media(m) = &mut m.content
                    && path.is_some()
                {
                    m.path = path;
                }
            }
            m.replaces = known_by(local).map(str::to_string);
            self.host.upsert_message(m, false);
        }
        check("saving a token", self.store.token_acked(local));
    }

    // When WhatsApp limits the account

    /// Takes note of whether the account may write to new people.
    pub fn saw_restriction(&self, state: &ReachoutTimelock) {
        // Silence says nothing either way.
        let Some(active) = state.is_active else { return };
        let ends = state.time_enforcement_ends.as_deref().and_then(|s| s.parse::<i64>().ok());
        *lock(&self.restricted) = active.then(|| ends.filter(|s| *s > 0).map(|s| s * 1000));
    }

    /// Why nobody new can be written to, while that is so.
    pub fn restriction(&self) -> Option<Failure> {
        let ends = (*lock(&self.restricted))?;
        if ends.is_some_and(|ends| ends <= now_ms()) {
            return None;
        }
        Some(Failure { retry_at: ends, ..Failure::new(fail::ACCOUNT, texts::RESTRICTED) })
    }

    /// Asks the server whether the account may write to new people.
    pub async fn ask_about_restriction(&self) {
        let Ok(client) = self.online() else { return };
        match tokio::time::timeout(RESTRICTION_WITHIN, client.mex().fetch_reachout_timelock()).await {
            Ok(Ok(state)) => self.saw_restriction(&state),
            Ok(Err(e)) => log::info!("[whatsapp] asking whether the account is restricted: {e}"),
            Err(_) => log::info!("[whatsapp] the server does not say whether the account is restricted"),
        }
    }

    /// Whether this would be the first message to somebody.
    pub fn is_first_message(&self, chat: &str) -> bool {
        jid::kind(chat) == ChatKind::Direct
            && !self.is_me(chat)
            && self.host.get_chat(&self.account, chat).is_none()
            && check("reading a chat", self.store.last_ts(chat)).is_none()
    }

    /// Why a message did not go, with what is known of the account. A pause
    /// that the network asks for is one for every message.
    pub async fn explained(self: &Arc<Self>, failed: SendFailed) -> SendFailed {
        match failed.code {
            // The same code tells of a restricted account and of somebody who
            // wants no messages.
            fail::REFUSED_BY_PEER => {
                if self.restriction().is_none() {
                    self.ask_about_restriction().await;
                }
                self.restriction().map_or(failed, SendFailed::from)
            }
            fail::RATE => {
                if let Some(until) = failed.retry_at {
                    self.hold_sends(until);
                }
                failed
            }
            _ => failed,
        }
    }

    /// Tells the service to send nothing until then.
    fn hold_sends(self: &Arc<Self>, until: Timestamp) {
        *lock(&self.held) = Some(until);
        self.host.send_wait(&self.account, Some(until));
        let shared = Arc::downgrade(self);
        self.runtime.spawn(async move {
            let left = (until - now_ms()).max(0).unsigned_abs();
            tokio::time::sleep(Duration::from_millis(left)).await;
            if let Some(shared) = shared.upgrade() {
                shared.release_sends(until);
            }
        });
    }

    /// The pause until then is over: its time came, or a message went out that
    /// left during it. Another one may have begun since, and goes on.
    pub fn release_sends(&self, until: Timestamp) {
        let over = lock(&self.held).take_if(|held| *held == until).is_some();
        if over {
            self.host.send_wait(&self.account, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;

    use super::*;
    use crate::tests::{ANA, ANA_LID, Bench, GROUP, Scratch, bench, bench_in};

    fn entity(kind: &str, start: u32, len: u32) -> TextEntity {
        TextEntity { start, len, kind: kind.into(), ..TextEntity::default() }
    }

    fn to(kind: &str, start: u32, len: u32, value: &str) -> TextEntity {
        TextEntity { value: Some(value.into()), ..entity(kind, start, len) }
    }

    fn text(b: &Bench, chat: &str, body: &str, entities: &[TextEntity], options: &SendOptions) -> wa::Message {
        text_message(&b.shared, chat, body, entities, options).unwrap()
    }

    /// Reads marks as a phone does: only around whole words.
    fn without_marks(text: &str) -> String {
        text.replace("```", "").replace("> ", "").replace(['*', '_', '~', '`'], "")
    }

    #[test]
    fn marks_round_trip() {
        let all = |body: &str, entities: &[TextEntity], want: &str| {
            let marked = to_marks(body, entities);
            assert_eq!(marked, want);
            // Nothing of the text itself is lost or moved.
            assert_eq!(without_marks(&marked), body);
        };
        all("a big day", &[entity("bold", 2, 3)], "a *big* day");
        all("a big day", &[entity("italic", 0, 9)], "_a big day_");
        all("a big day", &[entity("strike", 2, 3), entity("code", 6, 3)], "a ~big~ `day`");
        // Counted in characters, whatever their size in bytes.
        all("ñandú 🎉 sí", &[entity("bold", 6, 1), entity("italic", 8, 2)], "ñandú *🎉* _sí_");
        // One in the other, and two in the same place.
        all("a big day", &[entity("italic", 2, 3), entity("bold", 0, 9)], "*a _big_ day*");
        all("big", &[entity("bold", 0, 3), entity("italic", 0, 3)], "*_big_*");
        // What crosses another one cannot be written.
        all("one two three", &[entity("bold", 0, 7), entity("italic", 4, 9)], "*one two* three");
        // Marks stay outside spaces, and inside a line.
        all("a big day", &[entity("bold", 1, 5)], "a *big* day");
        all("one\ntwo", &[entity("bold", 0, 7)], "*one*\n*two*");
        all("fn a()\n  b", &[entity("pre", 0, 10), entity("bold", 3, 1)], "```fn a()\n  b```");
        all("a\nb\nc", &[entity("quote", 2, 3)], "a\n> b\n> c");
        all("a\nb", &[entity("quote", 0, 3), entity("bold", 0, 1)], "> *a*\n> b");
        // Half a word would show its marks, and these have none.
        all("a birthday", &[entity("bold", 2, 5)], "a birthday");
        all("a big day", &[entity("underline", 2, 3), entity("spoiler", 6, 3)], "a big day");
        // Nothing breaks on what is not there.
        all("day", &[entity("bold", 3, 5), entity("bold", 9, 1), entity("bold", 1, 0)], "day");
        all("   ", &[entity("bold", 0, 3)], "   ");
        all("", &[entity("bold", 0, 0)], "");
        all("day", &[entity("bold", 0, u32::MAX)], "*day*");
    }

    #[test]
    fn formatting_stays_on_what_is_still_there() {
        let bold = |start: u32, len: u32| [entity("bold", start, len)];
        // Changed after it, before it and in it.
        assert_eq!(carried("a big day", &bold(2, 3), "a big day!"), bold(2, 3));
        assert_eq!(carried("a big day", &bold(2, 3), "what a big day"), bold(7, 3));
        assert_eq!(carried("a bg day", &bold(2, 2), "a big day"), bold(2, 3));
        assert_eq!(carried("a bi day", &bold(2, 2), "a big day"), bold(2, 3));
        assert_eq!(carried("a ig day", &bold(2, 2), "a big day"), bold(2, 3));
        assert_eq!(carried("a big day", &bold(0, 9), "a big nice day"), bold(0, 14));
        // Other words beside it are not its own.
        assert_eq!(carried("a big day", &bold(2, 3), "a big big day"), bold(2, 3));
        // Changed at both ends of the text.
        assert_eq!(carried("ah bg day", &bold(3, 2), "oh bg days"), bold(3, 2));
        let named = [to("mention", 3, 4, ANA)];
        assert_eq!(carried("hi @Ana ther", &named, "ho @Ana there"), named);
        // What is not there any more takes its formatting along.
        assert_eq!(carried("a big day", &bold(2, 3), "a fine day"), []);
        assert_eq!(carried("a big day", &bold(2, 3), ""), []);
        assert_eq!(carried("hi @Ana", &named, "hi @Eva"), []);
        assert_eq!(carried("hi @Ana", &named, "hi @An"), []);
        assert_eq!(carried("same", &bold(0, 4), "same"), bold(0, 4));
        assert_eq!(carried("day", &bold(2, 9), "days"), []);
    }

    #[test]
    fn a_link_says_where_it_goes() {
        let link = |body: &str, len: u32, address: &str| to_marks(body, &[to("link", 0, len, address)]);
        assert_eq!(link("here it is", 4, "https://a.org/x"), "here (https://a.org/x) it is");
        assert_eq!(link("a.org/x it is", 7, "https://a.org/x"), "a.org/x it is");
        assert_eq!(link("https://a.org", 13, "https://a.org/"), "https://a.org");
        let both = [to("link", 0, 4, "https://a.org"), entity("bold", 0, 4)];
        assert_eq!(to_marks("here it is", &both), "*here* (https://a.org) it is");
    }

    #[tokio::test]
    async fn mentions_use_the_groups_addresses() {
        let b = bench();
        b.shared.learn_lid(ANA_LID, ANA);
        let luis = "34600999888@s.whatsapp.net";
        let named = [to("mention", 3, 4, ANA), to("mention", 12, 5, luis), to("mention", 3, 4, "nobody at all")];
        let mentions = |chat: &str| {
            let m = text(&b, chat, "hi @Ana and @Luis", &named[..2], &SendOptions::default());
            let context = m.context_info().unwrap().clone();
            assert!(context.non_jid_mentions.is_none() && context.stanza_id.is_none());
            (m.text_content().unwrap().to_string(), context.mentioned_jid)
        };
        let phones = ("hi @34600111222 and @34600999888".to_string(), vec![ANA.to_string(), luis.to_string()]);
        // Nothing is known of the group yet, or it goes by phone numbers.
        assert_eq!(mentions(GROUP), phones);
        b.shared.store.set_addressing(GROUP, false).unwrap();
        assert_eq!(mentions(GROUP), phones);
        // One with hidden numbers takes the other address of who has one here.
        b.shared.store.set_addressing(GROUP, true).unwrap();
        let hidden = ("hi @99887766 and @34600999888".to_string(), vec![ANA_LID.to_string(), luis.to_string()]);
        assert_eq!(mentions(GROUP), hidden);
        // What names nobody stays as it was written.
        let m = text(&b, GROUP, "hi @Ana", &named[2..], &SendOptions::default());
        assert_eq!(m.conversation.as_deref(), Some("hi @Ana"));

        // Everybody at once has no address.
        let m = text(&b, GROUP, "@all come", &[to("mention", 0, 4, "all")], &SendOptions::default());
        let context = m.context_info().unwrap();
        assert_eq!((context.non_jid_mentions, context.mentioned_jid.len()), (Some(1), 0));
        assert_eq!(m.text_content(), Some("@all come"));
        // And a mark goes around a name, not into it.
        let marked = [to("mention", 3, 4, ANA), entity("bold", 3, 4), entity("italic", 5, 2)];
        let m = text(&b, ANA, "hi @Ana", &marked, &SendOptions::default());
        assert_eq!(m.text_content(), Some("hi *@34600111222*"));
    }

    #[tokio::test]
    async fn plain_text_is_a_conversation() {
        let b = bench();
        let m = text(&b, ANA, "a big day", &[entity("bold", 2, 3)], &SendOptions::default());
        assert_eq!(m.conversation.as_deref(), Some("a *big* day"));
        assert!(m.extended_text_message.is_unset());
        // An answer to something nobody knows is no answer.
        let options = SendOptions { reply_to: Some("nothing".into()), ..SendOptions::default() };
        assert!(text(&b, ANA, "hi", &[], &options).conversation.is_some());
        // Messages that disappear need a place for their time.
        b.shared.store.set_timer(ANA, 86_400).unwrap();
        let m = text(&b, ANA, "hi", &[], &SendOptions::default());
        assert!(m.conversation.is_none());
        assert_eq!(m.extended_text_message.as_option().unwrap().text.as_deref(), Some("hi"));

        let long = |n: usize| text_message(&b.shared, GROUP, &"ñ".repeat(n), &[], &SendOptions::default());
        assert!(long(LONGEST).is_ok());
        let why = long(LONGEST + 1).unwrap_err().downcast::<SendFailed>().unwrap();
        assert_eq!((why.code, why.detail.as_deref()), (fail::TOO_LONG, Some(texts::TOO_LONG)));
    }

    #[tokio::test]
    async fn a_reply_quotes_a_text() {
        let b = bench();
        b.receive("Q1", GROUP, ANA, None, &wa::Message::text("where?"));
        let options = SendOptions { reply_to: Some("Q1".into()), ..SendOptions::default() };
        let m = text(&b, GROUP, "here", &[], &options);
        let context = m.context_info().unwrap();
        assert_eq!((context.stanza_id.as_deref(), context.participant.as_deref()), (Some("Q1"), Some(ANA)));
        assert_eq!(context.quoted_message.as_option().unwrap().text_content(), Some("where?"));
        assert!(context.remote_jid.is_none() && context.mentioned_jid.is_empty());
        assert_eq!(m.text_content(), Some("here"));
    }

    #[tokio::test]
    async fn a_private_answer_names_the_group() {
        let b = bench();
        b.receive("Q1", GROUP, ANA, None, &wa::Message::text("where?"));
        let reply_to = Some("Q1".to_string());
        let options = SendOptions { reply_to, reply_chat: Some(GROUP.into()), ..SendOptions::default() };
        let m = text(&b, ANA, "just for you", &[], &options);
        let context = m.context_info().unwrap();
        assert_eq!((context.stanza_id.as_deref(), context.remote_jid.as_deref()), (Some("Q1"), Some(GROUP)));
        assert_eq!(context.participant.as_deref(), Some(ANA));
        assert_eq!(context.quoted_message.as_option().unwrap().text_content(), Some("where?"));
    }

    #[test]
    fn what_a_token_keeps_can_be_read_again() {
        let token = |extra: Option<String>| Token { extra, ..blank() };
        let file = wa::Message::text("a file");
        let kept = Kept {
            file: Some((now_ms(), file.clone())),
            sent: Some((wa::Message::text("with words"), Some("/a/b.jpg".into()))),
        };
        let read = Kept::of(&token(Some(kept.encode())));
        assert_eq!(read.fresh_file(), Some(file.clone()));
        assert_eq!(read.sent, kept.sent);
        // The server does not keep it for ever.
        let old = Kept { file: Some((now_ms() - UPLOAD_LASTS, file)), sent: None };
        let read = Kept::of(&token(Some(old.encode())));
        assert!(read.file.is_some() && read.fresh_file().is_none() && read.sent.is_none());
        for nothing in [None, Some(String::new()), Some("[1]".into())] {
            let read = Kept::of(&token(nothing));
            assert!(read.file.is_none() && read.sent.is_none());
        }
    }

    fn blank() -> Token {
        Token { chat: ANA.into(), id: "T".into(), secret: [0; 32], acked: false, extra: None }
    }

    #[tokio::test]
    async fn what_is_sent_again_keeps_its_new_address() {
        let b = bench();
        token(&b, "local-1", "T1");
        for address in ["/old", "/new"] {
            b.shared.file_sent("local-1", &crate::parts::tests::photo(40, 20, address), None);
            let kept = b.shared.store.message(ANA, "T1").unwrap().unwrap();
            assert_eq!(kept.image_message.as_option().unwrap().direct_path.as_deref(), Some(address));
        }
        assert_eq!(crate::tests::listed(&b, ANA), ["T1"]);
    }

    #[tokio::test]
    async fn what_is_sent_again_stays_where_it_is() {
        let b = bench();
        token(&b, "local-1", "T1");
        let sent = crate::parts::tests::photo(40, 20, "/old");
        b.shared.file_sent("local-1", &sent, Some("/pictures/a.jpg".into()));
        b.shared.reaction(ANA, "T1", ANA, "👍", 1);
        let mut before = b.message(ANA, "T1");
        (before.starred, before.pinned, before.kept) = (true, true, true);
        b.host.upsert_message(before.clone(), false);
        b.receive("A1", ANA, ANA, None, &wa::Message::text("nice"));
        tokio::time::sleep(Duration::from_millis(5)).await;
        // From the file it was sent from, and when nobody says which it was.
        for path in [Some("/pictures/b.jpg"), None] {
            b.shared.file_sent("local-1", &sent, path.map(str::to_string));
            let Content::Media(file) = &mut before.content else { panic!("not a file") };
            file.path = Some("/pictures/b.jpg".into());
            assert_eq!(b.message(ANA, "T1"), before);
            assert_eq!(b.shared.store.entry(ANA, "T1").unwrap().unwrap().ts, before.ts);
        }
    }

    fn token(b: &Bench, local: &str, id: &str) -> Token {
        b.shared.store.token(local, ANA, now_ms(), || (id.to_string(), [3; 32])).unwrap()
    }

    #[tokio::test]
    async fn tokens_survive_a_restart() {
        let dir = Scratch::new("tokens");
        let file = dir.path().join("index.db");
        let open = || crate::store::SideStore::open(&file).unwrap();
        let now = now_ms();
        let first = open().token("local-1", ANA, now, || ("T1".into(), [3; 32])).unwrap();
        let store = open();
        let again = store.token("local-1", ANA, now, || panic!("a second id for the same message")).unwrap();
        assert_eq!((&again, again.id.as_str()), (&first, "T1"));
        assert_eq!(store.token_of("T1").unwrap().unwrap().0, "local-1");
        store.token_acked("local-1").unwrap();
        assert!(open().known_token("local-1").unwrap().unwrap().acked);
        // A week later nobody tries again.
        store.drop_tokens(now + 1).unwrap();
        assert!(open().known_token("local-1").unwrap().is_none());
    }

    #[tokio::test]
    async fn the_waiter_is_always_removed() {
        let b = bench();
        let waiting = || lock(&b.shared.acks).len();
        let answer = b.shared.await_answer("T1");
        assert_eq!(waiting(), 1);
        drop(answer);
        assert_eq!(waiting(), 0);
        // Answered, not answered in time, and without a connection.
        let answer = b.shared.await_answer("T1");
        assert!(b.shared.answer("T1", Some("403")) && !b.shared.answer("T1", None));
        assert_eq!((answer.wait().await, waiting()), (Some(Some("403".into())), 0));
        assert_eq!((b.shared.await_answer("T1").wait().await, waiting()), (None, 0));
        let answer = b.shared.await_answer("T1");
        b.shared.end_answers();
        let began = std::time::Instant::now();
        assert_eq!((answer.wait().await, waiting()), (None, 0));
        assert!(began.elapsed() < ANSWER_WITHIN);
    }

    #[tokio::test]
    async fn own_row_is_never_above_the_last() {
        let b = bench();
        // Her clock, or the server's, is ahead of this one.
        let ahead = now_ms() / 1000 + 90;
        let mut info = crate::tests::envelope("A1", ANA, ANA, None);
        info.timestamp = whatsapp_rust::wacore::time::from_secs(ahead).unwrap();
        b.shared.on_message(&wa::Message::text("from the future"), &info, None);
        for (local, id) in [("local-1", "T1"), ("local-2", "T2")] {
            token(&b, local, id);
            b.shared.file_sent(local, &wa::Message::text(id), None);
        }
        assert_eq!(crate::tests::listed(&b, ANA), ["A1", "T1", "T2"]);
        assert_eq!((b.message(ANA, "T1").ts, b.message(ANA, "T2").ts), (ahead * 1000 + 1, ahead * 1000 + 2));
        // As a rule it has the time of now.
        b.shared.store.token("local-3", GROUP, now_ms(), || ("T3".into(), [3; 32])).unwrap();
        b.shared.file_sent("local-3", &wa::Message::text("T3"), None);
        assert!((now_ms() - b.message(GROUP, "T3").ts).abs() < 60_000);
    }

    fn lock_until(active: Option<bool>, ends: Option<i64>) -> ReachoutTimelock {
        let mut state = ReachoutTimelock::default();
        state.is_active = active;
        state.time_enforcement_ends = ends.map(|s| s.to_string());
        state
    }

    #[tokio::test]
    async fn the_date_is_in_its_field() {
        let b = bench();
        assert!(b.shared.restriction().is_none());
        let ends = now_ms() / 1000 + 3600;
        b.shared.saw_restriction(&lock_until(Some(true), Some(ends)));
        let why = SendFailed::from(b.shared.restriction().unwrap());
        assert_eq!((why.code, why.retry_at), (fail::ACCOUNT, Some(ends * 1000)));
        assert_eq!(why.detail.as_deref(), Some(texts::RESTRICTED));
        // The server not saying it takes nothing back.
        b.shared.saw_restriction(&lock_until(None, None));
        assert!(b.shared.restriction().is_some());
        for ends in [None, Some(0)] {
            b.shared.saw_restriction(&lock_until(Some(true), ends));
            assert_eq!(b.shared.restriction().unwrap().retry_at, None);
        }
        // It ends by itself, or because the server says so.
        b.shared.saw_restriction(&lock_until(Some(true), Some(now_ms() / 1000 - 1)));
        assert!(b.shared.restriction().is_none());
        b.shared.saw_restriction(&lock_until(Some(true), Some(ends)));
        b.shared.saw_restriction(&lock_until(Some(false), None));
        assert!(b.shared.restriction().is_none());
    }

    #[tokio::test]
    async fn a_wait_is_told_and_cleared() {
        let b = bench();
        let rate = |left: i64| SendFailed { code: fail::RATE, detail: None, retry_at: Some(now_ms() + left) };
        let failed = b.shared.explained(rate(60_000)).await;
        let until = failed.retry_at.unwrap();
        assert_eq!(*lock(&b.host.waits), [Some(until)]);
        // A message that goes out ends it, once.
        b.shared.release_sends(until);
        b.shared.release_sends(until);
        assert_eq!(*lock(&b.host.waits), [Some(until), None]);

        // Or its time does; that of an earlier one does not end a later one.
        lock(&b.host.waits).clear();
        b.shared.explained(rate(40)).await;
        let later = b.shared.explained(rate(200)).await.retry_at;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(lock(&b.host.waits)[1..], [later]);
        for _ in 0..200 {
            if lock(&b.host.waits).len() == 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(lock(&b.host.waits).last(), Some(&None));
    }

    #[tokio::test]
    async fn turns_are_kept_per_message() {
        let b = bench_in("");
        let first = b.shared.turn("local-1").await;
        // Another one does not wait for it.
        drop(b.shared.turn("local-2").await);
        let blocked = tokio::time::timeout(Duration::from_millis(20), b.shared.turn("local-1")).await;
        assert!(blocked.is_err());
        drop(first);
        drop(b.shared.turn("local-1").await);
        drop(b.shared.turn("local-3").await);
        assert_eq!(lock(&b.shared.turns).len(), 1);
    }
}
