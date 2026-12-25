//! The account's session and the operations the daemon asks for.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use futures_util::future::BoxFuture;
use matrix_sdk::attachment::AttachmentConfig;
use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::encryption::recovery::{RecoveryError, RecoveryState};
use matrix_sdk::encryption::secret_storage::SecretStorageError;
use matrix_sdk::media::MediaFormat;
use matrix_sdk::notification_settings::NotificationSettings;
use matrix_sdk::room::Receipts;
use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{
    AddMentions, MessageType, Relation, RoomMessageEventContent, RoomMessageEventContentWithoutRelation, VideoInfo,
    VideoMessageEventContent,
};
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedTransactionId, OwnedUserId, RoomId, TransactionId};
use matrix_sdk::{Client, Room, RoomState, SharedObservable, TransmissionProgress};
use serde::Serialize;
use serde_json::{Map, Value, json};
use confluence_core::backend::{Backend, BackendRef, HostRef, MediaGone, MemberPage, Opened, Pressed, Refused};
use confluence_core::model::{
    AccountLimits, AccountState, AdminAction, AdminResult, Anchor, BridgeState, ChatDetails, ChatInfo, ChatSettings,
    Contact, Content, Features, MediaKind, MemberFilter, MessageInfo, Outgoing, OutgoingMedia, ReportStep, SendOptions,
    Settings, Sticker, StickerPack, TextEntity, Timestamp, fail,
};
use tokio::sync::{Notify, OnceCell, Semaphore};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};

use crate::compose::Prepared;
use crate::contacts::Wanted;
use crate::errors::not_sent;
use crate::inbox::Written;
use crate::info::{Listed, Told};
use crate::links::{Links, Sending, Sent};
use crate::mapping::{self, Bridge};
use crate::packs::{self, Kept, Shelf};
use crate::people::Person;
use crate::pins::REACHED_KEPT;
use crate::provision::Bridges;
use crate::sync::{json as event_json, now};
use crate::timeline::{Batch, start_timers};
use crate::{beeper, caps, errors, media, say};

/// Avatars and previews fetched at the same time.
const BACKGROUND_DOWNLOADS: usize = 4;
/// Requests one `load_older` may spend on pages without messages.
const EMPTY_PAGES: u32 = 12;
/// Pages it may read from the local store, which cost no traffic.
const LOCAL_PAGES: u32 = 500;
/// Time a stop gives a sync response that is being handed to the daemon. The
/// daemon allows a few seconds for the whole disconnection.
const HAND_OVER: Duration = Duration::from_secs(3);
/// Time until something that could not be fetched is tried again. The tests do
/// not wait that long.
const TRIED_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 60_000 });
/// Set when a recovery key brought the identity in and then failed on the key
/// backup, so that the same key is still worth entering.
const KEY_UNFINISHED: &str = "recovery-unfinished";
/// Largest file the server took when it was last asked.
const UPLOAD_LIMIT: &str = "upload-limit";
/// How long it is remembered what became of a message sent from here. A bridge
/// has nothing more to say of it by then.
const SENT_KEPT: Timestamp = 7 * 24 * 60 * 60 * 1000;

/// State shared by the backend and its background tasks.
pub struct Session {
    pub host: HostRef,
    pub account: String,
    pub client: Client,
    pub me: OwnedUserId,
    /// The account is one of Beeper, whose rooms are bridged by its own bots.
    pub beeper: bool,
    pub links: Links,
    pub downloads: Semaphore,
    /// Cuts short the wait before the next connection attempt.
    pub wake: Notify,
    /// Has the sticker packs looked at again.
    pub pack_wake: Notify,
    /// Has the holes left by limited syncs filled.
    pub gap_wake: Notify,
    /// Has the need for the recovery key worked out again.
    pub recovery_wake: Notify,
    /// Has the networks of a Beeper account asked for again.
    pub bridge_wake: Notify,
    /// Whether the last sync succeeded.
    pub online: AtomicBool,
    /// Whether the stickers of the account are brought into the library, as
    /// the last change of the settings left it.
    importing: AtomicBool,
    /// Held while a sync response is handed to the daemon.
    pub handing: tokio::sync::Mutex<()>,
    /// Held while the user's sticker pack is compared or changed.
    pub pack_edit: tokio::sync::Mutex<()>,
    /// Held while a file of a pack is brought into the library.
    pub pack_file: tokio::sync::Mutex<()>,
    /// Held while a pack of the library is copied to the account.
    pub pack_copy: tokio::sync::Mutex<()>,
    /// The sticker packs of the account.
    pub shelf: Mutex<Shelf>,
    /// Held while the order of the chats at the top is changed.
    pub pin_edit: tokio::sync::Mutex<()>,
    /// Held while a room that was replaced becomes part of the next one's chat.
    pub folding: tokio::sync::Mutex<()>,
    bridges: Mutex<HashMap<String, Bridge>>,
    /// The networks of a Beeper account that were not connected when its server
    /// last told of them.
    down: Mutex<HashSet<String>>,
    /// What was written to the account and has not come back in a sync.
    unconfirmed: Mutex<Vec<Written>>,
    pin_places: Mutex<Option<HashMap<String, u32>>>,
    /// Largest file the server takes, 0 while it is not known.
    upload_limit: AtomicU64,
    /// When the next mute ends, 0 for having them looked at.
    next_mute_end: AtomicI64,
    /// Whether the server had an address for the inbox when it was last used.
    inbox: Mutex<Option<bool>>,
    /// What was tried already, and from when on it may be tried once more.
    attempts: Mutex<HashMap<String, Option<Instant>>>,
    /// The chat that is being looked at, and what keeps its header true.
    pub watched: Mutex<Option<String>>,
    pub attending: Mutex<Option<AbortHandle>>,
    /// The people a bridge has said something about, by their id.
    pub people: Mutex<HashMap<String, Person>>,
    /// Whether the server tells who is online, once it has shown it on this
    /// connection.
    pub presence: Mutex<Option<bool>>,
    /// The list of members that was asked for last.
    pub listed: Mutex<Option<Arc<Listed>>>,
    pub pages_told: Mutex<HashMap<String, Told>>,
    /// Held while a state event of a room that is rewritten whole is read and
    /// sent, by the room.
    pub rewriting: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// What is known of the bridges of a Beeper account.
    pub networks: Mutex<Bridges>,
    /// Rooms whose cached events were compared with the stored messages.
    checked: Mutex<HashSet<String>>,
    settings: OnceCell<NotificationSettings>,
    tasks: Mutex<JoinSet<()>>,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    pub fn bridges(&self) -> MutexGuard<'_, HashMap<String, Bridge>> {
        lock(&self.bridges)
    }

    pub fn unconfirmed(&self) -> MutexGuard<'_, Vec<Written>> {
        lock(&self.unconfirmed)
    }

    pub fn kept_pin_places(&self) -> Option<HashMap<String, u32>> {
        lock(&self.pin_places).clone()
    }

    pub fn keep_pin_places(&self, places: HashMap<String, u32>) {
        *lock(&self.pin_places) = Some(places);
    }

    pub fn forget_pin_places(&self) {
        *lock(&self.pin_places) = None;
    }

    /// Whether a network is known not to be connected. One that the server
    /// does not speak of is not.
    pub fn network_down(&self, network: &str) -> bool {
        lock(&self.down).contains(network)
    }

    /// Keeps which networks are not connected. Returns those that came or went.
    pub fn note_networks(&self, networks: &[BridgeState]) -> Vec<String> {
        // Two bridges may lead to the same one.
        let up = |network: &str| networks.iter().any(|state| state.network == network && state.connected);
        let down = networks.iter().map(|state| state.network.clone()).filter(|network| !up(network)).collect();
        let before = std::mem::replace(&mut *lock(&self.down), down);
        before.symmetric_difference(&lock(&self.down)).cloned().collect()
    }

    pub fn upload_limit(&self) -> Option<u64> {
        Some(self.upload_limit.load(Ordering::Relaxed)).filter(|limit| *limit > 0)
    }

    /// Asks the server how large a file may be. True when that is news.
    pub async fn ask_upload_limit(&self) -> bool {
        let limit = match self.client.load_or_fetch_max_upload_size().await {
            Ok(limit) => u64::from(limit),
            Err(e) => {
                log::debug!("[matrix] largest file of {}: {e}", self.account);
                return false;
            }
        };
        let news = self.upload_limit.swap(limit, Ordering::Relaxed) != limit;
        if news {
            self.links.set_note(UPLOAD_LIMIT, &limit.to_string());
        }
        news
    }

    /// Notes that a mute ends at a time, if it is one that does.
    pub fn mute_ends(&self, at: Option<Timestamp>) {
        if let Some(at) = at {
            self.next_mute_end.fetch_min(at, Ordering::Relaxed);
        }
    }

    /// Whether a mute has ended since the last time this was asked.
    pub fn mutes_ended(&self) -> bool {
        let at = self.next_mute_end.load(Ordering::Relaxed);
        at <= now() && self.next_mute_end.compare_exchange(at, i64::MAX, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    }

    /// Notes whether the address of the inbox answered. True when that is news
    /// on this connection.
    pub fn inbox_answers(&self, answers: bool) -> bool {
        lock(&self.inbox).replace(answers) != Some(answers)
    }

    /// Whether this download has not been tried on this connection, or may be
    /// tried again.
    pub fn first_attempt(&self, what: &str) -> bool {
        let mut attempts = lock(&self.attempts);
        let first = attempts.get(what).is_none_or(|again| again.is_some_and(|at| at <= Instant::now()));
        if first {
            attempts.insert(what.to_string(), None);
        }
        first
    }

    /// Lets something that failed for a reason that may pass be tried again
    /// after a while: not at once, since a page that changes is asked for as
    /// often as it does.
    pub fn try_later(&self, what: &str) {
        lock(&self.attempts).insert(what.to_string(), Some(Instant::now() + TRIED_AGAIN));
    }

    pub fn is_watched(&self, chat: &str) -> bool {
        lock(&self.watched).as_deref() == Some(chat)
    }

    /// Runs a task that ends with the connection.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        let mut tasks = lock(&self.tasks);
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task)
    }

    pub async fn notification_settings(&self) -> &NotificationSettings {
        self.settings.get_or_init(|| self.client.notification_settings()).await
    }

    pub fn room(&self, chat: &str) -> Result<Room> {
        let id = <&RoomId>::try_from(chat).map_err(|_| anyhow!("invalid room id"))?;
        self.client.get_room(id).context(say::NOT_IN_CHAT)
    }

    pub fn batch<'a>(&'a self, chat: &'a str) -> Batch<'a> {
        let network = self.bridges().get(chat).and_then(|bridge| bridge.network.clone());
        let down = network.is_some_and(|network| self.network_down(&network));
        let room = self.room(chat).ok();
        let pinned = room.iter().flat_map(|room| self.pins(room)).map(|id| id.to_string()).collect();
        let batch = Batch::new(&*self.host, &self.links, &self.account, chat, self.me.as_str());
        batch.network_down(down).pinned(pinned)
    }

    /// Applies what a bridge said of an event before this program knew it.
    fn hear_early(self: &Arc<Self>, room: &Room, event: &str) {
        let mut batch = self.batch(room.room_id().as_str());
        batch.early(event);
        self.settle(room, batch, false);
    }

    /// Takes reactions off the server that did not reach the other network.
    pub fn take_back(&self, room: &Room, reactions: Vec<String>) {
        for id in reactions {
            self.redact(room, &id, None);
        }
    }

    /// Redacts something without anybody waiting for it.
    fn redact(&self, room: &Room, id: &str, reason: Option<&'static str>) {
        let Ok(id) = EventId::parse(id) else { return };
        let room = room.clone();
        self.spawn(async move {
            if let Err(e) = room.redact(&id, reason, None).await {
                log::warn!("[matrix] a failed event of {} stays on the server: {e}", room.room_id());
            }
        });
    }

    /// Tells the daemon how far the transfer of a message is.
    fn reporter<'a>(&'a self, chat: &'a str, message: Option<&'a str>) -> impl FnMut(u64, Option<u64>) + 'a {
        move |done, total| {
            if let Some(message) = message {
                self.host.transfer_progress(&self.account, chat, message, done, total);
            }
        }
    }

    pub async fn event_cache(&self, room: &Room) -> Result<matrix_sdk::event_cache::RoomEventCache> {
        let cache = self.client.event_cache().context("the event cache is off")?;
        Ok(cache.room(room.room_id()).await?.0)
    }

    /// Moves the account's read marker to the newest message of a chat, with
    /// the receipt that `add` puts beside it. One on something that is not a
    /// message, such as the report of a bridge, says nothing to the bridge.
    async fn read_up(
        self: &Arc<Self>,
        chat: &str,
        add: impl FnOnce(Receipts, OwnedEventId) -> Receipts,
    ) -> Result<()> {
        let room = self.room(chat)?;
        // An invitation has nothing to read, and nobody to tell that it was.
        if room.state() != RoomState::Joined {
            return Ok(());
        }
        let shown = self.links.order(chat).shown_event.and_then(|id| EventId::parse(id).ok());
        let latest = match shown {
            Some(id) => Some(id),
            None => {
                let events = self.event_cache(&room).await?.events().await?;
                let latest = events.iter().rev().find(|event| mapping::makes_a_message(&event_json(event)));
                latest.and_then(|event| event.event_id()).map(ToOwned::to_owned)
            }
        };
        let marked = self.unread_mark(&room).await.0;
        // The library takes the mark off with the receipts, but writes it as a
        // plain server has it.
        let cleared = !self.beeper && latest.is_some() && room.is_marked_unread();
        if let Some(latest) = latest {
            let receipts = add(Receipts::new().fully_read_marker(latest.clone()), latest);
            room.send_multiple_receipts(receipts).await.map_err(errors::refused).context(say::NOT_MARKED_READ)?;
        }
        start_timers(&*self.host, &self.links, &self.account, chat, now(), false);
        if marked && cleared {
            self.mark_cleared(&room).await;
        } else if marked {
            self.set_unread(&room, false).await?;
        }
        Ok(())
    }

    /// Stores older events, given oldest first. Returns how many are new.
    pub async fn ingest_history(self: &Arc<Self>, room: &Room, events: &[TimelineEvent]) -> usize {
        let direct = self.is_direct(room);
        self.ingest(room, direct, events, true, |_| false).await
    }

    /// Whether the private keys of the account's identity are on this device.
    async fn has_identity(&self) -> bool {
        self.client.encryption().cross_signing_status().await.is_some_and(|status| status.is_complete())
    }

    /// Reports whether the account still needs its recovery key. False when
    /// that could not be found out, to be asked again.
    pub async fn verification_changed(&self) -> bool {
        let encryption = self.client.encryption();
        let unlocked = self.has_identity().await && !self.links.flag(KEY_UNFINISHED);
        let needed = match key_needed(encryption.recovery().state(), unlocked) {
            Some(needed) => needed,
            // The SDK asks the server once, when the session starts. Without
            // network at that moment it never learns the answer.
            None => match encryption.secret_storage().is_enabled().await {
                Ok(enabled) => enabled,
                Err(e) => {
                    log::debug!("[matrix] secret storage of {}: {e}", self.account);
                    return false;
                }
            },
        };
        self.host.account_needs_verification(&self.account, needed);
        true
    }
}

/// Whether the recovery key is still of use, or nothing when only the server
/// can tell. `unlocked` says that the key already gave this device the
/// account's identity.
fn key_needed(state: RecoveryState, unlocked: bool) -> Option<bool> {
    match state {
        // Without secret storage there is no recovery key that could help.
        RecoveryState::Enabled | RecoveryState::Disabled => Some(false),
        // Also the state of an account without a key backup, or with one made
        // with another key: entering the key again would change nothing.
        RecoveryState::Incomplete => Some(!unlocked),
        RecoveryState::Unknown if unlocked => Some(false),
        RecoveryState::Unknown => None,
    }
}

pub struct MatrixBackend {
    session: Arc<Session>,
    running: tokio::sync::Mutex<Vec<JoinHandle<()>>>,
}

impl MatrixBackend {
    pub fn create(host: HostRef, account: String, client: Client) -> Result<BackendRef> {
        let me = client.user_id().context(say::NO_SESSION)?.to_owned();
        let links = Links::open(&host.data_dir(&account).join("links.db")).context(say::INDEX_CLOSED)?;
        let upload_limit = links.note(UPLOAD_LIMIT).and_then(|limit| limit.parse().ok()).unwrap_or_default();
        let session = Session {
            importing: AtomicBool::new(host.settings().stickers.import),
            host,
            account,
            client,
            beeper: me.server_name() == beeper::SERVER,
            me,
            links,
            downloads: Semaphore::new(BACKGROUND_DOWNLOADS),
            wake: Notify::new(),
            pack_wake: Notify::new(),
            gap_wake: Notify::new(),
            recovery_wake: Notify::new(),
            bridge_wake: Notify::new(),
            online: AtomicBool::new(false),
            handing: tokio::sync::Mutex::default(),
            pack_edit: tokio::sync::Mutex::default(),
            pack_file: tokio::sync::Mutex::default(),
            pack_copy: tokio::sync::Mutex::default(),
            shelf: Mutex::default(),
            pin_edit: tokio::sync::Mutex::default(),
            folding: tokio::sync::Mutex::default(),
            bridges: Mutex::default(),
            down: Mutex::default(),
            unconfirmed: Mutex::default(),
            pin_places: Mutex::default(),
            upload_limit: AtomicU64::new(upload_limit),
            next_mute_end: AtomicI64::new(0),
            inbox: Mutex::default(),
            attempts: Mutex::default(),
            watched: Mutex::default(),
            attending: Mutex::default(),
            people: Mutex::default(),
            presence: Mutex::default(),
            listed: Mutex::default(),
            pages_told: Mutex::default(),
            rewriting: Mutex::default(),
            networks: Mutex::default(),
            checked: Mutex::default(),
            settings: OnceCell::new(),
            tasks: Mutex::default(),
        };
        Ok(Arc::new(Self { session: Arc::new(session), running: tokio::sync::Mutex::default() }))
    }

    async fn stop(&self) {
        let mut running = self.running.lock().await;
        // A response the SDK has stored is not sent again, so the round that
        // is handing one over gets a moment to finish.
        let _handing = tokio::time::timeout(HAND_OVER, self.session.handing.lock()).await;
        for task in running.iter() {
            task.abort();
        }
        for task in running.drain(..) {
            let _ = task.await;
        }
        self.session.online.store(false, Ordering::Relaxed);
        let mut background = std::mem::take(&mut *lock(&self.session.tasks));
        background.shutdown().await;
    }
}

/// One sending of a message.
struct Try<'a> {
    room: &'a Room,
    /// The id the message has here, when it has one.
    local: Option<&'a str>,
    /// What tells the server that a request repeats another.
    token: OwnedTransactionId,
    /// The one its bridge failed with.
    failed: Option<Sent>,
}

impl Try<'_> {
    /// What tells the other programs of the account, and the bridge, that this
    /// is another try.
    fn mark(&self, links: &Links) -> Option<(String, Value)> {
        let failed = self.failed.as_ref()?;
        let first = links.first_try(&failed.event_id);
        let mark = json!({"original_event_id": first, "retry_count": failed.tries + 1});
        Some(("com.beeper.message_send_retry".to_string(), mark))
    }
}

impl MatrixBackend {
    async fn deliver(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        let sending = options.local_id.as_deref().map(|local| self.session.links.start_sending(local));
        // Without its type, which is deeper than the compiler goes.
        let once: BoxFuture<'_, Result<String>> = Box::pin(self.try_once(chat, item, options));
        let sent = once.await;
        // The bridge may be faster than the answer of the server, and then it
        // is known already that the message did not get further.
        match sending.and_then(Sending::end) {
            Some(failed) => Err(failed.into()),
            None => sent,
        }
    }

    async fn try_once(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        let session = &self.session;
        let room = &session.room(chat).map_err(|_| not_sent(fail::CHAT_GONE, None))?;
        if room.state() != RoomState::Joined {
            return Err(not_sent(fail::NOT_MEMBER, None));
        }
        let local = options.local_id.as_deref();
        let before = local.and_then(|local| session.links.sent(local)).filter(|sent| sent.chat == chat);
        let token = match (local, &before) {
            // It had arrived, and only the answer was lost.
            (_, Some(sent)) if !sent.failed => return Ok(sent.event_id.clone()),
            // The server knows the failed one: with its token it would answer
            // with that one again.
            (Some(local), Some(sent)) => format!("{local}~{}", sent.tries + 1).into(),
            (Some(local), None) => local.into(),
            (None, _) => TransactionId::new(),
        };
        let attempt = Try { room, local, token, failed: before };
        let id = match item {
            Outgoing::Text { body, entities } => self.deliver_text(&attempt, body, entities, options).await?,
            Outgoing::Media(media) => {
                let reply = options.reply_to.as_deref().or(media.reply_to.as_deref());
                self.deliver_media(&attempt, media, reply).await?
            }
            _ => return Err(not_sent(fail::KIND_NOT_ALLOWED, None)),
        };
        self.delivered(&attempt, id.as_str());
        Ok(id.to_string())
    }

    /// Records what a message became. The order matters: until the failed copy
    /// is known to have given way, its redaction would delete the message.
    fn delivered(&self, attempt: &Try, id: &str) {
        let session = &self.session;
        let chat = attempt.room.room_id().as_str();
        if let Some(failed) = attempt.failed.as_ref().filter(|failed| failed.event_id != id) {
            let mut batch = session.batch(chat);
            batch.supersede(&failed.event_id, id, now());
            batch.finish(false);
        }
        if let Some(local) = attempt.local {
            let tries = attempt.failed.as_ref().map_or(0, |failed| failed.tries + 1);
            session.links.save_sent(local, chat, id, now(), tries);
        }
        if let Some(failed) = attempt.failed.as_ref().filter(|failed| failed.event_id != id) {
            session.redact(attempt.room, &failed.event_id, Some("retried"));
        }
        session.hear_early(attempt.room, id);
    }

    async fn deliver_text(
        &self,
        attempt: &Try<'_>,
        body: &str,
        entities: &[TextEntity],
        options: &SendOptions,
    ) -> Result<OwnedEventId> {
        let session = &self.session;
        let reply = options.reply_to.as_deref();
        let features = session.bridge(attempt.room).await.features;
        let new = session.prepared(attempt.room, features.as_deref(), body, entities).await;
        let limit = features.map_or(0, |features| features.max_text_length as usize);
        if limit > 0 && new.body.chars().count() > limit {
            return Err(not_sent(fail::TOO_LONG, Some(limit.to_string())));
        }
        let mut content = match reply {
            Some(target) => self.reply(attempt.room, new.text(), target).await?,
            None => new.text().with_relation(None),
        };
        if let Some(mentions) = new.mentions {
            content = content.add_mentions(mentions);
        }
        let mut extra = Map::new();
        if let Some(quote) = self.quote(attempt.room, reply).await {
            extra.insert(mapping::QUOTE.into(), quote);
        }
        // Only the bridges of Beeper read it. Without a word of it, they look
        // the address up themselves.
        if session.beeper && options.no_preview {
            extra.insert(mapping::PREVIEWS.into(), json!([]));
        } else if let Some(preview) = options.preview.as_ref().filter(|_| session.beeper) {
            extra.insert(mapping::PREVIEWS.into(), json!([session.told_preview(attempt.room, preview).await]));
        }
        self.post(attempt, "m.room.message", &content, extra).await
    }

    /// Sends the content of a message. Nobody but the daemon tries again.
    async fn post(
        &self,
        attempt: &Try<'_>,
        kind: &str,
        content: &impl Serialize,
        extra: Map<String, Value>,
    ) -> Result<OwnedEventId> {
        let mut content = serde_json::to_value(content)?;
        if let Some((key, mark)) = attempt.mark(&self.session.links) {
            content[key] = mark;
        }
        for (key, value) in extra {
            content[key] = value;
        }
        let once = self.session.client.request_config().disable_retry();
        let request = attempt.room.send_raw(kind, content);
        let sent = request.with_transaction_id(&attempt.token).with_request_config(once).await;
        Ok(sent.map_err(|e| errors::send_failed(&e, false))?.response.event_id)
    }

    async fn reply(
        &self,
        room: &Room,
        text: RoomMessageEventContentWithoutRelation,
        to: &str,
    ) -> Result<RoomMessageEventContent> {
        Ok(room.make_reply_event(text, reply_to(to)?).await.map_err(|e| errors::reply_failed(&e))?)
    }

    /// The copy of the answered message that goes with an answer through a
    /// bridge of Beeper, for whoever does not have it.
    async fn quote(&self, room: &Room, to: Option<&str>) -> Option<Value> {
        let session = &self.session;
        let to = to.filter(|_| session.beeper)?;
        session.bridge(room).await.network?;
        let stored = session.host.get_message(&session.account, room.room_id().as_str(), to)?;
        // What is not to stay is not copied into something that does.
        let brief = match &stored.content {
            Content::Deleted => true,
            Content::Media(media) => media.view_once,
            _ => false,
        };
        if brief || stored.expires.is_some() {
            return None;
        }
        let event = room.load_or_fetch_event(&EventId::parse(to).ok()?, None).await.ok()?;
        if event.kind.is_utd() { None } else { mapping::quote(&event_json(&event)) }
    }

    async fn deliver_media(
        &self,
        attempt: &Try<'_>,
        media: &OutgoingMedia,
        reply: Option<&str>,
    ) -> Result<OwnedEventId> {
        let session = &self.session;
        let room = attempt.room;
        if let Some((kind, content)) = self.failed_file(attempt).await {
            return self.post(attempt, &kind, &content, Map::new()).await;
        }
        let bridge = session.bridge(room).await;
        let features = bridge.features.as_deref();
        let size = tokio::fs::metadata(&media.path).await.map_err(|_| not_sent(fail::FILE_MISSING, None))?.len();
        media::fits(features, session.upload_limit(), media, size)?;
        let upload = media::prepare(media, bridge.network.as_deref()).await?;
        media::accepted(features, media, &upload.mime)?;
        if media.kind == MediaKind::Sticker {
            return self.deliver_sticker(attempt, upload, media, reply).await;
        }
        let caption = session.prepared(room, features, media.caption.as_deref().unwrap_or(""), &media.entities).await;
        if media::is_gif(media) {
            return self.deliver_gif(attempt, upload, media, caption, reply).await;
        }
        let quote = self.quote(room, reply).await.map(|quote| (mapping::QUOTE.to_string(), quote));
        let reply = reply.map(reply_to).transpose()?;
        let extra: serde_json::Map<_, _> = attempt.mark(&session.links).into_iter().chain(quote).collect();
        let extra = Some(extra).filter(|extra| !extra.is_empty());
        let config = AttachmentConfig::new().info(upload.info).caption(caption.caption()).reply(reply);
        let config = config.mentions(caption.mentions);
        let config = config.txn_id(attempt.token.clone()).extra_content(extra);
        // Whether the file is there whole, so that the message may have left.
        let whole = AtomicBool::new(false);
        let mut tell = session.reporter(room.room_id().as_str(), attempt.local.or(media.local_id.as_deref()));
        let report = |done, total| {
            whole.store(total == Some(done), Ordering::Relaxed);
            tell(done, total);
        };
        let progress = SharedObservable::new(TransmissionProgress::default());
        let (watcher, size) = (progress.subscribe(), Some(upload.data.len()));
        let request = room
            .send_attachment(upload.file_name, &upload.mime, upload.data, config)
            .with_send_progress_observable(progress);
        let sent = media::watched(request, watcher, size, report).await;
        Ok(sent.map_err(|e| errors::send_failed(&e, !whole.load(Ordering::Relaxed)))?.event_id)
    }

    /// Reads back in a room until `wanted` more messages are stored. Returns
    /// how many are new, and whether its start was reached.
    async fn older(&self, room: &Room, limit: u32, wanted: usize) -> Result<(usize, bool)> {
        let session = &self.session;
        let cache = session.event_cache(room).await?;
        let mut found = 0;
        if lock(&session.checked).insert(room.room_id().to_string()) {
            // Events the SDK stored but the daemon did not, because the program
            // ended in between. Pagination starts before them.
            found += session.ingest_history(room, &cache.events().await?).await;
        }

        let page = limit.clamp(20, 100) as u16;
        let (mut requests, mut local) = (0, 0);
        loop {
            // Reads the local store first and then the server, and fills the
            // gaps left by limited syncs.
            let outcome = cache.pagination().run_backwards_once(page).await;
            let outcome = outcome.map_err(errors::page_refused).context(say::NO_OLDER)?;
            let events: Vec<TimelineEvent> = outcome.events.into_iter().rev().collect();
            found += session.ingest_history(room, &events).await;
            if outcome.reached_start {
                return Ok((found, true));
            }
            if outcome.from_network {
                requests += 1
            } else {
                local += 1
            }
            if found >= wanted || requests >= EMPTY_PAGES || local >= LOCAL_PAGES {
                return Ok((found, false));
            }
        }
    }

    /// The file of the message a bridge failed with, which the server has: it
    /// is not uploaded again.
    async fn failed_file(&self, attempt: &Try<'_>) -> Option<(String, Value)> {
        let id = EventId::parse(&attempt.failed.as_ref()?.event_id).ok()?;
        let event = attempt.room.load_or_fetch_event(&id, None).await.ok()?;
        if event.kind.is_utd() {
            return None;
        }
        let mut event = event_json(&event);
        mapping::sources(&event)?;
        Some((event["type"].as_str()?.to_string(), event["content"].take()))
    }

    /// `Room::send_attachment` only makes `m.room.message` events, which
    /// bridges deliver as pictures.
    async fn deliver_sticker(
        &self,
        attempt: &Try<'_>,
        upload: media::Upload,
        media: &OutgoingMedia,
        reply: Option<&str>,
    ) -> Result<OwnedEventId> {
        let room = attempt.room;
        let answer = self.answer(room, reply).await?;
        let source = self.upload(attempt, &upload, media).await?;
        let address = match &source {
            MediaSource::Plain(address) => address.to_string(),
            MediaSource::Encrypted(file) => file.url.to_string(),
        };
        let mut content = media::sticker_content(&upload, media.caption.as_deref(), source);
        content.relates_to = match answer.and_then(|answer| answer.relates_to) {
            Some(Relation::Reply(reply)) => Some(Relation::Reply(reply)),
            Some(Relation::Thread(thread)) => Some(Relation::Thread(thread)),
            _ => None,
        };
        let mut extra = Map::new();
        if let Some(quote) = self.quote(room, reply).await {
            extra.insert(mapping::QUOTE.into(), quote);
        }
        if let Some(source) = self.session.pack_source(&upload.data).await {
            extra.insert(packs::SOURCES.into(), json!({address: source}));
        }
        self.post(attempt, "m.sticker", &content, extra).await
    }

    /// `Room::send_attachment` describes a video itself, and has no room there
    /// for what makes it a GIF.
    async fn deliver_gif(
        &self,
        attempt: &Try<'_>,
        upload: media::Upload,
        media: &OutgoingMedia,
        caption: Prepared,
        reply: Option<&str>,
    ) -> Result<OwnedEventId> {
        let room = attempt.room;
        let answer = self.answer(room, reply).await?;
        let source = self.upload(attempt, &upload, media).await?;
        let mut info = VideoInfo::from(upload.info);
        info.mimetype = Some(upload.mime.to_string());
        let video = match source {
            MediaSource::Plain(address) => VideoMessageEventContent::plain(upload.file_name, address),
            MediaSource::Encrypted(file) => VideoMessageEventContent::encrypted(upload.file_name, *file),
        };
        let mut video = video.info(Box::new(info));
        if !caption.body.trim().is_empty() {
            video.filename = Some(std::mem::replace(&mut video.body, caption.body.clone()));
            video.formatted = caption.formatted();
        }
        let mut content = RoomMessageEventContent::new(MessageType::Video(video));
        if let Some(answer) = answer {
            (content.relates_to, content.mentions) = (answer.relates_to, answer.mentions);
        }
        if let Some(mentions) = caption.mentions {
            content = content.add_mentions(mentions);
        }
        let mut content = serde_json::to_value(content)?;
        for mark in ["gif", "loop", "autoplay", "hide_controls", "no_audio"] {
            content["info"][format!("fi.mau.{mark}")] = true.into();
        }
        let quote = self.quote(room, reply).await.map(|quote| (mapping::QUOTE.to_string(), quote));
        self.post(attempt, "m.room.message", &content, quote.into_iter().collect()).await
    }

    /// An empty answer to a message, for its relation: the SDK makes answers
    /// out of texts only, and the relation is the same.
    async fn answer(&self, room: &Room, to: Option<&str>) -> Result<Option<RoomMessageEventContent>> {
        let Some(target) = to else { return Ok(None) };
        self.reply(room, RoomMessageEventContentWithoutRelation::text_plain(""), target).await.map(Some)
    }

    /// Gives the server the file of a message, and tells how far that is.
    async fn upload(&self, attempt: &Try<'_>, upload: &media::Upload, media: &OutgoingMedia) -> Result<MediaSource> {
        let room = attempt.room;
        let failed = |e: matrix_sdk::Error| errors::send_failed(&e, true);
        let encrypted = room.latest_encryption_state().await.map_err(failed)?;
        let client = &self.session.client;
        let report = self.session.reporter(room.room_id().as_str(), attempt.local.or(media.local_id.as_deref()));
        let progress = SharedObservable::new(TransmissionProgress::default());
        let (watcher, size) = (progress.subscribe(), Some(upload.data.len()));
        Ok(if encrypted.is_encrypted() {
            let mut data = Cursor::new(upload.data.clone());
            let request = client.upload_encrypted_file(&mut data).with_send_progress_observable(progress);
            let file = media::watched(request, watcher, size, report).await;
            MediaSource::Encrypted(Box::new(file.map_err(failed)?))
        } else {
            let request = client.media().upload(&upload.mime, upload.data.clone(), None);
            let request = request.with_send_progress_observable(progress);
            let file = media::watched(request, watcher, size, report).await;
            MediaSource::Plain(file.map_err(failed)?.content_uri)
        })
    }
}

impl Drop for MatrixBackend {
    fn drop(&mut self) {
        // The tasks hold the session, so they would outlive the account.
        for task in self.running.get_mut().iter() {
            task.abort();
        }
        lock(&self.session.tasks).abort_all();
    }
}

fn reply_to(event: &str) -> Result<Reply> {
    Ok(Reply {
        event_id: event_id(event)?,
        enforce_thread: EnforceThread::MaybeThreaded,
        add_mentions: AddMentions::Yes,
    })
}

/// The event of a message.
pub fn event_id(id: &str) -> Result<OwnedEventId> {
    EventId::parse(mapping::event_of(id)).map_err(|_| anyhow!("invalid message id"))
}

#[async_trait]
impl Backend for MatrixBackend {
    async fn connect(&self) -> Result<()> {
        let mut running = self.running.lock().await;
        if running.first().is_some_and(|sync| !sync.is_finished()) {
            self.session.wake.notify_one();
            return Ok(());
        }
        for task in running.drain(..) {
            task.abort();
        }
        self.session.links.forget_sent_before(now() - SENT_KEPT);
        self.session.links.forget_reached_before(now() - REACHED_KEPT);
        self.session.next_mute_end.store(0, Ordering::Relaxed);
        *lock(&self.session.inbox) = None;
        *lock(&self.session.presence) = None;
        lock(&self.session.networks).forget();
        lock(&self.session.shelf).connected_again();
        // What was going on ended with the last connection.
        lock(&self.session.attempts).clear();
        lock(&self.session.pages_told).clear();
        self.session.host.account_state(&self.session.account, AccountState::Connecting);
        running.push(tokio::spawn(self.session.clone().sync_loop()));
        running.push(tokio::spawn(self.session.clone().watch_keys()));
        running.push(tokio::spawn(self.session.clone().watch_late_keys()));
        running.push(tokio::spawn(self.session.clone().watch_recovery()));
        running.push(tokio::spawn(self.session.clone().pack_loop()));
        running.push(tokio::spawn(self.session.clone().gap_loop()));
        if self.session.beeper {
            running.push(tokio::spawn(self.session.clone().bridge_loop()));
        }
        self.session.attend_again();
        self.session.watch_rings();
        Ok(())
    }

    async fn disconnect(&self) {
        self.stop().await;
        self.session.host.account_state(&self.session.account, AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        self.stop().await;
        match self.session.client.logout().await {
            Err(e) if crate::sync::session_ended(&e) => Ok(()),
            result => result.map_err(errors::refused).context(say::NO_LOGOUT),
        }
    }

    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        self.deliver(chat, item, options).await
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let item = Outgoing::Text { body: body.to_string(), entities: Vec::new() };
        let options = SendOptions { reply_to: reply_to.map(str::to_string), ..Default::default() };
        self.deliver(chat, &item, &options).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let options =
            SendOptions { reply_to: media.reply_to.clone(), local_id: media.local_id.clone(), ..Default::default() };
        self.deliver(chat, &Outgoing::Media(media), &options).await
    }

    fn caps(&self) -> Vec<String> {
        caps::account_caps(!lock(&self.session.shelf).no_room)
    }

    fn limits(&self) -> AccountLimits {
        AccountLimits { file: self.session.upload_limit(), ..Default::default() }
    }

    fn features(&self) -> Features {
        caps::features()
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        self.session.edit(chat, message, body, None).await
    }

    async fn edit_message(
        &self,
        chat: &str,
        message: &str,
        body: &str,
        entities: Option<&[TextEntity]>,
    ) -> Result<()> {
        self.session.edit(chat, message, body, entities).await
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        self.session.delete(chat, message).await
    }

    async fn press_button(
        &self,
        chat: &str,
        message: &str,
        button: &str,
        _answer: Option<&[String]>,
    ) -> Result<Pressed> {
        self.session.press(chat, message, button).await
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        self.session.react(chat, message, emoji).await
    }

    async fn join_chat(&self, link: &str, accept: bool) -> Result<String> {
        self.session.join_chat(link, accept).await
    }

    async fn leave_chat(&self, chat: &str, delete: bool) -> Result<()> {
        self.session.leave_chat(chat, delete).await
    }

    async fn delete_chat(&self, chat: &str) -> Result<()> {
        self.session.delete_chat(chat).await
    }

    async fn delete_chat_for_everyone(&self, chat: &str) -> Result<()> {
        self.session.delete_chat_for_everyone(chat).await
    }

    async fn set_blocked(&self, user: &str, blocked: bool) -> Result<()> {
        self.session.set_blocked(user, blocked).await
    }

    async fn report(
        &self,
        chat: &str,
        messages: &[String],
        option: Option<&str>,
        text: Option<&str>,
    ) -> Result<ReportStep> {
        self.session.report(chat, messages, option, text).await
    }

    async fn load_around(&self, chat: &str, message: &str, limit: u32) -> Result<bool> {
        self.session.load_around(chat, message, limit).await
    }

    async fn load_at(&self, chat: &str, anchor: &Anchor, limit: u32) -> Result<Option<String>> {
        self.session.load_at(chat, anchor, limit).await
    }

    async fn watch(&self, chat: Option<&str>) {
        self.session.watch(chat);
    }

    async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        self.session.contacts(query).await
    }

    async fn start_chat(&self, contact: &str) -> Result<String> {
        self.session.start_chat(contact).await
    }

    async fn create_group(&self, name: &str, members: &[String]) -> Result<String> {
        self.new_chat("group", name, None, None, members, &ChatSettings::default(), None).await
    }

    async fn new_chat(
        &self,
        kind: &str,
        name: &str,
        about: Option<&str>,
        picture: Option<&Path>,
        members: &[String],
        settings: &ChatSettings,
        parent: Option<&str>,
    ) -> Result<String> {
        self.session.new_chat(&Wanted { kind, name, about, picture, members, settings, parent }).await
    }

    async fn invite_preview(&self, link: &str) -> Result<ChatInfo> {
        self.session.invite_preview(link).await
    }

    async fn open_link(&self, link: &str) -> Result<Opened> {
        self.session.open_link(link).await
    }

    async fn chat_details(&self, chat: &str) -> Result<ChatDetails> {
        self.session.chat_details(chat).await
    }

    async fn chat_info(&self, chat: &str) -> Result<ChatInfo> {
        self.session.chat_info(chat).await
    }

    async fn members(
        &self,
        chat: &str,
        query: Option<&str>,
        filter: MemberFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<MemberPage> {
        self.session.members(chat, query, filter, cursor, limit).await
    }

    async fn pictures(&self, user: &str, cursor: Option<&str>) -> Result<(Vec<String>, Option<String>)> {
        self.session.pictures(user, cursor).await
    }

    async fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        self.session.administer(chat, action).await
    }

    async fn message_link(&self, chat: &str, message: &str) -> Result<String> {
        self.session.message_link(chat, message).await
    }

    async fn message_info(&self, chat: &str, message: &str) -> Result<MessageInfo> {
        self.session.message_info(chat, message).await
    }

    async fn pin_message(
        &self,
        chat: &str,
        message: &str,
        pinned: bool,
        _duration: Option<u32>,
        _notify: bool,
        only_me: bool,
    ) -> Result<()> {
        self.session.pin_message(chat, message, pinned, only_me).await
    }

    async fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
        self.session.set_archived(&self.session.room(chat)?, archived).await
    }

    async fn set_pinned(&self, chat: &str, pinned: bool) -> Result<()> {
        self.session.set_pinned(&self.session.room(chat)?, pinned).await
    }

    async fn order_pinned(&self, parent: Option<&str>, archived: bool, chats: &[String]) -> Result<()> {
        // No chat is at the top of anything but the list of the account.
        if parent.is_some() || archived {
            return Ok(());
        }
        self.session.order_pinned(chats).await
    }

    async fn set_muted(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        self.session.set_muted(&self.session.room(chat)?, until).await
    }

    async fn set_unread(&self, chat: &str, unread: bool) -> Result<()> {
        self.session.set_unread(&self.session.room(chat)?, unread).await
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        self.session.read_up(chat, |receipts, latest| receipts.public_read_receipt(latest)).await
    }

    async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
        self.session.read_up(chat, |receipts, latest| receipts.private_read_receipt(latest)).await
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        let room = self.session.room(chat)?;
        // A bridge that does not pass it on has no use for it.
        if self.session.bridge(&room).await.features.is_some_and(|features| !features.typing_notifications) {
            return Ok(());
        }
        // The SDK leaves out repeated notices.
        room.typing_notice(active).await.map_err(errors::refused)
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let wanted = limit.max(1) as usize;
        let mut found = 0;
        let rooms = self.session.rooms_of(chat)?;
        for (place, room) in rooms.iter().enumerate() {
            match self.older(room, limit, wanted.saturating_sub(found)).await {
                Ok((more, true)) => {
                    found += more;
                    if found >= wanted && place + 1 < rooms.len() {
                        return Ok(true);
                    }
                }
                Ok((_, false)) => return Ok(true),
                // The account may not read the room that was there before.
                Err(e) if place > 0 && e.downcast_ref::<Refused>().is_some() => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        let session = &self.session;
        let stored = session.host.get_message(&session.account, chat, message).context("unknown message")?;
        let Content::Media(media) = &stored.content else { bail!(say::NO_FILE) };
        if let Some(path) = media.path.as_ref().filter(|path| Path::new(path).exists()) {
            return Ok(path.clone());
        }
        let (room, event) = session.find_event(chat, &event_id(message)?).await?;
        if event.kind.is_utd() {
            bail!(say::FILE_LOCKED);
        }
        let json: Value = event.raw().deserialize_as_unchecked()?;
        let source = match session.held_file(&room, &json).await? {
            Some(source) => source,
            None => mapping::sources(&json).context(say::NO_FILE)?.file,
        };
        // A sticker's name is a description, not a file name.
        let file_name = media.file_name.as_deref().filter(|_| media.kind != MediaKind::Sticker);
        let name = format!("{}.{}", media::file_stem(message), media::extension(file_name, &media.mime));
        let path = session.host.media_dir(&session.account).join(name);
        let report = session.reporter(chat, Some(message));
        if let Err(e) = media::download(&session.client, source, MediaFormat::File, &path, report).await {
            if media::is_gone(&e) {
                log::info!("[matrix] the server has no file for {message}: {e:#}");
                return Err(MediaGone.into());
            }
            let typed = e.downcast_ref().and_then(errors::typed);
            return Err(typed.map_or(e, |typed| typed.context(say::NOT_DOWNLOADED)));
        }
        let path = path.to_str().context("the media directory has an unusable name")?.to_string();

        // Read again: a reaction or an edit may have arrived meanwhile.
        let mut current = session.host.get_message(&session.account, chat, message).unwrap_or(stored);
        if let Content::Media(media) = &mut current.content {
            media.path = Some(path.clone());
            session.host.upsert_message(current, false);
        }
        Ok(path)
    }

    fn settings_changed(&self, settings: &Settings) {
        let import = settings.stickers.import;
        // Any other change of the settings is no reason to look at the packs.
        if !self.session.importing.swap(import, Ordering::Relaxed) && import {
            self.session.pack_wake.notify_one();
        }
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.session.keep_sticker(file, Kept::Favorite, favorite).await
    }

    async fn mirror_sticker(&self, file: &Path, _keywords: &[String]) -> Result<()> {
        self.session.keep_sticker(file, Kept::Mirror, true).await
    }

    async fn unmirror_sticker(&self, file: &Path) -> Result<()> {
        self.session.keep_sticker(file, Kept::Mirror, false).await
    }

    async fn fetch_pack(&self, pack: &str) -> Result<()> {
        self.session.fetch_pack(pack).await
    }

    async fn install_pack(&self, pack: &str, installed: bool) -> Result<()> {
        self.session.install_pack(pack, installed).await
    }

    async fn mirror_pack(&self, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
        self.session.mirror_pack(pack, stickers).await
    }

    async fn unmirror_pack(&self, remote: &str) -> Result<()> {
        self.session.unmirror_pack(remote).await
    }

    async fn verify(&self, recovery_key: &str) -> Result<()> {
        let session = &self.session;
        let encryption = session.client.encryption();
        let had_identity = session.has_identity().await;
        let recovered = encryption.recovery().recover(recovery_key.trim()).await;
        let has_identity = session.has_identity().await;
        match recovered {
            Ok(()) => session.links.clear_flag(KEY_UNFINISHED),
            // The identity is in and this device is signed with it. The key
            // will never open that backup, however often it is entered.
            Err(RecoveryError::SecretStorage(SecretStorageError::InconsistentBackupDecryptionKey)) if has_identity => {
                log::warn!("[matrix] the key backup of {} was made with another key", session.account);
                session.links.clear_flag(KEY_UNFINISHED);
            }
            Err(e) => {
                log::warn!("[matrix] recovery failed");
                if has_identity && !had_identity {
                    session.links.set_flag(KEY_UNFINISHED);
                }
                return Err(anyhow!(e).context(say::STILL_LOCKED));
            }
        }
        // The backup needs a moment to become active after its key arrives.
        let _ = tokio::time::timeout(Duration::from_secs(20), encryption.backups().wait_for_steady_state()).await;
        session.verification_changed().await;
        session.retry_undecrypted();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_needed_for_the_identity() {
        assert_eq!(key_needed(RecoveryState::Incomplete, false), Some(true));
        // No backup that the key could open: it has done all it can.
        assert_eq!(key_needed(RecoveryState::Incomplete, true), Some(false));
        assert_eq!(key_needed(RecoveryState::Enabled, false), Some(false));
        assert_eq!(key_needed(RecoveryState::Disabled, false), Some(false));
        // Started without network: the server has to be asked.
        assert_eq!(key_needed(RecoveryState::Unknown, false), None);
        assert_eq!(key_needed(RecoveryState::Unknown, true), Some(false));
    }
}
