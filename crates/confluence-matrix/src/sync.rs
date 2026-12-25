//! The sync loop and the processing of its responses.
//!
//! Uses the classic `/sync` rather than sliding sync: every homeserver has it,
//! and it is what clients known to work with Beeper's bridged rooms use.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use futures_util::pin_mut;
use matrix_sdk::config::{SyncSettings, SyncToken};
use matrix_sdk::cross_process_lock::MappedCrossProcessLockState;
use matrix_sdk::deserialized_responses::{TimelineEvent, TimelineEventKind, UnableToDecryptReason};
use matrix_sdk::encryption::recovery::RecoveryState;
use matrix_sdk::event_cache::{DecryptionRetryRequest, EventCacheError, RedecryptorReport};
use matrix_sdk::linked_chunk::{ChunkContent, LinkedChunkId};
use matrix_sdk::media::MediaFormat;
use matrix_sdk::ruma::api::client::filter::{Filter, FilterDefinition};
use matrix_sdk::ruma::api::client::sync::sync_events::v3;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{EventId, OwnedEventId, RoomId, UInt};
use matrix_sdk::store::StateStoreDataKey;
use matrix_sdk::sync::{JoinedRoomUpdate, State, SyncResponse};
use matrix_sdk::{Room, RoomState};
use serde_json::Value;
use confluence_core::model::{AccountState, ChatKind, Content, MediaKind, Membership, Message, Timestamp};

use crate::backend::Session;
use crate::inbox;
use crate::links::{Gap, Marks};
use crate::mapping::{self, Bridge, Mapped, RoomContext};
use crate::packs;
use crate::pins::PINNED;
use crate::rooms::Counted;
use crate::timeline::{apply_marks, start_timers};
use crate::{calls, media, say};

/// Set once the first sync has been stored.
const SYNCED: &str = "synced";
const POLL: Duration = Duration::from_secs(30);
/// The server may need minutes to prepare the first response of a big account.
const FIRST_SYNC: Duration = Duration::from_secs(600);
const SHORTEST_ROUND: Duration = Duration::from_millis(250);
/// Failures in a row before the account shows an error.
const QUIET_FAILURES: u32 = 2;
const LONGEST_WAIT: u64 = 60;
/// Older messages are no news when their key arrives or their chat is joined.
const RECENT: Timestamp = 10 * 60 * 1000;
/// Events asked for at a time to fill the hole a limited sync leaves in a chat.
const GAP_PAGE: u16 = 50;
/// Pause before each of those requests, so that a long absence does not take
/// the connection from the messages. The tests do not wait that long.
const GAP_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 250 });
/// Time the event cache gets to store a sync response, and the time it is
/// given when the response has no event to look for.
const TAKE_IN: Timestamp = 60 * 1000;
const SETTLE: Timestamp = 1000;
/// Longest wait before holes that keep failing are tried again. A new
/// connection tries them at once.
const LONGEST_GAP_WAIT: u64 = 60 * 60;
/// Token of the last sync response that was handed to the daemon whole.
pub const PROCESSED: &str = "processed";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// First sync of the account: everything is history.
    First,
    /// First response after a start: what arrived while away.
    CatchUp,
    Live,
}

/// Whether the server ended the session, so that only a new login helps.
pub fn session_ended(error: &matrix_sdk::Error) -> bool {
    matches!(
        error.client_api_error_kind(),
        Some(ErrorKind::UnknownToken(_) | ErrorKind::MissingToken | ErrorKind::UserDeactivated)
    )
}

/// Whether the server will not give the older events of a room, as opposed to
/// a failure that may pass.
fn refused(error: &matrix_sdk::Error) -> bool {
    error.as_client_api_error().is_some_and(|error| matches!(error.status_code.as_u16(), 400 | 403 | 404))
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs((1u64 << failures.saturating_sub(1).min(6)).min(LONGEST_WAIT))
}

fn settings(phase: Phase, failures: u32) -> SyncSettings {
    let mut filter = FilterDefinition::with_lazy_loading();
    filter.presence = Filter::ignore_all();
    // Enough for a preview at first; more later, so that gaps are rare.
    filter.room.timeline.limit = Some(UInt::from(if phase == Phase::First { 10u32 } else { 50 }));
    let timeout = match phase {
        Phase::First => FIRST_SYNC,
        // Returns at once, to be online soon. The limit of the request is added
        // to this, so a slow answer gets more time at each attempt.
        Phase::CatchUp => POLL * failures.min(10),
        Phase::Live => POLL,
    };
    let token = match phase {
        // Repeats a first sync that was interrupted before it was stored.
        Phase::First => SyncToken::NoToken,
        _ => SyncToken::ReusePrevious,
    };
    SyncSettings::new()
        .token(token)
        .filter(v3::Filter::FilterDefinition(filter))
        .timeout(timeout)
        // A background service must not show the user as online all day.
        .set_presence(PresenceState::Offline)
}

pub fn json(event: &TimelineEvent) -> Value {
    let mut json: Value = event.raw().deserialize_as_unchecked().unwrap_or(Value::Null);
    // The SDK corrects times set in the future, which would pin a chat on top.
    if let (Some(ts), Some(event)) = (event.timestamp(), json.as_object_mut()) {
        event.insert("origin_server_ts".to_string(), i64::from(ts.get()).into());
    }
    json
}

pub fn now() -> Timestamp {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as Timestamp)
}

impl Session {
    pub async fn sync_loop(self: Arc<Self>) {
        let mut phase = if self.links.flag(SYNCED) { Phase::CatchUp } else { Phase::First };
        if phase == Phase::CatchUp {
            self.recover().await;
            let session = self.clone();
            self.spawn(async move { session.refresh_all().await });
        }
        let mut failures = 0;
        let mut processed = None;
        loop {
            let started = Instant::now();
            match self.client.sync_once(settings(phase, failures)).await {
                Ok(response) => {
                    {
                        // A stop waits for this: the SDK has stored the
                        // response and will not give it again.
                        let _handing = self.handing.lock().await;
                        let token = response.next_batch.clone();
                        self.process(response, phase).await;
                        // A server with nothing new repeats its token.
                        if processed.as_ref() != Some(&token) {
                            self.links.set_note(PROCESSED, &token);
                            processed = Some(token);
                        }
                    }
                    if failures > 0 || phase != Phase::Live {
                        self.host.account_state(&self.account, AccountState::Online);
                        log::info!("[matrix] {} online", self.account);
                    }
                    self.online.store(true, Ordering::Relaxed);
                    if failures > 0 || phase != Phase::Live {
                        self.pack_wake.notify_one();
                        self.gap_wake.notify_one();
                        self.recovery_wake.notify_one();
                        self.bridge_wake.notify_one();
                    }
                    if phase != Phase::Live {
                        self.links.set_flag(SYNCED);
                        let session = self.clone();
                        self.spawn(async move {
                            session.refresh_profile().await;
                            if session.ask_upload_limit().await {
                                session.refresh_all().await;
                                // The daemon asks for the limits again. By now
                                // the server may have ended the session.
                                if session.online.load(Ordering::Relaxed) {
                                    session.host.account_state(&session.account, AccountState::Online);
                                }
                            }
                        });
                    }
                    if self.mutes_ended() {
                        self.spawn(self.clone().end_mutes());
                    }
                    failures = 0;
                    phase = Phase::Live;
                    tokio::time::sleep(SHORTEST_ROUND.saturating_sub(started.elapsed())).await;
                }
                Err(e) if session_ended(&e) => {
                    self.online.store(false, Ordering::Relaxed);
                    log::warn!("[matrix] {}: the server ended the session", self.account);
                    self.host.account_state(&self.account, AccountState::NeedsLogin);
                    return;
                }
                Err(e) => {
                    self.online.store(false, Ordering::Relaxed);
                    failures += 1;
                    log::warn!("[matrix] sync of {} failed ({failures}): {e}", self.account);
                    let state = if failures > QUIET_FAILURES {
                        AccountState::Error { message: "No connection to the server".into() }
                    } else {
                        AccountState::Connecting
                    };
                    self.host.account_state(&self.account, state);
                    tokio::select! {
                        () = tokio::time::sleep(backoff(failures)) => {}
                        () = self.wake.notified() => {}
                    }
                }
            }
        }
    }

    async fn refresh_profile(&self) {
        if let Ok(name) = self.client.account().get_display_name().await {
            self.host.account_profile(&self.account, self.me.as_str(), name.as_deref());
        }
    }

    pub async fn refresh_all(self: &Arc<Self>) {
        for room in self.client.joined_rooms() {
            self.refresh_chat(&room, 0, None).await;
        }
        for room in self.client.joined_rooms() {
            self.fold(&room);
        }
        self.refresh_invitations(false).await;
    }

    /// Hands over what is left of a sync response that the SDK stored and this
    /// program did not finish with, because it was stopped in between. Only
    /// what the event cache kept of it can be found again.
    async fn recover(self: &Arc<Self>) {
        let token = self.client.state_store().get_kv_data(StateStoreDataKey::SyncToken).await;
        let Some(token) = token.ok().flatten().and_then(|token| token.into_sync_token()) else { return };
        if self.links.note(PROCESSED).as_deref() == Some(token.as_str()) {
            return;
        }
        log::info!("[matrix] {}: taking up a sync that was cut short", self.account);
        for room in self.client.left_rooms() {
            self.left(room.room_id(), None).await;
        }
        self.refresh_invitations(true).await;
        for room in self.client.joined_rooms() {
            if let Err(e) = self.recover_room(&room).await {
                log::warn!("[matrix] sync cut short in {}: {e:#}", room.room_id());
            }
        }
        self.links.set_note(PROCESSED, &token);
    }

    /// The newest events the SDK stored of a room. Read from its store: the
    /// event cache would keep them in memory, and this is asked of every room.
    pub async fn newest_stored(&self, room: &Room) -> anyhow::Result<Vec<TimelineEvent>> {
        let store = self.client.event_cache_store().lock().await?;
        let (MappedCrossProcessLockState::Clean(store) | MappedCrossProcessLockState::Dirty(store)) = store;
        let (chunk, _) = store.load_last_chunk(LinkedChunkId::Room(room.room_id())).await?;
        Ok(match chunk.map(|chunk| chunk.content) {
            Some(ChunkContent::Items(events)) => events,
            _ => Vec::new(),
        })
    }

    /// Hands over the newest events the SDK stored of a room that the daemon
    /// does not have. It asks the server for nothing: what may be missing
    /// before them is left to the filling of holes.
    async fn recover_room(self: &Arc<Self>, room: &Room) -> anyhow::Result<()> {
        if self.hidden(room).await {
            return Ok(());
        }
        let chat = room.room_id().as_str();
        let events = self.newest_stored(room).await?;
        self.note_order(chat, &events.iter().map(json).collect::<Vec<_>>());
        let stored = |event: &TimelineEvent| {
            event.event_id().is_some_and(|id| self.host.get_message(&self.account, chat, id.as_str()).is_some())
        };
        // Responses are handed over in order, so what is missing comes last.
        let handed = events.iter().rposition(stored).map_or(0, |last| last + 1);
        let missed = &events[handed..];
        if missed.is_empty() {
            return Ok(());
        }
        let (before, last) = self.opened(chat);
        let newest = missed.iter().filter_map(|e| e.timestamp()).map(|ts| ts.get().into()).max().unwrap_or(0);
        let Some(kind) = self.refresh_chat(room, newest, None).await else { return Ok(()) };
        // Read from the store, an event without push actions has none that
        // ask for a notification.
        let announced = |event: &TimelineEvent| event.push_actions().is_some() && announces(event);
        let recent = now() - RECENT;
        let notify = |event: &TimelineEvent| {
            event.timestamp().is_some_and(|ts| Timestamp::from(ts.get()) > recent) && announced(event)
        };
        if self.ingest(room, kind == ChatKind::Direct, missed, false, notify).await == 0 {
            return Ok(());
        }
        // For a server that does not count the unread messages.
        let arrived = missed.iter().filter(|e| announced(e) && e.sender().is_some_and(|sender| sender != self.me));
        let arrived = count(arrived.filter(|e| stored(e)));
        if arrived.unread > 0 {
            let counted = arrived.after(before.as_ref());
            self.refresh_chat(room, newest, Some(counted)).await;
        }
        // Nothing the daemon had is in sight: the response may reach further
        // back than these events, or have left a hole.
        if handed == 0
            && let Some(since) = last
        {
            let gap = Gap { chat: chat.to_string(), since, head: String::new(), opened: now() };
            self.links.open_gap(&gap);
        }
        Ok(())
    }

    pub fn is_direct(&self, room: &Room) -> bool {
        self.host.get_chat(&self.account, &self.chat_of(room)).is_some_and(|chat| chat.kind == ChatKind::Direct)
    }

    async fn process(self: &Arc<Self>, response: SyncResponse, phase: Phase) {
        for (id, update) in response.rooms.left {
            self.left(&id, Some(update)).await;
        }
        let waiting = response.rooms.invited.keys().chain(response.rooms.knocked.keys());
        for room in waiting.filter_map(|id| self.client.get_room(id)) {
            match room.state() {
                RoomState::Invited => self.invited(&room, phase != Phase::First).await,
                RoomState::Knocked => self.knocked(&room).await,
                _ => {}
            }
        }
        let kinds: Vec<String> =
            response.account_data.iter().filter_map(|e| e.get_field("type").ok().flatten()).collect();
        let changed = |kind: &str| kinds.iter().any(|k| k == kind);
        kinds.iter().for_each(|kind| self.heard(None, kind));
        if changed(inbox::PUSH_RULES) {
            self.heard_rules();
        }
        let mut pins = changed(inbox::TOP_ORDER);
        for (id, update) in response.rooms.joined {
            if let Some(room) = self.client.get_room(&id) {
                pins |= self.joined(&room, update, phase).await;
            }
        }
        if kinds.iter().any(|kind| packs::is_pack_data(kind)) {
            self.packs_changed();
        }
        if phase == Phase::First {
            return;
        }
        // These decide the kind and the muting of rooms without new events, and
        // who is blocked.
        if [inbox::PUSH_RULES, "m.direct", "m.ignored_user_list"].into_iter().any(changed) {
            self.refresh_all().await;
        } else if pins {
            self.refresh_pinned().await;
        }
    }

    /// Returns whether a chat came to the top of the list, left it or moved
    /// there.
    async fn joined(self: &Arc<Self>, room: &Room, update: JoinedRoomUpdate, phase: Phase) -> bool {
        let chat = room.room_id().as_str();
        let mut pins = false;
        for kind in update.account_data.iter().filter_map(|e| e.get_field::<String>("type").ok().flatten()) {
            pins |= kind == inbox::TAGS;
            self.heard(Some(chat), &kind);
        }
        let state = match &update.state {
            State::Before(events) | State::After(events) => events,
        };
        let mut changes: Vec<(String, String)> = state
            .iter()
            .filter_map(|e| Some((e.get_field("type").ok()??, e.get_field("state_key").ok()??)))
            .collect();
        changes.extend(update.timeline.events.iter().map(|e| e.raw()).filter_map(|e| {
            Some((e.get_field::<String>("type").ok()??, e.get_field::<String>("state_key").ok()??))
        }));
        if !changes.is_empty() {
            self.forget_bridge(chat);
        }
        if changes.iter().any(|(kind, _)| packs::is_room_pack(kind)) {
            self.packs_changed();
        }
        for (_, user) in changes.iter().filter(|(kind, _)| kind == "m.room.member") {
            self.forget_person(user);
        }
        let events = &update.timeline.events;
        if self.links.replaced(chat).is_some() {
            // Little comes to a room that another one took the place of.
            let direct = self.is_direct(room);
            self.ingest(room, direct, events, false, |_| false).await;
            return pins;
        }
        let (before, last) = self.opened(chat);
        let known = before.is_some();
        let entered = before.as_ref().is_none_or(|chat| chat.membership != Membership::Member);
        let newest = events.iter().filter_map(|e| e.timestamp()).map(|ts| ts.get().into()).max().unwrap_or(0);
        // Whether the chat is archived depends on it.
        if self.beeper {
            self.note_order(chat, &events.iter().map(json).collect::<Vec<_>>());
        }
        // Until where the account has read, here or on another device: the
        // newest of the events its receipts name.
        let mut read_now: Option<Place> = None;
        for raw in &update.ephemeral {
            let Ok(event) = raw.deserialize_as_unchecked::<Value>() else { continue };
            for id in own_receipts(&event["content"], self.me.as_str()) {
                let place = match events.iter().find(|e| e.event_id() == Some(&*id)) {
                    Some(event) => Place::of(event),
                    None => self.event_place(room, &id).await,
                };
                read_now = match (read_now, place) {
                    (Some(old), Some(new)) if !new.after(&old) => Some(old),
                    (old, new) => new.or(old),
                };
            }
        }
        let read = |event: &TimelineEvent| match (Place::of(event), &read_now) {
            (Some(place), Some(read_now)) => !place.after(read_now),
            _ => false,
        };
        let arrived = events.iter().filter(|e| announces(e) && e.sender().is_some_and(|sender| sender != self.me));
        let arrived = count(arrived.filter(|e| e.timestamp().is_some() && !read(e)));
        let counted = match (phase, &read_now) {
            (Phase::First, None) => Counted::default(),
            (_, Some(_)) => arrived,
            _ => arrived.after(before.as_ref()),
        };
        let Some(kind) = self.refresh_chat(room, newest, Some(counted)).await else { return pins };

        let recent = now() - RECENT;
        let notify = |event: &TimelineEvent| {
            if !known && event.timestamp().is_none_or(|ts| Timestamp::from(ts.get()) < recent) {
                return false;
            }
            // Skips what was already read on another device.
            phase != Phase::First && !read(event) && announces(event)
        };
        self.ingest(room, kind == ChatKind::Direct, events, phase == Phase::First, notify).await;
        self.ephemeral(room, &update).await;
        if let Some(read) = &read_now {
            start_timers(&*self.host, &self.links, &self.account, chat, read.ts, false);
        }
        if changes.iter().any(|(kind, _)| kind == PINNED) {
            self.show_pins(room);
            if self.is_watched(chat) {
                self.fetch_pins(room);
            }
        }
        if entered && self.is_watched(chat) {
            // Until now there was nothing to ask about it.
            self.attend_again();
        }
        if phase != Phase::First && self.is_watched(chat) {
            self.page_changed(room, &changes).await;
        }
        self.fold(room);

        // Kept until it is filled, which may take longer than this run. With
        // nothing stored before it, what the sync left out is older history,
        // which is read when the chat asks for it.
        if update.timeline.limited && phase != Phase::First
            && let Some(since) = last
        {
            let head = events.last().and_then(|event| event.event_id()).map(ToString::to_string).unwrap_or_default();
            self.links.open_gap(&Gap { chat: chat.to_string(), since, head, opened: now() });
            self.gap_wake.notify_one();
        }
        pins
    }

    /// Converts and stores events, given oldest first. Returns how many
    /// messages are new.
    pub async fn ingest(
        self: &Arc<Self>,
        room: &Room,
        direct: bool,
        events: &[TimelineEvent],
        history: bool,
        notify: impl Fn(&TimelineEvent) -> bool,
    ) -> usize {
        self.ingest_named(room, direct, events, history, HashMap::new(), notify).await
    }

    /// What a chat is and who is in it, for reading its events.
    pub fn context<'a>(
        &'a self,
        chat: &'a str,
        direct: bool,
        bridge: &'a Bridge,
        names: &'a HashMap<String, String>,
    ) -> RoomContext<'a> {
        let (bot, bridged) = (bridge.bot.as_deref(), bridge.network.is_some());
        RoomContext { account: &self.account, chat, me: self.me.as_str(), direct, bot, bridged, names }
    }

    /// Why a message cannot be read.
    async fn why_locked(&self, reason: &UnableToDecryptReason, ts: Timestamp) -> &'static str {
        if matches!(reason, UnableToDecryptReason::MissingMegolmSession { withheld_code: Some(_) }) {
            return say::KEY_WITHHELD;
        }
        let here_since = Timestamp::from(self.client.encryption().device_creation_timestamp().await.get());
        if ts < here_since { say::BEFORE_DEVICE } else { say::KEY_AWAITED }
    }

    /// The event with which somebody started a call in a room, among those that
    /// just came: the first who joined it, when nobody else was in it.
    fn call_start(&self, room: &Room, events: &[Value]) -> Option<usize> {
        let joined: Vec<(usize, &str)> =
            events.iter().enumerate().filter_map(|(at, event)| Some((at, calls::joins(event)?))).collect();
        let first = joined.first()?.0;
        let there = room.active_room_call_participants();
        let new = |user: &str| joined.iter().any(|(_, one)| *one == user);
        (!there.is_empty() && there.iter().all(|user| new(user.as_str()))).then_some(first)
    }

    /// The same, with the names of people that are not in the store.
    pub async fn ingest_named(
        self: &Arc<Self>,
        room: &Room,
        direct: bool,
        events: &[TimelineEvent],
        history: bool,
        mut names: HashMap<String, String>,
        notify: impl Fn(&TimelineEvent) -> bool,
    ) -> usize {
        if events.is_empty() {
            return 0;
        }
        let id = room.room_id().as_str();
        let parsed: Vec<Value> = events.iter().map(json).collect();
        names.extend(self.names(room, parsed.iter().flat_map(mapping::mentioned_users)).await);
        let bridge = self.bridge(room).await;
        // From here on the room cannot become part of another chat.
        let chat = &*self.chat_of(room);
        if chat == id {
            self.note_order(chat, &parsed);
        }
        let context = self.context(chat, direct, &bridge, &names);
        let started = if history { None } else { self.call_start(room, &parsed) };
        let mut batch = self.batch(chat).in_room(id);
        for (place, (event, json)) in events.iter().zip(&parsed).enumerate() {
            let session = match &event.kind {
                TimelineEventKind::UnableToDecrypt { utd_info, .. } => {
                    Some(utd_info.session_id.as_deref().unwrap_or_default())
                }
                _ => None,
            };
            let locked = match &event.kind {
                TimelineEventKind::UnableToDecrypt { utd_info, .. } => {
                    let ts = event.timestamp().map_or(0, |ts| ts.get().into());
                    Some(self.why_locked(&utd_info.reason, ts).await)
                }
                _ => None,
            };
            let mut mapped = match started {
                Some(first) if first == place => calls::started(&context, json),
                _ => mapping::map_event(&context, json, locked),
            };
            let mut news = notify(event);
            if let Mapped::Message { message, .. } = &mut mapped {
                message.mention |= highlighted(event) && !matches!(message.content, Content::Service(_));
                // What a call is, only the event tells: the push rules may have
                // left its notice out with all the others.
                news |= !history && matches!(message.content, Content::Call { .. });
                if let Content::Media(media) = &mut message.content
                    && media.kind == MediaKind::Sticker
                {
                    media.pack = self.pack_of(&json["content"]).await;
                    if !message.outgoing {
                        self.note_received_pack(&json["content"], bridge.network.as_deref(), message.ts);
                    }
                }
            }
            batch.apply(mapped, session, news);
        }
        let added = self.settle(room, batch, history);
        // The first sync covers every room; previews can wait for a visit.
        if self.links.flag(SYNCED) {
            for json in &parsed {
                self.fetch_preview(chat, json);
                self.fetch_link_picture(chat, json);
            }
        }
        added
    }

    /// Downloads the small preview that came with an image or a video.
    fn fetch_preview(self: &Arc<Self>, chat: &str, event: &Value) {
        let Some(id) = event.get("event_id").and_then(Value::as_str) else { return };
        let Some(source) = mapping::sources(event).and_then(|s| s.thumbnail) else { return };
        let missing = self.host.get_message(&self.account, chat, id).is_some_and(|message| match message.content {
            Content::Media(m) => {
                // One that can be opened once is not shown before, nor after.
                let shows = matches!(m.kind, MediaKind::Image | MediaKind::Video) && !m.view_once;
                shows && m.thumbnail.is_none() && m.path.is_none()
            }
            _ => false,
        });
        if !missing || !self.first_attempt(id) {
            return;
        }
        let (session, chat, id) = (self.clone(), chat.to_string(), id.to_string());
        self.spawn(async move {
            if let Err(e) = session.store_preview(&chat, &id, source).await {
                log::debug!("[matrix] preview of {id}: {e:#}");
            }
        });
    }

    async fn store_preview(&self, chat: &str, id: &str, source: MediaSource) -> anyhow::Result<()> {
        let _permit = self.downloads.acquire().await?;
        let path = self.host.media_dir(&self.account).join(format!("{}-preview", media::file_stem(id)));
        if !path.exists() {
            media::download(&self.client, source, MediaFormat::File, &path, |_, _| ()).await?;
        }
        if let Some(mut message) = self.host.get_message(&self.account, chat, id)
            && let Content::Media(media) = &mut message.content
        {
            media.thumbnail = path.to_str().map(str::to_string);
            self.host.upsert_message(message, false);
        }
        Ok(())
    }

    /// Downloads the picture of the address in a message.
    fn fetch_link_picture(self: &Arc<Self>, chat: &str, event: &Value) {
        let Some(id) = event.get("event_id").and_then(Value::as_str) else { return };
        let Some(source) = event.get("content").and_then(mapping::preview_picture) else { return };
        let missing = |message: &Message| message.preview.as_ref().is_some_and(|preview| preview.image.is_none());
        let stored = self.host.get_message(&self.account, chat, id);
        if !stored.is_some_and(|message| missing(&message)) || !self.first_attempt(id) {
            return;
        }
        let (session, chat, id) = (self.clone(), chat.to_string(), id.to_string());
        self.spawn(async move {
            let Ok(_permit) = session.downloads.acquire().await else { return };
            let name = format!("{}-link-preview", media::file_stem(&id));
            let path = session.host.media_dir(&session.account).join(name);
            if !path.exists()
                && let Err(e) = media::download_small(&session.client, source, &path, mapping::LARGEST_PREVIEW).await
            {
                return log::debug!("[matrix] picture of an address in {id}: {e:#}");
            }
            if let Some(mut message) = session.host.get_message(&session.account, &chat, &id)
                && let Some(preview) = &mut message.preview
            {
                preview.image = path.to_str().map(str::to_string);
                session.host.upsert_message(message, false);
            }
        });
    }

    async fn ephemeral(&self, room: &Room, update: &JoinedRoomUpdate) {
        for raw in &update.ephemeral {
            let Ok(event) = raw.deserialize_as_unchecked::<Value>() else { continue };
            let content = &event["content"];
            match event["type"].as_str() {
                Some("m.typing") => {
                    let users = content["user_ids"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    self.show_writing(room, &users.collect::<Vec<_>>()).await;
                }
                Some("m.receipt") => self.receipts(room, content, &update.timeline.events).await,
                _ => {}
            }
        }
    }

    async fn receipts(&self, room: &Room, content: &Value, timeline: &[TimelineEvent]) {
        let chat = room.room_id().as_str();
        let bot = self.bridge(room).await.bot;
        let times: HashMap<&EventId, Timestamp> =
            timeline.iter().filter_map(|event| Some((event.event_id()?, event.timestamp()?.get().into()))).collect();
        let mut marks = Marks::default();
        for receipt in read_receipts(content, self.me.as_str(), bot.as_deref()) {
            let Ok(id) = <&EventId>::try_from(receipt.event) else { continue };
            let ts = match times.get(id) {
                Some(ts) => Some(*ts),
                None => self.event_time(room, id).await,
            };
            // An unknown event is older than everything stored.
            let Some(ts) = ts else { continue };
            if receipt.read {
                marks.read = marks.read.max(ts);
            }
            marks.delivered = marks.delivered.max(ts);
        }
        apply_marks(&*self.host, &self.links, &self.account, chat, marks);
        self.note_readers(room, content, &times).await;
    }

    async fn event_place(&self, room: &Room, id: &EventId) -> Option<Place> {
        if self.beeper
            && let Ok(cache) = self.event_cache(room).await
            && let Ok(Some(event)) = cache.find_event(id).await
        {
            return Place::of(&event);
        }
        Some(Place { ts: self.event_time(room, id).await?, order: None })
    }

    pub async fn event_time(&self, room: &Room, id: &EventId) -> Option<Timestamp> {
        if let Some(message) = self.host.get_message(&self.account, room.room_id().as_str(), id.as_str()) {
            return Some(message.ts);
        }
        let event = self.event_cache(room).await.ok()?.find_event(id).await.ok()??;
        event.timestamp().map(|ts| ts.get().into())
    }

    /// Fills the holes that limited syncs left in the chats, those of earlier
    /// runs included: a page of each in turn, so that a long one does not hold
    /// the others back.
    pub async fn gap_loop(self: Arc<Self>) {
        loop {
            self.gap_wake.notified().await;
            let mut failures = 0;
            loop {
                let gaps = self.links.gaps();
                if gaps.is_empty() {
                    break;
                }
                let mut answered = false;
                for gap in &gaps {
                    tokio::time::sleep(GAP_PAUSE).await;
                    match self.fill_page(gap).await {
                        Ok(closed) => {
                            answered = true;
                            if closed {
                                self.links.close_gap(gap);
                            }
                        }
                        Err(e) => log::warn!("[matrix] gap in {}: {e:#}", gap.chat),
                    }
                }
                // Nothing but failures: the connection is down, or the server
                // cannot give what is left.
                failures = if answered { 0 } else { failures + 1 };
                if failures > 0 {
                    let wait = (1u64 << (failures - 1).min(12)).min(LONGEST_GAP_WAIT);
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_secs(wait)) => {}
                        () = self.gap_wake.notified() => {}
                    }
                }
            }
        }
    }

    /// Reads one page back in a chat with a hole. True once the hole is
    /// closed: the page reached a message stored before it opened, lies
    /// wholly before it, or is the start of the chat.
    async fn fill_page(self: &Arc<Self>, gap: &Gap) -> anyhow::Result<bool> {
        let room = RoomId::parse(&gap.chat).ok().and_then(|id| self.client.get_room(&id));
        let Some(room) = room.filter(|room| room.state() == RoomState::Joined) else { return Ok(true) };
        let cache = self.event_cache(&room).await?;
        // The event cache takes the sync response in from another task. Until
        // then, reading back would start on the far side of the hole.
        let waited = now() - gap.opened;
        let taken_in = match EventId::parse(&gap.head) {
            Ok(head) => !(0..TAKE_IN).contains(&waited) || cache.find_event(&head).await?.is_some(),
            Err(_) => !(0..SETTLE).contains(&waited),
        };
        if !taken_in {
            return Ok(false);
        }
        let outcome = match cache.pagination().run_backwards_once(GAP_PAGE).await {
            Ok(outcome) => outcome,
            Err(EventCacheError::PaginationError(e)) if refused(&e) => {
                log::warn!("[matrix] the gap in {} stays: {e}", gap.chat);
                return Ok(true);
            }
            Err(e) => return Err(e.into()),
        };
        let events: Vec<TimelineEvent> = outcome.events.into_iter().rev().collect();
        let chat = self.chat_of(&room);
        // Pages read before the hole is reached, and the ones that fill it,
        // may hold stored messages too; those are newer.
        let reached = events.iter().filter_map(|event| event.event_id()).any(|id| {
            let stored = self.host.get_message(&self.account, &chat, id.as_str());
            stored.is_some_and(|message| message.ts <= gap.since)
        });
        // Something else read past the stored messages meanwhile: from here
        // on there is only the older history of the chat.
        let older = |event: &TimelineEvent| event.timestamp().is_some_and(|ts| Timestamp::from(ts.get()) < gap.since);
        let passed = !events.is_empty() && events.iter().all(older);
        let direct = self.is_direct(&room);
        self.ingest(&room, direct, &events, true, |_| false).await;
        if events.is_empty() && !outcome.from_network && !outcome.reached_start {
            // What the SDK answers once its client is gone.
            anyhow::bail!("the event cache gave nothing");
        }
        Ok(reached || passed || outcome.reached_start)
    }

    /// Replaces placeholders when the keys of their messages arrive.
    pub async fn watch_keys(self: Arc<Self>) {
        let Some(cache) = self.client.event_cache() else { return };
        let reports = cache.subscribe_to_decryption_reports();
        pin_mut!(reports);
        while let Some(report) = reports.next().await {
            match report {
                Ok(RedecryptorReport::ResolvedUtds { room_id, events }) => {
                    if let Some(room) = self.client.get_room(&room_id) {
                        self.decrypted(&room, events.into_iter().collect()).await;
                    }
                }
                Ok(RedecryptorReport::Lagging | RedecryptorReport::BackupAvailable) | Err(_) => {
                    self.retry_undecrypted();
                }
            }
        }
    }

    async fn decrypted(self: &Arc<Self>, room: &Room, ids: Vec<OwnedEventId>) {
        if room.state() != RoomState::Joined || self.hidden(room).await {
            return;
        }
        let Ok(cache) = self.event_cache(room).await else { return };
        let mut events = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(Some(event)) = cache.find_event(&id).await
                && !event.kind.is_utd()
            {
                events.push(event);
            }
        }
        events.sort_by_key(|event| event.timestamp());
        let recent = now() - RECENT;
        let direct = self.is_direct(room);
        let notify = |event: &TimelineEvent| {
            event.timestamp().is_some_and(|ts| Timestamp::from(ts.get()) > recent)
                && event.push_actions().is_some_and(|actions| actions.iter().any(|a| a.should_notify()))
        };
        self.ingest(room, direct, &events, false, notify).await;
    }

    /// Asks the SDK to try again with the keys it has now, which also looks
    /// for the missing ones in the backup.
    pub fn retry_undecrypted(&self) {
        let Some(cache) = self.client.event_cache() else { return };
        let mut rooms: HashMap<String, Vec<String>> = HashMap::new();
        for (chat, session) in self.links.undecrypted_sessions(500) {
            rooms.entry(chat).or_default().push(session);
        }
        for (chat, sessions) in rooms {
            let Ok(room_id) = RoomId::parse(&chat) else { continue };
            cache.request_decryption(DecryptionRetryRequest {
                room_id,
                utd_session_ids: sessions.into_iter().collect(),
                refresh_info_session_ids: Default::default(),
            });
        }
    }

    pub async fn watch_recovery(self: Arc<Self>) {
        let states = self.client.encryption().recovery().state_stream();
        pin_mut!(states);
        let mut failures = 0;
        loop {
            let retry = async {
                match failures {
                    0 => std::future::pending().await,
                    _ => tokio::time::sleep(backoff(failures)).await,
                }
            };
            tokio::select! {
                state = states.next() => match state {
                    // The SDK is still asking the server. If it gets no
                    // answer, the sync loop wakes this once it is connected.
                    Some(RecoveryState::Unknown) => continue,
                    Some(_) => {}
                    None => return,
                },
                () = self.recovery_wake.notified() => {}
                () = retry => {}
            }
            failures = if self.verification_changed().await { 0 } else { failures + 1 };
        }
    }
}

/// Where an event stands among the others of its chat.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    ts: Timestamp,
    /// Its number, on a server that gives them.
    order: Option<i64>,
}

impl Place {
    fn of(event: &TimelineEvent) -> Option<Self> {
        let order = mapping::server_order(&json(event));
        Some(Self { ts: event.timestamp()?.get().into(), order })
    }

    /// Bridged messages have the time of the other network, and may come late.
    fn after(&self, other: &Self) -> bool {
        match (self.order, other.order) {
            (Some(own), Some(other)) => own > other,
            _ => self.ts > other.ts,
        }
    }
}

/// How many messages there are, and how many of them stand out.
fn count<'a>(events: impl Iterator<Item = &'a TimelineEvent>) -> Counted {
    events.fold(Counted::default(), |counted, event| Counted {
        unread: counted.unread + 1,
        mentions: counted.mentions + u32::from(highlighted(event)),
    })
}

/// Whether the push rules ask for a notification of a message.
fn announces(event: &TimelineEvent) -> bool {
    let kind = event.raw().get_field::<String>("type").ok().flatten();
    let shown = matches!(kind.as_deref(), Some("m.room.message" | "m.room.encrypted" | "m.sticker"));
    shown && event.push_actions().is_none_or(|actions| actions.iter().any(|a| a.should_notify()))
}

/// Whether the push rules ask for a message to stand out, as they do for one
/// with the name of the user. They leave out what the user sent.
fn highlighted(event: &TimelineEvent) -> bool {
    event.push_actions().is_some_and(|actions| actions.iter().any(|action| action.is_highlight()))
}

/// Events up to which the account itself has read the chat. One content can
/// name several: with a public and a private receipt, or one for each thread.
fn own_receipts(content: &Value, me: &str) -> Vec<OwnedEventId> {
    let mine = |receipts: &Value| {
        // A receipt in a thread says nothing about the rest of the chat.
        let whole = |receipt: &Value| receipt["thread_id"].as_str().is_none_or(|thread| thread == "main");
        ["m.read", "m.read.private"].iter().filter_map(|kind| receipts.get(kind)?.get(me)).any(whole)
    };
    let receipts = content.as_object().into_iter().flatten().filter(|(_, receipts)| mine(receipts));
    receipts.filter_map(|(event, _)| EventId::parse(event).ok()).collect()
}

#[derive(Debug, PartialEq)]
struct ReadReceipt<'a> {
    event: &'a str,
    /// False for the bridge bot, whose receipt only means that the message
    /// reached the other network.
    read: bool,
}

fn read_receipts<'a>(content: &'a Value, me: &str, bot: Option<&str>) -> Vec<ReadReceipt<'a>> {
    let mut found = Vec::new();
    for (event, receipts) in content.as_object().into_iter().flatten() {
        let readers: Vec<&String> = receipts
            .get("m.read")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|users| users.keys())
            .filter(|user| *user != me)
            .collect();
        if !readers.is_empty() {
            found.push(ReadReceipt { event, read: readers.iter().any(|user| Some(user.as_str()) != bot) });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn waits_grow_up_to_a_minute() {
        assert_eq!(backoff(1).as_secs(), 1);
        assert_eq!(backoff(4).as_secs(), 8);
        assert_eq!(backoff(40).as_secs(), 60);
    }

    #[test]
    fn receipts_of_people_and_bots() {
        let content = json!({
            "$a": {"m.read": {"@ana:x": {"ts": 1}, "@bot:x": {"ts": 1}}},
            "$b": {"m.read": {"@bot:x": {"ts": 1}}},
            "$c": {"m.read": {"@me:x": {"ts": 1}}},
            "$d": {"m.read.private": {"@me:x": {"ts": 1}}},
        });
        assert_eq!(
            read_receipts(&content, "@me:x", Some("@bot:x")),
            vec![ReadReceipt { event: "$a", read: true }, ReadReceipt { event: "$b", read: false }]
        );
        assert!(read_receipts(&json!(null), "@me:x", None).is_empty());
        // Both own receipts count; which event is newer is for the caller.
        assert_eq!(own_receipts(&content, "@me:x"), ["$c", "$d"]);
        assert!(own_receipts(&json!({}), "@me:x").is_empty());
        assert!(own_receipts(&json!({"user_ids": ["@me:x"]}), "@me:x").is_empty());
    }

    #[test]
    fn receipts_in_threads_are_left_out() {
        let content = json!({
            "$a": {"m.read": {"@me:x": {"ts": 1, "thread_id": "main"}}},
            "$b": {"m.read": {"@me:x": {"ts": 2, "thread_id": "$root"}}},
            "$c": {"m.read.private": {"@me:x": {"ts": 3}}, "m.read": {"@me:x": {"ts": 3, "thread_id": "$root"}}},
            "$d": {"m.read": {"@ana:x": {"ts": 4}}},
        });
        assert_eq!(own_receipts(&content, "@me:x"), ["$a", "$c"]);
    }

    #[test]
    fn the_order_of_the_server_goes_before_the_time() {
        let place = |ts, order| Place { ts, order };
        assert!(place(5, Some(9)).after(&place(8, Some(3))));
        assert!(!place(8, Some(3)).after(&place(5, Some(9))));
        assert!(place(8, None).after(&place(5, Some(9))) && place(8, Some(3)).after(&place(5, None)));
        assert!(!place(5, Some(9)).after(&place(5, Some(9))));
    }
}
