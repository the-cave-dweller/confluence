//! Leaving a chat, deleting it, and what a bridge answers when it is asked for
//! something.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use confluence_core::backend::Refused;
use confluence_core::model::{Closed, Membership, Timestamp, cap, fail};
use matrix_sdk::deserialized_responses::{RawAnySyncOrStrippedState, TimelineEvent};
use matrix_sdk::ruma::RoomId;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::sync::{LeftRoomUpdate, State};
use matrix_sdk::{Room, RoomState};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout_at};

use crate::backend::Session;
use crate::mapping::{self, Mapped, Outcome};
use crate::sync::json as event_json;
use crate::{caps, errors, say};

const DELETE_CHAT: &str = "com.beeper.delete_chat";
/// Server of the rooms that Beeper's bridges make.
const BRIDGED: &str = ":beeper.local";
/// Note of a room that the account is leaving: what is to become of its chat.
const LEAVING: &str = "leaving:";
const KEEP: &str = "keep";
const DELETE: &str = "delete";
/// Note of a chat that is kept although the account is not in its room: how
/// that came, and the time of its last message.
const OUTSIDE: &str = "outside:";

/// How long a bridge has for its answer, and how much longer once it says that
/// it is at it. Tests do not wait that long.
const ANSWER: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 30_000 });
const MORE: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 60_000 });
/// Time a bridge has to take its room away after it said yes.
const GONE: Duration = Duration::from_millis(if cfg!(test) { 600 } else { 10_000 });
const GONE_STEP: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 250 });

/// What a bridge said to something it was asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Done,
    No { code: &'static str, detail: Option<String> },
    Silent,
}

impl Answer {
    /// The answer as the result of an operation. The words of the bridge are
    /// for the log.
    pub fn check(self) -> Result<()> {
        match self {
            Answer::Done => Ok(()),
            Answer::No { code, detail } => {
                let detail = detail.unwrap_or_default();
                log::warn!("[matrix] a bridge refused it ({code}): {}", detail.escape_debug());
                Err(Refused(say::REFUSED.into()).into())
            }
            Answer::Silent => Err(Refused(say::NO_ANSWER.into()).into()),
        }
    }
}

fn not_a_member() -> Option<Closed> {
    Some(Closed { reason: "not_member".into(), until: None, remedy: None })
}

fn name_of(membership: Membership) -> &'static str {
    match membership {
        Membership::Banned => "banned",
        Membership::Removed => "removed",
        _ => "left",
    }
}

fn is_refused(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Refused>().is_some()
}

impl Session {
    /// Sends a bridge the event `kind` in its room and waits for what it says.
    pub async fn ask_bridge(&self, room: &Room, kind: &str, content: Value) -> Result<Answer> {
        self.ask_until(room, kind, content, || false).await
    }

    /// The same for something that can be seen to be done, so that the bridge
    /// need not say it. What it does say counts more.
    async fn ask_until(&self, room: &Room, kind: &str, content: Value, done: impl Fn() -> bool) -> Result<Answer> {
        let sent = room.send_raw(kind, content).await.map_err(errors::refused)?;
        Ok(self.await_status(sent.response.event_id.as_str(), done).await)
    }

    /// Waits for the report of a bridge on an event sent from here. It may have
    /// come before the server's answer to the sending.
    async fn await_status(&self, event: &str, done: impl Fn() -> bool) -> Answer {
        let mut deadline = Instant::now() + ANSWER;
        let mut extended = false;
        loop {
            let told = self.links.told.notified();
            tokio::pin!(told);
            // From here on none is missed.
            told.as_mut().enable();
            // Looked at first: a report that came with it is there by then.
            let done = done();
            match self.links.report(event, true).map(|report| report.outcome) {
                Some(Some(Outcome::Accepted)) => return Answer::Done,
                Some(Some(Outcome::Failed { code, detail })) => return Answer::No { code, detail },
                Some(Some(Outcome::Unnamed { detail })) => {
                    return Answer::No { code: fail::BRIDGE_REFUSED, detail };
                }
                Some(None) if !extended => {
                    deadline += MORE;
                    extended = true;
                }
                _ => {}
            }
            if done {
                return Answer::Done;
            }
            if timeout_at(deadline, told).await.is_err() {
                return Answer::Silent;
            }
        }
    }

    /// Leaves a chat. What was said in it stays, unless it is to be deleted.
    pub async fn leave_chat(self: &Arc<Self>, chat: &str, delete: bool) -> Result<()> {
        let room = self.room(chat)?;
        match room.state() {
            RoomState::Invited | RoomState::Knocked => return self.decline(&room).await,
            RoomState::Joined => {}
            _ if delete => return self.delete_chat(chat).await,
            _ => {
                self.shut(chat, Membership::Left);
                return Ok(());
            }
        }
        if delete {
            return self.leave_and_forget(&room).await;
        }
        self.leave_room(&room, KEEP).await?;
        self.shut(chat, Membership::Left);
        Ok(())
    }

    /// Leaves a room, and those it took the place of. `then` is what becomes of
    /// the chat, which has to be known before the server answers: a sync may
    /// tell of it first.
    async fn leave_room(&self, room: &Room, then: &str) -> Result<()> {
        // The library leaves the rooms before it too, some of which may still be
        // chats of their own.
        let notes: Vec<String> =
            self.rooms_before(room).iter().chain([room]).map(|room| format!("{LEAVING}{}", room.room_id())).collect();
        notes.iter().for_each(|note| self.links.set_note(note, then));
        let left = room.leave().await.map_err(errors::refused).context(say::NOT_CHANGED);
        if left.is_err() {
            notes.iter().for_each(|note| drop(self.links.take_note(note)));
        }
        left
    }

    async fn leave_and_forget(&self, room: &Room) -> Result<()> {
        if room.state() == RoomState::Joined {
            self.leave_room(room, DELETE).await?;
        }
        self.forget_room(room).await;
        Ok(())
    }

    /// Forgets a room that the account is not in any more, and its chat.
    pub async fn forget_room(&self, room: &Room) {
        // The server may have forgotten it already, or not know it.
        if let Err(e) = room.forget().await {
            log::debug!("[matrix] {} was not forgotten: {e}", room.room_id());
        }
        self.drop_chat(room.room_id().as_str());
    }

    /// Takes a chat away with everything kept for it.
    pub fn drop_chat(&self, chat: &str) {
        if self.host.get_chat(&self.account, chat).is_some() {
            self.host.remove_chat(&self.account, chat);
        }
        for room in self.links.rooms_of(chat).iter().map(String::as_str).chain([chat]) {
            self.links.forget_chat(room);
            self.forget_bridge(room);
        }
        self.links.take_note(&format!("{LEAVING}{chat}"));
        self.links.take_note(&format!("{OUTSIDE}{chat}"));
        self.forget_invitation(chat);
    }

    /// Deletes a chat of this account, through the bridge where it does that.
    pub async fn delete_chat(self: &Arc<Self>, chat: &str) -> Result<()> {
        let Ok(room) = self.room(chat) else {
            self.drop_chat(chat);
            return Ok(());
        };
        match room.state() {
            RoomState::Invited | RoomState::Knocked => self.decline(&room).await,
            RoomState::Joined => self.delete_joined(&room, false).await,
            _ => {
                self.forget_room(&room).await;
                Ok(())
            }
        }
    }

    /// `request`: the chat is one that the account never accepted.
    pub async fn delete_joined(&self, room: &Room, request: bool) -> Result<()> {
        let bridge = self.bridge(room).await;
        let through = bridge.features.is_some_and(|features| features.delete_chat);
        if !through || !room.room_id().as_str().ends_with(BRIDGED) {
            return self.leave_and_forget(room).await;
        }
        let mut content = json!({"delete_for_everyone": false});
        if request {
            content["from_message_request"] = true.into();
        }
        match self.ask_to_delete(room, content).await {
            Ok(Answer::Done) => self.wait_gone(room).await,
            // The bridge cannot do it.
            Ok(Answer::No { code: fail::KIND_NOT_ALLOWED, .. }) => {}
            Ok(other) => return other.check(),
            // The account may not send in this room.
            Err(e) if is_refused(&e) => {}
            Err(e) => return Err(e.context(say::NOT_CHANGED)),
        }
        self.leave_and_forget(room).await
    }

    /// Deletes a chat for all who are in it. A bridge that does not do it is
    /// not made up for: leaving would be something else.
    pub async fn delete_chat_for_everyone(&self, chat: &str) -> Result<()> {
        let refused = || Err(Refused(say::NOT_DELETED_FOR_ALL.into()).into());
        let room = self.room(chat)?;
        let features = self.bridge(&room).await.features;
        if room.state() != RoomState::Joined || !features.is_some_and(|f| f.delete_chat_for_everyone) {
            return refused();
        }
        match self.ask_to_delete(&room, json!({"delete_for_everyone": true})).await {
            Ok(Answer::Done) => {}
            Ok(Answer::Silent) => return Answer::Silent.check(),
            Ok(no) => return no.check().or_else(|_| refused()),
            Err(e) if is_refused(&e) => return refused(),
            Err(e) => return Err(e.context(say::NOT_CHANGED)),
        }
        self.wait_gone(&room).await;
        self.leave_and_forget(&room).await
    }

    /// The bridge takes the account out of the room once it is done, which is
    /// not to look as if somebody had removed it. That may be all it says.
    async fn ask_to_delete(&self, room: &Room, content: Value) -> Result<Answer> {
        let note = format!("{LEAVING}{}", room.room_id());
        self.links.set_note(&note, DELETE);
        // The end of the room takes the note along.
        let gone = || self.links.note(&note).is_none();
        let answer = self.ask_until(room, DELETE_CHAT, content, gone).await;
        if !matches!(answer, Ok(Answer::Done)) {
            self.links.take_note(&note);
        }
        answer
    }

    async fn wait_gone(&self, room: &Room) {
        let deadline = Instant::now() + GONE;
        while room.state() == RoomState::Joined && Instant::now() < deadline {
            sleep(GONE_STEP).await;
        }
    }

    /// A room the account is not in any more. The chat goes, unless somebody
    /// else ended it or it is to be kept.
    pub async fn left(self: &Arc<Self>, id: &RoomId, update: Option<LeftRoomUpdate>) {
        let chat = id.as_str();
        // A room that another one took the place of is left with it.
        if self.links.replaced(chat).is_some() {
            return;
        }
        let note = format!("{LEAVING}{chat}");
        let intent = self.links.note(&note);
        let room = self.client.get_room(id);
        if intent.as_deref() == Some(DELETE) {
            if let (Some(room), Some(update)) = (&room, &update) {
                self.keep_reports(room, &update.timeline.events).await;
            }
            self.drop_chat(chat);
            self.links.told.notify_waiters();
            return;
        }
        self.links.take_note(&note);
        let stored = self.host.get_chat(&self.account, chat);
        let (Some(stored), Some(room)) = (stored, room) else {
            return self.drop_chat(chat);
        };
        let own = self.own_membership(&room).await;
        let membership = match stored.membership {
            Membership::Left | Membership::Removed | Membership::Banned => return,
            // Withdrawn, refused, or declined on another device.
            Membership::Invited | Membership::Requested => return self.close_invitation(chat),
            _ if intent.is_some() => Membership::Left,
            _ => match &own {
                Some(own) if own["sender"] != self.me.as_str() => {
                    if own["content"]["membership"] == "ban" { Membership::Banned } else { Membership::Removed }
                }
                _ => return self.drop_chat(chat),
            },
        };
        // The last messages, and the line that says how it ended.
        let (mut events, state) = match update {
            Some(update) => (update.timeline.events, update.state),
            None => (Vec::new(), State::default()),
        };
        if !events.iter().any(|event| self.is_own_membership(event)) {
            let (State::Before(state) | State::After(state)) = state;
            let state = state.into_iter().map(|event| TimelineEvent::from_plaintext(event.cast()));
            events.extend(state.filter(|event| self.is_own_membership(event)));
        }
        let direct = self.is_direct(&room);
        self.ingest(&room, direct, &events, false, |_| false).await;
        self.shut(chat, membership);
    }

    /// Keeps what a bridge says in the last events of a room for who waits for
    /// it. Nothing else of them is needed any more.
    async fn keep_reports(&self, room: &Room, events: &[TimelineEvent]) {
        let (bot, names) = (self.bridge(room).await.bot, HashMap::new());
        let context = self.context(room.room_id().as_str(), false, bot.as_deref(), &names);
        for event in events {
            if let Mapped::Status(report) = mapping::map_event(&context, &event_json(event), false) {
                self.links.keep_report(report);
            }
        }
    }

    fn is_own_membership(&self, event: &TimelineEvent) -> bool {
        let field = |name: &str| event.raw().get_field::<String>(name).ok().flatten();
        field("type").as_deref() == Some("m.room.member") && field("state_key").as_deref() == Some(self.me.as_str())
    }

    /// The event that says whether the account is in a room.
    async fn own_membership(&self, room: &Room) -> Option<Value> {
        let event = room.get_state_event(StateEventType::RoomMember, self.me.as_str()).await.ok()??;
        match event {
            RawAnySyncOrStrippedState::Sync(raw) => raw.deserialize_as_unchecked().ok(),
            RawAnySyncOrStrippedState::Stripped(raw) => raw.deserialize_as_unchecked().ok(),
        }
    }

    /// Keeps a chat whose room the account is not in, for reading.
    pub fn shut(&self, chat: &str, membership: Membership) {
        let Some(mut stored) = self.host.get_chat(&self.account, chat) else { return };
        // The line of an invitation since then is not one of its messages.
        let last = self.outside(chat).map_or(stored.last_ts, |(_, last)| last);
        self.links.set_note(&format!("{OUTSIDE}{chat}"), &format!("{} {last}", name_of(membership)));
        stored.membership = membership;
        stored.closed = not_a_member();
        stored.caps = Some(caps::built(&[cap::CHAT_DELETE]));
        self.host.upsert_chat(stored);
    }

    /// How the account came to be outside of the room of a chat that is kept,
    /// and the time of the last message from before that.
    fn outside(&self, chat: &str) -> Option<(Membership, Timestamp)> {
        let note = self.links.note(&format!("{OUTSIDE}{chat}"))?;
        let (how, last) = note.split_once(' ')?;
        let membership = match how {
            "banned" => Membership::Banned,
            "removed" => Membership::Removed,
            _ => Membership::Left,
        };
        Some((membership, last.parse().ok()?))
    }

    /// Takes a chat back to what it was before the account was invited to it
    /// again. False when it had never been in it.
    pub fn shut_again(&self, chat: &str) -> bool {
        let Some((membership, _)) = self.outside(chat) else { return false };
        self.shut(chat, membership);
        true
    }

    /// The account is in the room again. Returns the time of the last message
    /// from before, when the chat was kept meanwhile.
    pub fn back_in(&self, chat: &str) -> Option<Timestamp> {
        let (_, last) = self.outside(chat)?;
        self.links.take_note(&format!("{OUTSIDE}{chat}"));
        Some(last)
    }
}
