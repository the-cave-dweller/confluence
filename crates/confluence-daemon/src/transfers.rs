//! The downloads: one queue for all accounts. What the user asks for goes
//! first; the rest is what the settings let come by itself. And the uploads,
//! which go when it is the turn of their messages and keep no download waiting.
//!
//! A transfer is in the queue until it ends for good. Whatever happens to it
//! is told to the interfaces while the queue is locked, so that they hear it in
//! the order it happened. Messages are changed while it is not.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{BackendRef, Host, MediaGone, Refused, RetryAfter};
use confluence_core::ipc::{Event, Reply};
use confluence_core::model::*;
use tokio::runtime::Handle;
use tokio::sync::{Notify, oneshot};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::hub::{Hub, PAUSED, lock, now_ms};
use crate::storage;

const MIB: u64 = 1 << 20;
/// Downloads that run at once, and how many of them for one account.
const AT_ONCE: usize = 3;
const AT_ONCE_PER_ACCOUNT: usize = 2;
/// The same for the light ones, which never wait behind the others.
const LIGHT_AT_ONCE: usize = 6;
/// Largest file that counts as light whatever it is.
const LIGHT: u64 = MIB;
/// Free space a download has to leave.
const ROOM: u64 = 50 * MIB;
/// Downloads kept for an account that is not connected, the newest ones.
const KEPT_OFFLINE: usize = 200;
/// Age up to which a message that arrives has its file fetched, in milliseconds.
const NEWS: i64 = 86_400_000;
/// How long an aborted download is waited for.
const ABORT_PATIENCE: Duration = Duration::from_secs(5);

const OFFLINE: &str = "The account is not connected";
const STALLED: &str = "The download stopped responding";
const NO_SPACE: &str = "Not enough free space";
pub const CANCELLED: &str = "Cancelled";
pub const TOO_LATE: &str = "Too late to cancel";
pub const BROKE_OFF: &str = "The request ended without an answer";
pub const NO_MESSAGE: &str = "no such message";
pub const NO_FILE: &str = "The message has no file";

/// Every wait of the queue. Tests have shorter ones.
pub struct Timing {
    /// Least time between two reports about one transfer.
    pub report: Duration,
    /// Before each new attempt of a download that nobody asked for.
    pub retries: [Duration; 3],
    /// Least and longest wait when the network asks for one: it may name none
    /// at all, or one without an end.
    pub asked: (Duration, Duration),
    /// Longest silence of a download that has reported something.
    pub stalled: Duration,
    /// Longest a download may take that reports nothing.
    pub silent: Duration,
    /// Longest a download waits for its account to connect.
    pub offline: Duration,
    /// Age of a failure from which on it does not count any more.
    pub forgiven: Duration,
    /// How long after the answer to `LoadOlder` its messages may still arrive.
    pub older: Duration,
    /// Between two looks at the connection while something comes by itself.
    pub look: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            report: Duration::from_millis(250),
            retries: [30, 120, 600].map(Duration::from_secs),
            asked: (Duration::from_secs(5), Duration::from_secs(86_400)),
            stalled: Duration::from_secs(90),
            silent: Duration::from_secs(600),
            offline: Duration::from_secs(600),
            forgiven: Duration::from_secs(6 * 3600),
            older: Duration::from_secs(10),
            look: Duration::from_secs(15),
        }
    }
}

/// Tells the free bytes where downloads are stored, when that is known.
type FreeSpace = Box<dyn Fn() -> Option<u64> + Send + Sync>;

pub struct Transfers {
    queue: Mutex<Queue>,
    timing: Timing,
    free: FreeSpace,
    /// Backends report from threads of their own, where nothing can be
    /// started without it.
    runtime: Handle,
}

/// The message a file belongs to.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Key {
    account: String,
    chat: String,
    message: String,
}

#[derive(Default)]
struct Queue {
    items: HashMap<Key, Item>,
    /// By the id a message has until its network gives it one.
    uploads: HashMap<Key, Upload>,
    /// Number of the last request.
    last: u64,
    /// When downloads failed for good.
    failed: HashMap<Key, Instant>,
    /// Chats whose older messages are being asked for, and by how many requests.
    older: HashMap<(String, String), u32>,
    /// The connection is looked at from time to time.
    watching: bool,
    /// The next time something in the queue is due.
    alarm: Option<(Instant, AbortHandle)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Running,
    /// Over; the message is being changed.
    Ending,
}

/// Why a running download is being stopped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The user does not want the file.
    Refused,
    /// The settings do not let it come by itself any more, or its message is
    /// gone.
    Dropped,
}

/// How a transfer ends.
enum End {
    /// With the path of the file.
    Done(String),
    /// The same of a lesser copy, for want of the better one.
    Lesser(String),
    Gone,
    Failed(String),
    Refused,
    Dropped,
}

impl From<Stop> for End {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Refused => End::Refused,
            Stop::Dropped => End::Dropped,
        }
    }
}

/// What an attempt brought, by what the message tells of afterwards.
enum Brought {
    Wanted(String),
    /// A lesser copy, for want of the better one.
    Lesser(String),
    /// What the message told of before. By now that is this.
    Outdated(Box<Media>),
}

struct Item {
    /// When it was asked for, by the count of requests.
    number: u64,
    /// The user asked for it.
    manual: bool,
    /// The file as its message told of it when it was last looked at: before
    /// each attempt, at the latest.
    kind: MediaKind,
    size: Option<u64>,
    quality: MediaQuality,
    chat_kind: ChatKind,
    phase: Phase,
    /// The interfaces know that it waits.
    told: bool,
    /// Attempts that failed.
    failures: usize,
    /// Not before then, and whether it was the network that said so.
    rest: Option<(Instant, bool)>,
    /// Since when it waits for its account to connect.
    offline: Option<Instant>,
    done: u64,
    total: Option<u64>,
    started: Instant,
    /// When the backend last said how far it is.
    reported: Option<Instant>,
    /// When the interfaces last heard of it, and whether there is news since.
    sent: Instant,
    news: bool,
    stop: Option<Stop>,
    /// Wakes whoever runs it, to stop it.
    signal: Arc<Notify>,
    waiters: Vec<oneshot::Sender<Result<(), String>>>,
}

/// The file of a message that is being sent.
struct Upload {
    number: u64,
    phase: Phase,
    done: u64,
    total: Option<u64>,
    /// Whether the backend has said how far it is. It says nothing of a file
    /// that the network has already, whose message leaves at once.
    told: bool,
    /// When the interfaces last heard of it, and whether there is news since.
    sent: Instant,
    news: bool,
    stop: Option<Stop>,
    /// Wakes whoever sends it, to stop it.
    signal: Arc<Notify>,
    waiters: Vec<oneshot::Sender<Result<(), String>>>,
}

/// How an upload ends.
pub(crate) enum UploadEnd {
    Done,
    Failed(String),
    Stopped,
}

/// An upload, in the hands of whoever sends the message. It is over when this
/// is gone, at the latest.
pub(crate) struct Uploading {
    hub: Arc<Hub>,
    key: Key,
    /// Tells it from a later one of the same message.
    number: u64,
    signal: Arc<Notify>,
}

/// What a download needs to be started.
struct Start {
    key: Key,
    backend: BackendRef,
    signal: Arc<Notify>,
}

impl Transfers {
    pub fn new() -> Self {
        Transfers::with(Timing::default(), Box::new(storage::free_space))
    }

    fn with(timing: Timing, free: FreeSpace) -> Self {
        Transfers { queue: Mutex::new(Queue::default()), timing, free, runtime: Handle::current() }
    }

    /// Does something in the background, whoever asks for it.
    pub(crate) fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
        self.runtime.spawn(work).abort_handle()
    }
}

/// Whether a file may come without being asked for.
pub fn allows(rule: &DownloadRule, kind: MediaKind, size: Option<u64>, chat: ChatKind) -> bool {
    if kind == MediaKind::Sticker {
        return true;
    }
    let chat = match chat {
        ChatKind::Direct => rule.direct,
        ChatKind::Group => rule.groups,
        ChatKind::Channel => rule.channels,
    };
    let wanted = match kind {
        MediaKind::Image => rule.images,
        MediaKind::Voice => rule.voice,
        MediaKind::Audio => rule.audio,
        MediaKind::Video => rule.video,
        MediaKind::File => rule.files,
        MediaKind::Sticker => true,
    };
    let fits = match size {
        _ if rule.max_mb == 0 => true,
        None => matches!(kind, MediaKind::Image | MediaKind::Voice),
        Some(size) => size <= u64::from(rule.max_mb) * MIB,
    };
    chat && wanted && fits
}

/// A file the settings may let come by itself: it is not here, and nothing
/// speaks against it yet. A download that failed gets another chance when the
/// message is shown.
fn may_come(m: &Message, shown: bool) -> bool {
    let Content::Media(media) = &m.content else { return false };
    let state = match media.state {
        MediaState::Remote => true,
        MediaState::Failed => shown,
        MediaState::Gone | MediaState::Declined => false,
    };
    // What did not leave this device is nowhere else.
    let unsent = m.outgoing && matches!(m.status, Delivery::Pending | Delivery::Failed);
    // What is seen once is not even fetched before it is.
    state && !unsent && !media.view_once && !is_here(&m.account, media)
}

/// Which of two copies of a file is the better one.
pub(crate) fn rank(quality: MediaQuality) -> u8 {
    match quality {
        MediaQuality::Standard => 0,
        MediaQuality::Hd => 1,
        MediaQuality::Original => 2,
    }
}

/// Whether the file a message tells of is here. A lesser copy of it is not that
/// file, though it is shown until the better one has come. Its size tells them
/// apart: a network may leave the path as it was when it hears of a better
/// copy, and may bring the lesser one when it cannot have the other.
pub(crate) fn is_here(account: &str, media: &Media) -> bool {
    let (Some(size), Some(path)) = (size_here(media), &media.path) else { return false };
    let as_told = media.quality == MediaQuality::Standard || media.size.is_none_or(|told| told == size);
    // What the user sent is what it is, whatever the network made of it.
    as_told || !storage::is_download(account, path)
}

/// The size of what there is here to be shown of a file.
fn size_here(media: &Media) -> Option<u64> {
    let about = Path::new(media.path.as_ref()?).metadata().ok()?;
    about.is_file().then_some(about.len())
}

/// Whether the disk filled up while the file was being written.
fn disk_full(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .any(|cause| cause.kind() == std::io::ErrorKind::StorageFull)
}

impl Key {
    fn new(account: &str, chat: &str, message: &str) -> Self {
        Key { account: account.into(), chat: chat.into(), message: message.into() }
    }

    fn of(m: &Message) -> Self {
        Key::new(&m.account, &m.chat, &m.id)
    }
}

impl Item {
    fn new(manual: bool, media: &Media, chat_kind: ChatKind) -> Self {
        let now = Instant::now();
        Item {
            number: 0,
            manual,
            kind: media.kind,
            size: media.size,
            quality: media.quality,
            chat_kind,
            phase: Phase::Waiting,
            told: false,
            failures: 0,
            rest: None,
            offline: None,
            done: 0,
            total: media.size,
            started: now,
            reported: None,
            sent: now,
            news: false,
            stop: None,
            signal: Arc::new(Notify::new()),
            waiters: Vec::new(),
        }
    }

    /// Takes over what the message says of its file now.
    fn describe(&mut self, media: &Media) {
        (self.kind, self.size, self.quality) = (media.kind, media.size, media.quality);
    }

    /// Whether a message that says this by now tells of another file than the
    /// one that was to come, or of a better copy of it. Of a lesser one it
    /// tells when the better one could not be had, and that one came.
    fn is_outdated(&self, now: &Media) -> bool {
        let another = self.size.is_some() && now.size.is_some() && self.size != now.size;
        now.kind != self.kind || rank(now.quality) > rank(self.quality) || (now.quality == self.quality && another)
    }

    /// Waits again, for what the message tells of now.
    fn start_over(&mut self, now: &Media) {
        self.describe(now);
        (self.phase, self.rest, self.failures) = (Phase::Waiting, None, 0);
        (self.done, self.total, self.told) = (0, self.size, false);
    }

    fn light(&self) -> bool {
        matches!(self.kind, MediaKind::Sticker | MediaKind::Voice) || self.size.is_some_and(|size| size <= LIGHT)
    }

    fn allowed(&self, rule: &DownloadRule) -> bool {
        self.manual || allows(rule, self.kind, self.size, self.chat_kind)
    }

    fn transfer(&self, key: &Key, state: TransferState) -> Transfer {
        Transfer {
            account: key.account.clone(),
            chat: key.chat.clone(),
            message: key.message.clone(),
            upload: false,
            state,
            done: self.done,
            total: self.total,
            error: None,
        }
    }
}

impl Upload {
    fn transfer(&self, key: &Key, state: TransferState) -> Transfer {
        Transfer {
            account: key.account.clone(),
            chat: key.chat.clone(),
            message: key.message.clone(),
            upload: true,
            state,
            done: self.done,
            total: self.total,
            error: None,
        }
    }
}

impl Uploading {
    /// Does a part of the work. Nothing: it was stopped before that was done.
    pub(crate) async fn unless_stopped<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            _ = self.signal.notified() => None,
            done = work => Some(done),
        }
    }

    /// Has the backend send the file, which is `work`, and returns the id the
    /// message got. Nothing: it was stopped before it had one.
    pub(crate) async fn run(
        &self,
        size: Option<u64>,
        work: impl Future<Output = Result<String>> + Send + 'static,
    ) -> Option<Result<String>> {
        if !self.hub.start_upload(&self.key, size) {
            return None;
        }
        let mut work = self.hub.transfers.runtime.spawn(work);
        let ended = tokio::select! {
            biased;
            ended = &mut work => ended,
            _ = self.signal.notified() => {
                work.abort();
                return match tokio::time::timeout(ABORT_PATIENCE, work).await {
                    // It was faster.
                    Ok(Ok(Ok(id))) => Some(Ok(id)),
                    Ok(_) => None,
                    Err(_) => {
                        log::warn!("[transfers] an upload of {} does not stop", self.key.account);
                        None
                    }
                };
            }
        };
        Some(ended.unwrap_or_else(|e| {
            log::error!("[transfers] an upload of {} broke off: {e}", self.key.account);
            Err(anyhow!(BROKE_OFF))
        }))
    }

    /// Whether its message is going away.
    pub(crate) fn is_dropped(&self) -> bool {
        lock(&self.hub.transfers.queue).upload(&self.key).is_some_and(|(_, upload)| upload.stop == Some(Stop::Dropped))
    }

    pub(crate) fn end(self, end: UploadEnd) {
        self.hub.end_upload(&self.key, self.number, end);
    }
}

impl Drop for Uploading {
    fn drop(&mut self) {
        self.hub.end_upload(&self.key, self.number, UploadEnd::Failed(BROKE_OFF.into()));
    }
}

impl Queue {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn add(&mut self, key: Key, mut item: Item) {
        item.number = self.number();
        self.items.insert(key, item);
    }

    /// What waits, in the order it is to start: what the user asked for, the
    /// oldest first, then the rest, the newest first.
    fn line(&self) -> Vec<Key> {
        let mut line: Vec<_> = self.items.iter().filter(|(_, item)| item.phase == Phase::Waiting).collect();
        line.sort_by_key(|(_, item)| (!item.manual, if item.manual { item.number } else { u64::MAX - item.number }));
        line.into_iter().map(|(key, _)| key.clone()).collect()
    }

    /// The upload of a message, and what it goes by now: its chat may have got
    /// another id since it was accepted, and it has its own from this device.
    fn upload(&mut self, key: &Key) -> Option<(Key, &mut Upload)> {
        let now = match self.uploads.contains_key(key) {
            true => key.clone(),
            false => self.uploads.keys().find(|k| k.account == key.account && k.message == key.message)?.clone(),
        };
        let upload = self.uploads.get_mut(&now)?;
        Some((now, upload))
    }

    fn remember_failure(&mut self, key: &Key, forgiven: Duration) {
        self.failed.retain(|_, at| at.elapsed() < forgiven);
        self.failed.insert(key.clone(), Instant::now());
    }
}

/// Keeps a chat among those whose older messages are being asked for, until
/// some time after it is let go of.
pub struct AskingOlder {
    hub: Arc<Hub>,
    chat: (String, String),
}

impl Drop for AskingOlder {
    fn drop(&mut self) {
        let (hub, chat) = (self.hub.clone(), std::mem::take(&mut self.chat));
        self.hub.transfers.spawn(async move {
            tokio::time::sleep(hub.transfers.timing.older).await;
            let mut queue = lock(&hub.transfers.queue);
            if let Some(count) = queue.older.get_mut(&chat) {
                *count -= 1;
                if *count == 0 {
                    queue.older.remove(&chat);
                }
            }
        });
    }
}

impl Hub {
    /// The rule for the connection as it is known now.
    fn download_rule(&self) -> DownloadRule {
        let rules = self.settings().auto_download;
        if self.network.known().0 { rules.metered } else { rules.unmetered }
    }

    /// Fetches the file of a message because the user asked for it, and waits
    /// until it is here. One that is here already counts as used now.
    pub async fn fetch(&self, account: &str, chat: &str, message: &str) -> Result<()> {
        loop {
            let stored = self.get_message(account, chat, message).ok_or_else(|| anyhow!(NO_MESSAGE))?;
            // Whatever it was called by whoever asks.
            let key = Key::of(&stored);
            let Content::Media(media) = &stored.content else { bail!(NO_FILE) };
            let is_online = self.online_backends().contains_key(account);
            if let Some(path) = &media.path {
                let is_shown = size_here(media).is_some();
                // Without a network a lesser copy has to do.
                if is_here(account, media) || (is_shown && !is_online) {
                    storage::touch(&storage::Roots::of_this_user(), Path::new(path));
                    return Ok(());
                }
                if !is_shown {
                    self.forget_file(&key, path);
                }
            }
            if !is_online {
                return Err(self.refuse_offline(&key));
            }
            let chat_kind = self.get_chat(account, chat).map(|c| c.kind).unwrap_or_default();
            let (waiter, ended) = oneshot::channel();
            let joined = {
                let mut queue = lock(&self.transfers.queue);
                let number = queue.number();
                match queue.items.get_mut(&key) {
                    // Too late to join it: asked for again when it is over.
                    Some(item) if item.phase == Phase::Ending || item.stop.is_some() => {
                        item.waiters.push(waiter);
                        false
                    }
                    Some(item) => {
                        if !item.manual {
                            (item.manual, item.number, item.rest) = (true, number, None);
                        }
                        item.waiters.push(waiter);
                        true
                    }
                    None => {
                        let mut item = Item::new(true, media, chat_kind);
                        item.waiters.push(waiter);
                        queue.add(key.clone(), item);
                        true
                    }
                }
            };
            if joined {
                self.start_transfers();
                return ended.await.unwrap_or_else(|_| Err(CANCELLED.into())).map_err(|e| anyhow!(e));
            }
            let _ = ended.await;
        }
    }

    /// The answer to somebody who asks for a file while its account is not
    /// connected. One that is to come by itself still does.
    fn refuse_offline(&self, key: &Key) -> anyhow::Error {
        let why = if self.is_paused(&key.account) { PAUSED } else { OFFLINE };
        if !lock(&self.transfers.queue).items.contains_key(key) {
            // It is not remembered as a failure of the download: the file may
            // come by itself the next time the message is shown.
            let changed = self.amend_media(key, |media| media.state = MediaState::Failed);
            let size = changed.and_then(|m| match m.content {
                Content::Media(media) => media.size,
                _ => None,
            });
            self.emit(Event::Transfer {
                transfer: Transfer {
                    account: key.account.clone(),
                    chat: key.chat.clone(),
                    message: key.message.clone(),
                    upload: false,
                    state: TransferState::Failed,
                    done: 0,
                    total: size,
                    error: Some(why.into()),
                },
            });
        }
        anyhow!(why)
    }

    /// Fetches in the background what the settings let come by itself of
    /// messages that were shown, or that have just arrived.
    pub(crate) fn fetch_by_itself(&self, messages: &[Message], shown: bool) {
        let news = |m: &Message| shown || now_ms() - m.ts < NEWS;
        let wanted: Vec<Key> = messages.iter().filter(|m| news(m) && may_come(m, shown)).map(Key::of).collect();
        let Some(first) = wanted.first() else { return };
        if self.is_provisional(&first.account) || self.is_paused(&first.account) {
            return;
        }
        let hub = self.arc();
        self.transfers.spawn(async move {
            hub.look_at_connection().await;
            let queued = hub.blocking(move |hub| {
                hub.queue_what_is_allowed(wanted, shown);
                Ok(())
            });
            if let Err(e) = queued.await {
                log::error!("[transfers] queueing downloads: {e:#}");
            }
        });
    }

    async fn look_at_connection(&self) {
        self.network.metered().await;
        self.tell(None);
    }

    /// Queues those of the messages whose files are still to come. The last
    /// one is the first to start.
    fn queue_what_is_allowed(&self, wanted: Vec<Key>, shown: bool) {
        let rule = self.download_rule();
        let mut kinds: HashMap<(String, String), ChatKind> = HashMap::new();
        let mut late = Vec::new();
        for key in wanted {
            // As it is now: it was some moments ago that it was looked at.
            let Some(stored) = self.get_message(&key.account, &key.chat, &key.message) else { continue };
            let Content::Media(media) = &stored.content else { continue };
            if !may_come(&stored, shown) {
                continue;
            }
            let is_shown = size_here(media).is_some();
            if let Some(path) = media.path.as_ref().filter(|_| !is_shown) {
                self.forget_file(&key, path);
            }
            if let Some(item) = lock(&self.transfers.queue).items.get_mut(&key).filter(|item| item.phase == Phase::Waiting) {
                // Whether it may come is looked at again when it is its turn.
                item.describe(media);
            }
            let chat_kind = *kinds
                .entry((key.account.clone(), key.chat.clone()))
                .or_insert_with(|| self.get_chat(&key.account, &key.chat).map(|c| c.kind).unwrap_or_default());
            if !allows(&rule, media.kind, media.size, chat_kind) {
                continue;
            }
            {
                let mut queue = lock(&self.transfers.queue);
                let number = queue.number();
                if let Some(item) = queue.items.get_mut(&key) {
                    if item.phase == Phase::Ending {
                        // It may be ending with what is not the file any more.
                        let (waiter, ended) = oneshot::channel();
                        item.waiters.push(waiter);
                        late.push((key, ended));
                        continue;
                    }
                    // Asked for again: what is on screen now goes first.
                    if !item.manual {
                        item.number = number;
                    }
                    continue;
                }
                let forgiven = self.transfers.timing.forgiven;
                let missed = media.state == MediaState::Failed || is_shown;
                if missed && queue.failed.get(&key).is_some_and(|at| at.elapsed() < forgiven) {
                    continue;
                }
                queue.add(key.clone(), Item::new(false, media, chat_kind));
            }
            if media.state == MediaState::Failed {
                self.amend_media(&key, |media| media.state = MediaState::Remote);
            }
        }
        self.start_transfers();
        for (key, ended) in late {
            let hub = self.arc();
            self.transfers.spawn(async move {
                let _ = ended.await;
                if let Some(message) = hub.get_message(&key.account, &key.chat, &key.message) {
                    hub.fetch_by_itself(std::slice::from_ref(&message), shown);
                }
            });
        }
    }

    /// Starts what may start now, and ends what is not to wait any longer.
    pub(crate) fn start_transfers(&self) {
        loop {
            // Nothing comes by itself on a guess of what the connection is.
            let known = !self.network.is_stale();
            let (started, ended, look) = self.move_line(known);
            for start in started {
                self.transfers.spawn(self.arc().run_transfer(start));
            }
            if look {
                let hub = self.arc();
                self.transfers.spawn(async move {
                    hub.look_at_connection().await;
                    hub.start_transfers();
                });
            }
            if ended.is_empty() {
                break;
            }
            for (key, end) in ended {
                self.end_transfer(&key, end);
            }
        }
        self.watch_connection();
    }

    /// One walk along what waits. `known` says whether the connection is
    /// known well enough to start what nobody asked for. Returns what is to be
    /// started, what is over, and whether the connection has to be looked at.
    fn move_line(&self, known: bool) -> (Vec<Start>, Vec<(Key, End)>, bool) {
        let online = self.online_backends();
        let rule = self.download_rule();
        let timing = &self.transfers.timing;
        let (mut started, mut ended, mut look) = (Vec::new(), Vec::new(), false);
        let mut free = None;
        let mut due: Option<Instant> = None;
        let mut at_least = |at: Instant| due = Some(due.map_or(at, |due| due.min(at)));
        let mut offline: HashMap<String, usize> = HashMap::new();

        let mut queue = lock(&self.transfers.queue);
        let now = Instant::now();
        let running = queue.items.iter().filter(|(_, item)| item.phase == Phase::Running);
        let (mut light, mut heavy) = (0, Vec::new());
        for (key, item) in running {
            if item.light() {
                light += 1;
            } else {
                heavy.push(key.account.clone());
            }
        }
        for key in queue.line() {
            let Some(item) = queue.items.get_mut(&key) else { continue };
            let mut end = |item: &mut Item, end| {
                item.phase = Phase::Ending;
                ended.push((key.clone(), end));
            };
            let Some(backend) = online.get(&key.account) else {
                if item.manual {
                    end(item, End::Failed(OFFLINE.into()));
                    continue;
                }
                let waiting = offline.entry(key.account.clone()).or_default();
                let until = *item.offline.get_or_insert(now) + timing.offline;
                if *waiting == KEPT_OFFLINE || until <= now {
                    end(item, End::Dropped);
                    continue;
                }
                *waiting += 1;
                at_least(until);
                self.tell_waiting(&key, item);
                continue;
            };
            item.offline = None;
            if let Some((until, _)) = item.rest.filter(|(until, _)| *until > now) {
                at_least(until);
                self.tell_waiting(&key, item);
                continue;
            }
            let mine = heavy.iter().filter(|account| **account == key.account).count();
            let full = if item.light() { light >= LIGHT_AT_ONCE } else { heavy.len() >= AT_ONCE || mine >= AT_ONCE_PER_ACCOUNT };
            if full {
                self.tell_waiting(&key, item);
                continue;
            }
            if !item.manual && !known {
                look = true;
                continue;
            }
            if !item.allowed(&rule) {
                end(item, End::Dropped);
                continue;
            }
            if let Some(size) = item.size
                && let Some(free) = *free.get_or_insert_with(|| (self.transfers.free)())
                && free < size.saturating_add(ROOM)
            {
                end(item, End::Failed(NO_SPACE.into()));
                continue;
            }
            if item.light() {
                light += 1;
            } else {
                heavy.push(key.account.clone());
            }
            (item.phase, item.rest) = (Phase::Running, None);
            (item.done, item.total) = (0, item.size);
            (item.started, item.reported, item.sent, item.news) = (now, None, now, false);
            self.emit(Event::Transfer { transfer: item.transfer(&key, TransferState::Running) });
            started.push(Start { key: key.clone(), backend: backend.clone(), signal: item.signal.clone() });
        }
        if let Some(due) = due {
            self.set_alarm(&mut queue, due);
        }
        (started, ended, look)
    }

    /// Tells the interfaces, once, that a transfer cannot start yet.
    fn tell_waiting(&self, key: &Key, item: &mut Item) {
        if !item.told {
            item.told = true;
            self.emit(Event::Transfer { transfer: item.transfer(key, TransferState::Waiting) });
        }
    }

    /// Has the queue looked at again at a time, if not before.
    fn set_alarm(&self, queue: &mut Queue, at: Instant) {
        if let Some((set, task)) = &queue.alarm {
            if *set <= at {
                return;
            }
            task.abort();
        }
        let hub = self.arc();
        let task = self.transfers.spawn(async move {
            tokio::time::sleep_until(at).await;
            lock(&hub.transfers.queue).alarm = None;
            hub.start_transfers();
        });
        queue.alarm = Some((at, task));
    }

    /// Looks at the connection from time to time while something comes, or is
    /// to come, by itself: it may turn into one the settings are stricter for.
    fn watch_connection(&self) {
        {
            let mut queue = lock(&self.transfers.queue);
            if queue.watching || !queue.items.values().any(|item| !item.manual) {
                return;
            }
            queue.watching = true;
        }
        let hub = self.arc();
        self.transfers.spawn(async move {
            loop {
                tokio::time::sleep(hub.transfers.timing.look).await;
                {
                    let mut queue = lock(&hub.transfers.queue);
                    if !queue.items.values().any(|item| !item.manual) {
                        queue.watching = false;
                        return;
                    }
                }
                hub.look_at_connection().await;
            }
        });
    }

    /// Runs one attempt. Afterwards the transfer is over, or waits for the next
    /// one, whatever broke on the way: one that looked as if it still ran
    /// would keep its place, and whoever waits for it, for ever.
    async fn run_transfer(self: Arc<Self>, start: Start) {
        let (hub, key) = (self.clone(), start.key.clone());
        if let Err(e) = self.transfers.runtime.spawn(async move { hub.carry_out(start).await }).await {
            log::error!("[transfers] looking after a download of {} broke off: {e}", key.account);
            let end = lock(&self.transfers.queue).items.get_mut(&key).filter(|item| item.phase != Phase::Waiting).map(|item| {
                item.phase = Phase::Ending;
                item.stop.map_or_else(|| End::Failed(STALLED.into()), End::from)
            });
            if let Some(end) = end {
                self.end_transfer(&key, end);
            }
        }
        self.start_transfers();
    }

    /// One attempt, and what follows from how it ended.
    async fn carry_out(&self, start: Start) {
        let key = start.key.clone();
        let result = self.attempt(start).await.map(|path| self.look_at(&key, path));
        let rule = self.download_rule();
        let end = {
            let mut queue = lock(&self.transfers.queue);
            let Some(item) = queue.items.get_mut(&key) else { return };
            let end = match (result, item.stop) {
                // It was here before it could be stopped.
                (Ok(Brought::Wanted(path)), _) => Some(End::Done(path)),
                (_, Some(stop)) => Some(stop.into()),
                (Ok(Brought::Lesser(path)), None) => Some(End::Lesser(path)),
                (Ok(Brought::Outdated(now)), None) => {
                    item.start_over(&now);
                    // What came can be shown, but nobody asked for more.
                    (!item.allowed(&rule)).then_some(End::Dropped)
                }
                (Err(e), None) => self.after_failure(&key, item, &e),
            };
            if end.is_some() {
                item.phase = Phase::Ending;
            }
            end
        };
        if let Some(end) = end {
            self.end_transfer(&key, end);
        }
    }

    /// Looks at what an attempt brought, next to what its message tells of
    /// now: while it ran, that may have become another file.
    fn look_at(&self, key: &Key, path: String) -> Brought {
        let stored = self.get_message(&key.account, &key.chat, &key.message);
        let Some(Message { content: Content::Media(now), .. }) = stored else { return Brought::Wanted(path) };
        if now.size.is_some() && now.size == size_here(&now) {
            // It was in time for the file of now, whatever was asked for.
            return Brought::Wanted(path);
        }
        let is_outdated = lock(&self.transfers.queue).items.get(key).is_some_and(|item| item.is_outdated(&now));
        let is_here = is_here(&key.account, &now);
        if is_outdated {
            if is_here {
                // It looks like the file, and is that of before.
                self.forget_file(key, &path);
            }
            return Brought::Outdated(Box::new(now));
        }
        if is_here || size_here(&now).is_none() { Brought::Wanted(path) } else { Brought::Lesser(path) }
    }

    /// Asks the backend for the file. An error, too, when it was stopped.
    async fn attempt(&self, start: Start) -> Result<String> {
        let Start { key, backend, signal } = start;
        // While it waited the file may have come, or the user said no.
        let stored = self.get_message(&key.account, &key.chat, &key.message);
        let Some(Message { content: Content::Media(media), .. }) = stored else {
            self.stop_unasked(&key);
            bail!(NO_MESSAGE);
        };
        let rule = self.download_rule();
        let is_allowed = lock(&self.transfers.queue).items.get_mut(&key).is_none_or(|item| {
            item.describe(&media);
            item.allowed(&rule)
        });
        if let Some(path) = media.path.as_ref().filter(|_| is_here(&key.account, &media)) {
            return Ok(path.clone());
        }
        let is_unwanted = !is_allowed || matches!(media.state, MediaState::Gone | MediaState::Declined);
        if is_unwanted && self.stop_unasked(&key) {
            bail!(CANCELLED);
        }
        let (chat, message) = (key.chat.clone(), key.message.clone());
        let mut work = self.transfers.runtime.spawn(async move { backend.fetch_media(&chat, &message).await });
        let mut why = STALLED;
        let ended = tokio::select! {
            biased;
            ended = &mut work => Some(ended),
            _ = signal.notified() => {
                why = CANCELLED;
                None
            }
            _ = self.stalls(&key) => None,
        };
        let ended = match ended {
            Some(ended) => ended,
            None => {
                // Once it is over nothing of it can write to the message any more.
                work.abort();
                match tokio::time::timeout(ABORT_PATIENCE, work).await {
                    // It was faster.
                    Ok(Ok(Ok(path))) => return Ok(path),
                    Ok(_) => {}
                    Err(_) => log::warn!("[transfers] a download of {} does not stop", key.account),
                }
                bail!(why);
            }
        };
        ended.unwrap_or_else(|e| {
            log::error!("[transfers] a download of {} broke off: {e}", key.account);
            Err(anyhow!(STALLED))
        })
    }

    /// Ends a download that comes by itself as not wanted any more. Returns
    /// whether it is one of those.
    fn stop_unasked(&self, key: &Key) -> bool {
        let mut queue = lock(&self.transfers.queue);
        let Some(item) = queue.items.get_mut(key).filter(|item| !item.manual) else { return false };
        item.stop.get_or_insert(Stop::Dropped);
        true
    }

    /// Returns when a download has been silent for too long.
    async fn stalls(&self, key: &Key) {
        let timing = &self.transfers.timing;
        loop {
            let until = match lock(&self.transfers.queue).items.get(key) {
                Some(item) => item.reported.map_or(item.started + timing.silent, |at| at + timing.stalled),
                None => return,
            };
            if until <= Instant::now() {
                return;
            }
            tokio::time::sleep_until(until).await;
        }
    }

    /// What becomes of a download after an attempt failed. Nothing: it waits
    /// for the next one.
    fn after_failure(&self, key: &Key, item: &mut Item, error: &anyhow::Error) -> Option<End> {
        log::info!("[transfers] a download of {} failed: {error:#}", key.account);
        if error.downcast_ref::<MediaGone>().is_some() {
            return Some(End::Gone);
        }
        if disk_full(error) {
            return Some(End::Failed(NO_SPACE.into()));
        }
        if let Some(refused) = error.downcast_ref::<Refused>() {
            return Some(End::Failed(refused.to_string()));
        }
        if item.manual {
            return Some(End::Failed(format!("{error:#}")));
        }
        let wait = if let Some(RetryAfter(wait)) = error.downcast_ref::<RetryAfter>() {
            let (least, longest) = self.transfers.timing.asked;
            ((*wait).clamp(least, longest), true)
        } else {
            item.failures += 1;
            match self.transfers.timing.retries.get(item.failures - 1) {
                Some(wait) => (*wait, false),
                None => return Some(End::Failed(format!("{error:#}"))),
            }
        };
        (item.phase, item.rest) = (Phase::Waiting, Some((Instant::now() + wait.0, wait.1)));
        (item.done, item.total, item.told) = (0, item.size, false);
        self.tell_waiting(key, item);
        None
    }

    /// Writes down on the message how its transfer ended, and tells everybody
    /// who waits for it. The transfer has to be `Ending`.
    fn end_transfer(&self, key: &Key, end: End) {
        let (state, answer) = match &end {
            End::Done(_) | End::Lesser(_) => (TransferState::Done, Ok(())),
            End::Gone => (TransferState::Gone, Err(MediaGone.to_string())),
            End::Failed(why) => (TransferState::Failed, Err(why.clone())),
            End::Refused | End::Dropped => (TransferState::Cancelled, Err(CANCELLED.to_string())),
        };
        self.amend_media(key, |media| match &end {
            End::Done(path) | End::Lesser(path) => {
                media.path.get_or_insert_with(|| path.clone());
                media.state = MediaState::Remote;
            }
            End::Gone => media.state = MediaState::Gone,
            End::Failed(_) => media.state = MediaState::Failed,
            End::Refused => media.state = MediaState::Declined,
            End::Dropped => {}
        });
        let waiters = {
            let mut queue = lock(&self.transfers.queue);
            let Some(mut item) = queue.items.remove(key) else { return };
            // Not being connected says nothing about the file. The better copy
            // is not tried for each time that the message is shown.
            if matches!(&end, End::Failed(why) if why != OFFLINE) || matches!(&end, End::Lesser(_)) {
                queue.remember_failure(key, self.transfers.timing.forgiven);
            } else {
                queue.failed.remove(key);
            }
            if item.news {
                self.emit(Event::Transfer { transfer: item.transfer(key, TransferState::Running) });
            }
            if state == TransferState::Done {
                item.done = item.total.unwrap_or(item.done);
            }
            let error = answer.clone().err().filter(|_| state == TransferState::Failed);
            self.emit(Event::Transfer { transfer: Transfer { error, ..item.transfer(key, state) } });
            item.waiters
        };
        for waiter in waiters {
            let _ = waiter.send(answer.clone());
        }
    }

    /// Stops a download at the user's request. The service does not start it
    /// again by itself.
    pub async fn cancel_transfer(&self, account: &str, chat: &str, message: &str) {
        let key = Key::new(account, chat, message);
        let (waiter, ended) = oneshot::channel();
        let waiting = {
            let mut queue = lock(&self.transfers.queue);
            let Some(item) = queue.items.get_mut(&key) else { return };
            item.waiters.push(waiter);
            let waiting = item.phase == Phase::Waiting;
            if waiting {
                item.phase = Phase::Ending;
            } else {
                item.stop = Some(Stop::Refused);
                item.signal.notify_one();
            }
            waiting
        };
        if waiting {
            self.end_transfer(&key, End::Refused);
            self.start_transfers();
        }
        let _ = ended.await;
    }

    /// Puts the file of a message that was accepted among the transfers. It
    /// waits there until it is the turn of its message.
    pub(crate) fn begin_upload(&self, message: &Message) -> Uploading {
        let (key, signal) = (Key::of(message), Arc::new(Notify::new()));
        let total = match &message.content {
            Content::Media(media) => media.size,
            _ => None,
        };
        let mut queue = lock(&self.transfers.queue);
        let number = queue.number();
        let upload = Upload {
            number,
            phase: Phase::Waiting,
            done: 0,
            total,
            told: false,
            sent: Instant::now(),
            news: false,
            stop: None,
            signal: signal.clone(),
            waiters: Vec::new(),
        };
        self.emit(Event::Transfer { transfer: upload.transfer(&key, TransferState::Waiting) });
        queue.uploads.insert(key.clone(), upload);
        Uploading { hub: self.arc(), key, number, signal }
    }

    /// The backend is about to get the file, which may be another one by now.
    /// Returns whether it is still to be sent.
    fn start_upload(&self, key: &Key, size: Option<u64>) -> bool {
        let mut queue = lock(&self.transfers.queue);
        let Some((key, upload)) = queue.upload(key).filter(|(_, upload)| upload.stop.is_none()) else { return false };
        (upload.phase, upload.total, upload.sent) = (Phase::Running, size, Instant::now());
        self.emit(Event::Transfer { transfer: upload.transfer(&key, TransferState::Running) });
        true
    }

    /// Tells everybody how an upload ended, whoever waits for that last. The
    /// message says it already. One that is over stays as it ended.
    fn end_upload(&self, key: &Key, number: u64, end: UploadEnd) {
        let (state, answer) = match end {
            UploadEnd::Done => (TransferState::Done, Ok(())),
            UploadEnd::Failed(why) => (TransferState::Failed, Err(why)),
            UploadEnd::Stopped => (TransferState::Cancelled, Err(CANCELLED.to_string())),
        };
        let waiters = {
            let mut queue = lock(&self.transfers.queue);
            let Some(key) = queue.upload(key).filter(|(_, upload)| upload.number == number).map(|(key, _)| key) else { return };
            let Some(mut upload) = queue.uploads.remove(&key) else { return };
            if state == TransferState::Done {
                upload.done = upload.total.unwrap_or(upload.done);
            }
            let error = answer.clone().err().filter(|_| state == TransferState::Failed);
            self.emit(Event::Transfer { transfer: Transfer { error, ..upload.transfer(&key, state) } });
            upload.waiters
        };
        for waiter in waiters {
            let _ = waiter.send(answer.clone());
        }
    }

    /// The network has the message of an upload, whatever its backend still
    /// waits for.
    pub(crate) fn upload_is_through(&self, account: &str, chat: &str, message: &str) {
        let key = Key::new(account, chat, message);
        let number = lock(&self.transfers.queue).upload(&key).map(|(_, upload)| upload.number);
        if let Some(number) = number {
            self.end_upload(&key, number, UploadEnd::Done);
        }
    }

    /// Stops an upload at the user's request, and leaves its message as one
    /// that was not sent. Only while the network cannot have all of it yet,
    /// and once it was handed over, only if the backend says so: the network
    /// would have the message although it looked as if it had not, and get it
    /// twice when it was sent again.
    /// Returns whether there is such an upload.
    pub async fn cancel_upload(&self, account: &str, chat: &str, message: &str) -> Result<bool> {
        let tells = self.features_of(account).upload_progress;
        let (waiter, ended) = oneshot::channel();
        {
            let mut queue = lock(&self.transfers.queue);
            let Some((_, upload)) = queue.upload(&Key::new(account, chat, message)) else { return Ok(false) };
            if upload.stop.is_none() {
                let on_the_way = upload.told && upload.total.is_some_and(|total| upload.done < total);
                if !tells || !(upload.phase == Phase::Waiting || on_the_way) {
                    bail!(TOO_LATE);
                }
                upload.stop = Some(Stop::Refused);
                upload.signal.notify_one();
            }
            upload.waiters.push(waiter);
        }
        match ended.await {
            Ok(Ok(())) => bail!(TOO_LATE),
            _ => Ok(true),
        }
    }

    /// Ends the transfers of messages that are going away. Each is over when
    /// its end of what is returned is told.
    fn drop_transfers(&self, which: impl Fn(&Key) -> bool) -> Vec<oneshot::Receiver<Result<(), String>>> {
        let mut ends = Vec::new();
        for (_, upload) in lock(&self.transfers.queue).uploads.iter_mut().filter(|(key, _)| which(key)) {
            let (waiter, ended) = oneshot::channel();
            upload.waiters.push(waiter);
            ends.push(ended);
            // Also one that the user stopped: nothing is written down of it.
            upload.stop = Some(Stop::Dropped);
            upload.signal.notify_one();
        }
        ends.extend(self.drop_downloads(which));
        ends
    }

    /// The same for what comes in alone.
    fn drop_downloads(&self, which: impl Fn(&Key) -> bool) -> Vec<oneshot::Receiver<Result<(), String>>> {
        let (mut waiting, mut ends) = (Vec::new(), Vec::new());
        let mut queue = lock(&self.transfers.queue);
        for (key, item) in &mut queue.items {
            if !which(key) {
                continue;
            }
            let (waiter, ended) = oneshot::channel();
            item.waiters.push(waiter);
            ends.push(ended);
            if item.phase == Phase::Waiting {
                item.phase = Phase::Ending;
                waiting.push(key.clone());
            } else if item.stop.is_none() {
                item.stop = Some(Stop::Dropped);
                item.signal.notify_one();
            }
        }
        drop(queue);
        for key in waiting {
            self.end_transfer(&key, End::Dropped);
        }
        ends
    }

    /// Ends the transfers of an account and waits until they are over.
    pub(crate) async fn drop_transfers_of_account(&self, account: &str) {
        for ended in self.drop_transfers(|key| key.account == account) {
            let _ = ended.await;
        }
    }

    /// Nothing comes in any more for an account that was paused. What was on its
    /// way out ends with its connection, and its messages say so.
    pub(crate) fn drop_downloads_of(&self, account: &str) {
        self.drop_downloads(|key| key.account == account);
    }

    /// What is on its way out of a chat goes on under the id the chat gets.
    pub(crate) fn move_uploads(&self, account: &str, old: &str, new: &str) {
        let mut queue = lock(&self.transfers.queue);
        let moved: Vec<Key> = queue.uploads.keys().filter(|key| key.account == account && key.chat == old).cloned().collect();
        for key in moved {
            if let Some(upload) = queue.uploads.remove(&key) {
                queue.uploads.insert(Key { chat: new.into(), ..key }, upload);
            }
        }
    }

    /// Nothing comes in any more for a chat that goes on under another id.
    pub(crate) fn drop_downloads_of_chat(&self, account: &str, chat: &str) {
        self.drop_downloads(|key| key.account == account && key.chat == chat);
    }

    pub(crate) fn drop_transfers_of_chat(&self, account: &str, chat: &str) {
        self.drop_transfers(|key| key.account == account && key.chat == chat);
    }

    /// The same, over when they are.
    pub(crate) async fn end_transfers_of_chat(&self, account: &str, chat: &str) {
        for ended in self.drop_transfers(|key| key.account == account && key.chat == chat) {
            let _ = ended.await;
        }
    }

    /// And for what comes in alone.
    pub(crate) async fn end_downloads_of_chat(&self, account: &str, chat: &str) {
        for ended in self.drop_downloads(|key| key.account == account && key.chat == chat) {
            let _ = ended.await;
        }
    }

    pub(crate) fn drop_transfer(&self, account: &str, chat: &str, message: &str) {
        let gone = Key::new(account, chat, message);
        self.drop_transfers(|key| *key == gone);
    }

    /// Stops the running downloads nobody asked for that the settings, or the
    /// connection, do not let come by themselves any more. Those that wait are
    /// looked at when it is their turn.
    pub(crate) fn recheck_transfers(&self) {
        let rule = self.download_rule();
        for item in lock(&self.transfers.queue).items.values_mut() {
            if item.phase == Phase::Running && item.stop.is_none() && !item.allowed(&rule) {
                item.stop = Some(Stop::Dropped);
                item.signal.notify_one();
            }
        }
    }

    /// An account connected, or lost its connection.
    pub(crate) fn account_moved(&self, account: &str, connected: bool) {
        if connected {
            for (key, item) in &mut lock(&self.transfers.queue).items {
                // A wait the network asked for is kept.
                if key.account == account && item.rest.is_some_and(|(_, asked)| !asked) {
                    item.rest = None;
                }
            }
        }
        self.start_transfers();
    }

    /// What waits or runs, for an answer that is about to leave: one made
    /// earlier may hold a transfer whose end an interface has heard of.
    pub fn transfers_reply(&self) -> Reply {
        let queue = lock(&self.transfers.queue);
        let state = |phase| if phase == Phase::Waiting { TransferState::Waiting } else { TransferState::Running };
        let downloads = queue.items.iter().map(|(key, item)| (item.number, item.transfer(key, state(item.phase))));
        let uploads = queue.uploads.iter().map(|(key, upload)| (upload.number, upload.transfer(key, state(upload.phase))));
        let mut all: Vec<_> = downloads.chain(uploads).collect();
        all.sort_by_key(|(number, _)| *number);
        Reply::Transfers { transfers: all.into_iter().map(|(_, transfer)| transfer).collect() }
    }

    /// Whether an account has a download running.
    pub(crate) fn is_downloading(&self, account: &str) -> bool {
        lock(&self.transfers.queue).items.iter().any(|(key, item)| key.account == account && item.phase == Phase::Running)
    }

    /// The backend says how far a transfer is.
    pub(crate) fn note_progress(&self, account: &str, chat: &str, message: &str, done: u64, total: Option<u64>) {
        let key = Key::new(account, chat, message);
        let mut queue = lock(&self.transfers.queue);
        let now = Instant::now();
        if let Some(upload) = queue.uploads.get_mut(&key).filter(|upload| upload.phase == Phase::Running) {
            upload.news |= upload.done != done || total.is_some_and(|total| upload.total != Some(total));
            upload.told = true;
            upload.done = done;
            upload.total = total.or(upload.total);
            // From the last byte on it cannot be cancelled, which must not
            // wait for the next report.
            let all = upload.total.is_some_and(|total| done >= total);
            if upload.news && (all || now - upload.sent >= self.transfers.timing.report) {
                (upload.sent, upload.news) = (now, false);
                self.emit(Event::Transfer { transfer: upload.transfer(&key, TransferState::Running) });
            }
            return;
        }
        let Some(item) = queue.items.get_mut(&key).filter(|item| item.phase == Phase::Running) else { return };
        // Also one that repeats the last: it says that the download is alive.
        item.reported = Some(now);
        item.news |= item.done != done || total.is_some_and(|total| item.total != Some(total));
        item.done = done;
        item.total = total.or(item.total);
        if item.news && now - item.sent >= self.transfers.timing.report {
            (item.sent, item.news) = (now, false);
            self.emit(Event::Transfer { transfer: item.transfer(&key, TransferState::Running) });
        }
    }

    pub(crate) fn asked_by_user(&self, account: &str, chat: &str, message: &str) -> bool {
        lock(&self.transfers.queue).items.get(&Key::new(account, chat, message)).is_none_or(|item| item.manual)
    }

    /// Whether the user is waiting for the better copy of a file, which its
    /// network is being asked for.
    pub(crate) fn better_is_asked_for(&self, account: &str, chat: &str, message: &str) -> bool {
        let queue = lock(&self.transfers.queue);
        let item = queue.items.get(&Key::new(account, chat, message));
        item.is_some_and(|item| item.manual && item.phase == Phase::Running && item.quality != MediaQuality::Standard)
    }

    /// From now until some time after what it returns is dropped, history of
    /// this chat counts as shown when it arrives.
    pub(crate) fn asking_older(&self, account: &str, chat: &str) -> AskingOlder {
        let chat = (account.to_string(), chat.to_string());
        *lock(&self.transfers.queue).older.entry(chat.clone()).or_default() += 1;
        AskingOlder { hub: self.arc(), chat }
    }

    pub(crate) fn older_is_asked_for(&self, account: &str, chat: &str) -> bool {
        lock(&self.transfers.queue).older.contains_key(&(account.to_string(), chat.to_string()))
    }

    /// Takes the path of a file that is not there any more off its message.
    fn forget_file(&self, key: &Key, path: &str) {
        self.amend_media(key, |media| {
            if media.path.as_deref() == Some(path) {
                media.path = None;
            }
        });
    }

    fn amend_media(&self, key: &Key, change: impl FnOnce(&mut Media)) -> Option<Message> {
        self.amend_message(&key.account, &key.chat, &key.message, |m| {
            if let Content::Media(media) = &mut m.content {
                change(media);
            }
        })
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    use anyhow::Context;
    use confluence_core::ipc::Request;
    use serde_json::json;
    use tokio::sync::broadcast;
    use tokio::task::JoinHandle;

    use super::*;
    use crate::hub::tests::{Fake, hub_with, link, message, set, told, until};
    use crate::stickers::tests::{ENV, Folder};
    use TransferState::{Cancelled, Done, Failed, Gone, Running, Waiting};

    const BIG: u64 = 10 * MIB;

    fn quick() -> Timing {
        Timing {
            report: Duration::ZERO,
            retries: [Duration::from_millis(10); 3],
            asked: (Duration::from_millis(10), Duration::from_secs(86_400)),
            stalled: Duration::from_secs(20),
            silent: Duration::from_secs(20),
            offline: Duration::from_secs(20),
            forgiven: Duration::from_secs(3600),
            older: Duration::from_millis(50),
            look: Duration::from_secs(20),
        }
    }

    fn media(id: &str, kind: MediaKind, size: impl Into<Option<u64>>) -> Message {
        message(id, now_ms(), Content::Media(Media { kind, size: size.into(), ..Default::default() }))
    }

    /// Long enough for anything that is going to happen in the background.
    async fn settled() {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    /// A hub with the account `demo-1`, whose downloads end when the test
    /// says so.
    struct Rig {
        hub: Arc<Hub>,
        net: Arc<Fake>,
        events: broadcast::Receiver<Event>,
        free: Arc<AtomicU64>,
        dir: Folder,
    }

    impl Rig {
        fn new(name: &str, timing: Timing) -> Self {
            let free = Arc::new(AtomicU64::new(u64::MAX));
            let left = free.clone();
            let transfers = Transfers::with(timing, Box::new(move || Some(left.load(Ordering::Relaxed))));
            let (hub, dir) = hub_with(name, transfers);
            let net = Arc::new(Fake::with_downloads());
            link(&hub, "demo-1", Protocol::Demo, Some(net.clone()));
            Rig { events: hub.subscribe(), hub, net, free, dir }
        }

        /// A second account, which has the same chat and messages.
        fn another(&self, id: &str) -> Arc<Fake> {
            let net = Arc::new(Fake::with_downloads());
            link(&self.hub, id, Protocol::Demo, Some(net.clone()));
            net
        }

        /// The message is in the store, as one that came in the past.
        fn has(&self, m: Message) {
            lock(&self.hub.store).save_message(&m).unwrap();
        }

        fn arrives(&self, m: Message) {
            self.hub.upsert_message(m, false);
        }

        async fn shows(&self) {
            let request = Request::GetMessages { account: "demo-1".into(), chat: "c".into(), before: None, limit: 500 };
            assert!(matches!(self.hub.handle(request).await, Reply::Messages { .. }));
        }

        /// The user asks for a file of the first account.
        fn ask(&self, id: &str) -> JoinHandle<Result<(), String>> {
            self.ask_of("demo-1", id)
        }

        fn ask_of(&self, account: &str, id: &str) -> JoinHandle<Result<(), String>> {
            let (hub, account, message) = (self.hub.clone(), account.to_string(), id.to_string());
            tokio::spawn(async move {
                let part = MediaPart::Main;
                match hub.handle(Request::FetchMedia { account, chat: "c".into(), message, part }).await {
                    Reply::Ok => Ok(()),
                    Reply::Error { message } => Err(message),
                    other => panic!("{other:?}"),
                }
            })
        }

        async fn cancel(&self, id: &str) {
            let request = Request::CancelTransfer { account: "demo-1".into(), chat: "c".into(), message: id.into() };
            assert!(matches!(self.hub.handle(request).await, Reply::Ok));
        }

        /// Waits until these are the downloads the network is busy with.
        async fn busy_with(&self, ids: &[&str]) {
            let mut ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            ids.sort();
            until(&format!("being busy with {ids:?}, not {:?}", busy(&self.net)), || busy(&self.net) == ids).await;
        }

        /// The download ends well, as a backend would end it.
        fn delivers(&self, id: &str) -> PathBuf {
            self.brings(id, id, "file")
        }

        /// The same with a file of that name that holds that.
        fn brings(&self, id: &str, name: &str, bytes: &str) -> PathBuf {
            let path = self.hub.media_dir("demo-1").join(name);
            std::fs::write(&path, bytes).unwrap();
            let name = path.to_string_lossy().into_owned();
            let mut stored = self.stored(id);
            if let Content::Media(media) = &mut stored.content {
                media.path = Some(name.clone());
            }
            self.hub.upsert_message(stored, false);
            answer(&self.net, id, Ok(name));
            path
        }

        /// The network hears of a better copy of a photo, and tells of it as
        /// it finds the message: with the file that is here.
        fn hears_of_better(&self, id: &str, size: u64) {
            let mut stored = self.stored(id);
            if let Content::Media(media) = &mut stored.content {
                (media.quality, media.size) = (MediaQuality::Hd, Some(size));
            }
            self.hub.upsert_message(stored, false);
        }

        /// How often the network was asked for the file of a message.
        fn times(&self, id: &str) -> usize {
            self.net.asked().iter().filter(|asked| **asked == format!("fetch {id}")).count()
        }

        fn fails(&self, id: &str) {
            answer(&self.net, id, Err(anyhow!("no route to {id}")));
        }

        fn stored(&self, id: &str) -> Message {
            self.hub.get_message("demo-1", "c", id).unwrap()
        }

        fn media(&self, id: &str) -> Media {
            match self.stored(id).content {
                Content::Media(media) => media,
                other => panic!("{other:?}"),
            }
        }

        fn state(&self, id: &str) -> MediaState {
            self.media(id).state
        }

        fn is_queued(&self, id: &str) -> bool {
            lock(&self.hub.transfers.queue).items.contains_key(&Key::new("demo-1", "c", id))
        }

        async fn is_over(&self, id: &str) {
            until("the end of a transfer", || !self.is_queued(id)).await;
        }

        /// What the interfaces were told about the transfer of a message, those
        /// of others left out.
        fn told(&mut self, id: &str) -> Vec<TransferState> {
            self.told_all().into_iter().filter(|t| t.message == id).map(|t| t.state).collect()
        }

        fn told_all(&mut self) -> Vec<Transfer> {
            told(&mut self.events, |e| match e {
                Event::Transfer { transfer } => Some(transfer),
                _ => None,
            })
        }
    }

    /// The downloads that were started and not dropped, sorted.
    fn busy(net: &Fake) -> Vec<String> {
        let mut ids: Vec<_> =
            lock(net.downloads.as_ref().unwrap()).iter().filter(|(_, a)| !a.is_closed()).map(|(id, _)| id.clone()).collect();
        ids.sort();
        ids
    }

    fn answer(net: &Fake, id: &str, result: Result<String>) {
        let mut downloads = lock(net.downloads.as_ref().unwrap());
        let at = downloads.iter().position(|(message, a)| message == id && !a.is_closed()).expect(id);
        let _ = downloads.remove(at).1.send(result);
    }

    #[test]
    fn what_is_seen_once_waits_to_be_asked_for() {
        let photo = |view_once| message("m", 1, Content::Media(Media { kind: MediaKind::Image, view_once, ..Default::default() }));
        assert!(may_come(&photo(false), true) && !may_come(&photo(true), true));
    }

    #[test]
    fn what_may_come_without_being_asked_for() {
        use ChatKind::*;
        use MediaKind::*;
        let (wifi, data) = (DownloadRule::unmetered(), DownloadRule::metered());
        let mb = |n: u64| Some(n * MIB);
        for (kind, size, chat, on_wifi, on_data) in [
            (Image, mb(2), Direct, true, true),
            (Image, mb(3), Direct, true, false),
            (Image, Some(2 * MIB + 1), Group, true, false),
            (Image, mb(26), Direct, false, false),
            (Image, None, Direct, true, true),
            (Image, mb(1), Channel, true, false),
            (Voice, mb(1), Group, true, true),
            (Voice, None, Direct, true, true),
            (Audio, mb(1), Direct, true, false),
            (Audio, None, Direct, false, false),
            (Video, mb(1), Direct, true, false),
            (Video, mb(25), Channel, true, false),
            (Video, Some(25 * MIB + 1), Direct, false, false),
            (Video, None, Direct, false, false),
            (File, mb(1), Direct, false, false),
            (File, Some(0), Direct, false, false),
            (Sticker, None, Channel, true, true),
            (Sticker, mb(500), Channel, true, true),
        ] {
            assert_eq!((allows(&wifi, kind, size, chat), allows(&data, kind, size, chat)), (on_wifi, on_data), "{kind:?} {size:?} {chat:?}");
        }
        // Without a limit the size does not count, also when nobody knows it.
        let all = DownloadRule { max_mb: 0, files: true, ..wifi };
        assert!(allows(&all, File, mb(5000), Direct) && allows(&all, Video, None, Group));
        // Each switch is for its own.
        for kind in [Image, Voice, Audio, Video, File] {
            let without = DownloadRule {
                images: kind != Image,
                voice: kind != Voice,
                audio: kind != Audio,
                video: kind != Video,
                files: kind != File,
                ..all
            };
            assert_eq!([Image, Voice, Audio, Video, File, Sticker].map(|k| allows(&without, k, mb(1), Direct)).iter().filter(|a| **a).count(), 5);
            assert!(!allows(&without, kind, mb(1), Direct));
        }
        for chat in [Direct, Group, Channel] {
            let without = DownloadRule { direct: chat != Direct, groups: chat != Group, channels: chat != Channel, ..all };
            assert_eq!([Direct, Group, Channel].map(|c| allows(&without, Image, mb(1), c)).iter().filter(|a| **a).count(), 2);
            assert!(!allows(&without, Image, mb(1), chat) && allows(&without, Sticker, None, chat));
        }
    }

    #[tokio::test]
    async fn manual_goes_before_automatic() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-first", quick());
        for id in ["m1", "m2", "m3", "m4"] {
            rig.has(media(id, MediaKind::File, BIG));
        }
        let (_m1, _m2) = (rig.ask("m1"), rig.ask("m2"));
        rig.busy_with(&["m1", "m2"]).await;
        for id in ["a1", "a2"] {
            rig.arrives(media(id, MediaKind::Video, BIG));
            until("queueing", || rig.is_queued(id)).await;
        }
        let _m3 = rig.ask("m3");
        until("queueing", || rig.is_queued("m3")).await;
        let _m4 = rig.ask("m4");
        until("queueing", || rig.is_queued("m4")).await;
        // The user's in the order they were asked for, then the newest.
        for (ends, busy) in [("m1", ["m2", "m3"]), ("m2", ["m3", "m4"]), ("m3", ["a2", "m4"]), ("m4", ["a1", "a2"])] {
            rig.delivers(ends);
            rig.busy_with(&busy).await;
        }
        assert_eq!(rig.told("a1"), [Waiting, Running]);
        // Asked for by the user, one that waits is next.
        for id in ["b1", "b2"] {
            rig.arrives(media(id, MediaKind::Video, BIG));
            until("queueing", || rig.is_queued(id)).await;
        }
        let _b1 = rig.ask("b1");
        until("being asked for", || rig.hub.asked_by_user("demo-1", "c", "b1") && rig.is_queued("b1")).await;
        rig.delivers("a1");
        rig.busy_with(&["a2", "b1"]).await;
    }

    #[tokio::test]
    async fn second_request_joins_the_first() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-join", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        rig.busy_with(&["m"]).await;
        assert!(!rig.hub.transfer_is_manual("demo-1", "c", "m"));
        let (one, two) = (rig.ask("m"), rig.ask("m"));
        until("being asked for", || rig.hub.transfer_is_manual("demo-1", "c", "m")).await;
        settled().await;
        rig.delivers("m");
        assert_eq!((one.await.unwrap(), two.await.unwrap()), (Ok(()), Ok(())));
        assert_eq!(rig.net.asked(), ["fetch m"]);
        assert_eq!(rig.told("m"), [Running, Done]);
        // One nobody knows is the user's.
        assert!(rig.hub.transfer_is_manual("demo-1", "c", "m"));
    }

    #[tokio::test]
    async fn at_most_three_run_and_two_per_account() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-limits", quick());
        let (second, third) = (rig.another("demo-2"), rig.another("demo-3"));
        let mut asked = Vec::new();
        for account in ["demo-1", "demo-2", "demo-3"] {
            for id in ["m1", "m2", "m3"] {
                rig.has(Message { account: account.into(), ..media(id, MediaKind::Video, BIG) });
                asked.push(rig.ask_of(account, id));
                until("queueing", || lock(&rig.hub.transfers.queue).items.len() == asked.len()).await;
            }
        }
        rig.busy_with(&["m1", "m2"]).await;
        assert_eq!((busy(&second), busy(&third)), (vec!["m1".to_string()], vec![]));
        // Its place goes to the first in line that may have it.
        answer(&second, "m1", Err(anyhow!("no")));
        until("the next one", || busy(&second) == ["m2"]).await;
        rig.fails("m1");
        rig.busy_with(&["m2", "m3"]).await;
        rig.fails("m2");
        until("the next one", || busy(&second) == ["m2", "m3"]).await;
        assert!(busy(&third).is_empty());
        rig.fails("m3");
        until("the next one", || busy(&third) == ["m1"]).await;
        settled().await;
        assert_eq!((busy(&rig.net).len(), busy(&second).len(), busy(&third).len()), (0, 2, 1));
    }

    #[tokio::test]
    async fn light_transfers_do_not_wait_for_a_slot() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-light", quick());
        for id in ["v1", "v2", "v3"] {
            rig.has(media(id, MediaKind::Video, BIG));
        }
        let _videos = ["v1", "v2", "v3"].map(|id| rig.ask(id));
        rig.busy_with(&["v1", "v2"]).await;
        let notes: Vec<String> = (0..4).map(|n| format!("n{n}")).collect();
        for id in &notes {
            rig.arrives(media(id, MediaKind::Voice, None));
        }
        rig.arrives(media("s", MediaKind::Sticker, 3 * MIB));
        rig.arrives(media("p", MediaKind::Image, MIB));
        rig.busy_with(&["n0", "n1", "n2", "n3", "p", "s", "v1", "v2"]).await;
        // They have a limit of their own.
        rig.arrives(media("q", MediaKind::Image, MIB));
        until("queueing", || rig.is_queued("q")).await;
        settled().await;
        assert!(!busy(&rig.net).contains(&"q".to_string()));
        rig.delivers("n0");
        until("the next one", || busy(&rig.net).contains(&"q".to_string())).await;
        // An image a byte larger is not light.
        rig.arrives(media("r", MediaKind::Image, MIB + 1));
        until("queueing", || rig.is_queued("r")).await;
        rig.delivers("n1");
        settled().await;
        assert!(!busy(&rig.net).contains(&"r".to_string()));
    }

    #[tokio::test]
    async fn cancel_drops_the_backend_future_and_declines() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-cancel", quick());
        for id in ["m1", "m2", "m3"] {
            rig.has(media(id, MediaKind::Video, BIG));
        }
        let asked = ["m1", "m2", "m3"].map(|id| rig.ask(id));
        rig.busy_with(&["m1", "m2"]).await;
        rig.cancel("m1").await;
        // Over once the answer is there.
        assert!(!busy(&rig.net).contains(&"m1".to_string()) && !rig.is_queued("m1"));
        assert_eq!((rig.state("m1"), rig.media("m1").path), (MediaState::Declined, None));
        rig.busy_with(&["m2", "m3"]).await;
        assert_eq!(rig.told("m1"), [Running, Cancelled]);
        // One that waits.
        rig.has(media("m4", MediaKind::Video, BIG));
        let m4 = rig.ask("m4");
        until("queueing", || rig.is_queued("m4")).await;
        rig.cancel("m4").await;
        assert_eq!(rig.state("m4"), MediaState::Declined);
        assert_eq!(rig.told("m4"), [Waiting, Cancelled]);
        assert_eq!(m4.await.unwrap(), Err("Cancelled".into()));
        // Nothing to cancel is no error.
        rig.cancel("m4").await;
        rig.cancel("nobody").await;
        let [m1, m2, _] = asked;
        assert_eq!(m1.await.unwrap(), Err("Cancelled".into()));
        rig.delivers("m2");
        assert_eq!(m2.await.unwrap(), Ok(()));
    }

    #[tokio::test]
    async fn what_is_dropped_while_it_comes_does_not_come() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-drop", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        rig.busy_with(&["m"]).await;
        let drop = Request::DropMedia { account: "demo-1".into(), chat: "c".into(), message: "m".into() };
        assert!(matches!(rig.hub.handle(drop).await, Reply::Ok));
        assert!(busy(&rig.net).is_empty() && !rig.is_queued("m"));
        assert_eq!((rig.state("m"), rig.media("m").path), (MediaState::Declined, None));
        rig.shows().await;
        settled().await;
        assert!(!rig.is_queued("m"));
    }

    #[tokio::test]
    async fn declined_is_skipped_until_asked_for() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-declined", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        rig.busy_with(&["m"]).await;
        rig.cancel("m").await;
        // Neither when it is shown nor when it comes again, as it does for
        // every reaction, from a backend that does not know of it.
        rig.shows().await;
        rig.arrives(media("m", MediaKind::Image, BIG));
        settled().await;
        assert!(!rig.is_queued("m"));
        assert_eq!(rig.state("m"), MediaState::Declined);
        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        rig.delivers("m");
        assert_eq!(asked.await.unwrap(), Ok(()));
        assert_eq!(rig.state("m"), MediaState::Remote);
    }

    #[tokio::test]
    async fn gone_and_failed_are_stored_on_the_message() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-gone", quick());
        rig.arrives(media("a", MediaKind::Image, BIG));
        rig.has(media("m", MediaKind::File, BIG));
        rig.busy_with(&["a"]).await;
        // At once, also when nobody asked.
        answer(&rig.net, "a", Err::<String, _>(MediaGone).context("asking the server"));
        rig.is_over("a").await;
        assert_eq!(rig.state("a"), MediaState::Gone);
        assert_eq!(rig.told("a"), [Running, Gone]);
        rig.shows().await;
        settled().await;
        assert!(!rig.is_queued("a"));
        // The user may ask all the same.
        let asked = rig.ask("a");
        rig.busy_with(&["a"]).await;
        answer(&rig.net, "a", Err(MediaGone.into()));
        assert_eq!(asked.await.unwrap(), Err("The file is no longer on the server".into()));
        assert_eq!(rig.state("a"), MediaState::Gone);

        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        rig.fails("m");
        assert_eq!(asked.await.unwrap(), Err("no route to m".into()));
        assert_eq!(rig.state("m"), MediaState::Failed);
        // An edit of its text keeps that; another file starts anew.
        let edited = |size: u64| {
            let mut m = media("m", MediaKind::File, size);
            if let Content::Media(media) = &mut m.content {
                media.caption = Some("edited".into());
            }
            m
        };
        rig.arrives(edited(BIG));
        assert_eq!(rig.state("m"), MediaState::Failed);
        rig.arrives(edited(BIG + 1));
        assert_eq!(rig.state("m"), MediaState::Remote);
    }

    #[tokio::test]
    async fn automatic_failure_is_retried_three_times_then_stored() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-retry", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        for _ in 0..3 {
            rig.busy_with(&["m"]).await;
            rig.fails("m");
            until("waiting again", || busy(&rig.net).is_empty()).await;
            assert_eq!(rig.state("m"), MediaState::Remote);
        }
        rig.busy_with(&["m"]).await;
        assert_eq!(rig.told("m"), [Running, Waiting, Running, Waiting, Running, Waiting, Running]);
        rig.fails("m");
        rig.is_over("m").await;
        assert_eq!(rig.state("m"), MediaState::Failed);
        let told = rig.told_all();
        assert_eq!((told[0].state, told[0].error.as_deref()), (Failed, Some("no route to m")));
        settled().await;
        assert_eq!(rig.net.asked().len(), 4);

        // Between two attempts it waits, unless its account connects again.
        let timing = Timing { retries: [Duration::from_secs(20); 3], ..quick() };
        let rig = Rig::new("transfers-reconnect", timing);
        rig.arrives(media("m", MediaKind::Image, BIG));
        rig.busy_with(&["m"]).await;
        rig.fails("m");
        settled().await;
        assert!(rig.is_queued("m") && busy(&rig.net).is_empty());
        rig.hub.account_state("demo-1", AccountState::Connecting);
        rig.hub.account_state("demo-1", AccountState::Online);
        rig.busy_with(&["m"]).await;
        // Or the user asks: then its failure is one at once.
        rig.fails("m");
        settled().await;
        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        rig.fails("m");
        assert!(asked.await.unwrap().is_err());
        assert_eq!(rig.state("m"), MediaState::Failed);
    }

    #[tokio::test]
    async fn a_network_that_asks_to_wait_or_refuses_is_obeyed() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-wait", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        // More often than it would be tried again.
        for _ in 0..5 {
            rig.busy_with(&["m"]).await;
            answer(&rig.net, "m", Err(RetryAfter(Duration::from_millis(20)).into()));
            until("waiting again", || busy(&rig.net).is_empty()).await;
        }
        rig.busy_with(&["m"]).await;
        answer(&rig.net, "m", Err(RetryAfter(Duration::from_secs(20)).into()));
        settled().await;
        // That the account connects does not shorten it.
        rig.hub.account_state("demo-1", AccountState::Connecting);
        rig.hub.account_state("demo-1", AccountState::Online);
        settled().await;
        assert!(rig.is_queued("m") && busy(&rig.net).is_empty());
        rig.told_all();

        rig.arrives(media("r", MediaKind::Image, BIG));
        rig.busy_with(&["r"]).await;
        answer(&rig.net, "r", Err::<String, _>(Refused("Not for this account".into())).context("asking"));
        rig.is_over("r").await;
        assert_eq!(rig.state("r"), MediaState::Failed);
        let told = rig.told_all();
        assert_eq!((told[1].state, told[1].error.as_deref()), (Failed, Some("Not for this account")));
    }

    #[tokio::test]
    async fn a_wait_of_nothing_or_without_end_is_kept_in_bounds() {
        let _guard = lock(&ENV);
        assert_eq!(Timing::default().asked, (Duration::from_secs(5), Duration::from_secs(86_400)));
        let timing = Timing { asked: (Duration::from_millis(60), Duration::from_millis(300)), ..quick() };
        let mut rig = Rig::new("transfers-bounds", timing);
        rig.arrives(media("m", MediaKind::Image, BIG));
        // A moment that is over already: not asked again and again.
        let began = Instant::now();
        for _ in 0..4 {
            rig.busy_with(&["m"]).await;
            answer(&rig.net, "m", Err(RetryAfter(Duration::ZERO).into()));
            until("waiting again", || busy(&rig.net).is_empty()).await;
        }
        rig.busy_with(&["m"]).await;
        assert!(began.elapsed() >= Duration::from_millis(240));
        assert_eq!(rig.told("m").len(), 9);
        // More than a clock can hold: the others go on, and it has its turn.
        rig.arrives(media("n", MediaKind::Image, BIG));
        rig.busy_with(&["m", "n"]).await;
        for id in ["m", "n"] {
            answer(&rig.net, id, Err(RetryAfter(Duration::from_secs(u64::MAX)).into()));
        }
        until("both waiting", || busy(&rig.net).is_empty()).await;
        rig.arrives(media("o", MediaKind::Image, BIG));
        rig.busy_with(&["o"]).await;
        rig.delivers("o");
        rig.busy_with(&["m", "n"]).await;
        rig.delivers("m");
        rig.is_over("m").await;
        assert_eq!(rig.state("m"), MediaState::Remote);
    }

    #[tokio::test]
    async fn what_breaks_while_it_is_looked_after_is_over() {
        let _guard = lock(&ENV);
        // A wait no clock can hold breaks it, with the queue locked.
        let mut rig = Rig::new("transfers-broken", Timing { retries: [Duration::MAX; 3], ..quick() });
        for id in ["a", "b"] {
            rig.arrives(media(id, MediaKind::Image, BIG));
        }
        rig.busy_with(&["a", "b"]).await;
        rig.fails("a");
        rig.is_over("a").await;
        assert_eq!(rig.state("a"), MediaState::Failed);
        let told = rig.told_all();
        let last = told.iter().rfind(|t| t.message == "a").unwrap();
        assert_eq!((last.state, last.error.as_deref()), (Failed, Some("The download stopped responding")));
        rig.fails("b");
        rig.is_over("b").await;
        // They keep nobody's place, and can be asked for again.
        rig.arrives(media("c", MediaKind::Image, BIG));
        let asked = rig.ask("a");
        rig.busy_with(&["a", "c"]).await;
        rig.delivers("a");
        assert_eq!(asked.await.unwrap(), Ok(()));
        rig.cancel("c").await;
        assert_eq!(rig.state("c"), MediaState::Declined);
    }

    #[tokio::test]
    async fn manual_failure_is_stored_at_once() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-manual", quick());
        rig.has(media("m", MediaKind::Image, BIG));
        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        rig.fails("m");
        assert_eq!(asked.await.unwrap(), Err("no route to m".into()));
        assert_eq!(rig.state("m"), MediaState::Failed);
        let told = rig.told_all();
        assert_eq!(told.iter().map(|t| t.state).collect::<Vec<_>>(), [Running, Failed]);
        assert_eq!((told[0].done, told[0].total, told[1].error.as_deref()), (0, Some(BIG), Some("no route to m")));
        settled().await;
        // Nor does it start by itself when the chat is opened again.
        rig.shows().await;
        settled().await;
        assert_eq!(rig.net.asked().len(), 1);
        // What nobody can fetch.
        assert_eq!(rig.ask("nobody").await.unwrap(), Err("no such message".into()));
        rig.has(message("text", 1, Content::Text { body: "x".into() }));
        assert_eq!(rig.ask("text").await.unwrap(), Err("The message has no file".into()));
    }

    #[tokio::test]
    async fn automatic_waits_for_the_account_to_connect() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-offline", quick());
        rig.hub.account_state("demo-1", AccountState::Connecting);
        rig.arrives(media("m", MediaKind::Image, BIG));
        until("queueing", || rig.is_queued("m")).await;
        settled().await;
        assert!(rig.net.asked().is_empty());
        assert_eq!(rig.told("m"), [Waiting]);
        // The user does not wait; what was to come still does.
        assert_eq!(rig.ask("m").await.unwrap(), Err("The account is not connected".into()));
        assert_eq!((rig.state("m"), rig.is_queued("m")), (MediaState::Remote, true));
        assert!(rig.told("m").is_empty());
        // Of what was not to come, the message says so.
        rig.has(media("f", MediaKind::File, BIG));
        assert_eq!(rig.ask("f").await.unwrap(), Err("The account is not connected".into()));
        assert_eq!(rig.state("f"), MediaState::Failed);
        let told = rig.told_all();
        assert_eq!((told.len(), told[0].state, told[0].error.as_deref()), (1, Failed, Some("The account is not connected")));

        rig.hub.account_state("demo-1", AccountState::Online);
        rig.busy_with(&["m"]).await;
        // One that was asked for and has not started when the connection goes.
        rig.arrives(media("n", MediaKind::Image, BIG));
        rig.busy_with(&["m", "n"]).await;
        let asked = rig.ask("f");
        until("queueing", || rig.is_queued("f")).await;
        rig.hub.account_state("demo-1", AccountState::Offline);
        assert_eq!(asked.await.unwrap(), Err("The account is not connected".into()));
    }

    #[tokio::test]
    async fn what_waits_for_an_account_does_not_pile_up() {
        let _guard = lock(&ENV);
        let photo = |n: usize| Message { ts: 1000 + n as i64, ..media(&format!("m{n:03}"), MediaKind::Image, None) };
        let mut rig = Rig::new("transfers-pile", quick());
        rig.hub.account_state("demo-1", AccountState::Offline);
        (0..KEPT_OFFLINE + 3).for_each(|n| rig.has(photo(n)));
        rig.shows().await;
        until("queueing", || rig.is_queued("m202")).await;
        // The oldest of all is the last that is dropped.
        until("dropping the oldest", || lock(&rig.hub.transfers.queue).items.len() == KEPT_OFFLINE).await;
        assert!(rig.is_queued("m003") && !rig.is_queued("m002"));
        assert_eq!(rig.told_all().iter().filter(|t| t.state == Cancelled).count(), 3);

        // Nor for long.
        assert_eq!(Timing::default().offline, Duration::from_secs(600));
        let mut rig = Rig::new("transfers-tired", Timing { offline: Duration::from_millis(100), ..quick() });
        rig.hub.account_state("demo-1", AccountState::Offline);
        (0..3).for_each(|n| rig.has(photo(n)));
        rig.shows().await;
        let mut told = Vec::new();
        while told.len() < 6 {
            tokio::time::sleep(Duration::from_millis(5)).await;
            told.extend(rig.told_all());
        }
        assert_eq!(told.iter().map(|t| t.state).collect::<Vec<_>>(), [[Waiting; 3], [Cancelled; 3]].concat());
        assert!(lock(&rig.hub.transfers.queue).items.is_empty());
        // They come the next time they are shown.
        assert_eq!(rig.state("m000"), MediaState::Remote);
        rig.hub.account_state("demo-1", AccountState::Online);
        settled().await;
        assert!(rig.net.asked().is_empty());
        rig.shows().await;
        // The newest first.
        rig.busy_with(&["m001", "m002"]).await;
    }

    #[tokio::test]
    async fn failed_is_fetched_again_after_six_hours_when_shown() {
        let _guard = lock(&ENV);
        assert_eq!(Timing::default().forgiven, Duration::from_secs(6 * 3600));
        let timing = Timing { retries: [Duration::ZERO; 3], forgiven: Duration::from_millis(400), ..quick() };
        let rig = Rig::new("transfers-forgiven", timing);
        rig.arrives(media("m", MediaKind::Image, BIG));
        for _ in 0..4 {
            rig.busy_with(&["m"]).await;
            rig.fails("m");
            until("the attempt to end", || busy(&rig.net).is_empty()).await;
        }
        rig.is_over("m").await;
        assert_eq!(rig.state("m"), MediaState::Failed);
        rig.shows().await;
        settled().await;
        assert!(!rig.is_queued("m"));
        tokio::time::sleep(Duration::from_millis(400)).await;
        // Being told of it again is not being shown.
        rig.arrives(media("m", MediaKind::Image, BIG));
        settled().await;
        assert!(!rig.is_queued("m"));
        rig.shows().await;
        rig.busy_with(&["m"]).await;
        assert_eq!(rig.state("m"), MediaState::Remote);
        // It has all its attempts again.
        rig.fails("m");
        rig.busy_with(&["m"]).await;

        // A failure of an earlier run of the service.
        let rig = Rig::new("transfers-before", quick());
        let mut m = media("m", MediaKind::Image, BIG);
        if let Content::Media(media) = &mut m.content {
            media.state = MediaState::Failed;
        }
        rig.has(m);
        rig.shows().await;
        rig.busy_with(&["m"]).await;
    }

    #[tokio::test]
    async fn missing_file_counts_as_not_here() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-missing", quick());
        let with_path = |id: &str, kind, path: &str| {
            let mut m = media(id, kind, BIG);
            if let Content::Media(media) = &mut m.content {
                media.path = Some(path.into());
            }
            m
        };
        rig.has(with_path("a", MediaKind::Image, "/nonexistent/a.jpg"));
        rig.has(with_path("f", MediaKind::File, "/nonexistent/f.pdf"));
        // What has not left is not looked for elsewhere.
        let mine = with_path("mine", MediaKind::Image, "/nonexistent/mine.jpg");
        rig.has(Message { outgoing: true, status: Delivery::Failed, ..mine });
        rig.shows().await;
        rig.busy_with(&["a"]).await;
        assert_eq!(rig.media("a").path, None);
        // Also when it is not one that comes by itself.
        assert_eq!(rig.media("f").path, None);
        assert_eq!(rig.media("mine").path.as_deref(), Some("/nonexistent/mine.jpg"));
        let _asked = rig.ask("f");
        rig.busy_with(&["a", "f"]).await;
        // One that is here is not fetched.
        let path = rig.delivers("a");
        rig.is_over("a").await;
        rig.shows().await;
        rig.arrives(rig.stored("a"));
        settled().await;
        assert!(!rig.is_queued("a"));
        // Until it is not.
        std::fs::remove_file(path).unwrap();
        rig.shows().await;
        rig.busy_with(&["a", "f"]).await;
    }

    #[tokio::test]
    async fn a_better_copy_is_fetched_though_the_plain_one_is_here() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-better", quick());
        rig.arrives(media("m", MediaKind::Image, 5));
        rig.busy_with(&["m"]).await;
        let plain = rig.brings("m", "plain.jpg", "plain");
        rig.is_over("m").await;
        rig.told_all();
        rig.hears_of_better("m", 6);
        // Until it comes there is something to look at.
        assert_eq!(rig.media("m").path.as_deref(), plain.to_str());
        rig.busy_with(&["m"]).await;
        assert!(plain.exists());
        let better = rig.brings("m", "better.jpg", "better");
        rig.is_over("m").await;
        assert_eq!((rig.media("m").path.as_deref(), rig.told("m")), (better.to_str(), vec![Running, Done]));
        until("the plain one to go", || !plain.exists()).await;
        // Then it is here.
        assert_eq!(rig.ask("m").await.unwrap(), Ok(()));
        rig.shows().await;
        settled().await;
        assert_eq!(rig.times("m"), 2);

        // Where it may not come by itself the first tap brings it.
        rig.arrives(media("n", MediaKind::Image, 5));
        rig.busy_with(&["n"]).await;
        let plain = rig.brings("n", "plain-n.jpg", "plain");
        rig.is_over("n").await;
        set(&rig.hub, json!({"auto_download": {"unmetered": {"images": false}}})).await.unwrap();
        rig.hears_of_better("n", 6);
        rig.shows().await;
        settled().await;
        assert_eq!((rig.times("n"), rig.media("n").path.as_deref()), (1, plain.to_str()));
        let asked = rig.ask("n");
        rig.busy_with(&["n"]).await;
        let better = rig.brings("n", "better-n.jpg", "better");
        assert_eq!(asked.await.unwrap(), Ok(()));
        assert_eq!(rig.media("n").path.as_deref(), better.to_str());
    }

    #[tokio::test]
    async fn a_better_copy_that_is_heard_of_while_the_plain_one_comes_follows_it() {
        let _guard = lock(&ENV);
        for manual in [false, true] {
            let mut rig = Rig::new(&format!("transfers-overtaken-{manual}"), quick());
            if manual {
                set(&rig.hub, json!({"auto_download": {"unmetered": {"images": false}}})).await.unwrap();
            }
            rig.arrives(media("m", MediaKind::Image, 5));
            let asked = manual.then(|| rig.ask("m"));
            rig.busy_with(&["m"]).await;
            rig.hears_of_better("m", 6);
            settled().await;
            assert_eq!(rig.times("m"), 1);
            let plain = rig.brings("m", "plain.jpg", "plain");
            until("the better one to be asked for", || rig.times("m") == 2).await;
            assert_eq!(rig.media("m").path.as_deref(), plain.to_str());
            let better = rig.brings("m", "better.jpg", "better");
            rig.is_over("m").await;
            if let Some(asked) = asked {
                assert_eq!(asked.await.unwrap(), Ok(()));
            }
            assert_eq!(rig.media("m").path.as_deref(), better.to_str());
            assert_eq!(rig.told("m").iter().filter(|state| **state == Done).count(), 1);
        }

        // It may be the better one already that came.
        let rig = Rig::new("transfers-in-time", quick());
        rig.arrives(media("m", MediaKind::Image, 5));
        rig.busy_with(&["m"]).await;
        rig.hears_of_better("m", 6);
        let better = rig.brings("m", "better.jpg", "better");
        rig.is_over("m").await;
        settled().await;
        assert_eq!((rig.times("m"), rig.media("m").path.as_deref()), (1, better.to_str()));

        // One that may not come by itself does not, and the plain one is shown.
        let rig = Rig::new("transfers-overtaken-large", quick());
        set(&rig.hub, json!({"auto_download": {"unmetered": {"max_mb": 1}}})).await.unwrap();
        rig.arrives(media("m", MediaKind::Image, 5));
        rig.busy_with(&["m"]).await;
        rig.hears_of_better("m", BIG);
        let plain = rig.brings("m", "plain.jpg", "plain");
        rig.is_over("m").await;
        rig.shows().await;
        settled().await;
        assert_eq!((rig.times("m"), rig.media("m").path.as_deref()), (1, plain.to_str()));
        // Nor does one that waited as the plain one, and is the other now.
        let rig = Rig::new("transfers-grown", quick());
        set(&rig.hub, json!({"auto_download": {"unmetered": {"max_mb": 10}}})).await.unwrap();
        for id in ["a", "b", "m"] {
            rig.has(Message { ts: now_ms() - if id == "m" { 9 } else { 5 }, ..media(id, MediaKind::Image, 2 * MIB) });
        }
        rig.shows().await;
        rig.busy_with(&["a", "b"]).await;
        until("the third one to wait", || rig.is_queued("m")).await;
        rig.hears_of_better("m", 2 * BIG);
        settled().await;
        rig.fails("a");
        rig.fails("b");
        rig.is_over("m").await;
        assert_eq!((rig.times("m"), rig.state("m")), (0, MediaState::Remote));
    }

    #[tokio::test]
    async fn a_file_that_became_another_one_on_the_way_is_fetched_again() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-another", quick());
        rig.arrives(media("m", MediaKind::Image, 5));
        rig.busy_with(&["m"]).await;
        // Its author put another one in its place.
        rig.arrives(Message { edited: true, ts: rig.stored("m").ts, ..media("m", MediaKind::Image, 7) });
        rig.brings("m", "m.jpg", "first");
        until("the other one to be asked for", || rig.times("m") == 2).await;
        assert_eq!(rig.media("m").path, None);
        let path = rig.brings("m", "m.jpg", "another");
        rig.is_over("m").await;
        assert_eq!(rig.media("m").path.as_deref(), path.to_str());
    }

    #[tokio::test]
    async fn the_plain_copy_has_to_do_when_there_is_no_better_one_to_be_had() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-lesser", quick());
        rig.arrives(media("m", MediaKind::Image, 5));
        rig.busy_with(&["m"]).await;
        let plain = rig.brings("m", "plain.jpg", "plain");
        rig.is_over("m").await;
        rig.hears_of_better("m", 6);
        rig.busy_with(&["m"]).await;
        rig.told_all();
        // The network has it no more just now, and says which one there is.
        let there = || Ok(plain.to_string_lossy().into_owned());
        answer(&rig.net, "m", there());
        rig.is_over("m").await;
        assert_eq!((rig.told("m"), rig.state("m")), (vec![Done], MediaState::Remote));
        assert_eq!(rig.media("m").path.as_deref(), plain.to_str());
        // It is not asked for with every look at the chat, but with a tap.
        rig.shows().await;
        settled().await;
        assert_eq!(rig.times("m"), 2);
        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        answer(&rig.net, "m", there());
        assert_eq!(asked.await.unwrap(), Ok(()));
        // Without a connection it is what there is to look at.
        rig.hub.account_state("demo-1", AccountState::Offline);
        assert_eq!(rig.ask("m").await.unwrap(), Ok(()));
        assert_eq!((rig.times("m"), rig.state("m")), (3, MediaState::Remote));
        rig.hub.account_state("demo-1", AccountState::Online);

        // Asked by the user, it finds out that there is none any more, and says
        // so while it still looks for the plain one.
        rig.arrives(media("n", MediaKind::File, 5));
        let plain_of = |id: &str| Message { ts: rig.stored(id).ts, ..media(id, MediaKind::File, 5) };
        rig.hears_of_better("n", 6);
        // One that is only late does not take its place.
        rig.arrives(plain_of("n"));
        assert_eq!(rig.media("n").quality, MediaQuality::Hd);
        let asked = rig.ask("n");
        rig.busy_with(&["n"]).await;
        rig.arrives(plain_of("n"));
        assert_eq!((rig.media("n").quality, rig.media("n").size), (MediaQuality::Standard, Some(5)));
        let path = rig.brings("n", "plain-n.pdf", "plain");
        assert_eq!(asked.await.unwrap(), Ok(()));
        assert_eq!((rig.times("n"), rig.media("n").path.as_deref()), (1, path.to_str()));
    }

    #[tokio::test]
    async fn metered_flip_stops_what_the_rule_forbids() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-metered", quick());
        rig.arrives(media("a", MediaKind::Video, BIG));
        rig.arrives(media("small", MediaKind::Image, 2 * MIB - 5));
        rig.has(media("m", MediaKind::Video, BIG));
        rig.busy_with(&["a", "small"]).await;
        rig.delivers("small");
        let _asked = rig.ask("m");
        rig.busy_with(&["a", "m"]).await;
        let metered = |metered| rig.hub.handle(Request::NetworkHint { metered });
        metered(true).await;
        rig.busy_with(&["m"]).await;
        rig.is_over("a").await;
        assert_eq!(rig.state("a"), MediaState::Remote);
        // While it lasts it does not start, and nobody is told of it.
        rig.shows().await;
        settled().await;
        assert!(!rig.is_queued("a"));
        metered(false).await;
        rig.shows().await;
        rig.busy_with(&["a", "m"]).await;
        assert_eq!(rig.told("a"), [Running, Cancelled, Running]);

        // The settings do the same.
        set(&rig.hub, json!({"auto_download": {"unmetered": {"video": false}}})).await.unwrap();
        rig.busy_with(&["m"]).await;
        rig.is_over("a").await;
        assert_eq!(rig.state("a"), MediaState::Remote);
        assert!(rig.is_queued("m"));
    }

    #[tokio::test]
    async fn the_connection_is_looked_at_while_something_comes_by_itself() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-watch", Timing { look: Duration::from_millis(30), ..quick() });
        let watching = || lock(&rig.hub.transfers.queue).watching;
        rig.arrives(media("a", MediaKind::Video, BIG));
        rig.busy_with(&["a"]).await;
        assert!(watching());
        // Nobody says that it changed.
        rig.hub.network.hint(true);
        rig.busy_with(&[]).await;
        until("not looking any more", || !watching()).await;
        // What the user asks for needs no looking.
        let _asked = rig.ask("a");
        rig.busy_with(&["a"]).await;
        assert!(!watching());
    }

    #[tokio::test]
    async fn rules_are_read_again_when_a_waiting_transfer_starts() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-rules", quick());
        for id in ["m1", "m2"] {
            rig.has(media(id, MediaKind::File, BIG));
        }
        let _asked = ["m1", "m2"].map(|id| rig.ask(id));
        rig.busy_with(&["m1", "m2"]).await;
        rig.arrives(media("v", MediaKind::Video, BIG));
        rig.arrives(media("p", MediaKind::Image, BIG));
        until("queueing", || rig.is_queued("v") && rig.is_queued("p")).await;
        set(&rig.hub, json!({"auto_download": {"unmetered": {"video": false}}})).await.unwrap();
        settled().await;
        assert!(rig.is_queued("v"));
        rig.delivers("m1");
        rig.busy_with(&["m2", "p"]).await;
        rig.delivers("m2");
        rig.is_over("v").await;
        assert_eq!((rig.state("v"), rig.told("v")), (MediaState::Remote, vec![Waiting, Cancelled]));
        assert!(!rig.net.asked().contains(&"fetch v".to_string()));
    }

    #[tokio::test]
    async fn disk_full_is_reported_as_not_enough_free_space() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-disk", quick());
        rig.free.store(BIG + ROOM - 1, Ordering::Relaxed);
        rig.arrives(media("a", MediaKind::Image, BIG));
        until("its end", || rig.state("a") == MediaState::Failed).await;
        rig.has(media("m", MediaKind::File, BIG));
        assert_eq!(rig.ask("m").await.unwrap(), Err("Not enough free space".into()));
        assert_eq!(rig.state("m"), MediaState::Failed);
        // It did not even start, and is not tried again.
        settled().await;
        assert!(rig.net.asked().is_empty());
        assert_eq!(rig.told("a"), [Failed]);
        // A size nobody knows may fit.
        rig.arrives(media("s", MediaKind::Sticker, None));
        rig.busy_with(&["s"]).await;
        rig.free.store(BIG + ROOM, Ordering::Relaxed);
        rig.arrives(media("b", MediaKind::Image, BIG));
        rig.busy_with(&["b", "s"]).await;
        // It fills up on the way.
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        answer(&rig.net, "b", Err::<String, _>(full).context("writing the file"));
        rig.is_over("b").await;
        let told = rig.told_all();
        let last = told.iter().rfind(|t| t.message == "b").unwrap();
        assert_eq!((last.state, last.error.as_deref()), (Failed, Some("Not enough free space")));
        assert_eq!(rig.state("b"), MediaState::Failed);
    }

    #[tokio::test]
    async fn progress_is_thinned_to_four_a_second() {
        let _guard = lock(&ENV);
        assert_eq!(Timing::default().report, Duration::from_millis(250));
        let mut rig = Rig::new("transfers-progress", Timing { report: Duration::from_millis(100), ..quick() });
        rig.has(media("m", MediaKind::File, None));
        let asked = rig.ask("m");
        rig.busy_with(&["m"]).await;
        let began = std::time::Instant::now();
        let mut done = 0;
        while began.elapsed() < Duration::from_millis(550) {
            done += 1;
            rig.hub.transfer_progress("demo-1", "c", "m", done, Some(1000));
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        rig.delivers("m");
        asked.await.unwrap().unwrap();
        let told = rig.told_all();
        assert_eq!((told[0].state, told[0].done, told[0].total), (Running, 0, None));
        let counts: Vec<u64> = told[1..told.len() - 1].iter().map(|t| t.done).collect();
        // Five in that time, and the last one before the end.
        assert!((3..=6).contains(&counts.len()) && counts.is_sorted(), "{counts:?}");
        assert_eq!(counts.last(), Some(&done));
        assert!(told[1..].iter().all(|t| t.total == Some(1000)));
        assert_eq!((told.last().unwrap().state, told.last().unwrap().done), (Done, 1000));
        // Of what the queue does not know nothing is said.
        rig.hub.transfer_progress("demo-1", "c", "m", 5, None);
        assert!(rig.told_all().is_empty());
    }

    #[tokio::test]
    async fn a_download_that_stops_responding_is_given_up() {
        let _guard = lock(&ENV);
        let (stalled, silent) = (Timing::default().stalled, Timing::default().silent);
        assert_eq!((stalled, silent), (Duration::from_secs(90), Duration::from_secs(600)));
        let timing = Timing { stalled: Duration::from_millis(150), silent: Duration::from_millis(400), ..quick() };
        let rig = Rig::new("transfers-stalled", timing);
        for id in ["quiet", "alive"] {
            rig.has(media(id, MediaKind::File, BIG));
        }
        let began = std::time::Instant::now();
        let (quiet, alive) = (rig.ask("quiet"), rig.ask("alive"));
        rig.busy_with(&["alive", "quiet"]).await;
        // One that repeats its count is alive.
        while began.elapsed() < Duration::from_millis(600) {
            rig.hub.transfer_progress("demo-1", "c", "alive", 7, None);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(quiet.await.unwrap(), Err("The download stopped responding".into()));
        assert_eq!(rig.state("quiet"), MediaState::Failed);
        rig.busy_with(&["alive"]).await;
        assert_eq!(alive.await.unwrap(), Err("The download stopped responding".into()));
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(busy(&rig.net).is_empty());
    }

    #[tokio::test]
    async fn history_is_fetched_only_for_the_focused_chat() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-history", quick());
        let page = |chat: &str, id: &str| {
            let m = Message { chat: chat.into(), ts: 1000, ..media(id, MediaKind::Image, BIG) };
            rig.hub.upsert_messages(vec![m]);
        };
        page("c", "m1");
        settled().await;
        assert!(rig.net.asked().is_empty());
        rig.hub.set_focus(Some(("demo-1".into(), "c".into())));
        page("c", "m2");
        page("other", "o1");
        rig.busy_with(&["m2"]).await;
        settled().await;
        assert_eq!(rig.net.asked(), ["fetch m2"]);
        rig.hub.set_focus(None);
        // While older messages are asked for, and a moment longer.
        let mut slow = Fake::with_downloads();
        slow.older = Duration::from_millis(100);
        let slow = Arc::new(slow);
        link(&rig.hub, "demo-2", Protocol::Demo, Some(slow.clone()));
        let page = |chat: &str, id: &str| {
            let m = Message { account: "demo-2".into(), chat: chat.into(), ts: 1000, ..media(id, MediaKind::Sticker, None) };
            rig.hub.upsert_messages(vec![m]);
        };
        let hub = rig.hub.clone();
        let asked = tokio::spawn(async move { hub.handle(Request::LoadOlder { account: "demo-2".into(), chat: "c".into() }).await });
        until("asking", || rig.hub.older_is_asked_for("demo-2", "c")).await;
        page("c", "m1");
        page("other", "o1");
        assert!(matches!(asked.await.unwrap(), Reply::Messages { more: false, .. }));
        page("c", "m2");
        until("both", || busy(&slow) == ["m1", "m2"]).await;
        until("the moment to pass", || !rig.hub.older_is_asked_for("demo-2", "c")).await;
        page("c", "m3");
        settled().await;
        assert_eq!(slow.asked(), ["fetch m1", "fetch m2"]);
        // What arrives does not need to be on the screen, if it is news.
        rig.arrives(Message { ts: now_ms() - NEWS - 1000, ..media("old", MediaKind::Image, BIG) });
        rig.arrives(Message { ts: now_ms() - NEWS + 60_000, outgoing: true, ..media("new", MediaKind::Image, BIG) });
        rig.busy_with(&["m2", "new"]).await;
        settled().await;
        assert!(!rig.is_queued("old"));
    }

    #[tokio::test]
    async fn fetch_of_a_present_file_touches_it() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-present", quick());
        let year_ago = SystemTime::now() - Duration::from_secs(365 * 86_400);
        let written = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
        let has_file = |id: &str, path: &Path| {
            std::fs::write(path, "file").unwrap();
            std::fs::File::open(path).unwrap().set_modified(year_ago).unwrap();
            let mut m = media(id, MediaKind::File, BIG);
            if let Content::Media(media) = &mut m.content {
                media.path = Some(path.to_string_lossy().into_owned());
            }
            rig.has(m);
        };
        let ours = rig.hub.media_dir("demo-1").join("ours.pdf");
        let theirs = rig.dir.join("theirs.pdf");
        has_file("ours", &ours);
        has_file("theirs", &theirs);
        // It needs no connection.
        rig.hub.account_state("demo-1", AccountState::Offline);
        assert_eq!(rig.ask("ours").await.unwrap(), Ok(()));
        assert_eq!(rig.ask("theirs").await.unwrap(), Ok(()));
        assert!(written(&ours) > year_ago + Duration::from_secs(364 * 86_400));
        // The user's own files are left as they are.
        assert_eq!(written(&theirs), year_ago);
        assert!(rig.told_all().is_empty());
    }

    #[tokio::test]
    async fn what_waits_and_runs_is_listed() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("transfers-list", quick());
        for id in ["m1", "m2", "m3"] {
            rig.has(media(id, MediaKind::File, BIG));
        }
        let _asked = ["m1", "m2", "m3"].map(|id| rig.ask(id));
        rig.busy_with(&["m1", "m2"]).await;
        rig.hub.transfer_progress("demo-1", "c", "m1", 5, Some(BIG));
        let Reply::Transfers { transfers } = rig.hub.handle(Request::ListTransfers).await else { panic!() };
        let list: Vec<_> = transfers.iter().map(|t| (t.message.as_str(), t.state, t.done)).collect();
        assert_eq!(list, [("m1", Running, 5), ("m2", Running, 0), ("m3", Waiting, 0)]);
        assert!(transfers.iter().all(|t| !t.upload && t.total == Some(BIG)));
        rig.told_all();

        // What goes away takes its transfers along.
        rig.hub.remove_message("demo-1", "c", "m1");
        rig.busy_with(&["m2", "m3"]).await;
        assert_eq!(rig.told("m1"), [Cancelled]);
        rig.hub.remove_chat("demo-1", "c");
        rig.busy_with(&[]).await;
        until("the end of all", || lock(&rig.hub.transfers.queue).items.is_empty()).await;
        assert!(rig.hub.get_message("demo-1", "c", "m2").is_none());
    }

    #[tokio::test]
    async fn an_account_that_goes_has_nothing_running() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-removed", quick());
        rig.arrives(media("m", MediaKind::Image, BIG));
        rig.busy_with(&["m"]).await;
        let gone = rig.hub.handle(Request::RemoveAccount { account: "demo-1".into() }).await;
        assert!(matches!(gone, Reply::Ok), "{gone:?}");
        assert!(busy(&rig.net).is_empty() && lock(&rig.hub.transfers.queue).items.is_empty());
    }

    #[tokio::test]
    async fn an_account_being_linked_downloads_nothing() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub_with("transfers-linking", Transfers::with(quick(), Box::new(|| None)));
        assert!(matches!(hub.handle(Request::Login { start: LoginStart::Demo }).await, Reply::Flow { .. }));
        assert!(hub.is_provisional("demo-1"));
        hub.upsert_message(media("m", MediaKind::Image, BIG), false);
        settled().await;
        assert!(lock(&hub.transfers.queue).items.is_empty());
    }

    /// Backends report, and store what they receive, on threads of their own.
    #[tokio::test]
    async fn messages_may_come_from_a_thread_of_the_backend() {
        let _guard = lock(&ENV);
        let rig = Rig::new("transfers-thread", quick());
        let hub = rig.hub.clone();
        let thread = std::thread::spawn(move || {
            hub.account_state("demo-1", AccountState::Connecting);
            hub.upsert_message(media("m", MediaKind::Image, BIG), true);
            hub.account_state("demo-1", AccountState::Online);
        });
        until("the thread to end", || thread.is_finished()).await;
        thread.join().unwrap();
        rig.busy_with(&["m"]).await;
    }
}
