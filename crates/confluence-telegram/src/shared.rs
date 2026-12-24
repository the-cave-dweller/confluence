//! State shared by the connection, the background work and the UI's requests,
//! with the operations on chats and names all of them need.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use grammers_tl_types as tl;
use confluence_core::backend::HostRef;
use confluence_core::model::*;
use tokio::sync::{mpsc, watch};

use crate::background::Errand;
use crate::ids::{ChatRef, MessageRef};
use crate::link::{Link, offline};
use crate::media::Uploaded;
use crate::peers::{self, Kind, Peer};
use crate::store::SideStore;
use crate::{stickers, words};

/// How long a "typing" or "recording" notice lasts without a new one. Telegram
/// repeats it every five seconds.
const ACTIVITY_LIFETIME: Duration = Duration::from_secs(7);

/// Somebody waits for what becomes of a message, for as long as this lives.
pub struct Sending<'a> {
    shared: &'a Shared,
    local_id: &'a str,
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        lock(&self.shared.sending).remove(self.local_id);
    }
}

/// What somebody is doing in a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Typing,
    Recording,
}

/// By person, what they do and when that was last told.
type Doing = HashMap<i64, (Activity, Instant)>;

pub struct Shared {
    pub host: HostRef,
    pub account: String,
    pub store: Arc<SideStore>,
    /// Slow work on chats, done one at a time away from the message flow.
    errands: mpsc::UnboundedSender<Errand>,
    /// Same for the sticker library, so that its downloads delay nothing else.
    stickers: mpsc::UnboundedSender<stickers::Errand>,
    pub runtime: tokio::runtime::Handle,
    link: watch::Sender<Option<Arc<Link>>>,
    /// When the next connection is tried, during the pause before it.
    next_attempt: Mutex<Option<Timestamp>>,
    me: AtomicI64,
    /// Whether the account has a subscription.
    premium: AtomicBool,
    /// Until when the server wants nothing sent, as the daemon was told.
    send_wait: Mutex<Option<Timestamp>>,
    /// Messages, by the daemon's name, whose answer somebody waits for.
    sending: Mutex<HashSet<String>>,
    /// Files that are on the server and not in a message yet, by the daemon's
    /// name for the message.
    pub uploaded: Mutex<HashMap<String, Uploaded>>,
    /// Whether the stickers of the account go into the library.
    import: AtomicBool,
    /// Serializes read-modify-write of the daemon's chats.
    chats: Mutex<()>,
    /// Same for its messages.
    pub messages: Mutex<()>,
    /// Held while the account's own sticker sets change, so that nobody reads
    /// them before what went into them is recorded.
    pub own_sets: tokio::sync::Mutex<()>,
    /// Conversions keep a phone's processor busy: one at a time.
    pub converting: tokio::sync::Mutex<()>,
    /// By chat, what its people are doing.
    active: Mutex<HashMap<i64, Doing>>,
    /// Whether people, groups and channels are silent unless told otherwise.
    muted: Mutex<[bool; 3]>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_ms() -> Timestamp {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Logs a failed local operation. Losing one receipt or name must not stop
/// the messages behind it.
pub fn check<T: Default>(what: &str, result: Result<T>) -> T {
    result.unwrap_or_else(|e| {
        log::error!("[telegram] {what}: {e:#}");
        T::default()
    })
}

/// The number of a chat, for what cannot be done in part of one.
pub fn chat_id(chat: &str) -> Result<i64> {
    ChatRef::parse(chat)?.whole()
}

/// The number of a message, for what cannot be done with those numbered apart.
pub fn message_id(id: &str) -> Result<i32> {
    MessageRef::parse(id)?.plain()
}

/// Whether notification settings keep a chat silent; `None` leaves it to the
/// default of its kind.
pub fn silenced(settings: &tl::enums::PeerNotifySettings) -> Option<bool> {
    let tl::enums::PeerNotifySettings::Settings(s) = settings;
    if s.silent == Some(true) {
        return Some(true);
    }
    s.mute_until.map(|until| i64::from(until) * 1000 > now_ms())
}

fn default_slot(kind: Kind) -> usize {
    match kind {
        Kind::User => 0,
        Kind::Group | Kind::Supergroup => 1,
        Kind::Channel => 2,
    }
}

impl Shared {
    pub fn new(
        host: HostRef,
        account: &str,
        store: SideStore,
        errands: mpsc::UnboundedSender<Errand>,
        stickers: mpsc::UnboundedSender<stickers::Errand>,
    ) -> Self {
        let me = check("reading the own user", store.me()).map_or(0, |p| p.id);
        check("forgetting old messages", store.drop_old_tokens(now_ms()));
        let import = host.settings().stickers.import;
        Shared {
            host,
            account: account.to_string(),
            store: Arc::new(store),
            errands,
            stickers,
            runtime: tokio::runtime::Handle::current(),
            link: watch::Sender::new(None),
            next_attempt: Mutex::new(None),
            me: AtomicI64::new(me),
            premium: AtomicBool::new(false),
            send_wait: Mutex::new(None),
            sending: Mutex::new(HashSet::new()),
            uploaded: Mutex::new(HashMap::new()),
            import: AtomicBool::new(import),
            chats: Mutex::new(()),
            messages: Mutex::new(()),
            own_sets: tokio::sync::Mutex::new(()),
            converting: tokio::sync::Mutex::new(()),
            active: Mutex::new(HashMap::new()),
            muted: Mutex::new([false; 3]),
        }
    }

    // Connection

    /// The connection, only while it works.
    pub fn online(&self) -> Result<Arc<Link>> {
        self.link.borrow().clone().ok_or_else(offline)
    }

    pub fn set_link(&self, link: Option<Arc<Link>>) {
        self.link.send_replace(link);
    }

    /// When the next connection is tried; `None` while one is being opened and
    /// when none will be.
    pub fn next_attempt(&self) -> Option<Timestamp> {
        *lock(&self.next_attempt)
    }

    pub fn set_next_attempt(&self, at: Option<Timestamp>) {
        *lock(&self.next_attempt) = at;
    }

    /// For waiting until there is a connection.
    pub fn watch_link(&self) -> watch::Receiver<Option<Arc<Link>>> {
        self.link.subscribe()
    }

    pub fn state(&self, state: AccountState) {
        self.host.account_state(&self.account, state);
    }

    pub fn media_dir(&self) -> PathBuf {
        let dir = self.host.media_dir(&self.account);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::error!("[telegram] creating the media directory: {e}");
        }
        dir
    }

    pub fn errand(&self, errand: Errand) {
        let _ = self.errands.send(errand);
    }

    /// Queues work on stickers, unless it is about bringing in those of the
    /// account and the user wants none of that.
    pub fn sticker_errand(&self, errand: stickers::Errand) {
        if !errand.imports() || self.imports_stickers() {
            let _ = self.stickers.send(errand);
        }
    }

    /// Whether the stickers of the account go into the library. Off, its lists
    /// are not even read.
    pub fn imports_stickers(&self) -> bool {
        self.import.load(Ordering::Relaxed)
    }

    /// Same, from now on. Returns what it was before.
    pub fn set_imports_stickers(&self, import: bool) -> bool {
        self.import.swap(import, Ordering::Relaxed)
    }

    // Messages on their way

    /// Notes that somebody waits for what becomes of this message.
    pub fn sending<'a>(&'a self, local_id: &'a str) -> Sending<'a> {
        lock(&self.sending).insert(local_id.to_string());
        Sending { shared: self, local_id }
    }

    /// Whether somebody still does.
    pub fn is_sending(&self, local_id: &str) -> bool {
        lock(&self.sending).contains(local_id)
    }

    /// Tells the daemon until when the server wants nothing sent.
    pub fn wait_to_send(&self, until: Timestamp) {
        *lock(&self.send_wait) = Some(until);
        self.host.send_wait(&self.account, Some(until));
    }

    /// Same, that this is over: a request got through at that time.
    pub fn got_through(&self, at: Timestamp) {
        if lock(&self.send_wait).take_if(|until| *until <= at).is_some() {
            self.host.send_wait(&self.account, None);
        }
    }

    /// Notes when the next message may go to a chat in slow mode.
    pub fn next_send(&self, chat: i64, at: Timestamp) {
        self.update_known_chat(chat, |c| c.limits.get_or_insert_default().next_send = Some(at));
    }

    /// Same, once one has just gone there.
    pub fn sent_to(&self, chat: i64, now: Timestamp) {
        let known = self.host.get_chat(&self.account, &chat.to_string());
        if let Some(pause) = known.and_then(|c| c.limits).and_then(|l| l.slow_mode).filter(|s| *s > 0) {
            self.next_send(chat, now + i64::from(pause) * 1000);
        }
    }

    // The account's own user

    pub fn me(&self) -> i64 {
        self.me.load(Ordering::Relaxed)
    }

    /// Whether custom emoji may be sent to this chat.
    pub fn may_send_custom_emoji(&self, chat: i64) -> bool {
        chat == self.me() || self.premium.load(Ordering::Relaxed)
    }

    /// Learns who is signed in and reports it.
    pub fn signed_in_as(&self, user: &tl::enums::User) -> Result<()> {
        let me = Peer { me: true, ..peers::from_user(user).context(words::NOBODY_SIGNED_IN)? };
        self.me.store(me.id, Ordering::Relaxed);
        self.premium.store(matches!(user, tl::enums::User::User(u) if u.premium), Ordering::Relaxed);
        self.store.learn(&me)?;
        let label = me.phone.or(me.username.map(|u| format!("@{u}"))).unwrap_or_else(|| me.id.to_string());
        self.host.account_profile(&self.account, &label, Some(&me.name));
        Ok(())
    }

    // People and chats

    /// Saves what an answer says about people and chats, and shows changes.
    pub fn learn(&self, users: &[tl::enums::User], chats: &[tl::enums::Chat]) {
        for peer in users.iter().filter_map(peers::from_user).chain(chats.iter().filter_map(peers::from_chat)) {
            self.learn_peer(&peer);
        }
    }

    /// Same, for the answer to something that changed.
    pub fn learn_from(&self, answer: &tl::enums::Updates) {
        match answer {
            tl::enums::Updates::Updates(u) => self.learn(&u.users, &u.chats),
            tl::enums::Updates::Combined(u) => self.learn(&u.users, &u.chats),
            _ => {}
        }
    }

    pub fn learn_peer(&self, peer: &Peer) {
        let Some((old, new)) = check("saving a peer", self.store.learn(peer)) else { return };
        if old.as_ref().is_none_or(|o| o.name != new.name) {
            self.update_known_chat(new.id, |c| c.name = self.chat_name(&new));
        }
        if old.as_ref().is_some_and(|o| o.photo != new.photo) && self.knows_chat(new.id) {
            self.errand(Errand::Avatar(new.id));
        }
        if new.gone && old.is_some_and(|o| !o.gone) {
            self.left(&new);
        }
    }

    /// The account is no longer in this group or channel.
    fn left(&self, peer: &Peer) {
        if peer.kind == Kind::Group {
            // Replaced by a supergroup; what was said here stays here.
            self.update_known_chat(peer.id, |c| c.archived = true);
        } else {
            self.host.remove_chat(&self.account, &peer.id.to_string());
            check("deleting a chat", self.store.delete_chat(peer.id));
        }
    }

    pub fn peer(&self, id: i64) -> Option<Peer> {
        check("reading a peer", self.store.peer(id))
    }

    /// A peer as requests name it.
    pub fn input(&self, id: i64) -> Result<tl::enums::InputPeer> {
        if id == self.me() {
            return Ok(tl::enums::InputPeer::PeerSelf);
        }
        self.store.peer(id)?.and_then(|p| p.input()).context(words::CHAT_UNKNOWN)
    }

    /// A channel or supergroup as the requests of their own name it; `None` for
    /// the other chats, whose messages share one numbering.
    pub fn input_channel(&self, id: i64) -> Result<Option<tl::enums::InputChannel>> {
        if peers::as_channel(id).is_none() {
            return Ok(None);
        }
        self.store.peer(id)?.and_then(|p| p.input_channel()).map(Some).context(words::CHAT_UNKNOWN)
    }

    /// Whether nobody finds this group or channel from outside.
    pub fn is_private(&self, id: i64) -> bool {
        self.peer(id).is_some_and(|p| p.kind != Kind::User && p.username.is_none())
    }

    /// The chat that messages with this peer are filed under. The library calls
    /// the own user number 0 when it completes the answer to a text sent to
    /// Saved Messages. `None` when that user is not known yet.
    pub fn chat_with(&self, peer: &tl::enums::Peer) -> Option<i64> {
        let id = match peer {
            tl::enums::Peer::User(p) if p.user_id == 0 => self.me(),
            peer => peers::of(peer),
        };
        (id != 0).then_some(id)
    }

    /// Name of a person or, for messages signed by one, of a chat.
    pub fn person(&self, id: i64) -> String {
        if id == self.me() {
            return words::YOU.into();
        }
        self.peer(id).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| words::fill(words::SOME_USER, id))
    }

    pub fn chat_name(&self, peer: &Peer) -> String {
        if peer.id == self.me() { words::SAVED_MESSAGES.into() } else { peer.name.clone() }
    }

    pub fn knows_chat(&self, id: i64) -> bool {
        self.host.get_chat(&self.account, &id.to_string()).is_some()
    }

    /// Changes a chat, creating it first when it is new.
    pub fn update_chat(&self, id: i64, change: impl FnOnce(&mut Chat)) {
        if id == 0 {
            log::warn!("[telegram] news of a chat that has no number");
            return;
        }
        let _guard = lock(&self.chats);
        let known = self.host.get_chat(&self.account, &id.to_string());
        let created = known.is_none();
        let mut chat = known.clone().unwrap_or_else(|| {
            let peer = self.peer(id).unwrap_or_else(|| Peer {
                id,
                kind: if id > 0 { Kind::User } else { Kind::Group },
                name: words::fill(words::SOME_CHAT, id),
                ..Peer::default()
            });
            Chat {
                account: self.account.clone(),
                id: id.to_string(),
                name: self.chat_name(&peer),
                kind: peer.kind.chat(),
                muted: self.muted_by_default(peer.kind),
                ..Chat::default()
            }
        });
        change(&mut chat);
        if known.as_ref() != Some(&chat) {
            self.host.upsert_chat(chat);
        }
        if created {
            self.errand(Errand::Avatar(id));
        }
    }

    /// Changes a chat only if the daemon has it.
    pub fn update_known_chat(&self, id: i64, change: impl FnOnce(&mut Chat)) {
        if self.knows_chat(id) {
            self.update_chat(id, change);
        }
    }

    pub fn muted_by_default(&self, kind: Kind) -> bool {
        lock(&self.muted)[default_slot(kind)]
    }

    pub fn set_muted_by_default(&self, kind: Kind, muted: bool) {
        lock(&self.muted)[default_slot(kind)] = muted;
    }

    // Who is writing or recording

    /// Notes what somebody is doing in a chat; `None` when it is over. One
    /// person does one thing at a time: a recording takes the place of writing.
    pub fn doing(self: &Arc<Self>, chat: i64, user: i64, what: Option<Activity>) {
        let before = {
            let mut active = lock(&self.active);
            let users = active.entry(chat).or_default();
            let before = match what {
                Some(what) => users.insert(user, (what, Instant::now())),
                None => users.remove(&user),
            };
            if users.is_empty() {
                active.remove(&chat);
            }
            before.map(|(what, _)| what)
        };
        if before == what {
            return;
        }
        before.into_iter().chain(what).for_each(|what| self.report(chat, what));
        if before.is_none() {
            // Telegram does not say when someone just stops.
            let shared = self.clone();
            self.runtime.spawn(async move {
                loop {
                    match shared.overdue(chat, user) {
                        ControlFlow::Continue(()) => tokio::time::sleep(ACTIVITY_LIFETIME).await,
                        ControlFlow::Break(Some(what)) => return shared.report(chat, what),
                        ControlFlow::Break(None) => return,
                    }
                }
            });
        }
    }

    /// Drops what the user was doing, and tells it, once it is too old. Breaks
    /// also when there is nothing any more.
    fn overdue(&self, chat: i64, user: i64) -> ControlFlow<Option<Activity>> {
        let mut active = lock(&self.active);
        let Some(users) = active.get_mut(&chat) else { return ControlFlow::Break(None) };
        if users.get(&user).is_some_and(|(_, last)| last.elapsed() < ACTIVITY_LIFETIME) {
            return ControlFlow::Continue(());
        }
        let old = users.remove(&user).map(|(what, _)| what);
        if users.is_empty() {
            active.remove(&chat);
        }
        ControlFlow::Break(old)
    }

    fn report(&self, chat: i64, what: Activity) {
        let users: Vec<i64> = {
            let active = lock(&self.active);
            let doing = active.get(&chat).into_iter().flatten().filter(|(_, (now, _))| *now == what);
            doing.map(|(user, _)| *user).collect()
        };
        let names = users.iter().map(|u| self.person(*u)).collect();
        match what {
            Activity::Typing => self.host.typing(&self.account, &chat.to_string(), names),
            Activity::Recording => self.host.recording(&self.account, &chat.to_string(), names),
        }
    }
}
