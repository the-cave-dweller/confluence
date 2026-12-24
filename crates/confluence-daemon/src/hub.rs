//! The daemon's core: owns the accounts and their backends, stores what they
//! report, answers client requests and fans events out to clients.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{BackendRef, Host, HostRef, LoginContext, SendFailed};
use confluence_core::ipc::{Event, PROTOCOL_VERSION, Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::network::{display_name, effective_network};
use confluence_core::paths;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::chats::{Drafts, Report};
use crate::demo;
#[cfg(not(all(feature = "matrix", feature = "whatsapp", feature = "telegram")))]
use crate::demo_linking;
use crate::idle::Presence;
use crate::network::Network;
use crate::notify::Note;
use crate::outgoing::{self, Converter};
use crate::rules::{self, Facts, Source};
use crate::settings::{self, SettingsFile};
use crate::stickers;
use crate::storage::{self, Order, Removed, Roots};
use crate::store::{Before, LOCAL, Store};
use crate::transfers::{BROKE_OFF, CANCELLED, NO_MESSAGE, Transfers, UploadEnd, Uploading};

mod identity;

use identity::{Admit, Gathering, Keeps, Origin};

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
/// How long a backend has to disconnect, and to end its session.
const GOODBYE: Duration = Duration::from_secs(5);
const LOGOUT: Duration = Duration::from_secs(15);
/// How often a session that has to be connected to be ended is asked to end.
const LOGOUT_PAUSE: Duration = Duration::from_millis(500);
/// Longest time between two looks at the mutes kept here. The clock of a timer
/// stands still while the device sleeps.
const MUTES: Duration = Duration::from_secs(60);
/// A login does not keep the service running for longer than this when no
/// interface is left that could bring it to its end.
const LOGIN_PATIENCE: Duration = Duration::from_secs(600);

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
    feature::MUTE,
    feature::SWITCHES,
    feature::CHATS,
    feature::CONTACTS,
    feature::DETAILS,
    feature::CAPS,
    feature::CHAT_ACTIONS,
    feature::IDENTITY,
];
/// The capabilities of a network (`model::cap`) whose requests this service
/// answers. One it does not is not announced, whatever the backend says, for an
/// account or for a chat. A name goes in here with its request: a chat with a
/// list of its own offers nothing that is not in it.
pub const CAPS: &[&str] = &[
    cap::SEND_TEXT,
    cap::SEND_PHOTO,
    cap::SEND_VIDEO,
    cap::SEND_FILE,
    cap::SEND_AUDIO,
    cap::SEND_VOICE,
    cap::SEND_STICKER,
    cap::SEND_REPLY,
    cap::MSG_REACT,
    cap::MSG_REACT_ANY,
    cap::MSG_EDIT,
    cap::MSG_DELETE_ALL,
    cap::MSG_FORWARD,
    cap::MSG_REPORT,
    cap::CALL_VOICE,
    cap::CALL_VIDEO,
    cap::CHAT_ARCHIVE,
    cap::CHAT_PIN,
    cap::CHAT_MUTE,
    cap::CHAT_UNREAD,
    cap::CHAT_CLEAR,
    cap::CHAT_CLEAR_ALL,
    cap::CHAT_DELETE,
    cap::CHAT_DELETE_ALL,
    cap::CHAT_LEAVE,
    cap::CHAT_BLOCK,
    cap::CHAT_REPORT,
    cap::CHAT_DRAFT,
    cap::INFO_PAGE,
    cap::NEW_GROUP,
    cap::ACCOUNT_BLOCKED,
    cap::ADMIN_NAME,
    cap::ADMIN_DESCRIPTION,
    cap::ADMIN_ADD,
    cap::ADMIN_REMOVE,
    cap::ADMIN_ROLES,
];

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
/// What was written could not be stored.
const NOT_KEPT: &str = "Could not save the message";
pub const NO_CHAT: &str = "no such chat";
pub const NO_ACCOUNT: &str = "no such account";
/// `Settings::connects` is false.
pub const PAUSED: &str = "The account is paused";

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
fn able(backend: &BackendRef) -> impl FnOnce(&mut Entry) + use<> {
    let (features, can, limits) = (backend.features(), backend.caps(), backend.limits());
    move |entry| {
        entry.account.features = features;
        entry.account.caps = caps_among(CAPS, can.clone());
        entry.account.limits = limits;
        entry.can = can;
    }
}

struct Entry {
    account: Account,
    /// What its backend can do in its own words, also what there is no request
    /// for here.
    can: Vec<String>,
    backend: Option<BackendRef>,
    /// Being linked: not stored, not listed, no events.
    provisional: bool,
    link: Arc<Link>,
}

impl Entry {
    fn new(account: Account, provisional: bool) -> Self {
        Entry { account, can: Vec::new(), backend: None, provisional, link: Arc::default() }
    }

    /// Takes the backend away: the account does without it from now on. It is
    /// disconnected by whoever has the next turn (`Hub::settle`).
    fn let_go(&mut self) {
        lock(&self.link.left).extend(self.backend.take());
    }
}

/// What an account needs to be connected and disconnected in order.
#[derive(Default)]
struct Link {
    /// Of whoever opens, connects or disconnects it: there are never two
    /// connections of one session.
    turn: tokio::sync::Mutex<()>,
    /// Backends that were taken away and are still to be disconnected.
    left: Mutex<Vec<BackendRef>>,
    /// They are being disconnected, and what they say of the account's state
    /// is over.
    parting: AtomicBool,
    /// The account was removed and its session was ended.
    ended: AtomicBool,
}

/// While it lives, something is pending that the service does not end before.
pub(crate) struct Pending(Arc<Hub>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.pending.fetch_sub(1, Ordering::SeqCst);
        self.0.presence.look_again();
    }
}

/// The last message being sent to a chat: its number, and what tells the
/// next one that it may go.
type Turn = (u64, oneshot::Receiver<()>);

/// Which message of those made here: its account and the id it has here, which
/// no other chat has. The chat it is in may get another id while it waits.
type Which = (String, String);

fn which(m: &Message) -> Which {
    (m.account.clone(), m.id.clone())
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

    /// Notes that a network is about to be given a message, and says for which
    /// chat. Nothing, when it was taken back while it waited.
    fn hand(&mut self, message: &Which) -> Option<String> {
        self.leaving.get_mut(message).map(|leaving| {
            leaving.handed = true;
            leaving.chat.clone()
        })
    }

    fn failed_now(&mut self, message: Which) {
        self.failed.retain(|_, at| at.elapsed() < FAILED_ECHO);
        self.failed.insert(message, Instant::now());
    }
}

/// One that is on its way, or waits for its turn.
#[derive(Default)]
struct Leaving {
    /// Where it goes.
    chat: String,
    /// Its backend was given it.
    handed: bool,
    settled: Option<Settled>,
    /// It was given for a chat that has become another one since, where the
    /// ids of its messages have this before them.
    prefix: Option<String>,
    /// Each opens when those are through that were ahead of it in the chat it
    /// was moved to.
    behind: Vec<watch::Receiver<bool>>,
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
    /// The accounts whose backend gave a message an id that only the hub may
    /// give.
    warned: Mutex<HashSet<String>>,
    /// The chats that go on in another one as soon as it is known how: the
    /// account, the id each had and the one it gets.
    renames: Mutex<HashSet<(String, String, String)>>,
    /// The albums of which parts are still coming that notify.
    albums: Mutex<HashMap<identity::OfAlbum, Gathering>>,
    /// The user turned the sticker sync on.
    sticker_sync: AtomicBool,
    /// The user asked for the copies of the sticker sync to be removed, and
    /// that has not started yet.
    sync_undo: AtomicBool,
    /// They are being removed.
    sync_undoing: AtomicBool,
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
    /// A mute that ends was put on a chat here.
    mutes: Notify,
    /// What was written and not sent, as far as a network is still to be told.
    /// Taken with the store at hand, never the other way round.
    pub(crate) drafts: Drafts,
    /// How many things are under way that nothing else here tells of.
    pending: AtomicUsize,
    /// Whether an interface is connected.
    pub presence: Presence,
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
fn set_last(store: &Store, chat: &mut Chat, message: &Message) {
    chat.last_ts = message.ts;
    chat.preview = identity::line_of(store, message, chat.kind);
    chat.last_outgoing = message.outgoing;
    chat.last_status = if message.outgoing { message.status } else { Delivery::Sent };
}

/// Puts into a chat that comes from its network what only this device knows
/// of it.
fn keep_own_of_chat(chat: &mut Chat, stored: &Chat, now: Timestamp) {
    chat.keep_media = stored.keep_media;
    chat.last_outgoing = stored.last_outgoing;
    chat.last_status = stored.last_status;
    (chat.transcribe, chat.scheduled) = (stored.transcribe, stored.scheduled);
    if stored.muted_here {
        (chat.muted_here, chat.muted, chat.muted_until) = (true, stored.muted, stored.muted_until);
    }
    // A chat that does not say what can be done in it says nothing of who was
    // mentioned either.
    if chat.caps.is_none() {
        chat.mentions = stored.mentions;
    }
    if chat.unread == 0 {
        chat.mentions = 0;
    }
    // When something may be written here again was worked out here, unless the
    // network says it.
    if let Some(limits) = &mut chat.limits
        && limits.slow_mode.is_some()
        && limits.next_send.is_none()
    {
        limits.next_send = stored.limits.as_ref().and_then(|limits| limits.next_send).filter(|next| *next > now);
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
            warned: Mutex::default(),
            renames: Mutex::default(),
            albums: Mutex::default(),
            sticker_sync: AtomicBool::new(sticker_sync),
            sync_undo: AtomicBool::new(false),
            sync_undoing: AtomicBool::new(false),
            sync_kick: Notify::new(),
            sync_running: AtomicBool::new(false),
            sync_failed: Mutex::new(HashMap::new()),
            sync_paused: Mutex::new(HashMap::new()),
            sticker_drops: tokio::sync::Mutex::new(()),
            mutes: Notify::new(),
            drafts: Drafts::default(),
            pending: AtomicUsize::new(0),
            presence: Presence::default(),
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

    pub(crate) fn note(&self, note: Note) {
        let _ = self.notes.send(note);
    }

    pub(crate) fn is_provisional(&self, account: &str) -> bool {
        lock(&self.accounts).iter().any(|e| e.account.id == account && e.provisional)
    }

    /// Looks at the settings as they are now, without a copy of all of them.
    pub(crate) fn settings_now<T>(&self, look: impl FnOnce(&Settings) -> T) -> T {
        look(&lock(&self.settings))
    }

    /// Whether the user wants an account to stay disconnected.
    pub(crate) fn is_paused(&self, account: &str) -> bool {
        self.settings_now(|settings| !settings.connects(account))
    }

    pub(crate) fn backend(&self, account: &str) -> Result<BackendRef> {
        if self.is_paused(account) && self.protocol_of(account).is_some() {
            bail!(PAUSED);
        }
        lock(&self.accounts)
            .iter()
            .find(|e| e.account.id == account)
            .and_then(|e| e.backend.clone())
            .ok_or_else(|| anyhow!("account {account} is not connected"))
    }

    /// A linked account as it is now.
    pub(crate) fn account(&self, account: &str) -> Option<Account> {
        lock(&self.accounts).iter().find(|e| e.account.id == account && !e.provisional).map(|e| e.account.clone())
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
            // It may be asked for by the name it had before.
            let stored = store.message_called(account, chat, id).ok().flatten()?;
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
        self.update_entry(account, |entry| change(&mut entry.account), persist);
    }

    fn update_entry(&self, account: &str, change: impl FnOnce(&mut Entry), persist: bool) {
        let (updated, can) = {
            let mut accounts = lock(&self.accounts);
            let Some(entry) = accounts.iter_mut().find(|e| e.account.id == account) else { return };
            let (before, could) = (entry.account.clone(), entry.can.clone());
            change(entry);
            let now = &entry.account;
            let is_news = entry.can != could || now.limits != before.limits || now.saved_chat != before.saved_chat;
            if entry.provisional || (*now == before && !is_news) {
                return;
            }
            (Some(now.clone()).filter(|now| *now != before), is_news.then(|| (entry.can.clone(), now.clone())))
        };
        if let Some((can, account)) = can {
            self.keep_able(&account, &can);
        }
        let Some(updated) = updated else { return };
        if persist && let Err(e) = lock(&self.store).save_account(&updated) {
            log::error!("[hub] saving account {account}: {e:#}");
        }
        self.emit(Event::Account { account: updated });
    }

    /// Keeps what an account can do, for the time before its backend has
    /// connected the next time.
    fn keep_able(&self, account: &Account, can: &[String]) {
        if let Err(e) = lock(&self.store).save_account_caps(&account.id, can, &account.limits, account.saved_chat.as_deref()) {
            log::error!("[hub] saving what {} can do: {e:#}", account.id);
        }
    }

    /// Asks the account's backend again what it can do, together with
    /// another change of the account.
    fn update_able(&self, account: &str, change: impl FnOnce(&mut Account)) {
        let able = self.backend(account).ok().map(|backend| able(&backend));
        self.update_entry(
            account,
            |entry| {
                change(&mut entry.account);
                if let Some(able) = able {
                    able(entry);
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
        let reply = self.apply_settings(&old, new);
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

    /// Puts settings in place of the old ones, and has everything follow them.
    fn apply_settings(&self, old: &Settings, settings: Settings) -> Reply {
        let status = self.tell(Some(settings.clone()));
        if (&old.notifications, &old.accounts) != (&settings.notifications, &settings.accounts) {
            self.note(Note::Recheck { settings: Box::new(settings.clone()) });
        }
        self.pause_and_go_on(old, &settings);
        // It may be that the service is not to run any more once it is alone.
        self.presence.look_again();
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
            let old = hub.settings();
            let mut settings = old.clone();
            let notified = settings.notifications.accounts.remove(&id).is_some();
            let connected = settings.accounts.connect.remove(&id).is_some();
            if notified || connected {
                hub.apply_settings(&old, settings);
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
    /// that have to be linked again, failed or are paused are not waited for
    /// and get their copies later (`catch_up`).
    fn online_networks(&self) -> Vec<Protocol> {
        let settings = self.settings();
        let mut out = Vec::new();
        let mut waiting = Vec::new();
        for e in lock(&self.accounts).iter().filter(|e| !e.provisional && settings.connects(&e.account.id)) {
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
        // An account that has to be linked again, failed or is paused cannot
        // take a copy and must not make the copy fail for the others.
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
                // One of the two says so at every moment until it is over.
                self.sync_undoing.store(true, Ordering::SeqCst);
                let undo = self.sync_undo.swap(false, Ordering::SeqCst);
                if undo {
                    self.undo_sync().await;
                }
                self.sync_undoing.store(false, Ordering::SeqCst);
                if undo {
                    self.presence.look_again();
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

    /// Whether a network has accounts that cannot be asked for anything now
    /// but will be back: they are paused, or being connected.
    fn has_away(&self, network: Protocol) -> bool {
        lock(&self.accounts).iter().any(|e| {
            let down = matches!(e.account.state, AccountState::NeedsLogin | AccountState::Error { .. });
            !e.provisional && e.account.protocol == network && e.backend.is_none() && !down
        })
    }

    /// Removes from the networks every copy the sticker sync made. Stops
    /// when the user turns the sync on again.
    ///
    /// An account that is away keeps its copies. They stay recorded for its
    /// network, so that they are still counted and go when the user asks for
    /// it again once the account is back.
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
                let mut kept = false;
                if !theirs {
                    // Looked at on both sides of the wait: it may go or come back
                    // meanwhile.
                    kept = self.has_away(network);
                    // A copy that could not be removed is forgotten all the same:
                    // the user asked for the networks to be told apart again.
                    self.mirror(&current, network, false).await;
                    kept |= self.has_away(network);
                }
                if kept {
                    // The others lack from now on what is recorded, and get it
                    // when the sync is turned on again.
                    for account in self.connected_to(network) {
                        self.owe_copies(&account);
                    }
                } else {
                    self.update_sticker(&sticker.id, |s| {
                        s.mirrored.retain(|n| *n != network);
                        if !theirs {
                            s.networks.retain(|n| *n != network);
                        }
                    });
                }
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
        tokio::spawn(self.arc().lift_mutes());
        // First what is stored twice: it must not be taken for something that
        // was left unsent.
        self.repair_once();
        self.give_up_unsent();
        tokio::spawn(self.arc().keep_house());
        let stored = match lock(&self.store).accounts() {
            Ok(s) => s,
            Err(e) => {
                log::error!("[hub] reading accounts: {e:#}");
                return;
            }
        };
        for s in stored {
            let mut account = Account {
                label: s.label,
                display_name: s.display_name,
                caps: caps_among(CAPS, s.caps.clone()),
                limits: s.limits,
                saved_chat: s.saved_chat,
                ..new_account(&s.id, s.protocol)
            };
            if self.is_paused(&s.id) {
                log::info!("[hub] {} is paused", s.id);
                account.state = AccountState::Offline;
            }
            let entry = Entry { can: s.caps, ..Entry::new(account, false) };
            let link = entry.link.clone();
            lock(&self.accounts).push(entry);
            tokio::spawn(self.arc().settle(s.id, link));
        }
    }

    /// Brings the connection of an account to what the settings say, after
    /// whoever is at it: what it does without from now on is disconnected, and
    /// one that is not paused and has no backend is opened and connected.
    async fn settle(self: Arc<Hub>, account: String, link: Arc<Link>) {
        let _turn = link.turn.lock().await;
        if let Some(entry) = lock(&self.accounts).iter_mut().find(|e| Arc::ptr_eq(&e.link, &link) && self.is_paused(&account)) {
            entry.let_go();
        }
        let left = std::mem::take(&mut *lock(&link.left));
        if !left.is_empty() {
            link.parting.store(true, Ordering::Relaxed);
            for backend in left {
                let _ = tokio::time::timeout(GOODBYE, backend.disconnect()).await;
            }
            self.end_calls_of(&account);
            link.parting.store(false, Ordering::Relaxed);
        }
        let known = lock(&self.accounts)
            .iter()
            .find(|e| Arc::ptr_eq(&e.link, &link) && e.backend.is_none())
            .map(|e| e.account.protocol);
        // Gone, connected by now, or paused.
        let Some(protocol) = known.filter(|_| !self.is_paused(&account)) else { return };
        match restore(self.host(), protocol, &account).await {
            Ok(backend) => {
                if !self.restored(&account, backend).await {
                    link.ended.store(true, Ordering::Relaxed);
                }
            }
            Err(e) => {
                log::error!("[hub] restoring {account}: {e:#}");
                self.account_state(&account, AccountState::Error { message: format!("{e:#}") });
            }
        }
    }

    /// Has the accounts follow their switches: one that was paused stops at
    /// once, and one that is not any more is connected as at the start.
    fn pause_and_go_on(&self, old: &Settings, new: &Settings) {
        let moved: Vec<(String, bool, Arc<Link>)> = lock(&self.accounts)
            .iter_mut()
            .filter(|e| !e.provisional && old.connects(&e.account.id) != new.connects(&e.account.id))
            .map(|e| {
                let goes_on = new.connects(&e.account.id);
                if !goes_on {
                    e.let_go();
                }
                (e.account.id.clone(), goes_on, e.link.clone())
            })
            .collect();
        if moved.is_empty() {
            return;
        }
        for (account, goes_on, link) in moved {
            log::info!("[hub] {account} {}", if goes_on { "goes on" } else { "is paused" });
            if !goes_on {
                self.drop_downloads_of(&account);
            }
            self.set_state(&account, if goes_on { AccountState::Connecting } else { AccountState::Offline });
            tokio::spawn(self.arc().settle(account, link));
        }
        // The networks of the sticker sync are others now.
        self.sync_kick.notify_one();
    }

    /// Drops the connection of an account and opens it again, as if the
    /// service had just started.
    fn reconnect(&self, account: &str) -> Result<()> {
        let link = {
            let mut accounts = lock(&self.accounts);
            let entry = accounts.iter_mut().find(|e| e.account.id == account && !e.provisional);
            let entry = entry.ok_or_else(|| anyhow!(NO_ACCOUNT))?;
            if self.is_paused(account) {
                bail!(PAUSED);
            }
            entry.let_go();
            entry.link.clone()
        };
        log::info!("[hub] {account} is connected anew");
        self.set_state(account, AccountState::Connecting);
        tokio::spawn(self.arc().settle(account.to_string(), link));
        Ok(())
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
    /// open, and connects it. No, when the account is gone: its session was
    /// ended then.
    async fn restored(&self, account: &str, backend: BackendRef) -> bool {
        let able = able(&backend);
        let mut paused = false;
        let known = lock(&self.accounts).iter_mut().find(|e| e.account.id == account).map(|e| {
            // Since its session began to be opened.
            paused = self.is_paused(account);
            if !paused {
                e.backend = Some(backend.clone());
            }
            able(e);
            (e.account.clone(), e.can.clone())
        });
        if let Some((account, can)) = known {
            self.keep_able(&account, &can);
            self.emit(Event::Account { account });
        } else {
            // Removed while its session was being opened: it must not come
            // back to life, and nothing has signed it out yet.
            log::info!("[hub] {account} was removed while it was starting");
            self.sign_out(account, &backend).await;
            self.drop_account_data(account);
            return false;
        }
        if paused {
            let _ = tokio::time::timeout(GOODBYE, backend.disconnect()).await;
        } else {
            self.connect(account, &backend).await;
        }
        true
    }

    /// Connects an account with the backend it has got, unless that was taken
    /// away meanwhile. Only for who has the turn of the account.
    async fn connect(&self, account: &str, backend: &BackendRef) {
        let has_it = |e: &Entry| e.account.id == account && e.backend.as_ref().is_some_and(|b| Arc::ptr_eq(b, backend));
        if self.is_paused(account) || !lock(&self.accounts).iter().any(has_it) {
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
        match tokio::time::timeout(LOGOUT, backend.logout()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log::warn!("[hub] logout of {account}: {e:#}"),
            Err(_) => log::warn!("[hub] logout of {account} timed out"),
        }
        let _ = tokio::time::timeout(GOODBYE, backend.disconnect()).await;
    }

    /// The same for an account that is not connected. Some networks take it only
    /// over the connection, which is made for that alone.
    async fn sign_out_unconnected(&self, account: &str, backend: &BackendRef) {
        let work = async {
            if backend.logout().await.is_ok() {
                return Ok(());
            }
            backend.connect().await?;
            while backend.logout().await.is_err() {
                tokio::time::sleep(LOGOUT_PAUSE).await;
            }
            anyhow::Ok(())
        };
        match tokio::time::timeout(LOGOUT, work).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log::warn!("[hub] logout of {account}: {e:#}"),
            Err(_) => log::warn!("[hub] logout of {account} timed out"),
        }
        let _ = tokio::time::timeout(GOODBYE, backend.disconnect()).await;
    }

    /// Ends the session of an account that was removed while it had no backend:
    /// it was paused, or being opened, and who opens it then ends it.
    async fn end_session(&self, account: &str, protocol: Protocol, link: &Link) {
        let Ok(_turn) = tokio::time::timeout(LOGOUT, link.turn.lock()).await else { return };
        if link.ended.load(Ordering::Relaxed) {
            return;
        }
        match tokio::time::timeout(LOGOUT, restore(self.host(), protocol, account)).await {
            Ok(Ok(backend)) => self.sign_out_unconnected(account, &backend).await,
            Ok(Err(e)) => log::warn!("[hub] opening {account} to log out: {e:#}"),
            Err(_) => log::warn!("[hub] opening {account} to log out timed out"),
        }
    }

    /// Disconnects every backend, giving each a moment to close cleanly. All of
    /// them at once: a window that opens meanwhile waits until this is over.
    pub async fn stop(&self) {
        self.tell_drafts_now().await;
        let backends: Vec<BackendRef> = lock(&self.accounts).iter().filter_map(|e| e.backend.clone()).collect();
        let parting: Vec<_> = backends
            .into_iter()
            .map(|backend| tokio::spawn(async move { tokio::time::timeout(GOODBYE, backend.disconnect()).await }))
            .collect();
        for one in parting {
            let _ = one.await;
        }
    }

    pub fn set_focus(&self, chat: Option<(String, String)>) {
        let before = std::mem::replace(&mut *lock(&self.focus), chat.clone());
        if let Some(left) = before.filter(|before| chat.as_ref() != Some(before)) {
            self.hurry_draft(&left);
        }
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
        lock(&self.drafts).retain(|(of, _), _| of != account);
        lock(&self.renames).retain(|(of, _, _)| of != account);
        lock(&self.albums).retain(|(of, _, _, _), _| of != account);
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
        lock(&self.accounts).push(Entry::new(new_account(&account, protocol), true));
        let (tx, rx) = async_channel::unbounded();
        lock(&self.flows).insert(flow, Flow { account: account.clone(), input: tx, task: None });

        let hub = self.arc();
        let ctx = LoginContext { host: self.host(), account: account.clone(), flow, input: rx };
        let task = tokio::spawn(async move {
            // Whoever had this id before, its switches are not for this account.
            hub.forget_switches(&account).await;
            let result = login(ctx, start).await;
            lock(&hub.flows).remove(&flow);
            hub.presence.look_again();
            match result {
                Ok(backend) => {
                    let able = able(&backend);
                    let link = lock(&hub.accounts).iter().find(|e| e.account.id == account).map(|e| e.link.clone());
                    let Some(link) = link else { return };
                    let _turn = link.turn.lock().await;
                    let linked = {
                        let mut accounts = lock(&hub.accounts);
                        accounts.iter_mut().find(|e| e.account.id == account).map(|e| {
                            e.backend = Some(backend.clone());
                            able(e);
                            e.provisional = false;
                            if e.account.label.is_empty() {
                                e.account.label = account.clone();
                            }
                            (e.account.clone(), e.can.clone())
                        })
                    };
                    let Some((linked, can)) = linked else { return };
                    if let Err(e) = lock(&hub.store).save_account(&linked) {
                        log::error!("[hub] saving account {account}: {e:#}");
                    }
                    hub.keep_able(&linked, &can);
                    log::info!("[hub] linked {account}");
                    // The copies the sticker sync made on this network are
                    // on its other accounts, not on this one.
                    hub.owe_copies(&account);
                    hub.emit(Event::Account { account: linked });
                    hub.login_step(flow, LoginStep::Done { account: account.clone() });
                    hub.connect(&account, &backend).await;
                    if hub.is_paused(&account) {
                        hub.set_state(&account, AccountState::Offline);
                        tokio::spawn(hub.clone().settle(account, link.clone()));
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
        self.presence.look_again();
        lock(&self.accounts).retain(|e| !(e.account.id == f.account && e.provisional));
        self.drop_account_data(&f.account);
        self.login_step(flow, LoginStep::Failed { message: "cancelled".into() });
    }

    async fn remove_account(&self, account: &str) -> Result<()> {
        let _pending = self.is_pending();
        let (removed, last) = {
            let mut accounts = lock(&self.accounts);
            let Some(pos) = accounts.iter().position(|e| e.account.id == account && !e.provisional) else {
                bail!(NO_ACCOUNT);
            };
            let removed = accounts.remove(pos);
            let last = !accounts.iter().any(|e| !e.provisional && e.account.protocol == removed.account.protocol);
            (removed, last)
        };
        // What is still being downloaded would come back after its data went.
        self.drop_transfers_of_account(account).await;
        // One that is about to be connected anew still has its old one.
        let backend = removed.backend.or_else(|| lock(&removed.link.left).pop());
        match backend {
            Some(b) => self.sign_out(account, &b).await,
            None => self.end_session(account, removed.account.protocol, &removed.link).await,
        }
        self.end_calls_of(account);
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
        self.backend(account)?;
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
        let pending = self.upsert_one(account, false, Origin::Hub, |_| Some(pending)).ok_or_else(|| anyhow!(NOT_KEPT))?;
        self.leave(pending.clone());
        self.answered_in(account, chat);
        Ok(pending)
    }

    /// Sends a message that is stored as pending, in the background.
    fn leave(&self, mut message: Message) {
        let (account, chat) = (&message.account, &message.chat);
        let number = self.next_local.fetch_add(1, Ordering::Relaxed);
        lock(&self.sends).leaving.insert(which(&message), Leaving { chat: chat.clone(), ..Leaving::default() });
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
                let sending = hub.hand_over(&mut message, media.zip(upload.as_ref()));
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
        self.backend(account)?;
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
        self.leave(again.clone());
        Ok(again)
    }

    /// Sends a copy of a message to another conversation. Its file is fetched
    /// when it is not here.
    async fn forward(&self, account: &str, chat: &str, id: &str, to_account: &str, to_chat: &str) -> Result<Message> {
        // Nothing is fetched for an account that cannot send it.
        self.backend(to_account)?;
        let _pending = self.is_pending();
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
            let stored = store.message_called(account, chat, id)?.ok_or_else(|| anyhow!(NO_MESSAGE))?;
            let handed = is_unsent(&stored) && !lock(&self.sends).take_back(&which(&stored));
            (stored, handed)
        };
        let id = stored.id.as_str();
        let only_here = match for_everyone {
            false => true,
            // Its network may have it already, unless it is a file that can
            // still be stopped.
            true if handed => self.cancel_upload(account, chat, id).await.unwrap_or(false),
            // Nobody else has one that did not leave.
            true => is_unsent(&stored),
        };
        if only_here {
            // What its network has, or may have by now, does not come back.
            self.take_away(account, chat, id, handed || !is_unsent(&stored));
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

    /// What waits for its turn to be sent to a chat does not leave any more.
    pub(crate) fn take_back_all(&self, account: &str, chat: &str) {
        lock(&self.sends).leaving.retain(|(of, _), leaving| leaving.handed || of != account || leaving.chat != chat);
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
        self.backend(account)?.edit_message(chat, &stored.id, body, entities).await
    }

    /// Gives a message to its network, with its file made fit for it, and
    /// returns the id it got there. Nothing: it was stopped before it had one.
    /// This is the only place where a message leaves.
    async fn hand_over(&self, message: &mut Message, file: Option<(OutgoingMedia, &Uploading)>) -> Option<Result<String>> {
        let (hub, id) = (self.arc(), which(message));
        let give = move |mut item: Outgoing| async move {
            hub.after_those_ahead(&id).await;
            let backend = hub.backend_to_send(&id.0).await?;
            // As it is now: since it was written its chat, or the message it
            // answers, may have got another id.
            let Some((chat, reply_to)) = hub.hand(&id) else { bail!(CANCELLED) };
            if let Outgoing::Media(media) = &mut item {
                media.reply_to = reply_to.clone();
            }
            let options = SendOptions { reply_to, local_id: Some(id.1.clone()), ..Default::default() };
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

    /// The backend of an account as it is when a message is about to leave,
    /// which may have waited for long: the account may be paused by now, or
    /// being connected anew.
    async fn backend_to_send(&self, account: &str) -> Result<BackendRef> {
        if self.backend(account).is_err() {
            let link = lock(&self.accounts).iter().find(|e| e.account.id == account).map(|e| e.link.clone());
            if let Some(link) = link.filter(|_| !self.is_paused(account)) {
                drop(link.turn.lock().await);
            }
        }
        // The network was given nothing.
        self.backend(account).map_err(|e| SendFailed { code: fail::OFFLINE, detail: Some(e.to_string()), retry_at: None }.into())
    }

    /// Something is under way that nothing else here tells of, for as long as
    /// what this returns lives.
    pub(crate) fn is_pending(&self) -> Pending {
        self.pending.fetch_add(1, Ordering::SeqCst);
        Pending(self.arc())
    }

    /// Whether something is under way that the service does not end before:
    /// what is being sent, a login, a call, or the removal of an account or of
    /// the copies of the sticker sync. `alone`: for how long no interface has
    /// been connected.
    pub fn is_busy(&self, alone: Duration) -> bool {
        // The network told of one with an end already, whatever its backend
        // still waits for.
        let sending = || lock(&self.sends).leaving.values().any(|leaving| leaving.settled.is_none());
        self.pending.load(Ordering::SeqCst) > 0
            || sending()
            || (alone < LOGIN_PATIENCE && !lock(&self.flows).is_empty())
            || !lock(&self.calls).is_empty()
            || self.sync_undo.load(Ordering::SeqCst)
            || self.sync_undoing.load(Ordering::SeqCst)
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
        // Its chat may have become another one while this was done.
        let chat = lock(&self.sends).leaving.get(&which(message)).map_or_else(|| message.chat.clone(), |leaving| leaving.chat.clone());
        self.amend_message(&message.account, &chat, &message.id, |m| m.content = message.content.clone());
        Ok(())
    }

    /// Writes down what became of a message that was being sent: the id it
    /// got, why it got none, or that it was stopped.
    fn sent(&self, mut message: Message, result: Option<Result<String>>, upload: Option<Uploading>) {
        let key = which(&message);
        // The chat may be another one by now, where the id says nothing alone.
        let (taken_back, prefix) = match lock(&self.sends).leaving.get(&key) {
            Some(leaving) => {
                message.chat.clone_from(&leaving.chat);
                (false, leaving.prefix.clone())
            }
            None => (true, None),
        };
        let result = result.map(|result| result.map(|id| format!("{}{id}", prefix.as_deref().unwrap_or_default())));
        if let Some(Ok(id)) = &result {
            self.stays_away(&message, id);
        }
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
                message.frozen |= prefix.is_some();
                self.upsert_one(&account, false, Origin::Hub, |store| self.arrived(store, message, id));
                return;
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
            if !is_unsent(m) {
                return;
            }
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
        let here = store.message(&message.account, &message.chat, &message.id).ok().flatten();
        let known = store.message_called(&message.account, &message.chat, &id).ok().flatten();
        let sent = |message: Message| Message { id: id.clone(), status: Delivery::Sent, error: None, send: None, ..message };
        match settled {
            _ if here.is_some() => {
                let replaces = Some(message.id.clone());
                // What it answers may have got another id meanwhile.
                let reply_to = here.and_then(|here| here.reply_to);
                Some(Message { replaces, ..known.unwrap_or_else(|| sent(Message { reply_to, ..message })) })
            }
            // It was taken for another one that says the same: that one is
            // there too.
            Some(Settled::ByContent(other)) if other != id && known.is_none() => Some(sent(message)),
            // Told of before, or deleted here meanwhile.
            _ => None,
        }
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

    /// Marks a chat as read here and on its network, where the others only
    /// learn of it when the user lets them.
    async fn mark_read(&self, account: &str, chat: &str) -> Result<()> {
        let marked = self.is_marked_on_network(account, chat);
        self.mark_read_locally(account, chat);
        if self.is_paused(account) {
            // Its history can be read, and nobody is told.
            return Ok(());
        }
        let backend = self.backend(account)?;
        let read = if self.settings().privacy.read_receipts { backend.mark_read(chat).await } else { backend.mark_read_quietly(chat).await };
        if marked {
            backend.set_unread(chat, false).await?;
        }
        read
    }

    fn mark_read_locally(&self, account: &str, chat: &str) {
        let changed = {
            let store = lock(&self.store);
            match store.chat(account, chat) {
                Ok(Some(mut c)) if c.unread > 0 || c.marked_unread => {
                    (c.unread, c.marked_unread) = (0, false);
                    let _ = store.save_chat(&c);
                    Some(c)
                }
                _ => None,
            }
        };
        if let Some(chat) = changed {
            self.emit(Event::Chat { chat });
        }
        self.withdraw(account, chat);
    }

    /// Mutes a chat until then, for good (zero), or not any more. Its network
    /// writes it down when it can, and tells of it; otherwise it is kept here.
    async fn mute(&self, account: &str, chat: &str, until: Option<Timestamp>) -> Result<()> {
        let now = now_ms();
        // One that is over already mutes nothing.
        let until = until.map(|until| until.max(0)).filter(|until| *until == 0 || *until > now);
        let wanted = (until.is_some(), until.filter(|until| *until > 0));
        let backend = self.backend(account)?;
        let stored = self.get_chat(account, chat).ok_or_else(|| anyhow!(NO_CHAT))?;
        if self.features_of(account).mute {
            // From now on what the network says of it holds.
            let kept_here = self.amend_chat(account, chat, |c| c.muted_here = false).is_some();
            if let Err(e) = backend.set_muted(chat, until).await {
                if kept_here {
                    let of = (stored.muted, stored.muted_until);
                    self.amend_chat(account, chat, |c| c.muted_here = (c.muted, c.muted_until) == of);
                }
                return Err(e);
            }
            if kept_here {
                // For the network it may be no news.
                self.amend_chat(account, chat, |c| (c.muted, c.muted_until) = wanted);
            }
            if self.get_chat(account, chat).is_some_and(|c| (c.muted, c.muted_until) == (stored.muted, stored.muted_until)) {
                // It was so before: whoever asked hears of it all the same.
                self.tell_chat(account, chat);
            }
        } else {
            let changed = self.amend_chat(account, chat, |c| {
                // Against a mute of the network, that there is none is kept too.
                c.muted_here = until.is_some() || (c.muted != c.muted_here);
                (c.muted, c.muted_until) = wanted;
            });
            if changed.is_none() {
                self.tell_chat(account, chat);
            }
            self.mutes.notify_one();
        }
        if until.is_some() {
            self.withdraw(account, chat);
        }
        Ok(())
    }

    /// Changes a stored chat and tells everybody. Returns it as it is now, or
    /// nothing when it is unknown or stays as it was.
    pub(crate) fn amend_chat(&self, account: &str, chat: &str, change: impl FnOnce(&mut Chat)) -> Option<Chat> {
        let store = lock(&self.store);
        let stored = store.chat(account, chat).ok().flatten()?;
        let mut changed = stored.clone();
        change(&mut changed);
        if changed == stored {
            return None;
        }
        if let Err(e) = store.save_chat(&changed) {
            log::error!("[hub] saving chat: {e:#}");
            return None;
        }
        // With the store at hand: whoever changes it next tells of it after this.
        if !self.is_provisional(account) {
            self.emit(Event::Chat { chat: changed.clone() });
        }
        Some(changed)
    }

    /// Tells everybody of a chat as it is.
    pub(crate) fn tell_chat(&self, account: &str, chat: &str) {
        let store = lock(&self.store);
        if let Ok(Some(chat)) = store.chat(account, chat) {
            self.emit(Event::Chat { chat });
        }
    }

    /// Ends the mutes kept here whose time has passed. Returns when the next one
    /// is over.
    fn lift_ended_mutes(&self, now: Timestamp) -> Option<Timestamp> {
        let kept = lock(&self.store).mutes_kept_here().unwrap_or_else(|e| {
            log::error!("[hub] reading the mutes: {e:#}");
            Vec::new()
        });
        let mut next = None;
        for (account, chat, until) in kept {
            if until > now {
                next = Some(next.map_or(until, |next: Timestamp| next.min(until)));
                continue;
            }
            self.amend_chat(&account, &chat, |c| {
                // Unless it was muted again meanwhile.
                if c.muted_here && c.muted_until == Some(until) {
                    (c.muted, c.muted_until, c.muted_here) = (false, None, false);
                }
            });
        }
        next
    }

    async fn lift_mutes(self: Arc<Hub>) {
        loop {
            let changed = self.mutes.notified();
            match self.lift_ended_mutes(now_ms()) {
                Some(next) => {
                    let wait = Duration::from_millis((next - now_ms()).max(0) as u64).min(MUTES);
                    let _ = tokio::time::timeout(wait, changed).await;
                }
                None => changed.await,
            }
        }
    }

    /// The connected backends of the given networks.
    fn backends(&self, networks: &[Protocol]) -> Vec<BackendRef> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && networks.contains(&e.account.protocol))
            .filter_map(|e| e.backend.clone())
            .collect()
    }

    /// The accounts of a network that have a backend.
    fn connected_to(&self, network: Protocol) -> Vec<String> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.protocol == network && e.backend.is_some())
            .map(|e| e.account.id.clone())
            .collect()
    }

    /// The backends of a network's accounts that can take a copy from the
    /// sticker sync, and the accounts that cannot: those that have to be
    /// linked again, failed or are paused.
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
            && let Err(e) = backend.mark_played(chat, &stored.id).await
        {
            log::warn!("[hub] telling {account} that a message was listened to: {e:#}");
        }
        Ok(())
    }

    /// Deletes files and tells the interfaces, which then look at those of the
    /// messages they show.
    pub(crate) async fn delete_files(&self, work: impl FnOnce(&Hub, &Roots) -> Result<Removed> + Send + 'static) -> Result<Removed> {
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
            Request::ReconnectAccount { account } => {
                self.reconnect(&account)?;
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
                let message = self.send(&account, &chat, Content::Text { body }, reply_to)?;
                self.draft_has_left(&account, &chat, None);
                Reply::Sent { message }
            }
            Request::SendMedia { account, chat, media } => {
                let meta = std::fs::metadata(&media.path).map_err(|e| anyhow!("{}: {e}", media.path))?;
                let caption = media.caption.clone();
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
                let message = self.send_formatted(&account, &chat, content, media.entities, media.reply_to)?;
                if let Some(caption) = caption {
                    self.draft_has_left(&account, &chat, Some(&caption));
                }
                Reply::Sent { message }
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
                let message = self.name_of(&account, &chat, &message);
                self.backend(&account)?.react(&chat, &message, &emoji).await?;
                Reply::Ok
            }
            Request::MarkRead { account, chat } => {
                self.mark_read(&account, &chat).await?;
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
                let message = self.name_of(&account, &chat, &message);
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
            // The mentions of everybody are of `feature::LOOKS`.
            Request::SetChatMuted { account, chat, until, everyone: false } => {
                self.mute(&account, &chat, until).await?;
                Reply::Ok
            }
            Request::SetChatKeepMedia { account, chat, keep } => {
                let changed = {
                    let store = lock(&self.store);
                    let mut stored = store.chat(&account, &chat)?.ok_or_else(|| anyhow!(NO_CHAT))?;
                    stored.keep_media = keep;
                    store.save_chat(&stored)?;
                    stored
                };
                self.emit(Event::Chat { chat: changed });
                Reply::Ok
            }
            Request::SetChatPinned { account, chat, pinned } => {
                self.pin(&account, &chat, pinned).await?;
                Reply::Ok
            }
            Request::SetChatArchived { account, chat, archived } => {
                self.archive(&account, &chat, archived).await?;
                Reply::Ok
            }
            Request::DeleteChat { account, chat, for_everyone } => {
                self.delete_chat(&account, &chat, for_everyone).await?;
                Reply::Ok
            }
            Request::SetChatUnread { account, chat, unread } => {
                self.set_unread(&account, &chat, unread).await?;
                Reply::Ok
            }
            Request::ClearChat { account, chat, for_everyone, keep_starred } => {
                self.clear_chat(&account, &chat, for_everyone, keep_starred).await?;
                Reply::Ok
            }
            Request::LeaveChat { account, chat, delete } => {
                self.leave_chat(&account, &chat, delete).await?;
                Reply::Ok
            }
            Request::SetBlocked { account, user, blocked } => {
                self.set_blocked(&account, &user, blocked).await?;
                Reply::Ok
            }
            Request::Report { account, chat, messages, option, text, block, leave } => {
                let report = Report { messages, option, text, block, leave };
                Reply::Report { step: self.report(&account, &chat, report).await? }
            }
            Request::SetDraft { account, chat, text } => {
                self.set_draft(&account, &chat, text)?;
                Reply::Ok
            }
            Request::ListContacts { account, query } => Reply::Contacts { contacts: self.contacts(&account, query.as_deref()).await? },
            Request::StartChat { account, contact } => {
                Reply::Chat { chat: self.start_chat(&account, &contact).await?, message: None, pack: None, draft: None }
            }
            Request::CreateGroup { account, name, members } => {
                Reply::Chat { chat: self.create_group(&account, &name, &members).await?, message: None, pack: None, draft: None }
            }
            Request::ChatDetails { account, chat } => Reply::ChatDetails { details: self.chat_details(&account, &chat).await? },
            Request::Administer { account, chat, action } => {
                Reply::Admin { result: self.administer(&account, &chat, &action).await? }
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
                let network = network.or_else(|| self.protocol_of(&account)).ok_or_else(|| anyhow!(NO_ACCOUNT))?;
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
                self.sync_undo.store(true, Ordering::SeqCst);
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
            _ => Reply::Error { message: rules::NOT_SERVED.into() },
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
    pub(crate) fn follow_newest(store: &Store, account: &str, chat: &str) -> Option<Chat> {
        let before = store.chat(account, chat).ok().flatten()?;
        let mut c = before.clone();
        match store.newest_message(account, chat) {
            Ok(Some(m)) => set_last(store, &mut c, &m),
            _ => (c.preview, c.last_outgoing, c.last_status) = (String::new(), false, Delivery::Sent),
        }
        if c == before {
            return None;
        }
        let _ = store.save_chat(&c);
        Some(c)
    }

    /// Stores the message that `make` gives, if any, with the store as it finds
    /// it, and tells everybody. Returns it as it is stored, when that changed
    /// anything.
    fn upsert_one(&self, account: &str, notify: bool, from: Origin, make: impl FnOnce(&Store) -> Option<Message>) -> Option<Message> {
        let (hidden, keeps) = (self.is_provisional(account), self.keeps(account));
        let mut unused = Vec::new();
        let (message, chat, is_new) = {
            let store = lock(&self.store);
            let told = make(&store)?;
            let admitted = store.together(|store| self.admit(store, told, from, keeps, &mut unused)).unwrap_or_else(|e| {
                log::error!("[hub] saving message: {e:#}");
                Admit::Same
            });
            let is_new = matches!(admitted, Admit::New(_));
            let message = self.admitted(admitted)?;
            let mut chat = Self::chat_for(&store, &message);
            let known = store.chat(&message.account, &message.chat).ok().flatten();
            // The one it took the place of may have been the last, and later,
            // and any part of an album may be what the list says of it.
            if message.ts >= chat.last_ts || message.replaces.is_some() || message.album.is_some() {
                // Several messages may share the newest time, and this may be
                // a change to an earlier one of them: the store knows the last.
                let last = store.newest_message(&message.account, &message.chat).ok().flatten();
                set_last(&store, &mut chat, last.as_ref().unwrap_or(&message));
            }
            let is_news = known.as_ref() != Some(&chat);
            if is_news {
                let _ = store.save_chat(&chat);
            }
            // Told with the store at hand: whoever changes this message next
            // tells of it after this.
            if !hidden {
                if is_news {
                    self.emit(Event::Chat { chat: chat.clone() });
                }
                let replaced = message.replaces.iter().cloned().collect();
                self.tell_messages(&message.account, &message.chat, vec![message.clone()], replaced);
            }
            (message, chat, is_new)
        };
        self.drop_unused(unused);
        if !hidden {
            if notify && is_new {
                self.notify_of(&message, &chat);
            }
            self.fetch_by_itself(std::slice::from_ref(&message), false);
        }
        Some(message)
    }

    /// Raises a notification of a new message, unless it is on screen or not
    /// wanted.
    fn notify_of(&self, message: &Message, chat: &Chat) {
        if message.album.is_some() {
            // One tells of all its parts, which are still coming.
            return self.gather(message);
        }
        self.raise(message, chat, message.content.preview(), true);
    }

    /// Raises a notification that says `text` of a message, unless that is not
    /// wanted. One that only puts another right makes no sound.
    fn raise(&self, message: &Message, chat: &Chat, text: String, first: bool) -> bool {
        let focused = lock(&self.focus).as_ref().is_some_and(|(a, c)| *a == message.account && *c == message.chat);
        let answered = message.reply_to.as_ref().and_then(|id| self.get_message(&message.account, &message.chat, id));
        let (answers_me, now, mirrored) = (answered.is_some_and(|m| m.outgoing), now_ms(), self.is_mirrored(chat));
        let decide = |settings: &Settings| {
            rules::notify_decision(&Facts { message, chat, settings, now, focused, answers_me, mirrored })
        };
        if decide(&self.settings()).is_none() {
            return false;
        }
        let title = self.title_of(chat);
        // Decided with the settings at hand: if a switch is turned now, what it
        // withdraws is looked for after this.
        let settings = lock(&self.settings);
        let Some(shown) = decide(&settings) else { return false };
        let body = match chat.kind {
            _ if !shown.preview => String::new(),
            ChatKind::Direct => text,
            _ => format!("{}: {text}", message.sender_name),
        };
        self.note(Note::Message {
            source: shown.source,
            account: message.account.clone(),
            chat: message.chat.clone(),
            title,
            body,
            icon: chat.avatar.clone(),
            sound: shown.sound && first,
        });
        true
    }

    /// The name of a chat for a notification, after that of its network when
    /// there are chats of more than one.
    fn title_of(&self, chat: &Chat) -> String {
        let known = lock(&self.store).networks().unwrap_or_default();
        let linked: HashMap<String, Protocol> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional)
            .map(|e| (e.account.id.clone(), e.account.protocol))
            .collect();
        let network_of = |account: &str, network: Option<String>| {
            Some(effective_network(*linked.get(account)?, &Chat { network, ..Chat::default() }))
        };
        let networks: HashSet<String> = known.into_iter().filter_map(|(account, network)| network_of(&account, network)).collect();
        match network_of(&chat.account, chat.network.clone()) {
            Some(network) if networks.len() > 1 => format!("{} · {}", display_name(&network), chat.name),
            _ => chat.name.clone(),
        }
    }

    /// Ends what is left of the calls of an account whose connection is gone.
    fn end_calls_of(&self, account: &str) {
        let left: Vec<CallInfo> = lock(&self.calls).values().filter(|call| call.account == account).cloned().collect();
        for call in left {
            self.call(CallInfo { state: CallState::Ended { reason: "connection_lost".into() }, ..call });
        }
    }

    /// Changes the state of an account, and what follows from it.
    fn set_state(&self, account: &str, state: AccountState) {
        let online = state == AccountState::Online;
        let was_online = self.is_online(account);
        self.update_able(account, |a| a.state = state);
        if online != was_online {
            self.account_moved(account, online);
        }
        if online {
            // A network just became reachable for the sticker sync.
            self.sync_kick.notify_one();
            self.tell_failed_drafts(account);
        }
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
        #[cfg(not(all(feature = "matrix", feature = "whatsapp", feature = "telegram")))]
        _ if demo_linking::is_wanted() => demo_linking::login(ctx, start).await,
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
        #[cfg(not(all(feature = "matrix", feature = "whatsapp", feature = "telegram")))]
        _ if demo_linking::is_wanted() && demo_linking::is_linked(&host, account) => demo::restore(host, account).await,
        #[allow(unreachable_patterns)]
        other => bail!("this build has no {} support", other.as_str()),
    }
}

impl Host for Hub {
    fn account_state(&self, account: &str, state: AccountState) {
        let parting = lock(&self.accounts).iter().any(|e| {
            e.account.id == account && (e.link.parting.load(Ordering::Relaxed) || !lock(&e.link.left).is_empty())
        });
        // A connection that is given up has nothing more to say of it, and a
        // paused account is offline whatever its last one says.
        if !parting && !self.is_paused(account) {
            self.set_state(account, state);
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
        // Which of these its network keeps: the others are of this device.
        let (marks, drafts, locks) = {
            let accounts = lock(&self.accounts);
            let entry = accounts.iter().find(|e| e.account.id == chat.account);
            // There is no request for it here, and still it is the network's.
            let caps = chat.caps.as_ref().or(entry.map(|e| &e.can));
            let locks = caps.is_some_and(|caps| caps.iter().any(|name| name == cap::CHAT_LOCK));
            chat.caps = chat.caps.take().map(|caps| caps_among(CAPS, caps));
            let keeps = |name| entry.is_some_and(|e| rules::may(&e.account, &chat, name));
            (keeps(cap::CHAT_UNREAD), keeps(cap::CHAT_DRAFT), locks)
        };
        let replaces = chat.replaces.take().filter(|old| *old != chat.id);
        let (changed, stale) = {
            let store = lock(&self.store);
            let old = store.chat(&chat.account, &chat.id).ok().flatten();
            if let Some(old) = &old {
                keep_own_of_chat(&mut chat, old, now_ms());
                if !marks {
                    chat.marked_unread = old.marked_unread;
                }
                if !locks {
                    chat.locked = old.locked;
                }
                // The newest hand on the keyboard wins until the network knows.
                if !drafts || self.is_untold(&chat.account, &chat.id) {
                    chat.draft = old.draft.clone();
                }
                if chat.last_ts < old.last_ts {
                    chat.last_ts = old.last_ts;
                    chat.preview = old.preview.clone();
                } else if chat.preview.is_empty() {
                    chat.preview = old.preview.clone();
                }
                if old.membership != Membership::Member
                    && chat.membership == Membership::Member
                    && let Err(e) = store.reopen(&chat.account, &chat.id)
                {
                    log::error!("[hub] showing the history of a chat again: {e:#}");
                }
            }
            let goes_on = replaces.filter(|was| matches!(store.chat(&chat.account, was), Ok(Some(_))));
            if old.as_ref() == Some(&chat) && goes_on.is_none() {
                return;
            }
            if let Err(e) = store.save_chat(&chat) {
                log::error!("[hub] saving chat: {e:#}");
                return;
            }
            if let Some(was) = goes_on {
                // It is told once everything of that one is in it.
                self.rename_soon(&chat.account, &was, &chat.id);
                return;
            }
            let now = now_ms();
            let read = chat.unread == 0 && old.as_ref().is_some_and(|o| o.unread > 0);
            let muted = rules::is_muted(&chat, now) && !old.is_some_and(|o| rules::is_muted(&o, now));
            (chat.clone(), read || muted)
        };
        if stale {
            // Read, or muted, on another device: the notification goes.
            self.withdraw(&changed.account, &changed.id);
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
        lock(&self.drafts).remove(&(account.to_string(), chat.to_string()));
        if let Err(e) = lock(&self.store).delete_chat(account, chat) {
            log::error!("[hub] deleting chat: {e:#}");
        }
        self.withdraw(account, chat);
        self.emit(Event::ChatRemoved { account: account.to_string(), chat: chat.to_string() });
    }

    fn upsert_message(&self, message: Message, notify: bool) {
        let account = message.account.clone();
        self.upsert_one(&account, notify, Origin::Backend, |_| Some(message));
    }

    fn upsert_messages(&self, messages: Vec<Message>) {
        if messages.is_empty() {
            return;
        }
        let accounts: HashSet<String> = messages.iter().map(|m| m.account.clone()).collect();
        let about: HashMap<String, (bool, Keeps)> =
            accounts.into_iter().map(|a| (a.clone(), (self.is_provisional(&a), self.keeps(&a)))).collect();
        let (mut shown, mut unused) = (Vec::new(), Vec::new());
        {
            let store = lock(&self.store);
            let admitted = store.together(|store| {
                let admit = |m: Message| {
                    let keeps = about[&m.account].1;
                    self.admit(store, m, Origin::Backend, keeps, &mut unused)
                };
                messages.into_iter().map(admit).collect::<Result<Vec<_>>>()
            });
            let admitted = match admitted {
                Ok(admitted) => admitted,
                Err(e) => {
                    log::error!("[hub] saving history: {e:#}");
                    return;
                }
            };
            let mut by_chat: HashMap<(String, String), Vec<Message>> = HashMap::new();
            for mut m in admitted.into_iter().filter_map(|one| self.admitted(one)) {
                let batch = by_chat.entry((m.account.clone(), m.chat.clone())).or_default();
                // Of one that came twice what it is in the end is told.
                if let Some(at) = batch.iter().position(|earlier| earlier.id == m.id) {
                    m.replaces = m.replaces.or(batch.remove(at).replaces);
                }
                batch.push(m);
            }
            for ((account, chat), mut batch) in by_chat {
                if store.chat(&account, &chat).ok().flatten().is_none() {
                    let _ = store.save_chat(&Self::chat_for(&store, &batch[0]));
                }
                let changed = Self::follow_newest(&store, &account, &chat);
                if about[&account].0 {
                    continue;
                }
                if let Some(chat) = changed {
                    self.emit(Event::Chat { chat });
                }
                let replaced = batch.iter().filter_map(|m| m.replaces.clone()).collect();
                batch.sort_by_key(|m| (m.ts, m.order));
                let mut skip = batch.len().saturating_sub(EVENT_BATCH);
                // Clients page the rest by the time of the oldest message they
                // have: messages of one time go together, and so does an album.
                let belong = |a: &Message, b: &Message| a.ts == b.ts || (a.album.is_some() && a.album == b.album);
                while skip > 0 && belong(&batch[skip - 1], &batch[skip]) {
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
        self.drop_unused(unused);
        for messages in shown {
            self.fetch_by_itself(&messages, true);
        }
    }

    fn get_message(&self, account: &str, chat: &str, id: &str) -> Option<Message> {
        lock(&self.store).message_called(account, chat, id).ok().flatten()
    }

    fn remove_message(&self, account: &str, chat: &str, id: &str) {
        let other = lock(&self.store).alias(account, chat, id).ok().flatten();
        if let Some(other) = other {
            // One of its names went, and it stays under the other.
            log::debug!("[hub] {account}/{chat}: {id} is another name of {other}, which stays");
            return;
        }
        self.take_away(account, chat, id, false);
    }

    fn keeps_identity(&self) -> bool {
        true
    }

    fn alias_message(&self, account: &str, chat: &str, alias: &str, id: &str) {
        self.fold(account, chat, alias, id);
    }

    fn rename_chat(&self, account: &str, old: &str, new: &str, message_prefix: Option<&str>) {
        self.rename(account, old, new, message_prefix);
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
        let is_first = {
            let mut calls = lock(&self.calls);
            if ended {
                calls.remove(&call.id);
                false
            } else {
                calls.insert(call.id.clone(), call.clone()).is_none() && calls.len() == 1
            }
        };
        if ended || call.state != CallState::Ringing {
            self.note(Note::ClearCall { call: call.id.clone() });
        } else if is_first {
            // One that comes during another does not get in its way: it goes on
            // ringing on the user's other devices. As with messages, the
            // settings are at hand until it is on its way to be shown.
            let settings = lock(&self.settings);
            if (Source::Call { account: call.account.clone() }).allowed(&settings) {
                self.note(Note::IncomingCall { call: Box::new(call.clone()) });
            }
        }
        self.emit(Event::Call { call });
        if ended {
            self.presence.look_again();
        }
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
    use crate::idle;
    use crate::network::tests::network;
    use crate::notify;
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
        pub(crate) features: Mutex<Features>,
        pub(crate) caps: Mutex<Vec<String>>,
        /// What it is asked for about a chat or its people fails when it is
        /// noted like this.
        pub(crate) fails: Mutex<Option<&'static str>>,
        /// What it asks before a report is done, the last first.
        pub(crate) steps: Mutex<Vec<ReportStep>>,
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
        pub(crate) given: Mutex<Vec<(Outgoing, SendOptions)>>,
        /// The chats that was for.
        pub(crate) chats: Mutex<Vec<String>>,
        /// The settings it was told of.
        settings: Mutex<Vec<Settings>>,
        /// Why it does not mute a chat.
        mutes_nothing: Option<&'static str>,
        /// It logs out only while it is connected.
        needs_connection: bool,
        /// How long it takes to disconnect.
        parting: Duration,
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
        pub(crate) fn that_waits() -> Self {
            Fake { holds_texts: true, ..Fake::with_uploads() }
        }

        /// The messages whose files are being sent.
        pub(crate) fn sending(&self) -> Vec<String> {
            lock(self.uploads.as_ref().unwrap()).iter().filter(|(_, a)| !a.is_closed()).map(|(id, _)| id.clone()).collect()
        }

        /// Ends an upload.
        pub(crate) fn answer(&self, id: &str, result: Result<String>) {
            let mut uploads = lock(self.uploads.as_ref().unwrap());
            let at = uploads.iter().position(|(message, a)| message == id && !a.is_closed()).expect(id);
            let _ = uploads.remove(at).1.send(result);
        }

        fn note(&self, what: &str) {
            lock(&self.asked).push(what.to_string());
        }

        fn act(&self, what: String) -> Result<()> {
            self.note(&what);
            if lock(&self.fails).is_some_and(|fails| what.starts_with(fails)) { bail!("not now") } else { Ok(()) }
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
            tokio::time::sleep(self.parting).await;
            self.note("disconnect");
        }

        async fn logout(&self) -> Result<()> {
            if self.needs_connection && !self.asked().iter().any(|asked| asked == "connect") {
                bail!("the fake account is not connected");
            }
            self.note("logout");
            Ok(())
        }

        async fn set_muted(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
            self.note(&format!("mute {chat} {until:?}"));
            self.mutes_nothing.map_or(Ok(()), |why| Err(anyhow!(why)))
        }

        async fn set_pinned(&self, chat: &str, pinned: bool) -> Result<()> {
            self.act(format!("pin {chat} {pinned}"))
        }

        async fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
            self.act(format!("archive {chat} {archived}"))
        }

        async fn set_unread(&self, chat: &str, unread: bool) -> Result<()> {
            self.act(format!("unread {chat} {unread}"))
        }

        async fn delete_chat(&self, chat: &str) -> Result<()> {
            self.act(format!("drop {chat}"))
        }

        async fn delete_chat_for_everyone(&self, chat: &str) -> Result<()> {
            self.act(format!("drop {chat} for everyone"))
        }

        async fn clear_chat(&self, chat: &str, for_everyone: bool, keep_starred: bool) -> Result<()> {
            self.act(format!("clear {chat} {for_everyone} {keep_starred}"))
        }

        async fn leave_chat(&self, chat: &str, delete: bool) -> Result<()> {
            self.act(format!("leave {chat} {delete}"))
        }

        async fn set_blocked(&self, user: &str, blocked: bool) -> Result<()> {
            self.act(format!("block {user} {blocked}"))
        }

        async fn report(&self, chat: &str, messages: &[String], option: Option<&str>, _text: Option<&str>) -> Result<ReportStep> {
            self.act(format!("report {chat} {messages:?} {option:?}"))?;
            Ok(lock(&self.steps).pop().unwrap_or(ReportStep { done: true, ..Default::default() }))
        }

        async fn set_draft(&self, chat: &str, text: Option<&str>) -> Result<()> {
            self.act(format!("draft {chat} {text:?}"))
        }

        async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
            self.act(format!("contacts {query:?}"))?;
            Ok((0..600).map(|n| Contact { id: n.to_string(), ..Default::default() }).collect())
        }

        async fn start_chat(&self, contact: &str) -> Result<String> {
            self.act(format!("start {contact}"))?;
            Ok(contact.to_string())
        }

        async fn create_group(&self, name: &str, members: &[String]) -> Result<String> {
            self.act(format!("group {name} {members:?}"))?;
            Ok("c".to_string())
        }

        async fn chat_details(&self, chat: &str) -> Result<ChatDetails> {
            self.act(format!("details {chat}"))?;
            Ok(ChatDetails { topic: Some("a topic".into()), ..Default::default() })
        }

        async fn administer(&self, chat: &str, _action: &AdminAction) -> Result<AdminResult> {
            self.act(format!("administer {chat}"))?;
            Ok(AdminResult { refused: vec![("u".into(), "why".into())], ..Default::default() })
        }

        async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
            lock(&self.given).push((item.clone(), options.clone()));
            lock(&self.chats).push(chat.to_string());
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

        async fn watch(&self, chat: Option<&str>) {
            self.note(&format!("watch {}", chat.unwrap_or("nothing")));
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
            lock(&self.settings).push(settings.clone());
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

    pub(crate) fn hub_and_notes(name: &str) -> (Arc<Hub>, mpsc::UnboundedReceiver<Note>, Folder) {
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
        let can = backend.as_ref().map(|b| b.caps()).unwrap_or_default();
        let new = Account { state: AccountState::Online, calls: false, ..new_account(id, protocol) };
        let account = Account { label: id.to_string(), features, caps: caps_among(CAPS, can.clone()), ..new };
        lock(&hub.accounts).push(Entry { can, backend: backend.map(|b| b as BackendRef), ..Entry::new(account, false) });
    }

    pub(crate) fn set_state(hub: &Hub, id: &str, state: AccountState) {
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

    pub(crate) fn text(body: &str) -> Content {
        Content::Text { body: body.to_string() }
    }

    /// Stores a message as if the hub had made it: only that may have an id of
    /// this device.
    pub(crate) fn seed(hub: &Hub, message: Message) {
        let account = message.account.clone();
        hub.upsert_one(&account, false, Origin::Hub, |_| Some(message));
    }

    /// What is stored of a message under exactly that id.
    pub(crate) fn row(hub: &Hub, chat: &str, id: &str) -> Option<Message> {
        lock(&hub.store).message("demo-1", chat, id).unwrap()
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
        assert!(std::iter::from_fn(|| raised.try_recv().ok()).any(|note| matches!(note, Note::IncomingCall { .. })));
    }

    /// The notes of messages so far.
    fn raised_of(notes: &mut mpsc::UnboundedReceiver<Note>) -> Vec<(String, String, bool)> {
        std::iter::from_fn(|| notes.try_recv().ok())
            .filter_map(|note| match note {
                Note::Message { title, body, sound, .. } => Some((title, body, sound)),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_group_notifies_of_what_the_user_wants() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("groups");
        link(&hub, "demo-1", Protocol::Demo, None);
        let family = Chat { account: "demo-1".into(), id: "c".into(), name: "Family".into(), ..Default::default() };
        hub.upsert_chat(Chat { kind: ChatKind::Group, ..family });
        hub.upsert_message(Message { outgoing: true, ..message("mine", 1, text("who comes?")) }, false);
        hub.upsert_message(message("theirs", 2, text("where?")), false);
        let answer = |id: &str, to: &str| Message { reply_to: Some(to.into()), ..message(id, 3, text(id)) };
        let mut next = 0;
        let mut arrive = || {
            next += 1;
            hub.upsert_message(message(&format!("plain {next}"), 3, text("plain")), true);
            hub.upsert_message(Message { mention: true, ..message(&format!("mention {next}"), 3, text("mention")) }, true);
            hub.upsert_message(Message { content: text("answer"), ..answer(&format!("answer {next}"), "mine") }, true);
            hub.upsert_message(Message { content: text("other answer"), ..answer(&format!("other {next}"), "theirs") }, true);
            hub.upsert_message(answer(&format!("lost {next}"), "nowhere"), true);
            raised_of(&mut notes).into_iter().map(|(_, body, _)| body).collect::<Vec<_>>()
        };
        assert_eq!(arrive(), ["S: plain", "S: mention", "S: answer", "S: other answer", "S: lost 1"]);
        set(&hub, json!({"notifications": {"groups": "mentions"}})).await.unwrap();
        assert_eq!(arrive(), ["S: mention", "S: answer"]);
        set(&hub, json!({"notifications": {"groups": "none"}})).await.unwrap();
        assert!(arrive().is_empty());
        set(&hub, json!({"notifications": {"groups": "all", "accounts": {"demo-1": false}}})).await.unwrap();
        assert!(arrive().is_empty());
        set(&hub, json!({"notifications": {"accounts": {"demo-1": true}}})).await.unwrap();
        assert_eq!(arrive().len(), 5);
        set(&hub, json!({"notifications": {"sound": false}})).await.unwrap();
        hub.upsert_message(message("silent", 9, text("x")), true);
        assert_eq!(raised_of(&mut notes), [("Family".to_string(), "S: x".to_string(), false)]);
    }

    #[tokio::test]
    async fn the_title_names_the_network_when_there_are_several() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("title");
        link(&hub, "demo-1", Protocol::Demo, None);
        let chat = |account: &str, id: &str, network: Option<&str>| Chat {
            account: account.into(),
            id: id.into(),
            name: "Ana".into(),
            network: network.map(str::to_string),
            ..Default::default()
        };
        let mut next = 0;
        let mut title = |account: &str, chat: &str| {
            next += 1;
            let message = Message { account: account.into(), chat: chat.into(), ..message(&format!("m{next}"), 1, text("x")) };
            hub.upsert_message(message, true);
            raised_of(&mut notes).remove(0).0
        };
        hub.upsert_chat(chat("demo-1", "c", Some("whatsapp")));
        hub.upsert_chat(chat("demo-1", "d", Some("whatsapp")));
        assert_eq!(title("demo-1", "c"), "Ana");
        // Of an account that is still being linked, nothing is shown yet.
        lock(&hub.accounts).push(Entry::new(new_account("telegram-1", Protocol::Telegram), true));
        hub.upsert_chat(chat("telegram-1", "t", None));
        assert_eq!(title("demo-1", "c"), "Ana");
        lock(&hub.accounts)[1].provisional = false;
        assert_eq!((title("demo-1", "c"), title("telegram-1", "t")), ("WhatsApp · Ana".into(), "Telegram · Ana".into()));
        // One network, by way of two accounts, is one.
        link(&hub, "whatsapp-1", Protocol::Whatsapp, None);
        hub.upsert_chat(chat("whatsapp-1", "w", None));
        lock(&hub.accounts).remove(1);
        lock(&hub.store).delete_account("telegram-1").unwrap();
        assert_eq!((title("demo-1", "c"), title("whatsapp-1", "w")), ("Ana".into(), "Ana".into()));
    }

    #[tokio::test]
    async fn a_silenced_call_reaches_the_interfaces_alone() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("calls");
        link(&hub, "demo-1", Protocol::Demo, None);
        let mut events = hub.subscribe();
        let mut rings = |id: &str, state: CallState| {
            hub.call(CallInfo { id: id.into(), account: "demo-1".into(), chat: "c".into(), state, ..Default::default() });
            let calls = told(&mut events, |e| match e {
                Event::Call { call } => Some(call.id),
                Event::OpenChat { chat, .. } => panic!("{chat}"),
                _ => None,
            });
            assert_eq!(calls, [id]);
            std::iter::from_fn(|| notes.try_recv().ok()).any(|note| matches!(note, Note::IncomingCall { call } if call.id == id))
        };
        let ended = || CallState::Ended { reason: "hangup".into() };
        assert!(rings("one", CallState::Ringing));
        // The same call again, and another one while it lasts.
        assert!(!rings("one", CallState::Ringing));
        assert!(!rings("two", CallState::Ringing));
        assert!(!rings("one", CallState::Active));
        assert!(!rings("two", ended()) && !rings("three", CallState::Ringing) && !rings("three", ended()));
        assert!(!rings("one", ended()) && rings("four", CallState::Ringing) && !rings("four", ended()));

        for (off, on) in [
            (json!({"notifications": {"calls": false}}), json!({"notifications": {"calls": true}})),
            (json!({"notifications": {"accounts": {"demo-1": false}}}), json!({"notifications": {"accounts": null}})),
        ] {
            set(&hub, off).await.unwrap();
            assert!(!rings("silent", CallState::Ringing) && !rings("silent", ended()));
            set(&hub, on).await.unwrap();
            assert!(rings("loud", CallState::Ringing) && !rings("loud", ended()));
        }
        set(&hub, json!({"notifications": {"enabled": false}})).await.unwrap();
        assert!(rings("still", CallState::Ringing));
    }

    fn mute(chat: &str, until: Option<Timestamp>) -> Request {
        Request::SetChatMuted { account: "demo-1".into(), chat: chat.into(), until, everyone: false }
    }

    #[tokio::test]
    async fn a_chat_is_muted_here_when_its_network_cannot() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("mute-here");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let theirs = || Chat { account: "demo-1".into(), id: "c".into(), name: "Ana".into(), ..Default::default() };
        hub.upsert_chat(theirs());
        let mut events = hub.subscribe();
        let state = || hub.get_chat("demo-1", "c").map(|c| (c.muted, c.muted_until, c.muted_here)).unwrap();
        let mut notifies = |id: &str| {
            hub.upsert_message(message(id, 1, text("x")), true);
            !raised_of(&mut notes).is_empty()
        };
        let ask = async |until| assert!(matches!(hub.handle(mute("c", until)).await, Reply::Ok));
        assert!(notifies("m1"));

        ask(Some(0)).await;
        assert_eq!(state(), (true, None, true));
        assert!(!notifies("m2"));
        let told = told_chats(&mut events);
        assert!(told.iter().any(|c| c.muted) && fake.asked().is_empty());
        // The network, which does not know, does not take it away.
        hub.upsert_chat(theirs());
        assert_eq!(state(), (true, None, true));
        ask(None).await;
        assert_eq!(state(), (false, None, false));
        assert!(notifies("m3"));

        // With an end, which comes whether or not anybody takes it away.
        let soon = now_ms() + 60;
        ask(Some(soon)).await;
        assert_eq!(state(), (true, Some(soon), true));
        assert!(!notifies("m4"));
        assert_eq!(hub.lift_ended_mutes(soon - 1), Some(soon));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(state().0 && notifies("m5"));
        told_chats(&mut events);
        assert_eq!(hub.lift_ended_mutes(soon), None);
        assert_eq!(state(), (false, None, false));
        assert_eq!(told_chats(&mut events).len(), 1);
        // One that is over before it begins is none.
        ask(Some(1000)).await;
        assert_eq!(state(), (false, None, false));
        // Whoever asks hears of it, also when nothing changes.
        assert_eq!(told_chats(&mut events).len(), 1);

        // Against the network's own mute, that there is none is kept as well.
        hub.upsert_chat(Chat { muted: true, ..theirs() });
        ask(None).await;
        assert_eq!(state(), (false, None, true));
        hub.upsert_chat(Chat { muted: true, unread: 1, ..theirs() });
        assert!(!state().0 && notifies("m6"));

        let everyone = Request::SetChatMuted { account: "demo-1".into(), chat: "c".into(), until: Some(0), everyone: true };
        for wrong in [mute("nobody", Some(0)), everyone] {
            assert!(matches!(hub.handle(wrong).await, Reply::Error { .. }));
        }
    }

    #[tokio::test]
    async fn the_mutes_kept_here_end_by_themselves() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("mute-ends");
        link(&hub, "demo-1", Protocol::Demo, Some(Arc::new(Fake::default())));
        for chat in ["a", "b", "c"] {
            hub.upsert_chat(Chat { account: "demo-1".into(), id: chat.into(), ..Default::default() });
        }
        let muted = |chat: &str| hub.get_chat("demo-1", chat).unwrap().muted;
        // One ended while the service was not running.
        hub.amend_chat("demo-1", "a", |c| (c.muted, c.muted_until, c.muted_here) = (true, Some(1000), true)).unwrap();
        tokio::spawn(hub.clone().lift_mutes());
        until("the old mute to end", || !muted("a")).await;
        let now = now_ms();
        hub.handle(mute("b", Some(now + 60_000))).await;
        hub.handle(mute("a", Some(now + 80))).await;
        hub.handle(mute("c", Some(0))).await;
        assert!(muted("a") && muted("b") && muted("c"));
        until("the new mute to end", || !muted("a")).await;
        assert!(now_ms() >= now + 80 && muted("b") && muted("c"));
    }

    #[tokio::test]
    async fn a_network_that_can_mutes_the_chat_itself() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("mute-there");
        let features = || Mutex::new(Features { mute: true, ..Features::default() });
        let fake = Arc::new(Fake { features: features(), ..Fake::default() });
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        let chat = |muted| Chat { account: "demo-1".into(), id: "c".into(), muted, ..Default::default() };
        hub.upsert_chat(chat(false));
        // From before the network could.
        hub.amend_chat("demo-1", "c", |c| (c.muted, c.muted_here) = (true, true)).unwrap();
        std::iter::from_fn(|| notes.try_recv().ok()).for_each(drop);
        let until = now_ms() + 60_000;
        for (asked, given) in [(None, None), (Some(0), Some(0)), (Some(-1), Some(0)), (Some(until), Some(until)), (Some(5), None)] {
            assert!(matches!(hub.handle(mute("c", asked)).await, Reply::Ok));
            assert_eq!(fake.asked().pop().unwrap(), format!("mute c {given:?}"));
            let withdrawn = std::iter::from_fn(|| notes.try_recv().ok()).any(|note| matches!(note, Note::Clear { .. }));
            assert_eq!(withdrawn, given.is_some());
        }
        // Nothing is kept here: what the network tells is what holds.
        let left = hub.get_chat("demo-1", "c").unwrap();
        assert!(!left.muted_here && !left.muted);
        hub.upsert_chat(chat(true));
        assert!(matches!(notes.try_recv(), Ok(Note::Clear { .. })));
        hub.upsert_chat(chat(false));
        assert!(!hub.get_chat("demo-1", "c").unwrap().muted);

        let refusing = Arc::new(Fake { features: features(), mutes_nothing: Some("not now"), ..Fake::default() });
        lock(&hub.accounts)[0].backend = Some(refusing);
        hub.amend_chat("demo-1", "c", |c| (c.muted, c.muted_here) = (true, true)).unwrap();
        let Reply::Error { message } = hub.handle(mute("c", None)).await else { panic!() };
        let kept = hub.get_chat("demo-1", "c").unwrap();
        assert!(message == "not now" && kept.muted && kept.muted_here);
    }

    fn state_of(hub: &Hub, account: &str) -> AccountState {
        lock(&hub.accounts).iter().find(|e| e.account.id == account).unwrap().account.state.clone()
    }

    fn connect(account: &str, on: bool) -> serde_json::Value {
        json!({"accounts": {"connect": {account: on}}})
    }

    async fn refusal(hub: &Hub, request: Request) -> String {
        match hub.handle(request).await {
            Reply::Error { message } => message,
            other => panic!("{other:?}"),
        }
    }

    fn greeting(account: &str) -> Request {
        Request::SendText { account: account.into(), chat: "ana".into(), body: "hello".into(), reply_to: None }
    }

    #[tokio::test]
    async fn a_paused_account_stays_disconnected() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("pause");
        let account = login(&hub).await;
        until("the account to be Online", || hub.is_online(&account)).await;
        let fake = Arc::new(Fake::default());
        lock(&hub.accounts)[0].backend = Some(fake.clone());
        hub.upsert_message(Message { chat: "ana".into(), ..message("m1", now_ms(), text("x")) }, true);
        hub.call(CallInfo { id: "call".into(), account: account.clone(), state: CallState::Active, ..Default::default() });
        std::iter::from_fn(|| notes.try_recv().ok()).for_each(drop);

        let mut events = hub.subscribe();
        set(&hub, connect(&account, false)).await.unwrap();
        // Before the settings are answered, whatever its network takes.
        assert_eq!(state_of(&hub, &account), AccountState::Offline);
        assert!(matches!(notes.try_recv(), Ok(Note::Recheck { settings }) if !settings.connects("demo-1")));
        until("the connection to end", || fake.asked().contains(&"disconnect".to_string())).await;
        until("its call to end", || lock(&hub.calls).is_empty()).await;
        assert!(told_accounts(&mut events).iter().all(|a| a.state == AccountState::Offline));
        // What it still says changes nothing, and what it brings is silent.
        hub.account_state(&account, AccountState::Online);
        assert_eq!(state_of(&hub, &account), AccountState::Offline);
        hub.upsert_message(Message { chat: "ana".into(), ..message("m2", now_ms(), text("x")) }, true);
        assert!(raised_of(&mut notes).is_empty());

        // Its history can be read, and nothing can be sent.
        let page = Request::GetMessages { account: account.clone(), chat: "ana".into(), before: None, limit: 5 };
        assert!(matches!(hub.handle(page).await, Reply::Messages { messages, .. } if !messages.is_empty()));
        assert!(matches!(hub.handle(Request::MarkRead { account: account.clone(), chat: "ana".into() }).await, Reply::Ok));
        assert_eq!(hub.get_chat(&account, "ana").unwrap().unread, 0);
        assert_eq!(refusal(&hub, greeting(&account)).await, PAUSED);
        assert_eq!(refusal(&hub, Request::ReconnectAccount { account: account.clone() }).await, PAUSED);
        let fetch = Request::FetchMedia { account: account.clone(), chat: "ana".into(), message: "m2".into(), part: MediaPart::default() };
        assert!(matches!(hub.handle(fetch).await, Reply::Error { .. }));
        assert_eq!(fake.asked(), ["disconnect"]);

        // Another change does not wake it.
        set(&hub, json!({"playback": {"speed": 200}})).await.unwrap();
        assert_eq!((fake.asked().len(), state_of(&hub, &account)), (1, AccountState::Offline));
        set(&hub, connect(&account, true)).await.unwrap();
        assert_ne!(state_of(&hub, &account), AccountState::Offline);
        until("the account to be Online", || hub.is_online(&account)).await;
        assert!(matches!(hub.handle(greeting(&account)).await, Reply::Sent { .. }));
    }

    #[tokio::test]
    async fn a_paused_account_is_not_restored() {
        let _guard = lock(&ENV);
        let dir = scratch("paused-start");
        let start = || {
            let (notes, _) = mpsc::unbounded_channel();
            let store = Store::open(&dir.join("test.db")).unwrap();
            Hub::new(store, notes, settings_in(&dir), network(None), Transfers::new(), no_converter())
        };
        let hub = start();
        let (first, second) = (login(&hub).await, login(&hub).await);
        set(&hub, connect(&first, false)).await.unwrap();
        let link = lock(&hub.accounts)[0].link.clone();
        until("the connection to end", || lock(&link.left).is_empty()).await;
        drop(hub);

        let hub = start();
        let mut events = hub.subscribe();
        hub.start();
        assert_eq!(state_of(&hub, &first), AccountState::Offline);
        until("the other account to be Online", || hub.is_online(&second)).await;
        assert_eq!(refusal(&hub, greeting(&first)).await, PAUSED);
        assert!(lock(&hub.accounts)[0].backend.is_none());
        assert!(told_accounts(&mut events).iter().all(|a| a.id != first));
        set(&hub, connect(&first, true)).await.unwrap();
        until("the account to be Online", || hub.is_online(&first)).await;
    }

    #[tokio::test]
    async fn an_account_is_connected_anew() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("anew");
        let account = login(&hub).await;
        until("the account to be Online", || hub.is_online(&account)).await;
        let old = Arc::new(Fake { slow: Duration::from_millis(1), ..Fake::default() });
        lock(&hub.accounts)[0].backend = Some(old.clone());
        let anew = |account: &str| Request::ReconnectAccount { account: account.into() };
        let mut events = hub.subscribe();
        assert!(matches!(hub.handle(anew(&account)).await, Reply::Ok));
        assert_eq!(state_of(&hub, &account), AccountState::Connecting);
        // What is sent meanwhile is refused, as for any account that is not
        // connected.
        assert!(refusal(&hub, greeting(&account)).await.contains("not connected"));
        until("the account to be Online", || hub.is_online(&account)).await;
        assert_eq!(old.asked(), ["disconnect"]);
        let mut states: Vec<_> = told_accounts(&mut events).into_iter().map(|a| a.state).collect();
        states.dedup();
        assert_eq!(states, [AccountState::Connecting, AccountState::Online]);
        // Twice at once is once after the other.
        for _ in 0..2 {
            assert!(matches!(hub.handle(anew(&account)).await, Reply::Ok));
        }
        until("the account to be Online", || hub.is_online(&account)).await;
        assert_eq!(refusal(&hub, anew("demo-9")).await, "no such account");
    }

    #[tokio::test]
    async fn what_waits_to_leave_finds_the_new_connection() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("leave-anew");
        hub.upsert_chat(Chat { account: "demo-1".into(), id: "ana".into(), ..Default::default() });
        let send = async |body: &str| {
            let text = Request::SendText { account: "demo-1".into(), chat: "ana".into(), body: body.into(), reply_to: None };
            match hub.handle(text).await {
                Reply::Sent { message } => message,
                other => panic!("{other:?}"),
            }
        };
        let (first, second) = (send("one").await, send("two").await);
        until("the first to leave", || fake.sending() == [first.id.clone()]).await;
        let link = lock(&hub.accounts)[0].link.clone();
        let turn = link.turn.lock().await;
        let _old = lock(&hub.accounts)[0].backend.take();
        fake.answer(&first.id, Ok("sent-one".into()));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let new = Arc::new(Fake::that_waits());
        lock(&hub.accounts)[0].backend = Some(new.clone());
        drop(turn);
        until("the second to leave", || new.sending() == [second.id.clone()]).await;
        new.answer(&second.id, Ok("sent-two".into()));
        all_sent(&hub).await;

        // One that waits while its account is paused says so.
        let (third, fourth) = (send("three").await, send("four").await);
        until("the third to leave", || new.sending() == [third.id.clone()]).await;
        set(&hub, connect("demo-1", false)).await.unwrap();
        new.answer(&third.id, Ok("sent-three".into()));
        all_sent(&hub).await;
        let failed = hub.get_message("demo-1", "ana", &fourth.id).unwrap();
        assert_eq!((failed.status, failed.error.as_deref()), (Delivery::Failed, Some(PAUSED)));
        assert_eq!(failed.send.unwrap().code, fail::OFFLINE);
    }

    #[tokio::test]
    async fn the_service_ends_what_it_is_at_first() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("idle-busy");
        let patience = Duration::from_millis(100);
        let ends = async |after| tokio::time::timeout(after, idle::until_unused(hub.clone(), patience, Instant::now())).await.is_ok();
        hub.upsert_chat(Chat { account: "demo-1".into(), id: "c".into(), ..Default::default() });
        set(&hub, json!({"service": {"background": false}})).await.unwrap();

        let text = Request::SendText { account: "demo-1".into(), chat: "c".into(), body: "hello".into(), reply_to: None };
        let Reply::Sent { message } = hub.handle(text).await else { panic!() };
        until("the message to leave", || fake.sending() == [message.id.clone()]).await;
        assert!(!ends(patience * 3).await);
        fake.answer(&message.id, Ok("sent".into()));
        assert!(ends(Duration::from_secs(5)).await);

        let call = |state| hub.call(CallInfo { id: "call".into(), account: "demo-1".into(), state, ..Default::default() });
        call(CallState::Active);
        assert!(!ends(patience * 3).await);
        call(CallState::Ended { reason: "hangup".into() });
        assert!(ends(Duration::from_secs(5)).await);

        let Reply::Flow { flow } = hub.handle(Request::Login { start: LoginStart::Demo }).await else { panic!() };
        assert!(hub.is_busy(Duration::ZERO));
        // Nobody is left to go on with it.
        assert!(!hub.is_busy(Duration::from_secs(3600)));
        hub.handle(Request::LoginCancel { flow }).await;
        assert!(!hub.is_busy(Duration::ZERO));

        // With no worker of the sticker sync, what is asked of it stays.
        hub.handle(Request::UndoStickerSync).await;
        assert!(!ends(patience * 3).await);
        tokio::spawn(hub.clone().sync_worker());
        assert!(ends(Duration::from_secs(5)).await);
    }

    #[tokio::test]
    async fn a_paused_account_can_be_removed() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("remove-paused");
        let account = login(&hub).await;
        until("the account to be Online", || hub.is_online(&account)).await;
        set(&hub, connect(&account, false)).await.unwrap();
        hub.remove_account(&account).await.unwrap();
        assert!(lock(&hub.accounts).is_empty() && lock(&hub.store).accounts().unwrap().is_empty());
        assert!(hub.get_chat(&account, "ana").is_none());

        // A network that is told only over its connection gets one for that.
        for (needs_connection, asked) in [(false, vec!["logout", "disconnect"]), (true, vec!["connect", "logout", "disconnect"])] {
            let fake = Arc::new(Fake { needs_connection, ..Fake::default() });
            hub.sign_out_unconnected("demo-1", &(fake.clone() as BackendRef)).await;
            assert_eq!(fake.asked(), asked);
        }
    }

    #[tokio::test]
    async fn a_paused_account_takes_no_copies() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("pause-copies");
        let (first, second) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
        link(&hub, "demo-1", Protocol::Demo, Some(first.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(second.clone()));
        set(&hub, connect("demo-2", false)).await.unwrap();
        until("the connection to end", || second.asked().contains(&"disconnect".to_string())).await;
        assert_eq!(hub.online_networks(), [Protocol::Demo]);
        let one = sticker(&hub, 1, |_| {});
        assert!(hub.mirror(&one, Protocol::Demo, true).await);
        assert!(first.asked().contains(&"star".to_string()) && !second.asked().contains(&"star".to_string()));
        assert!(hub.load_secret("demo-2", COPIES_OWED).is_some());
    }

    #[tokio::test]
    async fn a_paused_account_can_still_be_rid_of_its_copies() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("pause-undo");
        let (first, second) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
        link(&hub, "demo-1", Protocol::Demo, Some(first.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(second.clone()));
        let one = sticker(&hub, 1, |s| {
            s.networks = vec![Protocol::Demo];
            s.mirrored = vec![Protocol::Demo];
        });
        set(&hub, connect("demo-2", false)).await.unwrap();
        until("the connection to end", || second.asked().contains(&"disconnect".to_string())).await;
        let removed = |fake: &Fake| fake.asked().iter().filter(|asked| *asked == "unstar").count();

        hub.undo_sync().await;
        assert_eq!((removed(&first), removed(&second)), (1, 0));
        // Its copy is not forgotten: it is counted, and can be removed later.
        let kept = stored(&hub, &one);
        assert!(kept.networks == [Protocol::Demo] && kept.mirrored == [Protocol::Demo], "{kept:?}");
        assert_eq!(hub.sync_status().copied, 1);
        // The other one gets its copy again if the sync is turned on.
        assert!(hub.load_secret("demo-1", COPIES_OWED).is_some() && hub.load_secret("demo-2", COPIES_OWED).is_none());

        // Back, it is asked too, and then no copy is left.
        set(&hub, connect("demo-2", true)).await.unwrap();
        until("the account to be Online", || hub.is_online("demo-2")).await;
        lock(&hub.accounts)[1].backend = Some(second.clone());
        hub.undo_sync().await;
        assert_eq!(removed(&second), 1);
        let gone = stored(&hub, &one);
        assert!(gone.networks.is_empty() && gone.mirrored.is_empty(), "{gone:?}");
        assert_eq!(hub.sync_status().copied, 0);
    }

    #[tokio::test]
    async fn accounts_say_goodbye_side_by_side() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("goodbye");
        let all: Vec<Arc<Fake>> =
            (0..4).map(|_| Arc::new(Fake { parting: Duration::from_millis(300), ..Fake::default() })).collect();
        for (n, fake) in all.iter().enumerate() {
            link(&hub, &format!("demo-{}", n + 1), Protocol::Demo, Some(fake.clone()));
        }
        let began = Instant::now();
        hub.stop().await;
        assert!(began.elapsed() < Duration::from_millis(900), "{:?}", began.elapsed());
        assert!(all.iter().all(|fake| fake.asked() == ["disconnect"]));
    }

    #[tokio::test]
    async fn a_network_hears_whether_the_user_is_to_be_seen_online() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("online");
        let fake = Arc::new(Fake::default());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        for online in [false, true] {
            set(&hub, json!({"privacy": {"online": online}})).await.unwrap();
        }
        let heard: Vec<bool> = lock(&fake.settings).iter().map(|settings| settings.privacy.online).collect();
        assert_eq!(heard, [false, true]);
    }

    #[tokio::test]
    async fn a_sticker_that_was_asked_for_comes_whatever_the_imports() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("asked-stickers");
        link(&hub, "demo-1", Protocol::Demo, Some(Arc::new(Fake::default())));
        set(&hub, json!({"stickers": {"import": false}})).await.unwrap();
        let file = |name: &str, shade: u8| {
            let path = dir.join(name);
            std::fs::write(&path, png([shade, 0, 0, 255], 8, 8)).unwrap();
            path
        };
        let all = || lock(&hub.store).stickers().unwrap().len();
        // Whether to import is asked where the lists of an account are read.
        hub.sync_sticker("demo-1", &file("filed.png", 1), StickerInfo { favorite: true, ..Default::default() });
        assert_eq!(all(), 1);
        let path = file("saved.png", 2).to_string_lossy().into_owned();
        hub.upsert_message(with_file("s", MediaKind::Sticker, Some(std::path::Path::new(&path))), false);
        let save = Request::SaveSticker { account: "demo-1".into(), chat: "c".into(), message: "s".into(), network: None };
        let reply = hub.handle(save).await;
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
        assert_eq!(all(), 2);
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

    pub(crate) fn told_chats(events: &mut broadcast::Receiver<Event>) -> Vec<Chat> {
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
            seed(&hub, mine(&format!("local-{ts}-1"), ts, Delivery::Pending));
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
    pub(crate) fn waiting_hub(name: &str) -> (Arc<Hub>, Arc<Fake>, Folder) {
        let (hub, dir) = hub(name);
        let fake = Arc::new(Fake::that_waits());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        (hub, fake, dir)
    }

    /// The events about messages: those that came or changed, with what they
    /// take the place of, and those that went.
    pub(crate) fn told_messages(events: &mut broadcast::Receiver<Event>) -> Vec<String> {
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
    pub(crate) fn kept(hub: &Hub, chat: &str) -> Vec<String> {
        lock(&hub.store).messages("demo-1", chat, None, 500).unwrap().0.into_iter().map(|m| m.id).collect()
    }

    /// What a network tells of a message that was sent.
    pub(crate) fn echo(chat: &str, id: &str, content: Content, token: Option<&Message>) -> Message {
        let replaces = token.map(|m| m.id.clone());
        Message { chat: chat.into(), outgoing: true, replaces, ..message(id, now_ms(), content) }
    }

    pub(crate) async fn all_sent(hub: &Hub) {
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
        assert!(row(&hub, "ana", &sent.id).is_none());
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
        assert!(row(&hub, "ana", &sent.id).is_none());
        // Whoever asks for it by the name it had finds it.
        assert_eq!(hub.get_message("demo-1", "ana", &sent.id).unwrap().id, "the-same");
        // What the last run left counts as failed now.
        seed(&hub, Message { status: Delivery::Pending, ..echo("ana", "local-5-1", text("left"), None) });
        hub.give_up_unsent();
        hub.upsert_message(echo("ana", "arrived", text("left"), None), false);
        assert!(row(&hub, "ana", "local-5-1").is_none());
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
        assert_eq!(resend(&left, false).await.unwrap_err(), NOT_FAILED);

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
            seed(&hub, Message { status: Delivery::Failed, ..echo("ana", "local-1-1", media, None) });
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
        seed(&hub, Message { status: Delivery::Failed, ..echo("ana", "local-1-1", text("no"), None) });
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
            seed(&hub, Message { status, ..echo("ana", id, Content::Media(media), None) });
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
        let of_chats = [crate::chats::BAD_REQUEST, crate::chats::ONLY_REPORTED];
        let of_rules = [rules::NOT_IN_CHAT, rules::NOT_ON_ACCOUNT, rules::NOT_SERVED];
        // How a message reads for whoever does not know its kind.
        let lines = ["Poll: {}", "Quiz: {}", "Location", "Contact: {}", "{} contacts", "Event: {}", "List: {}"];
        let of_the_hub = [PAUSED, NO_CHAT, NO_ACCOUNT, NOT_KEPT];
        for text in said.into_iter().chain(of_the_hub).chain(of_chats).chain(of_rules).chain(lines) {
            assert!(texts.contains(&format!("\n{text}\t")), "{text}");
        }
        assert!(texts.contains(&format!("\n{}\t{}\n", notify::MARK_AS_READ, notify::MARK_AS_READ_ES)));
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
