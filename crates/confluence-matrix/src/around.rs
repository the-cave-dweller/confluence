//! The history around a message or a date, which may lie far before what is
//! stored.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, bail};
use confluence_core::model::{Anchor, Content, Message, Timestamp};
use futures_util::StreamExt;
use matrix_sdk::Room;
use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::client::room::get_event_by_timestamp::v1::Request;
use matrix_sdk::ruma::events::AnyStateEvent;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, UInt};
use serde_json::Value;

use crate::backend::Session;
use crate::sync::json;
use crate::{errors, mapping, say};

/// Pages read forward from a place for something that comes after it, and the
/// events of each.
const PAGES: usize = 10;
const PAGE: u32 = 50;

/// A stretch of a room, oldest first.
struct Window {
    events: Vec<TimelineEvent>,
    /// Where the server goes on after it.
    next: Option<String>,
}

/// What became of asking a server for the event of a date.
enum Dated {
    Found(OwnedEventId),
    Nothing,
    /// The server has no such address.
    Unknown,
}

impl Session {
    /// Stores the messages around one of them. False when it is not there any
    /// more, or not for this account, or when nothing of it is to be shown.
    pub async fn load_around(self: &Arc<Self>, chat: &str, message: &str, limit: u32) -> Result<bool> {
        // One that only this device has is nothing the server could be asked for.
        let Ok(id) = EventId::parse(message) else { return Ok(false) };
        for room in self.rooms_of(chat)? {
            if self.around_in_cache(&room, &id, limit as usize / 2).await?
                || self.window(&room, &id, limit).await?.is_some()
            {
                // One that was sent again stands under its last id.
                let shown = self.links.latest(message);
                return Ok(self.host.get_message(&self.account, chat, &shown).is_some());
            }
        }
        Ok(false)
    }

    /// Whether the library has the message with enough on both sides. What the
    /// service lacks of that is stored.
    async fn around_in_cache(self: &Arc<Self>, room: &Room, id: &EventId, half: usize) -> Result<bool> {
        // On the far side of a hole they are not neighbours.
        if self.links.gaps().iter().any(|gap| gap.chat == room.room_id().as_str()) {
            return Ok(false);
        }
        let events = self.event_cache(room).await?.events().await?;
        let Some(place) = events.iter().position(|event| event.event_id() == Some(id)) else { return Ok(false) };
        if place < half || events.len() <= place + half {
            return Ok(false);
        }
        self.ingest_history(room, &events[place - half..=place + half]).await;
        Ok(true)
    }

    /// Reads a stretch of a room from the server and stores it. `limit` counts
    /// the events of both sides together.
    async fn window(self: &Arc<Self>, room: &Room, id: &EventId, limit: u32) -> Result<Option<Window>> {
        let context = match room.event_with_context(id, true, UInt::from(limit), None).await {
            Ok(context) => context,
            Err(e) if errors::absent(&e) => return Ok(None),
            Err(e) => return Err(errors::refused(e).context(say::NO_OLDER)),
        };
        let Some(event) = context.event else { return Ok(None) };
        let mut events: Vec<TimelineEvent> = context.events_before.into_iter().rev().collect();
        events.push(event);
        events.extend(context.events_after);
        self.store_window(room, &events, &context.state).await;
        Ok(Some(Window { events, next: context.next_batch_token }))
    }

    pub async fn store_window(self: &Arc<Self>, room: &Room, events: &[TimelineEvent], state: &[Raw<AnyStateEvent>]) {
        let chat = self.chat_of(room);
        // The server sends the members of these events with them, and the
        // library does not keep those.
        let named = |event: &Raw<AnyStateEvent>| {
            let event: Value = event.deserialize_as_unchecked().ok()?;
            let user = event["state_key"].as_str().filter(|_| event["type"] == "m.room.member")?;
            Some((user.to_string(), event["content"]["displayname"].as_str()?.to_string()))
        };
        let names: HashMap<String, String> = state.iter().filter_map(named).collect();
        let direct = self.is_direct(room);
        self.ingest_named(room, direct, events, true, names, |_| false).await;
        let mut stored = Vec::new();
        for event in events {
            let Some(id) = event.event_id() else { continue };
            if self.host.get_message(&self.account, &chat, id.as_str()).is_some() {
                stored.push(id.to_string());
            } else if mapping::makes_a_message(&json(event)) {
                log::debug!("[matrix] {id} of {} is not shown", room.room_id());
            }
        }
        self.links.add_window(&chat, &stored);
    }

    /// Stores the messages at a place of a chat and returns the first of them.
    pub async fn load_at(self: &Arc<Self>, chat: &str, anchor: &Anchor, limit: u32) -> Result<Option<String>> {
        match anchor {
            Anchor::Message(id) => Ok(self.load_around(chat, id, limit).await?.then(|| id.clone())),
            Anchor::Time(ts) => self.load_date(chat, *ts, limit).await,
            Anchor::FirstUnread => {
                let shown = |message: &Message| message.content != Content::Deleted;
                self.first_after(chat, None, limit, shown).await
            }
            Anchor::NextMention { after } => {
                let mentions = |message: &Message| message.mention && !message.outgoing;
                self.first_after(chat, after.as_deref(), limit, mentions).await
            }
            // Matrix does not count the reactions that were not seen.
            Anchor::NextReaction { .. } => Ok(None),
        }
    }

    async fn load_date(self: &Arc<Self>, chat: &str, ts: Timestamp, limit: u32) -> Result<Option<String>> {
        let rooms = self.rooms_of(chat)?;
        // The first message from there on, or else the last one before.
        let tries = rooms.iter().rev().map(|room| (room, true)).chain(rooms.iter().map(|room| (room, false)));
        for (room, since) in tries {
            let id = match self.event_at(room, ts, since).await? {
                Dated::Found(id) => id,
                Dated::Nothing => continue,
                Dated::Unknown => return Ok(None),
            };
            let Some(window) = self.window(room, &id, limit).await? else { continue };
            let place = window.events.iter().position(|event| event.event_id() == Some(&*id)).unwrap_or(0);
            let (before, after) = window.events.split_at(place);
            let shown = |event: &TimelineEvent| {
                let id = event.event_id()?.to_string();
                self.host.get_message(&self.account, chat, &id).map(|_| id)
            };
            if let Some(id) = after.iter().find_map(shown).or_else(|| before.iter().rev().find_map(shown)) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    async fn event_at(&self, room: &Room, ts: Timestamp, since: bool) -> Result<Dated> {
        let time = MilliSecondsSinceUnixEpoch(UInt::try_from(ts.max(0)).unwrap_or(UInt::MAX));
        let id = room.room_id().to_owned();
        let request = if since { Request::since(id, time) } else { Request::until(id, time) };
        match self.client.send(request).await.map_err(matrix_sdk::Error::from) {
            Ok(answer) => Ok(Dated::Found(answer.event_id)),
            Err(e) if errors::unrecognized(&e) => Ok(Dated::Unknown),
            Err(e) if errors::absent(&e) => Ok(Dated::Nothing),
            Err(e) => Err(errors::refused(e).context(say::NO_OLDER)),
        }
    }

    /// Until where the account has read a room.
    async fn read_marker(&self, room: &Room) -> Option<OwnedEventId> {
        let marker = self.room_data(room, "m.fully_read").await?;
        EventId::parse(marker["event_id"].as_str()?).ok()
    }

    /// Reads forward from a message, or else from where the account has read,
    /// until one that `wanted` picks.
    async fn first_after(
        self: &Arc<Self>,
        chat: &str,
        start: Option<&str>,
        limit: u32,
        wanted: impl Fn(&Message) -> bool,
    ) -> Result<Option<String>> {
        // Nothing is unread in a room that was replaced.
        let room = self.room(chat)?;
        let start = match start {
            Some(id) => EventId::parse(id).ok(),
            None => self.read_marker(&room).await,
        };
        let Some(start) = start else { return Ok(None) };
        let found = |events: &[TimelineEvent]| {
            let ids = events.iter().filter_map(|event| event.event_id());
            let stored = ids.filter_map(|id| self.host.get_message(&self.account, chat, id.as_str()));
            stored.into_iter().find(|message| wanted(message)).map(|message| message.id)
        };
        let Some(window) = self.window(&room, &start, limit).await? else { return Ok(None) };
        let place = window.events.iter().position(|event| event.event_id() == Some(&*start));
        if let Some(id) = found(&window.events[place.map_or(0, |place| place + 1)..]) {
            return Ok(Some(id));
        }
        let mut next = window.next;
        for _ in 0..PAGES {
            let Some(token) = next.take() else { break };
            let mut options = MessagesOptions::forward().from(token.as_str());
            options.limit = UInt::from(PAGE);
            let page = room.messages(options).await;
            let page = page.map_err(|e| errors::refused(e).context(say::NO_OLDER))?;
            self.store_window(&room, &page.chunk, &page.state).await;
            if let Some(id) = found(&page.chunk) {
                return Ok(Some(id));
            }
            next = page.end.filter(|end| *end != token);
        }
        Ok(None)
    }

    /// Reads the messages again whose keys arrive and that the library does not
    /// have, as those of a window.
    pub async fn watch_late_keys(self: Arc<Self>) {
        let Some(keys) = self.client.encryption().room_keys_received_stream().await else { return };
        let mut keys = std::pin::pin!(keys);
        while let Some(received) = keys.next().await {
            for key in received.unwrap_or_default() {
                let Some(room) = self.client.get_room(&key.room_id) else { continue };
                if let Err(e) = self.unlock(&room, &key.session_id).await {
                    log::debug!("[matrix] late keys of {}: {e:#}", key.room_id);
                }
            }
        }
    }

    async fn unlock(self: &Arc<Self>, room: &Room, session: &str) -> Result<()> {
        for id in self.links.waiting_for(room.room_id().as_str(), session) {
            let Ok(id) = EventId::parse(id) else { continue };
            if self.event_cache(room).await?.find_event(&id).await?.is_some() {
                continue;
            }
            match room.event(&id, None).await {
                Ok(event) if !event.kind.is_utd() => {
                    self.ingest_history(room, &[event]).await;
                }
                Ok(_) => {}
                Err(e) => bail!(e),
            }
        }
        Ok(())
    }
}
