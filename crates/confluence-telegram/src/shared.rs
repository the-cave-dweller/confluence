//! State shared by the connection, the background work and the UI's requests,
//! with the operations on chats and names all of them need.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use grammers_tl_types as tl;
use confluence_core::backend::HostRef;
use confluence_core::model::*;
use tokio::sync::{mpsc, watch};

use crate::background::Errand;
use crate::link::{Link, offline};
use crate::peers::{self, Kind, Peer};
use crate::stickers;
use crate::store::SideStore;

/// How long a "typing" notice lasts without a new one. Telegram repeats it
/// every five seconds.
const TYPING_LIFETIME: Duration = Duration::from_secs(7);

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
    me: AtomicI64,
    /// Serializes read-modify-write of the daemon's chats.
    chats: Mutex<()>,
    /// Same for its messages.
    pub messages: Mutex<()>,
    /// Held while the account's own sticker sets change, so that nobody reads
    /// them before what went into them is recorded.
    pub own_sets: tokio::sync::Mutex<()>,
    /// Conversions keep a phone's processor busy: one at a time.
    pub converting: tokio::sync::Mutex<()>,
    typing: Mutex<HashMap<i64, HashMap<i64, Instant>>>,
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

pub fn chat_id(chat: &str) -> Result<i64> {
    chat.parse().with_context(|| format!("not a Telegram chat: {chat}"))
}

pub fn message_id(id: &str) -> Result<i32> {
    id.parse().with_context(|| format!("not a Telegram message: {id}"))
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
        Shared {
            host,
            account: account.to_string(),
            store: Arc::new(store),
            errands,
            stickers,
            runtime: tokio::runtime::Handle::current(),
            link: watch::Sender::new(None),
            me: AtomicI64::new(me),
            chats: Mutex::new(()),
            messages: Mutex::new(()),
            own_sets: tokio::sync::Mutex::new(()),
            converting: tokio::sync::Mutex::new(()),
            typing: Mutex::new(HashMap::new()),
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

    pub fn sticker_errand(&self, errand: stickers::Errand) {
        let _ = self.stickers.send(errand);
    }

    // The account's own user

    pub fn me(&self) -> i64 {
        self.me.load(Ordering::Relaxed)
    }

    /// Learns who is signed in and reports it.
    pub fn signed_in_as(&self, user: &tl::enums::User) -> Result<()> {
        let me = Peer { me: true, ..peers::from_user(user).context("the server did not say who is signed in")? };
        self.me.store(me.id, Ordering::Relaxed);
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
        self.store.peer(id)?.and_then(|p| p.input()).context("this chat is not known yet")
    }

    /// Name of a person or, for messages signed by one, of a chat.
    pub fn person(&self, id: i64) -> String {
        if id == self.me() {
            return "You".into();
        }
        self.peer(id).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("User {id}"))
    }

    pub fn chat_name(&self, peer: &Peer) -> String {
        if peer.id == self.me() { "Saved Messages".into() } else { peer.name.clone() }
    }

    pub fn knows_chat(&self, id: i64) -> bool {
        self.host.get_chat(&self.account, &id.to_string()).is_some()
    }

    /// Changes a chat, creating it first when it is new.
    pub fn update_chat(&self, id: i64, change: impl FnOnce(&mut Chat)) {
        let _guard = lock(&self.chats);
        let known = self.host.get_chat(&self.account, &id.to_string());
        let created = known.is_none();
        let mut chat = known.clone().unwrap_or_else(|| {
            let peer = self.peer(id).unwrap_or_else(|| Peer {
                id,
                kind: if id > 0 { Kind::User } else { Kind::Group },
                name: format!("Chat {id}"),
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

    // Typing

    pub fn typing(self: &Arc<Self>, chat: i64, user: i64, active: bool) {
        {
            let mut typing = lock(&self.typing);
            let users = typing.entry(chat).or_default();
            let changed =
                if active { users.insert(user, Instant::now()).is_none() } else { users.remove(&user).is_some() };
            if !changed {
                return;
            }
        }
        self.report_typing(chat);
        if active {
            // Telegram does not say when someone just stops.
            let shared = self.clone();
            self.runtime.spawn(async move {
                while shared.still_typing(chat, user) {
                    tokio::time::sleep(TYPING_LIFETIME).await;
                }
                shared.report_typing(chat);
            });
        }
    }

    /// Drops the user's typing mark once it is too old.
    fn still_typing(&self, chat: i64, user: i64) -> bool {
        let mut typing = lock(&self.typing);
        let Some(users) = typing.get_mut(&chat) else { return false };
        match users.get(&user) {
            Some(last) if last.elapsed() < TYPING_LIFETIME => true,
            _ => {
                users.remove(&user);
                false
            }
        }
    }

    fn report_typing(&self, chat: i64) {
        let users: Vec<i64> = {
            let mut typing = lock(&self.typing);
            let users = typing.get(&chat).map(|u| u.keys().copied().collect()).unwrap_or_default();
            typing.retain(|_, u| !u.is_empty());
            users
        };
        let names = users.iter().map(|u| self.person(*u)).collect();
        self.host.typing(&self.account, &chat.to_string(), names);
    }
}
