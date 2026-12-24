//! Drives the event side against an in-memory daemon.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use confluence_core::backend::{Host, SendFailed};
use confluence_core::model::*;
use tokio::sync::mpsc;
use whatsapp_rust::prelude::{MessageInfo, *};
use whatsapp_rust::types::events::{
    ChatPresenceUpdate, DecryptFailMode, Receipt, UnavailableType, UndecryptableMessage,
};
use whatsapp_rust::types::message::{EditAttribute, MessageSource};
use whatsapp_rust::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::waproto::whatsapp::message as pb;
use whatsapp_rust::waproto::whatsapp::web_message_info::StubType;

use crate::background::Errand;
use crate::calls::Calls;
use crate::convert::Action;
use crate::login::LoginEvent;
use crate::shared::{Shared, lock};
use crate::store::SideStore;

/// A directory that goes away with the test.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("confluence-whatsapp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The id a message had here, its id on the network, and why it did not go.
type Outcome = (String, Option<String>, Option<SendFailed>);

#[derive(Default)]
pub struct Daemon {
    dir: PathBuf,
    chats: Mutex<BTreeMap<String, Chat>>,
    pub messages: Mutex<HashMap<(String, String), Message>>,
    pub notified: Mutex<Vec<String>>,
    states: Mutex<Vec<AccountState>>,
    stickers: Mutex<Vec<(PathBuf, StickerInfo)>>,
    unstarred: Mutex<Vec<String>>,
    /// Everything that was told about calls, in order.
    pub calls: Mutex<Vec<CallInfo>>,
    /// The messages of each batch of history, as they were handed over.
    pub batches: Mutex<Vec<Vec<String>>>,
    typing: Mutex<Vec<Vec<String>>>,
    recording: Mutex<Vec<Vec<String>>>,
    /// Who did what each time that was told.
    pub activity: Mutex<Vec<Vec<Activity>>>,
    pub headers: Mutex<Vec<Header>>,
    /// Bytes told of the files of messages.
    pub progress: Mutex<Vec<(String, u64, Option<u64>)>>,
    /// Whether downloads run by themselves, not for the user.
    pub unasked: AtomicBool,
    pub settings: Mutex<Settings>,
    /// The secrets of the account, by name.
    pub secrets: Mutex<HashMap<String, String>>,
    /// A service that can neither move a chat nor fold two messages.
    pub forgetful: AtomicBool,
    /// Every message that was handed over, one by one or in a batch.
    pub told: Mutex<Vec<String>>,
    /// Chats that became another one, and messages that did.
    pub renamed: Mutex<Vec<(String, String)>>,
    pub aliases: Mutex<Vec<(String, String)>>,
    /// Chats and messages that were taken away.
    pub removed: Mutex<Vec<String>>,
    /// What became known of messages after they were sent.
    pub outcomes: Mutex<Vec<Outcome>>,
    pub waits: Mutex<Vec<Option<Timestamp>>>,
    /// Pages that were told to have changed.
    pub pages: Mutex<Vec<String>>,
}

impl Daemon {
    /// One whose files go to `dir`.
    pub fn at(dir: &Path) -> Self {
        Daemon { dir: dir.into(), ..Daemon::default() }
    }

    pub fn states(&self) -> Vec<AccountState> {
        lock(&self.states).clone()
    }

    pub fn set(&self, change: impl FnOnce(&mut Settings)) {
        change(&mut lock(&self.settings));
    }
}

impl Host for Daemon {
    fn account_state(&self, _: &str, state: AccountState) {
        lock(&self.states).push(state);
    }
    fn account_profile(&self, _: &str, _: &str, _: Option<&str>) {}
    fn account_needs_verification(&self, _: &str, _: bool) {}
    fn upsert_chat(&self, chat: Chat) {
        lock(&self.chats).insert(chat.id.clone(), chat);
    }
    fn get_chat(&self, _: &str, chat: &str) -> Option<Chat> {
        lock(&self.chats).get(chat).cloned()
    }
    fn remove_chat(&self, _: &str, chat: &str) {
        lock(&self.removed).push(chat.into());
        lock(&self.chats).remove(chat);
        lock(&self.messages).retain(|(c, _), _| c != chat);
    }
    fn upsert_message(&self, m: Message, notify: bool) {
        if notify {
            lock(&self.notified).push(m.id.clone());
        }
        lock(&self.told).push(m.id.clone());
        if let Some(local) = &m.replaces {
            lock(&self.messages).remove(&(m.chat.clone(), local.clone()));
        }
        lock(&self.messages).insert((m.chat.clone(), m.id.clone()), m);
    }
    fn upsert_messages(&self, messages: Vec<Message>) {
        lock(&self.batches).push(messages.iter().map(|m| m.id.clone()).collect());
        for m in messages {
            self.upsert_message(m, false);
        }
    }
    fn get_message(&self, _: &str, chat: &str, id: &str) -> Option<Message> {
        lock(&self.messages).get(&(chat.into(), id.into())).cloned()
    }
    fn remove_message(&self, _: &str, chat: &str, id: &str) {
        assert!(!lock(&self.aliases).iter().any(|(alias, _)| alias == id), "{id} is another message now");
        lock(&self.removed).push(id.into());
        lock(&self.messages).remove(&(chat.into(), id.into()));
    }
    fn typing(&self, _: &str, _: &str, users: Vec<String>) {
        lock(&self.typing).push(users);
    }
    fn recording(&self, _: &str, _: &str, users: Vec<String>) {
        lock(&self.recording).push(users);
    }
    fn activity(&self, _: &str, _: &str, users: Vec<Activity>) {
        lock(&self.activity).push(users);
    }
    fn header(&self, header: Header) {
        lock(&self.headers).push(header);
    }
    fn transfer_progress(&self, _: &str, _: &str, message: &str, done: u64, total: Option<u64>) {
        lock(&self.progress).push((message.into(), done, total));
    }
    fn transfer_is_manual(&self, _: &str, _: &str, _: &str) -> bool {
        !self.unasked.load(Ordering::Relaxed)
    }
    fn call(&self, call: CallInfo) {
        lock(&self.calls).push(call);
    }
    fn login_step(&self, _: u64, _: LoginStep) {}
    fn add_sticker(&self, _: &Path, _: bool, _: Timestamp) {
        panic!("this call names no account");
    }
    fn sync_sticker(&self, account: &str, file: &Path, info: StickerInfo) {
        assert_eq!(account, "wa-1");
        lock(&self.stickers).push((file.into(), info));
    }
    fn unstar_sticker(&self, id: &str) {
        lock(&self.unstarred).push(id.into());
    }
    fn data_dir(&self, _: &str) -> PathBuf {
        self.dir.clone()
    }
    fn media_dir(&self, _: &str) -> PathBuf {
        self.dir.clone()
    }
    fn save_secret(&self, _: &str, _: &str, _: &str) {}
    fn load_secret(&self, _: &str, key: &str) -> Option<String> {
        lock(&self.secrets).get(key).cloned()
    }
    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    fn keeps_identity(&self) -> bool {
        !self.forgetful.load(Ordering::Relaxed)
    }
    fn rename_chat(&self, _: &str, old: &str, new: &str, prefix: Option<&str>) {
        assert!(prefix.is_none() && self.keeps_identity());
        let mut chats = lock(&self.chats);
        let before = chats.remove(old).expect("the old chat is there");
        let chat = chats.get_mut(new).expect("the new chat was handed over first");
        chat.unread += before.unread;
        chat.pinned |= before.pinned;
        chat.muted |= before.muted;
        chat.archived |= before.archived;
        let mut messages = lock(&self.messages);
        let moved: Vec<_> = messages.keys().filter(|(chat, _)| chat == old).cloned().collect();
        for key in moved {
            let m = messages.remove(&key).unwrap();
            messages.entry((new.into(), key.1)).or_insert(Message { chat: new.into(), ..m });
        }
        lock(&self.renamed).push((old.into(), new.into()));
    }
    fn alias_message(&self, _: &str, chat: &str, alias: &str, id: &str) {
        assert!(self.keeps_identity());
        let mut messages = lock(&self.messages);
        if let Some(m) = messages.remove(&(chat.into(), alias.into())) {
            let kept = messages.entry((chat.into(), id.into()));
            let kept = kept.or_insert_with(|| Message { id: id.into(), ..m.clone() });
            kept.starred |= m.starred;
        }
        lock(&self.aliases).push((alias.into(), id.into()));
    }
    fn chat_info_changed(&self, _: &str, chat: &str) {
        lock(&self.pages).push(chat.into());
    }
    fn send_wait(&self, _: &str, until: Option<Timestamp>) {
        lock(&self.waits).push(until);
    }
    fn send_outcome(&self, _: &str, _: &str, local: &str, id: Option<&str>, failed: Option<SendFailed>) {
        lock(&self.outcomes).push((local.into(), id.map(Into::into), failed));
    }
}

/// Builds the real client on an empty store. It must notice that no phone is
/// linked and stay off the network.
#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_session_asks_for_a_login() {
    let dir = std::env::temp_dir().join(format!("confluence-session-test-{}", std::process::id()));
    let host = Arc::new(Daemon { dir: dir.clone(), ..Daemon::default() });
    let backend = crate::restore(host.clone(), "wa-1").await.unwrap();
    backend.connect().await.unwrap();
    assert_eq!(*lock(&host.states), [AccountState::Connecting, AccountState::NeedsLogin]);
    assert!(backend.send_text(ANA, "hi", None).await.is_err());
    backend.disconnect().await;
    assert_eq!(lock(&host.states).last(), Some(&AccountState::Offline));
    drop(backend);
    let _ = std::fs::remove_dir_all(dir);
}

pub struct Bench {
    pub host: Arc<Daemon>,
    pub shared: Arc<Shared>,
    pub errands: mpsc::UnboundedReceiver<Errand>,
}

pub const ANA: &str = "34600111222@s.whatsapp.net";
pub const ANA_LID: &str = "99887766@lid";
pub const GROUP: &str = "120363000000000001@g.us";

pub fn bench() -> Bench {
    bench_in(PathBuf::new())
}

/// A bench whose files go to `dir`.
pub fn bench_in(dir: impl Into<PathBuf>) -> Bench {
    bench_with(dir.into(), Calls::new())
}

/// A bench with calls set up for a test.
pub fn bench_with(dir: PathBuf, calls: Calls) -> Bench {
    let host = Arc::new(Daemon { dir, ..Daemon::default() });
    let (jobs, _) = async_channel::unbounded();
    let (errands, rx) = mpsc::unbounded_channel();
    let mut shared = Shared::new(host.clone(), "wa-1", SideStore::in_memory(), jobs, errands);
    shared.calls = calls;
    let shared = Arc::new(shared);
    let me = |s: &str| s.parse::<Jid>().unwrap();
    shared.learn_own_address(&me("34999@s.whatsapp.net"), &me("5555@lid"));
    Bench { host, shared, errands: rx }
}

/// What the server says about a message: where it came from and when.
pub fn envelope(id: &str, chat: &str, sender: &str, alt: Option<&str>) -> MessageInfo {
    let from_me = sender.starts_with("34999");
    let mut source = MessageSource::default();
    source.chat = chat.parse().unwrap();
    source.sender = sender.parse().unwrap();
    source.sender_alt = alt.map(|a| a.parse().unwrap());
    source.is_from_me = from_me;
    source.is_group = chat.ends_with("@g.us");
    let mut info = MessageInfo::default();
    info.source = source;
    info.id = id.into();
    info.push_name = if from_me { "Me" } else { "Ana" }.into();
    info.timestamp = whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap();
    info
}

/// A message that came and cannot be read yet.
pub fn unreadable(id: &str, chat: &str, sender: &str) -> Event {
    let u = UndecryptableMessage::builder().info(Arc::new(envelope(id, chat, sender, None)));
    let u = u.is_unavailable(false).unavailable_type(UnavailableType::Unknown);
    Event::UndecryptableMessage(u.decrypt_fail_mode(DecryptFailMode::Show).build())
}

impl Bench {
    pub fn receive(&self, id: &str, chat: &str, sender: &str, alt: Option<&str>, message: &wa::Message) {
        self.shared.on_message(message, &envelope(id, chat, sender, alt), None);
    }

    pub fn message(&self, chat: &str, id: &str) -> Message {
        self.host.get_message("", chat, id).expect("message is stored")
    }

    pub fn chat(&self, id: &str) -> Chat {
        self.host.get_chat("", id).expect("chat is stored")
    }
}

pub fn protocol(kind: pb::protocol_message::Type, target: &str, edited: Option<wa::Message>) -> wa::Message {
    let mut key = wa::MessageKey::default();
    key.id = Some(target.into());
    let mut p = pb::ProtocolMessage::default();
    p.r#type = Some(kind);
    p.key = MessageField::some(key);
    if let Some(m) = edited {
        p.edited_message = MessageField::some(m);
    }
    let mut m = wa::Message::default();
    m.protocol_message = MessageField::some(p);
    m
}

#[tokio::test]
async fn an_incoming_message_notifies_once() {
    let b = bench();
    b.receive("A1", ANA, ANA, None, &wa::Message::text("hello"));
    b.receive("A1", ANA, ANA, None, &wa::Message::text("hello"));
    assert_eq!(*lock(&b.host.notified), ["A1"]);
    let chat = b.chat(ANA);
    // A name people give themselves says so.
    assert_eq!((chat.unread, chat.name.as_str()), (1, "~Ana"));
    let m = b.message(ANA, "A1");
    assert_eq!((m.ts, m.outgoing, m.sender_name.as_str()), (1_700_000_000_000, false, "~Ana"));
    // Answering from the phone reads the chat and does not notify.
    b.receive("A2", ANA, "34999@s.whatsapp.net", None, &wa::Message::text("hi"));
    assert_eq!(b.chat(ANA).unread, 0);
    assert_eq!(lock(&b.host.notified).len(), 1);
}

#[tokio::test]
async fn a_person_has_one_chat_under_both_addresses() {
    let b = bench();
    b.receive("A1", ANA_LID, ANA_LID, None, &wa::Message::text("who am I"));
    assert_eq!(b.chat(ANA_LID).unread, 1);
    b.receive("A2", ANA_LID, ANA_LID, Some(ANA), &wa::Message::text("me"));
    assert!(b.host.get_chat("", ANA_LID).is_none());
    assert_eq!(b.chat(ANA).unread, 2);
    assert_eq!(b.message(ANA, "A1").sender, ANA);
    b.receive("A3", ANA, ANA, None, &wa::Message::text("again"));
    assert_eq!(lock(&b.host.chats).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn lid_chat_uses_library_mapping() {
    use whatsapp_rust::test_support::CallFixture;
    let b = bench();
    let fixture = CallFixture::new().await.unwrap();
    let (lid, phone) = (fixture.peer().to_string(), fixture.cache_peer_phone("34600111222").await.to_string());
    b.shared.set_client(Some(fixture.client().clone()));
    // The message itself does not say whose address it is.
    let info = envelope("A1", &lid, &lid, None);
    b.shared.ask_addresses(b.shared.strangers(&info)).await;
    b.shared.on_message(&wa::Message::text("hi"), &info, None);
    assert_eq!(lock(&b.host.chats).keys().cloned().collect::<Vec<_>>(), [phone.as_str()]);
    assert_eq!(b.message(&phone, "A1").sender, phone);
    // Nobody is asked about twice, and those who are known not at all.
    assert!(b.shared.strangers(&info).is_empty());
    let unknown = envelope("A2", "777@lid", "777@lid", None);
    b.shared.ask_addresses(b.shared.strangers(&unknown)).await;
    assert!(!b.shared.strangers(&unknown).is_empty());
    fixture.shutdown().await.unwrap();
}

/// A chat with something the service knows of it.
fn lid_chat() -> Bench {
    let b = bench();
    for id in ["A1", "A2"] {
        b.receive(id, ANA_LID, ANA_LID, None, &wa::Message::text(id));
    }
    b.shared.update_known_chat(ANA_LID, |c| c.pinned = true);
    b
}

#[tokio::test]
async fn learned_pair_renames_open_chat() {
    let b = lid_chat();
    b.shared.learn_lid(ANA_LID, ANA);
    b.shared.learn_lid(ANA_LID, ANA);
    assert_eq!(*lock(&b.host.renamed), [(ANA_LID.to_string(), ANA.to_string())]);
    // Who has it open is told of a new name and not of a chat that went away.
    assert!(lock(&b.host.removed).is_empty());
    assert_eq!((b.chat(ANA).unread, b.chat(ANA).pinned), (2, true));
    assert_eq!(b.message(ANA, "A2").sender, ANA);

    // Into one that is there: put away stays only what was so in both.
    for (there, archived) in [(true, true), (false, false)] {
        let b = lid_chat();
        b.shared.update_known_chat(ANA_LID, |c| c.archived = true);
        b.receive("B1", ANA, ANA, None, &wa::Message::text("B1"));
        b.shared.update_known_chat(ANA, |c| c.archived = there);
        b.shared.learn_lid(ANA_LID, ANA);
        assert_eq!((b.chat(ANA).archived, b.chat(ANA).unread), (archived, 3));
    }
}

#[tokio::test]
async fn a_learned_pair_waits_for_the_service() {
    let b = lid_chat();
    b.host.forgetful.store(true, Ordering::Relaxed);
    b.shared.learn_lid(ANA_LID, ANA);
    b.shared.tell_held_pairs();
    b.receive("A3", ANA_LID, ANA_LID, Some(ANA), &wa::Message::text("A3"));
    // Nothing moves, and the chat goes on where it is.
    assert!(lock(&b.host.renamed).is_empty() && lock(&b.host.removed).is_empty());
    assert_eq!(lock(&b.host.chats).keys().cloned().collect::<Vec<_>>(), [ANA_LID]);
    assert_eq!(b.chat(ANA_LID).unread, 3);
    b.host.forgetful.store(false, Ordering::Relaxed);
    b.shared.catch_up();
    b.shared.catch_up();
    assert_eq!(*lock(&b.host.renamed), [(ANA_LID.to_string(), ANA.to_string())]);
    assert_eq!(listed(&b, ANA), ["A1", "A2", "A3"]);
    assert_eq!(b.chat(ANA).unread, 3);
    b.receive("A4", ANA_LID, ANA_LID, None, &wa::Message::text("A4"));
    assert_eq!(b.message(ANA, "A4").sender, ANA);

    // Without a chat under it an address can be learned at any time.
    let b = bench();
    b.host.forgetful.store(true, Ordering::Relaxed);
    b.shared.learn_lid(ANA_LID, ANA);
    b.receive("A1", ANA_LID, ANA_LID, None, &wa::Message::text("A1"));
    assert_eq!(b.message(ANA, "A1").sender, ANA);
}

fn number_changed(old: &str, new: &str) -> Event {
    let changed = whatsapp_rust::types::events::ContactNumberChanged::builder()
        .old_jid(old.parse().unwrap())
        .new_jid(new.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_500).unwrap());
    Event::ContactNumberChanged(changed.build())
}

#[tokio::test]
async fn a_new_number_moves_the_chat() {
    let new = "34611222333@s.whatsapp.net";
    let b = bench();
    b.receive("A1", ANA, ANA, None, &wa::Message::text("I am moving"));
    b.shared.on_event(&number_changed(ANA, new));
    assert_eq!(*lock(&b.host.renamed), [(ANA.to_string(), new.to_string())]);
    assert_eq!((b.message(new, "A1").sender.as_str(), b.chat(new).unread), (new, 1));
    // The old number is nobody's address now: it can be given to another.
    b.receive("B1", ANA, ANA, None, &wa::Message::text("wrong person"));
    assert_eq!(b.message(ANA, "B1").sender, ANA);

    // With messages under both, each says so and stays.
    b.shared.on_event(&number_changed(ANA, new));
    b.shared.on_event(&number_changed(ANA, new));
    assert_eq!(lock(&b.host.renamed).len(), 1);
    for chat in [ANA, new] {
        let ids = listed(&b, chat);
        let Content::Service(line) = b.message(chat, &ids[1]).content else { panic!("no line in {chat}") };
        assert_eq!((ids.len(), line.kind.as_str(), line.value.as_deref()), (2, "migrated", Some("+34611222333")));
        assert_eq!(line.text, "This person has a new phone number");
    }
    // A number that never wrote is no news.
    b.shared.on_event(&number_changed("34600999888@s.whatsapp.net", "34600999889@s.whatsapp.net"));
    assert_eq!(lock(&b.host.chats).len(), 2);

    // The service may not be able to move it yet.
    let b = bench();
    b.receive("A1", ANA, ANA, None, &wa::Message::text("I am moving"));
    b.host.forgetful.store(true, Ordering::Relaxed);
    b.shared.on_event(&number_changed(ANA, new));
    b.receive("A2", ANA, ANA, None, &wa::Message::text("not yet"));
    assert_eq!(listed(&b, ANA), ["A1", "A2"]);
    b.host.forgetful.store(false, Ordering::Relaxed);
    b.shared.catch_up();
    assert_eq!(listed(&b, new), ["A1", "A2"]);
    assert!(b.host.get_chat("", ANA).is_none());
}

#[tokio::test]
async fn own_list_message_reaches_each_chat() {
    let b = bench();
    b.shared.learn_lid(ANA_LID, ANA);
    let mut info = envelope("L1", "1700000000@broadcast", "34999:3@s.whatsapp.net", None);
    let luis = "34600999888@s.whatsapp.net";
    info.bcl_participants = [ANA_LID, luis].map(|j| j.parse().unwrap()).into();
    b.receive("A1", ANA, ANA, None, &wa::Message::text("are you there?"));
    b.shared.store.set_timer(ANA, 86_400).unwrap();
    b.shared.on_message(&wa::Message::text("to all"), &info, None);
    assert_eq!(lock(&b.host.chats).len(), 2);
    // It answers nobody, and the messages of her chat still disappear.
    assert_eq!((b.chat(ANA).unread, b.shared.store.unread_count(ANA).unwrap()), (1, 1));
    assert_eq!((b.shared.store.timer(ANA).unwrap(), b.shared.store.timer(luis).unwrap()), (86_400, 0));
    for chat in [ANA, luis] {
        let m = b.message(chat, "L1");
        assert_eq!((m.outgoing, m.content.preview().as_str(), m.status), (true, "to all", Delivery::Sent));
    }
    // What becomes of it in one chat is that chat's.
    b.shared.on_event(&receipt(luis, luis, false, &["L1"], ReceiptType::Read));
    assert_eq!((b.message(ANA, "L1").status, b.message(luis, "L1").status), (Delivery::Sent, Delivery::Read));
}

#[tokio::test]
async fn without_names_nothing_is_made_up() {
    let b = bench();
    b.receive("L1", "1700000000@broadcast", "34999@s.whatsapp.net", None, &wa::Message::text("to all"));
    assert!(lock(&b.host.chats).is_empty() && lock(&b.host.messages).is_empty());
}

#[tokio::test]
async fn edits_and_revokes_come_only_from_the_author() {
    use pb::protocol_message::Type;
    let b = bench();
    let luis = "34600999888@s.whatsapp.net";
    b.receive("G1", GROUP, ANA, None, &wa::Message::text("tpyo"));
    let fix = protocol(Type::MESSAGE_EDIT, "G1", Some(wa::Message::text("typo")));
    b.receive("G2", GROUP, luis, None, &fix);
    assert!(!b.message(GROUP, "G1").edited);
    b.receive("G3", GROUP, ANA, None, &fix);
    let m = b.message(GROUP, "G1");
    assert_eq!((m.edited, m.content), (true, Content::Text { body: "typo".into() }));
    // Being in the group is not enough to delete what others wrote.
    b.receive("G4", GROUP, luis, None, &protocol(Type::REVOKE, "G1", None));
    assert_ne!(b.message(GROUP, "G1").content, Content::Deleted);
    b.receive("G5", GROUP, ANA, None, &protocol(Type::REVOKE, "G1", None));
    assert_eq!(b.message(GROUP, "G1").content, Content::Deleted);
    // None of it is a message of its own.
    assert_eq!(lock(&b.host.messages).len(), 1);
    assert_eq!(b.chat(GROUP).unread, 1);

    // An admin may, and the server is the one to say who is.
    let by_admin = |id: &str, chat: &str, sender: &str, target: &str| {
        let mut info = envelope(id, chat, sender, None);
        info.edit = EditAttribute::AdminRevoke;
        b.shared.on_message(&protocol(Type::REVOKE, target, None), &info, None);
    };
    b.receive("G6", GROUP, ANA, None, &wa::Message::text("off topic"));
    by_admin("G7", GROUP, luis, "G6");
    assert_eq!(b.message(GROUP, "G6").content, Content::Deleted);

    b.receive("D1", ANA, ANA, None, &wa::Message::text("mine"));
    b.receive("D2", ANA, "34999@s.whatsapp.net", None, &protocol(Type::REVOKE, "D1", None));
    assert_ne!(b.message(ANA, "D1").content, Content::Deleted);
    // There are no admins between two people.
    by_admin("D3", ANA, "34999@s.whatsapp.net", "D1");
    assert_ne!(b.message(ANA, "D1").content, Content::Deleted);
}

#[tokio::test]
async fn an_id_repeated_in_another_chat_has_its_own_files() {
    use pb::protocol_message::Type;
    let dir = std::env::temp_dir().join(format!("confluence-media-test-{}", std::process::id()));
    let b = bench_in(dir.clone());
    let luis = "34600999888@s.whatsapp.net";
    let picture = |preview: &[u8]| {
        let mut i = pb::ImageMessage::default();
        i.jpeg_thumbnail = Some(preview.to_vec());
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(i);
        m
    };
    let preview = |chat: &str| match b.message(chat, "X1").content {
        Content::Media(m) => m.thumbnail.expect("the preview is saved"),
        other => panic!("not a picture: {other:?}"),
    };
    b.receive("X1", GROUP, ANA, None, &picture(b"from Ana"));
    b.receive("X1", luis, luis, None, &picture(b"from Luis"));
    assert_eq!(std::fs::read(preview(GROUP)).unwrap(), b"from Ana");
    assert_eq!(std::fs::read(preview(luis)).unwrap(), b"from Luis");
    // Deleting his message leaves hers alone.
    let hers = preview(GROUP);
    b.receive("X2", luis, luis, None, &protocol(Type::REVOKE, "X1", None));
    assert_eq!(b.message(luis, "X1").content, Content::Deleted);
    assert_eq!(std::fs::read(hers).unwrap(), b"from Ana");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_pairing_code_comes_with_its_time() {
    use std::time::Duration;
    use whatsapp_rust::types::events::PairingCode;
    let b = bench();
    let (tx, mut login) = mpsc::unbounded_channel();
    *lock(&b.shared.login) = Some(tx);
    let code = PairingCode::builder().code("ABCD1234".into()).timeout(Duration::from_secs(170)).build();
    crate::session::deliver(&b.shared, Event::PairingCode(code));
    let Ok(LoginEvent::Code(code, valid)) = login.try_recv() else { panic!("no code") };
    assert_eq!((code.as_str(), valid), ("ABCD1234", Duration::from_secs(170)));
}

#[tokio::test]
async fn reactions_reach_the_message() {
    let b = bench();
    b.receive("A1", ANA, ANA, None, &wa::Message::text("hello"));
    let mut key = wa::MessageKey::default();
    key.id = Some("A1".into());
    let mut r = pb::ReactionMessage::default();
    r.key = MessageField::some(key);
    r.text = Some("👍".into());
    let mut m = wa::Message::default();
    m.reaction_message = MessageField::some(r);
    assert!(matches!(crate::convert::action(&m), Action::React { .. }));
    b.receive("A2", ANA, ANA, None, &m);
    b.receive("A3", ANA, "34999@s.whatsapp.net", None, &m);
    let both = Reaction { emoji: "👍".into(), count: 2, mine: true, ..Default::default() };
    assert_eq!(b.message(ANA, "A1").reactions, [both]);
}

#[tokio::test]
async fn the_last_reaction_of_the_history_is_the_one_that_stays() {
    let reaction = |emoji: &str| {
        let mut key = wa::MessageKey::default();
        key.id = Some("H1".into());
        let mut r = pb::ReactionMessage::default();
        r.key = MessageField::some(key);
        r.text = Some(emoji.into());
        let mut m = wa::Message::default();
        m.reaction_message = MessageField::some(r);
        Some(m)
    };
    let left = |rows: &[(bool, &str)]| {
        let b = bench();
        let mut messages = vec![stored("H1", false, 1_700_000_000, Some(wa::Message::text("hello")))];
        for (i, (from_me, emoji)) in rows.iter().enumerate() {
            messages.push(stored(&format!("R{i}"), *from_me, 1_700_000_100 + i as u64, reaction(emoji)));
        }
        messages.reverse();
        b.shared.on_conversation(&conversation(ANA, messages), false);
        b.message(ANA, "H1").reactions.into_iter().map(|r| (r.emoji, r.count, r.mine)).collect::<Vec<_>>()
    };
    assert_eq!(left(&[(false, "👍"), (false, "❤")]), [("❤".to_string(), 1, false)]);
    // Taken back in the end.
    assert_eq!(left(&[(false, "👍"), (false, "")]), []);
    // Everybody has one.
    assert_eq!(left(&[(false, "👍"), (true, "🎉"), (false, "🎉")]), [("🎉".to_string(), 2, true)]);
}

pub fn stored(id: &str, from_me: bool, ts: u64, message: Option<wa::Message>) -> wa::WebMessageInfo {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    key.from_me = Some(from_me);
    let mut w = wa::WebMessageInfo::default();
    w.key = MessageField::some(key);
    w.message_timestamp = Some(ts);
    if let Some(m) = message {
        w.message = MessageField::some(m);
    }
    w
}

pub fn conversation(id: &str, messages: Vec<wa::WebMessageInfo>) -> wa::Conversation {
    let mut c = wa::Conversation::default();
    c.id = id.into();
    c.messages = messages
        .into_iter()
        .map(|w| {
            let mut m = wa::HistorySyncMsg::default();
            m.message = MessageField::some(w);
            m
        })
        .collect();
    c
}

#[tokio::test]
async fn history_fills_a_chat_quietly() {
    let b = bench();
    let mut c = conversation(
        ANA_LID,
        vec![
            stored("H3", false, 1_700_000_300, Some(wa::Message::text("three"))),
            stored("H2", true, 1_700_000_200, Some(wa::Message::text("two"))),
            stored("H1", false, 1_700_000_100, Some(wa::Message::text("one"))),
        ],
    );
    c.pn_jid = Some(ANA.into());
    c.name = Some("Ana López".into());
    c.unread_count = Some(1);
    c.pinned = Some(1_700_000_000);
    b.shared.on_conversation(&c, false);
    let chat = b.chat(ANA);
    assert_eq!((chat.name.as_str(), chat.unread, chat.pinned, chat.muted), ("Ana López", 1, true, false));
    assert_eq!(lock(&b.host.messages).len(), 3);
    assert!(lock(&b.host.notified).is_empty());
    assert!(b.message(ANA, "H2").outgoing);
    // Only the newest incoming one is unread, and its receipt goes to the
    // address it came from.
    b.shared.store.mark_read(ANA, i64::MAX, true).unwrap();
    let owed = b.shared.store.pending_receipts().unwrap();
    assert_eq!((owed.len(), owed[0].ids.as_slice(), owed[0].wire_chat.as_str()), (1, &["H3".to_string()][..], ANA_LID));
    assert_eq!(b.shared.store.oldest(ANA).unwrap().unwrap().id, "H1");

    // Older pages do not touch the chat's state.
    let older = conversation(ANA, vec![stored("H0", false, 1_700_000_000, Some(wa::Message::text("zero")))]);
    b.shared.on_conversation(&older, true);
    assert_eq!(lock(&b.host.messages).len(), 4);
    assert!(b.chat(ANA).pinned);
}

/// Ids of a chat as the archive lists them.
pub fn listed(b: &Bench, chat: &str) -> Vec<String> {
    let messages = lock(&b.host.messages);
    let mut rows: Vec<_> =
        messages.values().filter(|m| m.chat == chat).map(|m| (m.ts, m.order, m.id.clone())).collect();
    rows.sort();
    rows.into_iter().map(|(_, _, id)| id).collect()
}

#[tokio::test]
async fn history_keeps_order_within_a_second() {
    let text = |id: &str, ts: u64| stored(id, false, ts, Some(wa::Message::text(id)));
    let second = 1_700_000_100;
    // The phone numbers them; the list may have them in any order.
    for ids in [["M5", "M6", "M7"], ["M7", "M6", "M5"], ["M6", "M7", "M5"]] {
        let b = bench();
        let mut c = conversation(ANA, ids.iter().map(|id| text(id, second)).collect());
        for m in &mut c.messages {
            let id = m.message.as_option().unwrap().key.as_option().unwrap().id.clone().unwrap();
            m.msg_order_id = Some(id[1..].parse().unwrap());
        }
        c.unread_count = Some(1);
        b.shared.on_conversation(&c, false);
        assert_eq!(*lock(&b.host.batches), [["M5", "M6", "M7"]]);
        assert_eq!(listed(&b, ANA), ["M5", "M6", "M7"]);
        assert_eq!(b.message(ANA, "M7").order, 7);
        // The last one is what is left to read.
        assert!(b.shared.store.entry(ANA, "M7").unwrap().unwrap().unread);
        assert_eq!(b.shared.store.unread_count(ANA).unwrap(), 1);
        assert_eq!(b.shared.store.oldest(ANA).unwrap().unwrap().id, "M5");

        // What arrives now goes after them, also within that second.
        for id in ["L1", "L2"] {
            let mut info = envelope(id, ANA, ANA, None);
            info.timestamp = whatsapp_rust::wacore::time::from_secs(second as i64).unwrap();
            b.shared.on_message(&wa::Message::text(id), &info, None);
        }
        b.shared.notice(ANA, "N1", second as i64 * 1000, false, Content::Notice { body: "a line".into() });
        assert_eq!(listed(&b, ANA), ["M5", "M6", "M7", "L1", "L2", "N1"]);
        assert_eq!((b.message(ANA, "L1").order, b.message(ANA, "L2").order), (8, 9));
        // Told again, it stays where it is.
        b.shared.notice(ANA, "M5", second as i64 * 1000, false, Content::Notice { body: "again".into() });
        assert_eq!(b.message(ANA, "M5").order, 5);
    }

    // Without numbers the list tells, whichever end it begins at.
    let newest_first = vec![text("D", second + 1), text("C", second), text("B", second), text("A", second - 1)];
    let mut oldest_first = newest_first.clone();
    oldest_first.reverse();
    for messages in [newest_first, oldest_first] {
        let b = bench();
        b.shared.on_conversation(&conversation(ANA, messages), false);
        assert_eq!(*lock(&b.host.batches), [["A", "B", "C", "D"]]);
        assert_eq!(listed(&b, ANA), ["A", "B", "C", "D"]);
    }
}

#[tokio::test]
async fn a_second_split_between_two_pages_keeps_its_order() {
    let text = |id: &str, ts: u64| stored(id, false, ts, Some(wa::Message::text(id)));
    let second = 1_700_000_100;
    let b = bench();
    b.shared.on_conversation(&conversation(ANA, ["E", "D", "C"].map(|id| text(id, second)).into()), false);
    // The older page may repeat what is known.
    let page = vec![text("D", second), text("C", second), text("B", second), text("A", second), text("0", second - 1)];
    b.shared.on_conversation(&conversation(ANA, page), true);
    assert_eq!(listed(&b, ANA), ["0", "A", "B", "C", "D", "E"]);
    let last = conversation(ANA, vec![text("00", second - 1), text("000", second - 1)]);
    b.shared.on_conversation(&last, true);
    assert_eq!(listed(&b, ANA), ["000", "00", "0", "A", "B", "C", "D", "E"]);
    // The next page is asked for from the oldest one.
    assert_eq!(b.shared.store.oldest(ANA).unwrap().unwrap().id, "000");
    // One the archive has lost comes back to its place.
    let place = b.message(ANA, "D").order;
    b.host.remove_message("", ANA, "D");
    b.shared.on_conversation(&conversation(ANA, ["E", "D"].map(|id| text(id, second)).into()), true);
    assert_eq!(b.message(ANA, "D").order, place);
    assert_eq!(listed(&b, ANA), ["000", "00", "0", "A", "B", "C", "D", "E"]);
}

#[tokio::test]
async fn numbers_of_the_phone_count_only_when_all_have_one() {
    let numbered = |rows: &[(&str, Option<u64>)]| {
        let b = bench();
        let rows_of = |(id, _): &(&str, Option<u64>)| stored(id, false, 1_700_000_100, Some(wa::Message::text(*id)));
        let mut c = conversation(ANA, rows.iter().map(rows_of).collect());
        for (m, (_, number)) in c.messages.iter_mut().zip(rows) {
            m.msg_order_id = *number;
        }
        b.shared.on_conversation(&c, false);
        let listed = listed(&b, ANA);
        assert_eq!(lock(&b.host.batches)[0], listed);
        listed.into_iter().map(|id| b.message(ANA, &id)).map(|m| (m.id, m.order)).collect::<Vec<_>>()
    };
    let places = |of: &[(&str, i64)]| of.iter().map(|(id, order)| (id.to_string(), *order)).collect::<Vec<_>>();
    // Zero is a number like any other.
    assert_eq!(numbered(&[("B", Some(1)), ("A", Some(0))]), places(&[("A", 0), ("B", 1)]));
    assert_eq!(numbered(&[("A", Some(0)), ("B", Some(1))]), places(&[("A", 0), ("B", 1)]));
    // Some without one, or with the same one: then the list tells.
    let by_list = places(&[("A", 1), ("B", 2), ("C", 3)]);
    assert_eq!(numbered(&[("C", Some(1)), ("B", None), ("A", Some(2))]), by_list);
    assert_eq!(numbered(&[("C", Some(0)), ("B", Some(0)), ("A", Some(0))]), by_list);
}

#[tokio::test]
async fn a_time_after_the_next_message_is_that_ones() {
    let second = 1_700_000_100;
    // The one in the middle waited on its way, and says so with its time.
    let b = bench();
    let mut c = conversation(ANA, Vec::new());
    for (id, ts, number) in [("C", second + 5, 3), ("B", second + 60, 2), ("A", second, 1)] {
        let mut page = conversation(ANA, vec![stored(id, false, ts, Some(wa::Message::text(id)))]);
        page.messages[0].msg_order_id = Some(number);
        c.messages.append(&mut page.messages);
    }
    b.shared.on_conversation(&c, false);
    assert_eq!(listed(&b, ANA), ["A", "B", "C"]);
    assert_eq!(b.message(ANA, "B").ts, (second as i64 + 5) * 1000);
}

#[tokio::test]
async fn joining_two_chats_keeps_the_order_of_their_messages() {
    let b = bench();
    for id in ["A1", "A2", "A3"] {
        b.receive(id, ANA_LID, ANA_LID, None, &wa::Message::text(id));
    }
    b.shared.learn_lid(ANA_LID, ANA);
    assert_eq!(*lock(&b.host.batches), [["A1", "A2", "A3"]]);
    assert_eq!(listed(&b, ANA), ["A1", "A2", "A3"]);
    b.receive("A4", ANA, ANA, None, &wa::Message::text("A4"));
    assert_eq!(listed(&b, ANA), ["A1", "A2", "A3", "A4"]);
}

fn sound(voice: bool) -> wa::Message {
    let mut a = pb::AudioMessage::default();
    a.ptt = Some(voice);
    let mut m = wa::Message::default();
    m.audio_message = MessageField::some(a);
    m
}

#[tokio::test]
async fn history_voice_notes_are_stored_as_played() {
    let b = bench();
    let c = conversation(
        ANA,
        vec![
            stored("H4", false, 1_700_000_400, Some(wa::Message::text("four"))),
            stored("H3", true, 1_700_000_300, Some(sound(true))),
            stored("H2", false, 1_700_000_200, Some(sound(false))),
            stored("H1", false, 1_700_000_100, Some(sound(true))),
        ],
    );
    b.shared.on_conversation(&c, false);
    let played = |id: &str| b.message(ANA, id).played;
    assert_eq!(["H1", "H2", "H3", "H4"].map(played), [true, true, false, false]);
    // One that arrives now has not been listened to.
    b.receive("L1", ANA, ANA, None, &sound(true));
    assert!(!played("L1"));
}

pub fn receipt(chat: &str, by: &str, from_me: bool, ids: &[&str], kind: ReceiptType) -> Event {
    let mut source = envelope("", chat, by, None).source;
    source.is_from_me = from_me;
    let now = whatsapp_rust::wacore::time::from_secs(1_700_000_900).unwrap();
    let ids = ids.iter().map(|id| (*id).into()).collect();
    let receipt = Receipt::builder().source(source).message_ids(ids).timestamp(now).r#type(kind).offline(false);
    Event::Receipt(receipt.build())
}

#[tokio::test]
async fn played_receipt_marks_the_own_voice_note() {
    let b = bench();
    let me = "34999@s.whatsapp.net";
    for id in ["V1", "V2"] {
        b.receive(id, ANA, me, None, &sound(true));
    }
    b.receive("V3", ANA, ANA, None, &sound(true));
    let state = |id: &str| (b.message(ANA, id).status, b.message(ANA, id).played);
    // Reading is not listening.
    b.shared.on_event(&receipt(ANA, ANA, false, &["V1"], ReceiptType::Read));
    assert_eq!(state("V1"), (Delivery::Read, false));
    b.shared.on_event(&receipt(ANA, ANA, false, &["V1", "V2", "V3"], ReceiptType::Played));
    assert_eq!(state("V1"), (Delivery::Read, true));
    // Listening is reading, though.
    assert_eq!(state("V2"), (Delivery::Read, true));
    // Hers is not marked by her own word.
    assert!(!state("V3").1);

    // The phone says what was listened to there.
    b.shared.on_event(&receipt(ANA, me, true, &["V3"], ReceiptType::ReadSelf));
    assert!(!state("V3").1);
    b.shared.on_event(&receipt(ANA, me, true, &["V3"], ReceiptType::PlayedSelf));
    assert!(state("V3").1);
}

#[tokio::test]
async fn recording_is_told_apart_from_typing() {
    let b = bench();
    b.shared.learn_names(ANA, Some("Ana"), None);
    b.shared.learn_names("34600999888@s.whatsapp.net", Some("Leo"), None);
    let says = |who: &str, state: ChatActivity| {
        let source = envelope("", GROUP, who, None).source;
        b.shared.on_event(&Event::ChatPresence(ChatPresenceUpdate::builder().source(source).state(state).build()));
    };
    let told = || {
        let take = |list: &Mutex<Vec<Vec<String>>>| std::mem::take(&mut *lock(list));
        (take(&b.host.typing), take(&b.host.recording))
    };
    let ana = || vec!["Ana".to_string()];
    says(ANA, ChatActivity::Typing);
    says(ANA, ChatActivity::Typing);
    assert_eq!(told(), (vec![ana()], vec![]));
    // Both lists change when she goes from one to the other.
    says(ANA, ChatActivity::RecordingAudio);
    assert_eq!(told(), (vec![vec![]], vec![ana()]));
    says("34600999888@s.whatsapp.net", ChatActivity::Typing);
    assert_eq!(told(), (vec![vec!["Leo".into()]], vec![]));
    // The message ends it.
    b.receive("V1", GROUP, ANA, None, &sound(true));
    assert_eq!(told(), (vec![], vec![vec![]]));
    says("34600999888@s.whatsapp.net", ChatActivity::Idle);
    says("34600999888@s.whatsapp.net", ChatActivity::Idle);
    assert_eq!(told(), (vec![vec![]], vec![]));
    // What the account does on another device is no news to its user.
    says("34999@s.whatsapp.net", ChatActivity::RecordingAudio);
    assert_eq!(told(), (vec![], vec![]));
}

#[tokio::test]
async fn group_history_names_people() {
    let b = bench();
    b.shared.learn_names(ANA, Some("Ana"), None);
    let mut added = stored("S1", false, 1_700_000_100, None);
    added.message_stub_type = Some(StubType::GROUP_PARTICIPANT_ADD);
    added.participant = Some("34600999888@s.whatsapp.net".into());
    added.message_stub_parameters = vec![ANA.into()];
    let mut c = conversation(GROUP, vec![added]);
    c.name = Some("Trip".into());
    b.shared.on_conversation(&c, false);
    assert_eq!(b.chat(GROUP).name, "Trip");
    assert_eq!(b.message(GROUP, "S1").content, Content::Notice { body: "+34600999888 added Ana".into() });
}

#[tokio::test]
async fn service_lines_of_the_history_are_told_apart_in_the_range() {
    let line = |id: &str, ts: u64| {
        let mut w = stored(id, false, ts, None);
        w.message_stub_type = Some(StubType::GROUP_PARTICIPANT_LEAVE);
        w.participant = Some(ANA.into());
        w
    };
    let mut text = stored("T1", false, 1_700_000_100, Some(wa::Message::text("hi")));
    text.participant = Some(ANA.into());
    let range = |b: &Bench| {
        let r = crate::appstate::range(&b.shared, GROUP).unwrap().unwrap();
        (r.messages.len(), r.last_message_timestamp, r.last_system_message_timestamp)
    };
    let expected = (1, Some(1_700_000_100), Some(1_700_000_300));

    let b = bench();
    let lines = [line("S2", 1_700_000_300), line("S1", 1_700_000_200)];
    b.shared.on_conversation(&conversation(GROUP, [&lines[..], &[text]].concat()), false);
    assert_eq!(range(&b), expected);

    // As version 0.1.0 left them: only the service knows what they are.
    let old = bench();
    for id in ["T1", "S1", "S2"] {
        let kept = b.shared.store.entry(GROUP, id).unwrap().unwrap();
        old.shared.store.add(&[crate::store::Entry { kind: None, proto: None, ..kept }]).unwrap();
        old.host.upsert_message(b.message(GROUP, id), false);
    }
    assert_eq!(range(&old), expected);
}

#[tokio::test]
async fn stickers_of_the_phone_reach_the_library_once() {
    use crate::stickers::{self, tests::metadata};
    let mut b = bench();
    let recent = metadata(1);
    let mut starred = metadata(2);
    starred.last_sticker_sent_ts = None;
    let mut rest = wa::HistorySync::default();
    rest.recent_stickers = vec![recent.clone()];
    rest.favorite_stickers = vec![starred];
    b.shared.on_sticker_lists(&rest);
    let hash = stickers::from_metadata(&recent, false).unwrap().hash;
    let queued: Vec<Errand> = std::iter::from_fn(|| b.errands.try_recv().ok()).collect();
    assert_eq!((queued.len(), &queued[1]), (2, &Errand::Sticker(hash.clone())));

    // Once the file is here, only news reach the library.
    let file = std::env::temp_dir().join(format!("confluence-sticker-test-{}.webp", std::process::id()));
    std::fs::write(&file, b"x").unwrap();
    b.shared.store.set_sticker_path(&hash, &file.to_string_lossy()).unwrap();
    b.shared.on_sticker_lists(&rest);
    assert!(lock(&b.host.stickers).is_empty());
    let sent = whatsapp_rust::waproto::codec::message_decode(&b.shared.store.sticker(&hash).unwrap().unwrap().proto).unwrap();
    b.receive("S0", ANA, ANA, None, &sent);
    assert!(lock(&b.host.stickers).is_empty());
    b.shared.note_sticker(stickers::from_message(&sent, 1_800_000_000_000).unwrap());
    let used = StickerInfo { used_ts: 1_800_000_000_000, ..StickerInfo::default() };
    assert_eq!(*lock(&b.host.stickers), [(file.clone(), used.clone())]);
    // Learning what it stands for is news as well, once.
    let mut labelled = sent.clone();
    labelled.sticker_message.as_option_mut().unwrap().accessibility_label = Some("a cat".into());
    for _ in 0..2 {
        b.shared.note_sticker(stickers::from_message(&labelled, 0).unwrap());
    }
    let labelled = StickerInfo { keywords: vec!["a cat".into()], ..used };
    assert_eq!(lock(&b.host.stickers)[1..], [(file.clone(), labelled)]);
    assert!(b.errands.try_recv().is_ok_and(|e| !matches!(e, Errand::Sticker(_))));
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn unstarring_on_the_phone_reaches_the_library() {
    use crate::stickers::{self, tests::metadata};
    use whatsapp_rust::types::events::FavoriteStickerUpdate;
    let b = bench();
    // Never sent, or it would stay among the recents.
    let mut starred = metadata(1);
    starred.last_sticker_sent_ts = None;
    let record = stickers::from_metadata(&starred, true).unwrap();
    let hash = record.hash.clone();
    let id = "01".repeat(32);
    let unstar = |full_sync: bool| {
        let mut action = wa::sync_action_value::StickerAction::default();
        action.is_favorite = Some(false);
        let update = FavoriteStickerUpdate::builder()
            .filehash(hash.clone())
            .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap())
            .action(Box::new(action))
            .from_full_sync(full_sync)
            .build();
        b.shared.on_favorite_sticker(&update);
    };
    // An old removal repeated by a full sync is not about this library.
    unstar(true);
    assert!(lock(&b.host.unstarred).is_empty());

    b.shared.note_sticker(record);
    assert_eq!(b.shared.store.stickers_to_fetch().unwrap(), [hash.clone()]);
    unstar(false);
    assert_eq!(*lock(&b.host.unstarred), [id.clone()]);
    // The queued download has nothing to do any more.
    assert!(b.shared.store.stickers_to_fetch().unwrap().is_empty());

    // A star set here and not sent yet is newer than the phone's removal.
    b.shared.store.star_sticker(&hash, true, true).unwrap();
    unstar(false);
    assert!(b.shared.store.sticker(&hash).unwrap().unwrap().favorite);
    b.shared.store.star_sent(&hash, true).unwrap();
    // Removed while we were offline.
    unstar(true);
    assert_eq!(lock(&b.host.unstarred).len(), 2);
}

#[tokio::test]
async fn packs_are_taken_from_contacts_only() {
    let mut b = bench();
    let mut p = pb::StickerPackMessage::default();
    p.name = Some("Cats".into());
    p.file_sha256 = Some(vec![5; 32].into());
    let mut m = wa::Message::default();
    m.sticker_pack_message = MessageField::some(p);
    let packs = |b: &mut Bench| {
        std::iter::from_fn(|| b.errands.try_recv().ok()).filter(|e| matches!(e, Errand::Pack(_))).count()
    };
    b.receive("P1", ANA, ANA, None, &m);
    assert_eq!(packs(&mut b), 0);
    b.shared.learn_names(ANA, Some("Ana"), None);
    b.receive("P2", ANA, ANA, None, &m);
    b.receive("P3", ANA, ANA, None, &m);
    assert_eq!(packs(&mut b), 1);
}

#[tokio::test]
async fn starring_a_file_from_elsewhere_queues_its_upload() {
    let mut b = bench();
    let file = std::env::temp_dir().join(format!("confluence-sticker-test-star-{}.webp", std::process::id()));
    std::fs::write(&file, b"from another network").unwrap();
    let hash = crate::stickers::file_hash(b"from another network");
    b.shared.star_sticker(&file, false).await.unwrap();
    assert!(b.errands.try_recv().is_err());
    b.shared.star_sticker(&file, true).await.unwrap();
    assert_eq!(b.errands.try_recv().unwrap(), Errand::Star(hash.clone()));
    assert_eq!(b.shared.store.unsent_stars().unwrap(), [hash]);
    // The library has it already.
    assert!(lock(&b.host.stickers).is_empty());
    let _ = std::fs::remove_file(file);
}

// What is kept of messages

/// A context that calls these people.
fn calling(text: &str, people: &[&str]) -> wa::Message {
    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = people.iter().map(|p| p.to_string()).collect();
    let mut m = pb::ExtendedTextMessage::default();
    m.text = Some(text.into());
    m.context_info = MessageField::some(context);
    let mut message = wa::Message::default();
    message.extended_text_message = MessageField::some(m);
    message
}

#[tokio::test]
async fn a_received_text_is_kept_with_its_secret() {
    let b = bench();
    let message = crate::outgoing::with_secret(wa::Message::text("hello"), [7; 32]);
    b.receive("T1", ANA, ANA_LID, Some(ANA), &message);
    let entry = b.shared.store.entry(ANA, "T1").unwrap().unwrap();
    assert_eq!((entry.secret, entry.kind.as_deref()), (Some([7; 32]), Some("text")));
    let kept = b.shared.store.message(ANA, "T1").unwrap().unwrap();
    assert_eq!(kept.text_content(), Some("hello"));
    // It has its own place, and is in the message no more.
    assert!(crate::convert::secret(&kept).is_none());
}

#[tokio::test]
async fn history_secret_comes_from_the_envelope() {
    let b = bench();
    let inside = |fill| crate::outgoing::with_secret(wa::Message::text("a poll"), [fill; 32]);
    let mut outer = stored("H1", false, 1_700_000_100, Some(inside(1)));
    outer.message_secret = Some(vec![9; 32]);
    let mut short = stored("H2", false, 1_700_000_200, Some(inside(2)));
    short.message_secret = Some(vec![9; 5]);
    let plain = stored("H3", false, 1_700_000_300, Some(wa::Message::text("none")));
    b.shared.on_conversation(&conversation(ANA, vec![plain, short, outer]), false);
    let secret = |id: &str| b.shared.store.entry(ANA, id).unwrap().unwrap().secret;
    assert_eq!((secret("H1"), secret("H2"), secret("H3")), (Some([9; 32]), Some([2; 32]), None));
}

#[tokio::test]
async fn a_revoked_message_leaves_nothing_in_the_side_store() {
    let dir = Scratch::new("revoke");
    let b = bench_in(dir.path());
    let mut picture = pb::ImageMessage::default();
    picture.caption = Some("look".into());
    picture.jpeg_thumbnail = Some(vec![1, 2, 3]);
    picture.media_key = Some(vec![3; 32]);
    let mut m = wa::Message::default();
    m.image_message = MessageField::some(picture);
    b.receive("P1", ANA, ANA, None, &crate::outgoing::with_secret(m, [7; 32]));
    b.shared.reaction(ANA, "P1", ANA, "👍", 1);
    let preview = b.shared.preview_file(ANA, "P1");
    assert!(preview.exists());
    assert!(b.shared.store.entry(ANA, "P1").unwrap().unwrap().proto.is_some());

    b.receive("P2", ANA, ANA, None, &protocol(pb::protocol_message::Type::REVOKE, "P1", None));
    assert_eq!(b.message(ANA, "P1").content, Content::Deleted);
    let entry = b.shared.store.entry(ANA, "P1").unwrap().unwrap();
    assert_eq!((entry.proto, entry.secret, entry.gone), (None, None, true));
    assert!(b.shared.store.reactions(ANA, "P1").unwrap().is_empty());
    assert!(b.shared.store.message(ANA, "P1").unwrap().is_none());
    assert!(!preview.exists());

    // A page of the history that still has it does not bring it back.
    let old = stored("P1", false, 1_700_000_000, Some(wa::Message::text("look")));
    b.shared.on_conversation(&conversation(ANA, vec![old]), false);
    assert_eq!(b.message(ANA, "P1").content, Content::Deleted);
    assert!(b.shared.store.entry(ANA, "P1").unwrap().unwrap().proto.is_none());
}

#[tokio::test]
async fn an_edit_takes_the_place_of_what_is_kept() {
    let b = bench();
    b.receive("E1", GROUP, ANA_LID, Some(ANA), &wa::Message::text("helo"));
    let edited = calling("hello @5555", &["5555@lid"]);
    b.receive("E2", GROUP, ANA_LID, Some(ANA), &protocol(pb::protocol_message::Type::MESSAGE_EDIT, "E1", Some(edited)));
    let kept = b.shared.store.message(GROUP, "E1").unwrap().unwrap();
    assert_eq!(kept.text_content(), Some("hello @5555"));
    let m = b.message(GROUP, "E1");
    assert!(m.edited && m.mention);
}

#[tokio::test]
async fn a_message_that_calls_me_says_so() {
    let b = bench();
    // By either of my addresses, and by a device of mine.
    for (id, people, me) in [
        ("C1", &["34999@s.whatsapp.net"][..], true),
        ("C2", &[ANA_LID, "5555@lid"], true),
        ("C3", &["34999:7@s.whatsapp.net"], true),
        ("C4", &[ANA_LID], false),
        ("C5", &[], false),
    ] {
        b.receive(id, GROUP, ANA_LID, Some(ANA), &calling("hey", people));
        assert_eq!(b.message(GROUP, id).mention, me, "{id}");
    }
    // Calling oneself is no news.
    b.receive("C6", GROUP, "34999@s.whatsapp.net", None, &calling("me", &["34999@s.whatsapp.net"]));
    assert!(!b.message(GROUP, "C6").mention);
    // The history tells it too.
    let old = stored("C7", false, 1_700_000_000, Some(calling("then", &["5555@lid"])));
    b.shared.on_conversation(&conversation(GROUP, vec![old]), false);
    assert!(b.message(GROUP, "C7").mention);
}

// What is written in a message, and what it answers

#[tokio::test]
async fn at_all_mentions_me() {
    let b = bench();
    let all = |text: &str| {
        let mut context = wa::ContextInfo::default();
        context.non_jid_mentions = Some(1);
        wa::Message::text_with_context(text, context)
    };
    b.receive("A1", GROUP, ANA_LID, Some(ANA), &all("*hey* @all"));
    let m = b.message(GROUP, "A1");
    assert!(m.mention);
    assert_eq!(m.content, Content::Text { body: "hey @all".into() });
    let found: Vec<_> = m.entities.iter().map(|e| (e.kind.as_str(), e.start, e.len, e.value.as_deref())).collect();
    assert_eq!(found, [("bold", 0, 3, None), ("mention", 4, 4, Some("all"))]);
    // The word alone calls nobody.
    b.receive("A2", GROUP, ANA_LID, Some(ANA), &wa::Message::text("@all"));
    let m = b.message(GROUP, "A2");
    assert!(!m.mention && m.entities.is_empty());
}

#[tokio::test]
async fn who_is_mentioned_is_named() {
    let b = bench();
    let group = "120363000000000005@g.us";
    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec![ANA_LID.into(), "5555@lid".into()];
    let mut named = wa::GroupMention::default();
    (named.group_jid, named.group_subject) = (Some(group.into()), Some("Work".into()));
    context.group_mentions = vec![named];
    let text = format!("@99887766 and @5555, see _@{group}_");
    b.receive("A1", GROUP, ANA_LID, Some(ANA), &wa::Message::text_with_context(text, context));
    let m = b.message(GROUP, "A1");
    let Content::Text { body } = &m.content else { panic!("it is a text") };
    assert_eq!(body, "@~Ana and @You, see @Work");
    let words = |e: &TextEntity| body.chars().skip(e.start as usize).take(e.len as usize).collect::<String>();
    let found: Vec<_> = m.entities.iter().map(|e| (e.kind.as_str(), words(e), e.value.as_deref())).collect();
    let mention = |words: &str, who| ("mention", words.to_string(), Some(who));
    assert_eq!(found[..2], [mention("@~Ana", ANA), mention("@You", "34999@s.whatsapp.net")]);
    assert_eq!(found[2..], [("italic", "@Work".to_string(), None), mention("@Work", group)]);
    // The same goes out again as it came.
    let options = confluence_core::model::SendOptions::default();
    let (text, context) = crate::outgoing::words(&b.shared, GROUP, body, &m.entities, &options).unwrap();
    assert_eq!(text, format!("@34600111222 and @34999, see _@{group}_"));
    assert_eq!(context.unwrap().group_mentions[0].group_jid.as_deref(), Some(group));
}

/// An answer to a message, as it carries that along.
fn answering(id: &str, who: &str, chat: Option<&str>, quoted: Option<wa::Message>) -> wa::Message {
    let mut context = wa::ContextInfo::default();
    (context.stanza_id, context.participant) = (Some(id.into()), Some(who.into()));
    context.remote_jid = chat.map(Into::into);
    context.quoted_message = quoted.map_or_else(MessageField::none, MessageField::some);
    wa::Message::text_with_context("yes", context)
}

#[tokio::test]
async fn quote_of_a_photo() {
    let dir = Scratch::new("quote-photo");
    let b = bench_in(dir.path());
    let mut photo = pb::ImageMessage::default();
    (photo.caption, photo.jpeg_thumbnail) = (Some("*the* sea".into()), Some(vec![1, 2, 3]));
    let mut quoted = wa::Message::default();
    quoted.image_message = MessageField::some(photo);
    b.receive("A1", GROUP, ANA_LID, Some(ANA), &answering("P1", ANA_LID, None, Some(quoted)));
    let m = b.message(GROUP, "A1");
    let reply = m.reply.unwrap();
    assert_eq!((m.reply_to.as_deref(), reply.chat.as_deref()), (Some("P1"), None));
    assert_eq!((reply.sender_name.as_str(), reply.text.as_str(), reply.kind), ("~Ana", "the sea", Some(MediaKind::Image)));
    let picture = reply.thumbnail.unwrap();
    assert_eq!(std::fs::read(&picture).unwrap(), [1, 2, 3]);
    // Of a long text there is only the beginning, and of mine my name.
    let long = answering("P2", "34999@s.whatsapp.net", None, Some(wa::Message::text("é".repeat(500))));
    b.receive("A2", GROUP, ANA_LID, Some(ANA), &long);
    let reply = b.message(GROUP, "A2").reply.unwrap();
    assert_eq!((reply.text.chars().count(), reply.kind, reply.sender_name.as_str()), (200, None, "You"));
    // Nothing of it stays with a deleted answer.
    b.receive("A3", GROUP, ANA_LID, Some(ANA), &protocol(pb::protocol_message::Type::REVOKE, "A1", None));
    let m = b.message(GROUP, "A1");
    assert_eq!((m.content, m.reply), (Content::Deleted, None));
    assert!(!Path::new(&picture).exists());
}

#[tokio::test]
async fn quote_from_another_chat() {
    let b = bench();
    b.receive("G1", GROUP, "34999@s.whatsapp.net", None, &wa::Message::text("who comes?"));
    // An answer in private to something of a group.
    let quoted = || Some(wa::Message::text("who comes?"));
    b.receive("A1", ANA, ANA, None, &answering("G1", "34999@s.whatsapp.net", Some(GROUP), quoted()));
    let m = b.message(ANA, "A1");
    let reply = m.reply.unwrap();
    assert_eq!((m.reply_to.as_deref(), reply.chat.as_deref()), (Some("G1"), Some(GROUP)));
    assert_eq!(reply.text, "who comes?");
    // One to a status says so.
    let status = "status@broadcast";
    b.receive("A2", ANA, ANA, None, &answering("S1", "34999@s.whatsapp.net", Some(status), quoted()));
    let reply = b.message(ANA, "A2").reply.unwrap();
    assert_eq!((reply.text.as_str(), reply.chat.as_deref()), ("Status · who comes?", Some(status)));
    b.receive("A3", ANA, ANA, None, &answering("S2", "34999@s.whatsapp.net", Some(status), None));
    assert_eq!(b.message(ANA, "A3").reply.unwrap().text, "Status");
    // The chat it is in, by its other address, is not another one.
    b.shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    b.receive("A4", ANA, ANA, None, &answering("A1", ANA, Some(ANA_LID), quoted()));
    assert_eq!(b.message(ANA, "A4").reply.unwrap().chat, None);
}

#[tokio::test]
async fn an_empty_quote_is_none() {
    let b = bench();
    for (id, quoted) in [("A1", None), ("A2", Some(wa::Message::default()))] {
        b.receive(id, ANA, ANA, None, &answering("Q1", ANA, None, quoted));
        let m = b.message(ANA, id);
        // What it answers is still known.
        assert_eq!((m.reply_to.as_deref(), m.reply), (Some("Q1"), None), "{id}");
    }
    b.receive("A3", ANA, ANA, None, &wa::Message::text("no"));
    assert_eq!(b.message(ANA, "A3").reply, None);
}

#[tokio::test]
async fn sender_tag_reaches_the_message() {
    let b = bench();
    crate::groups::tests::meet(&b.shared);
    let labelled = |label: &str| {
        let mut said = wa::MemberLabel::default();
        said.label = Some(label.into());
        said
    };
    let mut context = wa::ContextInfo::default();
    context.member_label = MessageField::some(labelled("Treasurer"));
    b.receive("T1", GROUP, ANA_LID, Some(ANA), &wa::Message::text_with_context("hi", context));
    assert_eq!(b.message(GROUP, "T1").sender_tag.as_deref(), Some("Treasurer"));
    let tag = || b.shared.store.member(GROUP, ANA).unwrap().unwrap().tag;
    assert_eq!(tag().as_deref(), Some("Treasurer"));
    // One that does not say it is by the same person.
    b.receive("T2", GROUP, ANA_LID, Some(ANA), &wa::Message::text("hi"));
    assert_eq!(b.message(GROUP, "T2").sender_tag.as_deref(), Some("Treasurer"));
    // It can be changed and taken away without writing anything.
    for (id, label, now) in [("L1", "Driver", Some("Driver")), ("L2", "", None)] {
        let mut change = protocol(pb::protocol_message::Type::GROUP_MEMBER_LABEL_CHANGE, "", None);
        change.protocol_message.as_option_mut().unwrap().member_label = MessageField::some(labelled(label));
        b.receive(id, GROUP, ANA_LID, Some(ANA), &change);
        assert_eq!(tag().as_deref(), now);
        assert!(b.host.get_message("", GROUP, id).is_none());
    }
    b.receive("T3", GROUP, ANA_LID, Some(ANA), &wa::Message::text("hi"));
    assert_eq!(b.message(GROUP, "T3").sender_tag, None);
    // Nobody is anything in a chat of two.
    b.receive("D1", ANA, ANA, None, &wa::Message::text("hi"));
    assert_eq!(b.message(ANA, "D1").sender_tag, None);
}

// The address the settings of a chat go by

fn archived(chat: &str) -> Event {
    let update = whatsapp_rust::types::events::ArchiveUpdate::builder()
        .jid(chat.parse().unwrap())
        .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap())
        .action(Box::new(wa::sync_action_value::ArchiveChatAction::default()))
        .from_full_sync(false);
    Event::ArchiveUpdate(update.build())
}

#[tokio::test]
async fn sync_address_prefers_the_phones_own() {
    let b = bench();
    b.shared.learn_lid(ANA_LID, ANA);
    // Nothing is known: the address it is filed under.
    assert_eq!(b.shared.sync_jid(ANA).await.unwrap().to_string(), ANA);
    // The one its history came with.
    b.shared.on_conversation(&conversation(ANA_LID, vec![stored("H1", false, 1, Some(wa::Message::text("hi")))]), false);
    assert_eq!(b.shared.sync_jid(ANA).await.unwrap().to_string(), ANA_LID);
    // What the phone used for the last change wins.
    b.shared.on_event(&archived(ANA));
    assert_eq!(b.shared.sync_jid(ANA).await.unwrap().to_string(), ANA);
    // A group has one address.
    assert_eq!(b.shared.sync_jid(GROUP).await.unwrap().to_string(), GROUP);
    assert!(b.shared.sync_jid("nobody").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn sync_address_falls_back_to_the_lid_when_migrated() {
    use whatsapp_rust::store::commands::DeviceCommand;
    use whatsapp_rust::test_support::CallFixture;
    let b = bench();
    let fixture = CallFixture::new().await.unwrap();
    let phone = fixture.cache_peer_phone("34600111222").await.to_string();
    b.shared.set_client(Some(fixture.client().clone()));
    assert_eq!(b.shared.sync_jid(&phone).await.unwrap().to_string(), phone);
    fixture.client().persistence_manager().process_command(DeviceCommand::SetLidMigrated(true)).await;
    assert_eq!(b.shared.sync_jid(&phone).await.unwrap().to_string(), fixture.peer().to_string());
    // Somebody whose other address is not known keeps this one.
    let other = "34600999888@s.whatsapp.net";
    assert_eq!(b.shared.sync_jid(other).await.unwrap().to_string(), other);
    fixture.shutdown().await.unwrap();
}

// Stickers

fn wanted(b: &Bench, on: bool) {
    b.host.set(|s| s.stickers.import = on);
}

#[tokio::test]
async fn stickers_stay_out_while_they_are_not_wanted() {
    use crate::stickers::{self, tests::metadata};
    let mut b = bench();
    let dir = Scratch::new("import");
    wanted(&b, false);
    let mut rest = wa::HistorySync::default();
    rest.recent_stickers = vec![metadata(1)];
    rest.favorite_stickers = vec![metadata(2)];
    // One was sent from here: its file is known already.
    let sent = stickers::from_metadata(&metadata(1), false).unwrap();
    let file = dir.path().join("sent.webp");
    std::fs::write(&file, b"x").unwrap();
    let path = Some(file.to_string_lossy().into_owned());
    b.shared.store.note_sticker(&stickers::Record { used_ts: 1, path, ..sent }).unwrap();
    b.shared.on_sticker_lists(&rest);
    b.shared.learn_names(ANA, Some("Ana"), None);
    let mut pack = pb::StickerPackMessage::default();
    pack.file_sha256 = Some(vec![5; 32]);
    let mut m = wa::Message::default();
    m.sticker_pack_message = MessageField::some(pack);
    b.receive("P1", ANA, ANA, None, &m);
    crate::background::resume_stickers(&b.shared);
    let imports = |b: &mut Bench| {
        std::iter::from_fn(|| b.errands.try_recv().ok())
            .filter(|e| matches!(e, Errand::Sticker(_) | Errand::Pack(_) | Errand::ReplayFavorites))
            .count()
    };
    assert_eq!(imports(&mut b), 0);
    assert!(lock(&b.host.stickers).is_empty());

    // Wanted again, nothing of it was lost: both, the pack and what the phone
    // knew before stickers were kept.
    b.shared.store.undo(crate::store::FAVORITES_REPLAYED).unwrap();
    crate::background::resume_stickers(&b.shared);
    assert_eq!(imports(&mut b), 0);
    wanted(&b, true);
    crate::background::resume_stickers(&b.shared);
    assert_eq!(imports(&mut b), 4);
}

#[tokio::test]
async fn what_the_user_stars_leaves_without_the_import() {
    let mut b = bench();
    let dir = Scratch::new("star");
    wanted(&b, false);
    let file = dir.path().join("a.webp");
    std::fs::write(&file, b"mine").unwrap();
    b.shared.star_sticker(&file, true).await.unwrap();
    assert!(matches!(b.errands.try_recv(), Ok(Errand::Star(_))));
}

/// The star of a sticker on the phone, as the account tells it.
fn star(b: &Bench, hash: &str, on: bool, full_sync: bool) {
    let mut action = wa::sync_action_value::StickerAction::default();
    let keys = crate::stickers::from_metadata(&crate::stickers::tests::metadata(1), false).unwrap().proto;
    let keys = whatsapp_rust::waproto::codec::message_decode(&keys).unwrap();
    let s = keys.sticker_message.as_option().unwrap();
    action.is_favorite = Some(on);
    action.direct_path = s.direct_path.clone();
    action.media_key = s.media_key.clone();
    action.file_enc_sha256 = s.file_enc_sha256.clone();
    let update = whatsapp_rust::types::events::FavoriteStickerUpdate::builder()
        .filehash(hash.to_string())
        .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap())
        .action(Box::new(action))
        .from_full_sync(full_sync);
    b.shared.on_favorite_sticker(&update.build());
}

#[tokio::test]
async fn a_copy_is_told_from_a_favourite() {
    let mut b = bench();
    let dir = Scratch::new("copy");
    let file = dir.path().join("a.webp");
    std::fs::write(&file, b"from another network").unwrap();
    let hash = crate::stickers::file_hash(b"from another network");
    let state = |b: &Bench| {
        let s = b.shared.store.sticker(&hash).unwrap().unwrap();
        (s.favorite, s.copy, b.shared.store.sticker_unsent(&hash).unwrap())
    };
    let sent = |b: &mut Bench| {
        let errands = std::iter::from_fn(|| b.errands.try_recv().ok()).filter(|e| *e == Errand::Star(hash.clone())).count();
        let starred = b.shared.store.sticker(&hash).unwrap().unwrap().starred();
        b.shared.store.star_sent(&hash, starred).unwrap();
        errands
    };
    // Never copied: there is nothing to take back.
    b.shared.copy_sticker(&file, false).await.unwrap();
    assert!(b.shared.store.sticker(&hash).unwrap().is_none());

    b.shared.copy_sticker(&file, true).await.unwrap();
    assert_eq!((state(&b), sent(&mut b)), ((false, true, true), 1));
    // Its star comes back with a full sync, and is no favourite for that.
    star(&b, &hash, true, true);
    assert_eq!(state(&b), (false, true, false));
    assert!(lock(&b.host.stickers).is_empty() && b.shared.store.stickers_to_fetch().unwrap().is_empty());

    // The user likes it as well, and later no more: the copy stays all along.
    b.shared.star_sticker(&file, true).await.unwrap();
    assert_eq!((state(&b).0, sent(&mut b)), (true, 1));
    b.shared.star_sticker(&file, false).await.unwrap();
    assert_eq!(state(&b), (false, true, false));
    assert!(b.shared.store.sticker(&hash).unwrap().unwrap().starred());
    let _ = sent(&mut b);

    // Taken back, the phone loses it; a favourite it would keep.
    b.shared.copy_sticker(&file, false).await.unwrap();
    assert_eq!((state(&b), sent(&mut b)), ((false, false, true), 1));
    b.shared.star_sticker(&file, true).await.unwrap();
    b.shared.copy_sticker(&file, true).await.unwrap();
    let _ = sent(&mut b);
    b.shared.copy_sticker(&file, false).await.unwrap();
    assert_eq!((state(&b), sent(&mut b)), ((true, false, false), 0));
}

#[tokio::test]
async fn a_copy_taken_away_on_the_phone_is_no_change_of_heart() {
    let b = bench();
    let dir = Scratch::new("copy-gone");
    let file = dir.path().join("a.webp");
    std::fs::write(&file, b"copied").unwrap();
    let hash = crate::stickers::file_hash(b"copied");
    b.shared.copy_sticker(&file, true).await.unwrap();
    b.shared.store.star_sent(&hash, true).unwrap();
    star(&b, &hash, false, false);
    assert!(!b.shared.store.sticker(&hash).unwrap().unwrap().copy);
    assert!(lock(&b.host.unstarred).is_empty());
    // As a favourite it is.
    b.shared.star_sticker(&file, true).await.unwrap();
    b.shared.store.star_sent(&hash, true).unwrap();
    star(&b, &hash, false, false);
    assert_eq!(lock(&b.host.unstarred).len(), 1);
}

#[tokio::test]
async fn a_favourite_of_the_phone_outlives_the_copies() {
    let mut b = bench();
    let dir = Scratch::new("copy-mine");
    let file = dir.path().join("a.webp");
    std::fs::write(&file, b"copied").unwrap();
    let hash = crate::stickers::file_hash(b"copied");
    let state = |b: &Bench| {
        let s = b.shared.store.sticker(&hash).unwrap().unwrap();
        (s.favorite, s.copy, b.shared.store.sticker_unsent(&hash).unwrap())
    };
    b.shared.copy_sticker(&file, true).await.unwrap();
    b.shared.store.star_sent(&hash, true).unwrap();
    // The phone takes the star of the copy off, and later the user puts one there.
    star(&b, &hash, false, false);
    star(&b, &hash, true, false);
    assert_eq!(state(&b), (true, false, false));
    let _ = std::iter::from_fn(|| b.errands.try_recv().ok()).count();
    // Whoever still counts it among the copies takes nothing of the user's away.
    b.shared.copy_sticker(&file, false).await.unwrap();
    assert_eq!(state(&b), (true, false, false));
    assert!(b.errands.try_recv().is_err());
}
