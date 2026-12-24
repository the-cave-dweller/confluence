//! The daemon's core: owns the accounts and their backends, stores what they
//! report, answers client requests and fans events out to clients.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{BackendRef, Host, HostRef, LoginContext, SendFailed};
use confluence_core::ipc::{Event, PROTOCOL_VERSION, Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::network::effective_network;
use confluence_core::paths;
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::demo;
use crate::network::Network;
use crate::notify::Note;
use crate::outgoing::{self, Converter};
use crate::settings::{self, SettingsFile};
use crate::stickers;
use crate::storage::{self, Order, Removed, Roots};
use crate::store::{Before, LOCAL, Store};
use crate::transfers::{BROKE_OFF, CANCELLED, NO_MESSAGE, Transfers, UploadEnd, Uploading};

/// Messages of one chat sent to clients in a single event. Clients page the
/// rest from the store.
const EVENT_BATCH: usize = 50;
/// Pause between two copies of the sticker sync, to stay well clear of the
/// networks' rate limits.
const COPY_PAUSE: Duration = Duration::from_millis(1500);
/// Longest one copy may take: it can include a conversion, an upload and
/// the waits a network asks for between requests, which the backends sit
/// out themselves for some minutes before they give up.
const COPY_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a network's copies wait after one failed. Doubled for every
/// further failure in a row, up to `COPY_BACKOFF_MAX`.
const COPY_BACKOFF: Duration = Duration::from_secs(30);
const COPY_BACKOFF_MAX: Duration = Duration::from_secs(1800);
/// Failures after which a network is taken to refuse a sticker.
const COPY_TRIES: u32 = 3;
/// Kept with an account's secrets while the account lacks copies of the
/// sticker sync that its network is recorded to hold: it was linked after
/// they were made, or could not take them then.
const COPIES_OWED: &str = "sticker-copies-owed";
/// Longest a message being sent keeps the next ones of its chat waiting.
const SEND_TURN: Duration = Duration::from_secs(300);
/// How long after a send failed its message is still recognised by what it says
/// when the network tells of it after all.
const FAILED_ECHO: Duration = Duration::from_secs(300);
/// How much earlier than here, in milliseconds, the clock of a network may say
/// that a message was sent.
const CLOCKS: i64 = 300_000;
/// Longest page of a search or of a list of files.
const LONGEST_PAGE: u32 = 200;
/// How long an answer waits for the search of a program that converts audio.
/// What is found later is told to everybody.
const CONVERTER_PATIENCE: Duration = Duration::from_secs(2);
/// When the files of this device are looked through for the first time after
/// the start, and how often from then on.
const FIRST_CLEANING: Duration = Duration::from_secs(120);
const CLEANING: Duration = Duration::from_secs(6 * 3600);

/// What this service can do (`ipc::feature`), for the answer to `Hello`. A
/// name is here once all of its requests work.
pub const FEATURES: &[&str] = &[
    feature::SETTINGS,
    feature::TRANSFERS,
    feature::STORAGE,
    feature::PLAYED,
    feature::VOICE_GUARD,
    feature::RESEND,
    feature::EDIT,
    feature::FORWARD,
    feature::SEARCH,
    feature::RECORDING,
    feature::REPLACES,
];
/// The capabilities of a network (`model::cap`) whose requests this service
/// answers. One it does not is not announced, whatever the backend says.
pub const CAPS: &[&str] = &[];

const NOT_SAVED: &str = "Could not save the settings";
/// The file of a message that is to be sent again is gone.
pub const FILE_GONE: &str = "The file is no longer available";
pub const NOT_FORWARDED: &str = "Could not forward: the file is no longer available";
pub const NOT_FAILED: &str = "Only a message that was not sent can be sent again";
pub const NOT_EDITABLE: &str = "Only your own text messages can be edited";
pub const NO_EDITING: &str = "This network cannot edit messages";
pub const NO_DELETING: &str = "This network cannot delete messages for everyone";
pub const BEING_SENT: &str = "It is being sent right now";
pub const PROTECTED: &str = "The sender does not allow forwarding this";
pub const NOT_FORWARDABLE: &str = "Nothing here can be forwarded";

/// `FEATURES`, without those named in `hidden`, separated by commas: for
/// trying an interface as it looks next to an older service.
fn features_but(hidden: Option<&str>) -> Vec<String> {
    let hidden: Vec<&str> = hidden.unwrap_or_default().split(',').map(str::trim).collect();
    FEATURES.iter().filter(|name| !hidden.contains(name)).map(|name| name.to_string()).collect()
}

/// An account of which nothing is known yet.
fn new_account(id: &str, protocol: Protocol) -> Account {
    Account {
        id: id.to_string(),
        protocol,
        label: String::new(),
        display_name: None,
        state: AccountState::Connecting,
        needs_verification: false,
        calls: !matches!(protocol, Protocol::Matrix | Protocol::Telegram),
        features: Features::default(),
        bridges: Vec::new(),
        caps: Vec::new(),
        limits: Default::default(),
        send_wait: None,
        saved_chat: None,
        proxy: false,
        sync: None,
    }
}

/// The names in `caps` that are in `known`, sorted, each once.
fn caps_among(known: &[&str], mut caps: Vec<String>) -> Vec<String> {
    caps.retain(|name| known.contains(&name.as_str()));
    caps.sort();
    caps.dedup();
    caps
}

/// Writes down in an account what its backend can do now. The backend is
/// asked before the accounts are locked: it may ask the hub back.
fn able(backend: &BackendRef) -> impl FnOnce(&mut Account) + use<> {
    let (features, caps) = (backend.features(), caps_among(CAPS, backend.caps()));
    move |account| {
        account.features = features;
        account.caps = caps;
    }
}

struct Entry {
    account: Account,
    backend: Option<BackendRef>,
    /// Being linked: not stored, not listed, no events.
    provisional: bool,
}

/// The last message being sent to a chat: its number, and what tells the
/// next one that it may go.
type Turn = (u64, oneshot::Receiver<()>);

/// Which message: its account, its chat and its id.
type Which = (String, String, String);

fn which(m: &Message) -> Which {
    (m.account.clone(), m.chat.clone(), m.id.clone())
}

/// The messages made here whose sending is not over, or not for long.
#[derive(Default)]
struct Sends {
    /// Until it is known what became of them. One that is not here any more
    /// when its turn comes was taken back, and does not leave.
    leaving: HashMap<Which, Leaving>,
    /// When each of those that failed lately did.
    failed: HashMap<Which, Instant>,
}

impl Sends {
    /// Has a message that is going away not leave any more. No, when its
    /// network was given it already: then nothing changes.
    fn take_back(&mut self, message: &Which) -> bool {
        if self.leaving.get(message).is_some_and(|leaving| leaving.handed) {
            return false;
        }
        self.leaving.remove(message);
        true
    }

    /// Notes that a network is about to be given a message. No, when it was
    /// taken back while it waited.
    fn hand(&mut self, message: &Which) -> bool {
        self.leaving.get_mut(message).map(|leaving| leaving.handed = true).is_some()
    }

    fn failed_now(&mut self, message: Which) {
        self.failed.retain(|_, at| at.elapsed() < FAILED_ECHO);
        self.failed.insert(message, Instant::now());
    }
}

/// One that is on its way, or waits for its turn.
#[derive(Default)]
struct Leaving {
    /// Its backend was given it.
    handed: bool,
    settled: Option<Settled>,
}

/// The network told of a message before its backend returned the id it got.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Settled {
    /// By the token it was sent with.
    ByToken,
    /// Taken for the one with this id, which says the same.
    ByContent(String),
}

/// Has no id of its network yet, or never got one.
fn is_unsent(m: &Message) -> bool {
    m.outgoing && m.id.starts_with(LOCAL) && matches!(m.status, Delivery::Pending | Delivery::Failed)
}

/// Whether what a network tells of can be, by what it says, a message that was
/// sent from here.
fn says_the_same(ours: &Message, told: &Message) -> bool {
    match (&ours.content, &told.content) {
        (Content::Text { body: a }, Content::Text { body: b }) => a.trim() == b.trim(),
        (Content::Media(a), Content::Media(b)) => {
            let caption = |m: &Media| m.caption.as_deref().unwrap_or_default().trim().to_string();
            let same_size = a.size.is_none() || b.size.is_none() || a.size == b.size;
            // Networks make smaller copies of pictures. One that failed is not
            // given up for a picture that may be another.
            let same_file = same_size || (a.kind == MediaKind::Image && ours.status == Delivery::Pending);
            a.kind == b.kind && caption(a) == caption(b) && same_file
        }
        _ => false,
    }
}

struct Flow {
    account: String,
    input: async_channel::Sender<String>,
    task: Option<AbortHandle>,
}

pub struct Hub {
    me: Weak<Hub>,
    pub(crate) store: Mutex<Store>,
    events: broadcast::Sender<Event>,
    accounts: Mutex<Vec<Entry>>,
    flows: Mutex<HashMap<u64, Flow>>,
    next_flow: AtomicU64,
    next_local: AtomicU64,
    focus: Mutex<Option<(String, String)>>,
    calls: Mutex<HashMap<String, CallInfo>>,
    notes: mpsc::UnboundedSender<Note>,
    settings: Mutex<Settings>,
    settings_file: SettingsFile,
    /// One change of the settings at a time.
    settings_turn: Mutex<()>,
    pub(crate) network: Network,
    pub(crate) transfers: Transfers,
    converter: Converter,
    /// The files of this device are looked through by one at a time.
    cleaning: Mutex<()>,
    /// What interfaces were last told about the machine, if any asked. Held
    /// while they are told, so that the last event they hear is what holds.
    /// Answers do not come in that order by themselves: see `settings_reply`.
    told: Mutex<Option<ServiceStatus>>,
    /// Where the line of messages being sent to each chat ends, by account
    /// and chat.
    sending: Mutex<HashMap<(String, String), Turn>>,
    /// Taken with the store at hand, never the other way round.
    sends: Mutex<Sends>,
    /// The user turned the sticker sync on.
    sticker_sync: AtomicBool,
    /// The user asked for the copies of the sticker sync to be removed, and
    /// that has not started yet.
    sync_undo: AtomicBool,
    /// Wakes the sticker sync: something may need copying or removing.
    sync_kick: Notify,
    sync_running: AtomicBool,
    /// How often each copy failed. At `COPY_TRIES` the network is taken to
    /// refuse the sticker, which is left alone until the daemon restarts.
    sync_failed: Mutex<HashMap<(String, Protocol), u32>>,
    /// Networks whose copies wait after a failure: until when, and how many
    /// failed in a row.
    sync_paused: Mutex<HashMap<Protocol, (Instant, u32)>>,
    /// Stickers being removed are taken off the networks one at a time.
    sticker_drops: tokio::sync::Mutex<()>,
    pub shutdown: Notify,
}

pub fn now_ms() -> Timestamp {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as Timestamp).unwrap_or(0)
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in one task must not take the whole daemon down with it.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes a message the last one of its chat, for the list.
fn set_last(chat: &mut Chat, message: &Message) {
    chat.last_ts = message.ts;
    chat.preview = preview_of(message, chat.kind);
    chat.last_outgoing = message.outgoing;
    chat.last_status = if message.outgoing { message.status } else { Delivery::Sent };
}

/// Puts into a chat that comes from its network what only this device knows
/// of it.
fn keep_own_of_chat(chat: &mut Chat, stored: &Chat) {
    chat.keep_media = stored.keep_media;
    chat.last_outgoing = stored.last_outgoing;
    chat.last_status = stored.last_status;
    if stored.muted_here {
        (chat.muted_here, chat.muted, chat.muted_until) = (true, stored.muted, stored.muted_until);
    }
}

/// The same for a message: that it was listened to, and how the download of
/// its file ended. A file that takes the place of another starts anew.
fn keep_own_of_message(store: &Store, message: &mut Message) {
    let Content::Media(media) = &mut message.content else { return };
    let Ok(Some(stored)) = store.message(&message.account, &message.chat, &message.id) else { return };
    message.played |= stored.played;
    if let Content::Media(old) = &stored.content
        && media.path.is_none()
        && old.state != MediaState::Remote
        && (media.kind, media.size) == (old.kind, old.size)
    {
        media.state = old.state;
    }
}

/// Chat-list line for a message: group messages name their sender.
fn preview_of(message: &Message, kind: ChatKind) -> String {
    let text = message.content.preview();
    let service = matches!(message.content, Content::Notice { .. } | Content::Call { .. });
    if kind != ChatKind::Direct && !message.outgoing && !service && !message.sender_name.is_empty() {
        format!("{}: {}", message.sender_name, text)
    } else {
        text
    }
}

impl Hub {
    pub fn new(
        store: Store,
        notes: mpsc::UnboundedSender<Note>,
        settings_file: SettingsFile,
        network: Network,
        transfers: Transfers,
        converter: Converter,
    ) -> Arc<Hub> {
        let (events, _) = broadcast::channel(1024);
        let (settings, sticker_sync) = settings_file.load();
        Arc::new_cyclic(|me| Hub {
            me: me.clone(),
            store: Mutex::new(store),
            events,
            accounts: Mutex::new(Vec::new()),
            flows: Mutex::new(HashMap::new()),
            next_flow: AtomicU64::new(1),
            next_local: AtomicU64::new(1),
            focus: Mutex::new(None),
            calls: Mutex::new(HashMap::new()),
            notes,
            settings: Mutex::new(settings),
            settings_file,
            settings_turn: Mutex::new(()),
            network,
            transfers,
            converter,
            cleaning: Mutex::new(()),
            told: Mutex::new(None),
            sending: Mutex::new(HashMap::new()),
            sends: Mutex::default(),
            sticker_sync: AtomicBool::new(sticker_sync),
            sync_undo: AtomicBool::new(false),
            sync_kick: Notify::new(),
            sync_running: AtomicBool::new(false),
            sync_failed: Mutex::new(HashMap::new()),
            sync_paused: Mutex::new(HashMap::new()),
            sticker_drops: tokio::sync::Mutex::new(()),
            shutdown: Notify::new(),
        })
    }

    pub(crate) fn arc(&self) -> Arc<Hub> {
        self.me.upgrade().expect("hub is alive while its methods run")
    }

    fn host(&self) -> HostRef {
        self.arc()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn emit(&self, event: Event) {
        // No receivers just means no client is connected.
        let _ = self.events.send(event);
    }

    fn note(&self, note: Note) {
        let _ = self.notes.send(note);
    }

    pub(crate) fn is_provisional(&self, account: &str) -> bool {
        lock(&self.accounts).iter().any(|e| e.account.id == account && e.provisional)
    }

    fn backend(&self, account: &str) -> Result<BackendRef> {
        lock(&self.accounts)
            .iter()
            .find(|e| e.account.id == account)
            .and_then(|e| e.backend.clone())
            .ok_or_else(|| anyhow!("account {account} is not connected"))
    }

    /// The backends of the accounts that are connected.
    pub(crate) fn online_backends(&self) -> HashMap<String, BackendRef> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.state == AccountState::Online)
            .filter_map(|e| Some((e.account.id.clone(), e.backend.clone()?)))
            .collect()
    }

    /// Changes a stored message and sends it to clients again. Returns it as it
    /// is now, or nothing when it is unknown or stays as it was.
    pub(crate) fn amend_message(&self, account: &str, chat: &str, id: &str, change: impl FnOnce(&mut Message)) -> Option<Message> {
        let changed = {
            let store = lock(&self.store);
            let stored = store.message(account, chat, id).ok().flatten()?;
            let mut changed = stored.clone();
            change(&mut changed);
            if changed == stored {
                return None;
            }
            if let Err(e) = store.save_message(&changed) {
                log::error!("[hub] saving message: {e:#}");
                return None;
            }
            changed
        };
        if !self.is_provisional(account) {
            self.emit(Event::Messages { account: account.into(), chat: chat.into(), messages: vec![changed.clone()] });
        }
        Some(changed)
    }

    /// Applies a change to an account and tells clients, unless it is still
    /// being linked.
    fn update_account(&self, account: &str, change: impl FnOnce(&mut Account), persist: bool) {
        let updated = {
            let mut accounts = lock(&self.accounts);
            let Some(entry) = accounts.iter_mut().find(|e| e.account.id == account) else { return };
            let before = entry.account.clone();
            change(&mut entry.account);
            if entry.provisional || entry.account == before {
                return;
            }
            entry.account.clone()
        };
        if persist && let Err(e) = lock(&self.store).save_account(&updated) {
            log::error!("[hub] saving account {account}: {e:#}");
        }
        self.emit(Event::Account { account: updated });
    }

    /// Asks the account's backend again what it can do, together with
    /// another change of the account.
    fn update_able(&self, account: &str, change: impl FnOnce(&mut Account)) {
        let able = self.backend(account).ok().map(|backend| able(&backend));
        self.update_account(
            account,
            |a| {
                change(a);
                if let Some(able) = able {
                    able(a);
                }
            },
            false,
        );
    }

    /// What the service found out about the machine, as far as it knows now.
    fn status(&self) -> ServiceStatus {
        let (metered, source) = self.network.known();
        ServiceStatus { metered, metered_source: source.into(), voice_converter: self.converter.known(), ..Default::default() }
    }

    /// Puts new settings in place and tells the interfaces. Without any, they
    /// are only told when the machine is not as they were last told.
    pub(crate) fn tell(&self, settings: Option<Settings>) -> ServiceStatus {
        let status = {
            let mut told = lock(&self.told);
            let status = self.status();
            let differs = |t: &ServiceStatus| (t.metered, &t.voice_converter) != (status.metered, &status.voice_converter);
            let news = settings.is_some() || told.as_ref().is_some_and(differs);
            if let Some(settings) = settings {
                *lock(&self.settings) = settings;
            }
            if news {
                self.emit(Event::Settings { settings: self.settings(), status: status.clone() });
            }
            *told = Some(status.clone());
            status
        };
        self.recheck_transfers();
        status
    }

    /// Looks at the connection again when that was a while ago, without
    /// keeping anybody waiting.
    fn look_at_network(&self) {
        if self.network.is_stale() {
            let hub = self.arc();
            tokio::spawn(async move {
                hub.network.metered().await;
                hub.tell(None);
            });
        }
    }

    /// Finds out which program converts audio here, unless that is known.
    async fn look_for_converter(&self) {
        if self.converter.known().is_some() {
            return;
        }
        let hub = self.arc();
        let look = tokio::task::spawn_blocking(move || hub.note_converter());
        let _ = tokio::time::timeout(CONVERTER_PATIENCE, look).await;
    }

    /// The same for whoever may block, with news for everybody.
    fn note_converter(&self) {
        if self.converter.look() {
            self.tell(None);
        }
    }

    /// Changes the settings, stores them and tells everybody. What could not
    /// be stored does not count: the old ones stay.
    fn change_settings(&self, change: impl FnOnce(&Settings) -> Result<Settings>) -> Result<Reply> {
        let _turn = lock(&self.settings_turn);
        let old = self.settings();
        let new = change(&old)?;
        if let Err(e) = self.settings_file.save_settings(&old, &new) {
            log::error!("[hub] saving the settings: {e}");
            bail!(NOT_SAVED);
        }
        let cleaned_otherwise = new.storage != old.storage;
        let reply = self.apply_settings(new);
        if cleaned_otherwise {
            let hub = self.arc();
            tokio::spawn(async move { hub.clean().await });
        }
        Ok(reply)
    }

    /// The settings as they are now, for an answer that is about to leave. The
    /// one its request was given may be older than an event sent since.
    /// Nothing is looked up here: this runs between two frames of a client.
    pub fn settings_reply(&self) -> Reply {
        Reply::Settings { settings: self.settings(), status: self.status() }
    }

    fn apply_settings(&self, settings: Settings) -> Reply {
        let status = self.tell(Some(settings.clone()));
        let backends: Vec<BackendRef> = lock(&self.accounts).iter().filter_map(|e| e.backend.clone()).collect();
        for backend in backends {
            backend.settings_changed(&settings);
        }
        Reply::Settings { settings, status }
    }

    /// Forgets the switches of an account: its id may be given to another.
    async fn forget_switches(&self, account: &str) {
        let id = account.to_string();
        let forgotten = self.blocking(move |hub| {
            let _turn = lock(&hub.settings_turn);
            // The file is asked too when the settings have nothing of the
            // account: it may, if it could not be written the last time. And
            // the account goes whether or not it can be written now.
            let written = hub.settings_file.forget_account(&id);
            let mut settings = hub.settings();
            let notified = settings.notifications.accounts.remove(&id).is_some();
            let connected = settings.accounts.connect.remove(&id).is_some();
            if notified || connected {
                hub.apply_settings(settings);
            }
            Ok(written?)
        });
        if let Err(e) = forgotten.await {
            log::error!("[hub] saving the settings without {account}: {e:#}");
        }
    }

    async fn save_sticker_sync(&self, enabled: bool) -> Result<()> {
        self.blocking(move |hub| {
            // Two changes at once leave the same in the file and here.
            let _turn = lock(&hub.settings_turn);
            hub.settings_file.save_sticker_sync(enabled).map_err(|e| {
                log::error!("[hub] saving the sticker sync: {e}");
                anyhow!(NOT_SAVED)
            })?;
            hub.sticker_sync.store(enabled, Ordering::Relaxed);
            Ok(())
        })
        .await
    }

    /// The networks the sticker sync can copy to right now: those with an
    /// account connected and none still on its way. What a network holds is
    /// kept per network, so a copy has to reach all of its accounts; those
    /// that have to be linked again, or failed, are not waited for and get
    /// their copies later (`catch_up`).
    fn online_networks(&self) -> Vec<Protocol> {
        let mut out = Vec::new();
        let mut waiting = Vec::new();
        for e in lock(&self.accounts).iter().filter(|e| !e.provisional) {
            match e.account.state {
                AccountState::Online if e.backend.is_some() => {
                    if !out.contains(&e.account.protocol) {
                        out.push(e.account.protocol);
                    }
                }
                AccountState::Online | AccountState::Offline | AccountState::Connecting => waiting.push(e.account.protocol),
                AccountState::NeedsLogin | AccountState::Error { .. } => {}
            }
        }
        out.retain(|network| !waiting.contains(network));
        out
    }

    fn sync_status(&self) -> StickerSyncStatus {
        let all = lock(&self.store).stickers().unwrap_or_default();
        let online = self.online_networks();
        let failed = lock(&self.sync_failed);
        let refused = |s: &Sticker, network: Protocol| failed.get(&(s.id.clone(), network)).is_some_and(|n| *n >= COPY_TRIES);
        let pending = online
            .into_iter()
            .map(|network| StickerSyncCount {
                network,
                count: all.iter().filter(|s| stickers::lacks(s, network) && !refused(s, network)).count() as u32,
            })
            .collect();
        StickerSyncStatus {
            enabled: self.sticker_sync.load(Ordering::Relaxed),
            running: self.sync_running.load(Ordering::Relaxed) || self.sync_undo.load(Ordering::Relaxed),
            pending,
            copied: all.iter().map(|s| s.mirrored.len() as u32).sum(),
            failed: failed.values().filter(|n| **n >= COPY_TRIES).count() as u32,
            ..Default::default()
        }
    }

    fn emit_sync_status(&self) {
        self.emit(Event::StickerSync { status: self.sync_status() });
    }

    /// Waits for an account's answer about a sticker, for as long as a copy
    /// may take. True when it did what was asked.
    async fn answered(sticker: &Sticker, network: Protocol, work: impl Future<Output = Result<()>>) -> bool {
        match tokio::time::timeout(COPY_TIMEOUT, work).await {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                log::warn!("[stickers] {} for sticker {}: {e:#}", network.as_str(), sticker.id);
                false
            }
            Err(_) => {
                log::warn!("[stickers] {} timed out for sticker {}", network.as_str(), sticker.id);
                false
            }
        }
    }

    /// Asks every account of a network to keep, or to drop, a sticker.
    /// True when all of them did.
    async fn mirror(&self, sticker: &Sticker, network: Protocol, keep: bool) -> bool {
        let file = PathBuf::from(&sticker.path);
        // An account that has to be linked again, or failed, cannot take a
        // copy and must not make the copy fail for the others.
        let (backends, left_out) = if keep { self.copy_targets(network) } else { (self.backends(&[network]), Vec::new()) };
        // With nobody to ask, nothing was copied.
        let mut done = !(keep && backends.is_empty());
        for backend in backends {
            let work = async {
                if keep { backend.mirror_sticker(&file, &sticker.keywords).await } else { backend.unmirror_sticker(&file).await }
            };
            done &= Self::answered(sticker, network, work).await;
        }
        if done {
            for account in left_out {
                self.owe_copies(&account);
            }
        }
        done
    }

    /// Notes that an account lacks copies its network is recorded to hold.
    fn owe_copies(&self, account: &str) {
        if self.load_secret(account, COPIES_OWED).is_none() {
            self.save_secret(account, COPIES_OWED, "1");
        }
    }

    /// Takes a sticker off the accounts of a network: the copy the sticker
    /// sync made there (`copy`), the favourite (`favorite`), or both.
    async fn release(&self, sticker: &Sticker, network: Protocol, copy: bool, favorite: bool) {
        let file = PathBuf::from(&sticker.path);
        for backend in self.backends(&[network]) {
            // Each on its own: one may work without a connection where the
            // other does not.
            if copy {
                Self::answered(sticker, network, backend.unmirror_sticker(&file)).await;
            }
            if favorite {
                Self::answered(sticker, network, backend.sticker_favorite(&file, false)).await;
            }
        }
    }

    /// Changes a stored sticker and tells clients.
    fn update_sticker(&self, id: &str, change: impl FnOnce(&mut Sticker)) {
        {
            let store = lock(&self.store);
            let Ok(Some(mut sticker)) = store.sticker(id) else { return };
            change(&mut sticker);
            if let Err(e) = store.save_sticker(&sticker) {
                log::error!("[hub] saving sticker: {e:#}");
                return;
            }
        }
        self.emit(Event::Stickers);
    }

    /// Forgets that a network holds stickers, when its last account is
    /// gone: one linked later starts without them, and the sticker sync
    /// copies them there again.
    fn unfile_network(&self, network: Protocol) {
        let changed = {
            let store = lock(&self.store);
            let mut changed = false;
            for mut sticker in store.stickers().unwrap_or_default() {
                if !sticker.networks.contains(&network) && !sticker.mirrored.contains(&network) {
                    continue;
                }
                sticker.networks.retain(|n| *n != network);
                sticker.mirrored.retain(|n| *n != network);
                match store.save_sticker(&sticker) {
                    Ok(()) => changed = true,
                    Err(e) => log::error!("[hub] saving sticker: {e:#}"),
                }
            }
            changed
        };
        if changed {
            self.emit(Event::Stickers);
            self.emit_sync_status();
        }
    }

    /// The sticker sync: while it is on, copies every sticker of the
    /// library to each connected network that lacks it, one at a time. It
    /// also takes the copies back when asked, so that the two never run side
    /// by side.
    async fn sync_worker(self: Arc<Hub>) {
        loop {
            self.sync_kick.notified().await;
            if !self.sync_undo.load(Ordering::Relaxed) && !self.sticker_sync.load(Ordering::Relaxed) {
                continue;
            }
            self.sync_running.store(true, Ordering::Relaxed);
            loop {
                // Asked for during a copy, the undo starts when that copy ends.
                if self.sync_undo.swap(false, Ordering::Relaxed) {
                    self.undo_sync().await;
                } else if !self.sticker_sync.load(Ordering::Relaxed) || !(self.catch_up().await || self.copy_next().await) {
                    break;
                }
            }
            self.sync_running.store(false, Ordering::Relaxed);
            self.emit_sync_status();
        }
    }

    /// Gives an account the copies its network is recorded to hold and it
    /// lacks. False when no account waits for that right now.
    async fn catch_up(&self) -> bool {
        let online: Vec<(String, Protocol, BackendRef)> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.state == AccountState::Online)
            .filter_map(|e| Some((e.account.id.clone(), e.account.protocol, e.backend.clone()?)))
            .collect();
        let now = Instant::now();
        let owed = online.into_iter().find(|(account, network, _)| {
            self.load_secret(account, COPIES_OWED).is_some()
                && !lock(&self.sync_paused).get(network).is_some_and(|(until, _)| *until > now)
        });
        let Some((account, network, backend)) = owed else { return false };
        let all = lock(&self.store).stickers().unwrap_or_default();
        for sticker in all.iter().filter(|s| s.mirrored.contains(&network)) {
            // An undo, or the sync turned off, comes first: this starts
            // over when the sync is on again.
            if self.sync_undo.load(Ordering::Relaxed) || !self.sticker_sync.load(Ordering::Relaxed) {
                return true;
            }
            // Read again: this takes a while, and the copy may be gone.
            let current = lock(&self.store).sticker(&sticker.id).ok().flatten();
            let Some(current) = current.filter(|s| s.mirrored.contains(&network)) else { continue };
            if lock(&self.sync_failed).get(&(current.id.clone(), network)).is_some_and(|n| *n >= COPY_TRIES) {
                continue;
            }
            let file = PathBuf::from(&current.path);
            if !Self::answered(&current, network, backend.mirror_sticker(&file, &current.keywords)).await {
                // Started over after a wait, or once the account is back.
                if self.is_online(&account) {
                    self.copy_failed(&current.id, network);
                }
                return true;
            }
            if network != Protocol::Demo {
                tokio::time::sleep(COPY_PAUSE).await;
            }
        }
        match lock(&self.store).delete_secret(&account, COPIES_OWED) {
            Ok(()) => true,
            Err(e) => {
                // Not "done something": the same copies must not go out
                // again right away.
                log::error!("[hub] saving account {account}: {e:#}");
                false
            }
        }
    }

    /// Makes the next copy the sticker sync owes. False when there is none
    /// to make right now.
    async fn copy_next(&self) -> bool {
        let next = {
            let all = lock(&self.store).stickers().unwrap_or_default();
            let online = self.online_networks();
            let failed = lock(&self.sync_failed);
            let paused = lock(&self.sync_paused);
            let now = Instant::now();
            stickers::missing(&all, &online).into_iter().find(|(s, network)| {
                !paused.get(network).is_some_and(|(until, _)| *until > now)
                    && !failed.get(&(s.id.clone(), *network)).is_some_and(|n| *n >= COPY_TRIES)
            })
        };
        let Some((sticker, network)) = next else { return false };
        if self.mirror(&sticker, network, true).await {
            lock(&self.sync_paused).remove(&network);
            lock(&self.sync_failed).remove(&(sticker.id.clone(), network));
            self.update_sticker(&sticker.id, |s| {
                if !s.networks.contains(&network) {
                    s.networks.push(network);
                }
                if !s.mirrored.contains(&network) {
                    s.mirrored.push(network);
                }
            });
        } else if self.online_networks().contains(&network) {
            self.copy_failed(&sticker.id, network);
        }
        // Otherwise the connection went away under the copy, which says
        // nothing about the sticker: it is tried again once the network is back.
        self.emit_sync_status();
        if network != Protocol::Demo {
            tokio::time::sleep(COPY_PAUSE).await;
        }
        true
    }

    /// Notes a copy that failed. The cause may be the network's trouble of
    /// the moment (it asks for a long wait, the connection is poor) as well
    /// as the sticker, so the network's copies wait a while, longer after
    /// each failure in a row, and a sticker is only given up when it failed
    /// `COPY_TRIES` times.
    fn copy_failed(&self, sticker: &str, network: Protocol) {
        *lock(&self.sync_failed).entry((sticker.to_string(), network)).or_insert(0) += 1;
        let wait = {
            let mut paused = lock(&self.sync_paused);
            let streak = paused.get(&network).map_or(0, |(_, streak)| *streak);
            let wait = COPY_BACKOFF.saturating_mul(1 << streak.min(16)).min(COPY_BACKOFF_MAX);
            paused.insert(network, (Instant::now() + wait, streak + 1));
            wait
        };
        // Nothing else wakes the sync when the wait is over.
        let hub = self.arc();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            hub.sync_kick.notify_one();
        });
    }

    /// Removes from the networks every copy the sticker sync made. Stops
    /// when the user turns the sync on again.
    async fn undo_sync(&self) {
        self.emit_sync_status();
        let all = lock(&self.store).stickers().unwrap_or_default();
        for sticker in all.iter().filter(|s| !s.mirrored.is_empty()) {
            for network in sticker.mirrored.clone() {
                if self.sticker_sync.load(Ordering::Relaxed) {
                    return;
                }
                // Read again: this takes a while, and the user may have
                // changed the sticker meanwhile.
                let current = lock(&self.store).sticker(&sticker.id).ok().flatten();
                let Some(current) = current.filter(|s| s.mirrored.contains(&network)) else { continue };
                // Where the copy is an entry among the favourites and the
                // user made the sticker a favourite, the entry is theirs now.
                let theirs = current.favorite && stickers::mirror_is_favorite(network);
                if !theirs {
                    // A copy that could not be removed is forgotten all the same:
                    // the user asked for the networks to be told apart again.
                    self.mirror(&current, network, false).await;
                }
                self.update_sticker(&sticker.id, |s| {
                    s.mirrored.retain(|n| *n != network);
                    if !theirs {
                        s.networks.retain(|n| *n != network);
                    }
                });
                self.emit_sync_status();
                if !theirs && network != Protocol::Demo {
                    tokio::time::sleep(COPY_PAUSE).await;
                }
            }
        }
    }

    /// Loads the stored accounts and connects each in the background.
    pub fn start(&self) {
        tokio::spawn(self.arc().sync_worker());
        let at_start = std::env::var("CONFLUENCE_CLEAN_START").ok().as_deref() != Some("0");
        tokio::spawn(self.arc().clean_from_time_to_time(at_start));
        self.give_up_unsent();
        let stored = match lock(&self.store).accounts() {
            Ok(s) => s,
            Err(e) => {
                log::error!("[hub] reading accounts: {e:#}");
                return;
            }
        };
        for s in stored {
            let account = Account { label: s.label, display_name: s.display_name, ..new_account(&s.id, s.protocol) };
            lock(&self.accounts).push(Entry { account, backend: None, provisional: false });
            let hub = self.arc();
            tokio::spawn(async move {
                match restore(hub.host(), s.protocol, &s.id).await {
                    Ok(backend) => hub.restored(&s.id, backend).await,
                    Err(e) => {
                        log::error!("[hub] restoring {}: {e:#}", s.id);
                        hub.account_state(&s.id, AccountState::Error { message: format!("{e:#}") });
                    }
                }
            });
        }
    }

    /// Whatever the last run was still sending when it ended is not on its way
    /// any more, and must not look as if it were, in the list of chats either.
    fn give_up_unsent(&self) {
        let unsent = lock(&self.store).fail_pending().unwrap_or_else(|e| {
            log::error!("[hub] reading unsent messages: {e:#}");
            Vec::new()
        });
        if unsent.is_empty() {
            return;
        }
        log::info!("[hub] {} messages were left unsent by the last run", unsent.len());
        for message in &unsent {
            lock(&self.sends).failed_now(which(message));
        }
        let chats: HashSet<_> = unsent.iter().map(|m| (&m.account, &m.chat)).collect();
        for (account, chat) in chats {
            self.refresh_preview(account, chat);
        }
    }

    /// Takes over the backend of a stored account, once its session is
    /// open, and connects it.
    async fn restored(&self, account: &str, backend: BackendRef) {
        let able = able(&backend);
        let known = lock(&self.accounts).iter_mut().find(|e| e.account.id == account).map(|e| {
            e.backend = Some(backend.clone());
            able(&mut e.account);
            e.account.clone()
        });
        if let Some(account) = known {
            self.emit(Event::Account { account });
        } else {
            // Removed while its session was being opened: it must not come
            // back to life, and nothing has signed it out yet.
            log::info!("[hub] {account} was removed while it was starting");
            self.sign_out(account, &backend).await;
            self.drop_account_data(account);
            return;
        }
        if let Err(e) = backend.connect().await {
            log::error!("[hub] connecting {account}: {e:#}");
            self.account_state(account, AccountState::Error { message: format!("{e:#}") });
        }
    }

    /// Ends an account's session on its server, as far as that can be done
    /// now, and its connection.
    async fn sign_out(&self, account: &str, backend: &BackendRef) {
        // Without network the server-side logout cannot happen; the local
        // data still goes away.
        match tokio::time::timeout(Duration::from_secs(15), backend.logout()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log::warn!("[hub] logout of {account}: {e:#}"),
            Err(_) => log::warn!("[hub] logout of {account} timed out"),
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), backend.disconnect()).await;
    }

    /// Disconnects every backend, giving each a moment to close cleanly.
    pub async fn stop(&self) {
        let backends: Vec<BackendRef> = lock(&self.accounts).iter().filter_map(|e| e.backend.clone()).collect();
        for b in backends {
            let _ = tokio::time::timeout(Duration::from_secs(5), b.disconnect()).await;
        }
    }

    pub fn set_focus(&self, chat: Option<(String, String)>) {
        *lock(&self.focus) = chat;
    }

    fn new_account_id(&self, protocol: Protocol) -> String {
        let accounts = lock(&self.accounts);
        let mut n = 1;
        loop {
            let id = format!("{}-{n}", protocol.as_str());
            // A leftover directory would mix a new account with an old session.
            let free = !accounts.iter().any(|e| e.account.id == id)
                && !paths::data_dir().join("accounts").join(&id).exists();
            if free {
                return id;
            }
            n += 1;
        }
    }

    fn drop_account_data(&self, account: &str) {
        if let Err(e) = lock(&self.store).delete_account(account) {
            log::error!("[hub] deleting account {account}: {e:#}");
        }
        for dir in [paths::data_dir().join("accounts").join(account), paths::cache_dir().join("media").join(account)] {
            if dir.exists()
                && let Err(e) = std::fs::remove_dir_all(&dir)
            {
                log::warn!("[hub] removing {}: {e}", dir.display());
            }
        }
    }

    fn begin_login(&self, start: LoginStart) -> u64 {
        let protocol = start.protocol();
        let flow = self.next_flow.fetch_add(1, Ordering::Relaxed);
        let account = self.new_account_id(protocol);
        lock(&self.accounts).push(Entry { account: new_account(&account, protocol), backend: None, provisional: true });
        let (tx, rx) = async_channel::unbounded();
        lock(&self.flows).insert(flow, Flow { account: account.clone(), input: tx, task: None });

        let hub = self.arc();
        let ctx = LoginContext { host: self.host(), account: account.clone(), flow, input: rx };
        let task = tokio::spawn(async move {
            // Whoever had this id before, its switches are not for this account.
            hub.forget_switches(&account).await;
            let result = login(ctx, start).await;
            lock(&hub.flows).remove(&flow);
            match result {
                Ok(backend) => {
                    let able = able(&backend);
                    let linked = {
                        let mut accounts = lock(&hub.accounts);
                        accounts.iter_mut().find(|e| e.account.id == account).map(|e| {
                            e.backend = Some(backend.clone());
                            able(&mut e.account);
                            e.provisional = false;
                            if e.account.label.is_empty() {
                                e.account.label = account.clone();
                            }
                            e.account.clone()
                        })
                    };
                    let Some(linked) = linked else { return };
                    if let Err(e) = lock(&hub.store).save_account(&linked) {
                        log::error!("[hub] saving account {account}: {e:#}");
                    }
                    log::info!("[hub] linked {account}");
                    // The copies the sticker sync made on this network are
                    // on its other accounts, not on this one.
                    hub.owe_copies(&account);
                    hub.emit(Event::Account { account: linked });
                    hub.login_step(flow, LoginStep::Done { account: account.clone() });
                    if let Err(e) = backend.connect().await {
                        log::error!("[hub] connecting {account}: {e:#}");
                        hub.account_state(&account, AccountState::Error { message: format!("{e:#}") });
                    }
                }
                Err(e) => {
                    log::warn!("[hub] login of {account} failed: {e:#}");
                    lock(&hub.accounts).retain(|en| en.account.id != account);
                    hub.drop_account_data(&account);
                    hub.login_step(flow, LoginStep::Failed { message: format!("{e:#}") });
                }
            }
        });
        if let Some(f) = lock(&self.flows).get_mut(&flow) {
            f.task = Some(task.abort_handle());
        }
        flow
    }

    fn cancel_login(&self, flow: u64) {
        let Some(f) = lock(&self.flows).remove(&flow) else { return };
        if let Some(task) = f.task {
            task.abort();
        }
        lock(&self.accounts).retain(|e| !(e.account.id == f.account && e.provisional));
        self.drop_account_data(&f.account);
        self.login_step(flow, LoginStep::Failed { message: "cancelled".into() });
    }

    async fn remove_account(&self, account: &str) -> Result<()> {
        let (removed, last) = {
            let mut accounts = lock(&self.accounts);
            let Some(pos) = accounts.iter().position(|e| e.account.id == account && !e.provisional) else {
                bail!("no such account");
            };
            let removed = accounts.remove(pos);
            let last = !accounts.iter().any(|e| !e.provisional && e.account.protocol == removed.account.protocol);
            (removed, last)
        };
        // What is still being downloaded would come back after its data went.
        self.drop_transfers_of_account(account).await;
        if let Some(b) = &removed.backend {
            self.sign_out(account, b).await;
        }
        // Before its id is free again, which it is without its data.
        self.forget_switches(account).await;
        self.drop_account_data(account);
        if let Err(e) = lock(&self.store).drop_copy() {
            log::error!("[hub] deleting the copy of the database: {e:#}");
        }
        if last {
            // No account of the network holds the stickers any more: one
            // linked later starts without them.
            self.unfile_network(removed.account.protocol);
        }
        self.emit(Event::AccountRemoved { account: account.to_string() });
        Ok(())
    }

    /// Sends something without formatting.
    fn send(&self, account: &str, chat: &str, content: Content, reply_to: Option<String>) -> Result<Message> {
        self.send_formatted(account, chat, content, Vec::new(), reply_to)
    }

    /// Shows a pending outgoing message at once and sends it in the background.
    /// `entities`: the formatting of its text or caption.
    fn send_formatted(
        &self,
        account: &str,
        chat: &str,
        content: Content,
        entities: Vec<TextEntity>,
        reply_to: Option<String>,
    ) -> Result<Message> {
        let backend = self.backend(account)?;
        // Not every network can quote with a file, which then leaves without.
        let quotes = !matches!(content, Content::Media(_)) || self.features_of(account).reply_media;
        let sender = lock(&self.accounts)
            .iter()
            .find(|e| e.account.id == account)
            .map(|e| (e.account.label.clone(), e.account.display_name.clone().unwrap_or_default()))
            .unwrap_or_default();
        let pending = Message {
            account: account.to_string(),
            chat: chat.to_string(),
            id: format!("{LOCAL}{}-{}", now_ms(), self.next_local.fetch_add(1, Ordering::Relaxed)),
            sender: sender.0,
            sender_name: sender.1,
            outgoing: true,
            ts: now_ms(),
            content,
            entities,
            reply_to: reply_to.filter(|_| quotes),
            reactions: Vec::new(),
            status: Delivery::Pending,
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        };
        self.upsert_message(pending.clone(), false);
        self.leave(backend, pending.clone());
        Ok(pending)
    }

    /// Sends a message that is stored as pending, in the background.
    fn leave(&self, backend: BackendRef, mut message: Message) {
        let (account, chat) = (&message.account, &message.chat);
        let number = self.next_local.fetch_add(1, Ordering::Relaxed);
        lock(&self.sends).leaving.insert(which(&message), Leaving::default());
        let file = outgoing::file_of(&message).map(|media| (media, self.begin_upload(&message)));

        // Messages leave for a chat in the order they were accepted, also
        // when an earlier one takes longer, as an upload does.
        let line = (account.clone(), chat.clone());
        let (done, finished) = oneshot::channel::<()>();
        let ahead = lock(&self.sending).insert(line.clone(), (number, finished));

        let hub = self.arc();
        tokio::spawn(async move {
            // Over when the one ahead is through, or has had its time.
            let turn = async {
                if let Some((_, ahead)) = ahead {
                    let _ = ahead.await;
                }
            };
            tokio::pin!(turn);
            let (media, upload) = file.unzip();
            let waited = match &upload {
                Some(upload) => upload.unless_stopped(&mut turn).await.is_some(),
                None => {
                    (&mut turn).await;
                    true
                }
            };
            let mut done = Some(done);
            let mut result = None;
            if waited {
                let sending = hub.hand_over(backend, &mut message, media.zip(upload.as_ref()));
                tokio::pin!(sending);
                result = match tokio::time::timeout(SEND_TURN, &mut sending).await {
                    Ok(result) => result,
                    Err(_) => {
                        // One that hangs must not hold its chat up for ever.
                        done.take();
                        sending.await
                    }
                };
            }
            hub.sent(message, result, upload);
            if !waited {
                // Those behind it still come after the ones ahead of it.
                turn.await;
            }
            drop(done);
            let mut sending = lock(&hub.sending);
            if sending.get(&line).is_some_and(|(last, _)| *last == number) {
                sending.remove(&line);
            }
        });
    }

    /// Sends a message again that was not sent. As it is, it stays the same
    /// message under the same id, by which its backend knows it: if the network
    /// got it the first time after all, it does not get it twice. As a file, it
    /// is another message, and takes its place.
    fn resend(&self, account: &str, chat: &str, id: &str, as_file: bool) -> Result<Message> {
        let backend = self.backend(account)?;
        let stored = self.get_message(account, chat, id).ok_or_else(|| anyhow!(NO_MESSAGE))?;
        let file = match &stored.content {
            Content::Media(media) => Some(media),
            _ => None,
        };
        if !is_unsent(&stored) || (stored.status == Delivery::Pending && as_file) {
            bail!(NOT_FAILED);
        }
        // Asked for twice: it is on its way.
        if stored.status == Delivery::Pending {
            return Ok(stored);
        }
        if file.is_some_and(|media| !media.path.as_ref().is_some_and(|path| std::path::Path::new(path).is_file())) {
            bail!(FILE_GONE);
        }
        if let Some(media) = file.filter(|_| as_file) {
            let kind = if media.kind == MediaKind::Voice { MediaKind::Audio } else { MediaKind::File };
            let content = Content::Media(Media { kind, waveform: Vec::new(), round: false, gif: false, ..media.clone() });
            self.remove_message(account, chat, id);
            return self.send_formatted(account, chat, content, stored.entities, stored.reply_to);
        }
        let again = self.amend_message(account, chat, id, |m| {
            if m.status == Delivery::Failed {
                (m.status, m.error, m.send) = (Delivery::Pending, None, None);
            }
        });
        let Some(again) = again else { return self.get_message(account, chat, id).ok_or_else(|| anyhow!(NO_MESSAGE)) };
        self.refresh_preview(account, chat);
        self.leave(backend, again.clone());
        Ok(again)
    }

    /// Sends a copy of a message to another conversation. Its file is fetched
    /// when it is not here.
    async fn forward(&self, account: &str, chat: &str, id: &str, to_account: &str, to_chat: &str) -> Result<Message> {
        // Nothing is fetched for an account that cannot send it.
        self.backend(to_account)?;
        let stored = || self.get_message(account, chat, id).ok_or_else(|| anyhow!(NO_MESSAGE));
        let mut message = stored()?;
        if message.protected {
            bail!(PROTECTED);
        }
        let is_here = |message: &Message| match &message.content {
            Content::Media(Media { path: Some(path), .. }) => std::path::Path::new(path).is_file(),
            Content::Media(_) => false,
            _ => true,
        };
        match &message.content {
            Content::Text { .. } | Content::Media(Media { view_once: false, .. }) if !message.no_forward => {}
            _ => bail!(NOT_FORWARDABLE),
        }
        if !is_here(&message) {
            if let Err(e) = self.fetch(account, chat, id).await {
                log::warn!("[hub] the file of a message to forward did not come: {e:#}");
                bail!(NOT_FORWARDED);
            }
            message = stored()?;
            if !is_here(&message) {
                bail!(NOT_FORWARDED);
            }
        }
        if let Content::Media(media) = &mut message.content {
            media.state = MediaState::Remote;
        }
        if self.protocol_of(account) != self.protocol_of(to_account) {
            // These name somebody, or a picture, of the network they are from.
            message.entities.retain(|entity| !matches!(entity.kind.as_str(), "mention" | "emoji"));
        }
        self.send_formatted(to_account, to_chat, message.content, message.entities, None)
    }

    /// Takes a message off this device, or asks its network to delete it for
    /// everybody, which then says what became of it. One that waits for its
    /// turn does not leave any more. A recording of one's own goes with it, and
    /// so does what was made to send one that did not leave.
    async fn delete_message(&self, account: &str, chat: &str, id: &str, for_everyone: bool) -> Result<()> {
        let (stored, handed) = {
            // With the store at hand it does not get its final id meanwhile.
            let store = lock(&self.store);
            let stored = store.message(account, chat, id)?.ok_or_else(|| anyhow!(NO_MESSAGE))?;
            let handed = is_unsent(&stored) && !lock(&self.sends).take_back(&which(&stored));
            (stored, handed)
        };
        let only_here = match for_everyone {
            false => true,
            // Its network may have it already, unless it is a file that can
            // still be stopped.
            true if handed => self.cancel_upload(account, chat, id).await.unwrap_or(false),
            // Nobody else has one that did not leave.
            true => is_unsent(&stored),
        };
        if only_here {
            self.remove_message(account, chat, id);
        } else {
            if !self.features_of(account).delete {
                bail!(NO_DELETING);
            }
            // It has no id yet by which the network could delete it.
            if handed {
                bail!(BEING_SENT);
            }
            self.backend(account)?.delete_message(chat, id).await?;
        }
        if let Content::Media(Media { kind, path: Some(path), .. }) = stored.content
            && stored.outgoing
            && (kind == MediaKind::Voice || matches!(stored.status, Delivery::Pending | Delivery::Failed))
        {
            let of = (account.to_string(), chat.to_string(), id.to_string());
            self.delete_files(move |hub, roots| storage::drop_sent(&hub.store, roots, &path, (&of.0, &of.1, &of.2))).await?;
        }
        Ok(())
    }

    /// Asks the network to change the text of one's own message.
    async fn edit_message(&self, account: &str, chat: &str, id: &str, body: &str, entities: Option<&[TextEntity]>) -> Result<()> {
        if body.trim().is_empty() {
            bail!("empty message");
        }
        let stored = self.get_message(account, chat, id).ok_or_else(|| anyhow!(NO_MESSAGE))?;
        if !stored.outgoing || is_unsent(&stored) || !matches!(stored.content, Content::Text { .. }) {
            bail!(NOT_EDITABLE);
        }
        if !self.features_of(account).edit {
            bail!(NO_EDITING);
        }
        self.backend(account)?.edit_message(chat, id, body, entities).await
    }

    /// Gives a message to its network, with its file made fit for it, and
    /// returns the id it got there. Nothing: it was stopped before it had one.
    /// This is the only place where a message leaves.
    async fn hand_over(
        &self,
        backend: BackendRef,
        message: &mut Message,
        file: Option<(OutgoingMedia, &Uploading)>,
    ) -> Option<Result<String>> {
        let options = SendOptions { reply_to: message.reply_to.clone(), local_id: Some(message.id.clone()), ..Default::default() };
        let (chat, id) = (message.chat.clone(), which(message));
        let hub = self.arc();
        let give = move |item: Outgoing| async move {
            if !lock(&hub.sends).hand(&id) {
                bail!(CANCELLED);
            }
            backend.send(&chat, &item, &options).await
        };
        if let Some((mut media, upload)) = file {
            if let Err(e) = upload.unless_stopped(self.make_fit(message, &mut media)).await? {
                return Some(Err(e));
            }
            let size = match &message.content {
                Content::Media(media) => media.size,
                _ => None,
            };
            return upload.run(size, give(Outgoing::Media(media))).await;
        }
        let Content::Text { body } = &message.content else { return Some(Err(anyhow!("nothing to send"))) };
        let item = Outgoing::Text { body: body.clone(), entities: message.entities.clone() };
        // One that breaks is a failure, and holds nothing up.
        Some(tokio::spawn(give(item)).await.unwrap_or_else(|e| {
            log::error!("[hub] sending to {} broke off: {e}", message.account);
            Err(anyhow!(BROKE_OFF))
        }))
    }

    /// Has the sound of a message converted when its network needs that. The
    /// message, and what the backend gets, then say what it has become.
    async fn make_fit(&self, message: &mut Message, outgoing: &mut OutgoingMedia) -> Result<()> {
        let Content::Media(media) = &message.content else { return Ok(()) };
        if !matches!(media.kind, MediaKind::Voice | MediaKind::Audio) {
            return Ok(());
        }
        let network = self.network_of(&message.account, &message.chat);
        let dir = self.media_dir(&message.account).join(storage::OUTGOING);
        let (answer, made) = oneshot::channel();
        let (hub, mut media, id) = (self.arc(), media.clone(), message.id.clone());
        tokio::task::spawn_blocking(move || {
            let result = outgoing::make_fit(&mut media, &network, &dir, &id).map(|converted| (media, converted)).map_err(|e| {
                // It did not leave, and does not as long as the file is as it is.
                SendFailed { code: fail::BAD_MEDIA, detail: Some(e.to_string()), retry_at: None }
            });
            if matches!(result, Ok((_, true))) {
                hub.note_converter();
            }
            // The message was stopped meanwhile: nobody will send the new file.
            if let Err(Ok((Media { path: Some(path), .. }, true))) = answer.send(result) {
                let _ = storage::delete(std::path::Path::new(&path));
            }
        });
        let (media, _) = made.await.map_err(|_| anyhow!(BROKE_OFF))??;
        outgoing::follow(outgoing, &media);
        message.content = Content::Media(media);
        self.amend_message(&message.account, &message.chat, &message.id, |m| m.content = message.content.clone());
        Ok(())
    }

    /// Writes down what became of a message that was being sent: the id it
    /// got, why it got none, or that it was stopped.
    fn sent(&self, message: Message, result: Option<Result<String>>, upload: Option<Uploading>) {
        let key = which(&message);
        let taken_back = !lock(&self.sends).leaving.contains_key(&key);
        // The message went away meanwhile, and does not come back.
        if taken_back || upload.as_ref().is_some_and(Uploading::is_dropped) {
            lock(&self.sends).leaving.remove(&key);
            if let Some(upload) = upload {
                upload.end(UploadEnd::Stopped);
            }
            return;
        }
        let (account, chat) = (message.account.clone(), message.chat.clone());
        let stopped = result.is_none();
        let (why, send) = match result {
            Some(Ok(id)) => {
                if let Some(upload) = upload {
                    upload.end(UploadEnd::Done);
                }
                return self.upsert_one(&account, false, |store| self.arrived(store, message, id));
            }
            Some(Err(e)) => {
                log::warn!("[hub] sending to {account}/{chat} failed: {e:#}");
                (outgoing::reason(&e), outgoing::failure(&e))
            }
            None => (CANCELLED.to_string(), outgoing::failed_with(fail::OTHER)),
        };
        // Unless the network told of it all the same, or it was deleted.
        let failed = self.amend_message(&account, &chat, &message.id, |m| {
            let mut sends = lock(&self.sends);
            sends.leaving.remove(&key);
            sends.failed_now(key.clone());
            (m.status, m.error, m.send) = (Delivery::Failed, Some(why.clone()), Some(send));
        });
        match failed {
            Some(_) => self.refresh_preview(&account, &chat),
            None => drop(lock(&self.sends).leaving.remove(&key)),
        }
        if let Some(upload) = upload {
            upload.end(if stopped { UploadEnd::Stopped } else { UploadEnd::Failed(why) });
        }
    }

    /// What is to be stored of a message whose backend returned the id it got.
    /// Nothing, when that was done as the network told of it.
    fn arrived(&self, store: &Store, message: Message, id: String) -> Option<Message> {
        let settled = lock(&self.sends).leaving.remove(&which(&message)).and_then(|leaving| leaving.settled);
        let stored = |id: &str| store.message(&message.account, &message.chat, id).ok().flatten();
        let here = stored(&message.id).is_some();
        let known = stored(&id);
        match settled {
            _ if here => {
                let replaces = Some(message.id.clone());
                let sent = Message { id, status: Delivery::Sent, error: None, send: None, ..message };
                Some(Message { replaces, ..known.unwrap_or(sent) })
            }
            // It was taken for another one that says the same: that one is
            // there too.
            Some(Settled::ByContent(other)) if other != id && known.is_none() => {
                Some(Message { id, status: Delivery::Sent, error: None, send: None, ..message })
            }
            // Told of before, or deleted here meanwhile.
            _ => None,
        }
    }

    /// Stores messages that a network, or the hub, tells of. One that a message
    /// made here has become takes the place of that one in the same step.
    /// `Message::replaces` then says which it was, for the interfaces; a name in
    /// it that a backend gives is believed only when it is that of a message
    /// made here for that chat, which is on its way or failed. Every message
    /// that is not just changed goes through here.
    fn admit(&self, store: &mut Store, messages: &mut [Message]) -> Result<()> {
        let mut sends = lock(&self.sends);
        let (mut replaced, mut how): (Vec<Message>, Vec<Settled>) = Default::default();
        for message in messages.iter_mut() {
            let token = message.replaces.take();
            if let Some((ours, settled)) = Self::made_here(store, &sends, message, token.as_deref(), &replaced) {
                message.replaces = Some(ours.id.clone());
                // Its file is here, wherever it was sent from.
                if let (Content::Media(told), Content::Media(ours)) = (&mut message.content, &ours.content)
                    && told.path.is_none()
                    && told.kind == ours.kind
                {
                    told.path = ours.path.clone();
                }
                replaced.push(ours);
                how.push(settled);
            }
            keep_own_of_message(store, message);
        }
        store.settle(messages, &replaced)?;
        for (ours, settled) in replaced.iter().zip(how) {
            let key = which(ours);
            sends.failed.remove(&key);
            if let Some(leaving) = sends.leaving.get_mut(&key) {
                leaving.settled = Some(settled);
            }
        }
        Ok(())
    }

    /// The message made here that `told` is the final form of, and how that is
    /// known. `taken`: those that others are the final form of.
    fn made_here(store: &Store, sends: &Sends, told: &Message, token: Option<&str>, taken: &[Message]) -> Option<(Message, Settled)> {
        if !told.outgoing || told.id.starts_with(LOCAL) {
            return None;
        }
        let free = |m: &Message| is_unsent(m) && !taken.iter().any(|t| which(t) == which(m));
        if let Some(token) = token {
            let ours = store.message(&told.account, &told.chat, token).ok().flatten().filter(free);
            return ours.map(|ours| (ours, Settled::ByToken));
        }
        // There seldom is any, and then nothing else has to be looked at.
        let unsent = store.unsent(&told.account, &told.chat).ok().filter(|unsent| !unsent.is_empty())?;
        if store.message(&told.account, &told.chat, &told.id).ok()?.is_some() {
            return None;
        }
        let on_its_way = |m: &&Message| m.status == Delivery::Pending && sends.leaving.get(&which(m)).is_some_and(|l| l.handed);
        let failed = |m: &&Message| {
            m.status == Delivery::Failed && sends.failed.get(&which(m)).is_some_and(|at| at.elapsed() < FAILED_ECHO)
        };
        let sending = unsent.iter().filter(|m| free(m)).filter(on_its_way);
        let failed = unsent.iter().filter(|m| free(m)).filter(failed);
        let ours = sending.chain(failed).find(|m| told.ts >= m.ts - CLOCKS && says_the_same(m, told))?;
        log::info!("[hub] {}: the network told of a message without its token; it was recognised by what it says", told.account);
        Some((ours.clone(), Settled::ByContent(told.id.clone())))
    }

    /// Tells the interfaces of messages of one chat, and that those are gone
    /// whose place some of them took.
    fn tell_messages(&self, account: &str, chat: &str, messages: Vec<Message>, replaced: Vec<String>) {
        for message in &replaced {
            // Its end is known before the message has another id.
            self.upload_is_through(account, chat, message);
        }
        self.emit(Event::Messages { account: account.into(), chat: chat.into(), messages });
        for message in replaced {
            self.emit(Event::MessageRemoved { account: account.into(), chat: chat.into(), message });
        }
    }

    fn mark_read_locally(&self, account: &str, chat: &str) {
        let changed = {
            let store = lock(&self.store);
            match store.chat(account, chat) {
                Ok(Some(mut c)) if c.unread > 0 => {
                    c.unread = 0;
                    let _ = store.save_chat(&c);
                    Some(c)
                }
                _ => None,
            }
        };
        if let Some(chat) = changed {
            self.emit(Event::Chat { chat });
        }
        self.note(Note::Clear { account: account.to_string(), chat: chat.to_string() });
    }

    /// The connected backends of the given networks.
    fn backends(&self, networks: &[Protocol]) -> Vec<BackendRef> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && networks.contains(&e.account.protocol))
            .filter_map(|e| e.backend.clone())
            .collect()
    }

    /// The backends of a network's accounts that can take a copy from the
    /// sticker sync, and the accounts that cannot: those that have to be
    /// linked again or failed.
    fn copy_targets(&self, network: Protocol) -> (Vec<BackendRef>, Vec<String>) {
        let mut able = Vec::new();
        let mut unable = Vec::new();
        for e in lock(&self.accounts).iter().filter(|e| !e.provisional && e.account.protocol == network) {
            let down = matches!(e.account.state, AccountState::NeedsLogin | AccountState::Error { .. });
            match &e.backend {
                Some(backend) if !down => able.push(backend.clone()),
                _ => unable.push(e.account.id.clone()),
            }
        }
        (able, unable)
    }

    fn is_online(&self, account: &str) -> bool {
        lock(&self.accounts).iter().any(|e| e.account.id == account && e.account.state == AccountState::Online)
    }

    fn protocol_of(&self, account: &str) -> Option<Protocol> {
        lock(&self.accounts).iter().find(|e| e.account.id == account).map(|e| e.account.protocol)
    }

    /// What an account's network can do, as it was last told.
    pub(crate) fn features_of(&self, account: &str) -> Features {
        lock(&self.accounts).iter().find(|e| e.account.id == account).map(|e| e.account.features).unwrap_or_default()
    }

    /// The network that what is written in a chat ends up in, which behind a
    /// bridge is not the account's own.
    fn network_of(&self, account: &str, chat: &str) -> String {
        let protocol = self.protocol_of(account).unwrap_or(Protocol::Matrix);
        effective_network(protocol, &self.get_chat(account, chat).unwrap_or_default())
    }

    /// Runs file and picture work off the async threads.
    pub(crate) async fn blocking<T: Send + 'static>(&self, work: impl FnOnce(&Hub) -> Result<T> + Send + 'static) -> Result<T> {
        let hub = self.arc();
        tokio::task::spawn_blocking(move || work(&hub)).await?
    }

    /// The local file of a received sticker or picture, downloading it first
    /// when it is not here yet.
    async fn sticker_source(&self, account: &str, chat: &str, message: &str) -> Result<PathBuf> {
        let file = || {
            let stored = self.get_message(account, chat, message).ok_or_else(|| anyhow!(NO_MESSAGE))?;
            match stored.content {
                Content::Media(media) if matches!(media.kind, MediaKind::Sticker | MediaKind::Image) => {
                    Ok(media.path.map(PathBuf::from).filter(|path| path.is_file()))
                }
                _ => bail!("that message is not a sticker"),
            }
        };
        if let Some(path) = file()? {
            return Ok(path);
        }
        self.fetch(account, chat, message).await?;
        file()?.ok_or_else(|| anyhow!("the sticker could not be downloaded"))
    }

    /// Marks a voice message or an audio file as listened to, and tells its
    /// network when the user lets it.
    async fn mark_played(&self, account: &str, chat: &str, message: &str) -> Result<()> {
        let stored = self.get_message(account, chat, message).ok_or_else(|| anyhow!(NO_MESSAGE))?;
        let Content::Media(media) = &stored.content else { return Ok(()) };
        // On one's own it says that the others have listened.
        if stored.outgoing || !matches!(media.kind, MediaKind::Voice | MediaKind::Audio) {
            return Ok(());
        }
        let news = self.amend_message(account, chat, message, |m| m.played = true).is_some();
        if let Some(path) = &media.path {
            storage::touch(&Roots::of_this_user(), std::path::Path::new(path));
        }
        if news
            && self.settings().privacy.played
            && let Ok(backend) = self.backend(account)
            && let Err(e) = backend.mark_played(chat, message).await
        {
            log::warn!("[hub] telling {account} that a message was listened to: {e:#}");
        }
        Ok(())
    }

    /// Deletes files and tells the interfaces, which then look at those of the
    /// messages they show.
    async fn delete_files(&self, work: impl FnOnce(&Hub, &Roots) -> Result<Removed> + Send + 'static) -> Result<Removed> {
        self.blocking(move |hub| {
            let _turn = lock(&hub.cleaning);
            let removed = work(hub, &Roots::of_this_user())?;
            if removed.files > 0 {
                hub.emit(Event::MediaRemoved { freed: removed.freed, files: removed.files });
            }
            Ok(removed)
        })
        .await
    }

    /// Deletes what the settings want deleted by itself.
    async fn clean(&self) {
        match self.delete_files(|hub, roots| storage::pass(&hub.store, roots, &hub.settings().storage)).await {
            Ok(Removed { files: 0, .. }) => {}
            Ok(Removed { files, freed }) => log::info!("[storage] cleaning deleted {files} files, {freed} bytes"),
            Err(e) => log::error!("[storage] cleaning: {e:#}"),
        }
    }

    async fn clean_from_time_to_time(self: Arc<Self>, at_start: bool) {
        if at_start {
            tokio::time::sleep(FIRST_CLEANING).await;
            self.clean().await;
        }
        loop {
            tokio::time::sleep(CLEANING).await;
            self.clean().await;
        }
    }

    /// The answer about the files of this device, after `freed` bytes went.
    async fn storage_reply(&self, freed: u64) -> Result<Reply> {
        let usage = self.blocking(|hub| storage::usage(&hub.store, &Roots::of_this_user())).await?;
        Ok(Reply::Storage { usage, freed })
    }

    /// Tells the accounts of the given networks, which may keep favourites
    /// on their servers, about a change made here, in the background.
    fn sync_favorite(&self, sticker: &Sticker, favorite: bool, networks: &[Protocol]) {
        let file = PathBuf::from(&sticker.path);
        for backend in self.backends(networks) {
            let file = file.clone();
            tokio::spawn(async move {
                if let Err(e) = backend.sticker_favorite(&file, favorite).await {
                    log::warn!("[hub] syncing a favourite sticker: {e:#}");
                }
            });
        }
    }

    pub async fn handle(&self, request: Request) -> Reply {
        match self.dispatch(request).await {
            Ok(reply) => reply,
            Err(e) => Reply::Error { message: format!("{e:#}") },
        }
    }

    async fn dispatch(&self, request: Request) -> Result<Reply> {
        Ok(match request {
            Request::Hello { .. } => {
                let features = features_but(std::env::var("CONFLUENCE_HIDE_FEATURES").ok().as_deref());
                Reply::Hello { version: PROTOCOL_VERSION, daemon: env!("CARGO_PKG_VERSION").into(), features }
            }
            Request::GetSettings => {
                tokio::join!(self.network.metered(), self.look_for_converter());
                let status = self.tell(None);
                Reply::Settings { settings: self.settings(), status }
            }
            Request::SetSettings { changes } => {
                let reply = self
                    .blocking(move |hub| {
                        hub.change_settings(|current| {
                            settings::merged(current, &changes).map_err(|e| {
                                log::warn!("[hub] a change of the settings was refused: {e:#}");
                                anyhow!("This is not a valid setting")
                            })
                        })
                    })
                    .await?;
                self.look_at_network();
                reply
            }
            Request::NetworkHint { metered } => {
                self.network.hint(metered);
                self.tell(None);
                self.look_at_network();
                Reply::Ok
            }
            Request::ListAccounts => Reply::Accounts {
                accounts: lock(&self.accounts).iter().filter(|e| !e.provisional).map(|e| e.account.clone()).collect(),
            },
            Request::RemoveAccount { account } => {
                self.remove_account(&account).await?;
                Reply::Ok
            }
            Request::Login { start } => Reply::Flow { flow: self.begin_login(start) },
            Request::LoginInput { flow, text } => {
                let input = lock(&self.flows).get(&flow).map(|f| f.input.clone());
                input.ok_or_else(|| anyhow!("no such login"))?.try_send(text)?;
                Reply::Ok
            }
            Request::LoginCancel { flow } => {
                self.cancel_login(flow);
                Reply::Ok
            }
            Request::Verify { account, recovery_key } => {
                self.backend(&account)?.verify(&recovery_key).await?;
                Reply::Ok
            }
            Request::ListChats { account } => {
                let mut chats = lock(&self.store).chats(account.as_deref())?;
                chats.retain(|c| !self.is_provisional(&c.account));
                Reply::Chats { chats, next: None }
            }
            Request::GetMessages { account, chat, before, limit } => {
                let (messages, more) = lock(&self.store).messages(&account, &chat, before, limit.clamp(1, 500))?;
                self.fetch_by_itself(&messages, true);
                Reply::Messages { messages, more }
            }
            Request::LoadOlder { account, chat } => {
                let backend = self.backend(&account)?;
                let _asking = self.asking_older(&account, &chat);
                let more = backend.load_older(&chat, 50).await?;
                Reply::Messages { messages: Vec::new(), more }
            }
            Request::SendText { account, chat, body, reply_to } => {
                if body.trim().is_empty() {
                    bail!("empty message");
                }
                Reply::Sent { message: self.send(&account, &chat, Content::Text { body }, reply_to)? }
            }
            Request::SendMedia { account, chat, media } => {
                let meta = std::fs::metadata(&media.path).map_err(|e| anyhow!("{}: {e}", media.path))?;
                let content = Content::Media(Media {
                    kind: media.kind,
                    mime: media.mime.clone().unwrap_or_default(),
                    file_name: PathBuf::from(&media.path).file_name().map(|n| n.to_string_lossy().into_owned()),
                    size: Some(meta.len()),
                    caption: media.caption,
                    duration_ms: media.duration_ms,
                    waveform: media.waveform,
                    path: Some(media.path),
                    quality: media.quality,
                    gif: media.gif,
                    round: media.round,
                    view_once: media.view_once,
                    spoiler: media.spoiler,
                    motion_path: media.motion_path,
                    ..Default::default()
                });
                Reply::Sent { message: self.send_formatted(&account, &chat, content, media.entities, media.reply_to)? }
            }
            Request::Resend { account, chat, message, as_file } => {
                Reply::Sent { message: self.resend(&account, &chat, &message, as_file)? }
            }
            Request::RetrySend { account, chat, message } => {
                Reply::Sent { message: self.resend(&account, &chat, &message, false)? }
            }
            Request::EditMessage { account, chat, message, body, entities } => {
                self.edit_message(&account, &chat, &message, &body, entities.as_deref()).await?;
                Reply::Ok
            }
            Request::DeleteMessage { account, chat, message, for_everyone } => {
                self.delete_message(&account, &chat, &message, for_everyone).await?;
                Reply::Ok
            }
            Request::Forward { account, chat, message, to_account, to_chat } => {
                Reply::Sent { message: self.forward(&account, &chat, &message, &to_account, &to_chat).await? }
            }
            Request::SearchMessages { account, chat, query, before, before_id, limit } => {
                let (query, before) = (query.trim().to_string(), page_from(before, before_id));
                let limit = limit.clamp(1, LONGEST_PAGE) as usize;
                if query.is_empty() {
                    return Ok(Reply::Messages { messages: Vec::new(), more: false });
                }
                // It may have to look through all there is.
                let (messages, more) =
                    self.blocking(move |hub| lock(&hub.store).search(&account, chat.as_deref(), &query, &before, limit)).await?;
                Reply::Messages { messages, more }
            }
            Request::ListMedia { account, chat, kinds, before, before_id, limit } => {
                let (before, limit) = (page_from(before, before_id), limit.clamp(1, LONGEST_PAGE) as usize);
                let (messages, more) =
                    self.blocking(move |hub| lock(&hub.store).list_media(&account, &chat, &kinds, &before, limit)).await?;
                Reply::Messages { messages, more }
            }
            Request::React { account, chat, message, emoji } => {
                self.backend(&account)?.react(&chat, &message, &emoji).await?;
                Reply::Ok
            }
            Request::MarkRead { account, chat } => {
                self.mark_read_locally(&account, &chat);
                let backend = self.backend(&account)?;
                if self.settings().privacy.read_receipts {
                    backend.mark_read(&chat).await?;
                } else {
                    backend.mark_read_quietly(&chat).await?;
                }
                Reply::Ok
            }
            Request::Typing { account, chat, active, voice } => {
                if self.settings().privacy.typing {
                    let backend = self.backend(&account)?;
                    if voice {
                        backend.set_recording(&chat, active).await?;
                    } else {
                        backend.set_typing(&chat, active).await?;
                    }
                }
                Reply::Ok
            }
            Request::FetchMedia { account, chat, message, part: MediaPart::Main } => {
                self.fetch(&account, &chat, &message).await?;
                Reply::Ok
            }
            Request::ListTransfers => self.transfers_reply(),
            Request::CancelTransfer { account, chat, message } => {
                if !self.cancel_upload(&account, &chat, &message).await? {
                    self.cancel_transfer(&account, &chat, &message).await;
                }
                Reply::Ok
            }
            Request::MarkPlayed { account, chat, message } => {
                self.mark_played(&account, &chat, &message).await?;
                Reply::Ok
            }
            Request::StorageUsage => self.storage_reply(0).await?,
            Request::ClearStorage { classes, older_than_days, account } => {
                let order = Order { classes, older_than_days, account };
                let removed = self
                    .delete_files(move |hub, roots| storage::clear(&hub.store, roots, &order, |account| hub.is_downloading(account)))
                    .await?;
                self.storage_reply(removed.freed).await?
            }
            Request::DropMedia { account, chat, message } => {
                // One that is on its way would bring the file back.
                self.cancel_transfer(&account, &chat, &message).await;
                let of = (account.clone(), chat.clone(), message.clone());
                self.delete_files(move |hub, roots| storage::drop_media(&hub.store, roots, &of.0, &of.1, &of.2)).await?;
                self.amend_message(&account, &chat, &message, |m| {
                    if let Content::Media(media) = &mut m.content {
                        (media.path, media.state) = (None, MediaState::Declined);
                    }
                });
                Reply::Ok
            }
            Request::SetChatKeepMedia { account, chat, keep } => {
                let changed = {
                    let store = lock(&self.store);
                    let mut stored = store.chat(&account, &chat)?.ok_or_else(|| anyhow!("no such chat"))?;
                    stored.keep_media = keep;
                    store.save_chat(&stored)?;
                    stored
                };
                self.emit(Event::Chat { chat: changed });
                Reply::Ok
            }
            Request::Focus { chat } => {
                self.set_focus(chat);
                Reply::Ok
            }
            Request::Call { account, action } => match self.backend(&account)?.call(action).await? {
                Some(call) => Reply::Call { call },
                None => Reply::Ok,
            },
            Request::ListCalls => Reply::Calls { calls: lock(&self.calls).values().cloned().collect() },
            Request::ListStickers => Reply::Stickers { stickers: lock(&self.store).stickers()? },
            Request::SaveSticker { account, chat, message, network } => {
                let file = self.sticker_source(&account, &chat, &message).await?;
                let network = network.or_else(|| self.protocol_of(&account)).ok_or_else(|| anyhow!("no such account"))?;
                let info = StickerInfo { favorite: true, ..StickerInfo::default() };
                let (sticker, _) = self
                    .blocking(move |hub| stickers::sync(&hub.store, &file, &info, network, true))
                    .await?
                    .ok_or_else(|| anyhow!("the sticker could not be saved"))?;
                self.emit(Event::Stickers);
                self.sync_favorite(&sticker, true, &[network]);
                // The other networks may lack it now.
                self.sync_kick.notify_one();
                Reply::Ok
            }
            Request::ImportStickers { path } => {
                let count = self.blocking(move |hub| stickers::import(&hub.store, &PathBuf::from(path))).await?;
                if count > 0 {
                    self.emit(Event::Stickers);
                    self.sync_kick.notify_one();
                }
                Reply::Imported { count }
            }
            Request::FileSticker { sticker, network, favorite } => {
                let known = lock(&self.store).sticker(&sticker)?.ok_or_else(|| anyhow!("no such sticker"))?;
                if favorite {
                    self.update_sticker(&sticker, |s| {
                        s.excluded.retain(|n| *n != network);
                        if !s.networks.contains(&network) {
                            s.networks.push(network);
                        }
                        s.favorite = true;
                    });
                    self.sync_favorite(&known, true, &[network]);
                } else {
                    // Kept there as the sticker sync would, in the background.
                    self.update_sticker(&sticker, |s| s.excluded.retain(|n| *n != network));
                    let hub = self.arc();
                    tokio::spawn(async move {
                        if hub.mirror(&known, network, true).await {
                            hub.update_sticker(&known.id, |s| {
                                if !s.networks.contains(&network) {
                                    s.networks.push(network);
                                }
                                if !s.mirrored.contains(&network) {
                                    s.mirrored.push(network);
                                }
                            });
                        }
                    });
                }
                Reply::Ok
            }
            Request::ExportStickers { stickers: wanted, path } => {
                let count = self
                    .blocking(move |hub| {
                        let all = lock(&hub.store).stickers()?;
                        let chosen: Vec<Sticker> = all.into_iter().filter(|s| wanted.contains(&s.id)).collect();
                        stickers::export(&chosen, &PathBuf::from(path))
                    })
                    .await?;
                Reply::Imported { count }
            }
            Request::UnfileSticker { sticker, network } => {
                let known = lock(&self.store).sticker(&sticker)?.ok_or_else(|| anyhow!("no such sticker"))?;
                self.update_sticker(&sticker, |s| {
                    s.networks.retain(|n| *n != network);
                    s.mirrored.retain(|n| *n != network);
                    if !s.excluded.contains(&network) {
                        s.excluded.push(network);
                    }
                });
                let hub = self.arc();
                tokio::spawn(async move {
                    // Where favourites are kept apart from the copies of the
                    // sticker sync, the sticker may be held as either.
                    hub.release(&known, network, true, !stickers::mirror_is_favorite(network)).await;
                });
                Reply::Ok
            }
            Request::TelegramApi => {
                #[cfg(feature = "telegram")]
                let value = confluence_telegram::has_api_credentials();
                #[cfg(not(feature = "telegram"))]
                let value = false;
                Reply::Flag { value }
            }
            Request::StickerSyncStatus => Reply::StickerSync { status: self.sync_status() },
            Request::SetStickerSync { enabled } => {
                self.save_sticker_sync(enabled).await?;
                if enabled {
                    // A new start gives refused copies another chance.
                    lock(&self.sync_failed).clear();
                    lock(&self.sync_paused).clear();
                    self.sync_kick.notify_one();
                }
                let status = self.sync_status();
                self.emit(Event::StickerSync { status: status.clone() });
                Reply::StickerSync { status }
            }
            Request::UndoStickerSync => {
                self.save_sticker_sync(false).await?;
                // The worker that copies also removes: after the copy it may
                // be making, never next to it.
                self.sync_undo.store(true, Ordering::Relaxed);
                self.sync_kick.notify_one();
                Reply::StickerSync { status: self.sync_status() }
            }
            Request::SetStickerFavorite { sticker, favorite } => {
                let changed = {
                    let store = lock(&self.store);
                    let mut s = store.sticker(&sticker)?.ok_or_else(|| anyhow!("no such sticker"))?;
                    if s.favorite == favorite {
                        None
                    } else {
                        s.favorite = favorite;
                        store.save_sticker(&s)?;
                        Some(s)
                    }
                };
                if let Some(s) = changed {
                    self.emit(Event::Stickers);
                    // Where the copy of the sticker sync is an entry among
                    // the account's favourites, taking the favourite back
                    // would take the copy away.
                    let copy = |n: &Protocol| s.mirrored.contains(n) && stickers::mirror_is_favorite(*n);
                    let told: Vec<Protocol> = s.networks.iter().copied().filter(|n| favorite || !copy(n)).collect();
                    self.sync_favorite(&s, favorite, &told);
                }
                Reply::Ok
            }
            Request::RemoveSticker { sticker } => {
                let known = lock(&self.store).sticker(&sticker)?.ok_or_else(|| anyhow!("no such sticker"))?;
                // What each network holds of it: the copy of the sticker
                // sync, the favourite, or one entry that is both.
                let held: Vec<(Protocol, bool, bool)> = known
                    .networks
                    .iter()
                    .map(|n| {
                        let copy = known.mirrored.contains(n);
                        (*n, copy, known.favorite && !(copy && stickers::mirror_is_favorite(*n)))
                    })
                    .filter(|(n, copy, favorite)| (*copy || *favorite) && !self.backends(&[*n]).is_empty())
                    .collect();
                if held.is_empty() {
                    stickers::remove(&self.store, &sticker)?;
                } else {
                    // The accounts need the file to name the sticker, so it
                    // stays until they were told. That can take a while, and
                    // the user may be removing many: it is not waited for.
                    stickers::forget(&self.store, &sticker)?;
                    let hub = self.arc();
                    tokio::spawn(async move {
                        let _turn = hub.sticker_drops.lock().await;
                        let mut pause = false;
                        for (network, copy, favorite) in held {
                            // Added again meanwhile: it is wanted after all.
                            if !matches!(lock(&hub.store).sticker(&known.id), Ok(None)) {
                                break;
                            }
                            hub.release(&known, network, copy, favorite).await;
                            pause |= network != Protocol::Demo;
                        }
                        stickers::remove_file(&hub.store, &known);
                        if pause {
                            tokio::time::sleep(COPY_PAUSE).await;
                        }
                    });
                }
                self.emit(Event::Stickers);
                Reply::Ok
            }
            Request::SendSticker { account, chat, sticker, reply_to } => {
                let s = {
                    let store = lock(&self.store);
                    let mut s = store.sticker(&sticker)?.ok_or_else(|| anyhow!("no such sticker"))?;
                    s.last_used = now_ms();
                    store.save_sticker(&s)?;
                    s
                };
                let size = std::fs::metadata(&s.path).map_err(|e| anyhow!("{}: {e}", s.path))?.len();
                let content = Content::Media(Media {
                    kind: MediaKind::Sticker,
                    mime: "image/webp".into(),
                    size: Some(size),
                    width: Some(512),
                    height: Some(512),
                    path: Some(s.path),
                    ..Default::default()
                });
                let message = self.send(&account, &chat, content, reply_to)?;
                self.emit(Event::Stickers);
                Reply::Sent { message }
            }
            Request::Quit => {
                self.shutdown.notify_waiters();
                Reply::Ok
            }
            _ => Reply::Error { message: "Not supported by this service".into() },
        })
    }

    /// Loads the chat a message belongs to, creating a bare one for messages
    /// that arrive before their chat was reported.
    fn chat_for(store: &Store, m: &Message) -> Chat {
        match store.chat(&m.account, &m.chat) {
            Ok(Some(c)) => c,
            _ => Chat {
                account: m.account.clone(),
                id: m.chat.clone(),
                name: if m.outgoing || m.sender_name.is_empty() { m.chat.clone() } else { m.sender_name.clone() },
                ..Chat::default()
            },
        }
    }

    /// Makes the chat's list line follow its newest stored message.
    fn refresh_preview(&self, account: &str, chat: &str) {
        let updated = Self::follow_newest(&lock(&self.store), account, chat);
        if let Some(chat) = updated
            && !self.is_provisional(account)
        {
            self.emit(Event::Chat { chat });
        }
    }

    /// The same in the store alone. Returns the chat when that changed it.
    fn follow_newest(store: &Store, account: &str, chat: &str) -> Option<Chat> {
        let before = store.chat(account, chat).ok().flatten()?;
        let mut c = before.clone();
        match store.newest_message(account, chat) {
            Ok(Some(m)) => set_last(&mut c, &m),
            _ => (c.preview, c.last_outgoing, c.last_status) = (String::new(), false, Delivery::Sent),
        }
        if c == before {
            return None;
        }
        let _ = store.save_chat(&c);
        Some(c)
    }

    /// Stores the message that `make` gives, if any, with the store as it finds
    /// it, and tells everybody.
    fn upsert_one(&self, account: &str, notify: bool, make: impl FnOnce(&Store) -> Option<Message>) {
        let hidden = self.is_provisional(account);
        let (message, chat) = {
            let mut store = lock(&self.store);
            let Some(message) = make(&store) else { return };
            let mut stored = [message];
            if let Err(e) = self.admit(&mut store, &mut stored) {
                log::error!("[hub] saving message: {e:#}");
                return;
            }
            let [message] = stored;
            let mut chat = Self::chat_for(&store, &message);
            let known = store.chat(&message.account, &message.chat).ok().flatten().is_some();
            // The one it took the place of may have been the last, and later.
            let newest = message.ts >= chat.last_ts || message.replaces.is_some();
            if newest {
                // Several messages may share the newest time, and this may be
                // a change to an earlier one of them: the store knows the last.
                let last = store.newest_message(&message.account, &message.chat).ok().flatten();
                set_last(&mut chat, last.as_ref().unwrap_or(&message));
            }
            if newest || !known {
                let _ = store.save_chat(&chat);
            }
            // Told with the store at hand: whoever changes this message next
            // tells of it after this.
            if !hidden {
                if newest || !known {
                    self.emit(Event::Chat { chat: chat.clone() });
                }
                let replaced = message.replaces.iter().cloned().collect();
                self.tell_messages(&message.account, &message.chat, vec![message.clone()], replaced);
            }
            (message, chat)
        };
        if hidden {
            return;
        }
        if notify {
            self.notify_of(&message, &chat);
        }
        self.fetch_by_itself(&[message], false);
    }

    /// Raises a notification of a new message, unless it is on screen or not
    /// wanted.
    fn notify_of(&self, message: &Message, chat: &Chat) {
        let (allowed, preview) = {
            let settings = lock(&self.settings);
            (settings.notifications.enabled, settings.notifications.preview)
        };
        let on_screen =
            || lock(&self.focus).as_ref().is_some_and(|(a, c)| *a == message.account && *c == message.chat);
        if !allowed || message.outgoing || chat.muted || on_screen() {
            return;
        }
        let body = match chat.kind {
            _ if !preview => String::new(),
            ChatKind::Direct => message.content.preview(),
            _ => format!("{}: {}", message.sender_name, message.content.preview()),
        };
        self.note(Note::Message {
            account: message.account.clone(),
            chat: message.chat.clone(),
            title: chat.name.clone(),
            body,
            icon: chat.avatar.clone(),
        });
    }
}

/// Where a page begins that is asked for in these words.
fn page_from(before: Option<Timestamp>, id: Option<String>) -> Before {
    before.map_or_else(Before::default, |ts| Before { ts, id })
}

async fn login(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    match start.protocol() {
        #[cfg(feature = "matrix")]
        Protocol::Matrix => confluence_matrix::login(ctx, start).await,
        #[cfg(feature = "whatsapp")]
        Protocol::Whatsapp => confluence_whatsapp::login(ctx, start).await,
        #[cfg(feature = "telegram")]
        Protocol::Telegram => confluence_telegram::login(ctx, start).await,
        Protocol::Demo => demo::login(ctx).await,
        #[allow(unreachable_patterns)]
        other => bail!("this build has no {} support", other.as_str()),
    }
}

async fn restore(host: HostRef, protocol: Protocol, account: &str) -> Result<BackendRef> {
    match protocol {
        #[cfg(feature = "matrix")]
        Protocol::Matrix => confluence_matrix::restore(host, account).await,
        #[cfg(feature = "whatsapp")]
        Protocol::Whatsapp => confluence_whatsapp::restore(host, account).await,
        #[cfg(feature = "telegram")]
        Protocol::Telegram => confluence_telegram::restore(host, account).await,
        Protocol::Demo => demo::restore(host, account).await,
        #[allow(unreachable_patterns)]
        other => bail!("this build has no {} support", other.as_str()),
    }
}

impl Host for Hub {
    fn account_state(&self, account: &str, state: AccountState) {
        let online = state == AccountState::Online;
        let was_online = self.is_online(account);
        self.update_able(account, |a| a.state = state);
        if online != was_online {
            self.account_moved(account, online);
        }
        if online {
            // A network just became reachable for the sticker sync.
            self.sync_kick.notify_one();
        }
    }

    fn account_profile(&self, account: &str, label: &str, display_name: Option<&str>) {
        self.update_account(
            account,
            |a| {
                a.label = label.to_string();
                a.display_name = display_name.map(str::to_string);
            },
            true,
        );
    }

    fn account_needs_verification(&self, account: &str, needed: bool) {
        self.update_account(account, |a| a.needs_verification = needed, false);
    }

    fn account_bridges(&self, account: &str, bridges: Vec<BridgeState>) {
        self.update_able(account, |a| a.bridges = bridges);
    }

    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    fn upsert_chat(&self, mut chat: Chat) {
        let (changed, read) = {
            let store = lock(&self.store);
            let old = store.chat(&chat.account, &chat.id).ok().flatten();
            if let Some(old) = &old {
                keep_own_of_chat(&mut chat, old);
                if chat.last_ts < old.last_ts {
                    chat.last_ts = old.last_ts;
                    chat.preview = old.preview.clone();
                } else if chat.preview.is_empty() {
                    chat.preview = old.preview.clone();
                }
            }
            if old.as_ref() == Some(&chat) {
                return;
            }
            if let Err(e) = store.save_chat(&chat) {
                log::error!("[hub] saving chat: {e:#}");
                return;
            }
            (chat.clone(), chat.unread == 0 && old.is_some_and(|o| o.unread > 0))
        };
        if read {
            // Read on another device: the notification is stale.
            self.note(Note::Clear { account: changed.account.clone(), chat: changed.id.clone() });
        }
        if !self.is_provisional(&changed.account) {
            self.emit(Event::Chat { chat: changed });
        }
    }

    fn get_chat(&self, account: &str, chat: &str) -> Option<Chat> {
        lock(&self.store).chat(account, chat).ok().flatten()
    }

    fn remove_chat(&self, account: &str, chat: &str) {
        self.drop_transfers_of_chat(account, chat);
        if let Err(e) = lock(&self.store).delete_chat(account, chat) {
            log::error!("[hub] deleting chat: {e:#}");
        }
        self.note(Note::Clear { account: account.to_string(), chat: chat.to_string() });
        self.emit(Event::ChatRemoved { account: account.to_string(), chat: chat.to_string() });
    }

    fn upsert_message(&self, message: Message, notify: bool) {
        let account = message.account.clone();
        self.upsert_one(&account, notify, |_| Some(message));
    }

    fn upsert_messages(&self, mut messages: Vec<Message>) {
        if messages.is_empty() {
            return;
        }
        let accounts: HashSet<&String> = messages.iter().map(|m| &m.account).collect();
        let hidden: HashSet<String> = accounts.into_iter().filter(|account| self.is_provisional(account)).cloned().collect();
        let mut shown = Vec::new();
        {
            let mut store = lock(&self.store);
            if let Err(e) = self.admit(&mut store, &mut messages) {
                log::error!("[hub] saving history: {e:#}");
                return;
            }
            let mut by_chat: HashMap<(String, String), Vec<Message>> = HashMap::new();
            for m in messages {
                by_chat.entry((m.account.clone(), m.chat.clone())).or_default().push(m);
            }
            for ((account, chat), mut batch) in by_chat {
                if store.chat(&account, &chat).ok().flatten().is_none() {
                    let _ = store.save_chat(&Self::chat_for(&store, &batch[0]));
                }
                let changed = Self::follow_newest(&store, &account, &chat);
                if hidden.contains(&account) {
                    continue;
                }
                if let Some(chat) = changed {
                    self.emit(Event::Chat { chat });
                }
                let replaced = batch.iter().filter_map(|m| m.replaces.clone()).collect();
                batch.sort_by_key(|m| (m.ts, m.order));
                let mut skip = batch.len().saturating_sub(EVENT_BATCH);
                // Clients page the rest by the time of the oldest message they
                // have: messages of one time go together.
                while skip > 0 && batch[skip - 1].ts == batch[skip].ts {
                    skip -= 1;
                }
                let messages = batch.split_off(skip);
                let on_screen = lock(&self.focus).as_ref().is_some_and(|(a, c)| *a == account && *c == chat);
                if on_screen || self.older_is_asked_for(&account, &chat) {
                    shown.push(messages.clone());
                }
                self.tell_messages(&account, &chat, messages, replaced);
            }
        }
        for messages in shown {
            self.fetch_by_itself(&messages, true);
        }
    }

    fn get_message(&self, account: &str, chat: &str, id: &str) -> Option<Message> {
        lock(&self.store).message(account, chat, id).ok().flatten()
    }

    fn remove_message(&self, account: &str, chat: &str, id: &str) {
        self.drop_transfer(account, chat, id);
        if let Err(e) = lock(&self.store).delete_message(account, chat, id) {
            log::error!("[hub] deleting message: {e:#}");
        }
        self.emit(Event::MessageRemoved { account: account.to_string(), chat: chat.to_string(), message: id.to_string() });
        self.refresh_preview(account, chat);
    }

    fn transfer_progress(&self, account: &str, chat: &str, message: &str, done: u64, total: Option<u64>) {
        self.note_progress(account, chat, message, done, total);
    }

    fn transfer_is_manual(&self, account: &str, chat: &str, message: &str) -> bool {
        self.asked_by_user(account, chat, message)
    }

    fn typing(&self, account: &str, chat: &str, users: Vec<String>) {
        self.emit(Event::Typing { account: account.to_string(), chat: chat.to_string(), users });
    }

    fn recording(&self, account: &str, chat: &str, users: Vec<String>) {
        self.emit(Event::Recording { account: account.to_string(), chat: chat.to_string(), users });
    }

    fn call(&self, call: CallInfo) {
        let ended = matches!(call.state, CallState::Ended { .. });
        let is_new = {
            let mut calls = lock(&self.calls);
            if ended {
                calls.remove(&call.id);
                false
            } else {
                calls.insert(call.id.clone(), call.clone()).is_none()
            }
        };
        if ended || call.state != CallState::Ringing {
            self.note(Note::ClearCall { call: call.id.clone() });
        } else if is_new {
            self.note(Note::IncomingCall { call: Box::new(call.clone()) });
        }
        self.emit(Event::Call { call });
    }

    fn login_step(&self, flow: u64, step: LoginStep) {
        self.emit(Event::Login { flow, step });
    }

    fn sync_sticker(&self, account: &str, file: &std::path::Path, info: StickerInfo) {
        let Some(network) = self.protocol_of(account) else { return };
        match stickers::sync(&self.store, file, &info, network, false) {
            // A sync that changes nothing must not make clients reload.
            Ok(Some((_, true))) => {
                self.emit(Event::Stickers);
                self.sync_kick.notify_one();
            }
            Ok(_) => {}
            Err(e) => log::warn!("[hub] adding sticker {}: {e:#}", file.display()),
        }
    }

    fn add_sticker(&self, file: &std::path::Path, favorite: bool, used_ts: Timestamp) {
        match stickers::add_file(&self.store, file, favorite, used_ts, None) {
            // A sync that changes nothing must not make clients reload.
            Ok((_, true)) => self.emit(Event::Stickers),
            Ok(_) => {}
            Err(e) => log::warn!("[hub] adding sticker {}: {e:#}", file.display()),
        }
    }

    fn add_pack_sticker(&self, file: &std::path::Path, pack: &str) {
        match stickers::add_file(&self.store, file, false, 0, Some(pack)) {
            Ok((_, true)) => self.emit(Event::Stickers),
            Ok(_) => {}
            Err(e) => log::warn!("[hub] adding sticker {}: {e:#}", file.display()),
        }
    }

    fn tag_sticker(&self, file: &std::path::Path, keywords: &[String]) {
        match stickers::tag(&self.store, file, keywords) {
            Ok(true) => self.emit(Event::Stickers),
            Ok(false) => {}
            Err(e) => log::warn!("[hub] describing sticker {}: {e:#}", file.display()),
        }
    }

    fn unstar_sticker(&self, id: &str) {
        let changed = {
            let store = lock(&self.store);
            match store.sticker(id) {
                Ok(Some(mut s)) if s.favorite => {
                    s.favorite = false;
                    store.save_sticker(&s).is_ok()
                }
                _ => false,
            }
        };
        if changed {
            self.emit(Event::Stickers);
        }
    }

    fn data_dir(&self, account: &str) -> PathBuf {
        let dir = paths::data_dir().join("accounts").join(account);
        crate::private_dir(&dir);
        dir
    }

    fn media_dir(&self, account: &str) -> PathBuf {
        let dir = paths::cache_dir().join("media").join(account);
        crate::private_dir(&dir);
        dir
    }

    fn save_secret(&self, account: &str, key: &str, value: &str) {
        if let Err(e) = lock(&self.store).save_secret(account, key, value) {
            log::error!("[hub] saving secret {key} of {account}: {e:#}");
        }
    }

    fn load_secret(&self, account: &str, key: &str) -> Option<String> {
        lock(&self.store).secret(account, key).ok().flatten()
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
pub(crate) mod tests {
    use async_trait::async_trait;
    use confluence_core::backend::{Backend, Refused, RetryAfter};
    use serde_json::json;

    use super::*;
    use crate::network::tests::network;
    use crate::outgoing::tests::{NoConverter, converts};
    use crate::samples::{Sample, tone};
    use crate::stickers::tests::{ENV, Folder, png, scratch};

    /// A download that was asked for: of which message, and where its end goes.
    type Download = (String, oneshot::Sender<Result<String>>);

    /// A network account that only writes down what it is asked to do.
    #[derive(Default)]
    pub(crate) struct Fake {
        asked: Mutex<Vec<String>>,
        /// Keeps the copies of the sticker sync apart from the favourites,
        /// as Telegram does; otherwise among them, as the trait has it.
        own_sets: bool,
        /// Takes no copy.
        refuses: bool,
        /// How long a copy or an upload takes.
        slow: Duration,
        features: Mutex<Features>,
        caps: Mutex<Vec<String>>,
        /// Panics when it is asked for older messages.
        breaks: bool,
        /// The downloads it was asked for, by message, that wait for the test
        /// to say how they end. None: there is nothing to download.
        pub(crate) downloads: Option<Mutex<Vec<Download>>>,
        /// How long the answer about older messages takes.
        pub(crate) older: Duration,
        /// The files it was given to send.
        files: Mutex<Vec<OutgoingMedia>>,
        /// The same as `downloads` for those files, by the id their message
        /// has here. None: they are sent, after a while.
        uploads: Option<Mutex<Vec<Download>>>,
        /// Texts are among the uploads too.
        holds_texts: bool,
        /// What was sent, and how.
        given: Mutex<Vec<(Outgoing, SendOptions)>>,
    }

    impl Fake {
        pub(crate) fn that_breaks() -> Self {
            Fake { breaks: true, ..Fake::default() }
        }

        pub(crate) fn with_downloads() -> Self {
            Fake { downloads: Some(Mutex::default()), ..Fake::default() }
        }

        /// One whose uploads end when the test says so, and which tells how far
        /// they are.
        fn with_uploads() -> Self {
            let features = Mutex::new(Features { upload_progress: true, ..Features::default() });
            Fake { uploads: Some(Mutex::default()), features, ..Fake::default() }
        }

        /// One whose every message is sent when the test says so.
        fn that_waits() -> Self {
            Fake { holds_texts: true, ..Fake::with_uploads() }
        }

        /// The messages whose files are being sent.
        fn sending(&self) -> Vec<String> {
            lock(self.uploads.as_ref().unwrap()).iter().filter(|(_, a)| !a.is_closed()).map(|(id, _)| id.clone()).collect()
        }

        /// Ends an upload.
        fn answer(&self, id: &str, result: Result<String>) {
            let mut uploads = lock(self.uploads.as_ref().unwrap());
            let at = uploads.iter().position(|(message, a)| message == id && !a.is_closed()).expect(id);
            let _ = uploads.remove(at).1.send(result);
        }

        fn note(&self, what: &str) {
            lock(&self.asked).push(what.to_string());
        }

        pub(crate) fn asked(&self) -> Vec<String> {
            lock(&self.asked).clone()
        }
    }

    #[async_trait]
    impl Backend for Fake {
        async fn connect(&self) -> Result<()> {
            self.note("connect");
            Ok(())
        }

        async fn disconnect(&self) {
            self.note("disconnect");
        }

        async fn logout(&self) -> Result<()> {
            self.note("logout");
            Ok(())
        }

        async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
            lock(&self.given).push((item.clone(), options.clone()));
            match item {
                Outgoing::Text { .. } if self.holds_texts => {
                    let (answer, answered) = oneshot::channel();
                    lock(self.uploads.as_ref().unwrap()).push((options.local_id.clone().unwrap(), answer));
                    answered.await?
                }
                Outgoing::Text { body, .. } => self.send_text(chat, body, options.reply_to.as_deref()).await,
                Outgoing::Media(media) => self.send_media(chat, media.clone()).await,
                other => panic!("{other:?}"),
            }
        }

        async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
            self.note(&format!("edit {chat}/{message}: {body}"));
            Ok(())
        }

        async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
            self.note(&format!("delete {chat}/{message}"));
            Ok(())
        }

        async fn set_typing(&self, _chat: &str, active: bool) -> Result<()> {
            self.note(&format!("typing {active}"));
            Ok(())
        }

        async fn set_recording(&self, _chat: &str, active: bool) -> Result<()> {
            self.note(&format!("recording {active}"));
            Ok(())
        }

        async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
            self.note(&format!("read {chat} quietly"));
            Ok(())
        }

        async fn send_text(&self, _chat: &str, body: &str, _reply_to: Option<&str>) -> Result<String> {
            self.note(&format!("text {body}"));
            Ok(format!("sent-{body}"))
        }

        async fn send_media(&self, _chat: &str, media: OutgoingMedia) -> Result<String> {
            lock(&self.files).push(media.clone());
            if let Some(uploads) = &self.uploads {
                let (answer, answered) = oneshot::channel();
                lock(uploads).push((media.local_id.expect("the id of the message"), answer));
                return answered.await?;
            }
            tokio::time::sleep(self.slow).await;
            self.note("media");
            Ok("sent-media".into())
        }

        async fn mark_read(&self, chat: &str) -> Result<()> {
            self.note(&format!("read {chat}"));
            Ok(())
        }

        async fn load_older(&self, _chat: &str, _limit: u32) -> Result<bool> {
            assert!(!self.breaks, "the fake account was asked to break");
            tokio::time::sleep(self.older).await;
            Ok(false)
        }

        fn features(&self) -> Features {
            *lock(&self.features)
        }

        fn caps(&self) -> Vec<String> {
            lock(&self.caps).clone()
        }

        fn settings_changed(&self, settings: &Settings) {
            self.note(&format!("speed {}", settings.playback.speed));
        }

        async fn fetch_media(&self, _chat: &str, message: &str) -> Result<String> {
            let Some(downloads) = &self.downloads else { bail!("nothing to download") };
            let (answer, answered) = oneshot::channel();
            lock(downloads).push((message.to_string(), answer));
            self.note(&format!("fetch {message}"));
            answered.await?
        }

        async fn mark_played(&self, _chat: &str, message: &str) -> Result<()> {
            self.note(&format!("played {message}"));
            bail!("the fake account cannot tell")
        }

        async fn sticker_favorite(&self, _file: &std::path::Path, favorite: bool) -> Result<()> {
            self.note(if favorite { "star" } else { "unstar" });
            Ok(())
        }

        async fn mirror_sticker(&self, file: &std::path::Path, _keywords: &[String]) -> Result<()> {
            tokio::time::sleep(self.slow).await;
            if self.refuses {
                bail!("the fake account takes no copy");
            }
            if !self.own_sets {
                return self.sticker_favorite(file, true).await;
            }
            self.note("mirror");
            Ok(())
        }

        async fn unmirror_sticker(&self, file: &std::path::Path) -> Result<()> {
            if !self.own_sets {
                return self.sticker_favorite(file, false).await;
            }
            self.note("unmirror");
            Ok(())
        }
    }

    /// A hub of its own, with everything it keeps in a scratch directory.
    pub(crate) fn hub(name: &str) -> (Arc<Hub>, Folder) {
        let (hub, _, dir) = hub_and_notes(name);
        (hub, dir)
    }

    /// The same with a queue of the test's own.
    pub(crate) fn hub_with(name: &str, transfers: Transfers) -> (Arc<Hub>, Folder) {
        let dir = scratch(name);
        let (notes, _) = mpsc::unbounded_channel();
        (Hub::new(Store::in_memory(), notes, settings_in(&dir), network(None), transfers, no_converter()), dir)
    }

    fn hub_and_notes(name: &str) -> (Arc<Hub>, mpsc::UnboundedReceiver<Note>, Folder) {
        let dir = scratch(name);
        let (notes, raised) = mpsc::unbounded_channel();
        (Hub::new(Store::in_memory(), notes, settings_in(&dir), network(None), Transfers::new(), no_converter()), raised, dir)
    }

    /// Nothing is looked for on the machine the tests run on.
    fn no_converter() -> Converter {
        Converter::new(Box::new(|| None))
    }

    fn settings_in(dir: &Folder) -> SettingsFile {
        SettingsFile::new(&dir.join("config").join("confluence"))
    }

    fn settings_file(dir: &Folder) -> PathBuf {
        dir.join("config").join("confluence").join("daemon.json")
    }

    pub(crate) async fn set(hub: &Hub, changes: serde_json::Value) -> Result<Settings> {
        match hub.handle(Request::SetSettings { changes }).await {
            Reply::Settings { settings, .. } => Ok(settings),
            Reply::Error { message } => bail!(message),
            other => panic!("{other:?}"),
        }
    }

    /// The events so far, but for those of other kinds than `wanted` picks.
    pub(crate) fn told<T>(events: &mut broadcast::Receiver<Event>, wanted: impl Fn(Event) -> Option<T>) -> Vec<T> {
        std::iter::from_fn(|| events.try_recv().ok()).filter_map(wanted).collect()
    }

    fn told_settings(events: &mut broadcast::Receiver<Event>) -> Vec<(Settings, ServiceStatus)> {
        told(events, |e| match e {
            Event::Settings { settings, status } => Some((settings, status)),
            _ => None,
        })
    }

    fn told_accounts(events: &mut broadcast::Receiver<Event>) -> Vec<Account> {
        told(events, |e| match e {
            Event::Account { account } => Some(account),
            _ => None,
        })
    }

    pub(crate) fn link(hub: &Hub, id: &str, protocol: Protocol, backend: Option<Arc<Fake>>) {
        let features = backend.as_ref().map(|b| b.features()).unwrap_or_default();
        lock(&hub.accounts).push(Entry {
            account: Account { label: id.to_string(), state: AccountState::Online, calls: false, features, ..new_account(id, protocol) },
            backend: backend.map(|b| b as BackendRef),
            provisional: false,
        });
    }

    fn set_state(hub: &Hub, id: &str, state: AccountState) {
        lock(&hub.accounts).iter_mut().find(|e| e.account.id == id).unwrap().account.state = state;
    }

    /// Adds a sticker to the library, filed as the test wants it.
    fn sticker(hub: &Hub, shade: u8, file: impl FnOnce(&mut Sticker)) -> Sticker {
        let (mut sticker, _) = stickers::add_bytes(&hub.store, &png([shade, 0, 0, 255], 8, 8), false, 0, None).unwrap();
        file(&mut sticker);
        lock(&hub.store).save_sticker(&sticker).unwrap();
        sticker
    }

    fn stored(hub: &Hub, sticker: &Sticker) -> Sticker {
        lock(&hub.store).sticker(&sticker.id).unwrap().unwrap()
    }

    pub(crate) fn message(id: &str, ts: Timestamp, content: Content) -> Message {
        Message {
            account: "demo-1".into(),
            chat: "c".into(),
            id: id.into(),
            sender: "s".into(),
            sender_name: "S".into(),
            outgoing: false,
            ts,
            content,
            reply_to: None,
            reactions: Vec::new(),
            status: Delivery::Sent,
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        }
    }

    fn text(body: &str) -> Content {
        Content::Text { body: body.to_string() }
    }

    /// Waits for something that is done in the background.
    pub(crate) async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("{what} did not happen");
    }

    #[tokio::test]
    async fn what_an_older_service_lacks_can_be_hidden() {
        assert_eq!(features_but(None), FEATURES);
        assert_eq!(features_but(Some("nothing, of this")), FEATURES);
        assert!(!features_but(Some("search, settings")).contains(&"settings".to_string()));

        let _guard = lock(&ENV);
        let (hub, _dir) = hub("hello");
        let Reply::Hello { features, .. } = hub.handle(Request::Hello { understands: Vec::new() }).await else { panic!() };
        assert_eq!(features, FEATURES);
    }

    #[tokio::test]
    async fn changes_merge_into_the_current_settings() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("merge");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let mut events = hub.subscribe();
        let Reply::Settings { settings, status } = hub.handle(Request::GetSettings).await else { panic!() };
        assert_eq!(settings, Settings::default());
        assert_eq!((status.metered, status.metered_source.as_str()), (false, "unknown"));
        // Asking changes nothing, in the file either.
        assert!(told_settings(&mut events).is_empty() && !settings_file(&dir).exists());

        set(&hub, json!({"storage": {"images_days": 7}, "unknown": {"x": 1}})).await.unwrap();
        let after = set(&hub, json!({"playback": {"speed": 140}, "notifications": {"accounts": {"demo-1": false}}})).await.unwrap();
        // In range, and with what the first change set.
        let mut expected = Settings::default();
        expected.storage.images_days = 7;
        expected.playback.speed = 150;
        expected.notifications.accounts.insert("demo-1".into(), false);
        assert_eq!(after, expected);
        assert_eq!(hub.settings(), expected);
        assert_eq!(settings_in(&dir).load(), (expected.clone(), false));
        let told = told_settings(&mut events);
        assert!(told.len() == 2 && told[1].0 == expected, "{told:?}");
        assert_eq!(fake.asked(), ["speed 100", "speed 150"]);

        // Null: the default, or no entry.
        let after = set(&hub, json!({"playback": {"speed": null}, "storage": null, "notifications": {"accounts": {"demo-1": null}}})).await;
        assert_eq!(after.unwrap(), Settings::default());
        assert_eq!(settings_in(&dir).load().0, Settings::default());
    }

    #[tokio::test]
    async fn a_change_of_the_wrong_type_is_refused() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("refused");
        set(&hub, json!({"playback": {"speed": 200}})).await.unwrap();
        let (before, file) = (hub.settings(), std::fs::read(settings_file(&dir)).unwrap());
        let mut events = hub.subscribe();
        for wrong in [
            json!({"playback": {"speed": 100}, "storage": {"images_days": "x"}}),
            json!({"storage": {"images_days": -1}}),
            json!({"storage": []}),
            json!({"storage": 7}),
            json!({"notifications": {"accounts": {"demo-1": "no"}}}),
            json!({"notifications": {"groups": "some"}}),
            json!({"calls": {"rotation": {"back": 300}}}),
            json!([1]),
            json!(null),
        ] {
            let error = set(&hub, wrong.clone()).await.expect_err(&wrong.to_string());
            assert_eq!(error.to_string(), "This is not a valid setting");
        }
        assert_eq!(hub.settings(), before);
        assert_eq!(std::fs::read(settings_file(&dir)).unwrap(), file);
        assert!(told_settings(&mut events).is_empty());
    }

    #[tokio::test]
    async fn an_unwritable_file_is_an_error_and_keeps_the_old_values() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("unwritable");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        set(&hub, json!({"playback": {"speed": 200}})).await.unwrap();
        let file = std::fs::read(settings_file(&dir)).unwrap();
        // Something is in the way of the new file.
        std::fs::create_dir_all(settings_file(&dir).with_extension("json.tmp").join("x")).unwrap();
        let mut events = hub.subscribe();
        let error = set(&hub, json!({"playback": {"speed": 150}})).await.unwrap_err();
        assert_eq!(error.to_string(), "Could not save the settings");
        assert_eq!(hub.settings().playback.speed, 200);
        let reply = hub.handle(Request::SetStickerSync { enabled: true }).await;
        assert!(matches!(reply, Reply::Error { message } if message == "Could not save the settings"));
        assert!(!hub.sync_status().enabled);
        assert_eq!(std::fs::read(settings_file(&dir)).unwrap(), file);
        assert!(told_settings(&mut events).is_empty());
        assert_eq!(fake.asked(), ["speed 200"]);
    }

    #[tokio::test]
    async fn a_change_of_the_connection_is_told() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("hint");
        let mut events = hub.subscribe();
        // Whoever asks gets the answer; the others have nothing to unlearn.
        hub.network.hint(true);
        let Reply::Settings { status, .. } = hub.handle(Request::GetSettings).await else { panic!() };
        assert!(status.metered && told_settings(&mut events).is_empty());
        let mut metered = async |metered: bool| {
            assert!(matches!(hub.handle(Request::NetworkHint { metered }).await, Reply::Ok));
            told_settings(&mut events).into_iter().map(|(_, status)| (status.metered, status.metered_source)).collect::<Vec<_>>()
        };
        assert!(metered(true).await.is_empty());
        assert_eq!(metered(false).await, [(false, "interface".to_string())]);
        assert!(metered(false).await.is_empty());
        assert_eq!(metered(true).await, [(true, "interface".to_string())]);

        // What the system says is found out in the background.
        let dir = scratch("system");
        let (notes, _) = mpsc::unbounded_channel();
        let hub = Hub::new(Store::in_memory(), notes, settings_in(&dir), network(Some(true)), Transfers::new(), no_converter());
        let mut events = hub.subscribe();
        set(&hub, json!({"playback": {"speed": 150}})).await.unwrap();
        until("the connection to be known", || hub.status().metered).await;
        until("everybody to be told", || lock(&hub.told).as_ref().is_some_and(|t| t.metered)).await;
        let told = told_settings(&mut events);
        assert_eq!(told.iter().map(|(s, status)| (s.playback.speed, status.metered)).collect::<Vec<_>>(), [(150, false), (150, true)]);
    }

    #[tokio::test]
    async fn an_account_tells_what_its_network_can_do() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("features");
        let fake = Arc::new(Fake::default());
        *lock(&fake.features) = Features { edit: true, ..Features::default() };
        *lock(&fake.caps) = vec!["never.heard.of".into()];
        link(&hub, "demo-1", Protocol::Demo, None);
        let mut events = hub.subscribe();
        hub.restored("demo-1", fake.clone()).await;
        let told = told_accounts(&mut events);
        // A capability this service does not answer is not announced.
        assert!(told.len() == 1 && told[0].features.edit && told[0].caps.is_empty(), "{told:?}");

        // Asked again with each change of its state, in the same event.
        *lock(&fake.features) = Features { edit: true, delete: true, ..Features::default() };
        hub.account_state("demo-1", AccountState::Connecting);
        let told = told_accounts(&mut events);
        assert!(told.len() == 1 && told[0].features.delete && told[0].state == AccountState::Connecting, "{told:?}");
        hub.account_state("demo-1", AccountState::Connecting);
        assert!(told_accounts(&mut events).is_empty());

        let bridges = vec![BridgeState { network: "signal".into(), connected: true, ..Default::default() }];
        hub.account_bridges("demo-1", bridges.clone());
        hub.account_bridges("demo-1", bridges.clone());
        let told = told_accounts(&mut events);
        assert!(told.len() == 1 && told[0].bridges == bridges, "{told:?}");
        let Reply::Accounts { accounts } = hub.handle(Request::ListAccounts).await else { panic!() };
        assert!(accounts[0].bridges == bridges && accounts[0].features.delete);

        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(caps_among(&["packs", "folders"], names(&["packs", "other", "folders", "packs"])), names(&["folders", "packs"]));
    }

    pub(crate) async fn login(hub: &Hub) -> String {
        let mut events = hub.subscribe();
        hub.handle(Request::Login { start: LoginStart::Demo }).await;
        loop {
            match tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap() {
                Event::Login { step: LoginStep::Done { account }, .. } => return account,
                Event::Login { step: LoginStep::Failed { message }, .. } => panic!("{message}"),
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn an_account_linked_again_starts_with_the_defaults() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("switches");
        let account = login(&hub).await;
        let switches = json!({
            "notifications": {"accounts": {&account: false, "other": false}},
            "accounts": {"connect": {&account: false}},
        });
        set(&hub, switches).await.unwrap();
        assert!(!hub.settings().notifies(&account) && !hub.settings().connects(&account));

        let mut events = hub.subscribe();
        hub.remove_account(&account).await.unwrap();
        let mut expected = Settings::default();
        expected.notifications.accounts.insert("other".into(), false);
        assert_eq!(told_settings(&mut events).iter().map(|(s, _)| s).collect::<Vec<_>>(), [&expected]);
        assert_eq!(settings_in(&dir).load().0, expected);

        assert_eq!(login(&hub).await, account);
        assert!(hub.settings().notifies(&account) && hub.settings().connects(&account));
        // One without switches of its own leaves in silence.
        events = hub.subscribe();
        hub.remove_account(&account).await.unwrap();
        assert!(told_settings(&mut events).is_empty());

        // Left behind by a service that could not write its file.
        set(&hub, json!({"accounts": {"connect": {&account: false}}})).await.unwrap();
        assert_eq!(login(&hub).await, account);
        assert!(hub.settings().connects(&account));

        // And by this one: the file has them although the settings do not.
        let of_the_account = || {
            let settings = settings_in(&dir).load().0;
            (settings.notifies(&account), settings.connects(&account))
        };
        set(&hub, json!({"notifications": {"accounts": {&account: false}}, "accounts": {"connect": {&account: false}}})).await.unwrap();
        let in_the_way = settings_file(&dir).with_extension("json.tmp");
        std::fs::create_dir_all(in_the_way.join("x")).unwrap();
        hub.remove_account(&account).await.unwrap();
        assert!(hub.settings().notifies(&account) && hub.settings().connects(&account));
        assert_eq!(of_the_account(), (false, false));
        std::fs::remove_dir_all(&in_the_way).unwrap();
        events = hub.subscribe();
        assert_eq!(login(&hub).await, account);
        assert_eq!(of_the_account(), (true, true));
        // The interfaces knew already.
        assert!(told_settings(&mut events).is_empty());
        set(&hub, json!({"playback": {"speed": 200}})).await.unwrap();
        assert_eq!(settings_in(&dir).load().0, hub.settings());
    }

    #[tokio::test]
    async fn the_copy_goes_with_an_account() {
        let _guard = lock(&ENV);
        let dir = scratch("copy-account");
        let (notes, _) = mpsc::unbounded_channel();
        let store = Store::open(&dir.join("test.db")).unwrap();
        let hub = Hub::new(store, notes, settings_in(&dir), network(None), Transfers::new(), no_converter());
        link(&hub, "demo-1", Protocol::Demo, None);
        let copy = dir.join("test.db.before-networks");
        std::fs::write(&copy, "").unwrap();
        hub.remove_account("demo-1").await.unwrap();
        assert!(!copy.exists());
    }

    #[tokio::test]
    async fn the_switches_of_notifications_are_honoured() {
        let _guard = lock(&ENV);
        let (hub, mut raised, _dir) = hub_and_notes("notes");
        let mut next = 0;
        let mut arrives = || {
            next += 1;
            hub.upsert_message(message(&format!("m{next}"), next * 1000, text("hello")), true);
            std::iter::from_fn(|| raised.try_recv().ok())
                .filter_map(|note| match note {
                    Note::Message { title, body, .. } => Some((title, body)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let note = |body: &str| vec![("S".to_string(), body.to_string())];
        assert_eq!(arrives(), note("hello"));
        set(&hub, json!({"notifications": {"preview": false}})).await.unwrap();
        assert_eq!(arrives(), note(""));
        set(&hub, json!({"notifications": {"enabled": false}})).await.unwrap();
        assert!(arrives().is_empty());
        set(&hub, json!({"notifications": null})).await.unwrap();
        assert_eq!(arrives(), note("hello"));
        // A call has a switch of its own.
        set(&hub, json!({"notifications": {"enabled": false}})).await.unwrap();
        hub.call(CallInfo { id: "call".into(), state: CallState::Ringing, ..Default::default() });
        assert!(matches!(raised.try_recv(), Ok(Note::IncomingCall { .. })));
    }

    #[tokio::test]
    async fn a_batch_is_told_in_the_order_of_its_network() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("batch-order");
        let mut events = hub.subscribe();
        let batch = [(12, "m12"), (11, "m11"), (13, "m13")];
        hub.upsert_messages(batch.map(|(order, id)| Message { order, ..message(id, 1000, text(id)) }).into());
        let sent = told(&mut events, |e| match e {
            Event::Messages { messages, .. } => Some(messages.into_iter().map(|m| m.id).collect::<Vec<_>>()),
            _ => None,
        });
        assert_eq!(sent, [["m11", "m12", "m13"]]);
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().preview, "m13");
    }

    #[tokio::test]
    async fn the_list_line_stays_with_the_last_message_of_one_time() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("preview");
        hub.upsert_message(message("m1", 1000, text("See you at 8")), false);
        hub.upsert_message(message("m2", 1000, text("bring wine")), false);
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().preview, "bring wine");

        // A reaction to the earlier one changes that message, not the line.
        let mut reacted = message("m1", 1000, text("See you at 8"));
        reacted.reactions.push(Reaction { emoji: "👍".into(), count: 1, mine: false, ..Default::default() });
        hub.upsert_message(reacted, false);
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().preview, "bring wine");
        // An edit of the last one does show.
        hub.upsert_message(Message { edited: true, ..message("m2", 1000, text("bring red wine")) }, false);
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().preview, "bring red wine");
    }

    fn told_chats(events: &mut broadcast::Receiver<Event>) -> Vec<Chat> {
        told(events, |e| match e {
            Event::Chat { chat } => Some(chat),
            _ => None,
        })
    }

    #[tokio::test]
    async fn a_chat_keeps_what_only_this_device_knows() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("own-of-chat");
        let theirs = || Chat { account: "demo-1".into(), id: "c".into(), name: "Ana".into(), ..Default::default() };
        hub.upsert_chat(theirs());
        hub.upsert_message(Message { outgoing: true, status: Delivery::Read, ..message("m1", 1000, text("x")) }, false);
        let keep = Request::SetChatKeepMedia { account: "demo-1".into(), chat: "c".into(), keep: true };
        assert!(matches!(hub.handle(keep).await, Reply::Ok));
        // As a backend sends it again and again, with nothing new to say.
        let mut events = hub.subscribe();
        hub.upsert_chat(Chat { last_ts: 1000, ..theirs() });
        assert!(told_chats(&mut events).is_empty());
        let stored = hub.get_chat("demo-1", "c").unwrap();
        assert!(stored.keep_media && stored.last_outgoing && stored.last_status == Delivery::Read);
        // Its own news goes through, and takes nothing along.
        hub.upsert_chat(Chat { name: "Ana B".into(), muted: true, ..theirs() });
        let told = told_chats(&mut events);
        assert!(told.len() == 1 && told[0].name == "Ana B" && told[0].keep_media && told[0].last_outgoing && told[0].muted);
        // A mute of this device is not the network's to change.
        let mut muted = hub.get_chat("demo-1", "c").unwrap();
        (muted.muted_here, muted.muted_until) = (true, Some(5000));
        lock(&hub.store).save_chat(&muted).unwrap();
        hub.upsert_chat(Chat { name: "Ana B".into(), ..theirs() });
        assert!(told_chats(&mut events).is_empty());
        assert_eq!(hub.get_chat("demo-1", "c").unwrap(), muted);

        let unknown = Request::SetChatKeepMedia { account: "demo-1".into(), chat: "nobody".into(), keep: true };
        assert!(matches!(hub.handle(unknown).await, Reply::Error { .. }));
    }

    #[tokio::test]
    async fn the_list_knows_how_the_last_message_went() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("last");
        let last = || {
            let chat = hub.get_chat("demo-1", "c").unwrap();
            (chat.preview, chat.last_outgoing, chat.last_status)
        };
        let mine = |id: &str, ts, status| Message { outgoing: true, status, ..message(id, ts, text(id)) };
        hub.upsert_message(mine("m1", 1000, Delivery::Pending), false);
        assert_eq!(last(), ("m1".into(), true, Delivery::Pending));
        hub.upsert_message(mine("m1", 1000, Delivery::Delivered), false);
        assert_eq!(last(), ("m1".into(), true, Delivery::Delivered));
        // Of somebody else's there is nothing to say.
        hub.upsert_message(Message { status: Delivery::Read, ..message("m2", 2000, text("m2")) }, false);
        assert_eq!(last(), ("m2".into(), false, Delivery::Sent));
        // What becomes of an earlier one does not show.
        hub.upsert_message(mine("m1", 1000, Delivery::Read), false);
        assert_eq!(last(), ("m2".into(), false, Delivery::Sent));
        hub.remove_message("demo-1", "c", "m2");
        assert_eq!(last(), ("m1".into(), true, Delivery::Read));
        let mut events = hub.subscribe();
        hub.upsert_messages(vec![mine("m3", 3000, Delivery::Failed)]);
        assert_eq!(last(), ("m3".into(), true, Delivery::Failed));
        // The same text, another fate: told all the same.
        hub.upsert_messages(vec![mine("m3", 3000, Delivery::Sent)]);
        assert_eq!(told_chats(&mut events).iter().map(|c| c.last_status).collect::<Vec<_>>(), [Delivery::Failed, Delivery::Sent]);
        hub.remove_message("demo-1", "c", "m3");
        hub.remove_message("demo-1", "c", "m1");
        assert_eq!(last(), (String::new(), false, Delivery::Sent));
        // The service ended while it was sending.
        for ts in [4000, 5000] {
            hub.upsert_message(mine(&format!("local-{ts}-1"), ts, Delivery::Pending), false);
        }
        assert_eq!(last(), ("local-5000-1".into(), true, Delivery::Pending));
        hub.give_up_unsent();
        assert_eq!(last(), ("local-5000-1".into(), true, Delivery::Failed));
    }

    /// A file in the media folder of the account, last used a year ago.
    fn old_file(hub: &Hub, name: &str) -> PathBuf {
        let path = hub.media_dir("demo-1").join(name);
        std::fs::write(&path, "file").unwrap();
        let year_ago = SystemTime::now() - Duration::from_secs(365 * 86_400);
        std::fs::File::open(&path).unwrap().set_modified(year_ago).unwrap();
        path
    }

    fn with_file(id: &str, kind: MediaKind, path: Option<&std::path::Path>) -> Message {
        let path = path.map(|path| path.to_string_lossy().into_owned());
        message(id, 1000, Content::Media(Media { kind, path, ..Default::default() }))
    }

    fn media_of(hub: &Hub, id: &str) -> Media {
        match hub.get_message("demo-1", "c", id).unwrap().content {
            Content::Media(media) => media,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn listened_to_stays_listened_to() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("played");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let played = async |id: &str| {
            let request = Request::MarkPlayed { account: "demo-1".into(), chat: "c".into(), message: id.into() };
            hub.handle(request).await
        };
        let is_played = |id: &str| hub.get_message("demo-1", "c", id).unwrap().played;
        let path = old_file(&hub, "note.ogg");
        hub.upsert_message(with_file("note", MediaKind::Voice, Some(&path)), false);
        let mut events = hub.subscribe();
        // That the network cannot be told is not the user's problem.
        assert!(matches!(played("note").await, Reply::Ok));
        let sent = |events: &mut broadcast::Receiver<Event>| {
            told(events, |e| match e {
                Event::Messages { messages, .. } => Some(messages.iter().map(|m| m.played).collect::<Vec<_>>()),
                _ => None,
            })
        };
        assert_eq!(sent(&mut events), [[true]]);
        assert_eq!(fake.asked(), ["played note"]);
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap().elapsed().unwrap() < Duration::from_secs(60));
        // Once is enough.
        assert!(matches!(played("note").await, Reply::Ok));
        assert!(sent(&mut events).is_empty() && fake.asked().len() == 1);
        // The backend does not know of it, alone or in a batch.
        hub.upsert_message(with_file("note", MediaKind::Voice, Some(&path)), false);
        assert!(is_played("note"));
        hub.upsert_messages(vec![with_file("note", MediaKind::Voice, Some(&path)), with_file("new", MediaKind::Audio, None)]);
        assert!(is_played("note") && !is_played("new"));

        // Kept here when the user does not want it told.
        set(&hub, json!({"privacy": {"played": false}})).await.unwrap();
        assert!(matches!(played("new").await, Reply::Ok));
        assert!(is_played("new") && !fake.asked().contains(&"played new".to_string()));
        // On one's own message it is for the others to say.
        hub.upsert_message(Message { outgoing: true, ..with_file("mine", MediaKind::Voice, None) }, false);
        hub.upsert_message(with_file("photo", MediaKind::Image, None), false);
        assert!(matches!(played("mine").await, Reply::Ok) && matches!(played("photo").await, Reply::Ok));
        assert!(!is_played("mine") && !is_played("photo"));
        hub.message_played("demo-1", "c", "mine");
        assert!(is_played("mine"));
        assert!(matches!(played("nobody").await, Reply::Error { .. }));
    }

    fn told_removed(events: &mut broadcast::Receiver<Event>) -> Vec<(u64, u32)> {
        told(events, |e| match e {
            Event::MediaRemoved { freed, files } => Some((freed, files)),
            _ => None,
        })
    }

    #[tokio::test]
    async fn drop_media_declines_the_message() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("drop-media");
        let path = old_file(&hub, "photo.jpg");
        hub.upsert_message(with_file("photo", MediaKind::Image, Some(&path)), false);
        let mine = dir.join("mine.jpg");
        std::fs::write(&mine, "mine").unwrap();
        hub.upsert_message(Message { outgoing: true, ..with_file("mine", MediaKind::Image, Some(&mine)) }, false);
        let mut events = hub.subscribe();
        let drop = async |id: &str| {
            hub.handle(Request::DropMedia { account: "demo-1".into(), chat: "c".into(), message: id.into() }).await
        };
        assert!(matches!(drop("photo").await, Reply::Ok));
        assert!(!path.exists());
        assert_eq!((media_of(&hub, "photo").path, media_of(&hub, "photo").state), (None, MediaState::Declined));
        let sent = told(&mut events, |e| match e {
            Event::Messages { messages, .. } => Some(messages[0].id.clone()),
            _ => None,
        });
        assert_eq!(sent, ["photo"]);
        let refused = drop("mine").await;
        assert!(matches!(refused, Reply::Error { message } if message == "This file cannot be deleted from here"));
        assert!(mine.exists() && media_of(&hub, "mine").state == MediaState::Remote);
    }

    #[tokio::test]
    async fn what_is_cleared_is_told_once() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("clear-storage");
        let fake = Arc::new(Fake::with_downloads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        for id in ["a.jpg", "b.jpg"] {
            let path = old_file(&hub, id);
            hub.upsert_message(with_file(id, MediaKind::Image, Some(&path)), false);
        }
        // Being written: a download runs, and it may be its own.
        let part = old_file(&hub, "c.jpg.1.part");
        hub.upsert_message(Message { ts: now_ms(), ..with_file("c", MediaKind::Image, None) }, false);
        until("the download", || fake.asked() == ["fetch c"]).await;
        let mut events = hub.subscribe();
        let clear = async |classes: Vec<StorageClass>| {
            match hub.handle(Request::ClearStorage { classes, older_than_days: 0, account: None }).await {
                Reply::Storage { usage, freed } => (usage, freed),
                other => panic!("{other:?}"),
            }
        };
        let (usage, freed) = clear(vec![StorageClass::Images, StorageClass::Other]).await;
        assert_eq!((freed, usage.items[0].files, usage.items[5].files, usage.chats.len()), (8, 0, 1, 0));
        assert_eq!(told_removed(&mut events), [(8, 2)]);
        assert!(part.exists() && media_of(&hub, "a.jpg").path.is_none());
        // Nothing went: nothing to say.
        assert_eq!(clear(vec![StorageClass::Images]).await.1, 0);
        assert!(told_removed(&mut events).is_empty());
        let Reply::Storage { usage, freed: 0 } = hub.handle(Request::StorageUsage).await else { panic!() };
        assert_eq!(usage.items.len(), 9);
    }

    #[tokio::test]
    async fn new_rules_for_the_files_apply_at_once() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("clean-now");
        let path = old_file(&hub, "a.jpg");
        hub.upsert_message(with_file("a", MediaKind::Image, Some(&path)), false);
        let mut events = hub.subscribe();
        set(&hub, json!({"playback": {"speed": 150}})).await.unwrap();
        set(&hub, json!({"storage": {"videos_days": 7}})).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(path.exists() && told_removed(&mut events).is_empty());
        set(&hub, json!({"storage": {"images_days": 7}})).await.unwrap();
        until("cleaning", || media_of(&hub, "a").path.is_none()).await;
        let telling = async {
            while told_removed(&mut events) != [(4, 1)] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), telling).await.unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_batch_of_history_is_not_cut_within_one_time() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("batch");
        let mut events = hub.subscribe();
        // The cut after the newest EVENT_BATCH would fall between two
        // messages of the same second.
        let count = EVENT_BATCH as i64 + 5;
        let ts = |i: i64| if i == 4 { 5000 } else { i * 1000 };
        hub.upsert_messages((0..count).map(|i| message(&format!("m{i}"), ts(i), text("x"))).collect());
        let sent = loop {
            if let Event::Messages { messages, .. } = events.try_recv().unwrap() {
                break messages;
            }
        };
        assert_eq!(sent.len(), EVENT_BATCH + 1);
        assert_eq!(sent[0].id, "m4");
    }

    #[tokio::test]
    async fn messages_leave_for_a_chat_in_the_order_they_were_sent() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("order");
        let fake = Arc::new(Fake { slow: Duration::from_millis(150), ..Fake::default() });
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = Media { kind: MediaKind::Image, path: Some("/nonexistent.jpg".into()), ..Default::default() };
        hub.send("demo-1", "ana", Content::Media(photo), None).unwrap();
        hub.send("demo-1", "ana", text("look at this"), None).unwrap();
        hub.send("demo-1", "ana", text("and this"), None).unwrap();
        // Another chat does not wait for the upload.
        hub.send("demo-1", "luis", text("hi"), None).unwrap();

        until("the sending", || fake.asked().len() == 4).await;
        assert_eq!(fake.asked(), ["text hi", "media", "text look at this", "text and this"]);
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;
    }

    /// A file handed over by an interface, as `Request::SendMedia` has it.
    fn attached(dir: &std::path::Path, name: &str, bytes: &[u8], kind: MediaKind, mime: &str) -> OutgoingMedia {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        OutgoingMedia { kind, path: path.to_string_lossy().into_owned(), mime: Some(mime.into()), ..Default::default() }
    }

    async fn send_file(hub: &Hub, chat: &str, media: &OutgoingMedia) -> Message {
        let request = Request::SendMedia { account: "demo-1".into(), chat: chat.into(), media: media.clone() };
        let Reply::Sent { message } = hub.handle(request).await else { panic!("{media:?}") };
        assert_eq!((message.status, &message.error), (Delivery::Pending, &None));
        message
    }

    /// The message once it is no longer on its way.
    async fn failed(hub: &Hub, message: &Message) -> Message {
        let now = || hub.get_message("demo-1", &message.chat, &message.id);
        until("the message to fail", || now().is_some_and(|m| m.status == Delivery::Failed)).await;
        now().unwrap()
    }

    fn file_of(message: &Message) -> &Media {
        let Content::Media(media) = &message.content else { panic!("{message:?}") };
        media
    }

    fn told_transfers(events: &mut broadcast::Receiver<Event>) -> Vec<Transfer> {
        told(events, |e| match e {
            Event::Transfer { transfer } => Some(transfer),
            _ => None,
        })
    }

    #[tokio::test]
    async fn a_voice_note_is_one_when_it_leaves() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("voice");
        let _none = NoConverter::new();
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));

        let note = attached(&dir, "note.oga", &Sample::VoiceB.bytes().unwrap(), MediaKind::Voice, "audio/x-opus+ogg");
        let note = OutgoingMedia { waveform: vec![9; 40], ..note };
        let pending = send_file(&hub, "ana", &note).await;
        until("the note to be sent", || hub.get_message("demo-1", "ana", "sent-media").is_some()).await;
        let sent = hub.get_message("demo-1", "ana", "sent-media").unwrap();
        let media = file_of(&sent);
        assert_eq!((media.mime.as_str(), media.path.as_ref()), ("audio/ogg; codecs=opus", Some(&note.path)));
        assert!(media.duration_ms.is_some_and(|ms| (3900..4100).contains(&ms)), "{:?}", media.duration_ms);
        // The backend got what the message says, and which one it is.
        let expected = OutgoingMedia {
            mime: Some("audio/ogg; codecs=opus".into()),
            duration_ms: media.duration_ms,
            local_id: Some(pending.id.clone()),
            ..note
        };
        assert_eq!(lock(&fake.files).drain(..).collect::<Vec<_>>(), [expected]);

        // Anything else needs a converter, and does not leave without one.
        let wav = attached(&dir, "Tone.wav", &tone(), MediaKind::Voice, "audio/x-wav");
        let pending = send_file(&hub, "ana", &wav).await;
        let left = failed(&hub, &pending).await;
        let why = "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)";
        assert_eq!(left.error.as_deref(), Some(why));
        assert_eq!((file_of(&left).kind, file_of(&left).path.as_ref()), (MediaKind::Voice, Some(&wav.path)));
        assert!(lock(&fake.files).is_empty());
        assert!(!paths::cache_dir().join("media/demo-1/outgoing").exists());
    }

    #[tokio::test]
    async fn a_converted_voice_note_takes_the_place_of_the_recording() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("voice-converted");
        if !converts() {
            return;
        }
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let wav = attached(&dir, "Tone.wav", &tone(), MediaKind::Voice, "audio/x-wav");
        let pending = send_file(&hub, "ana", &wav).await;
        // Up to two programs run for it.
        for _ in 0..20 {
            if !fake.sending().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert_eq!(fake.sending(), std::slice::from_ref(&pending.id));

        // The message on its way shows the new file already.
        let now = hub.get_message("demo-1", "ana", &pending.id).unwrap();
        let (media, given) = (file_of(&now), lock(&fake.files)[0].clone());
        assert_eq!((now.status, media.kind), (Delivery::Pending, MediaKind::Voice));
        assert_eq!((media.file_name.as_deref(), media.mime.as_str()), (Some("Tone.ogg"), "audio/ogg; codecs=opus"));
        assert!(media.duration_ms.is_some_and(|ms| (2900..3100).contains(&ms)) && !media.waveform.is_empty(), "{media:?}");
        assert_eq!((Some(&given.path), given.duration_ms, &given.waveform), (media.path.as_ref(), media.duration_ms, &media.waveform));
        let made = PathBuf::from(&given.path);
        assert_eq!(made.parent(), Some(&*hub.media_dir("demo-1").join("outgoing")));
        let Reply::Transfers { transfers } = hub.handle(Request::ListTransfers).await else { panic!() };
        assert_eq!(transfers[0].total, Some(made.metadata().unwrap().len()));

        fake.answer(&pending.id, Ok("m9".into()));
        until("the note to be sent", || hub.get_message("demo-1", "ana", "m9").is_some()).await;
        assert_eq!(file_of(&hub.get_message("demo-1", "ana", "m9").unwrap()).path.as_ref(), Some(&given.path));
        assert!(made.is_file() && std::path::Path::new(&wav.path).is_file());

        // One that is stopped while it is converted leaves nothing.
        let pending = send_file(&hub, "ana", &wav).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        lock(&hub.accounts)[0].account.features.upload_progress = true;
        assert!(hub.cancel_upload("demo-1", "ana", &pending.id).await.unwrap());
        assert_eq!(failed(&hub, &pending).await.error.as_deref(), Some("Cancelled"));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(std::fs::read_dir(made.parent().unwrap()).unwrap().count(), 1);
        assert_eq!(lock(&fake.files).len(), 1);
    }

    #[tokio::test]
    async fn audio_is_checked_for_the_network_it_ends_up_in() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("audio");
        let _none = NoConverter::new();
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        // Behind a bridge it is WhatsApp all the same.
        for (id, network) in [("bridged", Some("whatsapp")), ("plain", None), ("other", Some("telegram"))] {
            let network = network.map(str::to_string);
            hub.upsert_chat(Chat { account: "demo-1".into(), id: id.into(), name: id.into(), network, ..Default::default() });
        }
        let song = attached(&dir, "song.mp3", b"ID3\x04\0\0\0\0\0\0", MediaKind::Audio, "audio/x-mp3");
        let wav = attached(&dir, "Tone.wav", &tone(), MediaKind::Audio, "audio/x-wav");
        for (chat, song_as, wav_as) in [
            ("bridged", "audio/mpeg", (MediaKind::File, "audio/x-wav")),
            ("plain", "audio/x-mp3", (MediaKind::Audio, "audio/x-wav")),
            ("other", "audio/x-mp3", (MediaKind::Audio, "audio/x-wav")),
        ] {
            for media in [&song, &wav] {
                send_file(&hub, chat, media).await;
                until("the file to be sent", || lock(&fake.files).len() == 1 && lock(&hub.sending).is_empty()).await;
                let given = lock(&fake.files).pop().unwrap();
                let (kind, mime) = if media.path == song.path { (MediaKind::Audio, song_as) } else { wav_as };
                assert_eq!((given.kind, given.mime.as_deref(), &given.path), (kind, Some(mime), &media.path), "{chat}");
                let shown = hub.get_message("demo-1", chat, "sent-media").unwrap();
                assert_eq!((file_of(&shown).kind, file_of(&shown).mime.as_str()), (kind, mime), "{chat}");
                assert_eq!(file_of(&shown).file_name, std::path::Path::new(&media.path).file_name().map(|n| n.to_string_lossy().into()));
                hub.remove_message("demo-1", chat, "sent-media");
            }
        }
    }

    #[tokio::test]
    async fn a_failed_send_says_why() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("why");
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let mut events = hub.subscribe();
        let failure = SendFailed { code: "slow_mode", detail: Some("Slow mode is on".into()), retry_at: None };
        for (error, why) in [(anyhow!("no route"), "no route"), (failure.into(), "Slow mode is on")] {
            let pending = send_file(&hub, "ana", &photo).await;
            until("the upload", || fake.sending() == [pending.id.clone()]).await;
            fake.answer(&pending.id, Err(error));
            assert_eq!(failed(&hub, &pending).await.error.as_deref(), Some(why));
            until("the end of the upload", || lock(&hub.sending).is_empty()).await;
            let end = told_transfers(&mut events).pop().unwrap();
            assert_eq!((end.state, end.error.as_deref()), (TransferState::Failed, Some(why)));
        }
        // A backend that breaks is a failure too, and holds nothing up.
        let pending = send_file(&hub, "ana", &photo).await;
        until("the upload", || fake.sending() == [pending.id.clone()]).await;
        lock(fake.uploads.as_ref().unwrap()).clear();
        assert!(failed(&hub, &pending).await.error.is_some());
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;
    }

    #[tokio::test]
    async fn an_upload_is_a_transfer() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("upload");
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", &[7; 100], MediaKind::Image, "image/jpeg");
        let mut events = hub.subscribe();
        let first = send_file(&hub, "ana", &photo).await;
        let second = send_file(&hub, "ana", &photo).await;
        until("the first upload", || fake.sending() == [first.id.clone()]).await;
        let listed = async || {
            let Reply::Transfers { transfers } = hub.handle(Request::ListTransfers).await else { panic!() };
            transfers.into_iter().map(|t| (t.message, t.state, t.done, t.total, t.upload)).collect::<Vec<_>>()
        };
        use TransferState::*;
        let (one, two) = (first.id.clone(), second.id.clone());
        assert_eq!(listed().await, [(one.clone(), Running, 0, Some(100), true), (two.clone(), Waiting, 0, Some(100), true)]);
        hub.transfer_progress("demo-1", "ana", &first.id, 40, Some(100));
        // That it has all left is told at once.
        hub.transfer_progress("demo-1", "ana", &first.id, 100, None);
        hub.transfer_progress("demo-1", "ana", &second.id, 50, Some(100));
        assert_eq!(listed().await[0], (one.clone(), Running, 100, Some(100), true));
        fake.answer(&first.id, Ok("m1".into()));
        until("the second upload", || fake.sending() == [second.id.clone()]).await;
        fake.answer(&second.id, Ok("m2".into()));
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;
        assert!(listed().await.is_empty());

        let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let states = |id: &str| -> Vec<_> {
            let of = |e: &Event| match e {
                Event::Transfer { transfer } if transfer.message == id => Some((transfer.state, transfer.done)),
                _ => None,
            };
            // Whether the first report is told depends on when it comes.
            told.iter().filter_map(of).filter(|(_, done)| *done != 40).collect()
        };
        assert_eq!(states(&one), [(Waiting, 0), (Running, 0), (Running, 100), (Done, 100)]);
        assert_eq!(states(&two), [(Waiting, 0), (Running, 0), (Done, 100)]);
        // Its end is known before its message has another id.
        let at = |wanted: &dyn Fn(&Event) -> bool| told.iter().position(wanted).unwrap();
        let end = at(&|e| matches!(e, Event::Transfer { transfer } if transfer.message == one && transfer.state == Done));
        assert!(end < at(&|e| matches!(e, Event::MessageRemoved { message, .. } if *message == one)));
    }

    #[tokio::test]
    async fn an_upload_can_be_cancelled_until_all_of_it_left() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("upload-cancel");
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", &[7; 100], MediaKind::Image, "image/jpeg");
        let cancel = async |message: &Message| {
            let (account, chat, message) = ("demo-1".into(), message.chat.clone(), message.id.clone());
            match hub.handle(Request::CancelTransfer { account, chat, message }).await {
                Reply::Ok => Ok(()),
                Reply::Error { message } => Err(message),
                other => panic!("{other:?}"),
            }
        };

        // On its way: the backend's work ends, and the message says so by the
        // time the answer is there.
        let mut events = hub.subscribe();
        let sent = send_file(&hub, "ana", &photo).await;
        until("the upload", || !fake.sending().is_empty()).await;
        hub.transfer_progress("demo-1", "ana", &sent.id, 99, Some(100));
        cancel(&sent).await.unwrap();
        assert!(fake.sending().is_empty());
        let now = hub.get_message("demo-1", "ana", &sent.id).unwrap();
        assert_eq!((now.status, now.error.as_deref()), (Delivery::Failed, Some("Cancelled")));
        let end = told_transfers(&mut events).pop().unwrap();
        assert_eq!((end.state, end.upload, end.error), (TransferState::Cancelled, true, None));

        // It says nothing of a sticker that the network has already, and whose
        // message may be there at any moment.
        let sticker = attached(&dir, "wave.webp", b"sticker", MediaKind::Sticker, "image/webp");
        let sent = send_file(&hub, "ana", &sticker).await;
        until("the sticker", || !fake.sending().is_empty()).await;
        assert_eq!(cancel(&sent).await.unwrap_err(), "Too late to cancel");
        assert_eq!(hub.get_message("demo-1", "ana", &sent.id).unwrap().status, Delivery::Pending);
        // One that goes up says so from the start.
        hub.transfer_progress("demo-1", "ana", &sent.id, 0, Some(7));
        cancel(&sent).await.unwrap();
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;

        // Once it all left the network may have the message.
        let sent = send_file(&hub, "ana", &photo).await;
        until("the upload", || !fake.sending().is_empty()).await;
        hub.transfer_progress("demo-1", "ana", &sent.id, 100, Some(100));
        assert_eq!(cancel(&sent).await.unwrap_err(), "Too late to cancel");
        assert_eq!(hub.get_message("demo-1", "ana", &sent.id).unwrap().status, Delivery::Pending);
        fake.answer(&sent.id, Ok("m1".into()));
        until("the message to be sent", || hub.get_message("demo-1", "ana", "m1").is_some()).await;
        // There is nothing left to cancel, which is no error.
        cancel(&sent).await.unwrap();

        // Nor does anybody know how far it is on a network that does not tell.
        lock(&hub.accounts)[0].account.features.upload_progress = false;
        let sent = send_file(&hub, "ana", &photo).await;
        until("the upload", || !fake.sending().is_empty()).await;
        assert_eq!(cancel(&sent).await.unwrap_err(), "Too late to cancel");
        fake.answer(&sent.id, Ok("m2".into()));
        until("the message to be sent", || hub.get_message("demo-1", "ana", "m2").is_some()).await;
    }

    #[tokio::test]
    async fn one_that_is_cancelled_while_it_waits_lets_nobody_overtake() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("upload-order");
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let first = send_file(&hub, "ana", &photo).await;
        let second = send_file(&hub, "ana", &photo).await;
        hub.send("demo-1", "ana", text("last"), None).unwrap();
        until("the first upload", || !fake.sending().is_empty()).await;
        assert!(hub.cancel_upload("demo-1", "ana", &second.id).await.unwrap());
        assert_eq!(hub.get_message("demo-1", "ana", &second.id).unwrap().error.as_deref(), Some("Cancelled"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(fake.asked().is_empty() && fake.sending() == [first.id.clone()]);
        fake.answer(&first.id, Ok("m1".into()));
        until("the text", || fake.asked() == ["text last"]).await;
        assert_eq!(lock(&fake.files).len(), 1);
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;
    }

    #[tokio::test]
    async fn what_is_being_sent_goes_with_its_chat() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("upload-gone");
        let fake = Arc::new(Fake::with_uploads());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let first = send_file(&hub, "ana", &photo).await;
        let second = send_file(&hub, "ana", &photo).await;
        until("the first upload", || !fake.sending().is_empty()).await;
        hub.remove_chat("demo-1", "ana");
        until("the end of both", || lock(&hub.sending).is_empty()).await;
        assert!(fake.sending().is_empty());
        for message in [&first, &second] {
            assert!(hub.get_message("demo-1", "ana", &message.id).is_none());
        }
        assert!(hub.get_chat("demo-1", "ana").is_none());

        // The account waits for the end of what it is still sending.
        let last = send_file(&hub, "luis", &photo).await;
        until("the last upload", || fake.sending() == [last.id.clone()]).await;
        hub.remove_account("demo-1").await.unwrap();
        assert!(fake.sending().is_empty() && hub.get_message("demo-1", "luis", &last.id).is_none());
    }

    /// A hub with an account whose every message is sent when the test says so.
    fn waiting_hub(name: &str) -> (Arc<Hub>, Arc<Fake>, Folder) {
        let (hub, dir) = hub(name);
        let fake = Arc::new(Fake::that_waits());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        (hub, fake, dir)
    }

    /// The events about messages: those that came or changed, with what they
    /// take the place of, and those that went.
    fn told_messages(events: &mut broadcast::Receiver<Event>) -> Vec<String> {
        told(events, |e| match e {
            Event::Messages { messages, .. } => {
                let one = |m: Message| format!("{}{}", m.id, m.replaces.map(|old| format!(" for {old}")).unwrap_or_default());
                Some(messages.into_iter().map(one).collect::<Vec<_>>().join(", "))
            }
            Event::MessageRemoved { message, .. } => Some(format!("no {message}")),
            _ => None,
        })
    }

    /// The ids of a chat's messages, oldest first.
    fn kept(hub: &Hub, chat: &str) -> Vec<String> {
        lock(&hub.store).messages("demo-1", chat, None, 500).unwrap().0.into_iter().map(|m| m.id).collect()
    }

    /// What a network tells of a message that was sent.
    fn echo(chat: &str, id: &str, content: Content, token: Option<&Message>) -> Message {
        let replaces = token.map(|m| m.id.clone());
        Message { chat: chat.into(), outgoing: true, replaces, ..message(id, now_ms(), content) }
    }

    async fn all_sent(hub: &Hub) {
        until("the chats' lines to empty", || lock(&hub.sending).is_empty()).await;
        assert!(lock(&hub.sends).leaving.is_empty());
    }

    #[tokio::test]
    async fn echo_first_then_return() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("echo-first");
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let mut number = 0;
        // With its token, without it, and among history.
        for (by_token, history) in [(true, false), (false, false), (true, true), (false, true)] {
            number += 1;
            let id = format!("m{number}");
            let mut events = hub.subscribe();
            let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            let told = echo("ana", &id, text("hello"), by_token.then_some(&sent));
            if history {
                hub.upsert_messages(vec![told]);
            } else {
                hub.upsert_message(told, false);
            }
            let expected = [sent.id.clone(), format!("{id} for {}", sent.id), format!("no {}", sent.id)];
            assert_eq!(told_messages(&mut events), expected);
            assert!(!kept(&hub, "ana").contains(&sent.id) && hub.get_message("demo-1", "ana", &id).unwrap().replaces.is_none());
            // The list does not go on saying that it is on its way.
            let chat = hub.get_chat("demo-1", "ana").unwrap();
            assert_eq!((chat.last_outgoing, chat.last_status), (true, Delivery::Sent));
            // Its backend has nothing to add, even if it fails now.
            fake.answer(&sent.id, if number == 2 { Err(anyhow!("too late")) } else { Ok(id.clone()) });
            all_sent(&hub).await;
            assert!(told_messages(&mut events).is_empty());
        }
        assert_eq!(kept(&hub, "ana"), ["m1", "m2", "m3", "m4"]);

        // A file stays where it is, and its upload is over before the message
        // has another id.
        let mut events = hub.subscribe();
        let sent = send_file(&hub, "luis", &photo).await;
        until("the upload", || fake.sending() == [sent.id.clone()]).await;
        let told = Media { kind: MediaKind::Image, size: Some(3), ..Default::default() };
        hub.upsert_message(echo("luis", "p1", Content::Media(told), Some(&sent)), false);
        let events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let at = |wanted: &dyn Fn(&Event) -> bool| events.iter().position(wanted).unwrap();
        let end = at(&|e| matches!(e, Event::Transfer { transfer } if transfer.state == TransferState::Done));
        assert!(end < at(&|e| matches!(e, Event::Messages { messages, .. } if messages[0].id == "p1")));
        assert_eq!(file_of(&hub.get_message("demo-1", "luis", "p1").unwrap()).path.as_ref(), Some(&photo.path));
        fake.answer(&sent.id, Ok("p1".into()));
        all_sent(&hub).await;
        assert_eq!(kept(&hub, "luis"), ["p1"]);
    }

    #[tokio::test]
    async fn return_first_then_echo() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("return-first");
        let mut events = hub.subscribe();
        for by_token in [true, false] {
            let id = format!("by-token-{by_token}");
            let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            // The id made here is the token.
            assert_eq!(lock(&fake.given).last().unwrap().1.local_id.as_ref(), Some(&sent.id));
            fake.answer(&sent.id, Ok(id.clone()));
            all_sent(&hub).await;
            let expected = [sent.id.clone(), format!("{id} for {}", sent.id), format!("no {}", sent.id)];
            assert_eq!(told_messages(&mut events), expected);
            // What comes later is about a message that is there.
            hub.upsert_message(Message { status: Delivery::Read, ..echo("ana", &id, text("hello"), by_token.then_some(&sent)) }, false);
            assert_eq!(told_messages(&mut events), std::slice::from_ref(&id));
            assert_eq!(hub.get_message("demo-1", "ana", &id).unwrap().status, Delivery::Read);
        }
        assert_eq!(kept(&hub, "ana"), ["by-token-true", "by-token-false"]);
    }

    #[tokio::test]
    async fn two_equal_texts() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("equal");
        let mut events = hub.subscribe();
        for by_token in [true, false] {
            let first = hub.send("demo-1", "ana", text("ok"), None).unwrap();
            let second = hub.send("demo-1", "ana", text("ok"), None).unwrap();
            until("the first", || fake.sending() == [first.id.clone()]).await;
            told_messages(&mut events);
            let ids = [format!("{by_token}-1"), format!("{by_token}-2")];
            if by_token {
                // Each finds its own, in whatever order they are told of.
                let told = [echo("ana", &ids[1], text("ok"), Some(&second)), echo("ana", &ids[0], text("ok"), Some(&first))];
                hub.upsert_messages(told.into());
                let told = told_messages(&mut events);
                assert_eq!(told.len(), 3, "{told:?}");
                for (id, sent) in ids.iter().zip([&first, &second]) {
                    assert!(told[0].contains(&format!("{id} for {}", sent.id)), "{told:?}");
                    assert!(told[1..].contains(&format!("no {}", sent.id)), "{told:?}");
                }
            } else {
                // The one that waits for its turn cannot have arrived.
                hub.upsert_message(echo("ana", &ids[0], text("ok"), None), false);
                hub.upsert_message(echo("ana", "from-the-phone", text("ok"), None), false);
                let expected = [format!("{} for {}", ids[0], first.id), format!("no {}", first.id), "from-the-phone".into()];
                assert_eq!(told_messages(&mut events), expected);
            }
            fake.answer(&first.id, Ok(ids[0].clone()));
            until("the second", || fake.sending() == [second.id.clone()]).await;
            fake.answer(&second.id, Ok(ids[1].clone()));
            all_sent(&hub).await;
        }
        let mut kept = kept(&hub, "ana");
        kept.sort();
        assert_eq!(kept, ["false-1", "false-2", "from-the-phone", "true-1", "true-2"]);
    }

    #[tokio::test]
    async fn one_taken_for_another_is_not_lost() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("mistaken");
        let sent = hub.send("demo-1", "ana", text("ok"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        // History, and what others write, is not taken for it.
        let long_ago = Message { ts: now_ms() - 86_400_000, ..echo("ana", "old", text("ok"), None) };
        hub.upsert_messages(vec![long_ago, echo("ana", "other", text("no"), None)]);
        hub.upsert_message(Message { outgoing: false, ..echo("ana", "theirs", text("ok"), Some(&sent)) }, false);
        assert!(hub.get_message("demo-1", "ana", &sent.id).is_some());
        // What was written on the phone at the same moment is.
        hub.upsert_message(echo("ana", "phone", text("ok"), None), false);
        assert!(hub.get_message("demo-1", "ana", &sent.id).is_none());
        fake.answer(&sent.id, Ok("mine".into()));
        all_sent(&hub).await;
        let mut kept = kept(&hub, "ana");
        kept.sort();
        assert_eq!(kept, ["mine", "old", "other", "phone", "theirs"]);
    }

    #[tokio::test]
    async fn failed_locally_but_delivered() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("delivered");
        let mut events = hub.subscribe();
        let fail = async |body: &str| {
            let sent = hub.send("demo-1", "ana", text(body), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            fake.answer(&sent.id, Err(anyhow!("cut off")));
            all_sent(&hub).await;
            assert_eq!(hub.get_message("demo-1", "ana", &sent.id).unwrap().status, Delivery::Failed);
            sent
        };
        for by_token in [true, false] {
            let sent = fail("hello").await;
            told_messages(&mut events);
            let id = format!("by-token-{by_token}");
            hub.upsert_message(echo("ana", &id, text("hello"), by_token.then_some(&sent)), false);
            assert_eq!(told_messages(&mut events), [format!("{id} for {}", sent.id), format!("no {}", sent.id)]);
            let there = hub.get_message("demo-1", "ana", &id).unwrap();
            assert_eq!((there.status, &there.error, &there.send), (Delivery::Sent, &None, &None));
            assert_eq!(hub.get_chat("demo-1", "ana").unwrap().last_status, Delivery::Sent);
        }
        // One that failed long ago is recognised by its token only.
        let sent = fail("again").await;
        let long_ago = Instant::now().checked_sub(FAILED_ECHO);
        match (long_ago, lock(&hub.sends).failed.get_mut(&which(&sent)).unwrap()) {
            (Some(long_ago), at) => *at = long_ago,
            (None, _) => return,
        }
        hub.upsert_message(echo("ana", "another", text("again"), None), false);
        assert!(hub.get_message("demo-1", "ana", &sent.id).is_some());
        hub.upsert_message(echo("ana", "the-same", text("again"), Some(&sent)), false);
        assert!(hub.get_message("demo-1", "ana", &sent.id).is_none());
        // What the last run left counts as failed now.
        hub.upsert_message(Message { status: Delivery::Pending, ..echo("ana", "local-5-1", text("left"), None) }, false);
        hub.give_up_unsent();
        hub.upsert_message(echo("ana", "arrived", text("left"), None), false);
        assert!(hub.get_message("demo-1", "ana", "local-5-1").is_none());
    }

    #[tokio::test]
    async fn replaces_from_backend_for_unknown_row_is_ignored() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("unknown-token");
        let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        hub.upsert_message(Message { chat: "ana".into(), ..message("theirs", 5, text("hi")) }, false);
        hub.upsert_message(echo("ana", "mine", text("earlier"), None), false);
        let mut events = hub.subscribe();
        let named = |chat: &str, id: &str, name: &str| {
            hub.upsert_message(Message { replaces: Some(name.into()), ..echo(chat, id, text("hello"), None) }, false);
        };
        // One that is not there, those of others, and one of another chat.
        named("ana", "a", "local-1-1");
        named("ana", "b", "theirs");
        named("ana", "c", "mine");
        named("luis", "d", &sent.id);
        assert_eq!(told_messages(&mut events), ["a", "b", "c", "d"]);
        for (chat, id) in [("ana", "a"), ("ana", "theirs"), ("ana", "mine"), ("ana", sent.id.as_str()), ("luis", "d")] {
            assert!(hub.get_message("demo-1", chat, id).unwrap().replaces.is_none(), "{id}");
        }
        fake.answer(&sent.id, Ok("e".into()));
        all_sent(&hub).await;
        assert_eq!(told_messages(&mut events), [format!("e for {}", sent.id), format!("no {}", sent.id)]);
    }

    #[tokio::test]
    async fn one_that_is_deleted_on_its_way_does_not_come_back() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("deleted-on-its-way");
        for result in [Ok("m1".to_string()), Err(anyhow!("no"))] {
            let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            hub.delete_message("demo-1", "ana", &sent.id, false).await.unwrap();
            fake.answer(&sent.id, result);
            all_sent(&hub).await;
            assert!(kept(&hub, "ana").is_empty());
        }
        // Not even when its backend breaks.
        let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        lock(fake.uploads.as_ref().unwrap()).clear();
        assert_eq!(failed(&hub, &sent).await.send.unwrap().code, fail::UNCONFIRMED);
        all_sent(&hub).await;
    }

    #[tokio::test]
    async fn one_that_is_deleted_while_it_waits_does_not_leave() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("deleted-in-line");
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        for for_everyone in [false, true] {
            let first = send_file(&hub, "ana", &photo).await;
            until("the upload", || fake.sending() == [first.id.clone()]).await;
            let regretted = hub.send("demo-1", "ana", text("regretted"), None).unwrap();
            let file = send_file(&hub, "ana", &photo).await;
            let last = hub.send("demo-1", "ana", text("last"), None).unwrap();
            let mut events = hub.subscribe();
            for gone in [&regretted, &file] {
                hub.delete_message("demo-1", "ana", &gone.id, for_everyone).await.unwrap();
            }
            assert_eq!(told_messages(&mut events), [format!("no {}", regretted.id), format!("no {}", file.id)]);
            // What was written after them does not overtake what is ahead.
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(fake.sending(), std::slice::from_ref(&first.id));
            fake.answer(&first.id, Ok(format!("first-{for_everyone}")));
            until("the last", || fake.sending() == [last.id.clone()]).await;
            fake.answer(&last.id, Ok(format!("last-{for_everyone}")));
            all_sent(&hub).await;
            let given: Vec<_> = lock(&fake.given).drain(..).map(|(_, options)| options.local_id.unwrap()).collect();
            assert_eq!(given, [first.id, last.id]);
            assert!(fake.asked().is_empty() && lock(&hub.sends).failed.is_empty());
        }
        assert_eq!(kept(&hub, "ana"), ["first-false", "last-false", "first-true", "last-true"]);
    }

    #[tokio::test]
    async fn one_that_is_being_sent_is_not_deleted_for_everyone() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("deleted-too-late");
        let delete = async |message: &Message| {
            hub.delete_message("demo-1", &message.chat, &message.id, true).await.map_err(|e| e.to_string())
        };
        let sent = hub.send("demo-1", "ana", text("regretted"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        assert_eq!(delete(&sent).await.unwrap_err(), NO_DELETING);
        lock(&hub.accounts)[0].account.features.delete = true;
        assert_eq!(delete(&sent).await.unwrap_err(), BEING_SENT);
        // It is still there, and can be deleted once it has its id.
        assert_eq!(hub.get_message("demo-1", "ana", &sent.id).unwrap(), sent);
        fake.answer(&sent.id, Ok("m1".into()));
        all_sent(&hub).await;
        delete(&hub.get_message("demo-1", "ana", "m1").unwrap()).await.unwrap();
        assert_eq!(fake.asked(), ["delete ana/m1"]);

        // A file is stopped while the network cannot have all of it.
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let sent = send_file(&hub, "luis", &photo).await;
        until("the upload", || fake.sending() == [sent.id.clone()]).await;
        hub.transfer_progress("demo-1", "luis", &sent.id, 7, Some(7));
        assert_eq!(delete(&sent).await.unwrap_err(), BEING_SENT);
        assert_eq!(fake.sending(), std::slice::from_ref(&sent.id));
        hub.transfer_progress("demo-1", "luis", &sent.id, 3, Some(7));
        delete(&sent).await.unwrap();
        assert!(fake.sending().is_empty() && kept(&hub, "luis").is_empty());
        all_sent(&hub).await;
        assert_eq!(fake.asked().len(), 1);
    }

    #[tokio::test]
    async fn each_failure_has_its_code() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("codes");
        let typed = |code, detail: &str| SendFailed { code, detail: Some(detail.into()), retry_at: Some(5) }.into();
        for (error, code, retry, why) in [
            (typed(fail::SLOW_MODE, "Slow mode is on"), "slow_mode", true, "Slow mode is on"),
            (typed(fail::CHAT_GONE, "It is gone"), "chat_gone", false, "It is gone"),
            (typed(fail::ACCOUNT, "Signed out"), "account", false, "Signed out"),
            (RetryAfter(Duration::from_secs(30)).into(), "rate", true, "The network asks to wait 30 seconds"),
            (Refused("Not here".into()).into(), "not_allowed", true, "Not here"),
            (anyhow!("no route"), "unconfirmed", true, "no route"),
        ] {
            let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            fake.answer(&sent.id, Err(error));
            let left = failed(&hub, &sent).await;
            let state = SendState { phase: SendPhase::Failed, code: code.into(), retry, ..Default::default() };
            assert_eq!((left.send, left.error.as_deref()), (Some(state), Some(why)));
            assert_eq!(hub.get_chat("demo-1", "ana").unwrap().last_status, Delivery::Failed);
        }
        // Nothing was tried again by itself.
        assert_eq!(lock(&fake.given).len(), 6);

        // What never left says so.
        let _none = NoConverter::new();
        let wav = attached(&dir, "Tone.wav", &tone(), MediaKind::Voice, "audio/x-wav");
        let sent = send_file(&hub, "ana", &wav).await;
        assert_eq!(failed(&hub, &sent).await.send.unwrap().code, fail::BAD_MEDIA);
    }

    #[tokio::test]
    async fn a_message_is_sent_again_under_the_same_id() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("again");
        let resend = async |message: &Message, as_file| {
            let (account, chat, message) = ("demo-1".into(), message.chat.clone(), message.id.clone());
            match hub.handle(Request::Resend { account, chat, message, as_file }).await {
                Reply::Sent { message } => Ok(message),
                Reply::Error { message } => Err(message),
                other => panic!("{other:?}"),
            }
        };
        let fail = async |sent: &Message| {
            until("the message", || fake.sending() == [sent.id.clone()]).await;
            fake.answer(&sent.id, Err(anyhow!("no route")));
            let left = failed(&hub, sent).await;
            all_sent(&hub).await;
            left
        };
        let sent = hub.send("demo-1", "ana", text("hello"), Some("q".into())).unwrap();
        let left = fail(&sent).await;
        let mut events = hub.subscribe();
        let again = resend(&left, false).await.unwrap();
        assert_eq!(again, sent);
        // A second tap changes nothing, and what is on its way is not a file.
        assert_eq!(resend(&left, false).await.unwrap(), sent);
        assert_eq!(resend(&left, true).await.unwrap_err(), NOT_FAILED);
        let left = fail(&sent).await;
        let request = Request::RetrySend { account: "demo-1".into(), chat: "ana".into(), message: left.id.clone() };
        assert!(matches!(hub.handle(request).await, Reply::Sent { message } if message == sent));
        until("the third try", || fake.sending() == [sent.id.clone()]).await;
        fake.answer(&sent.id, Ok("m1".into()));
        all_sent(&hub).await;
        let told = told_messages(&mut events);
        assert_eq!(told[told.len() - 2..], [format!("m1 for {}", sent.id), format!("no {}", sent.id)]);
        assert_eq!(kept(&hub, "ana"), ["m1"]);
        // The same words, the same quote and the same token each time.
        let given: Vec<_> = lock(&fake.given).drain(..).collect();
        assert!(given.len() == 3 && given.iter().all(|one| *one == given[0]), "{given:?}");
        assert_eq!((given[0].1.reply_to.as_deref(), given[0].1.local_id.as_ref()), (Some("q"), Some(&sent.id)));
        assert_eq!(resend(&Message { id: "m1".into(), ..left.clone() }, false).await.unwrap_err(), NOT_FAILED);
        assert_eq!(resend(&left, false).await.unwrap_err(), NO_MESSAGE);

        // A voice note as a file is another message, in the place of the first.
        lock(&hub.accounts)[0].account.features.reply_media = true;
        let note = attached(&dir, "note.ogg", &Sample::VoiceB.bytes().unwrap(), MediaKind::Voice, "audio/ogg; codecs=opus");
        let note = OutgoingMedia { reply_to: Some("q".into()), waveform: vec![9; 40], ..note };
        let sent = send_file(&hub, "luis", &note).await;
        let left = fail(&sent).await;
        let other = resend(&left, true).await.unwrap();
        assert!(other.id != left.id && other.id.starts_with(LOCAL) && kept(&hub, "luis") == [other.id.clone()]);
        assert_eq!((file_of(&other).kind, &file_of(&other).waveform, other.reply_to.as_deref()), (MediaKind::Audio, &vec![], Some("q")));
        let left = fail(&other).await;
        assert_eq!(lock(&fake.files).last().unwrap().kind, MediaKind::Audio);
        // Without its file there is nothing to send.
        std::fs::remove_file(&note.path).unwrap();
        for as_file in [false, true] {
            assert_eq!(resend(&left, as_file).await.unwrap_err(), "The file is no longer available");
        }
        assert_eq!(hub.get_message("demo-1", "luis", &left.id).unwrap(), left);
        // Nor is anything lost when the account is away.
        lock(&hub.accounts)[0].backend = None;
        assert!(resend(&left, true).await.is_err());
        assert_eq!(kept(&hub, "luis"), [left.id]);
    }

    #[tokio::test]
    async fn an_audio_file_that_is_to_leave_as_a_file_is_one() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("as-file");
        let song = attached(&dir, "song.mp3", b"ID3xx", MediaKind::Audio, "audio/mpeg");
        use MediaKind::*;
        for (kind, expected) in [(Voice, Audio), (Audio, File), (Image, File)] {
            let media = Content::Media(Media { kind, path: Some(song.path.clone()), ..Default::default() });
            hub.upsert_message(Message { status: Delivery::Failed, ..echo("ana", "local-1-1", media, None) }, false);
            let again = hub.resend("demo-1", "ana", "local-1-1", true).unwrap();
            until("the file", || fake.sending() == [again.id.clone()]).await;
            assert_eq!((file_of(&again).kind, lock(&fake.files).last().unwrap().kind), (expected, expected));
            fake.answer(&again.id, Ok(format!("{kind:?}")));
            all_sent(&hub).await;
        }
    }

    #[tokio::test]
    async fn a_caption_keeps_its_formatting() {
        let _guard = lock(&ENV);
        let (hub, fake, dir) = waiting_hub("formatting");
        let entity = |kind: &str, value: Option<&str>| {
            let (kind, value) = (kind.to_string(), value.map(str::to_string));
            TextEntity { start: 0, len: 2, kind, value, emoji: None }
        };
        let (bold, mention) = (entity("bold", None), entity("mention", Some("7")));
        let all = vec![bold.clone(), mention];
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let photo = OutgoingMedia { caption: Some("Hi Ana".into()), entities: all.clone(), ..photo };
        let given = async |message: &Message, result: Result<String>| {
            until("the file", || fake.sending() == [message.id.clone()]).await;
            fake.answer(&message.id, result);
            all_sent(&hub).await;
            (message.entities.clone(), lock(&fake.files).last().unwrap().entities.clone())
        };
        let expected = (all.clone(), all.clone());
        let sent = send_file(&hub, "ana", &photo).await;
        assert_eq!(given(&sent, Err(anyhow!("no route"))).await, expected);
        // When it is sent again, as it is and as a file.
        let again = hub.resend("demo-1", "ana", &sent.id, false).unwrap();
        assert_eq!(given(&again, Err(anyhow!("no route"))).await, expected);
        let again = hub.resend("demo-1", "ana", &sent.id, true).unwrap();
        assert_eq!(given(&again, Ok("m1".into())).await, expected);
        assert_eq!(hub.get_message("demo-1", "ana", "m1").unwrap().entities, all);
        // And in a copy, but for what only its own network understands.
        let copy = hub.forward("demo-1", "ana", "m1", "demo-1", "luis").await.unwrap();
        assert_eq!(given(&copy, Ok("m2".into())).await, expected);
        link(&hub, "matrix-1", Protocol::Matrix, Some(fake.clone()));
        let copy = hub.forward("demo-1", "ana", "m1", "matrix-1", "luis").await.unwrap();
        assert_eq!(given(&copy, Ok("m3".into())).await, (vec![bold.clone()], vec![bold]));
    }

    #[tokio::test]
    async fn a_file_answers_a_message_where_the_network_can() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("reply");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let photo = OutgoingMedia { reply_to: Some("q".into()), ..photo };
        let wave = sticker(&hub, 200, |_| {});
        for quotes in [true, false] {
            lock(&hub.accounts)[0].account.features.reply_media = quotes;
            let expected = quotes.then(|| "q".to_string());
            let sent = send_file(&hub, "ana", &photo).await;
            let request =
                Request::SendSticker { account: "demo-1".into(), chat: "ana".into(), sticker: wave.id.clone(), reply_to: Some("q".into()) };
            let Reply::Sent { message } = hub.handle(request).await else { panic!() };
            assert_eq!((&sent.reply_to, &message.reply_to), (&expected, &expected));
            all_sent(&hub).await;
            for (item, options) in lock(&fake.given).drain(..) {
                let Outgoing::Media(media) = item else { panic!("{item:?}") };
                assert_eq!((&media.reply_to, &options.reply_to), (&expected, &expected));
                assert!(media.local_id.is_some() && media.local_id == options.local_id);
            }
        }
    }

    #[tokio::test]
    async fn a_text_is_edited_where_the_network_can() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("edit");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let edit = async |message: &str, body: &str| {
            let (account, chat, message, body) = ("demo-1".into(), "ana".into(), message.into(), body.into());
            match hub.handle(Request::EditMessage { account, chat, message, body, entities: None }).await {
                Reply::Ok => Ok(()),
                Reply::Error { message } => Err(message),
                other => panic!("{other:?}"),
            }
        };
        hub.upsert_message(echo("ana", "m1", text("helo"), None), false);
        hub.upsert_message(Message { outgoing: false, ..echo("ana", "m2", text("hi"), None) }, false);
        hub.upsert_message(echo("ana", "m3", Content::Media(Media::default()), None), false);
        hub.upsert_message(Message { status: Delivery::Failed, ..echo("ana", "local-1-1", text("no"), None) }, false);
        assert_eq!(edit("m1", "hello").await.unwrap_err(), NO_EDITING);
        lock(&hub.accounts)[0].account.features.edit = true;
        edit("m1", "hello").await.unwrap();
        assert_eq!(edit("m1", " ").await.unwrap_err(), "empty message");
        for id in ["m2", "m3", "local-1-1"] {
            assert_eq!(edit(id, "hello").await.unwrap_err(), NOT_EDITABLE);
        }
        assert_eq!(edit("m4", "hello").await.unwrap_err(), NO_MESSAGE);
        assert_eq!(fake.asked(), ["edit ana/m1: hello"]);
    }

    #[tokio::test]
    async fn what_is_deleted_takes_its_recording_along() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("delete");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let delete = async |message: &str, for_everyone| {
            let (account, chat, message) = ("demo-1".into(), "ana".into(), message.into());
            match hub.handle(Request::DeleteMessage { account, chat, message, for_everyone }).await {
                Reply::Ok => Ok(()),
                Reply::Error { message } => Err(message),
                other => panic!("{other:?}"),
            }
        };
        let outgoing = hub.media_dir("demo-1").join(storage::OUTGOING);
        std::fs::create_dir_all(outgoing.join("local-1")).unwrap();
        let file = |name: &str| {
            std::fs::write(outgoing.join(name), "file").unwrap();
            outgoing.join(name)
        };
        let add = |id: &str, kind, path: &std::path::Path, status| {
            let media = Media { kind, path: Some(path.to_string_lossy().into_owned()), ..Default::default() };
            hub.upsert_message(Message { status, ..echo("ana", id, Content::Media(media), None) }, false);
        };
        use MediaKind::*;

        // One that was sent, from here and for all.
        let note = file("note.ogg");
        add("m1", Voice, &note, Delivery::Sent);
        assert_eq!(delete("m1", true).await.unwrap_err(), NO_DELETING);
        lock(&hub.accounts)[0].account.features.delete = true;
        // Another message has it: it stays until that one goes too.
        add("m2", Voice, &note, Delivery::Read);
        delete("m1", true).await.unwrap();
        assert!(note.is_file() && fake.asked() == ["delete ana/m1"]);
        // What becomes of it the network says.
        assert!(hub.get_message("demo-1", "ana", "m1").is_some());
        hub.remove_message("demo-1", "ana", "m1");
        let mut events = hub.subscribe();
        delete("m2", false).await.unwrap();
        assert!(!note.exists() && hub.get_message("demo-1", "ana", "m2").is_none());
        assert_eq!(told_messages(&mut events), ["no m2"]);
        assert_eq!(fake.asked().len(), 1);

        // Of one that failed, whatever was made to send it, with its folder.
        let song = file("local-1/Song.ogg");
        add("local-1-1", Audio, &song, Delivery::Failed);
        delete("local-1-1", true).await.unwrap();
        assert!(!outgoing.join("local-1").exists() && fake.asked().len() == 1);

        // Never a file of the user, nor one that was sent and is no recording.
        let own = attached(&hub.media_dir("demo-1"), "own.ogg", b"file", Voice, "audio/ogg");
        add("local-1-2", Voice, std::path::Path::new(&own.path), Delivery::Failed);
        delete("local-1-2", false).await.unwrap();
        let song = file("sent.ogg");
        add("m3", Audio, &song, Delivery::Sent);
        delete("m3", false).await.unwrap();
        assert!(std::path::Path::new(&own.path).is_file() && song.is_file());
        assert_eq!(delete("m3", false).await.unwrap_err(), NO_MESSAGE);
    }

    #[tokio::test]
    async fn a_message_goes_on_to_another_conversation() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("forward");
        let (from, to) = (Arc::new(Fake::with_downloads()), Arc::new(Fake::default()));
        link(&hub, "demo-1", Protocol::Demo, Some(from.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(to.clone()));
        let forward = async |message: &str| {
            let request = Request::Forward {
                account: "demo-1".into(),
                chat: "c".into(),
                message: message.into(),
                to_account: "demo-2".into(),
                to_chat: "luis".into(),
            };
            match hub.handle(request).await {
                Reply::Sent { message } => Ok(message),
                Reply::Error { message } => Err(message),
                other => panic!("{other:?}"),
            }
        };
        hub.upsert_message(Message { reply_to: Some("q".into()), ..message("m1", 5, text("hello")) }, false);
        let copy = forward("m1").await.unwrap();
        assert_eq!((copy.account.as_str(), copy.chat.as_str(), copy.outgoing, &copy.reply_to), ("demo-2", "luis", true, &None));
        assert_eq!((copy.status, copy.content), (Delivery::Pending, text("hello")));

        // A file is fetched when it is not here, and stays what it is.
        let photo = attached(&dir, "photo.jpg", b"picture", MediaKind::Image, "image/jpeg");
        let caption = || Some("Sunset".to_string());
        let media = |path| Media { kind: MediaKind::Image, caption: caption(), mime: "image/jpeg".into(), path, ..Default::default() };
        hub.upsert_message(message("m2", now_ms(), Content::Media(media(None))), false);
        until("its own download", || from.asked() == ["fetch m2"]).await;
        let answer = |result: Result<()>| {
            let stored = hub.get_message("demo-1", "c", "m2").unwrap();
            let result = result.map(|()| {
                hub.upsert_message(Message { content: Content::Media(media(Some(photo.path.clone()))), ..stored }, false);
                photo.path.clone()
            });
            lock(from.downloads.as_ref().unwrap()).pop().unwrap().1.send(result).unwrap();
        };
        let (failed, ()) = tokio::join!(forward("m2"), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            answer(Err(confluence_core::backend::MediaGone.into()));
        });
        assert_eq!(failed.unwrap_err(), "Could not forward: the file is no longer available");
        let (copy, ()) = tokio::join!(forward("m2"), async {
            until("the download", || from.asked().len() == 2).await;
            answer(Ok(()));
        });
        let copy = copy.unwrap();
        assert_eq!((file_of(&copy).kind, file_of(&copy).caption.as_deref()), (MediaKind::Image, Some("Sunset")));
        all_sent(&hub).await;
        let given = lock(&to.files).pop().unwrap();
        assert_eq!((given.path, given.caption.as_deref()), (photo.path.clone(), Some("Sunset")));

        // Not what its sender keeps to the chat, nor a line of the program.
        hub.upsert_message(Message { protected: true, ..message("m3", 7, text("secret")) }, false);
        assert_eq!(forward("m3").await.unwrap_err(), PROTECTED);
        hub.upsert_message(message("m4", 8, Content::Notice { body: "Ana left".into() }), false);
        hub.upsert_message(message("m5", 9, Content::Media(Media { view_once: true, ..media(Some(photo.path.clone())) })), false);
        for id in ["m4", "m5"] {
            assert_eq!(forward(id).await.unwrap_err(), NOT_FORWARDABLE);
        }
    }

    #[tokio::test]
    async fn the_switches_of_privacy_are_honoured() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("privacy");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let ask = async |request: Request| assert!(matches!(hub.handle(request).await, Reply::Ok));
        let typing = |active, voice| Request::Typing { account: "demo-1".into(), chat: "c".into(), active, voice };
        let read = || Request::MarkRead { account: "demo-1".into(), chat: "c".into() };
        let unread = Chat { account: "demo-1".into(), id: "c".into(), unread: 2, ..Default::default() };
        ask(typing(true, false)).await;
        ask(typing(true, true)).await;
        ask(typing(false, true)).await;
        ask(read()).await;
        let mut asked = vec!["typing true", "recording true", "recording false", "read c"];
        assert_eq!(fake.asked(), asked);

        let off = json!({"privacy": {"typing": false, "read_receipts": false, "played": false}});
        set(&hub, off).await.unwrap();
        asked.push("speed 100");
        hub.upsert_chat(unread);
        ask(typing(true, false)).await;
        ask(typing(true, true)).await;
        ask(read()).await;
        asked.push("read c quietly");
        assert_eq!(fake.asked(), asked);
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().unread, 0);
        let note = Media { kind: MediaKind::Voice, ..Default::default() };
        hub.upsert_message(message("v", 5, Content::Media(note)), false);
        hub.mark_played("demo-1", "c", "v").await.unwrap();
        assert!(hub.get_message("demo-1", "c", "v").unwrap().played && fake.asked() == asked);
    }

    #[tokio::test]
    async fn who_records_is_told() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("recording");
        let mut events = hub.subscribe();
        hub.recording("demo-1", "c", vec!["Ana".into()]);
        hub.recording("demo-1", "c", Vec::new());
        let told = told(&mut events, |e| match e {
            Event::Recording { account, chat, users } => Some((account, chat, users.join(", "))),
            _ => None,
        });
        assert_eq!(told, [("demo-1".into(), "c".into(), "Ana".to_string()), ("demo-1".into(), "c".into(), String::new())]);
    }

    #[tokio::test]
    async fn a_search_is_answered_in_pages() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("search");
        hub.upsert_messages((1..=250).map(|n| message(&format!("m{n:03}"), n, text(&format!("Line {n}")))).collect());
        let photo = |n: i64| message(&format!("p{n}"), 1000, Content::Media(Media { kind: MediaKind::Image, ..Default::default() }));
        hub.upsert_messages((1..=3).map(photo).collect());
        let search = async |query: &str, before: Option<(Timestamp, &str)>, limit| {
            let (before, before_id) = (before.map(|(ts, _)| ts), before.map(|(_, id)| id.to_string()));
            let request = Request::SearchMessages { account: "demo-1".into(), chat: None, query: query.into(), before, before_id, limit };
            let Reply::Messages { messages, more } = hub.handle(request).await else { panic!() };
            (messages.into_iter().map(|m| m.id).collect::<Vec<_>>(), more)
        };
        let (first, more) = search(" line ", None, 1000).await;
        assert_eq!((first.len(), first[0].as_str(), first[199].as_str(), more), (200, "m250", "m051", true));
        let (rest, more) = search("line", Some((51, "m051")), 1000).await;
        assert_eq!((rest.len(), rest[0].as_str(), more), (50, "m050", false));
        assert_eq!(search("line 25", None, 0).await, (vec!["m250".to_string()], true));
        assert_eq!(search("  ", None, 10).await, (Vec::new(), false));
        let request = |before_id: Option<&str>| Request::ListMedia {
            account: "demo-1".into(),
            chat: "c".into(),
            kinds: vec![MediaKind::Image],
            before: before_id.map(|_| 1000),
            before_id: before_id.map(str::to_string),
            limit: 2,
        };
        let Reply::Messages { messages, more: true } = hub.handle(request(None)).await else { panic!() };
        assert_eq!(messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["p3", "p2"]);
        let Reply::Messages { messages, more: false } = hub.handle(request(Some("p2"))).await else { panic!() };
        assert_eq!(messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["p1"]);
    }

    #[test]
    fn what_the_service_says_can_be_translated() {
        let texts = include_str!("../TEXTS.md");
        let said =
            [FILE_GONE, NOT_FORWARDED, NOT_FAILED, NOT_EDITABLE, NO_EDITING, NO_DELETING, BEING_SENT, PROTECTED, NOT_FORWARDABLE];
        for text in said {
            assert!(texts.contains(&format!("\n{text}\t")), "{text}");
        }
    }

    #[tokio::test]
    async fn everybody_hears_of_the_converter() {
        let _guard = lock(&ENV);
        let dir = scratch("converter");
        let (notes, _) = mpsc::unbounded_channel();
        let here = Arc::new(AtomicBool::new(false));
        let installed = here.clone();
        let converter = Converter::new(Box::new(move || installed.load(Ordering::Relaxed).then_some("gstreamer")));
        let hub = Hub::new(Store::in_memory(), notes, settings_in(&dir), network(None), Transfers::new(), converter);
        let mut events = hub.subscribe();
        let asked = async || {
            let Reply::Settings { status, .. } = hub.handle(Request::GetSettings).await else { panic!() };
            status.voice_converter
        };
        assert_eq!(asked().await, None);
        assert_eq!(asked().await, None);
        assert!(told_settings(&mut events).is_empty());
        // Installed while the service runs: the next one who asks finds it.
        here.store(true, Ordering::Relaxed);
        assert_eq!(asked().await.as_deref(), Some("gstreamer"));
        let told: Vec<_> = told_settings(&mut events).into_iter().map(|(_, status)| status.voice_converter).collect();
        assert_eq!(told, [Some("gstreamer".to_string())]);
        here.store(false, Ordering::Relaxed);
        assert_eq!(asked().await.as_deref(), Some("gstreamer"));
    }

    #[tokio::test]
    async fn taking_a_favourite_back_leaves_the_copy_of_the_sync() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("unstar");
        let whatsapp = Arc::new(Fake::default());
        let telegram = Arc::new(Fake { own_sets: true, ..Fake::default() });
        link(&hub, "whatsapp-1", Protocol::Whatsapp, Some(whatsapp.clone()));
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));

        // From Telegram, copied to WhatsApp by the sync, then made a
        // favourite: on WhatsApp the copy and the favourite are one entry.
        let copied = sticker(&hub, 1, |s| {
            s.favorite = true;
            s.networks = vec![Protocol::Telegram, Protocol::Whatsapp];
            s.mirrored = vec![Protocol::Whatsapp];
        });
        hub.handle(Request::SetStickerFavorite { sticker: copied.id.clone(), favorite: false }).await;
        until("Telegram to be told", || telegram.asked() == ["unstar"]).await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(whatsapp.asked().is_empty(), "{:?}", whatsapp.asked());
        assert_eq!(stored(&hub, &copied).networks, [Protocol::Telegram, Protocol::Whatsapp]);

        // Telegram keeps the copy in a set of the account: there the
        // favourite goes and the copy stays.
        let other = sticker(&hub, 2, |s| {
            s.favorite = true;
            s.networks = vec![Protocol::Whatsapp, Protocol::Telegram];
            s.mirrored = vec![Protocol::Telegram];
        });
        hub.handle(Request::SetStickerFavorite { sticker: other.id.clone(), favorite: false }).await;
        until("both to be told", || whatsapp.asked() == ["unstar"] && telegram.asked() == ["unstar", "unstar"]).await;

        // Making it a favourite again is told to every network that holds it.
        hub.handle(Request::SetStickerFavorite { sticker: copied.id.clone(), favorite: true }).await;
        until("both to be told", || whatsapp.asked() == ["unstar", "star"] && telegram.asked().len() == 3).await;
    }

    #[tokio::test]
    async fn a_removed_sticker_leaves_the_networks_too() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("remove");
        let whatsapp = Arc::new(Fake::default());
        let telegram = Arc::new(Fake { own_sets: true, ..Fake::default() });
        link(&hub, "whatsapp-1", Protocol::Whatsapp, Some(whatsapp.clone()));
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));

        // Held by a network as it came from there: nobody has to be told.
        let own = sticker(&hub, 1, |s| s.networks = vec![Protocol::Whatsapp]);
        hub.handle(Request::RemoveSticker { sticker: own.id.clone() }).await;
        assert!(!std::path::Path::new(&own.path).exists());

        // Imported, copied to both networks by the sync, not a favourite.
        let copied = sticker(&hub, 2, |s| {
            s.networks = vec![Protocol::Whatsapp, Protocol::Telegram];
            s.mirrored = vec![Protocol::Whatsapp, Protocol::Telegram];
        });
        assert!(matches!(hub.handle(Request::RemoveSticker { sticker: copied.id.clone() }).await, Reply::Ok));
        // Gone from the library at once; the file waits for the accounts.
        assert!(lock(&hub.store).sticker(&copied.id).unwrap().is_none());
        assert!(std::path::Path::new(&copied.path).exists());
        until("the file to go", || !std::path::Path::new(&copied.path).exists()).await;
        assert_eq!(whatsapp.asked(), ["unstar"]);
        assert_eq!(telegram.asked(), ["unmirror"]);

        // A favourite as well: one entry on WhatsApp, two places on Telegram.
        let starred = sticker(&hub, 3, |s| {
            s.favorite = true;
            s.networks = vec![Protocol::Matrix, Protocol::Whatsapp, Protocol::Telegram];
            s.mirrored = vec![Protocol::Whatsapp, Protocol::Telegram];
        });
        hub.handle(Request::RemoveSticker { sticker: starred.id.clone() }).await;
        until("the file to go", || !std::path::Path::new(&starred.path).exists()).await;
        assert_eq!(whatsapp.asked(), ["unstar", "unstar"]);
        assert_eq!(telegram.asked(), ["unmirror", "unmirror", "unstar"]);
    }

    #[tokio::test]
    async fn taking_a_sticker_out_of_telegram_takes_its_favourite_too() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("unfile");
        let telegram = Arc::new(Fake { own_sets: true, ..Fake::default() });
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));
        let starred = sticker(&hub, 1, |s| {
            s.favorite = true;
            s.networks = vec![Protocol::Telegram];
        });
        hub.handle(Request::UnfileSticker { sticker: starred.id.clone(), network: Protocol::Telegram }).await;
        until("Telegram to be told", || telegram.asked() == ["unmirror", "unstar"]).await;
        assert_eq!(stored(&hub, &starred).excluded, [Protocol::Telegram]);
    }

    #[tokio::test]
    async fn an_undo_asked_for_during_a_copy_is_not_lost() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("undo");
        let demo = Arc::new(Fake { slow: Duration::from_millis(100), ..Fake::default() });
        link(&hub, "demo-1", Protocol::Demo, Some(demo.clone()));
        tokio::spawn(hub.clone().sync_worker());
        let all: Vec<Sticker> = (1..=3).map(|shade| sticker(&hub, shade, |_| {})).collect();
        // Made a favourite by the user after the sync copied it: that entry
        // is theirs, and an undo leaves it where it is.
        let theirs = sticker(&hub, 9, |s| {
            s.favorite = true;
            s.networks = vec![Protocol::Demo];
            s.mirrored = vec![Protocol::Demo];
        });

        hub.handle(Request::SetStickerSync { enabled: true }).await;
        until("the first copy", || hub.sync_status().copied == 2).await;
        // The next copy is under way.
        let reply = hub.handle(Request::UndoStickerSync).await;
        assert!(matches!(reply, Reply::StickerSync { status } if !status.enabled && status.running));
        until("the undo", || !hub.sync_status().running).await;

        assert_eq!(hub.sync_status().copied, 0);
        for sticker in &all {
            let sticker = stored(&hub, sticker);
            assert!(sticker.networks.is_empty() && sticker.mirrored.is_empty(), "{sticker:?}");
        }
        let asked = demo.asked();
        let copies = asked.iter().filter(|a| *a == "star").count();
        assert!((1..3).contains(&copies), "{asked:?}");
        assert_eq!(asked.iter().filter(|a| *a == "unstar").count(), copies, "{asked:?}");
        let theirs = stored(&hub, &theirs);
        assert!(theirs.networks == [Protocol::Demo] && theirs.mirrored.is_empty(), "{theirs:?}");
    }

    #[tokio::test]
    async fn a_failed_copy_holds_its_network_back_and_is_tried_again() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("backoff");
        let demo = Arc::new(Fake { refuses: true, ..Fake::default() });
        link(&hub, "demo-1", Protocol::Demo, Some(demo));
        tokio::spawn(hub.clone().sync_worker());
        let all: Vec<Sticker> = (1..=3).map(|shade| sticker(&hub, shade, |_| {})).collect();
        let failures = |sticker: &Sticker| lock(&hub.sync_failed).get(&(sticker.id.clone(), Protocol::Demo)).copied().unwrap_or(0);
        let settled = |tries: u32| failures(&all[0]) + failures(&all[1]) == tries && !hub.sync_status().running;
        let pending = |count| vec![StickerSyncCount { network: Protocol::Demo, count }];

        hub.handle(Request::SetStickerSync { enabled: true }).await;
        until("the first failure", || settled(1)).await;
        // The other stickers were not sent after it, and none is given up.
        assert_eq!((failures(&all[0]), failures(&all[1]), failures(&all[2])), (1, 0, 0));
        let status = hub.sync_status();
        assert_eq!((status.failed, status.pending), (0, pending(3)));

        // Each time the wait is over the same sticker is tried again, until
        // the network is taken to refuse it and the next one has its turn.
        let wait_over = || {
            lock(&hub.sync_paused).get_mut(&Protocol::Demo).unwrap().0 = Instant::now();
            hub.sync_kick.notify_one();
        };
        for tries in 2..=COPY_TRIES + 1 {
            wait_over();
            until("the next failure", || settled(tries)).await;
        }
        assert_eq!((failures(&all[0]), failures(&all[1]), failures(&all[2])), (COPY_TRIES, 1, 0));
        let status = hub.sync_status();
        assert_eq!((status.failed, status.pending), (1, pending(2)));
        // The waits grew with each failure in a row.
        assert_eq!(lock(&hub.sync_paused)[&Protocol::Demo].1, COPY_TRIES + 1);
    }

    #[tokio::test]
    async fn a_saved_sticker_wakes_the_sync() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("save");
        let demo = Arc::new(Fake::default());
        let matrix = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(demo.clone()));
        link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
        tokio::spawn(hub.clone().sync_worker());
        hub.handle(Request::SetStickerSync { enabled: true }).await;
        // The sync finds nothing to copy and goes back to waiting.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let file = dir.join("received.webp");
        std::fs::write(&file, stickers::sample().unwrap()).unwrap();
        let received = Content::Media(Media {
            kind: MediaKind::Sticker,
            mime: "image/webp".into(),
            file_name: None,
            size: None,
            caption: None,
            duration_ms: None,
            width: None,
            height: None,
            waveform: Vec::new(),
            path: Some(file.to_string_lossy().into_owned()),
            thumbnail: None,
            ..Default::default()
        });
        hub.upsert_message(message("m1", 1000, received), false);
        let save = Request::SaveSticker { account: "demo-1".into(), chat: "c".into(), message: "m1".into(), network: None };
        assert!(matches!(hub.handle(save).await, Reply::Ok));
        until("the copy to the other network", || matrix.asked() == ["star"]).await;
        assert_eq!(demo.asked(), ["star"]);
    }

    #[tokio::test]
    async fn stickers_follow_the_accounts_of_their_network() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("accounts");
        let first = Arc::new(Fake::default());
        let second = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(first.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(second.clone()));

        // An account that has to be linked again gets no copy, and does not
        // make the copy fail for the other: it is owed the copy.
        set_state(&hub, "demo-2", AccountState::NeedsLogin);
        let one = sticker(&hub, 1, |_| {});
        assert_eq!(hub.online_networks(), [Protocol::Demo]);
        assert!(hub.mirror(&one, Protocol::Demo, true).await);
        assert_eq!((first.asked(), second.asked()), (vec!["star".to_string()], Vec::new()));
        assert!(hub.load_secret("demo-2", COPIES_OWED).is_some() && hub.load_secret("demo-1", COPIES_OWED).is_none());
        // One on its way is waited for: the copy is for all of the network.
        set_state(&hub, "demo-2", AccountState::Connecting);
        assert!(hub.online_networks().is_empty());
        set_state(&hub, "demo-2", AccountState::Online);
        assert_eq!(hub.online_networks(), [Protocol::Demo]);

        // With the last account of a network gone, nothing is held there.
        let copied = sticker(&hub, 2, |s| {
            s.networks = vec![Protocol::Whatsapp, Protocol::Demo];
            s.mirrored = vec![Protocol::Demo];
        });
        let own = sticker(&hub, 3, |s| s.networks = vec![Protocol::Demo]);
        hub.remove_account("demo-2").await.unwrap();
        assert_eq!(stored(&hub, &copied).mirrored, [Protocol::Demo]);
        hub.remove_account("demo-1").await.unwrap();
        assert_eq!(first.asked(), ["star", "logout", "disconnect"]);
        let copied = stored(&hub, &copied);
        assert!(copied.networks == [Protocol::Whatsapp] && copied.mirrored.is_empty(), "{copied:?}");
        assert!(stored(&hub, &own).networks.is_empty());
        // No account at all: no copy is taken for made.
        assert!(!hub.mirror(&one, Protocol::Demo, true).await);
    }

    #[tokio::test]
    async fn an_account_gets_the_copies_made_without_it() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("owed");
        let first = Arc::new(Fake::default());
        let second = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(first.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(second.clone()));
        let copied = sticker(&hub, 1, |s| {
            s.networks = vec![Protocol::Demo];
            s.mirrored = vec![Protocol::Demo];
        });
        // Held by the network as it came from there: not known per account.
        sticker(&hub, 2, |s| s.networks = vec![Protocol::Demo]);
        // The second account was down when the copy was made.
        hub.owe_copies("demo-2");
        set_state(&hub, "demo-2", AccountState::Error { message: "down".into() });
        tokio::spawn(hub.clone().sync_worker());
        hub.handle(Request::SetStickerSync { enabled: true }).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(second.asked().is_empty());

        // Back, it gets the copy; what is recorded for the network stays, so
        // an undo still finds every copy.
        hub.account_state("demo-2", AccountState::Online);
        until("the copy owed", || hub.load_secret("demo-2", COPIES_OWED).is_none()).await;
        assert_eq!((first.asked(), second.asked()), (Vec::new(), vec!["star".to_string()]));
        assert_eq!(stored(&hub, &copied).mirrored, [Protocol::Demo]);

        // An account linked now is owed the copies as well.
        let linked = login(&hub).await;
        // The demo account takes its copy without a trace; that it was
        // offered one shows in the note being gone.
        until("the new account to be Online", || hub.is_online(&linked)).await;
        until("the copy owed", || hub.load_secret(&linked, COPIES_OWED).is_none()).await;
    }

    #[tokio::test]
    async fn an_account_removed_while_it_starts_is_signed_out_not_connected() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("restore");
        let gone = Arc::new(Fake::default());
        hub.restored("demo-1", gone.clone()).await;
        assert_eq!(gone.asked(), ["logout", "disconnect"]);
        assert!(hub.backend("demo-1").is_err());

        let kept = Arc::new(Fake::default());
        link(&hub, "demo-2", Protocol::Demo, None);
        hub.restored("demo-2", kept.clone()).await;
        assert_eq!(kept.asked(), ["connect"]);
        assert!(hub.backend("demo-2").is_ok());
    }
}
