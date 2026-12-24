//! State shared by the connection, the event worker and the UI's requests,
//! with the operations on chats and names all of them need.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use confluence_core::backend::{HostRef, Refused};
use confluence_core::model::*;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};
use whatsapp_rust::prelude::{MessageInfo, *};
use whatsapp_rust::types::presence::ChatActivity;

use crate::appstate::AccountSettings;
use crate::background::Errand;
use crate::calls::Calls;
use crate::gates::Gates;
use crate::login::LoginEvent;
use crate::manage::Seen;
use crate::names::Looked;
use crate::older::Pager;
use crate::rights::{self, ChatFacts};
use crate::store::SideStore;
use crate::worker::Job;
use crate::{jid, texts};

/// What each person of a chat is doing, and since when it is known.
type Doing = HashMap<String, (ChatActivity, Instant)>;

/// How long a "typing" or "recording" notice lasts without a new one.
const ACTIVITY_LIFETIME: Duration = Duration::from_secs(20);

#[derive(Clone, Default, Debug)]
pub struct Me {
    pub pn: Option<String>,
    pub lid: Option<String>,
    pub name: String,
}

pub struct Shared {
    pub host: HostRef,
    pub account: String,
    pub store: SideStore,
    /// Ordered work for the event worker.
    pub jobs: async_channel::Sender<Job>,
    /// Slow lookups done one at a time, away from the message flow.
    pub errands: mpsc::UnboundedSender<Errand>,
    pub login: Mutex<Option<mpsc::UnboundedSender<LoginEvent>>>,
    pub calls: Calls,
    pub runtime: tokio::runtime::Handle,
    /// What the account's devices keep in common, and how far it is here.
    pub settings: AccountSettings,
    /// What the server lets this account do.
    pub gates: Mutex<Gates>,
    client: Mutex<Option<Arc<Client>>>,
    me: Mutex<Me>,
    /// Serializes read-modify-write of the daemon's chats.
    chats: Mutex<()>,
    /// What people are doing, by chat.
    active: Mutex<HashMap<String, Doing>>,
    /// Requests for older history waiting for the phone, by request id.
    history: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    /// Lids the library was asked about.
    asked: Mutex<HashSet<String>>,
    /// Who waits for the server's word on a message, by its id. The word is an
    /// error code, or nothing when all is well.
    pub acks: Mutex<HashMap<String, oneshot::Sender<Option<String>>>>,
    /// What keeps the tries to send one message apart, by its local id.
    pub turns: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    /// While WhatsApp lets the account write to nobody new: until when, if it
    /// says so.
    pub restricted: Mutex<Option<Option<Timestamp>>>,
    /// Until when the service was told to send nothing.
    pub held: Mutex<Option<Timestamp>>,
    /// The chat on screen.
    pub watched: Mutex<Option<String>>,
    /// Whom the server was asked to tell of, for that chat.
    pub followed: Mutex<Option<Jid>>,
    /// Chats read here whose other devices are about to hear of it.
    pub reading: Mutex<HashMap<String, Seen>>,
    /// When the list of blocked people was last asked for.
    pub blocked_asked: Mutex<Option<Instant>>,
    /// What the others were last told that the user does, where and when.
    pub told_doing: Mutex<Option<(String, ChatActivity, Instant)>>,
    /// Numbers and public names the server was asked about: when, and what it
    /// said. Held while it is asked, so that it is about one at a time.
    pub looked_up: tokio::sync::Mutex<HashMap<String, (Instant, Looked)>>,
    /// How many searches wanted somebody looked up.
    pub searches: AtomicU64,
    /// The chat whose page the user last opened, and when the network was
    /// asked about each one.
    pub page: Mutex<Option<String>>,
    pub pages_asked: Mutex<HashMap<String, Instant>>,
    /// Whether the person of the chat on screen is there.
    pub present: Mutex<Option<(String, Presence)>>,
    /// How many times the account was connected.
    pub connections: AtomicU64,
    /// Chats whose older messages the phone is being asked for, and how often
    /// it did not answer.
    pub pager: Mutex<Pager>,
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
        log::error!("[whatsapp] {what}: {e:#}");
        T::default()
    })
}

/// A file name made from an identifier of the network.
pub fn safe_name(id: &str) -> String {
    let name: String =
        id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    name.chars().take(120).collect()
}

/// A file name for what belongs to one message of one chat. Identifiers are
/// chosen by whoever sends the message: the same one may come up in another
/// chat, or be shaped like the name of some other file kept here.
pub fn message_file(chat: &str, id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update((chat.len() as u64).to_be_bytes());
    hash.update(chat);
    hash.update(id);
    hash.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

impl Shared {
    pub fn new(
        host: HostRef,
        account: &str,
        store: SideStore,
        jobs: async_channel::Sender<Job>,
        errands: mpsc::UnboundedSender<Errand>,
    ) -> Self {
        Shared {
            calls: Calls::new(),
            host,
            account: account.to_string(),
            store,
            jobs,
            errands,
            login: Mutex::new(None),
            runtime: tokio::runtime::Handle::current(),
            settings: AccountSettings::default(),
            gates: Mutex::new(Gates::default()),
            client: Mutex::new(None),
            me: Mutex::new(Me::default()),
            chats: Mutex::new(()),
            active: Mutex::new(HashMap::new()),
            history: Mutex::new(HashMap::new()),
            asked: Mutex::new(HashSet::new()),
            acks: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            restricted: Mutex::new(None),
            held: Mutex::new(None),
            watched: Mutex::new(None),
            followed: Mutex::new(None),
            reading: Mutex::new(HashMap::new()),
            blocked_asked: Mutex::new(None),
            told_doing: Mutex::new(None),
            looked_up: Default::default(),
            searches: AtomicU64::new(0),
            page: Mutex::new(None),
            pages_asked: Mutex::new(HashMap::new()),
            present: Mutex::new(None),
            connections: AtomicU64::new(0),
            pager: Mutex::new(Pager::default()),
        }
    }

    // Connection

    pub fn client(&self) -> Result<Arc<Client>> {
        lock(&self.client).clone().ok_or_else(|| anyhow!(texts::NO_CLIENT))
    }

    /// The client, only while messages can go out.
    pub fn online(&self) -> Result<Arc<Client>> {
        self.client().and_then(|c| if c.is_session_ready() { Ok(c) } else { Err(anyhow!(texts::OFFLINE)) })
    }

    pub fn set_client(&self, client: Option<Arc<Client>>) {
        *lock(&self.client) = client;
    }

    /// Where the inline preview of a message is kept.
    pub fn preview_file(&self, chat: &str, id: &str) -> PathBuf {
        self.media_dir().join(format!("thumb-{}.jpg", message_file(chat, id)))
    }

    /// Where the picture of what a message answers is kept.
    pub fn quote_file(&self, chat: &str, id: &str) -> PathBuf {
        self.media_dir().join(format!("thumb-quote-{}.jpg", message_file(chat, id)))
    }

    pub fn forget_preview(&self, chat: &str, id: &str) {
        for file in [self.preview_file(chat, id), self.quote_file(chat, id)] {
            let _ = std::fs::remove_file(file);
        }
    }

    pub fn state(&self, state: AccountState) {
        self.host.account_state(&self.account, state);
    }

    pub fn media_dir(&self) -> PathBuf {
        let dir = self.host.media_dir(&self.account);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log::error!("[whatsapp] creating the media directory: {e}");
        }
        dir
    }

    // The account's own user

    /// Reads the linked number and name from the client and reports them.
    pub fn refresh_me(&self) {
        let Ok(client) = self.client() else { return };
        let me =
            Me { pn: client.pn().map(|j| jid::bare(&j)), lid: client.lid().map(|j| jid::bare(&j)), name: client.push_name() };
        if let (Some(lid), Some(pn)) = (&me.lid, &me.pn) {
            check("saving the own address", self.store.learn_lid(lid, pn));
        }
        if let Some(pn) = &me.pn {
            let name = Some(me.name.as_str()).filter(|n| !n.is_empty());
            self.host.account_profile(&self.account, &jid::fallback_name(pn), name);
        }
        *lock(&self.me) = me;
    }

    /// Remembers the address handed out by pairing, before the client has it.
    pub fn learn_own_address(&self, pn: &Jid, lid: &Jid) {
        let mut me = lock(&self.me);
        me.pn = Some(jid::bare(pn));
        me.lid = Some(jid::bare(lid));
    }

    pub fn me(&self) -> Me {
        lock(&self.me).clone()
    }

    pub fn is_me(&self, id: &str) -> bool {
        let me = lock(&self.me);
        me.pn.as_deref() == Some(id) || me.lid.as_deref() == Some(id)
    }

    // People and chats

    /// Identifier Confluence files a person or chat under.
    pub fn canonical(&self, jid: &Jid) -> String {
        self.store.canonical(&jid::bare(jid))
    }

    /// The address a change of this chat's settings has to name. The phone
    /// ignores one it does not know the chat by, and that can be either of a
    /// person's two.
    pub async fn sync_jid(&self, chat: &str) -> Result<Jid> {
        let own = jid::parse(chat).ok_or_else(|| anyhow!("not a WhatsApp chat"))?;
        if jid::kind(chat) != ChatKind::Direct {
            return Ok(own);
        }
        let known = self.store.chat(chat)?;
        if let Some(seen) = known.sync_jid.or(known.history_jid).as_deref().and_then(jid::parse) {
            return Ok(seen);
        }
        let Ok(client) = self.client() else { return Ok(own) };
        if !client.is_lid_migrated().await {
            return Ok(own);
        }
        let pair = client.get_lid_pn_entry(&own).await?;
        Ok(pair.map_or(own, |p| Jid::lid(&*p.lid)))
    }

    /// Name of a person, or their number when nothing better is known.
    pub fn person(&self, id: &str) -> String {
        if self.is_me(id) {
            return "You".into();
        }
        check("reading a name", self.store.names(id)).shown().unwrap_or_else(|| jid::fallback_name(id))
    }

    /// Name of a chat, when something better than its address is known.
    fn known_name(&self, id: &str) -> Option<String> {
        if jid::kind(id) != ChatKind::Direct {
            return check("reading a group", self.store.group(id)).0;
        }
        if self.is_me(id) {
            let name = self.me().name;
            return Some(if name.is_empty() { "You".into() } else { format!("{name} (you)") });
        }
        check("reading a name", self.store.names(id)).shown()
    }

    pub fn chat_name(&self, id: &str) -> String {
        self.known_name(id).unwrap_or_else(|| jid::fallback_name(id))
    }

    /// Changes a chat, creating it first when it is new.
    pub fn update_chat(&self, id: &str, change: impl FnOnce(&mut Chat)) {
        let created = {
            let _guard = lock(&self.chats);
            let known = self.host.get_chat(&self.account, id);
            let mut chat = known.clone().unwrap_or_else(|| {
                let mut chat = Chat {
                    account: self.account.clone(),
                    id: id.to_string(),
                    name: self.chat_name(id),
                    kind: jid::kind(id),
                    ..Chat::default()
                };
                self.recall(&mut chat);
                chat
            });
            change(&mut chat);
            self.describe(&mut chat);
            if known.as_ref() != Some(&chat) {
                self.host.upsert_chat(chat);
            }
            known.is_none()
        };
        if created {
            self.look_up(id);
            self.order_pins();
        }
    }

    // What a chat allows

    /// What is known of a chat that decides what it allows. A group nobody
    /// said anything about is taken for one I am in.
    pub fn facts(&self, chat: &str) -> ChatFacts {
        let row = check("reading a chat", self.store.chat(chat));
        let mine = self.is_me(chat);
        let timer = check("reading a timer", self.store.timer(chat));
        let facts = ChatFacts {
            kind: jid::kind(chat),
            mine,
            shape: if mine { shape::SAVED } else { "" },
            phone_only: row.phone_only,
            blocked: check("reading a person", self.store.is_blocked(chat)),
            timer: timer > 0,
            gates: *lock(&self.gates),
            ..ChatFacts::default()
        };
        if facts.kind != ChatKind::Group {
            return facts;
        }
        let group = check("reading a group", self.store.group_row(chat));
        let who = |admins: Option<bool>| admins.map(|admins| if admins { Who::Admins } else { Who::Everyone });
        ChatFacts {
            membership: group.standing.unwrap_or_default(),
            role: group.role.unwrap_or_default(),
            size: check("reading a group", self.store.group(chat)).1,
            settings: ChatSettings {
                send: who(group.announce),
                edit_info: who(group.locked),
                add_members: who(group.all_add.map(|all| !all)),
                approval: group.approval,
                admin_reports: group.admin_reports,
                disappearing: Some(timer),
                history_for_new: group.history_for_new,
                invite_link: who(group.all_link.map(|all| !all)),
                share_history: who(group.all_share.map(|all| !all)),
                forwarded_many: group.no_many_forwards.map(|no| !no),
                limited_sharing: group.limited_sharing,
                ..ChatSettings::default()
            },
            shape: match (group.community, group.announcements) {
                (Some(true), _) => shape::COMMUNITY,
                (_, Some(true)) => shape::ANNOUNCEMENTS,
                _ => "",
            },
            ended: group.ended == Some(true),
            ..facts
        }
    }

    /// Says in a chat what it allows, as far as that is known now.
    fn describe(&self, chat: &mut Chat) {
        let facts = self.facts(&chat.id);
        (chat.membership, chat.closed) = rights::standing(&facts);
        chat.caps = Some(rights::told_of_chat(&facts));
        chat.limits = Some(rights::chat_limits(&facts));
        chat.blocked = facts.blocked;
        chat.shape = facts.shape.to_string();
        match facts.kind {
            ChatKind::Group => chat.parent = check("reading a group", self.store.group_row(&chat.id)).parent,
            ChatKind::Direct => chat.verified = check("reading a name", self.store.names(&chat.id)).verified,
            ChatKind::Channel => {}
        }
    }

    /// Something that decides what a chat allows changed.
    pub fn redescribe(&self, chat: &str) {
        self.update_known_chat(chat, |_| {});
    }

    /// Refuses what a chat that is left to the account's phone does not allow.
    pub fn may_reach(&self, chat: &str) -> Result<()> {
        if self.store.chat(chat)?.phone_only {
            return Err(Refused(texts::PHONE_ONLY.into()).into());
        }
        Ok(())
    }

    /// The same for every chat.
    pub fn redescribe_all(&self) {
        for chat in check("reading chats", self.store.chats()) {
            self.redescribe(&chat);
        }
    }

    /// Changes a chat only if the daemon has it.
    pub fn update_known_chat(&self, id: &str, change: impl FnOnce(&mut Chat)) {
        if self.host.get_chat(&self.account, id).is_some() {
            self.update_chat(id, change);
        }
    }

    /// Asks for what a chat's messages do not carry: picture, subject, members.
    pub fn look_up(&self, id: &str) {
        if jid::kind(id) == ChatKind::Group {
            let _ = self.errands.send(Errand::Group(id.to_string()));
        }
        let _ = self.errands.send(Errand::Avatar { id: id.to_string(), changed: false });
    }

    /// Brings a chat's name up to date after learning one, or after losing it.
    pub fn refresh_name(&self, id: &str) {
        let name = self.known_name(id);
        if name.is_some() || jid::kind(id) == ChatKind::Direct {
            self.update_known_chat(id, |c| c.name = name.unwrap_or_else(|| jid::fallback_name(id)));
        }
    }

    /// Learns that two addresses are the same person and joins their chats.
    pub fn learn_pair(&self, a: &Jid, b: &Jid) {
        if let Some((lid, pn)) = jid::lid_pair(a, b) {
            self.learn_lid(&lid, &pn);
        }
    }

    pub fn learn_lid(&self, lid: &str, pn: &str) {
        if self.store.canonical(lid) == pn {
            return;
        }
        if self.host.get_chat(&self.account, lid).is_some() && !self.host.keeps_identity() {
            // The chat stays where it is until the service can move it.
            return check("saving an address", self.store.hold_lid(lid, pn));
        }
        if check("saving an address", self.store.learn_lid(lid, pn)) {
            self.move_chat(lid, pn);
        }
    }

    /// Files under `new` what was under `old`, for good.
    fn move_chat(&self, old: &str, new: &str) {
        let moved = check("joining chats", self.store.rename_chat(old, new));
        let Some(before) = self.host.get_chat(&self.account, old) else {
            self.refresh_name(new);
            return self.sign_again(new);
        };
        let there = self.host.get_chat(&self.account, new);
        self.update_chat(new, |_| {});
        self.host.rename_chat(&self.account, old, new, None);
        self.update_known_chat(new, |c| {
            // Put away stays only what was so in both, unless the account's
            // devices said it.
            c.archived = before.archived && there.is_none_or(|t| t.archived);
            c.avatar = c.avatar.take().or(before.avatar);
            self.recall(c);
        });
        let mut watched = lock(&self.watched);
        if watched.as_deref() == Some(old) {
            *watched = Some(new.to_string());
        }
        drop(watched);
        self.order_pins();
        let of_theirs = |m: &Message| m.sender == old;
        let messages: Vec<Message> = moved
            .iter()
            .filter_map(|id| self.host.get_message(&self.account, new, id))
            .filter(of_theirs)
            .map(|m| Message { sender: new.to_string(), ..m })
            .collect();
        if !messages.is_empty() {
            self.host.upsert_messages(messages);
        }
        self.refresh_name(new);
        self.sign_again(new);
    }

    /// Tells the service what it could not be told when it was learned.
    pub fn tell_held_pairs(&self) {
        if !self.host.keeps_identity() {
            return;
        }
        for (old, new) in check("reading addresses", self.store.held_lids()) {
            if jid::parse(&old).is_some_and(|j| j.is_lid()) {
                self.learn_lid(&old, &new);
            } else {
                check("saving an address", self.store.forget_lid(&old));
                self.change_number(&old, &new, now_ms());
            }
        }
    }

    /// Somebody has a new phone number. Their old one may be another person's
    /// some day, so it is not kept as an address of theirs.
    pub fn change_number(&self, old: &str, new: &str, ts: Timestamp) {
        if old == new || self.host.get_chat(&self.account, old).is_none() {
            return;
        }
        if self.host.get_chat(&self.account, new).is_none() {
            if self.host.keeps_identity() {
                self.move_chat(old, new);
            } else {
                check("saving an address", self.store.hold_lid(old, new));
            }
            return;
        }
        // Both have messages, and which is which is for the user to see.
        for chat in [old, new] {
            let line = ServiceLine {
                kind: "migrated".into(),
                actor: Some(new.to_string()),
                actor_name: Some(self.person(new)),
                value: Some(jid::fallback_name(new)),
                text: texts::NEW_NUMBER.into(),
                ..ServiceLine::default()
            };
            self.line(chat, &format!("notice-number-{ts}"), ts, Content::Service(line));
        }
    }

    /// The lids of an envelope that nobody has said the phone number of.
    pub fn strangers(&self, info: &MessageInfo) -> Vec<Jid> {
        let s = &info.source;
        let named = [Some(&s.chat), Some(&s.sender), s.recipient.as_ref()].into_iter().flatten();
        named
            .chain(&info.bcl_participants)
            .filter(|j| j.is_lid())
            .map(|j| j.to_user_jid())
            .filter(|j| !self.store.knows_lid(&jid::bare(j)))
            .collect()
    }

    /// Asks the library, which keeps a list of its own, for the phone numbers
    /// of these people. Each is asked for once.
    pub async fn ask_addresses(&self, people: Vec<Jid>) {
        let Ok(client) = self.client() else { return };
        for lid in people {
            if !lock(&self.asked).insert(jid::bare(&lid)) {
                continue;
            }
            match client.get_lid_pn_entry(&lid).await {
                Ok(Some(pair)) => self.learn_pair(&Jid::lid(&*pair.lid), &Jid::pn(&*pair.phone_number)),
                Ok(None) => {}
                Err(e) => log::warn!("[whatsapp] looking an address up: {e}"),
            }
        }
    }

    /// `Message::order` of a message that arrives now. One that is shown
    /// already keeps its place.
    pub fn order(&self, chat: &str, id: &str) -> i64 {
        match self.host.get_message(&self.account, chat, id) {
            Some(m) if m.order != 0 => m.order,
            _ => check("placing a message", self.store.order_of(chat, id)),
        }
    }

    /// How many people a message to this chat reaches; `u32::MAX` if unknown.
    pub fn recipients(&self, chat: &str) -> u32 {
        match jid::kind(chat) {
            ChatKind::Group => {
                check("reading a group", self.store.group(chat)).1.map_or(u32::MAX, |n| n.saturating_sub(1).max(1))
            }
            _ => 1,
        }
    }

    // Who is writing or recording

    /// Notes what somebody is doing in a chat. One person does one thing at a
    /// time: a recording takes the place of writing.
    pub fn doing(self: &Arc<Self>, chat: &str, user: &str, what: ChatActivity) {
        let what = Some(what).filter(|what| *what != ChatActivity::Idle);
        let before = {
            let mut active = lock(&self.active);
            let users = active.entry(chat.to_string()).or_default();
            let before = match what {
                Some(what) => users.insert(user.to_string(), (what, Instant::now())),
                None => users.remove(user),
            };
            if users.is_empty() {
                active.remove(chat);
            }
            before.map(|(what, _)| what)
        };
        if before == what {
            return;
        }
        before.into_iter().chain(what).for_each(|what| self.report(chat, what));
        self.report_all(chat);
        if before.is_none() {
            // The "stopped" notice gets lost when the peer drops offline.
            let (shared, chat, user) = (self.clone(), chat.to_string(), user.to_string());
            self.runtime.spawn(async move {
                loop {
                    match shared.overdue(&chat, &user) {
                        ControlFlow::Continue(()) => tokio::time::sleep(ACTIVITY_LIFETIME).await,
                        ControlFlow::Break(Some(what)) => {
                            shared.report(&chat, what);
                            return shared.report_all(&chat);
                        }
                        ControlFlow::Break(None) => return,
                    }
                }
            });
        }
    }

    /// Drops what the user was doing, and tells it, once it is too old. Breaks
    /// also when there is nothing any more.
    fn overdue(&self, chat: &str, user: &str) -> ControlFlow<Option<ChatActivity>> {
        let mut active = lock(&self.active);
        let Some(users) = active.get_mut(chat) else { return ControlFlow::Break(None) };
        if users.get(user).is_some_and(|(_, last)| last.elapsed() < ACTIVITY_LIFETIME) {
            return ControlFlow::Continue(());
        }
        let old = users.remove(user).map(|(what, _)| what);
        if users.is_empty() {
            active.remove(chat);
        }
        ControlFlow::Break(old)
    }

    fn report(&self, chat: &str, what: ChatActivity) {
        let users: Vec<String> = {
            let active = lock(&self.active);
            let doing = active.get(chat).into_iter().flatten().filter(|(_, (now, _))| *now == what);
            doing.map(|(user, _)| user.clone()).collect()
        };
        let names = users.iter().map(|u| self.person(u)).collect();
        match what {
            ChatActivity::RecordingAudio => self.host.recording(&self.account, chat, names),
            _ => self.host.typing(&self.account, chat, names),
        }
    }

    /// Who does what in a chat, all of them in one list.
    fn report_all(&self, chat: &str) {
        let mut users: Vec<(String, ChatActivity)> = {
            let active = lock(&self.active);
            active.get(chat).into_iter().flatten().map(|(user, (what, _))| (user.clone(), *what)).collect()
        };
        users.sort_by(|a, b| a.0.cmp(&b.0));
        let kind = |what| if what == ChatActivity::RecordingAudio { "recording_voice" } else { "typing" };
        let users = users.into_iter().map(|(user, what)| {
            let name = self.person(&user);
            Activity { user, name, kind: kind(what).into() }
        });
        self.host.activity(&self.account, chat, users.collect());
    }

    // Requests for older history

    pub fn await_history(&self, request: &str) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        lock(&self.history).insert(request.to_string(), tx);
        rx
    }

    pub fn answer_history(&self, request: &str, more: bool) {
        if let Some(tx) = lock(&self.history).remove(request) {
            let _ = tx.send(more);
        }
    }

    pub fn forget_history(&self, request: &str) {
        lock(&self.history).remove(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_stay_inside_the_directory() {
        assert_eq!(safe_name("3EB0-AB_9"), "3EB0-AB_9");
        assert_eq!(safe_name("../../etc/passwd"), "______etc_passwd");
        assert_eq!(safe_name(&"a".repeat(500)).len(), 120);
    }

    #[test]
    fn message_files_are_told_apart_by_chat() {
        let name = message_file("120363000000000001@g.us", "3EB0AB");
        assert_eq!(name, message_file("120363000000000001@g.us", "3EB0AB"));
        assert!(name.len() == 32 && name.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(name, message_file("34600111222@s.whatsapp.net", "3EB0AB"));
        assert_ne!(name, message_file("120363000000000001@g.us", "3EB0AC"));
        // Where the chat ends and the identifier begins is part of the name.
        assert_ne!(message_file("ab", "c"), message_file("a", "bc"));
    }
}
