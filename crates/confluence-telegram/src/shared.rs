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
use crate::config::Config;
use crate::drafts::Own;
use crate::focus::{self, Focus};
use crate::folders::Folders;
use crate::ids::{ChatRef, MessageRef, Thread};
use crate::link::{Link, offline};
use crate::media::Uploaded;
use crate::mute::Ends;
use crate::packs::Packs;
use crate::peers::{self, Kind, Peer, ban, flag, forbids};
use crate::store::SideStore;
use crate::{actions, caps, emoji, info, origin, pages, replies, screen, stickers, typing, words};

/// How long a word of what somebody does lasts without a new one. Telegram
/// repeats it every five seconds.
const ACTIVITY_LIFETIME: Duration = Duration::from_secs(6);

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
pub enum Doing {
    Typing,
    RecordingVoice,
    RecordingVideo,
    SendingPhoto,
    SendingVideo,
    SendingFile,
    ChoosingSticker,
    Playing,
}

impl Doing {
    /// The daemon's word for it.
    pub fn kind(self) -> &'static str {
        match self {
            Doing::Typing => "typing",
            Doing::RecordingVoice => "recording_voice",
            Doing::RecordingVideo => "recording_video",
            Doing::SendingPhoto => "sending_photo",
            Doing::SendingVideo => "sending_video",
            Doing::SendingFile => "sending_file",
            Doing::ChoosingSticker => "choosing_sticker",
            Doing::Playing => "playing",
        }
    }

    /// Whether it counts as recording where only two things are told apart.
    fn records(self) -> bool {
        self == Doing::RecordingVoice
    }
}

/// By person, what they do and when that was last told.
type Busy = HashMap<i64, (Doing, Instant)>;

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
    /// What the server allows.
    config: Mutex<Arc<Config>>,
    /// What the user wants told to the others.
    privacy: Mutex<PrivacySettings>,
    /// The chat on screen.
    pub focus: Mutex<Focus>,
    /// What the user is doing there, as it is told.
    pub typing: Mutex<Option<typing::Doing>>,
    /// Held while the server hears whether the account is online.
    pub telling: tokio::sync::Mutex<()>,
    /// Held while the full information of a peer is asked for: the server
    /// limits that hard.
    pub careful: tokio::sync::Mutex<()>,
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
    /// What goes on with the sticker packs.
    pub packs: Packs,
    /// Whether the custom emoji that are wanted will be asked for in a moment.
    pub gathering_emoji: emoji::Gathering,
    /// Conversions keep a phone's processor busy: one at a time.
    pub converting: tokio::sync::Mutex<()>,
    /// By chat, what its people are doing.
    active: Mutex<HashMap<ChatRef, Busy>>,
    /// Whether people, groups and channels are silent unless told otherwise;
    /// `None` until the server has said.
    muted: Mutex<[Option<bool>; 3]>,
    /// When chats stop being silent.
    pub mutes: Ends,
    /// What was done from here to the draft of a chat.
    pub drafts: Mutex<HashMap<ChatRef, Own>>,
    /// The folders of the account.
    pub folders: Mutex<Arc<Folders>>,
    /// Held while they change on the server, which wants each of them whole:
    /// two changes at a time would each be made without the other.
    pub arranging: tokio::sync::Mutex<()>,
    /// Parts of the pages that were open last.
    pub pages: pages::Kept,
    /// What the spam filter took away, as the logs told it that were read last.
    pub filtered: Mutex<actions::Filtered>,
    /// Messages whose original has to be asked for.
    pub wanted: Mutex<replies::Wanted>,
    /// Posts that were on screen.
    pub viewed: Mutex<screen::Viewed>,
}

/// Rows of the store's `state` with the defaults of `muted`.
const MUTED: [&str; 3] = ["muted_people", "muted_groups", "muted_channels"];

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
        let me = check("reading the own user", store.me()).unwrap_or_default();
        check("forgetting old messages", store.drop_old_tokens(now_ms()));
        check("forgetting old web pages", store.drop_old_pages(now_ms()));
        let settings = host.settings();
        let config = Config::load(&store);
        let muted = MUTED.map(|row| check("reading what is silent", store.number(row)).map(|muted| muted != 0));
        let folders = Folders::load(&store);
        Shared {
            host,
            account: account.to_string(),
            store: Arc::new(store),
            errands,
            stickers,
            runtime: tokio::runtime::Handle::current(),
            link: watch::Sender::new(None),
            next_attempt: Mutex::new(None),
            me: AtomicI64::new(me.id),
            premium: AtomicBool::new(me.is(flag::PREMIUM)),
            config: Mutex::new(Arc::new(config)),
            privacy: Mutex::new(settings.privacy),
            focus: Mutex::default(),
            typing: Mutex::new(None),
            telling: tokio::sync::Mutex::new(()),
            careful: tokio::sync::Mutex::new(()),
            send_wait: Mutex::new(None),
            sending: Mutex::new(HashSet::new()),
            uploaded: Mutex::new(HashMap::new()),
            import: AtomicBool::new(settings.stickers.import),
            chats: Mutex::new(()),
            messages: Mutex::new(()),
            own_sets: tokio::sync::Mutex::new(()),
            packs: Packs::default(),
            gathering_emoji: emoji::Gathering::new(false),
            converting: tokio::sync::Mutex::new(()),
            active: Mutex::new(HashMap::new()),
            muted: Mutex::new(muted),
            mutes: Ends::default(),
            drafts: Mutex::new(HashMap::new()),
            folders: Mutex::new(Arc::new(folders)),
            arranging: tokio::sync::Mutex::new(()),
            pages: pages::Kept::default(),
            filtered: Mutex::default(),
            wanted: Mutex::default(),
            viewed: Mutex::default(),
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

    /// Same, some time from now.
    pub fn errand_after(&self, wait: Duration, errand: Errand) {
        let errands = self.errands.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = errands.send(errand);
        });
    }

    /// Queues work on stickers, unless it is about bringing in those of the
    /// account and the user wants none of that.
    pub fn sticker_errand(&self, errand: stickers::Errand) {
        if !errand.imports() || self.imports_stickers() {
            let _ = self.stickers.send(errand);
        }
    }

    /// Same, some time from now.
    pub fn sticker_errand_after(&self, wait: Duration, errand: stickers::Errand) {
        let errands = self.stickers.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = errands.send(errand);
        });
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

    /// What the user wants told to the others.
    pub fn privacy(&self) -> PrivacySettings {
        *lock(&self.privacy)
    }

    pub fn set_privacy(&self, privacy: PrivacySettings) {
        *lock(&self.privacy) = privacy;
    }

    /// What the server allows.
    pub fn config(&self) -> Arc<Config> {
        lock(&self.config).clone()
    }

    /// Same, from now on. Chats and account show it if it makes a difference.
    pub fn set_config(&self, config: Config) {
        let premium = self.is_premium();
        let old = std::mem::replace(&mut *lock(&self.config), Arc::new(config));
        let new = self.config();
        if old.is_known() != new.is_known() || old.pick(premium) != new.pick(premium) {
            self.allows_other_things();
        }
    }

    /// What holds for the whole account is not what it was.
    fn allows_other_things(&self) {
        caps::describe_all(self);
        self.account_changed();
    }

    /// Has the daemon ask again what the account can do and how much it may.
    pub fn account_changed(&self) {
        if self.online().is_ok() {
            self.state(AccountState::Online);
        }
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

    /// Same, when the server has refused one because of it.
    pub fn slowed_down(self: &Arc<Self>, chat: i64, until: Timestamp) {
        let known = self.peer(chat).filter(|p| p.kind == Kind::Supergroup && !p.is(flag::SLOW_MODE));
        if let Some(peer) = known {
            // Switched on without a word of it here.
            self.learn_peer(&Peer { flags: peer.flags | flag::SLOW_MODE, ..peer });
            info::changed(self, chat);
        }
        self.next_send(chat, until);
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

    /// Whether the account has a subscription.
    pub fn is_premium(&self) -> bool {
        self.premium.load(Ordering::Relaxed)
    }

    /// Whether custom emoji may be sent to this chat.
    pub fn may_send_custom_emoji(&self, chat: i64) -> bool {
        chat == self.me() || self.is_premium()
    }

    /// Learns who is signed in and reports it.
    pub fn signed_in_as(&self, user: &tl::enums::User) -> Result<()> {
        let me = Peer { me: true, ..peers::from_user(user).context(words::NOBODY_SIGNED_IN)? };
        self.me.store(me.id, Ordering::Relaxed);
        let premium = me.is(flag::PREMIUM);
        let changed = self.premium.swap(premium, Ordering::Relaxed) != premium;
        self.store.learn(&me)?;
        if changed {
            self.allows_other_things();
        }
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
        origin::learn(self, chats);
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
        // When somebody was last there is told in the header line only.
        let same = |o: &Peer| Peer { status: new.status, ..o.clone() } == new;
        if !old.as_ref().is_some_and(same) {
            self.update_known_chat(new.id, |c| c.name = self.chat_name(&new));
        }
        focus::refresh(self, new.id);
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
        } else if peer.is(flag::FORBIDDEN) || forbids(peer.banned, ban::VIEW) {
            // Thrown out: the chat says so, and what was said there stays.
        } else if peer.username.is_some() && focus::hold(self, peer.id) {
            // Left on another device while it is read here, which anybody may.
            self.update_known_chat(peer.id, |c| c.membership = Membership::Visitor);
        } else {
            self.forget(peer.id);
        }
    }

    /// The chat is over: it goes away here, with all that is known of it.
    pub fn forget(&self, id: i64) {
        self.mutes.set(id.into(), None);
        if self.knows_chat(id) {
            self.host.remove_chat(&self.account, &id.to_string());
        }
        check("deleting a chat", self.store.delete_chat(id));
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

    /// The name that stands above what somebody wrote. The own messages have it
    /// too.
    pub fn name_in_a_message(&self, id: i64) -> String {
        if id == self.me() { self.peer(id).map(|p| p.name).unwrap_or_default() } else { self.person(id) }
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
        let peer = self.peer(id);
        let mut chat = known.clone().unwrap_or_else(|| {
            let peer = peer.clone().unwrap_or_else(|| Peer {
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
                // Opened by somebody who never was in it.
                membership: if peer.is(flag::LEFT) { Membership::Visitor } else { Membership::Member },
                ..Chat::default()
            }
        });
        change(&mut chat);
        if let Some(peer) = &peer {
            caps::describe(self, &mut chat, peer);
        }
        // Only what the server keeps ends here, which takes the peer: anything
        // else would be over again and again.
        let ends_here = chat.muted && !chat.muted_here && peer.is_some();
        self.mutes.set(id.into(), chat.muted_until.filter(|_| ends_here));
        if known.as_ref() != Some(&chat) {
            self.host.upsert_chat(chat);
        }
        if created {
            self.errand(Errand::Avatar(id));
        }
    }

    /// Changes the chat of a topic, if the daemon has one for it.
    pub fn update_part(&self, part: ChatRef, change: impl FnOnce(&mut Chat)) {
        let _guard = lock(&self.chats);
        let Some(known) = self.host.get_chat(&self.account, &part.to_string()) else { return };
        let mut chat = known.clone();
        change(&mut chat);
        self.mutes.set(part, chat.muted_until.filter(|_| chat.muted));
        if known != chat {
            self.host.upsert_chat(chat);
        }
    }

    /// Changes a chat only if the daemon has it.
    pub fn update_known_chat(&self, id: i64, change: impl FnOnce(&mut Chat)) {
        if self.knows_chat(id) {
            self.update_chat(id, change);
        }
    }

    /// Whether chats of this kind are silent unless told otherwise, if the
    /// server has said so.
    pub fn default_mute(&self, kind: Kind) -> Option<bool> {
        lock(&self.muted)[default_slot(kind)]
    }

    pub fn muted_by_default(&self, kind: Kind) -> bool {
        self.default_mute(kind).unwrap_or(false)
    }

    /// Same, from now on. Returns whether that is news.
    pub fn set_muted_by_default(&self, kind: Kind, muted: bool) -> bool {
        let slot = default_slot(kind);
        if lock(&self.muted)[slot].replace(muted) == Some(muted) {
            return false;
        }
        check("saving what is silent", self.store.set_number(MUTED[slot], muted.into()));
        true
    }

    // Who is doing what

    /// Notes what somebody is doing in a chat or in a topic of it; `None` when
    /// it is over. One person does one thing at a time: a recording takes the
    /// place of writing.
    pub fn doing(self: &Arc<Self>, chat: ChatRef, user: i64, what: Option<Doing>) {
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
        self.report(chat, before, what);
        if before.is_none() {
            let shared = self.clone();
            self.runtime.spawn(async move { shared.expire(chat, user).await });
        }
    }

    /// Tells when somebody has stopped, which Telegram does not say: some time
    /// after it was last heard of.
    async fn expire(&self, chat: ChatRef, user: i64) {
        loop {
            match self.overdue(chat, user) {
                ControlFlow::Continue(left) => tokio::time::sleep(left).await,
                ControlFlow::Break(what) => return self.report(chat, what, None),
            }
        }
    }

    /// Somebody has written: whatever they were doing in the chat, or in a
    /// topic of it, is over.
    pub fn done(self: &Arc<Self>, chat: i64, user: i64) {
        let busy = |(at, users): (&ChatRef, &Busy)| (at.peer == chat && users.contains_key(&user)).then_some(*at);
        let places: Vec<ChatRef> = lock(&self.active).iter().filter_map(busy).collect();
        places.into_iter().for_each(|at| self.doing(at, user, None));
    }

    /// The chat that shows what goes on under a message: the topic it opened,
    /// if that is a chat here, or the whole.
    pub fn part(&self, chat: i64, root: Option<i32>) -> ChatRef {
        let whole = ChatRef::from(chat);
        let part = root.map(|root| ChatRef { thread: Some(Thread::Message(root)), ..whole });
        part.filter(|part| self.host.get_chat(&self.account, &part.to_string()).is_some()).unwrap_or(whole)
    }

    /// Drops what the user was doing, and tells it, once it is too old; until
    /// then, for how long it still holds. Breaks also when there is nothing any
    /// more.
    fn overdue(&self, chat: ChatRef, user: i64) -> ControlFlow<Option<Doing>, Duration> {
        let mut active = lock(&self.active);
        let Some(users) = active.get_mut(&chat) else { return ControlFlow::Break(None) };
        let left = users.get(&user).map(|(_, last)| ACTIVITY_LIFETIME.saturating_sub(last.elapsed()));
        if let Some(left) = left.filter(|left| !left.is_zero()) {
            return ControlFlow::Continue(left);
        }
        let old = users.remove(&user).map(|(what, _)| what);
        if users.is_empty() {
            active.remove(&chat);
        }
        ControlFlow::Break(old)
    }

    /// Tells who does what in a chat after somebody went from one thing to
    /// another: all of it in one list, and for an older daemon in two.
    fn report(&self, chat: ChatRef, before: Option<Doing>, now: Option<Doing>) {
        if before.is_none() && now.is_none() {
            return;
        }
        let busy: Vec<(i64, Doing)> = {
            let active = lock(&self.active);
            active.get(&chat).into_iter().flatten().map(|(user, (what, _))| (*user, *what)).collect()
        };
        let name = chat.to_string();
        let one = |(user, what): &(i64, Doing)| Activity {
            user: user.to_string(),
            name: self.person(*user),
            kind: what.kind().into(),
        };
        self.host.activity(&self.account, &name, busy.iter().map(one).collect());
        let concerns = |records: bool| [before, now].into_iter().flatten().any(|what| what.records() == records);
        let names = |records: bool| {
            let those = busy.iter().filter(|(_, what)| what.records() == records);
            those.map(|(user, _)| self.person(*user)).collect()
        };
        if concerns(false) {
            self.host.typing(&self.account, &name, names(false));
        }
        if concerns(true) {
            self.host.recording(&self.account, &name, names(true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::bench;

    #[tokio::test]
    async fn what_somebody_does_ends_a_lifetime_after_the_last_word() {
        let b = bench("expire");
        let (chat, ana) = (ChatRef::from(peers::channel(9)), 5);
        b.shared.doing(chat, ana, Some(Doing::Typing));
        // Heard of again a moment later, and then no more: almost all of that
        // time has passed since.
        let ago = ACTIVITY_LIFETIME - Duration::from_millis(100);
        b.shared.doing(chat, ana, Some(Doing::Typing));
        let last = Instant::now().checked_sub(ago).unwrap();
        lock(&b.shared.active).get_mut(&chat).unwrap().get_mut(&ana).unwrap().1 = last;
        let ControlFlow::Continue(left) = b.shared.overdue(chat, ana) else { panic!("it still holds") };
        assert!(left <= Duration::from_millis(100), "{left:?}");
        tokio::time::timeout(ACTIVITY_LIFETIME / 2, b.shared.expire(chat, ana)).await.unwrap();
        assert!(last.elapsed() >= ACTIVITY_LIFETIME && lock(&b.shared.active).is_empty());
        assert_eq!(b.shared.overdue(chat, ana), ControlFlow::Break(None));
    }
}
