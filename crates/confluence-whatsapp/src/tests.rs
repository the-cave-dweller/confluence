//! Drives the event side against an in-memory daemon.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use confluence_core::backend::Host;
use confluence_core::model::*;
use tokio::sync::mpsc;
use whatsapp_rust::prelude::{MessageInfo, *};
use whatsapp_rust::types::message::{EditAttribute, MessageSource};
use whatsapp_rust::waproto::whatsapp::message as pb;
use whatsapp_rust::waproto::whatsapp::web_message_info::StubType;

use crate::background::Errand;
use crate::calls::Calls;
use crate::convert::Action;
use crate::login::LoginEvent;
use crate::shared::{Shared, lock};
use crate::store::SideStore;

#[derive(Default)]
pub struct Daemon {
    dir: PathBuf,
    chats: Mutex<BTreeMap<String, Chat>>,
    pub messages: Mutex<HashMap<(String, String), Message>>,
    notified: Mutex<Vec<String>>,
    states: Mutex<Vec<AccountState>>,
    stickers: Mutex<Vec<(PathBuf, StickerInfo)>>,
    unstarred: Mutex<Vec<String>>,
    /// Everything that was told about calls, in order.
    pub calls: Mutex<Vec<CallInfo>>,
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
        lock(&self.chats).remove(chat);
        lock(&self.messages).retain(|(c, _), _| c != chat);
    }
    fn upsert_message(&self, m: Message, notify: bool) {
        if notify {
            lock(&self.notified).push(m.id.clone());
        }
        lock(&self.messages).insert((m.chat.clone(), m.id.clone()), m);
    }
    fn upsert_messages(&self, messages: Vec<Message>) {
        for m in messages {
            self.upsert_message(m, false);
        }
    }
    fn get_message(&self, _: &str, chat: &str, id: &str) -> Option<Message> {
        lock(&self.messages).get(&(chat.into(), id.into())).cloned()
    }
    fn remove_message(&self, _: &str, chat: &str, id: &str) {
        lock(&self.messages).remove(&(chat.into(), id.into()));
    }
    fn typing(&self, _: &str, _: &str, _: Vec<String>) {}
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
    fn load_secret(&self, _: &str, _: &str) -> Option<String> {
        None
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
    errands: mpsc::UnboundedReceiver<Errand>,
}

const ANA: &str = "34600111222@s.whatsapp.net";
const ANA_LID: &str = "99887766@lid";
const GROUP: &str = "120363000000000001@g.us";

fn bench() -> Bench {
    bench_in(PathBuf::new())
}

/// A bench whose files go to `dir`.
fn bench_in(dir: PathBuf) -> Bench {
    bench_with(dir, Calls::new())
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
fn envelope(id: &str, chat: &str, sender: &str, alt: Option<&str>) -> MessageInfo {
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

impl Bench {
    fn receive(&self, id: &str, chat: &str, sender: &str, alt: Option<&str>, message: &wa::Message) {
        self.shared.on_message(message, &envelope(id, chat, sender, alt), None);
    }

    fn message(&self, chat: &str, id: &str) -> Message {
        self.host.get_message("", chat, id).expect("message is stored")
    }

    fn chat(&self, id: &str) -> Chat {
        self.host.get_chat("", id).expect("chat is stored")
    }
}

fn protocol(kind: pb::protocol_message::Type, target: &str, edited: Option<wa::Message>) -> wa::Message {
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
    assert_eq!((chat.unread, chat.name.as_str()), (1, "Ana"));
    let m = b.message(ANA, "A1");
    assert_eq!((m.ts, m.outgoing, m.sender_name.as_str()), (1_700_000_000_000, false, "Ana"));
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

fn stored(id: &str, from_me: bool, ts: u64, message: Option<wa::Message>) -> wa::WebMessageInfo {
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

fn conversation(id: &str, messages: Vec<wa::WebMessageInfo>) -> wa::Conversation {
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
