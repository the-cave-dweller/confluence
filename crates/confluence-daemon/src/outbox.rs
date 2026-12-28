//! What is to be sent. It is written down before it is tried, leaves in the
//! order it was written, waits when there is no connection or when its network
//! asks for that, goes by itself after it, and says why when it does not go.
//!
//! A row of the store is the truth about each, and its messages are written
//! from it, both with the store at hand. Each chat with something to send has
//! one task, its line, that takes one row after another. What is in the hands
//! of a backend is a flight: it is added and looked at with the store at hand,
//! so that nobody changes a row that is leaving.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{BackendRef, Host, Refused, RetryAfter, SendFailed};
use confluence_core::ipc::{Event, FileSelection};
use confluence_core::model::*;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinHandle;

use crate::chats::BAD_REQUEST;
use crate::hub::copies::NO_STICKER;
use crate::hub::identity::{Origin, is_twin};
use crate::hub::{BEING_SENT, FILE_GONE, Hub, NO_ACCOUNT, NO_CHAT, NO_DELETING, NOT_FAILED, NOT_KEPT, PAUSED, lock, now_ms};
use crate::outgoing;
use crate::rules::{self, say};
use crate::storage;
use crate::store::{LOCAL, Store};
use crate::transfers::{ABORT_PATIENCE, BROKE_OFF, CANCELLED, NO_MESSAGE, UploadEnd};

/// How long after a send failed its message is still recognised by what it says
/// when the network tells of it after all.
const FAILED_ECHO: Duration = Duration::from_secs(300);
/// Longest time between two looks at what waits. The clock of a timer stands
/// still while the device sleeps, and a reason to wait may go without a word.
const NAP: Duration = Duration::from_secs(30);
/// How many files of an account go up before the turn of their messages.
const AHEAD: u32 = 2;
/// Bound concurrent disk copies and conversions even when one selection
/// turns into many independent messages.
static FILE_WORK: Semaphore = Semaphore::const_new(2);
/// How much later than it was written a network may say that a message was sent
/// which looked as if it had not been.
const LATE: Timestamp = 15 * 60_000;
/// Longest id that an interface may give a message.
const LONGEST_ID: usize = 64;

/// The waits of what is to be sent, in milliseconds. Tests have shorter ones.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Timing {
    /// After each of the first tries, and after every further one.
    pub retry: [Timestamp; 4],
    pub then: Timestamp,
    /// After a connection that is there did not work, and after a network asked
    /// to wait without saying how long.
    pub offline: Timestamp,
    pub rate: Timestamp,
    /// Added to every time a network names: its clock is not the one here.
    pub margin: Timestamp,
    /// A send of which nothing is heard for that long is given up.
    pub stall: Timestamp,
    /// Nothing goes by itself that was written longer ago than this.
    pub expire: Timestamp,
    /// How long it is remembered what was sent: it may still be refused.
    pub settle: Timestamp,
    /// How long the other parts of an album have after the first one.
    pub parts: Timestamp,
    /// What waits for less than this keeps the service running.
    pub idle: Timestamp,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            retry: [2_000, 5_000, 15_000, 60_000],
            then: 300_000,
            offline: 5_000,
            rate: 60_000,
            margin: 1_000,
            stall: 300_000,
            expire: 86_400_000,
            settle: 86_400_000,
            parts: 60_000,
            idle: 300_000,
        }
    }
}

impl Timing {
    /// When the next try is after so many.
    fn next_try(&self, attempts: u32, now: Timestamp) -> Timestamp {
        now + self.retry.get(attempts.max(1) as usize - 1).copied().unwrap_or(self.then)
    }
}

fn millis(ms: Timestamp) -> Duration {
    Duration::from_millis(ms.max(0) as u64)
}

/// A message of an album.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Part {
    /// The id it was made with, by which its backend knows it.
    pub local: String,
    /// The one its network gave it.
    pub remote: Option<String>,
}

/// Something that is to be sent, or that was sent not long ago: one message, or
/// all of an album.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Row {
    pub account: String,
    pub chat: String,
    /// The id its message was made with, or the first of its messages. It stays
    /// the same for every try, and so does what the network knows it by.
    pub local_id: String,
    pub seq: i64,
    /// Nothing for what this version cannot send.
    pub item: Option<Outgoing>,
    pub options: SendOptions,
    /// Of an album.
    pub parts: Vec<Part>,
    /// Where each of its files was before it was made ready to leave. Nothing:
    /// that is still to be done.
    pub origin: Option<Vec<Option<String>>>,
    pub phase: SendPhase,
    /// Name from `model::fail`.
    pub code: String,
    /// What is said in the place of the sentence of that code.
    pub detail: Option<String>,
    pub retry: bool,
    pub attempts: u32,
    pub created: Timestamp,
    pub at: Option<Timestamp>,
    pub remote: Option<String>,
    /// When its network was known to have all of it.
    pub done: Option<Timestamp>,
    pub forward: Option<String>,
    /// It was tried once more after a bridge was down.
    pub again: bool,
}

impl Row {
    pub(crate) fn new(account: &str, chat: &str, local_id: &str, item: Outgoing, options: SendOptions, now: Timestamp) -> Self {
        Row {
            account: account.into(),
            chat: chat.into(),
            local_id: local_id.into(),
            item: Some(item),
            options: SendOptions { local_id: Some(local_id.into()), ..options },
            created: now,
            ..Row::default()
        }
    }

    pub fn state(&self) -> SendState {
        SendState { phase: self.phase, at: self.at, attempts: self.attempts, code: self.code.clone(), retry: self.retry }
    }

    /// What its messages say of why they did not go.
    fn error(&self) -> Option<String> {
        let said = || self.detail.clone().unwrap_or_else(|| sentence(&self.code).to_string());
        (self.phase == SendPhase::Failed).then(said)
    }

    /// The ids its messages were made with, in their order.
    fn locals(&self) -> Vec<&str> {
        match self.parts.is_empty() {
            true => vec![&self.local_id],
            false => self.parts.iter().map(|part| part.local.as_str()).collect(),
        }
    }

    /// The ids they have now.
    fn names(&self) -> Vec<&str> {
        match self.parts.is_empty() {
            true => vec![self.remote.as_deref().unwrap_or(&self.local_id)],
            false => self.parts.iter().map(|part| part.remote.as_deref().unwrap_or(&part.local)).collect(),
        }
    }

    /// The id that the message `id` has now, whichever of its two that is.
    fn name_of(&self, id: &str) -> Option<&str> {
        let at = self.locals().iter().position(|local| *local == id).or_else(|| self.names().iter().position(|name| *name == id))?;
        self.names().get(at).copied()
    }

    /// Notes that the message `old` has another id. No, when there is none.
    pub fn is_named(&mut self, old: &str, new: &str) -> bool {
        let is_it = |local: &str, remote: &Option<String>| local == old || remote.as_deref() == Some(old);
        if self.parts.is_empty() {
            let known = is_it(&self.local_id, &self.remote);
            if known {
                self.remote = Some(new.into());
            }
            return known;
        }
        let Some(at) = self.parts.iter().position(|part| is_it(&part.local, &part.remote)) else { return false };
        self.parts[at].remote = Some(new.into());
        if at == 0 {
            self.remote = Some(new.into());
        }
        true
    }

    /// Whether its network has given every message of it an id.
    pub fn is_whole(&self) -> bool {
        if self.parts.is_empty() { self.remote.is_some() } else { self.parts.iter().all(|part| part.remote.is_some()) }
    }

    /// The files it carries, each with the id its message was made with.
    pub(crate) fn files(&self) -> Vec<(&str, &OutgoingMedia)> {
        let files: &[OutgoingMedia] = match &self.item {
            Some(Outgoing::Media(media)) => std::slice::from_ref(media),
            Some(Outgoing::Album { items }) => items,
            _ => &[],
        };
        self.locals().into_iter().zip(files).collect()
    }

    fn file_mut(&mut self, at: usize) -> Option<&mut OutgoingMedia> {
        match &mut self.item {
            Some(Outgoing::Media(media)) if at == 0 => Some(media),
            Some(Outgoing::Album { items }) => items.get_mut(at),
            _ => None,
        }
    }

    fn has_files(&self) -> bool {
        match &self.item {
            Some(Outgoing::Media(_)) => true,
            Some(Outgoing::Album { items }) => !items.is_empty(),
            _ => false,
        }
    }

    fn lacks_a_file(&self) -> bool {
        self.files().iter().any(|(_, file)| !Path::new(&file.path).is_file())
    }

    fn fail(&mut self, code: &str, detail: Option<String>, retry: bool) {
        (self.phase, self.at, self.code, self.detail, self.retry) = (SendPhase::Failed, None, code.into(), detail, retry);
    }

    fn wait(&mut self, code: &str, at: Option<Timestamp>) {
        (self.phase, self.at, self.code, self.detail, self.retry) = (SendPhase::Waiting, at, code.into(), None, false);
    }

    fn go(&mut self, phase: SendPhase) {
        (self.phase, self.at, self.code, self.detail, self.retry) = (phase, None, String::new(), None, false);
    }
}

/// What a line does with its next row.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Gate {
    /// There is nobody to send it any more.
    End,
    Hold { code: &'static str, at: Option<Timestamp> },
    Fail { code: &'static str, detail: Option<&'static str>, retry: bool },
    Go,
}

/// Whether a row may leave now. The first reason not to counts.
pub fn gate(row: &Row, account: Option<&Account>, chat: Option<&Chat>, paused: bool, now: Timestamp, timing: &Timing) -> Gate {
    let Some(account) = account else { return Gate::End };
    let hold = |code, at| Gate::Hold { code, at };
    let fail = |code, detail| Gate::Fail { code, detail, retry: can_retry(code) };
    if now >= row.created + timing.expire {
        return fail(fail::EXPIRED, None);
    }
    let bridge_was_down = row.phase == SendPhase::Waiting && row.code == fail::BRIDGE_DOWN;
    match account.state {
        AccountState::NeedsLogin if !paused => return hold(fail::ACCOUNT, None),
        AccountState::Online if !paused => {}
        // What it waits for besides that is not forgotten.
        _ => return hold(if bridge_was_down { fail::BRIDGE_DOWN } else { fail::OFFLINE }, None),
    }
    if let Some(reason) = chat.and_then(|chat| rules::closed(chat, now)) {
        match reason {
            "bridge" => return hold(fail::BRIDGE_DOWN, None),
            "bot_not_started" if row.item.as_ref().is_some_and(rules::is_start) => {}
            "phone_only" => return fail(fail::NOT_ALLOWED, Some(say::PHONE_ONLY)),
            "not_member" => return fail(fail::NOT_MEMBER, None),
            "blocked" => return fail(fail::BLOCKED, None),
            "deleted_account" => return fail(fail::CHAT_GONE, None),
            "needs_plan" => return fail(fail::NEEDS_PLAN, None),
            _ => return fail(fail::NOT_ALLOWED, None),
        }
    }
    if chat.is_some_and(|chat| matches!(chat.membership, Membership::Left | Membership::Removed | Membership::Banned)) {
        return fail(fail::NOT_MEMBER, None);
    }
    if let Some(until) = account.send_wait.filter(|until| *until > now) {
        return hold(fail::RATE, Some(until + timing.margin));
    }
    if let Some(next) = chat.and_then(|chat| chat.limits.as_ref()).and_then(|limits| limits.next_send).filter(|next| *next > now) {
        return hold(fail::SLOW_MODE, Some(next + timing.margin));
    }
    if let Some(at) = row.at.filter(|at| *at > now) {
        return hold(code_named(&row.code), Some(at));
    }
    if bridge_was_down
        && let Some(network) = chat.and_then(|chat| chat.network.as_ref())
        && account.bridges.iter().any(|bridge| bridge.network == *network && !bridge.connected)
    {
        return hold(fail::BRIDGE_DOWN, None);
    }
    if row.item.is_none() {
        return Gate::Fail { code: fail::OTHER, detail: None, retry: false };
    }
    if row.lacks_a_file() {
        return fail(fail::FILE_MISSING, None);
    }
    Gate::Go
}

/// Every name in `model::fail`.
pub const CODES: [&str; 22] = [
    fail::OFFLINE,
    fail::UNCONFIRMED,
    fail::RATE,
    fail::SLOW_MODE,
    fail::BRIDGE_DOWN,
    fail::ENCRYPTION,
    fail::UPLOAD,
    fail::NOT_ALLOWED,
    fail::KIND_NOT_ALLOWED,
    fail::NOT_MEMBER,
    fail::REFUSED_BY_PEER,
    fail::BLOCKED,
    fail::CHAT_GONE,
    fail::TOO_LONG,
    fail::TOO_LARGE,
    fail::BAD_MEDIA,
    fail::FILE_MISSING,
    fail::NEEDS_PLAN,
    fail::ACCOUNT,
    fail::BRIDGE_REFUSED,
    fail::EXPIRED,
    fail::OTHER,
];

/// The name itself, for one that was read from the store.
fn code_named(code: &str) -> &'static str {
    CODES.iter().find(|known| **known == code).copied().unwrap_or(fail::OTHER)
}

/// Whether the user trying again can help.
fn can_retry(code: &str) -> bool {
    !matches!(code, fail::CHAT_GONE | fail::ACCOUNT | fail::NEEDS_PLAN)
}

/// Why a message was not sent, in a sentence for the user.
pub fn sentence(code: &str) -> &'static str {
    match code {
        fail::OFFLINE => "No connection",
        fail::UNCONFIRMED => "The network did not confirm it. It may have arrived",
        fail::RATE => "The network asks to wait before sending more",
        fail::SLOW_MODE => "This group has slow mode",
        fail::BRIDGE_DOWN => "The bridge is not connected",
        fail::ENCRYPTION => "Could not encrypt it for every device",
        fail::UPLOAD => "The file could not be uploaded",
        fail::NOT_ALLOWED => say::NOT_ALLOWED,
        fail::KIND_NOT_ALLOWED => "This kind of message is not allowed here",
        fail::NOT_MEMBER => say::NOT_MEMBER,
        fail::REFUSED_BY_PEER => "The other side does not accept this message",
        fail::BLOCKED => say::BLOCKED,
        fail::CHAT_GONE => say::CHAT_GONE,
        fail::TOO_LONG => "The text is too long",
        fail::TOO_LARGE => say::TOO_LARGE,
        fail::BAD_MEDIA => "The network did not accept this file as media",
        fail::FILE_MISSING => "The file is no longer on this device",
        fail::NEEDS_PLAN => say::NEEDS_PLAN,
        fail::ACCOUNT => "The account is not connected",
        fail::BRIDGE_REFUSED => "The bridge refused the message",
        fail::EXPIRED => "Not sent after a day of trying",
        _ => "Not sent",
    }
}

/// Why a send failed. An error without a name of its own is one of the
/// connection when there is none as the call returns; otherwise the network may
/// have the message.
pub fn reason(error: &anyhow::Error, online: bool) -> SendFailed {
    if let Some(failed) = error.downcast_ref::<SendFailed>() {
        return failed.clone();
    }
    let detail = Some(format!("{error:#}"));
    if let Some(wait) = error.downcast_ref::<RetryAfter>() {
        let after = Timestamp::try_from(wait.0.as_millis()).unwrap_or(Timestamp::MAX / 2).min(Timestamp::MAX / 2);
        return SendFailed { code: fail::RATE, detail, retry_at: Some(now_ms() + after) };
    }
    let code = match () {
        _ if error.is::<Refused>() => fail::NOT_ALLOWED,
        _ if online => fail::UNCONFIRMED,
        _ => fail::OFFLINE,
    };
    SendFailed { code, detail, retry_at: None }
}

/// What becomes of a row that was tried and did not go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// It goes by itself: at that time or, without one, when what holds it is
    /// over. A try that never reached the network does not count.
    Wait { at: Option<Timestamp>, counts: bool },
    Fail { retry: bool },
}

/// What is known when a send failed.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    /// Tries made so far.
    pub attempts: u32,
    pub online: bool,
    /// The network takes the same message twice for one.
    pub token: bool,
    /// See `Row::again`.
    pub again: bool,
}

pub fn verdict(failed: &SendFailed, known: Known, now: Timestamp, timing: &Timing) -> Verdict {
    use Verdict::*;
    match failed.code {
        fail::OFFLINE => Wait { at: known.online.then(|| now + timing.offline), counts: false },
        fail::RATE | fail::SLOW_MODE => {
            Wait { at: Some(failed.retry_at.unwrap_or(now + timing.rate) + timing.margin), counts: false }
        }
        fail::UNCONFIRMED | fail::ENCRYPTION | fail::UPLOAD if known.token => {
            Wait { at: Some(timing.next_try(known.attempts, now)), counts: true }
        }
        // Every further try may be another message on the other network.
        fail::BRIDGE_DOWN if !known.again => Wait { at: None, counts: true },
        code => Fail { retry: can_retry(code) },
    }
}

/// What can be sent again of a message that was not sent.
pub fn from_message(m: &Message) -> Option<(Outgoing, SendOptions)> {
    let item = match &m.content {
        Content::Text { body } => Outgoing::Text { body: body.clone(), entities: m.entities.clone() },
        Content::Media(_) => Outgoing::Media(outgoing::file_of(m)?),
        Content::Poll(poll) => {
            let options = poll.options.iter().map(|option| PollOption { text: option.text.clone(), ..PollOption::default() }).collect();
            Outgoing::Poll(Poll { options, closed: false, voters: None, ..poll.clone() })
        }
        Content::Location(place) if place.live_until.is_none() => Outgoing::Location(place.clone()),
        Content::Contacts { contacts } => Outgoing::Contacts { contacts: contacts.clone() },
        Content::Dice { emoji, .. } => Outgoing::Dice { emoji: emoji.clone() },
        Content::Event(event) => Outgoing::Event(event.clone()),
        Content::Checklist(list) => Outgoing::Checklist(list.clone()),
        _ => return None,
    };
    let options = SendOptions {
        reply_to: m.reply_to.clone(),
        quote: m.reply.as_ref().and_then(|reply| reply.quote.clone()),
        reply_chat: m.reply.as_ref().and_then(|reply| reply.chat.clone()),
        silent: m.silent,
        preview: m.preview.clone(),
        ..SendOptions::default()
    };
    Some((item, options))
}

/// Copies a file that is to be sent into `dir`, under its own name, and says
/// where it is then: whoever sent it may delete it, and its name is what the
/// other side sees. What was made to be sent, directly in `made`, is moved
/// there unless it is also `shared` by another message, and what is below that
/// stays where it is.
pub fn keep(source: &Path, dir: &Path, made: &Path, shared: bool) -> Result<PathBuf> {
    if source.starts_with(made) && source.parent() != Some(made) {
        return Ok(source.to_path_buf());
    }
    let name = source.file_name().ok_or_else(|| anyhow!("a file without a name"))?;
    let copy = dir.join(name);
    crate::private_dir(dir);
    if source.parent() == Some(made) && !shared {
        std::fs::rename(source, &copy)?;
    } else if let Err(e) = std::fs::copy(source, &copy) {
        // A part of it is worse than none.
        let _ = std::fs::remove_file(&copy);
        storage::drop_folder_of(&copy);
        return Err(e.into());
    }
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600));
    Ok(copy)
}

/// Whether a text may be cut before that character: not inside of what is drawn
/// as one.
fn begins_one(c: char, before: Option<char>) -> bool {
    use unicode_normalization::char::is_combining_mark;
    let joins = |c: char| c == '\u{200d}';
    // Colours of skin and the letters of tags follow what they change.
    let goes_on = is_combining_mark(c)
        || joins(c)
        || matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}' | '\u{e0100}'..='\u{e01ef}');
    !goes_on && !before.is_some_and(joins)
}

/// Where the first piece of a text ends that has more than `limit` units: at an
/// empty line, else at the end of a line, else between two words, else between
/// two characters. In characters.
fn cut_at(text: &[char], limit: usize) -> usize {
    let mut units = 0;
    let fits = text.iter().take_while(|c| {
        units += c.len_utf16();
        units <= limit
    });
    // A single one that does not fit goes all the same.
    let fits = fits.count().max(1);
    let has_text = |end: &usize| text[..*end].iter().any(|c| !c.is_whitespace());
    let last = |ends: &dyn Fn(usize) -> bool| (1..=fits).rev().filter(|end| ends(*end)).find(has_text);
    let line = |at: usize| text.get(at) == Some(&'\n');
    let flag = |c: Option<&char>| c.is_some_and(|c| matches!(c, '\u{1f1e6}'..='\u{1f1ff}'));
    last(&|end| line(end) && line(end + 1))
        .or_else(|| last(&line))
        .or_else(|| last(&|end| text[end..].first().is_some_and(|c| c.is_whitespace())))
        .or_else(|| {
            last(&|end| {
                let Some(next) = text.get(end) else { return true };
                // Two of these letters are one flag.
                let flags = text[..end].iter().rev().take_while(|c| flag(Some(c))).count();
                begins_one(*next, text.get(end - 1).copied()) && !(flag(Some(next)) && flags % 2 == 1)
            })
        })
        .unwrap_or(fits)
}

/// The pieces that a text leaves in where one message holds no more than
/// `limit` characters, each with its part of the formatting. They are counted as
/// UTF-16 does, which never gives fewer than a network counts.
pub fn split_text(body: &str, entities: &[TextEntity], limit: u32) -> Vec<(String, Vec<TextEntity>)> {
    let limit = limit.max(1) as usize;
    let text: Vec<char> = body.chars().collect();
    let units = |text: &[char]| text.iter().map(|c| c.len_utf16()).sum::<usize>();
    let mut pieces = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let rest = &text[from..];
        let end = if units(rest) <= limit { rest.len() } else { cut_at(rest, limit) };
        let last = from + end == text.len();
        // Only the white space at a cut goes.
        let lead = if pieces.is_empty() { 0 } else { rest[..end].iter().take_while(|c| c.is_whitespace()).count() };
        let trail = if last { 0 } else { rest[lead..end].iter().rev().take_while(|c| c.is_whitespace()).count() };
        let (start, stop) = (from + lead, from + end - trail);
        if start < stop {
            let within = |entity: &TextEntity| {
                let (a, b) = (entity.start as usize, entity.start as usize + entity.len as usize);
                let (a, b) = (a.max(start), b.min(stop));
                (a < b).then(|| TextEntity { start: (a - start) as u32, len: (b - a) as u32, ..entity.clone() })
            };
            pieces.push((text[start..stop].iter().collect(), entities.iter().filter_map(within).collect()));
        }
        from += end;
        while !last && text.get(from).is_some_and(|c| c.is_whitespace()) {
            from += 1;
        }
    }
    if pieces.is_empty() {
        pieces.push((body.to_string(), entities.to_vec()));
    }
    pieces
}

/// Whether an interface may give a message this id.
fn is_good_id(id: &str) -> bool {
    id.len() > LOCAL.len()
        && id.len() <= LONGEST_ID
        && id.starts_with(LOCAL)
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A file as the message that stands for it shows it.
fn shown_as(file: &OutgoingMedia) -> Media {
    let path = Path::new(&file.path);
    let is_sticker = file.kind == MediaKind::Sticker;
    Media {
        kind: file.kind,
        mime: file.mime.clone().unwrap_or_default(),
        file_name: path.file_name().filter(|_| !is_sticker).map(|name| name.to_string_lossy().into_owned()),
        size: std::fs::metadata(path).ok().map(|about| about.len()),
        caption: file.caption.clone(),
        duration_ms: file.duration_ms,
        waveform: file.waveform.clone(),
        path: Some(file.path.clone()),
        quality: file.quality,
        gif: file.gif,
        round: file.round,
        view_once: file.view_once,
        spoiler: file.spoiler,
        motion_path: file.motion_path.clone(),
        width: is_sticker.then_some(512),
        height: is_sticker.then_some(512),
        ..Media::default()
    }
}

/// The messages that stand for something that is to be sent.
pub fn pending(account: &Account, row: &Row, ts: Timestamp) -> Vec<Message> {
    let options = &row.options;
    let reply = (options.quote.is_some() || options.reply_chat.is_some())
        .then(|| ReplyPreview { quote: options.quote.clone(), chat: options.reply_chat.clone(), ..ReplyPreview::default() });
    let message = Message {
        account: row.account.clone(),
        chat: row.chat.clone(),
        id: row.local_id.clone(),
        sender: account.label.clone(),
        sender_name: account.display_name.clone().unwrap_or_default(),
        outgoing: true,
        ts,
        reply_to: options.reply_to.clone(),
        reply,
        preview: options.preview.clone(),
        silent: options.silent,
        status: Delivery::Pending,
        send: Some(row.state()),
        ..Message::default()
    };
    let one = |content: Content| vec![Message { content, ..message.clone() }];
    match &row.item {
        Some(Outgoing::Text { body, entities }) => {
            vec![Message { content: Content::Text { body: body.clone() }, entities: entities.clone(), ..message }]
        }
        Some(Outgoing::Media(_) | Outgoing::Album { .. }) => {
            let album = (!row.parts.is_empty()).then(|| row.local_id.clone());
            let files = row.files().into_iter().enumerate();
            files
                .map(|(at, (local, file))| Message {
                    id: local.into(),
                    ts: ts + at as Timestamp,
                    content: Content::Media(shown_as(file)),
                    entities: file.entities.clone(),
                    album: album.clone(),
                    ..message.clone()
                })
                .collect()
        }
        Some(Outgoing::Poll(poll)) => {
            let options = poll.options.iter().enumerate();
            let options = options.map(|(at, option)| PollOption { id: at.to_string(), text: option.text.clone(), ..PollOption::default() });
            one(Content::Poll(Poll { options: options.collect(), voters: None, closed: false, ..poll.clone() }))
        }
        Some(Outgoing::Location(place)) => one(Content::Location(place.clone())),
        Some(Outgoing::Contacts { contacts }) => one(Content::Contacts { contacts: contacts.clone() }),
        Some(Outgoing::Dice { emoji }) => one(Content::Dice { emoji: emoji.clone(), value: 0 }),
        Some(Outgoing::Event(event)) => one(Content::Event(event.clone())),
        Some(Outgoing::Checklist(list)) => one(Content::Checklist(list.clone())),
        Some(Outgoing::Sticker { .. } | Outgoing::Pack { .. } | Outgoing::Gif { .. }) | None => Vec::new(),
    }
}

/// Visiting cards as one file, for a network that has no such message.
fn cards(contacts: &[SharedContact]) -> String {
    let plain = |text: &str| text.replace('\\', "\\\\").replace('\n', "\\n").replace(',', "\\,").replace(';', "\\;");
    let card = |contact: &SharedContact| match &contact.vcard {
        Some(card) => format!("{}\r\n", card.trim_end()),
        None => {
            let phones: String = contact.phones.iter().map(|phone| format!("TEL:{}\r\n", plain(phone))).collect();
            let name = plain(&contact.name);
            format!("BEGIN:VCARD\r\nVERSION:3.0\r\nN:{name};;;;\r\nFN:{name}\r\n{phones}END:VCARD\r\n")
        }
    };
    contacts.iter().map(card).collect()
}

/// Which row: the account, the chat and the id it was made with.
type Of = (String, String, String);

fn of(row: &Row) -> Of {
    (row.account.clone(), row.chat.clone(), row.local_id.clone())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop {
    /// The user stopped it.
    Refused,
    /// Its message is going away.
    Dropped,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Its files go up before its turn.
    Ahead,
    Sent,
    /// It was given up, and may come to an end all the same.
    Late,
}

/// A row that a backend was given.
struct Flight {
    number: u64,
    account: String,
    /// Where the row is by now.
    chat: String,
    local_id: String,
    /// The id each message was made with, and the one it has.
    messages: Vec<(String, String)>,
    /// The files of which nothing is missing on the network any more.
    through: HashSet<String>,
    files: usize,
    /// It was given for a chat that has become another one since, where the
    /// ids of its messages have this before them.
    prefix: Option<String>,
    way: Way,
    /// The backend has said how far a file is.
    told: bool,
    /// When something was last heard of it.
    moved: Instant,
    stop: Option<Stop>,
    /// Wakes whoever sees to it.
    signal: Arc<Notify>,
}

impl Flight {
    fn has(&self, account: &str, message: &str) -> bool {
        self.account == account && self.messages.iter().any(|(local, name)| local == message || name == message)
    }

    fn is_of(&self, row: &Row) -> bool {
        self.account == row.account && self.chat == row.chat && self.local_id == row.local_id
    }
}

/// A file that can leave.
struct Made {
    /// What its message shows from now on.
    media: Media,
    /// Where the file was before.
    before: Option<String>,
    /// What leaves, when that is another file.
    given: Option<outgoing::Given>,
}

/// How the work of a backend ended.
enum Given<T> {
    Answer(Result<T>),
    /// It broke.
    Broke,
    Stopped,
    /// Nothing is heard of it.
    Silent(JoinHandle<Result<T>>),
}

/// Where a row was given to its network, as it is now.
struct Place {
    account: String,
    chat: String,
    prefix: Option<String>,
    /// Which flight it is. None, when the network tells of it by itself.
    flight: Option<u64>,
}

/// What a line has to do next.
enum Look {
    /// The line is over.
    End,
    /// Until that time, or until something changes.
    Rest(Option<Timestamp>),
    /// There is another row now.
    Again,
    /// The files of the next row are not ready.
    Unready,
    Go(Box<Row>, u64, Arc<Notify>),
}

/// What is known of the rows besides what is written down.
#[derive(Default)]
pub(crate) struct Outbox {
    timing: Timing,
    /// Wakes the line of each chat that has one.
    lines: Mutex<HashMap<(String, String), Arc<Notify>>>,
    flights: Mutex<Vec<Flight>>,
    /// When a message that is not on its way any more was last tried, by its
    /// account and id.
    failed: Mutex<HashMap<(String, String), Instant>>,
    /// The rows whose files somebody is making ready.
    readying: Mutex<HashMap<Of, Arc<tokio::sync::Mutex<()>>>>,
    /// Those whose files were taken for going up before their turn.
    prepared: Mutex<HashSet<Of>>,
    /// How many of an account do at once.
    ahead: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl Outbox {
    pub(crate) fn whatsapp_busy(&self, hub: &Hub) -> bool {
        lock(&self.flights).iter().any(|f| !hub.active_chat(&f.account, &f.chat))
    }

    pub fn with(timing: Timing) -> Self {
        Outbox { timing, ..Outbox::default() }
    }

    fn flight<T>(&self, number: u64, look: impl FnOnce(&mut Flight) -> T) -> Option<T> {
        lock(&self.flights).iter_mut().find(|flight| flight.number == number).map(look)
    }

    /// Whether a backend has that row in hand.
    fn is_flying(&self, row: &Row) -> bool {
        lock(&self.flights).iter().any(|flight| flight.way != Way::Late && flight.is_of(row))
    }

    /// Whether a message of that chat is being sent.
    fn is_sending_to(&self, account: &str, chat: &str) -> bool {
        lock(&self.flights).iter().any(|flight| flight.way == Way::Sent && flight.account == account && flight.chat == chat)
    }

    /// Whether the network was given a message, and nothing is known yet of
    /// what became of it.
    pub fn was_given(&self, account: &str, message: &str) -> bool {
        lock(&self.flights).iter().any(|flight| flight.way != Way::Ahead && flight.has(account, message))
    }

    /// Whether a message was tried not long ago, and may have arrived.
    pub fn failed_lately(&self, account: &str, message: &str) -> bool {
        let failed = lock(&self.failed);
        failed.get(&(account.to_string(), message.to_string())).is_some_and(|at| at.elapsed() < FAILED_ECHO)
    }

    fn note_failure(&self, row: &Row) {
        let mut failed = lock(&self.failed);
        failed.retain(|_, at| at.elapsed() < FAILED_ECHO);
        for name in row.names() {
            failed.insert((row.account.clone(), name.to_string()), Instant::now());
        }
    }

    /// The network told of a message: whoever waits for that looks again.
    pub fn arrived(&self, account: &str, message: &str) {
        lock(&self.failed).remove(&(account.to_string(), message.to_string()));
        for flight in lock(&self.flights).iter().filter(|flight| flight.has(account, message)) {
            flight.signal.notify_one();
        }
    }

    /// What was given to the network for `old` is of `new` from now on.
    pub fn moved(&self, account: &str, old: &str, new: &str, prefix: Option<&str>) {
        for flight in lock(&self.flights).iter_mut().filter(|flight| flight.account == account && flight.chat == old) {
            flight.chat = new.to_string();
            if let Some(prefix) = prefix {
                flight.prefix = Some(format!("{prefix}{}", flight.prefix.take().unwrap_or_default()));
            }
        }
    }

    pub fn forget_account(&self, account: &str) {
        lock(&self.failed).retain(|(of, _), _| of != account);
        lock(&self.prepared).retain(|(of, _, _)| of != account);
        lock(&self.ahead).remove(account);
    }

    /// As if every message that failed had done so long ago.
    #[cfg(test)]
    pub fn age(&self) {
        lock(&self.failed).clear();
    }

    #[cfg(test)]
    pub fn is_quiet(&self) -> bool {
        lock(&self.lines).is_empty() && lock(&self.flights).iter().all(|flight| flight.way == Way::Late)
    }
}

impl Hub {
    // ---- What is written down -------------------------------------------

    /// Sends what the user wrote or chose in a chat, whose draft it was.
    pub(crate) fn send(&self, account: &str, chat: &str, item: Outgoing, options: SendOptions, new_chat: bool) -> Result<Message> {
        let is_known = options.local_id.as_ref().is_some_and(|id| self.get_message(account, chat, id).is_some());
        let caption = match &item {
            Outgoing::Media(file) => file.caption.clone(),
            Outgoing::Album { items } => items.first().and_then(|file| file.caption.clone()),
            _ => None,
        };
        let is_text = matches!(item, Outgoing::Text { .. });
        let message = self.queue(account, chat, item, options, new_chat)?;
        // What is written by now is something else.
        if !is_known && (is_text || caption.is_some()) {
            self.draft_has_left(account, chat, caption.as_deref());
        }
        Ok(message)
    }

    /// The same for the requests of older interfaces, which know no options and
    /// may name a chat that is not known here. An answer leaves as a message of
    /// its own where there is no other way.
    pub(crate) fn send_plainly(&self, account: &str, chat: &str, item: Outgoing, reply_to: Option<String>) -> Result<Message> {
        let stored = self.get_chat(account, chat).unwrap_or_default();
        let answers = self.account(account).is_some_and(|about| rules::may_reply(&about, &stored, &item));
        self.send(account, chat, item, SendOptions { reply_to: reply_to.filter(|_| answers), ..SendOptions::default() }, true)
    }

    /// A sticker of the library as the file it is. No network knows that.
    pub(crate) fn of_library(&self, item: Outgoing) -> Result<Outgoing> {
        let Outgoing::Sticker { sticker } = item else { return Ok(item) };
        let store = lock(&self.store);
        let mut known = store.sticker(&sticker)?.ok_or_else(|| anyhow!(NO_STICKER))?;
        known.last_used = now_ms();
        store.save_sticker(&known)?;
        Ok(Outgoing::Media(OutgoingMedia {
            kind: MediaKind::Sticker,
            path: known.path,
            mime: Some("image/webp".into()),
            ..OutgoingMedia::default()
        }))
    }

    fn destination(&self, account: &str, chat: &str, new_chat: bool) -> Result<(Account, Chat)> {
        let about = self.account(account).ok_or_else(|| anyhow!(NO_ACCOUNT))?;
        self.require_chat(account, chat)?;
        if self.is_paused(account) {
            bail!(PAUSED);
        }
        let stored = match self.get_chat(account, chat) {
            Some(stored) => stored,
            None if new_chat => Chat { account: account.into(), id: chat.into(), ..Chat::default() },
            None => bail!(NO_CHAT),
        };
        Ok((about, stored))
    }

    /// One selection is one local transaction, even if several messages
    /// have to leave on the wire. A lost reply must not duplicate a batch.
    pub(crate) fn send_files(&self, account: &str, chat: &str, selection: FileSelection) -> Result<Message> {
        let (about, stored) = self.destination(account, chat, true)?;
        if !is_good_id(&selection.local_id) {
            bail!(BAD_REQUEST);
        }
        {
            let store = lock(&self.store);
            let id = store.name_of(account, chat, &selection.local_id)?;
            if let Some(known) = store.message(account, chat, &id)? {
                return Ok(known);
            }
            if id != selection.local_id || store.is_hidden(account, chat, &id)? {
                bail!(BAD_REQUEST);
            }
        }
        let now = now_ms();
        let local_id = selection.local_id.clone();
        let caption = selection.caption.clone();
        let plan = rules::file_plan(&about, &stored, selection, now).map_err(|why| anyhow!(why))?;
        let first = self.commit_plan(&about, &stored, local_id, plan, now, None)?;
        if !caption.trim().is_empty() {
            self.draft_has_left(account, chat, Some(&caption));
        }
        Ok(first)
    }

    /// Writes down something that is to be sent, and what stands for it in its
    /// chat, and sends it when it is its turn. Returns the first message.
    /// Nothing here waits for a network, for a copy or for a conversion.
    /// `new_chat`: the chat need not be known here.
    pub(crate) fn queue(&self, account: &str, chat: &str, item: Outgoing, options: SendOptions, new_chat: bool) -> Result<Message> {
        let (about, stored) = self.destination(account, chat, new_chat)?;
        let now = now_ms();
        let local_id = match &options.local_id {
            None => self.new_local_id(),
            Some(id) if !is_good_id(id) => bail!(BAD_REQUEST),
            Some(id) => {
                // Asked for twice, as after a connection that broke.
                if let Some(known) = self.get_message(account, chat, id) {
                    return Ok(known);
                }
                if lock(&self.store).is_hidden(account, chat, id)? {
                    bail!(BAD_REQUEST);
                }
                id.clone()
            }
        };
        rules::may_write(&stored, &item, now).map_err(|why| anyhow!(why))?;
        let mut made = None;
        let item = match item {
            // Not every network has cards.
            Outgoing::Contacts { contacts }
                if !contacts.is_empty()
                    && !rules::may(&about, &stored, cap::SEND_CONTACT)
                    && rules::may(&about, &stored, cap::SEND_FILE) =>
            {
                let file = self.media_dir(account).join(storage::OUTGOING).join(&local_id).join("contacts.vcf");
                let path = file.to_string_lossy().into_owned();
                made = Some((file, cards(&contacts)));
                Outgoing::Media(OutgoingMedia { kind: MediaKind::File, path, mime: Some("text/vcard".into()), ..OutgoingMedia::default() })
            }
            item => item,
        };
        let origin = options.reply_chat.as_ref().and_then(|from| self.get_chat(account, from));
        let sendable = rules::sendable(&about, &stored, origin.as_ref(), item, options, now);
        let (item, options) = sendable.map_err(|why| anyhow!(why))?;
        let plan = rules::pieces(&about, &stored, item, options);
        self.commit_plan(&about, &stored, local_id, plan, now, made)
    }

    fn commit_plan(
        &self,
        about: &Account,
        stored: &Chat,
        local_id: String,
        plan: Vec<(Outgoing, SendOptions)>,
        now: Timestamp,
        made: Option<(PathBuf, String)>,
    ) -> Result<Message> {
        let (account, chat) = (about.id.as_str(), stored.id.as_str());
        let mut rows = Vec::with_capacity(plan.len());
        for (at, (item, options)) in plan.into_iter().enumerate() {
            let options = if options.reply_to.is_some() { self.with_names(account, chat, options) } else { options };
            let local_id = if at == 0 { local_id.clone() } else { self.new_local_id() };
            let mut row = Row::new(account, chat, &local_id, item, options, now);
            if let Some(Outgoing::Album { items }) = &row.item {
                let others = items.iter().skip(1).map(|_| self.new_local_id());
                let locals = std::iter::once(local_id).chain(others);
                row.parts = locals.map(|local| Part { local, remote: None }).collect();
            }
            rows.push(row);
        }
        let write = |(file, text): &(PathBuf, String)| {
            file.parent().into_iter().for_each(crate::private_dir);
            std::fs::write(file, text)
        };
        let kept = made.as_ref().map_or(Ok(()), write).map_err(anyhow::Error::from);
        let kept = kept.and_then(|()| self.look_at_files(about, stored, &rows)).and_then(|()| self.push(about, &mut rows));
        if let (Err(_), Some((file, _))) = (&kept, &made) {
            // No message has it, and it says whom the user knows.
            let _ = std::fs::remove_file(file);
            storage::drop_folder_of(file);
        }
        let messages = kept?;
        let first = messages.first().cloned().ok_or_else(|| anyhow!(NOT_KEPT))?;
        for message in &messages {
            self.begin_upload(message);
        }
        for row in rows.iter().filter(|row| row.has_files()) {
            self.make_ready(of(row));
        }
        self.answered_in(account, chat);
        self.kick(account, chat);
        // Its line is busy, and looks at it when that is over.
        if self.outbox.is_sending_to(account, chat) {
            self.look_ahead(account);
        }
        Ok(first)
    }

    pub(crate) fn new_local_id(&self) -> String {
        format!("{LOCAL}{}-{}", now_ms(), self.next_number())
    }

    /// Has the options say what the message they name is called now.
    fn with_names(&self, account: &str, chat: &str, options: SendOptions) -> SendOptions {
        let within = options.reply_chat.as_deref().unwrap_or(chat).to_string();
        let store = lock(&self.store);
        let reply_to = options.reply_to.map(|id| store.name_of(account, &within, &id).unwrap_or(id));
        SendOptions { reply_to, ..options }
    }

    /// Refuses files that are not there, or that the network does not take.
    fn look_at_files(&self, account: &Account, chat: &Chat, rows: &[Row]) -> Result<()> {
        let most = [chat.limits.as_ref().and_then(|limits| limits.file), account.limits.file].into_iter().flatten().min();
        for (_, file) in rows.iter().flat_map(Row::files) {
            let about = std::fs::metadata(&file.path).map_err(|e| {
                log::info!("[outbox] {}: {e}", file.path);
                anyhow!(sentence(fail::FILE_MISSING))
            })?;
            if most.is_some_and(|most| about.len() > most) {
                bail!(say::TOO_LARGE);
            }
        }
        Ok(())
    }

    /// Stores rows with their messages, which come last in their chat, and tells
    /// everybody.
    fn push(&self, about: &Account, rows: &mut [Row]) -> Result<Vec<Message>> {
        let Some(Row { account, chat, .. }) = rows.first().cloned() else { return Ok(Vec::new()) };
        let store = lock(&self.store);
        // Whatever the clocks say, what is written now comes last.
        let newest = store.newest_message(&account, &chat)?.map_or(0, |m| m.ts);
        let mut ts = now_ms().max(newest + 1);
        let mut messages = Vec::new();
        for row in rows.iter() {
            let mut of_row = pending(about, row, ts);
            ts += of_row.len() as Timestamp;
            for message in &mut of_row {
                self.fill_reply(&store, message);
            }
            messages.append(&mut of_row);
        }
        if messages.is_empty() {
            bail!(rules::NOT_SERVED);
        }
        store.outbox_push(rows, &messages).map_err(|e| {
            log::error!("[outbox] saving what is to be sent: {e:#}");
            anyhow!(NOT_KEPT)
        })?;
        let line = match store.chat(&account, &chat)? {
            Some(_) => Self::follow_newest(&store, &account, &chat),
            None => {
                store.save_chat(&Self::chat_for(&store, &messages[0]))?;
                Self::follow_newest(&store, &account, &chat).or(store.chat(&account, &chat)?)
            }
        };
        // With the store at hand: what changes next is told after this.
        if let Some(chat) = line {
            self.emit(Event::Chat { chat });
        }
        self.emit(Event::Messages { account, chat, messages: messages.clone() });
        Ok(messages)
    }

    /// Says what a message answers where only the hub can: with a part of it, or
    /// from another chat.
    fn fill_reply(&self, store: &Store, message: &mut Message) {
        let Some(reply) = &mut message.reply else { return };
        let Some(id) = &message.reply_to else { return message.reply = None };
        let chat = reply.chat.as_deref().unwrap_or(&message.chat);
        let Ok(Some(original)) = store.message(&message.account, chat, id) else { return };
        reply.sender_name.clone_from(&original.sender_name);
        let text = match &original.content {
            Content::Text { body } => Some(body),
            Content::Media(media) => {
                (reply.kind, reply.thumbnail) = (Some(media.kind), media.thumbnail.clone());
                media.caption.as_ref()
            }
            _ => None,
        };
        reply.text = text.map(|text| text.chars().take(200).collect()).unwrap_or_default();
    }

    /// Writes down how a row is, and has its messages say so, those that are not
    /// over and `also`. This is the only place that says how one is being sent.
    /// No, when that could not be written down.
    fn show(&self, store: &Store, row: &Row, also: Option<&str>) -> bool {
        let work = |store: &Store| -> Result<Vec<Message>> {
            store.outbox_save(row)?;
            let mut changed = Vec::new();
            for id in row.names() {
                let Some(stored) = store.message(&row.account, &row.chat, id)? else { continue };
                let is_open = id.starts_with(LOCAL) || stored.send.is_some() || also == Some(id);
                if !is_open || stored.content == Content::Deleted {
                    continue;
                }
                let status = if row.phase == SendPhase::Failed { Delivery::Failed } else { Delivery::Pending };
                let message = Message { status, send: Some(row.state()), error: row.error(), ..stored.clone() };
                if message != stored {
                    store.save_message(&message)?;
                    changed.push(message);
                }
            }
            Ok(changed)
        };
        let changed = match store.together(work) {
            Ok(changed) => changed,
            Err(e) => {
                log::error!("[outbox] saving how a message is sent: {e:#}");
                return false;
            }
        };
        if changed.is_empty() {
            return true;
        }
        if let Some(chat) = Self::follow_newest(store, &row.account, &row.chat) {
            self.emit(Event::Chat { chat });
        }
        self.emit(Event::Messages { account: row.account.clone(), chat: row.chat.clone(), messages: changed });
        true
    }

    fn end_uploads(&self, row: &Row, end: &UploadEnd) {
        for name in row.names() {
            self.end_upload(&row.account, &row.chat, name, end.clone());
        }
    }

    /// The row of a message as it is written down now.
    fn row_of(&self, store: &Store, account: &str, chat: &str, id: &str) -> Option<Row> {
        store.outbox_row(account, chat, id).unwrap_or_else(|e| {
            log::error!("[outbox] reading what is to be sent: {e:#}");
            None
        })
    }

    // ---- The files --------------------------------------------------------

    /// Has the files of a row made ready to leave, in the background.
    fn make_ready(&self, of: Of) {
        let hub = self.arc();
        self.transfers.spawn(async move {
            hub.ready(&of).await;
        });
    }

    /// Makes the files of a row fit for their network and keeps a copy of each,
    /// once. Whoever comes second waits for the first. No, when that could not be
    /// written down.
    async fn ready(&self, of: &Of) -> bool {
        let turn = lock(&self.outbox.readying).entry(of.clone()).or_default().clone();
        let _turn = turn.lock().await;
        let written = self.ready_once(of).await;
        let mut turns = lock(&self.outbox.readying);
        // Only the map and this task hold it. A waiter must keep using the
        // same lock, including when the file was already prepared.
        if Arc::strong_count(&turn) == 2 {
            turns.remove(of);
        }
        written
    }

    async fn ready_once(&self, of: &Of) -> bool {
        let (account, chat, local_id) = of;
        let row = self.row_of(&lock(&self.store), account, chat, local_id);
        let Some(row) = row.filter(|row| row.done.is_none() && row.origin.is_none() && row.has_files()) else { return true };
        let _pending = self.is_pending();
        let Ok(permit) = FILE_WORK.acquire().await else { return false };
        let hub = self.arc();
        let made = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let made = hub.make_files(&row);
            (row, made)
        });
        match made.await {
            Ok((row, made)) => self.are_ready(&row, made),
            Err(e) => {
                log::error!("[outbox] making a file ready broke off: {e}");
                self.is_unfit(of, fail::OTHER, BROKE_OFF.into())
            }
        }
    }

    /// What the files of a row are once they can leave. An error is why they
    /// cannot. Blocks.
    fn make_files(&self, row: &Row) -> Result<Vec<Made>, String> {
        let dir = self.media_dir(&row.account).join(storage::OUTGOING);
        let network = self.network_of(&row.account, &row.chat);
        // These make their stickers themselves.
        let is_direct = matches!(self.protocol_of(&row.account), Some(Protocol::Whatsapp | Protocol::Telegram));
        let mut made = Vec::new();
        for (local, file) in row.files() {
            let name = row.name_of(local).unwrap_or(local);
            let shown = self.get_message(&row.account, &row.chat, name).map(|m| m.content);
            let mut media = match shown {
                Some(Content::Media(media)) => media,
                _ => shown_as(file),
            };
            let before = media.path.clone();
            if outgoing::make_fit(&mut media, &network, &dir, local).map_err(|e| e.to_string())? {
                self.note_converter();
            }
            let is_sticker = media.kind == MediaKind::Sticker && !is_direct;
            let given = if is_sticker { outgoing::fit_sticker(&mut media, &network, &dir, local) } else { None };
            // What does not leave needs no copy.
            if let Some(path) = media.path.clone().filter(|_| given.is_none()) {
                let source = Path::new(&path);
                let shared = source.parent() == Some(&*dir) && lock(&self.store).files_named(&path).unwrap_or(2) > 1;
                match keep(source, &dir.join(local), &dir, shared) {
                    Ok(copy) => media.path = Some(copy.to_string_lossy().into_owned()),
                    // It leaves from where it is.
                    Err(e) => log::warn!("[outbox] a file that is to be sent was not copied: {e:#}"),
                }
            }
            made.push(Made { media, before, given });
        }
        Ok(made)
    }

    /// Writes down what the files of a row have become.
    fn are_ready(&self, row: &Row, made: Result<Vec<Made>, String>) -> bool {
        let made = match made {
            Ok(made) => made,
            // It did not leave, and does not as long as the file is as it is.
            Err(why) => return self.is_unfit(&of(row), fail::BAD_MEDIA, why),
        };
        let store = lock(&self.store);
        // Its chat may have become another one while this was done.
        let anywhere = || store.outbox_made(&row.account, &row.local_id).ok().flatten();
        let now = self.row_of(&store, &row.account, &row.chat, &row.local_id).or_else(anywhere);
        let Some(mut row) = now else {
            drop(store);
            // It was deleted, and nobody will send them.
            let files = made.into_iter().flat_map(|made| [made.media.path, made.given.map(|given| given.path)]);
            self.drop_unused(files.flatten().collect());
            return true;
        };
        let names: Vec<String> = row.names().into_iter().map(str::to_string).collect();
        let mut changed = Vec::new();
        for (at, Made { media, given, .. }) in made.iter().enumerate() {
            if let Some(file) = row.file_mut(at) {
                outgoing::follow(file, media);
                if let Some(given) = given {
                    (file.path, file.mime) = (given.path.clone(), Some(given.mime.into()));
                }
            }
            let stored = names.get(at).and_then(|name| store.message(&row.account, &row.chat, name).ok().flatten());
            let Some(stored) = stored.filter(|m| matches!(m.content, Content::Media(_))) else { continue };
            let message = Message { content: Content::Media(media.clone()), ..stored.clone() };
            if message != stored {
                changed.push(message);
            }
        }
        row.origin = Some(made.into_iter().map(|made| made.before).collect());
        let kept = store.together(|store| {
            store.outbox_save(&row)?;
            store.save_messages(&changed)
        });
        if let Err(e) = kept {
            log::error!("[outbox] saving what a file has become: {e:#}");
            return false;
        }
        if !changed.is_empty() {
            self.emit(Event::Messages { account: row.account.clone(), chat: row.chat.clone(), messages: changed });
        }
        true
    }

    /// The files of a row cannot leave, for that reason.
    fn is_unfit(&self, (account, chat, local_id): &Of, code: &str, why: String) -> bool {
        let store = lock(&self.store);
        let Some(mut row) = self.row_of(&store, account, chat, local_id).filter(|row| row.done.is_none()) else { return true };
        if row.phase == SendPhase::Failed {
            return true;
        }
        log::warn!("[outbox] a file for {account}/{chat} cannot leave: {why}");
        row.fail(code, Some(why.clone()), true);
        let written = self.show(&store, &row, None);
        self.end_uploads(&row, &UploadEnd::Failed(why));
        written
    }

    // ---- The lines --------------------------------------------------------

    /// Has the line of a chat look at what there is to send, and makes one when
    /// there is none.
    pub(crate) fn kick(&self, account: &str, chat: &str) {
        let of = (account.to_string(), chat.to_string());
        let kick = {
            let mut lines = lock(&self.outbox.lines);
            if let Some(kick) = lines.get(&of) {
                return kick.notify_one();
            }
            let kick = Arc::new(Notify::new());
            lines.insert(of.clone(), kick.clone());
            kick
        };
        self.transfers.spawn(self.arc().line(of, kick));
    }

    /// The same for every chat of an account that something waits for, or of
    /// all of them. Not with the store at hand.
    pub(crate) fn kick_account(&self, account: Option<&str>) {
        let chats = lock(&self.store).outbox_chats().unwrap_or_else(|e| {
            log::error!("[outbox] looking for what is to be sent: {e:#}");
            Vec::new()
        });
        for (of, chat) in chats.into_iter().filter(|(of, _)| account.is_none_or(|account| account == of)) {
            self.kick(&of, &chat);
        }
    }

    /// Sends what waits for a chat, one after another, until nothing does.
    async fn line(self: Arc<Hub>, of: (String, String), kick: Arc<Notify>) {
        let (account, chat) = (&of.0, &of.1);
        loop {
            self.end_wait(account);
            let (look, local_id) = self.look(account, chat, &kick);
            match look {
                Look::End => return,
                Look::Again => {}
                Look::Unready => {
                    if !self.ready(&(account.clone(), chat.clone(), local_id)).await {
                        tokio::time::sleep(NAP).await;
                    }
                }
                Look::Rest(until) => {
                    if until.is_some() {
                        self.look_ahead(account);
                    }
                    let left = until.map_or(NAP, |until| millis(until - now_ms())).min(NAP);
                    let _ = tokio::time::timeout(left, kick.notified()).await;
                }
                Look::Go(row, flight, signal) => self.deliver(*row, flight, &signal).await,
            }
        }
    }

    /// Looks at the next row of a chat, and takes it when it may leave. Returns
    /// the id it was made with too.
    fn look(&self, account: &str, chat: &str, kick: &Arc<Notify>) -> (Look, String) {
        let store = lock(&self.store);
        let over = || {
            // With the store at hand: what is written down next makes a new one.
            let mut lines = lock(&self.outbox.lines);
            let of = (account.to_string(), chat.to_string());
            if lines.get(&of).is_some_and(|mine| Arc::ptr_eq(mine, kick)) {
                lines.remove(&of);
            }
            (Look::End, String::new())
        };
        let next = store.outbox_next(account, chat).unwrap_or_else(|e| {
            log::error!("[outbox] looking for what is to be sent: {e:#}");
            None
        });
        let Some(mut row) = next else { return over() };
        let id = row.local_id.clone();
        if self.outbox.is_flying(&row) {
            // Its files are still going up, or it was given to the network for
            // a chat that is this one now. Whoever has it says when it is over.
            return (Look::Rest(None), id);
        }
        if row.phase == SendPhase::Sending && !self.keeps_tokens(account) {
            // What became of it could not be written down.
            row.fail(fail::UNCONFIRMED, None, true);
            let next = if self.show(&store, &row, None) { Look::Again } else { Look::Rest(None) };
            return (next, id);
        }
        let (about, stored) = (self.account(account), store.chat(account, chat).ok().flatten());
        let paused = self.is_paused(account) || !self.active_chat(account, chat);
        match gate(&row, about.as_ref(), stored.as_ref(), paused, now_ms(), &self.outbox.timing) {
            Gate::End => over(),
            Gate::Hold { code, at } => {
                if (row.phase, row.code.as_str(), row.at) != (SendPhase::Waiting, code, at) {
                    row.wait(code, at);
                    self.show(&store, &row, None);
                    for name in row.names() {
                        self.rest_upload(account, chat, name);
                    }
                }
                (Look::Rest(at), id)
            }
            Gate::Fail { code, detail, retry } => {
                log::info!("[outbox] {account}/{chat}: a message is not sent: {code}");
                row.fail(code, detail.map(str::to_string), retry);
                let next = if self.show(&store, &row, None) { Look::Again } else { Look::Rest(None) };
                self.end_uploads(&row, &UploadEnd::Failed(row.error().unwrap_or_default()));
                (next, id)
            }
            Gate::Go if row.has_files() && row.origin.is_none() => (Look::Unready, id),
            Gate::Go => {
                row.go(if row.has_files() { SendPhase::Uploading } else { SendPhase::Sending });
                row.attempts += 1;
                // Nothing leaves of which it could not be known afterwards.
                if !self.show(&store, &row, None) {
                    return (Look::Rest(None), id);
                }
                let (flight, signal) = self.take_off(&row, Way::Sent);
                (Look::Go(Box::new(row), flight, signal), id)
            }
        }
    }

    /// Notes that a backend is about to be given a row, with the store at hand.
    fn take_off(&self, row: &Row, way: Way) -> (u64, Arc<Notify>) {
        let (number, signal) = (self.next_number(), Arc::new(Notify::new()));
        let messages = row.locals().into_iter().zip(row.names()).map(|(local, name)| (local.into(), name.into())).collect();
        lock(&self.outbox.flights).push(Flight {
            number,
            account: row.account.clone(),
            chat: row.chat.clone(),
            local_id: row.local_id.clone(),
            messages,
            through: HashSet::new(),
            files: row.files().len(),
            prefix: None,
            way,
            told: false,
            moved: Instant::now(),
            stop: None,
            signal: signal.clone(),
        });
        (number, signal)
    }

    /// Notes that no backend has it in hand any more, with the store at hand as
    /// what follows from it is written down: whoever wants to stop it finds
    /// either that it can be, or how it ended. Returns whether somebody did.
    fn land(&self, flight: u64) -> Option<Stop> {
        let mut flights = lock(&self.outbox.flights);
        let at = flights.iter().position(|known| known.number == flight)?;
        flights.swap_remove(at).stop
    }

    /// Where a row is now that was given to its network. With the store at hand
    /// it stays there.
    fn place(&self, account: &str, chat: &str, flight: u64) -> Place {
        let now = self.outbox.flight(flight, |flight| (flight.chat.clone(), flight.prefix.clone()));
        let (chat, prefix) = now.unwrap_or_else(|| (chat.to_string(), None));
        Place { account: account.to_string(), chat, prefix, flight: Some(flight) }
    }

    fn is_stopped(&self, flight: u64) -> bool {
        self.outbox.flight(flight, |flight| flight.stop.is_some()).unwrap_or(false)
    }

    /// Gives a row to its network and writes down what became of it.
    async fn deliver(&self, row: Row, flight: u64, signal: &Notify) {
        self.look_ahead(&row.account);
        let given = match self.hand(&row, flight) {
            Some(Ok((backend, chat, item, options))) => {
                self.start_uploads(&row, &chat);
                let send = async move { backend.send(&chat, &item, &options).await };
                self.follow_work(flight, signal, self.transfers.go(send)).await
            }
            Some(Err(e)) => Given::Answer(Err(e)),
            // It was deleted a moment ago.
            None => Given::Stopped,
        };
        lock(&self.outbox.prepared).remove(&of(&row));
        let place = self.place(&row.account, &row.chat, flight);
        match given {
            Given::Answer(Ok(id)) => {
                self.sent(&place, &row.local_id, &id);
                if !row.parts.is_empty() {
                    self.wait_for_parts(&row, flight, signal).await;
                }
            }
            Given::Answer(Err(e)) => {
                log::warn!("[outbox] sending to {}/{} failed: {e:#}", place.account, place.chat);
                self.did_not_go(&place, &row.local_id, None, |online| reason(&e, online), false);
            }
            Given::Broke => {
                let failed = SendFailed { code: fail::OTHER, detail: Some(BROKE_OFF.into()), retry_at: None };
                self.did_not_go(&place, &row.local_id, None, |_| failed, false);
            }
            Given::Stopped => self.is_down(&place, &row),
            Given::Silent(work) => {
                log::warn!("[outbox] nothing is heard of a message for {}/{}", place.account, place.chat);
                if self.keeps_tokens(&row.account) {
                    work.abort();
                } else {
                    // It may arrive yet, and is not given a second time.
                    self.ends_late(&row, &place, work);
                }
                let failed = SendFailed { code: fail::UNCONFIRMED, detail: None, retry_at: None };
                self.did_not_go(&place, &row.local_id, None, |_| failed, false);
            }
        }
        // Deleted meanwhile: nobody else says that its files are not on their
        // way any more.
        if self.row_of(&lock(&self.store), &place.account, &place.chat, &row.local_id).is_none() {
            self.end_uploads(&Row { chat: place.chat.clone(), ..row.clone() }, &UploadEnd::Stopped);
        }
        // Whatever happened, as when its account went too.
        self.land(flight);
    }

    /// Has it written down what becomes of a message after all that is given up.
    fn ends_late(&self, row: &Row, place: &Place, work: JoinHandle<Result<String>>) {
        let flight = {
            let _store = lock(&self.store);
            let (flight, _) = self.take_off(row, Way::Late);
            let place = self.place(&place.account, &place.chat, place.flight.unwrap_or_default());
            self.outbox.flight(flight, |flight| (flight.chat, flight.prefix) = (place.chat, place.prefix));
            flight
        };
        let (hub, row) = (self.arc(), row.clone());
        self.transfers.spawn(async move {
            let ended = work.await;
            let place = hub.place(&row.account, &row.chat, flight);
            match ended {
                Ok(Ok(id)) => hub.sent(&place, &row.local_id, &id),
                Ok(Err(e)) => hub.did_not_go(&place, &row.local_id, None, |online| reason(&e, online), true),
                Err(e) => log::error!("[outbox] sending to {} broke off: {e}", place.account),
            }
            hub.land(flight);
        });
    }

    /// What the backend of a row is given of it now: since it was written its
    /// chat, or the message it answers, may have got another id. Nothing, when
    /// it was deleted.
    #[allow(clippy::type_complexity)]
    fn hand(&self, row: &Row, flight: u64) -> Option<Result<(BackendRef, String, Outgoing, SendOptions)>> {
        let (chat, item, options) = {
            let store = lock(&self.store);
            let chat = self.outbox.flight(flight, |flight| {
                flight.prefix = None;
                (flight.stop.is_none()).then(|| flight.chat.clone())
            })??;
            let row = self.row_of(&store, &row.account, &chat, &row.local_id)?;
            let of = |id: &str| store.message(&row.account, &chat, id).ok().flatten().filter(|m| m.content != Content::Deleted);
            let written = row.names().into_iter().find_map(of)?;
            let mut options = row.options.clone();
            options.reply_to = match &options.reply_chat {
                Some(from) => options.reply_to.map(|id| store.name_of(&row.account, from, &id).unwrap_or(id)),
                None => written.reply_to,
            };
            // The network cannot be told of an answer to what it does not have,
            // or has in a chat that is over.
            let within = options.reply_chat.as_ref().unwrap_or(&chat);
            let is_over = |id: &String| store.message(&row.account, within, id).ok().flatten().is_some_and(|m| m.frozen);
            options.reply_to = options.reply_to.filter(|id| !id.starts_with(LOCAL) && !is_over(id));
            if options.reply_to.is_none() {
                (options.quote, options.reply_chat) = (None, None);
            }
            let filled = |(local, file): (&str, &OutgoingMedia)| OutgoingMedia {
                reply_to: options.reply_to.clone(),
                local_id: Some(local.to_string()),
                ..file.clone()
            };
            let item = match row.item.clone()? {
                Outgoing::Media(_) => Outgoing::Media(row.files().into_iter().map(filled).next()?),
                Outgoing::Album { .. } => {
                    // A part that was deleted meanwhile stays behind.
                    let is_here = |local: &str| row.name_of(local).and_then(of).is_some();
                    Outgoing::Album { items: row.files().into_iter().filter(|(local, _)| is_here(local)).map(filled).collect() }
                }
                item => item,
            };
            (chat, item, options)
        };
        let offline = |e: anyhow::Error| SendFailed { code: fail::OFFLINE, detail: Some(e.to_string()), retry_at: None }.into();
        // The network was given nothing.
        Some(self.require_chat(&row.account, &chat).and_then(|()| self.backend(&row.account)).map_err(offline).map(|backend| (backend, chat, item, options)))
    }

    /// Waits until a backend is through with what it was given: until it says
    /// so, until that is not wanted any more, or until nothing was heard of it
    /// for too long.
    async fn follow_work<T>(&self, flight: u64, signal: &Notify, mut work: JoinHandle<Result<T>>) -> Given<T> {
        loop {
            let quiet = self.outbox.flight(flight, |flight| flight.moved.elapsed()).unwrap_or_default();
            let Some(left) = millis(self.outbox.timing.stall).checked_sub(quiet).filter(|left| !left.is_zero()) else {
                return Given::Silent(work);
            };
            tokio::select! {
                biased;
                ended = &mut work => return ended.map(Given::Answer).unwrap_or_else(|e| {
                    log::error!("[outbox] what a backend was given broke off: {e}");
                    Given::Broke
                }),
                _ = signal.notified() => {
                    if !self.is_stopped(flight) {
                        continue;
                    }
                    work.abort();
                    return match tokio::time::timeout(ABORT_PATIENCE, work).await {
                        // It was faster.
                        Ok(Ok(Ok(done))) => Given::Answer(Ok(done)),
                        Ok(_) => Given::Stopped,
                        Err(_) => {
                            log::warn!("[outbox] what is being sent does not stop");
                            Given::Stopped
                        }
                    };
                }
                _ = tokio::time::sleep(left) => {}
            }
        }
    }

    /// Writes down that a row does not fly any more: it was stopped, or its
    /// files went up before its turn, and it waits for that again.
    fn is_down(&self, place: &Place, row: &Row) {
        let store = lock(&self.store);
        let place = self.now(place);
        let stop = place.flight.and_then(|flight| self.land(flight));
        let now = self.row_of(&store, &place.account, &place.chat, &row.local_id).filter(|now| now.done.is_none());
        match (now, stop) {
            (Some(mut now), Some(Stop::Refused)) => {
                now.fail(fail::UPLOAD, Some(CANCELLED.into()), true);
                self.outbox.note_failure(&now);
                self.show(&store, &now, None);
                self.end_uploads(&now, &UploadEnd::Stopped);
            }
            (Some(mut now), None) => {
                if now.phase == SendPhase::Uploading {
                    now.go(SendPhase::Queued);
                    self.show(&store, &now, None);
                }
                now.names().into_iter().for_each(|name| self.rest_upload(&place.account, &place.chat, name));
            }
            // Its messages are going away.
            _ => self.end_uploads(&Row { chat: place.chat.clone(), ..row.clone() }, &UploadEnd::Stopped),
        }
        drop(store);
        self.kick(&place.account, &place.chat);
    }

    /// The same place as it is by now, for whoever has the store at hand.
    fn now(&self, place: &Place) -> Place {
        match place.flight {
            Some(flight) => self.place(&place.account, &place.chat, flight),
            None => Place { account: place.account.clone(), chat: place.chat.clone(), prefix: place.prefix.clone(), flight: None },
        }
    }

    /// Waits until the network has told of every part of an album whose first
    /// one it took. One that does not come is taken for one that did not go.
    async fn wait_for_parts(&self, row: &Row, flight: u64, signal: &Notify) {
        let until = tokio::time::Instant::now() + millis(self.outbox.timing.parts);
        loop {
            {
                let store = lock(&self.store);
                let place = self.place(&row.account, &row.chat, flight);
                let is_over = tokio::time::Instant::now() >= until || self.is_stopped(flight);
                let now = self.row_of(&store, &place.account, &place.chat, &row.local_id);
                // Told of, deleted, or refused by now.
                let Some(mut now) = now.filter(|now| now.done.is_none() && now.phase != SendPhase::Failed) else {
                    self.land(flight);
                    return;
                };
                if is_over {
                    log::warn!("[outbox] parts of an album for {}/{} did not come", place.account, place.chat);
                    self.land(flight);
                    now.fail(fail::UNCONFIRMED, None, true);
                    self.outbox.note_failure(&now);
                    self.show(&store, &now, None);
                    self.end_uploads(&now, &UploadEnd::Failed(sentence(fail::UNCONFIRMED).into()));
                    return;
                }
            }
            let _ = tokio::time::timeout_at(until, signal.notified()).await;
        }
    }

    // ---- Files that go up before their turn -------------------------------

    /// Has the next files of an account go up while a message before them is
    /// being sent, or has to wait.
    fn look_ahead(&self, account: &str) {
        if !self.is_online(account) {
            return;
        }
        let next = lock(&self.store).outbox_media_ahead(account, AHEAD).unwrap_or_default();
        for row in next {
            if self.active_chat(account, &row.chat) && lock(&self.outbox.prepared).insert(of(&row)) {
                self.transfers.spawn(self.arc().prepare(row));
            }
        }
    }

    async fn prepare(self: Arc<Hub>, row: Row) {
        let turns = lock(&self.outbox.ahead).entry(row.account.clone()).or_insert_with(|| Arc::new(Semaphore::new(AHEAD as usize))).clone();
        let Ok(_turn) = turns.acquire_owned().await else { return };
        self.ready(&of(&row)).await;
        let (row, flight, signal) = {
            let store = lock(&self.store);
            let now = self.row_of(&store, &row.account, &row.chat, &row.local_id);
            // It may be its turn by now, or it was taken back.
            let waits = |row: &Row| row.done.is_none() && row.phase == SendPhase::Queued;
            let still = |row: &Row| waits(row) && row.origin.is_some() && !self.outbox.is_flying(row);
            let Some(row) = now.filter(still).filter(|row| self.is_online(&row.account)) else { return };
            let (flight, signal) = self.take_off(&row, Way::Ahead);
            (row, flight, signal)
        };
        let given = match self.require_chat(&row.account, &row.chat).and_then(|()| self.backend(&row.account)) {
            Ok(backend) => {
                let filled = |(local, file): (&str, &OutgoingMedia)| OutgoingMedia { local_id: Some(local.into()), ..file.clone() };
                let (chat, files): (_, Vec<_>) = (row.chat.clone(), row.files().into_iter().map(filled).collect());
                let up = async move {
                    for file in &files {
                        backend.prepare(&chat, file).await?;
                    }
                    Ok(())
                };
                self.follow_work(flight, &signal, self.transfers.go(up)).await
            }
            Err(e) => Given::Answer(Err(e)),
        };
        match &given {
            Given::Answer(Ok(())) => {}
            Given::Answer(Err(e)) => log::debug!("[outbox] a file of {} did not go up ahead: {e:#}", row.account),
            Given::Silent(work) => work.abort(),
            Given::Broke | Given::Stopped => {}
        }
        self.is_down(&self.place(&row.account, &row.chat, flight), &row);
    }

    /// The backend says how far the file of a message is that it is sending.
    /// Returns the chat it is in and what it is called now.
    pub(crate) fn upload_moved(&self, account: &str, chat: &str, message: &str, done: u64, total: Option<u64>) -> (String, String) {
        let (now, number, phase) = {
            let mut flights = lock(&self.outbox.flights);
            let Some(flight) = flights.iter_mut().find(|flight| flight.way != Way::Late && flight.has(account, message)) else {
                return (chat.to_string(), message.to_string());
            };
            flight.moved = Instant::now();
            let name = flight.messages.iter().find(|(local, _)| local == message).map_or(message, |(_, name)| name).to_string();
            let is_first = !std::mem::replace(&mut flight.told, true);
            let phase = match flight.way {
                Way::Ahead => is_first.then_some(SendPhase::Uploading),
                _ if total.is_some_and(|total| done >= total) => {
                    let is_last = flight.through.insert(message.to_string()) && flight.through.len() == flight.files;
                    is_last.then_some(SendPhase::Sending)
                }
                _ => None,
            };
            ((flight.chat.clone(), name), flight.number, phase)
        };
        if let Some(phase) = phase {
            let store = lock(&self.store);
            // It may be over by now.
            let of = self.outbox.flight(number, |flight| (flight.chat.clone(), flight.local_id.clone()));
            let row = of.and_then(|(chat, local_id)| self.row_of(&store, account, &chat, &local_id));
            let open = [SendPhase::Queued, SendPhase::Uploading];
            if let Some(mut row) = row.filter(|row| row.done.is_none() && open.contains(&row.phase) && row.phase != phase) {
                row.go(phase);
                self.show(&store, &row, None);
                if phase == SendPhase::Uploading {
                    self.start_uploads(&row, &row.chat);
                }
            }
        }
        now
    }

    fn start_uploads(&self, row: &Row, chat: &str) {
        for ((_, file), name) in row.files().into_iter().zip(row.names()) {
            let size = std::fs::metadata(&file.path).ok().map(|about| about.len());
            self.start_upload(&row.account, chat, name, size);
        }
    }

    // ---- What became of it ------------------------------------------------

    /// The network took a message, under that id. `local`: the one it was made
    /// with.
    fn sent(&self, place: &Place, local: &str, id: &str) {
        let account = &place.account;
        // The chat may be another one by now, where the id says nothing alone.
        let named = |place: &Place| format!("{}{id}", place.prefix.as_deref().unwrap_or_default());
        self.stays_away(account, &place.chat, local, &named(place));
        let (mut left, mut chat) = (false, place.chat.clone());
        self.upsert_one(account, false, Origin::Hub, |store| {
            let place = self.now(place);
            chat.clone_from(&place.chat);
            let row = self.row_of(store, account, &chat, local);
            // One of an album waits for the others.
            if let Some(flight) = place.flight.filter(|_| row.as_ref().is_none_or(|row| row.parts.is_empty())) {
                self.land(flight);
            }
            let row = row?;
            left = row.options.at.is_none();
            self.taken(store, &row, local, &named(&place), place.prefix.is_some())
        });
        if left {
            self.slow_down(account, &chat);
        }
        self.outbox.arrived(account, local);
        // Its line may be another one by now, and waits for this.
        self.kick(account, &chat);
    }

    /// What is to be stored of a message that its network took. Nothing, when
    /// that was done as the network told of it.
    fn taken(&self, store: &Store, row: &Row, local: &str, id: &str, frozen: bool) -> Option<Message> {
        let name = row.name_of(local)?;
        let ours = store.message(&row.account, &row.chat, name).ok().flatten().filter(|m| m.content != Content::Deleted)?;
        let known = store.message_called(&row.account, &row.chat, id).ok().flatten();
        let waits = |at| SendState { phase: SendPhase::Scheduled, at: Some(at), attempts: row.attempts, ..SendState::default() };
        let held = row.options.at.map(waits);
        let status = if held.is_some() { Delivery::Pending } else { Delivery::Sent };
        let sent = |m: &Message| {
            Message { id: id.into(), status, send: held.clone(), error: None, frozen: m.frozen || frozen, ..m.clone() }
        };
        if name.starts_with(LOCAL) || ours.send.is_some() {
            if name == id {
                return Some(sent(&ours));
            }
            return Some(Message { replaces: Some(name.into()), ..known.unwrap_or_else(|| sent(&ours)) });
        }
        if name == id || known.is_some() {
            return None;
        }
        // Both are there, whatever became of the two tries.
        log::warn!("[outbox] {}/{}: one message arrived as two, {name} and {id}", row.account, row.chat);
        Some(sent(&ours))
    }

    /// Whoever wrote in a chat with slow mode has to wait from now on.
    fn slow_down(&self, account: &str, chat: &str) {
        self.amend_chat(account, chat, |chat| {
            if let Some(limits) = &mut chat.limits
                && let Some(seconds) = limits.slow_mode.filter(|seconds| *seconds > 0)
            {
                limits.next_send = Some(now_ms() + Timestamp::from(seconds) * 1000);
            }
        });
    }

    /// A message did not go: it waits, or it failed. `why` says which it is, for
    /// an account that is online or not. `id`: the one its network had given it.
    /// `late`: the network says so after it had taken it, or was given up.
    fn did_not_go(&self, place: &Place, local: &str, id: Option<&str>, why: impl FnOnce(bool) -> SendFailed, late: bool) {
        let (account, now, token) = (&place.account, now_ms(), self.keeps_tokens(&place.account));
        let (chat, failed) = {
            // With the store at hand, as what follows from it: nothing is missed
            // that happens after this.
            let store = lock(&self.store);
            let place = self.now(place);
            let stop = place.flight.and_then(|flight| self.land(flight));
            let online = self.is_online(account);
            let failed = match stop {
                None => why(online),
                // Whoever asked for that hears of it.
                Some(_) => SendFailed { code: fail::UPLOAD, detail: Some(CANCELLED.into()), retry_at: None },
            };
            let chat = &place.chat;
            let is_shown = stop.is_some() || matches!(failed.code, fail::OTHER | fail::BRIDGE_REFUSED);
            if let Some(detail) = failed.detail.as_ref().filter(|_| !is_shown) {
                log::info!("[outbox] {account}/{chat}: {}: {detail}", failed.code);
            }
            let detail = failed.detail.clone().filter(|detail| is_shown && !detail.trim().is_empty());
            let row = self.row_of(&store, account, chat, local).or_else(|| self.row_of(&store, account, chat, id?));
            let Some(mut row) = row else {
                if late {
                    self.failed_long_ago(&store, account, chat, id.unwrap_or(local), &failed, detail);
                }
                return;
            };
            let name = row.name_of(local).or_else(|| row.name_of(id?)).unwrap_or(&row.local_id).to_string();
            let is_here = store.message(account, chat, &name).ok().flatten().is_some_and(|m| m.content != Content::Deleted);
            // Of an earlier try, when the network has given it another id since.
            let is_old = late && id.is_some_and(|id| !name.starts_with(LOCAL) && name != id);
            let is_said = row.done.is_none() && matches!(row.phase, SendPhase::Failed | SendPhase::Waiting);
            let is_known = late && is_said && row.code == failed.code;
            if !is_here || is_old || is_known || (late && self.outbox.is_flying(&row)) || (!late && row.done.is_some()) {
                log::debug!("[outbox] {account}/{chat}: that a message failed ({}) changes nothing", failed.code);
                return;
            }
            let known = Known { attempts: row.attempts, online, token, again: row.again };
            row.done = None;
            let verdict = match stop {
                Some(_) => Verdict::Fail { retry: true },
                None => verdict(&failed, known, now, &self.outbox.timing),
            };
            match verdict {
                Verdict::Wait { at, counts } => {
                    row.wait(failed.code, at);
                    row.again |= failed.code == fail::BRIDGE_DOWN;
                    if !counts {
                        row.attempts = row.attempts.saturating_sub(1);
                    }
                }
                Verdict::Fail { retry } => row.fail(failed.code, detail, retry),
            }
            self.outbox.note_failure(&row);
            self.show(&store, &row, Some(&name));
            match row.error() {
                Some(_) if stop.is_some() => self.end_uploads(&row, &UploadEnd::Stopped),
                Some(why) => self.end_uploads(&row, &UploadEnd::Failed(why)),
                None => row.names().into_iter().for_each(|name| self.rest_upload(account, chat, name)),
            }
            (place.chat, failed)
        };
        let chat = chat.as_str();
        match failed.retry_at {
            Some(until) if failed.code == fail::RATE => self.wait_account(account, Some(until)),
            Some(until) if failed.code == fail::SLOW_MODE => drop(self.amend_chat(account, chat, |chat| {
                chat.limits.get_or_insert_default().next_send = Some(until);
            })),
            _ => {}
        }
        self.kick(account, chat);
    }

    /// The same of a message whose row is forgotten.
    fn failed_long_ago(&self, store: &Store, account: &str, chat: &str, id: &str, failed: &SendFailed, detail: Option<String>) {
        let stored = store.message_called(account, chat, id).ok().flatten();
        let Some(stored) = stored.filter(|m| m.outgoing && m.content != Content::Deleted) else {
            log::debug!("[outbox] {account}/{chat}: a message failed that is not here");
            return;
        };
        let send = SendState { phase: SendPhase::Failed, code: failed.code.into(), retry: can_retry(failed.code), ..SendState::default() };
        let error = detail.unwrap_or_else(|| sentence(failed.code).to_string());
        let message = Message { status: Delivery::Failed, error: Some(error), send: Some(send), ..stored.clone() };
        if message == stored {
            return;
        }
        if let Err(e) = store.save_message(&message) {
            return log::error!("[outbox] saving that a message failed: {e:#}");
        }
        if let Some(chat) = Self::follow_newest(store, account, chat) {
            self.emit(Event::Chat { chat });
        }
        self.emit(Event::Messages { account: account.into(), chat: chat.into(), messages: vec![message] });
    }

    /// The network says what became of a message outside of `Backend::send`.
    pub(crate) fn outcome(&self, account: &str, chat: &str, local: &str, id: Option<&str>, failed: Option<SendFailed>) {
        let place = Place { account: account.into(), chat: chat.into(), prefix: None, flight: None };
        match (id, failed) {
            (id, Some(failed)) => self.did_not_go(&place, local, id, |_| failed, true),
            (Some(id), None) => self.sent(&place, local, id),
            (None, None) => log::debug!("[outbox] {account}/{chat}: nothing was said of a message"),
        }
    }

    /// An account has to wait before it sends anything, or not any more.
    pub(crate) fn wait_account(&self, account: &str, until: Option<Timestamp>) {
        let until = until.filter(|until| *until > now_ms());
        self.update_account(account, |about| about.send_wait = until, false);
        self.lift(&lock(&self.store), account, None, fail::RATE, until);
        self.kick_account(Some(account));
    }

    /// A wait that the network asked for ends sooner than was said, or at once.
    /// The messages that waited for that look again.
    pub(crate) fn lift(&self, store: &Store, account: &str, chat: Option<&str>, code: &str, until: Option<Timestamp>) {
        let until = until.map_or(0, |until| until + self.outbox.timing.margin);
        if let Err(e) = store.outbox_lift(account, chat, code, until) {
            log::error!("[outbox] ending a wait: {e:#}");
        }
    }

    /// Takes the wait of an account away once it is over.
    fn end_wait(&self, account: &str) {
        if self.account(account).is_some_and(|about| about.send_wait.is_some_and(|until| until <= now_ms())) {
            self.update_account(account, |about| about.send_wait = about.send_wait.filter(|until| *until > now_ms()), false);
        }
    }

    // ---- What the user does about it ---------------------------------------

    /// Tries again now what was not sent, or waits, before everything else of
    /// its chat. It stays the same message under the same id, by which its
    /// network knows it. One that its network holds for later is sent now; any
    /// other keeps the time that was chosen for it, unless that has passed.
    pub(crate) fn retry(&self, account: &str, chat: &str, id: &str) -> Result<Message> {
        self.account(account).ok_or_else(|| anyhow!(NO_ACCOUNT))?;
        self.require_chat(account, chat)?;
        if self.is_paused(account) {
            bail!(PAUSED);
        }
        if let Some(delivered) = self.was_delivered(account, chat, id) {
            self.kick(account, chat);
            return Ok(delivered);
        }
        let now = now_ms();
        let (row, message) = {
            let store = lock(&self.store);
            let stored = store.message_called(account, chat, id)?.ok_or_else(|| anyhow!(NO_MESSAGE))?;
            let is_held = stored.send.as_ref().is_some_and(|send| send.phase == SendPhase::Scheduled);
            let is_open = stored.outgoing && (is_held || stored.status == Delivery::Failed);
            let mut row = match store.outbox_row(account, chat, &stored.id)? {
                Some(row) if row.done.is_none() || is_open => row,
                None if is_open => self.row_again(&stored).ok_or_else(|| anyhow!(say::ALREADY_SENT))?,
                _ => bail!(say::ALREADY_SENT),
            };
            if self.outbox.is_flying(&row) {
                // It is on its way.
                return Ok(stored);
            }
            if row.lacks_a_file() {
                bail!(FILE_GONE);
            }
            row.go(SendPhase::Queued);
            (row.done, row.attempts, row.again) = (None, 0, false);
            row.options.at = row.options.at.filter(|at| !is_held && *at > now);
            if now >= row.created + self.outbox.timing.expire {
                row.created = now;
            }
            row.seq = store.outbox_front()?;
            self.show(&store, &row, Some(&stored.id));
            (row, store.message(account, chat, &stored.id)?.ok_or_else(|| anyhow!(NO_MESSAGE))?)
        };
        lock(&self.outbox.prepared).remove(&of(&row));
        for name in row.names().into_iter().filter(|_| row.has_files()) {
            if let Some(message) = self.get_message(account, chat, name).filter(|m| m.status == Delivery::Pending) {
                self.begin_upload(&message);
            }
        }
        if row.has_files() && row.origin.is_none() {
            self.make_ready(of(&row));
        }
        self.kick(account, chat);
        Ok(message)
    }

    /// A row for a message that has none: it failed before there were any, or so
    /// long ago that it is forgotten, or it was scheduled elsewhere.
    fn row_again(&self, m: &Message) -> Option<Row> {
        let (item, options) = from_message(m)?;
        let is_held = m.send.as_ref().is_some_and(|send| send.phase == SendPhase::Scheduled);
        let local_id = if m.id.starts_with(LOCAL) || is_held { m.id.clone() } else { self.new_local_id() };
        let remote = Some(m.id.clone()).filter(|id| !id.starts_with(LOCAL));
        Some(Row { remote, ..Row::new(&m.account, &m.chat, &local_id, item, options, now_ms()) })
    }

    /// Looks among the newest messages of a chat for one that may have arrived
    /// all the same, where its network cannot tell that it is the same one. The
    /// two are one then.
    fn was_delivered(&self, account: &str, chat: &str, id: &str) -> Option<Message> {
        if self.keeps_tokens(account) {
            return None;
        }
        let found = self.upsert_one(account, false, Origin::Hub, |store| {
            let ours = store.message_called(account, chat, id).ok().flatten().filter(|m| m.id.starts_with(LOCAL))?;
            let row = self.row_of(store, account, chat, &ours.id);
            let code = row.as_ref().map(|row| row.code.clone()).or(ours.send.as_ref().map(|send| send.code.clone()));
            let may_be_there = ours.status == Delivery::Failed && code.as_deref() == Some(fail::UNCONFIRMED);
            if !may_be_there || row.is_some_and(|row| !row.parts.is_empty()) {
                return None;
            }
            let near = store.between(account, chat, ours.ts, ours.ts.saturating_add(LATE)).ok()?;
            // Not one that another row was sent as.
            let is_free = |m: &Message| self.row_of(store, account, chat, &m.id).is_none();
            let is_twin = |m: &Message| m.outgoing && !m.id.starts_with(LOCAL) && is_twin(&ours, m) && is_free(m);
            let twin = near.into_iter().find(is_twin)?;
            log::info!("[outbox] {account}/{chat}: a message that seemed to fail had arrived");
            Some(Message { replaces: Some(ours.id), ..twin })
        })?;
        self.get_message(account, chat, &found.id)
    }

    /// Sends the file of a message that was not sent as a plain file: another
    /// message, that takes its place.
    pub(crate) fn send_as_file(&self, account: &str, chat: &str, id: &str) -> Result<Message> {
        let stored = self.get_message(account, chat, id).ok_or_else(|| anyhow!(NO_MESSAGE))?;
        let Some((Outgoing::Media(file), options)) = from_message(&stored).filter(|_| stored.outgoing && stored.status == Delivery::Failed)
        else {
            bail!(NOT_FAILED);
        };
        if !Path::new(&file.path).is_file() {
            bail!(FILE_GONE);
        }
        let file = OutgoingMedia {
            kind: if file.kind == MediaKind::Voice { MediaKind::Audio } else { MediaKind::File },
            quality: MediaQuality::Original,
            waveform: Vec::new(),
            gif: false,
            round: false,
            ..file
        };
        let again = self.queue(account, chat, Outgoing::Media(file), options, true)?;
        self.take_away(account, chat, &stored.id, !stored.id.starts_with(LOCAL));
        Ok(again)
    }

    /// Stops the upload of a message at the user's request. Whoever has it in
    /// hand says when that is done; one that nobody has is over at once.
    pub(crate) fn give_up(&self, account: &str, chat: &str, message: &str) {
        let store = lock(&self.store);
        if self.stop_flight(account, message, Stop::Refused) {
            return;
        }
        let row = self.row_of(&store, account, chat, message).filter(|row| row.done.is_none());
        let Some(mut row) = row else { return self.end_upload(account, chat, message, UploadEnd::Stopped) };
        row.fail(fail::UPLOAD, Some(CANCELLED.into()), true);
        self.show(&store, &row, None);
        self.end_uploads(&row, &UploadEnd::Stopped);
        self.kick(account, chat);
    }

    /// The same for one that is going away. No, when nobody has it in hand.
    pub(crate) fn let_go(&self, account: &str, _chat: &str, message: &str) -> bool {
        self.stop_flight(account, message, Stop::Dropped)
    }

    fn stop_flight(&self, account: &str, message: &str, stop: Stop) -> bool {
        let mut flights = lock(&self.outbox.flights);
        let Some(flight) = flights.iter_mut().find(|flight| flight.way != Way::Late && flight.has(account, message)) else { return false };
        flight.stop = Some(stop);
        flight.signal.notify_one();
        true
    }

    /// Takes the messages of a row off this device that are not over: nothing of
    /// it is sent any more. Returns the files they had. `for_everyone`: only
    /// when nobody else can have them.
    pub(crate) async fn discard(&self, stored: &Message, row: Option<&Row>, for_everyone: bool) -> Result<Vec<(String, String)>> {
        let (account, chat) = (&stored.account, &stored.chat);
        let mut handed = self.outbox.was_given(account, &stored.id);
        if handed && for_everyone {
            if !self.cancel_upload(account, chat, &stored.id).await.unwrap_or(false) {
                // It has no id yet by which the network could delete it.
                bail!(if self.features_of(account).delete { BEING_SENT } else { NO_DELETING });
            }
            // All of it had to be there before anybody could have it.
            handed = false;
        }
        if stored.send.as_ref().is_some_and(|send| send.phase == SendPhase::Scheduled) {
            self.backend(account)?.delete_messages(chat, std::slice::from_ref(&stored.id), false).await?;
        }
        let names: Vec<String> = match row {
            Some(row) => row.names().into_iter().map(str::to_string).collect(),
            None => vec![stored.id.clone()],
        };
        let mut files = Vec::new();
        for name in names {
            let Some(message) = self.get_message(account, chat, &name) else { continue };
            // Of an album, those parts that arrived stay.
            if message.id != stored.id && !message.id.starts_with(LOCAL) && message.send.is_none() {
                continue;
            }
            if let Content::Media(Media { path: Some(path), .. }) = &message.content {
                files.push((message.id.clone(), path.clone()));
            }
            // What its network has, or may have by now, does not come back.
            self.take_away(account, chat, &message.id, handed || !message.id.starts_with(LOCAL));
        }
        if let Some(row) = row {
            lock(&self.outbox.prepared).remove(&of(row));
        }
        self.kick(account, chat);
        Ok(files)
    }

    /// The row of a message that is not over.
    pub(crate) fn open_row(&self, store: &Store, stored: &Message) -> Option<Row> {
        self.row_of(store, &stored.account, &stored.chat, &stored.id).filter(|row| row.done.is_none())
    }

    /// What waits to be sent to a chat does not leave any more: the chat is
    /// going away.
    pub(crate) fn take_back_all(&self, account: &str, chat: &str) {
        let store = lock(&self.store);
        for row in store.outbox_open_in(account, chat).unwrap_or_default() {
            if !self.outbox.is_flying(&row)
                && let Err(e) = store.outbox_remove(account, chat, &row.local_id)
            {
                log::error!("[outbox] forgetting what was to be sent: {e:#}");
            }
        }
    }

    /// The same for a chat that stays: its messages say why.
    pub(crate) fn fail_unsent(&self, account: &str, chat: &str, code: &'static str) {
        let store = lock(&self.store);
        for mut row in store.outbox_open_in(account, chat).unwrap_or_default() {
            if matches!(row.phase, SendPhase::Failed | SendPhase::Scheduled) || self.outbox.is_flying(&row) {
                continue;
            }
            row.fail(code, None, can_retry(code));
            self.show(&store, &row, None);
            self.end_uploads(&row, &UploadEnd::Failed(sentence(code).into()));
        }
    }

    // ---- A start, and what is forgotten -------------------------------------

    /// Takes up what the last run left, before any account is connected. What it
    /// was sending when it ended may have arrived.
    pub(crate) fn resume_outbox(&self) {
        let store = lock(&self.store);
        let now = now_ms();
        let of_accounts = store.accounts().unwrap_or_default();
        let has_tokens = |account: &str| of_accounts.iter().any(|a| a.id == account && a.caps.iter().any(|name| name == cap::SEND_TOKEN));
        let open = store.outbox_open().unwrap_or_else(|e| {
            log::error!("[outbox] reading what was to be sent: {e:#}");
            Vec::new()
        });
        for mut row in open {
            match row.phase {
                // Nothing was sent.
                SendPhase::Uploading => row.go(SendPhase::Queued),
                SendPhase::Sending if has_tokens(&row.account) => row.wait(fail::UNCONFIRMED, Some(now)),
                SendPhase::Sending => {
                    log::info!("[outbox] {}/{}: a message may not have been sent by the last run", row.account, row.chat);
                    row.fail(fail::UNCONFIRMED, None, true);
                    self.outbox.note_failure(&row);
                }
                _ => {}
            }
            self.show(&store, &row, None);
        }
        // Those of an earlier version, which wrote none of it down. They may be
        // weeks old: none goes by itself.
        let unsent = store.all_unsent().unwrap_or_default();
        for m in unsent.into_iter().filter(|m| m.outgoing && m.status == Delivery::Pending) {
            if self.row_of(&store, &m.account, &m.chat, &m.id).is_some() {
                continue;
            }
            // One that a later version wrote cannot be read, and stays.
            let is_there = store.outbox_holds(&m.account, &m.chat, &m.id).unwrap_or(true);
            let row = self.row_again(&m).filter(|row| !is_there && !row.lacks_a_file());
            let (code, retry) = if row.is_some() { (fail::UNCONFIRMED, true) } else { (fail::OTHER, false) };
            let row = Row { local_id: m.id.clone(), account: m.account.clone(), chat: m.chat.clone(), ..row.unwrap_or_default() };
            let mut row = Row { created: now, ..row };
            row.fail(code, None, retry);
            self.outbox.note_failure(&row);
            if row.item.is_some() {
                let mut rows = [row];
                if let Err(e) = store.outbox_push(&mut rows, &[]) {
                    log::error!("[outbox] writing down what was not sent: {e:#}");
                }
                self.show(&store, &rows[0], None);
            } else {
                let failed = Message { status: Delivery::Failed, send: Some(row.state()), error: row.error(), ..m.clone() };
                if let Err(e) = store.save_message(&failed) {
                    log::error!("[outbox] saving that a message was not sent: {e:#}");
                }
                Self::follow_newest(&store, &m.account, &m.chat);
            }
        }
        let waiting = store.outbox_chats().unwrap_or_default();
        if !waiting.is_empty() {
            log::info!("[outbox] something waits to be sent in {} chats", waiting.len());
        }
        for row in store.outbox_open().unwrap_or_default() {
            if row.has_files() && !matches!(row.phase, SendPhase::Failed | SendPhase::Scheduled) {
                for message in row.names().into_iter().filter_map(|name| store.message(&row.account, &row.chat, name).ok().flatten()) {
                    self.begin_upload(&message);
                }
            }
        }
    }

    /// Whether something is on its way, or goes by itself so soon that the
    /// service does not end before.
    pub(crate) fn is_sending(&self) -> bool {
        lock(&self.store).outbox_is_busy(now_ms() + self.outbox.timing.idle).unwrap_or(false)
    }

    /// Whether a file is one that was copied, or made, for a message alone.
    pub(crate) fn is_copy(&self, account: &str, path: &str) -> bool {
        let made = self.media_dir(account).join(storage::OUTGOING);
        Path::new(path).parent().and_then(Path::parent) == Some(&made)
    }

    /// Forgets what was sent long enough ago. The copies made of its files go,
    /// where the files they were made of are still there.
    pub(crate) fn forget_sent(&self, now: Timestamp) {
        let old = lock(&self.store).outbox_forget(now - self.outbox.timing.settle).unwrap_or_else(|e| {
            log::error!("[outbox] forgetting what was sent: {e:#}");
            Vec::new()
        });
        let size = |path: &str| std::fs::metadata(path).ok().filter(|about| about.is_file()).map(|about| about.len());
        let mut copies = Vec::new();
        for row in &old {
            for (at, (local, file)) in row.files().into_iter().enumerate() {
                // One that was made for the network alone.
                if self.is_copy(&row.account, &file.path) && lock(&self.store).files_named(&file.path).is_ok_and(|n| n == 0) {
                    copies.push(file.path.clone());
                    continue;
                }
                let Some(before) = row.origin.as_ref().and_then(|origin| origin.get(at)?.clone()) else { continue };
                if before == file.path || size(&before).is_none() || size(&before) != size(&file.path) {
                    continue;
                }
                self.amend_message(&row.account, &row.chat, row.name_of(local).unwrap_or(local), |m| {
                    if let Content::Media(media) = &mut m.content
                        && media.path.as_ref() == Some(&file.path)
                    {
                        media.path = Some(before);
                    }
                });
                copies.push(file.path.clone());
            }
        }
        self.drop_unused(copies);
    }
}

#[cfg(test)]
#[path = "outbox/tests.rs"]
mod tests;
