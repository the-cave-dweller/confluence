//! Rooms that were replaced: an upgrade makes a new room, and both are one
//! chat.

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::model::Message;
use matrix_sdk::cross_process_lock::MappedCrossProcessLockState;
use matrix_sdk::deserialized_responses::{RawAnySyncOrStrippedState, TimelineEvent};
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::{EventId, OwnedServerName, RoomId, RoomOrAliasId, UserId};
use matrix_sdk::{Room, RoomState};

use crate::backend::Session;
use crate::pins::PINS;
use crate::{errors, say};

/// Rooms followed from one to the next. More than one or two is a mistake, or
/// a circle somebody made.
const LONGEST_CHAIN: usize = 10;

impl Session {
    /// The room that took the place of another, when the account is in it and
    /// each of the two names the other: anybody can make a room that claims to
    /// be the next of one, or point at one from another.
    fn next_room(&self, room: &Room) -> Option<Room> {
        let next = self.client.get_room(&room.successor_room()?.room_id)?;
        let back = next.predecessor_room()?.room_id;
        (next.state() == RoomState::Joined && back == room.room_id()).then_some(next)
    }

    /// The room that another one took the place of, seen from the other side.
    fn room_before(&self, room: &Room) -> Option<Room> {
        let before = self.client.get_room(&room.predecessor_room()?.room_id)?;
        let next = before.successor_room()?.room_id;
        (next == room.room_id()).then_some(before)
    }

    /// The rooms before one that the account is still in and that are chats of
    /// their own.
    pub fn rooms_before(&self, room: &Room) -> Vec<Room> {
        let mut rooms: Vec<Room> = Vec::new();
        let mut last = room.clone();
        while rooms.len() < LONGEST_CHAIN {
            // Whatever the other room says: so does the library.
            let Some(before) = last.predecessor_room().and_then(|before| self.client.get_room(&before.room_id)) else {
                break;
            };
            last = before.clone();
            rooms.push(before);
        }
        rooms.retain(|room| {
            room.state() == RoomState::Joined && self.host.get_chat(&self.account, room.room_id().as_str()).is_some()
        });
        rooms
    }

    /// The id of the chat a room belongs to.
    pub fn chat_of(&self, room: &Room) -> String {
        self.links.replaced(room.room_id().as_str()).unwrap_or_else(|| room.room_id().to_string())
    }

    /// The rooms of a chat, the newest first.
    pub fn rooms_of(&self, chat: &str) -> Result<Vec<Room>> {
        let mut rooms = vec![self.room(chat)?];
        let old = self.links.rooms_of(chat);
        while let Some(before) = rooms.last().and_then(|room| self.room_before(room)) {
            let known = rooms.iter().any(|room| room.room_id() == before.room_id());
            if known || !old.iter().any(|id| before.room_id() == id.as_str()) {
                break;
            }
            rooms.push(before);
        }
        Ok(rooms)
    }

    /// A message of a chat, and the room it is in.
    pub async fn find_event(&self, chat: &str, id: &EventId) -> Result<(Room, TimelineEvent)> {
        let mut first = None;
        for room in self.rooms_of(chat)? {
            match room.load_or_fetch_event(id, None).await {
                Ok(event) => return Ok((room, event)),
                Err(e) => first = first.or(Some(errors::refused(e))),
            }
        }
        Err(first.map_or_else(|| anyhow!(say::NOT_FOUND), |error| error.context(say::NOT_FOUND)))
    }

    /// Makes the rooms that this one follows, or that follow it, one chat with
    /// the last of them.
    pub fn fold(self: &Arc<Self>, room: &Room) {
        // Without it the messages would stay behind in a chat that is gone.
        if !self.host.keeps_identity() {
            return;
        }
        let mut newest = room.clone();
        for _ in 0..LONGEST_CHAIN {
            let Some(next) = self.next_room(&newest) else { break };
            newest = next;
        }
        let mut old: Vec<Room> = Vec::new();
        while old.len() < LONGEST_CHAIN {
            let Some(before) = self.room_before(old.last().unwrap_or(&newest)) else { break };
            if before.room_id() == newest.room_id() || old.iter().any(|room| room.room_id() == before.room_id()) {
                break;
            }
            old.push(before);
        }
        old.retain(|room| self.host.get_chat(&self.account, room.room_id().as_str()).is_some());
        if old.is_empty() || newest.state() != RoomState::Joined {
            return;
        }
        let session = self.clone();
        self.spawn(async move {
            // The one that was in use last says the most.
            for room in old {
                session.fold_into(&room, &newest).await;
            }
        });
    }

    async fn fold_into(self: &Arc<Self>, old: &Room, newest: &Room) {
        let (from, to) = (old.room_id().as_str(), newest.room_id().as_str());
        let _folding = self.folding.lock().await;
        let there = |chat| self.host.get_chat(&self.account, chat).is_some();
        if !there(from) || !there(to) {
            return;
        }
        if let Err(e) = self.copy_place(old, newest).await {
            log::warn!("[matrix] the place of {from} in the list was not kept: {e:#}");
        }
        let messages = self.stored_messages(from, old.room_id()).await;
        // Nothing of a sync is handed over in between.
        let _handing = self.handing.lock().await;
        if !there(from) || !there(to) {
            return;
        }
        let pins = self.pins(newest);
        let frozen = |message: Message| {
            let pinned = pins.iter().any(|id| id.as_str() == message.id);
            Message { frozen: true, pinned, ..message }
        };
        // Read again: one may have changed since.
        let messages = messages.iter().filter_map(|id| self.host.get_message(&self.account, from, id));
        let messages: Vec<Message> = messages.filter(|message| !message.frozen).map(frozen).collect();
        if !messages.is_empty() {
            self.host.upsert_messages(messages);
        }
        self.links.save_replaced(from, to);
        self.links.take_note(&format!("{PINS}{from}"));
        self.host.rename_chat(&self.account, from, to, None);
        log::info!("[matrix] {from} was replaced by {to}, which goes on with its chat");
    }

    /// Ids of all that may be stored of a room.
    async fn stored_messages(&self, chat: &str, room: &RoomId) -> Vec<String> {
        let mut ids = self.links.window(chat);
        match self.cached_events(room).await {
            Ok(events) => ids.extend(events.iter().filter_map(|event| event.event_id()).map(ToString::to_string)),
            Err(e) => log::warn!("[matrix] events of {room}: {e:#}"),
        }
        ids
    }

    pub async fn cached_events(&self, room: &RoomId) -> Result<Vec<TimelineEvent>> {
        let store = self.client.event_cache_store().lock().await?;
        let (MappedCrossProcessLockState::Clean(store) | MappedCrossProcessLockState::Dirty(store)) = store;
        Ok(store.get_room_events(room, None, None).await?)
    }

    /// Pins, mutes and archives the new room as the old one was, where it has
    /// nothing of its own.
    async fn copy_place(self: &Arc<Self>, old: &Room, newest: &Room) -> Result<()> {
        let (from, to) = (old.room_id().as_str(), newest.room_id().as_str());
        let stored = |chat| self.host.get_chat(&self.account, chat).context(say::NOT_IN_CHAT);
        let (before, after) = (stored(from)?, stored(to)?);
        if before.pinned && !after.pinned && !after.archived {
            self.set_pinned(newest, true).await?;
        }
        if before.archived && !after.archived && !after.pinned {
            self.set_archived(newest, true).await?;
        }
        if before.muted && !after.muted {
            self.set_muted(newest, before.muted_until).await?;
        }
        Ok(())
    }

    /// Enters the room that took the place of one. Returns the id of its chat.
    pub async fn join_successor(&self, room: &Room) -> Result<String> {
        let Some(next) = room.successor_room() else { return Err(Refused(say::NOT_IN_CHAT.into()).into()) };
        // Its own server may not have heard of the new room.
        let server = self.tombstone_server(room).await;
        let id = <&RoomOrAliasId>::from(&*next.room_id);
        let joined = self.client.join_room_by_id_or_alias(id, server.as_slice()).await;
        Ok(joined.map_err(errors::refused).context(say::NOT_CHANGED)?.room_id().to_string())
    }

    async fn tombstone_server(&self, room: &Room) -> Option<OwnedServerName> {
        let event = room.get_state_event(StateEventType::RoomTombstone, "").await.ok()??;
        let sender = match &event {
            RawAnySyncOrStrippedState::Sync(raw) => raw.get_field::<String>("sender"),
            RawAnySyncOrStrippedState::Stripped(raw) => raw.get_field::<String>("sender"),
        };
        Some(UserId::parse(sender.ok()??).ok()?.server_name().to_owned())
    }
}
