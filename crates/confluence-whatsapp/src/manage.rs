//! What is done with a whole chat: put away, pinned, silent, read, emptied,
//! deleted, left, blocked, reported. It is done here, and the other devices of
//! the account are told, or on one of them, and then it is told here. Both ends
//! are the same functions, those without `async`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use confluence_core::backend::Refused;
use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events as said;
use whatsapp_rust::types::presence::PresenceStatus;
use whatsapp_rust::wacore::time::Timestamp as Moment;
use whatsapp_rust::waproto::whatsapp::SyncActionValue;
use whatsapp_rust::waproto::whatsapp::sync_action_value as action;
use whatsapp_rust::{
    AppStateError, ClearChatOptions, MediaDeletion, SpamFlow, SpamReportRequest, StarredMessages,
    SyncActionMessageRange, schemas,
};

use crate::background::Errand;
use crate::jid::Target;
use crate::rights::{PINNED, PINNED_CHANNELS};
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::{CHATS_KNOWN, ChatRow, Dated, Entry, Flag, Listed, Until};
use crate::{appstate, errors, jid, texts};

/// Messages that go with a report.
const REPORTED: u32 = 5;
/// How old the list of blocked people gets before it is asked for again.
const BLOCKED_AGE: Duration = Duration::from_secs(60);
/// How long the other devices wait to hear that a chat was read quietly: what
/// is read meanwhile goes with it.
pub const READING: Duration = Duration::from_secs(5);
/// The end of a mute that has none, on the network.
pub const ALWAYS: i64 = -1;

/// Anything past this is not a time in seconds.
const NOT_SECONDS: i64 = 100_000_000_000;

/// A time of the network in milliseconds, whichever unit it came in.
pub fn in_ms(time: i64) -> Timestamp {
    if time < NOT_SECONDS { time.saturating_mul(1000) } else { time }
}

/// The same for one that may be missing. One below zero says nothing either.
fn dated(time: Option<i64>) -> Option<Timestamp> {
    time.filter(|time| *time >= 0).map(in_ms)
}

/// When a mute ends, zero for never. `None` for one that is over. The phones
/// give the time in seconds or in milliseconds.
pub fn mute_end(end: i64, now: Timestamp) -> Option<Timestamp> {
    match end {
        ALWAYS => Some(0),
        _ => Some(in_ms(end)).filter(|end| *end > now),
    }
}

/// Whether something that lasts until `until`, zero for ever, still does.
fn holds(until: Option<Timestamp>, now: Timestamp) -> bool {
    until.is_some_and(|until| until == 0 || until > now)
}

/// How a mute is told to the other devices. It takes the place of the one they
/// have, so it says all there is to say.
fn mute_value(until: Option<Timestamp>, everyone: Option<Timestamp>, now: Timestamp) -> SyncActionValue {
    let end = |until: Option<Timestamp>| match until {
        Some(0) => ALWAYS,
        until => until.unwrap_or(0),
    };
    let mut mute = action::MuteAction::default();
    mute.muted = Some(until.is_some());
    mute.mute_end_timestamp = Some(end(until));
    mute.mute_everyone_mention_end_timestamp = Some(end(everyone));
    let mut value = SyncActionValue::default();
    value.mute_action = MessageField::some(mute);
    value.timestamp = Some(now);
    value
}

/// When another device did something. A first sync that does not say when is
/// older than anything that does.
fn when(did: Option<Moment>, told: Moment, full: bool) -> Timestamp {
    match did {
        Some(did) => did.as_millis(),
        None if full => 0,
        None => told.as_millis(),
    }
}

/// What was read of a chat here, for the other devices of the account.
pub struct Seen {
    at: Timestamp,
    /// The messages that were there then.
    range: Option<SyncActionMessageRange>,
}

/// How far something goes that was done to all the messages of a chat: those
/// the device that did it knew. In seconds, like the network says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    last: i64,
    /// The same for the lines nobody wrote.
    lines: i64,
    /// Which messages of that last second.
    ids: HashSet<String>,
}

impl Reach {
    /// Everything up to a time.
    pub fn until(ts: Timestamp) -> Self {
        Reach { last: ts / 1000, lines: ts / 1000, ids: HashSet::new() }
    }

    fn of(range: Option<&SyncActionMessageRange>) -> Option<Self> {
        let range = range?;
        let last = dated(range.last_message_timestamp)? / 1000;
        let line = dated(range.last_system_message_timestamp).unwrap_or(0) / 1000;
        let ids = range.messages.iter().filter_map(|m| m.key.as_option()?.id.clone()).collect();
        Some(Reach { last, lines: last.max(line), ids })
    }

    fn covers(&self, id: &str, ts: Timestamp, line: bool) -> bool {
        let second = ts / 1000;
        if line {
            return second <= self.lines;
        }
        second < self.last || (second == self.last && (self.ids.is_empty() || self.ids.contains(id)))
    }

    /// The end of the last second it goes to.
    fn end(&self) -> Timestamp {
        self.last.saturating_mul(1000).saturating_add(999)
    }
}

impl Shared {
    // What the devices of the account say of a chat

    /// Gives a chat what was last said of it, by whichever device. What nobody
    /// said anything of stays as it is.
    pub fn recall(&self, chat: &mut Chat) {
        let row = check("reading a chat", self.store.chat(&chat.id));
        if row.archive_ts.is_some() {
            chat.archived = row.archived;
        }
        if row.pin_ts.is_some() && !row.pinned {
            (chat.pinned, chat.pin_order) = (false, None);
        }
        if row.mute_ts.is_some() {
            chat.muted = row.muted_until.is_some();
            chat.muted_until = row.muted_until.filter(|until| *until > 0);
            chat.everyone_muted_until = row.everyone_until;
        }
        if row.unread_ts.is_some() {
            chat.marked_unread = row.marked_unread;
        }
    }

    fn restate(&self, chat: &str) {
        self.update_known_chat(chat, |c| self.recall(c));
    }

    /// Notes when something was last said of a chat. Returns whether this is
    /// the last word: what comes late must not undo what was done since.
    fn is_last_word(&self, chat: &str, what: Dated, ts: Timestamp) -> bool {
        check("saving a chat", self.store.saw_change(chat, what, ts))
    }

    /// Notes what older versions told the service alone.
    pub fn remember_chats(&self) {
        if check("reading what was done", self.store.is_done(CHATS_KNOWN)) {
            return;
        }
        for id in check("reading chats", self.store.chats()) {
            let Some(chat) = self.host.get_chat(&self.account, &id) else { continue };
            check("saving a chat", self.store.set_flag(&id, Flag::Archived, chat.archived));
            check("saving a chat", self.store.set_flag(&id, Flag::Pinned, chat.pinned));
            let until = chat.muted.then(|| chat.muted_until.unwrap_or(0));
            check("saving a chat", self.store.set_until(&id, Until::Muted, until));
        }
        check("saving what was done", self.store.set_done(CHATS_KNOWN));
    }

    /// Puts a chat away or takes it out. One that is put away is pinned no
    /// more, without a word of its own about that.
    pub fn archived(&self, chat: &str, archived: bool, ts: Timestamp) {
        if !self.is_last_word(chat, Dated::Archive, ts) {
            return;
        }
        check("saving a chat", self.store.set_flag(chat, Flag::Archived, archived));
        let unpinned = archived && self.is_last_word(chat, Dated::Pin, ts);
        if unpinned {
            check("saving a chat", self.store.set_flag(chat, Flag::Pinned, false));
        }
        self.restate(chat);
        if unpinned {
            self.order_pins();
        }
    }

    /// Pins a chat, which takes it out of those put away, or takes the pin off.
    pub fn pinned(&self, chat: &str, pinned: bool, ts: Timestamp) {
        if !self.is_last_word(chat, Dated::Pin, ts) {
            return;
        }
        check("saving a chat", self.store.set_flag(chat, Flag::Pinned, pinned));
        if pinned && self.is_last_word(chat, Dated::Archive, ts) {
            check("saving a chat", self.store.set_flag(chat, Flag::Archived, false));
        }
        self.restate(chat);
        self.order_pins();
    }

    /// Shows the pinned chats as the phone does: the last one that was pinned
    /// on top, and no more than there may be. When there is one too many, the
    /// device that pinned it takes the oldest away, and nobody else does: two
    /// that mend the same list undo what the other one did.
    pub fn order_pins(&self) {
        let (mut chats, mut channels, mut place) = (0, 0, 0);
        for chat in check("reading chats", self.store.pinned_chats()) {
            let (count, most) = match jid::kind(&chat) {
                ChatKind::Channel => (&mut channels, PINNED_CHANNELS),
                _ => (&mut chats, PINNED),
            };
            *count += 1;
            if self.host.get_chat(&self.account, &chat).is_none() {
                continue;
            }
            let order = (*count <= most).then_some(place);
            place += u32::from(order.is_some());
            self.update_known_chat(&chat, |c| (c.pinned, c.pin_order) = (order.is_some(), order));
        }
    }

    /// Silences a chat until `until`, zero for ever, and the mentions of
    /// everybody in it until `everyone`. `None` is for what is not silent.
    pub fn muted(&self, chat: &str, until: Option<Timestamp>, everyone: Option<Timestamp>, ts: Timestamp) {
        if !self.is_last_word(chat, Dated::Mute, ts) {
            return;
        }
        check("saving a chat", self.store.set_until(chat, Until::Muted, until));
        check("saving a chat", self.store.set_until(chat, Until::EveryoneMuted, everyone));
        self.restate(chat);
    }

    /// Whether a message that mentions everybody says nothing to me.
    pub fn hushes_everyone(&self, chat: &str) -> bool {
        holds(check("reading a chat", self.store.chat(chat)).everyone_until, now_ms())
    }

    /// The user marked a chat as unread, or took the mark away. How many
    /// messages are unread is another matter.
    pub fn marked_unread(&self, chat: &str, unread: bool, ts: Timestamp) {
        if !self.is_last_word(chat, Dated::Unread, ts) {
            return;
        }
        if unread {
            // That it was read before is not to be told any more.
            lock(&self.reading).retain(|of, seen| of != chat || seen.at > ts);
        }
        check("saving a chat", self.store.set_flag(chat, Flag::MarkedUnread, unread));
        self.restate(chat);
    }

    // The same, as another device tells it

    pub fn on_archive(&self, chat: &str, u: &said::ArchiveUpdate) {
        let ts = when(u.action_timestamp, u.timestamp, u.from_full_sync);
        self.archived(chat, u.action.archived == Some(true), ts);
    }

    pub fn on_pin(&self, chat: &str, u: &said::PinUpdate) {
        let ts = when(u.action_timestamp, u.timestamp, u.from_full_sync);
        self.pinned(chat, u.action.pinned == Some(true), ts);
    }

    pub fn on_mute(&self, chat: &str, u: &said::MuteUpdate) {
        let (ts, now) = (when(u.action_timestamp, u.timestamp, u.from_full_sync), now_ms());
        // Below zero there is only the end that never comes.
        let end = u.action.mute_end_timestamp.filter(|end| *end >= ALWAYS);
        let until = match (u.action.muted, end) {
            (Some(true), Some(end)) => mute_end(end, now),
            (Some(true), None) => return log::info!("[whatsapp] a mute that does not say until when is ignored"),
            _ => None,
        };
        let everyone = u.action.mute_everyone_mention_end_timestamp.and_then(|end| mute_end(end, now));
        self.muted(chat, until, everyone, ts);
    }

    pub fn on_marked_read(&self, chat: &str, u: &said::MarkChatAsReadUpdate) {
        let ts = when(u.action_timestamp, u.timestamp, u.from_full_sync);
        let read = u.action.read == Some(true);
        if read {
            // Up to what that device had: here there may be more by now.
            let until = Reach::of(u.action.message_range.as_option()).map_or(ts, |reach| reach.end());
            self.read_elsewhere(chat, until);
        }
        self.marked_unread(chat, !read, ts);
    }

    /// How far something goes that another device did to a whole chat. Without
    /// a range it is all there was then, and a first sync does not say when.
    fn reach_of(range: &MessageField<SyncActionMessageRange>, ts: Timestamp) -> Option<Reach> {
        Reach::of(range.as_option()).or_else(|| (ts > 0).then(|| Reach::until(ts)))
    }

    pub fn on_clear(&self, chat: &str, u: &said::ClearChatUpdate) {
        let ts = when(u.action_timestamp, u.timestamp, u.from_full_sync);
        if let Some(reach) = Self::reach_of(&u.action.message_range, ts) {
            self.cleared(chat, &reach, !u.delete_starred);
        }
    }

    pub fn on_delete(&self, chat: &str, u: &said::DeleteChatUpdate) {
        let ts = when(u.action_timestamp, u.timestamp, u.from_full_sync);
        if let Some(reach) = Self::reach_of(&u.action.message_range, ts) {
            self.deleted(chat, &reach, ts);
        }
    }

    // Emptying and deleting

    /// All that a chat has now, whatever comes while the network is asked.
    fn everything(&self, chat: &str) -> Result<Reach> {
        let (lines, mut messages): (Vec<_>, Vec<_>) = self.store.listed(chat)?.into_iter().partition(|m| m.line);
        let unreadable = self.store.unreadable(chat)?.into_iter();
        messages.extend(unreadable.map(|e| Listed { id: e.id, ts: e.ts, line: false }));
        let end = |of: &[Listed]| of.iter().map(|m| m.ts / 1000).max();
        let Some(last) = end(&messages).or(end(&lines)) else { return Ok(Reach::until(now_ms())) };
        let ids = messages.into_iter().filter(|m| m.ts / 1000 == last).map(|m| m.id).collect();
        Ok(Reach { last, lines: end(&lines).map_or(last, |line| line.max(last)), ids })
    }

    /// Takes the messages in reach out of a chat, all but the starred ones when
    /// those are to stay. Returns whether a message is left.
    fn take_out(&self, chat: &str, reach: &Reach, keep_starred: bool) -> bool {
        let (mut gone, mut left) = (Vec::new(), false);
        for m in check("reading a chat", self.store.listed(chat)) {
            let shown = self.host.get_message(&self.account, chat, &m.id);
            let starred = shown.as_ref().is_some_and(|m| m.starred);
            if !reach.covers(&m.id, m.ts, m.line) || (keep_starred && starred) {
                left |= !m.line;
                continue;
            }
            self.forget_preview(chat, &m.id);
            if let Some(shown) = &shown {
                self.remove_files(shown);
            }
            gone.push(m.id);
        }
        check("emptying a chat", self.store.remove(chat, &gone));
        // Lines that stand for what could not be read are not in the store.
        for line in check("reading a chat", self.store.unreadable(chat)) {
            if reach.covers(&line.id, line.ts, false) {
                check("emptying a chat", self.store.drop_line(chat, &line.id));
                gone.push(line.id);
            } else {
                left = true;
            }
        }
        for id in &gone {
            self.host.remove_message(&self.account, chat, id);
        }
        check("emptying a chat", self.store.set_cleared(chat, reach.end(), keep_starred));
        let unread = check("counting unread messages", self.store.unread_count(chat));
        self.update_known_chat(chat, |c| c.unread = c.unread.min(unread));
        left
    }

    /// Empties a chat, which stays in the list.
    pub fn cleared(&self, chat: &str, reach: &Reach, keep_starred: bool) {
        self.take_out(chat, reach, keep_starred);
    }

    /// Deletes a chat. One with something newer than whoever deleted it knew
    /// stays with that. `ts`: when it was deleted, zero if nobody said it.
    pub fn deleted(&self, chat: &str, reach: &Reach, ts: Timestamp) {
        if self.take_out(chat, reach, false) {
            return;
        }
        let lines = check("reading a chat", self.store.listed(chat)).into_iter().map(|line| line.id);
        check("deleting a chat", self.store.remove(chat, &lines.collect::<Vec<_>>()));
        check("deleting a chat", self.store.delete_chat(chat, ts.max(reach.end())));
        if self.host.get_chat(&self.account, chat).is_some() {
            self.host.remove_chat(&self.account, chat);
        }
        self.order_pins();
    }

    /// Deletes a message on this account's devices only, and with it its other
    /// copies.
    pub async fn delete_for_me(&self, chat: &str, message: &str) -> Result<()> {
        let id = self.store.parent_of(chat, message)?;
        let entry = self.store.entry(chat, &id)?.filter(|e| e.kind.as_deref() != Some("notice"));
        let Some(entry) = entry else {
            // Nobody else has it: a line made here, or what did not go.
            self.removed(chat, &id);
            return Ok(());
        };
        let mut all = self.store.parts(chat, &id)?;
        all.push(entry);
        let all = all.iter().map(|e| Ok((Target::of(e)?, e.ts / 1000))).collect::<Result<Vec<_>>>()?;
        let all = all.iter().map(|(target, ts)| Ok((target.reference()?, *ts))).collect::<Result<Vec<_>>>()?;
        let call = |client: Arc<Client>| async move {
            for (message, ts) in &all {
                // What the phone saved in its gallery stays there.
                client.chat_actions().delete_message_for_me(message, false, Some(*ts)).await?;
            }
            Ok(())
        };
        appstate::write(self, schemas::DELETE_MESSAGE_FOR_ME.collection, call, |()| self.removed(chat, &id)).await
    }

    /// Takes one message away from this account's devices only.
    pub fn removed(&self, chat: &str, id: &str) {
        let whole = check("reading a message", self.store.parent_of(chat, id));
        if whole != id {
            return self.drop_part(chat, id);
        }
        self.forget_preview(chat, id);
        if let Some(m) = self.host.get_message(&self.account, chat, id) {
            self.remove_files(&m);
        }
        let unread = check("reading a message", self.store.entry(chat, id)).is_some_and(|e| e.unread);
        check("deleting a message", self.store.remove(chat, &[id.to_string()]));
        self.host.remove_message(&self.account, chat, id);
        if unread {
            self.update_known_chat(chat, |c| c.unread = c.unread.saturating_sub(1));
        }
    }

    // Groups I am in, and people I blocked

    /// I am no longer in a group. Returns whether that is news.
    pub fn outside(&self, chat: &str, standing: Membership) -> bool {
        // Whoever left cannot be taken out afterwards.
        let news = self.store.change_group(chat, |group| {
            if !matches!(group.standing, Some(Membership::Left | Membership::Removed)) {
                group.standing = Some(standing);
            }
        });
        let news = check("saving a group", news);
        self.redescribe(chat);
        news
    }

    /// Says in a group that I left it.
    pub fn say_left(&self, chat: &str, id: &str, ts: Timestamp) {
        let me = self.me();
        let line = ServiceLine {
            kind: "left".into(),
            actor: me.pn,
            actor_name: Some(me.name).filter(|name| !name.is_empty()),
            text: texts::LEFT.into(),
            ..ServiceLine::default()
        };
        self.update_known_chat(chat, |_| {});
        self.line(chat, id, ts, Content::Service(line));
    }

    pub fn blocked(&self, person: &str, blocked: bool) {
        check("saving a person", self.store.set_blocked(person, blocked));
        self.redescribe(person);
    }

    /// The list of the network is the one that counts.
    pub fn take_blocked(&self, people: &[String]) {
        for person in check("saving the blocked people", self.store.replace_blocked(people)) {
            self.redescribe(&person);
        }
    }

    /// Has the list of blocked people read again: nobody says when it changes
    /// on the phone.
    pub fn ask_blocked(&self) {
        let mut asked = lock(&self.blocked_asked);
        if asked.is_none_or(|at| at.elapsed() >= BLOCKED_AGE) {
            *asked = Some(Instant::now());
            let _ = self.errands.send(Errand::Blocked);
        }
    }

    // Who is there

    /// The person of the chat on screen came or went.
    pub fn on_presence(&self, p: &said::PresenceUpdate) {
        let chat = self.canonical(&p.from);
        if lock(&self.watched).as_deref() != Some(&chat) {
            return;
        }
        let online = p.status == PresenceStatus::Available;
        let last_seen = p.last_seen.map(|ts| ts.as_millis());
        let about = (!online && last_seen.is_none()).then(|| "hidden".to_string());
        let presence = Presence { online: Some(online), last_seen, about };
        *lock(&self.present) = Some((chat.clone(), presence.clone()));
        self.page_changed(&chat);
        self.host.header(Header { account: self.account.clone(), chat, presence: Some(presence), ..Header::default() });
    }

    /// Tells how many there are in the group on screen.
    pub fn count_members(&self, chat: &str) {
        if jid::kind(chat) == ChatKind::Group && lock(&self.watched).as_deref() == Some(chat) {
            let members = check("reading a group", self.store.group(chat)).1;
            let (account, chat) = (self.account.clone(), chat.to_string());
            self.host.header(Header { account, chat, members, ..Header::default() });
        }
    }

    /// Asks to be told when the person of the chat on screen comes and goes.
    /// The server tells only an account that is shown as online itself, so this
    /// is for when it is, and never for who does not want to be shown.
    pub async fn follow(&self) {
        let watched = lock(&self.watched).clone().filter(|c| jid::kind(c) == ChatKind::Direct && !self.is_me(c));
        let Some(chat) = watched.filter(|_| self.host.settings().privacy.online) else { return };
        let (Ok(client), Ok(person)) = (self.online(), self.sync_jid(&chat).await) else { return };
        *lock(&self.followed) = Some(person.clone());
        if let Err(e) = client.presence().subscribe(&person).await {
            log::debug!("[whatsapp] presence: {e}");
        }
    }

    /// Asks not to be told any more.
    pub async fn unfollow(&self) {
        *lock(&self.present) = None;
        let Some(person) = lock(&self.followed).take() else { return };
        let Ok(client) = self.online() else { return };
        if let Err(e) = client.presence().unsubscribe(&person).await {
            log::debug!("[whatsapp] presence: {e}");
        }
    }

    // What is done here, and told to the other devices

    /// The address the other devices know a chat by, and what was in it when
    /// it was changed here.
    async fn named(&self, chat: &str) -> Result<(Jid, Option<SyncActionMessageRange>)> {
        let range = appstate::range(self, chat)?;
        Ok((self.sync_jid(chat).await?, range))
    }

    /// The same, with all that the chat had then.
    async fn whole(self: &Arc<Self>, chat: &str) -> Result<(Jid, Option<SyncActionMessageRange>, Reach)> {
        let look = |shared: &Self, chat: &str| Ok((shared.everything(chat)?, appstate::range(shared, chat)?));
        let (reach, range) = self.at_length::<Result<_>>(chat, look).await??;
        Ok((self.sync_jid(chat).await?, range, reach))
    }

    pub async fn archive(&self, chat: &str, archived: bool) -> Result<()> {
        let (jid, range) = self.named(chat).await?;
        let call = |client: Arc<Client>| async move {
            let chats = client.chat_actions();
            if archived { chats.archive_chat(&jid, range).await } else { chats.unarchive_chat(&jid, range).await }
        };
        appstate::write(self, schemas::ARCHIVE.collection, call, |()| self.archived(chat, archived, now_ms())).await
    }

    pub async fn pin(&self, chat: &str, pinned: bool) -> Result<()> {
        let channel = |chat: &str| jid::kind(chat) == ChatKind::Channel;
        let most = if channel(chat) { PINNED_CHANNELS } else { PINNED };
        let others = self.store.pinned_chats()?;
        let others = others.iter().filter(|other| *other != chat && channel(other) == channel(chat)).count();
        if pinned && others >= most as usize {
            return Err(Refused(texts::PINS_FULL.into()).into());
        }
        let jid = self.sync_jid(chat).await?;
        let call = |client: Arc<Client>| async move {
            let chats = client.chat_actions();
            if pinned { chats.pin_chat(&jid).await } else { chats.unpin_chat(&jid).await }
        };
        appstate::write(self, schemas::PIN.collection, call, |()| self.pinned(chat, pinned, now_ms())).await
    }

    /// Silences a chat, or the mentions of everybody in it. The devices keep
    /// both in one place, so the other one is told again as it is.
    async fn mute_as(&self, chat: &str, change: impl FnOnce(&mut ChatRow)) -> Result<()> {
        let jid = self.sync_jid(chat).await?.to_string();
        // Read when its turn has come: the change before it may be of the other one.
        let call = |client: Arc<Client>| async move {
            let now = now_ms();
            let mut row = self.store.chat(chat).map_err(|e| AppStateError::Internal(e.into()))?;
            change(&mut row);
            let until = row.muted_until.filter(|_| holds(row.muted_until, now));
            let everyone = row.everyone_until.filter(|_| holds(row.everyone_until, now));
            let value = mute_value(until, everyone, now);
            client.send_app_state_action(&schemas::MUTE, &[jid.as_str()], &value).await?;
            Ok((until, everyone, now))
        };
        let apply = |(until, everyone, now)| self.muted(chat, until, everyone, now);
        appstate::write(self, schemas::MUTE.collection, call, apply).await
    }

    pub async fn mute(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        self.mute_as(chat, |row| row.muted_until = until).await
    }

    pub async fn hush_everyone(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        self.mute_as(chat, |row| row.everyone_until = until).await
    }

    /// Marks a chat as unread, or as read, on all the devices of the account.
    pub async fn mark_unread(&self, chat: &str, unread: bool) -> Result<()> {
        let now = now_ms();
        let (jid, range) = self.named(chat).await?;
        let call =
            |client: Arc<Client>| async move { client.chat_actions().mark_chat_as_read(&jid, !unread, range).await };
        appstate::write(self, schemas::MARK_CHAT_AS_READ.collection, call, |()| {
            if !unread {
                self.read_elsewhere(chat, now);
            }
            self.marked_unread(chat, unread, now);
        })
        .await
    }

    /// Lets the other devices know that a chat was read here, `after` a while:
    /// what was in it now, and not what comes until then. Nobody waits for
    /// that, and nothing depends on it.
    pub fn read_here(self: &Arc<Self>, chat: &str, after: Duration) {
        let range = match appstate::range(self, chat) {
            Ok(range) => range,
            Err(e) => return log::warn!("[whatsapp] the other devices are not told that a chat was read: {e:#}"),
        };
        if lock(&self.reading).insert(chat.to_string(), Seen { at: now_ms(), range }).is_some() {
            // Whoever waits to tell what was read before tells this.
            return;
        }
        let (shared, chat) = (self.clone(), chat.to_string());
        self.runtime.spawn(async move {
            tokio::time::sleep(after).await;
            if let Err(e) = shared.tell_seen(&chat).await {
                log::info!("[whatsapp] the other devices do not know yet that a chat was read: {e:#}");
            }
        });
    }

    /// Tells the other devices what was read of a chat, unless it was marked
    /// as unread since.
    async fn tell_seen(&self, chat: &str) -> Result<()> {
        if !lock(&self.reading).contains_key(chat) {
            return Ok(());
        }
        let taken = &AtomicBool::new(false);
        let told = async {
            let jid = self.sync_jid(chat).await?;
            // Taken when its turn has come: the change before it may be that mark.
            let call = |client: Arc<Client>| async move {
                taken.store(true, Ordering::Relaxed);
                let Some(seen) = lock(&self.reading).remove(chat) else { return Ok(None) };
                client.chat_actions().mark_chat_as_read(&jid, true, seen.range).await?;
                Ok(Some(seen.at))
            };
            appstate::write(self, schemas::MARK_CHAT_AS_READ.collection, call, |at| {
                if let Some(at) = at {
                    self.marked_unread(chat, false, at);
                }
            })
            .await
        }
        .await;
        // What is there after it was taken was read later, and is told by itself.
        if told.is_err() && !taken.load(Ordering::Relaxed) {
            lock(&self.reading).remove(chat);
        }
        told
    }

    pub async fn clear(self: &Arc<Self>, chat: &str, keep_starred: bool) -> Result<()> {
        let (jid, range, reach) = self.whole(chat).await?;
        let starred = if keep_starred { StarredMessages::Keep } else { StarredMessages::Delete };
        // What the phone saved in its gallery is for the phone to delete.
        let options = ClearChatOptions::default().with_starred_messages(starred).with_media(MediaDeletion::Keep);
        let call = |client: Arc<Client>| async move {
            client.chat_actions().clear_chat_with_options(&jid, options, range).await
        };
        appstate::write(self, schemas::CLEAR_CHAT.collection, call, |()| {}).await?;
        self.at_length(chat, move |shared, chat| shared.cleared(chat, &reach, keep_starred)).await
    }

    /// Deletes a chat. A group is left first.
    pub async fn delete(self: &Arc<Self>, chat: &str) -> Result<()> {
        if jid::kind(chat) == ChatKind::Channel {
            bail!("a channel is left, not deleted");
        }
        self.leave(chat).await?;
        let ts = now_ms();
        let (jid, range, reach) = self.whole(chat).await?;
        let call = |client: Arc<Client>| async move { client.chat_actions().delete_chat(&jid, false, range).await };
        appstate::write(self, schemas::DELETE_CHAT.collection, call, |()| {}).await?;
        self.at_length(chat, move |shared, chat| shared.deleted(chat, &reach, ts)).await
    }

    /// Does something here that takes as long as the chat is long.
    async fn at_length<T: Send + 'static>(
        self: &Arc<Self>,
        chat: &str,
        work: impl FnOnce(&Self, &str) -> T + Send + 'static,
    ) -> Result<T> {
        let (shared, chat) = (self.clone(), chat.to_string());
        Ok(tokio::task::spawn_blocking(move || work(&shared, &chat)).await?)
    }

    /// Leaves a group, if this is one and I am in it.
    pub async fn leave(&self, chat: &str) -> Result<()> {
        let inside = matches!(self.facts(chat).membership, Membership::Member | Membership::Requested);
        if jid::kind(chat) != ChatKind::Group || !inside {
            return Ok(());
        }
        let group = jid::parse(chat).context("not a WhatsApp chat")?;
        if let Err(e) = self.online()?.groups().leave(&group).await
            && !errors::is_outside(&e)
        {
            log::warn!("[whatsapp] a group was not left: {e}");
            let why = errors::Failure::from(e);
            // A pause is told as such: later it may well work.
            return Err(match why.code {
                fail::RATE => errors::refused(why),
                _ => Refused(texts::NOT_LEFT.into()).into(),
            });
        }
        if self.outside(chat, Membership::Left) {
            let now = now_ms();
            self.say_left(chat, &format!("notice-left-{now}"), now);
        }
        Ok(())
    }

    pub async fn block(&self, person: &str, blocked: bool) -> Result<()> {
        let jid = jid::parse(person).context("not somebody on WhatsApp")?;
        let client = self.online()?;
        let people = client.blocking();
        let done = if blocked { people.block(&jid).await } else { people.unblock(&jid).await };
        done.map_err(errors::refused)?;
        self.blocked(&self.canonical(&jid), blocked);
        Ok(())
    }

    /// Reports the other side of a chat, with the last things it wrote.
    pub async fn report_chat(&self, chat: &str) -> Result<()> {
        let received = self.store.last_received(chat, REPORTED)?;
        if received.is_empty() {
            return Err(Refused(texts::NOTHING_TO_REPORT.into()).into());
        }
        let client = self.online()?;
        let subject = self.store.group(chat)?.0;
        let mut refused = None;
        let mut filed = 0;
        for entry in &received {
            match client.send_spam_report(report_of(chat, entry, subject.clone())?).await {
                Ok(_) => filed += 1,
                Err(e) => refused = Some(e),
            }
        }
        match refused {
            // One of them is a report.
            Some(e) if filed == 0 => Err(errors::refused(e)),
            _ => Ok(()),
        }
    }
}

/// One message of a report.
fn report_of(chat: &str, entry: &Entry, subject: Option<String>) -> Result<SpamReportRequest> {
    let from = jid::parse(&entry.wire_chat).ok_or_else(|| anyhow!("not a WhatsApp chat"))?;
    let group = jid::kind(chat) == ChatKind::Group;
    // Checked as whatever else is done to a message.
    Target::of(entry)?;
    Ok(SpamReportRequest {
        message_id: entry.id.clone(),
        message_timestamp: (entry.ts / 1000).unsigned_abs(),
        participant_jid: jid::parse(&entry.sender).filter(|_| group),
        group_jid: group.then(|| from.clone()),
        group_subject: subject.filter(|_| group),
        from_jid: Some(from),
        spam_flow: if group { SpamFlow::GroupInfoReport } else { SpamFlow::ContactInfo },
        raw_message: entry.proto.clone(),
        ..SpamReportRequest::default()
    })
}

#[cfg(test)]
pub mod tests;
