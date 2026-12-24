//! Drives the receiving side against an in-memory daemon. Nothing here
//! touches the network.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use grammers_tl_types as tl;
use confluence_convert::Animated;
use confluence_core::backend::{Host, SendFailed};
use confluence_core::model::*;
use tl::{Deserializable, Identifiable, Serializable};
use tokio::sync::mpsc;

use crate::background::Errand;
use crate::dialogs::{self, testing::show_dialog};
use crate::ids::MessageRef;
use crate::info::Full;
use crate::link::tests::silent_link;
use crate::peers::{Peer, channel};
use crate::shared::{Shared, lock, now_ms};
use crate::stickers::{self, Missing};
use crate::store::{Origin, OwnSet, PackKind, SideStore, seen};
use crate::{focus, info, origin, peers, updates};

mod acting;
pub mod messages;
mod packs;
mod watching;

/// A directory that goes away with the test. Not in /tmp, which is memory.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn scratch(name: &str) -> Scratch {
    let dir = PathBuf::from(format!("/var/tmp/confluence-telegram-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

// Telegram's types, whose dozens of optional fields are absent when their
// encoded flags are zero.

pub fn user(id: i64, name: &str) -> tl::types::User {
    let mut u = tl::types::User::from_bytes(&[&[0; 8][..], &id.to_le_bytes()].concat()).unwrap();
    u.first_name = Some(name.into());
    u.access_hash = Some(id * 10);
    u
}

pub fn supergroup(id: i64, title: &str) -> tl::types::Channel {
    let photo = 0x37c1011cu32.to_le_bytes();
    let bytes = [&[0; 8][..], &id.to_le_bytes(), &[0; 4], &photo, &[0; 4]].concat();
    let mut c = tl::types::Channel::from_bytes(&bytes).unwrap();
    c.title = title.into();
    c.megagroup = true;
    c.access_hash = Some(id * 10);
    c
}

pub use crate::peers::{admin_rights, banned_rights};

pub fn group(id: i64, title: &str) -> tl::types::Chat {
    let photo = 0x37c1011cu32.to_le_bytes();
    let bytes = [&[0; 4][..], &id.to_le_bytes(), &[0; 4], &photo, &[0; 12]].concat();
    let mut c = tl::types::Chat::from_bytes(&bytes).unwrap();
    c.title = title.into();
    c
}

// What a full object has between its number and its end.
const NO_PHOTO: [u8; 12] = [0x2d, 0xb2, 0x31, 0x23, 0, 0, 0, 0, 0, 0, 0, 0];
const NOTIFY: [u8; 8] = [0x0c, 0x2c, 0x62, 0x99, 0, 0, 0, 0];
const NO_LIST: [u8; 8] = [0x15, 0xc4, 0xb5, 0x1c, 0, 0, 0, 0];

pub fn user_full(id: i64) -> tl::types::UserFull {
    let settings = [0xf7, 0x41, 0x77, 0xf4, 0, 0, 0, 0];
    let bytes = [&[0; 8][..], &id.to_le_bytes(), &settings, &NOTIFY, &[0; 4]].concat();
    tl::types::UserFull::from_bytes(&bytes).unwrap()
}

/// A basic group with these people in it.
pub fn chat_full(id: i64, members: &[i64]) -> tl::types::ChatFull {
    let member = |user_id: &i64| {
        tl::types::ChatParticipant { user_id: *user_id, inviter_id: 0, date: 0, rank: None }.into()
    };
    let participants = tl::types::ChatParticipants {
        chat_id: id,
        participants: members.iter().map(member).collect(),
        version: 1,
    };
    let participants = tl::enums::ChatParticipants::Participants(participants).to_bytes();
    let bytes = [&[0; 4][..], &id.to_le_bytes(), &[0; 4], &participants, &NOTIFY].concat();
    tl::types::ChatFull::from_bytes(&bytes).unwrap()
}

pub fn channel_full(id: i64) -> tl::types::ChannelFull {
    let bytes = [&[0; 8][..], &id.to_le_bytes(), &[0; 16], &NO_PHOTO, &NOTIFY, &NO_LIST, &[0; 4]].concat();
    tl::types::ChannelFull::from_bytes(&bytes).unwrap()
}

/// A line of a chat about itself.
pub fn service(id: i32, peer_id: tl::enums::Peer, action: tl::enums::MessageAction) -> tl::enums::Message {
    let peer = tl::types::PeerUser::CONSTRUCTOR_ID.to_le_bytes();
    let done = tl::enums::MessageAction::HistoryClear.to_bytes();
    let bytes = [&[0; 4][..], &id.to_le_bytes(), &peer, &[0; 8], &[0; 4], &done].concat();
    let mut m = tl::types::MessageService::from_bytes(&bytes).unwrap();
    (m.peer_id, m.action, m.date) = (peer_id, action, 1_700_000_000 + id);
    m.into()
}

/// A message in the chat with this user, from them.
pub fn text(id: i32, chat: i64, body: &str) -> tl::types::Message {
    let peer = tl::types::PeerUser::CONSTRUCTOR_ID.to_le_bytes();
    let bytes = [&[0; 8][..], &id.to_le_bytes(), &peer, &chat.to_le_bytes(), &[0; 8]].concat();
    let mut m = tl::types::Message::from_bytes(&bytes).unwrap();
    m.date = 1_700_000_000 + id;
    m.message = body.into();
    m
}

pub fn reply(id: i32) -> tl::types::MessageReplyHeader {
    let mut h = tl::types::MessageReplyHeader::from_bytes(&[0; 4]).unwrap();
    h.reply_to_msg_id = Some(id);
    h
}

pub fn reaction_count(emoji: &str, count: i32, mine: bool) -> tl::enums::ReactionCount {
    let reaction = tl::types::ReactionEmoji { emoticon: emoji.into() }.into();
    tl::types::ReactionCount { chosen_order: mine.then_some(0), reaction, count }.into()
}

pub fn reaction_list(min: bool, results: Vec<tl::enums::ReactionCount>) -> tl::enums::MessageReactions {
    tl::types::MessageReactions {
        min,
        can_see_list: false,
        reactions_as_tags: false,
        results,
        recent_reactions: None,
        top_reactors: None,
    }
    .into()
}

pub fn doc(id: i64, mime: &str, attributes: Vec<tl::enums::DocumentAttribute>) -> tl::types::Document {
    tl::types::Document {
        id,
        access_hash: id * 10,
        file_reference: vec![1],
        date: 0,
        mime_type: mime.into(),
        size: 1000,
        thumbs: None,
        video_thumbs: None,
        dc_id: 2,
        attributes,
    }
}

pub fn sticker_doc(id: i64, mime: &str) -> tl::types::Document {
    let sticker = tl::types::DocumentAttributeSticker {
        mask: false,
        alt: "😺".into(),
        stickerset: tl::types::InputStickerSetId { id: 77, access_hash: 78 }.into(),
        mask_coords: None,
    };
    let name = tl::types::DocumentAttributeFilename { file_name: "sticker.webp".into() };
    doc(id, mime, vec![tl::types::DocumentAttributeImageSize { w: 512, h: 512 }.into(), sticker.into(), name.into()])
}

/// A sticker set, made by this account or by somebody else.
pub fn sticker_set(id: i64, title: &str, creator: bool) -> tl::enums::StickerSet {
    let mut s = tl::types::StickerSet::from_bytes(&[0; 36]).unwrap();
    (s.id, s.access_hash, s.title, s.creator, s.hash) = (id, id + 1, title.into(), creator, 1);
    s.into()
}

pub fn document_media(d: tl::types::Document) -> tl::enums::MessageMedia {
    let mut m = tl::types::MessageMediaDocument::from_bytes(&[0; 4]).unwrap();
    m.document = Some(d.into());
    m.into()
}

pub fn photo_media(id: i64, sizes: Vec<tl::enums::PhotoSize>) -> tl::enums::MessageMedia {
    let photo = tl::types::Photo {
        has_stickers: false,
        id,
        access_hash: 1,
        file_reference: vec![1],
        date: 0,
        sizes,
        video_sizes: None,
        dc_id: 2,
    };
    let mut m = tl::types::MessageMediaPhoto::from_bytes(&[0; 4]).unwrap();
    m.photo = Some(photo.into());
    m.into()
}

pub fn webp(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(width, height).write_to(&mut out, image::ImageFormat::WebP).unwrap();
    out.into_inner()
}

// The daemon

/// Chat, message, bytes so far and all of them.
type Transfer = (String, String, u64, Option<u64>);
/// Chat, the daemon's name for a message and the server's, unless it failed.
type Outcome = (String, String, Option<String>);
/// A chat, and the names of those who do something there with what it is.
type Doings = (String, Vec<(String, String)>);

#[derive(Default)]
pub struct Daemon {
    dir: PathBuf,
    chats: Mutex<BTreeMap<String, Chat>>,
    messages: Mutex<HashMap<(String, String), Message>>,
    notified: Mutex<Vec<String>>,
    /// The numbers of each page of history, in the order they were given.
    pages: Mutex<Vec<Vec<String>>>,
    states: Mutex<Vec<AccountState>>,
    typing: Mutex<Vec<Vec<String>>>,
    recording: Mutex<Vec<Vec<String>>>,
    transfers: Mutex<Vec<Transfer>>,
    stickers: Mutex<Vec<(PathBuf, StickerInfo)>>,
    unstarred: Mutex<Vec<String>>,
    packs: Mutex<Vec<StickerPack>>,
    /// What the library was told about packs and stickers, in words.
    library: Mutex<Vec<String>>,
    settings: Mutex<Settings>,
    waits: Mutex<Vec<Option<Timestamp>>>,
    outcomes: Mutex<Vec<Outcome>>,
    /// Whether it can make one chat of two.
    keeps_identity: AtomicBool,
    /// Whether it fetches files that nobody asked for.
    by_itself: AtomicBool,
    /// Old name, new name and what goes in front of the messages.
    renames: Mutex<Vec<(String, String, Option<String>)>>,
    headers: Mutex<Vec<Header>>,
    busy: Mutex<Vec<Doings>>,
    /// Chats whose information page changed.
    pages_changed: Mutex<Vec<String>>,
    /// How often a chat was told.
    upserts: AtomicUsize,
    folders: Mutex<Vec<Vec<Folder>>>,
}

impl Daemon {
    pub fn at(dir: &Scratch) -> Arc<Self> {
        Arc::new(Daemon { dir: dir.path().into(), ..Daemon::default() })
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        lock(&self.transfers).clone()
    }

    /// Until when nothing was to be sent, as it was told since the last look.
    pub fn waits(&self) -> Vec<Option<Timestamp>> {
        std::mem::take(&mut lock(&self.waits))
    }

    /// What became of messages, as it was told since the last look.
    pub fn outcomes(&self) -> Vec<Outcome> {
        std::mem::take(&mut lock(&self.outcomes))
    }

    /// The header lines told since the last look.
    pub fn headers(&self) -> Vec<Header> {
        std::mem::take(&mut lock(&self.headers))
    }

    /// Each list of folders told since the last look.
    pub fn folders_told(&self) -> Vec<Vec<Folder>> {
        std::mem::take(&mut lock(&self.folders))
    }

    /// The chats whose page was told to have changed since the last look.
    pub fn pages_told(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.pages_changed))
    }

    pub fn import_stickers(&self, import: bool) -> Settings {
        let mut settings = lock(&self.settings);
        settings.stickers.import = import;
        settings.clone()
    }
}

impl Host for Daemon {
    fn account_state(&self, _: &str, state: AccountState) {
        lock(&self.states).push(state);
    }
    fn account_profile(&self, _: &str, _: &str, _: Option<&str>) {}
    fn account_needs_verification(&self, _: &str, _: bool) {}
    fn upsert_chat(&self, chat: Chat) {
        self.upserts.fetch_add(1, Ordering::Relaxed);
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
        lock(&self.pages).push(messages.iter().map(|m| m.id.clone()).collect());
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
    fn typing(&self, _: &str, _: &str, users: Vec<String>) {
        lock(&self.typing).push(users);
    }
    fn recording(&self, _: &str, _: &str, users: Vec<String>) {
        lock(&self.recording).push(users);
    }
    fn transfer_progress(&self, _: &str, chat: &str, message: &str, done: u64, total: Option<u64>) {
        lock(&self.transfers).push((chat.into(), message.into(), done, total));
    }
    fn call(&self, _: CallInfo) {}
    fn login_step(&self, _: u64, _: LoginStep) {}
    fn add_sticker(&self, _: &Path, _: bool, _: Timestamp) {
        panic!("stickers are reported with their origin");
    }
    fn sync_sticker(&self, _: &str, file: &Path, info: StickerInfo) {
        let name = file.file_stem().unwrap().to_string_lossy();
        lock(&self.library).push(format!("{name} in {}", info.pack_id.as_deref().unwrap_or("none")));
        lock(&self.stickers).push((file.into(), info));
    }
    fn sync_pack(&self, _: &str, pack: StickerPack) {
        lock(&self.library).push(format!("pack {}", pack.id));
        lock(&self.packs).push(pack);
    }
    fn drop_pack(&self, _: &str, pack: &str) {
        lock(&self.library).push(format!("no pack {pack}"));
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
    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    fn send_wait(&self, _: &str, until: Option<Timestamp>) {
        lock(&self.waits).push(until);
    }
    fn send_outcome(&self, _: &str, chat: &str, local_id: &str, id: Option<&str>, _: Option<SendFailed>) {
        lock(&self.outcomes).push((chat.into(), local_id.into(), id.map(str::to_string)));
    }
    fn transfer_is_manual(&self, _: &str, _: &str, _: &str) -> bool {
        !self.by_itself.load(Ordering::Relaxed)
    }
    fn keeps_identity(&self) -> bool {
        self.keeps_identity.load(Ordering::Relaxed)
    }
    /// What the daemon does, as far as it concerns this side.
    fn rename_chat(&self, _: &str, old: &str, new: &str, prefix: Option<&str>) {
        lock(&self.renames).push((old.into(), new.into(), prefix.map(str::to_string)));
        let mut messages = lock(&self.messages);
        let moved: Vec<_> = messages.extract_if(|(chat, _), _| chat == old).map(|(_, m)| m).collect();
        let name = |id: String| format!("{}{id}", prefix.unwrap_or_default());
        for m in moved {
            let (id, reply_to) = (name(m.id.clone()), m.reply_to.clone().map(name));
            let m = Message { chat: new.into(), id: id.clone(), reply_to, frozen: prefix.is_some(), ..m };
            messages.insert((new.into(), id), m);
        }
        let mut chats = lock(&self.chats);
        let gone = chats.remove(old).unwrap();
        let chat = chats.get_mut(new).unwrap();
        chat.unread += gone.unread;
        chat.archived |= gone.archived;
    }
    fn header(&self, header: Header) {
        lock(&self.headers).push(header);
    }
    fn activity(&self, _: &str, chat: &str, users: Vec<Activity>) {
        let users = users.into_iter().map(|a| (a.name, a.kind)).collect();
        lock(&self.busy).push((chat.into(), users));
    }
    fn folders(&self, _: &str, folders: Vec<Folder>) {
        lock(&self.folders).push(folders);
    }
    fn chat_info_changed(&self, _: &str, chat: &str) {
        lock(&self.pages_changed).push(chat.into());
    }
    fn save_secret(&self, _: &str, _: &str, _: &str) {}
    fn load_secret(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

pub struct Bench {
    pub host: Arc<Daemon>,
    pub shared: Arc<Shared>,
    pub errands: mpsc::UnboundedReceiver<Errand>,
    stickers: mpsc::UnboundedReceiver<stickers::Errand>,
    _dir: Scratch,
}

pub const ME: i64 = 1;
pub const ANA: i64 = 5;

pub fn bench(name: &str) -> Bench {
    let dir = scratch(name);
    let host = Daemon::at(&dir);
    let (errands, todo) = mpsc::unbounded_channel();
    let (sticker_errands, stickers) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared::new(host.clone(), "tg-1", SideStore::in_memory(), errands, sticker_errands));
    let mut me = user(ME, "Me");
    me.is_self = true;
    shared.signed_in_as(&me.into()).unwrap();
    shared.learn(&[user(ANA, "Ana").into()], &[supergroup(9, "Trip").into()]);
    Bench { host, shared, errands: todo, stickers, _dir: dir }
}

impl Bench {
    fn live(&self, m: tl::types::Message) {
        let u = tl::types::UpdateNewMessage { message: m.into(), pts: 0, pts_count: 0 };
        self.update(u);
    }
    fn update(&self, u: impl Into<tl::enums::Update>) {
        updates::handle(&self.shared, &u.into());
    }
    fn message(&self, chat: i64, id: i32) -> Option<Message> {
        self.host.get_message("", &chat.to_string(), &id.to_string())
    }
    fn chat(&self, chat: i64) -> Option<Chat> {
        self.host.get_chat("", &chat.to_string())
    }
    pub fn notified(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.host.notified))
    }
}

pub fn dialog(chat: i64, top: i32, read: i32, unread: i32) -> tl::types::Dialog {
    tl::types::Dialog {
        pinned: false,
        unread_mark: false,
        view_forum_as_messages: false,
        peer: tl::types::PeerUser { user_id: chat }.into(),
        top_message: top,
        read_inbox_max_id: read,
        read_outbox_max_id: 0,
        unread_count: unread,
        unread_mentions_count: 0,
        unread_reactions_count: 0,
        unread_poll_votes_count: 0,
        notify_settings: tl::types::PeerNotifySettings::from_bytes(&[0; 4]).unwrap().into(),
        pts: None,
        draft: None,
        folder_id: None,
        ttl_period: None,
    }
}

pub fn draft(text: &str, date: i32) -> tl::enums::DraftMessage {
    tl::types::DraftMessage {
        no_webpage: false,
        invert_media: false,
        reply_to: None,
        message: text.into(),
        entities: None,
        media: None,
        date,
        effect: None,
        suggested_post: None,
        rich_message: None,
    }
    .into()
}

/// Builds the real backend on an empty store. It must notice that nobody is
/// signed in and stay off the network.
#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_session_asks_for_a_login() {
    let dir = scratch("session");
    let host = Daemon::at(&dir);
    let backend = crate::restore(host.clone(), "tg-1").await.unwrap();
    backend.connect().await.unwrap();
    assert_eq!(*lock(&host.states), [AccountState::Connecting, AccountState::NeedsLogin]);
    // Waits for a connection instead of failing for good.
    let e = backend.send_text("5", "hi", None).await.unwrap_err();
    assert_eq!(e.downcast_ref::<SendFailed>().unwrap().code, fail::OFFLINE);
    backend.disconnect().await;
    assert_eq!(lock(&host.states).last(), Some(&AccountState::Offline));
}

#[tokio::test]
async fn live_messages_count_and_notify_once() {
    let b = bench("live");
    b.live(text(10, ANA, "hi"));
    b.live(text(10, ANA, "hi"));
    let m = b.message(ANA, 10).unwrap();
    assert_eq!((m.sender_name.as_str(), m.outgoing, m.ts), ("Ana", false, 1_700_000_010_000));
    let chat = b.chat(ANA).unwrap();
    assert_eq!((chat.name.as_str(), chat.unread, chat.kind), ("Ana", 1, ChatKind::Direct));
    assert_eq!(b.notified(), ["10"]);

    let mut own = text(11, ANA, "from the phone");
    own.out = true;
    b.live(own);
    let m = b.message(ANA, 11).unwrap();
    assert_eq!((m.sender.as_str(), m.sender_name.as_str(), m.status), ("1", "Me", Delivery::Sent));
    assert_eq!(b.chat(ANA).unwrap().unread, 1);
    assert!(b.notified().is_empty());
}

#[tokio::test]
async fn groups_name_the_sender_and_notes_to_self_are_read() {
    let b = bench("groups");
    let mut m = text(3, 0, "hello");
    m.peer_id = tl::types::PeerChannel { channel_id: 9 }.into();
    m.from_id = Some(tl::types::PeerUser { user_id: ANA }.into());
    m.reply_to = Some(reply(2).into());
    b.update(tl::types::UpdateNewChannelMessage { message: m.into(), pts: 0, pts_count: 0 });
    let shown = b.message(channel(9), 3).unwrap();
    assert_eq!((shown.sender_name.as_str(), shown.reply_to.as_deref()), ("Ana", Some("2")));
    let chat = b.chat(channel(9)).unwrap();
    assert_eq!((chat.name.as_str(), chat.kind), ("Trip", ChatKind::Group));

    b.live(text(4, ME, "note"));
    let note = b.message(ME, 4).unwrap();
    assert_eq!((note.outgoing, note.status), (true, Delivery::Read));
    assert_eq!(b.chat(ME).unwrap().name, "Saved Messages");
}

#[tokio::test]
async fn edits_reactions_and_deletions_change_the_message() {
    let b = bench("edits");
    b.live(text(10, ANA, "helo"));
    let mut m = text(10, ANA, "hello");
    m.edit_date = Some(1_700_000_100);
    b.update(tl::types::UpdateEditMessage { message: m.into(), pts: 0, pts_count: 0 });
    let shown = b.message(ANA, 10).unwrap();
    assert_eq!((shown.content, shown.edited), (Content::Text { body: "hello".into() }, true));
    assert_eq!(b.notified(), ["10"]);
    // Older than what is here: showing it would leave a hole before it.
    b.update(tl::types::UpdateEditMessage { message: text(2, ANA, "old").into(), pts: 0, pts_count: 0 });
    assert_eq!(b.message(ANA, 2), None);

    b.update(tl::types::UpdateMessageReactions {
        peer: tl::types::PeerUser { user_id: ANA }.into(),
        msg_id: 10,
        top_msg_id: None,
        saved_peer_id: None,
        reactions: reaction_list(false, vec![reaction_count("👍", 1, true)]),
    });
    let mine = Reaction { emoji: "👍".into(), count: 1, mine: true, ..Default::default() };
    assert_eq!(b.message(ANA, 10).unwrap().reactions, [mine]);

    b.update(tl::types::UpdateDeleteMessages { messages: vec![10, 99], pts: 0, pts_count: 0 });
    assert_eq!((b.message(ANA, 10), b.chat(ANA).unwrap().unread), (None, 0));
}

#[tokio::test]
async fn a_found_message_does_not_hide_what_is_missing() {
    let b = bench("found");
    b.live(text(30, ANA, "new"));
    updates::keep_found(&b.shared, &[text(12, ANA, "old").into()], false);
    // Shown and brought up to date like any other, it leaves the hole behind it
    // open.
    let edit = tl::types::Message { edit_date: Some(1_700_000_100), ..text(12, ANA, "older") };
    b.update(tl::types::UpdateEditMessage { message: edit.into(), pts: 0, pts_count: 0 });
    assert_eq!(b.message(ANA, 12).unwrap().content, Content::Text { body: "older".into() });
    assert_eq!(b.shared.store.oldest(ANA).unwrap(), Some(30));
    assert_eq!(b.chat(ANA).unwrap().unread, 1);
    updates::keep_history(&b.shared, &[text(29, ANA, "b").into(), text(12, ANA, "older").into()]);
    assert_eq!(b.shared.store.oldest(ANA).unwrap(), Some(12));
}

#[tokio::test]
async fn all_that_somebody_wrote_goes_at_once() {
    let b = bench("deleted-from");
    b.shared.learn(&[user(6, "Bob").into()], &[]);
    let from = |id, user_id| tl::types::Message { from_id: Some(peer_user(user_id)), ..in_channel(id, 9, "x") };
    for (id, who) in [(10, ANA), (11, 6), (12, ANA)] {
        b.in_channel(from(id, who));
    }
    updates::deleted_from(&b.shared, channel(9), ANA);
    assert_eq!(b.shown(channel(9)), ["11"]);
    assert_eq!(b.chat(channel(9)).unwrap().unread, 1);
}

#[tokio::test]
async fn a_new_name_of_somebody_comes_with_its_parts() {
    let b = bench("new-name");
    let one = |username: &str, active| {
        let username = username.to_string();
        tl::types::Username { username, active, editable: active, deletable: false, expired: false }.into()
    };
    b.update(tl::types::UpdateUserName {
        user_id: ANA,
        first_name: "Ana".into(),
        last_name: "Ruiz".into(),
        usernames: vec![one("ana_r", true), one("ana", false)],
    });
    let ana = b.shared.peer(ANA).unwrap();
    assert_eq!((ana.name.as_str(), ana.first.as_deref(), ana.last.as_deref()), ("Ana Ruiz", Some("Ana"), Some("Ruiz")));
    assert_eq!((ana.username.as_deref(), ana.names.len()), (Some("ana_r"), 2));
    // Who asks to join shows on the page.
    b.shared.update_chat(channel(9), |_| {});
    let peer = tl::types::PeerChannel { channel_id: 9 }.into();
    b.update(tl::types::UpdatePendingJoinRequests { peer, requests_pending: 2, recent_requesters: Vec::new() });
    assert_eq!(b.host.pages_told(), [channel(9).to_string()]);
}

// What was sent from here

/// A message of the own account to Ana.
fn own(id: i32, body: &str) -> tl::types::Message {
    let mut m = text(id, ANA, body);
    m.out = true;
    m
}

/// Lets a text leave whose answer gets lost, and gives the number it has.
fn lost(b: &Bench, local_id: &str, at: Option<Timestamp>) -> i64 {
    let token = b.shared.store.token(local_id, 0, "5", at, 1_700_000_000_000).unwrap();
    b.shared.store.mark_left(local_id).unwrap();
    token.random_id
}

fn outcome(local_id: &str, id: &str) -> Outcome {
    ("5".into(), local_id.into(), Some(id.into()))
}

#[tokio::test]
async fn an_update_with_the_token_settles_it() {
    let b = bench("late-number");
    let settled = |local_id: &str| b.shared.store.known_token(local_id).unwrap().unwrap().sent_id;
    // The number comes first and the message after it,
    let random_id = lost(&b, "local-1", None);
    b.update(tl::types::UpdateMessageId { id: 10, random_id });
    assert_eq!(settled("local-1").as_deref(), Some("10"));
    assert!(b.host.outcomes().is_empty());
    b.live(own(10, "hi"));
    assert_eq!(b.message(ANA, 10).unwrap().replaces.as_deref(), Some("local-1"));
    assert_eq!(b.host.outcomes(), [outcome("local-1", "10")]);
    // the other way round,
    let random_id = lost(&b, "local-2", None);
    b.live(own(11, "hi"));
    assert_eq!(b.message(ANA, 11).unwrap().replaces, None);
    b.update(tl::types::UpdateMessageId { id: 11, random_id });
    assert_eq!(b.message(ANA, 11).unwrap().replaces.as_deref(), Some("local-2"));
    assert_eq!(b.host.outcomes(), [outcome("local-2", "11")]);
    // or with a page of history.
    let random_id = lost(&b, "local-3", None);
    b.update(tl::types::UpdateMessageId { id: 12, random_id });
    updates::keep_history(&b.shared, &[own(12, "hi").into()]);
    assert_eq!(b.message(ANA, 12).unwrap().replaces.as_deref(), Some("local-3"));
    assert_eq!(b.host.outcomes(), [outcome("local-3", "12")]);
    // Told once, however often the message comes.
    b.live(own(12, "hi"));
    b.update(tl::types::UpdateMessageId { id: 12, random_id });
    assert!(b.host.outcomes().is_empty());

    // Whoever still waits for the answer tells it.
    let random_id = lost(&b, "local-4", None);
    let waiting = b.shared.sending("local-4");
    b.update(tl::types::UpdateMessageId { id: 13, random_id });
    b.live(own(13, "hi"));
    drop(waiting);
    assert!(b.host.outcomes().is_empty() && !b.shared.is_sending("local-4"));
    assert_eq!(settled("local-4").as_deref(), Some("13"));
}

#[tokio::test]
async fn a_scheduled_number_gets_its_letter() {
    let b = bench("late-scheduled");
    let random_id = lost(&b, "local-1", Some(1_800_000_000_000));
    b.live(own(10, "another"));
    b.update(tl::types::UpdateMessageId { id: 10, random_id });
    assert_eq!(b.host.outcomes(), [outcome("local-1", "s10")]);
    // It is not the message of the chat that has the same number.
    assert_eq!(b.message(ANA, 10).unwrap().replaces, None);
    assert_eq!(b.shared.store.token_of(ANA, "s10").unwrap().unwrap().local_id, "local-1");
}

#[tokio::test]
async fn an_equal_text_from_the_phone_settles_nothing() {
    let b = bench("late-equal");
    lost(&b, "local-1", None);
    b.live(own(10, "hi"));
    updates::keep_history(&b.shared, &[own(11, "hi").into()]);
    assert!(b.message(ANA, 10).unwrap().replaces.is_none() && b.message(ANA, 11).unwrap().replaces.is_none());
    assert!(b.host.outcomes().is_empty());
    assert_eq!(b.shared.store.known_token("local-1").unwrap().unwrap().sent_id, None);
}

#[tokio::test]
async fn an_unknown_number_is_ignored() {
    let b = bench("late-unknown");
    let random_id = lost(&b, "local-1", None);
    b.live(own(10, "hi"));
    b.update(tl::types::UpdateMessageId { id: 10, random_id: random_id ^ 1 });
    assert!(b.host.outcomes().is_empty() && b.message(ANA, 10).unwrap().replaces.is_none());
    assert_eq!(b.shared.store.known_token("local-1").unwrap().unwrap().sent_id, None);
}

#[tokio::test]
async fn whoever_is_mentioned_gets_to_know() {
    let b = bench("mentions");
    let mut m = text(10, ANA, "@me look");
    m.mentioned = true;
    b.live(m);
    b.live(text(11, ANA, "nothing for me"));
    assert!(b.message(ANA, 10).unwrap().mention && !b.message(ANA, 11).unwrap().mention);
}

#[tokio::test]
async fn reading_goes_both_ways() {
    let b = bench("reading");
    let mut own = text(10, ANA, "a");
    own.out = true;
    b.live(own);
    b.live(text(11, ANA, "b"));
    b.live(text(12, ANA, "c"));
    let peer = || tl::types::PeerUser { user_id: ANA }.into();
    b.update(tl::types::UpdateReadHistoryOutbox { peer: peer(), max_id: 11, pts: 0, pts_count: 0 });
    assert_eq!(b.message(ANA, 10).unwrap().status, Delivery::Read);
    let read = |max_id, still_unread_count| tl::types::UpdateReadHistoryInbox {
        folder_id: None,
        peer: peer(),
        top_msg_id: None,
        max_id,
        still_unread_count,
        pts: 0,
        pts_count: 0,
    };
    b.update(read(11, 1));
    assert_eq!(b.chat(ANA).unwrap().unread, 1);
    b.shared.store.owe_read(ANA).unwrap();
    b.shared.update_chat(ANA, |c| c.unread = 0);
    // Late news of an earlier point do not bring the count back.
    b.update(read(11, 1));
    assert_eq!(b.chat(ANA).unwrap().unread, 0);
    assert_eq!(b.shared.store.owed_reads().unwrap(), [(ANA, 12)]);
}

/// One that calls the user, who has not seen it.
fn call(id: i32) -> tl::types::Message {
    tl::types::Message { mentioned: true, media_unread: true, ..text(id, ANA, "@me look") }
}

#[tokio::test]
async fn a_mention_raises_the_counter() {
    let b = bench("mention-counter");
    let mentions = || b.chat(ANA).unwrap().mentions;
    b.live(call(10));
    b.live(call(11));
    b.live(text(12, ANA, "nothing for me"));
    // Told twice, and one that was seen somewhere before it came here.
    b.live(call(11));
    b.live(tl::types::Message { media_unread: false, ..call(13) });
    assert_eq!((mentions(), b.chat(ANA).unwrap().unread), (2, 4));
    // Seen on another device, or deleted.
    let seen = |messages| tl::types::UpdateReadMessagesContents { messages, pts: 0, pts_count: 0, date: None };
    b.update(seen(vec![10, 12]));
    assert_eq!(mentions(), 1);
    updates::deleted(&b.shared, None, &[11]);
    assert_eq!((mentions(), b.chat(ANA).unwrap().unread), (0, 3));
    b.update(seen(vec![13]));
    assert_eq!(mentions(), 0);
}

#[tokio::test]
async fn reading_the_chat_clears_it() {
    let b = bench("mention-read");
    b.live(call(10));
    b.shared.store.count_waiting(ANA, 0, 2).unwrap();
    b.shared.update_chat(ANA, |_| {});
    assert_eq!(b.chat(ANA).unwrap().unseen_reactions, 2);
    b.shared.store.owe_read(ANA).unwrap();
    b.shared.update_chat(ANA, |c| c.unread = 0);
    let ana = b.chat(ANA).unwrap();
    assert_eq!((ana.mentions, ana.unseen_reactions), (0, 0));
    assert_eq!(b.shared.store.owed_seen().unwrap(), [(ANA, seen::MENTIONS | seen::REACTIONS)]);
    // The list as the server had it before it heard of that does not count.
    let old = tl::types::Dialog { unread_mentions_count: 1, unread_reactions_count: 2, ..dialog(ANA, 10, 9, 1) };
    show_dialog(&b.shared, old, vec![call(10).into()], false);
    let ana = b.chat(ANA).unwrap();
    assert_eq!((ana.unread, ana.mentions, ana.unseen_reactions), (0, 0, 0));
}

#[tokio::test]
async fn a_reaction_to_an_own_message_has_the_chat_read_again() {
    let mut b = bench("reaction-waits");
    b.live(own(10, "a"));
    let mut of = |unread: bool, my: bool| {
        while b.errands.try_recv().is_ok() {}
        let reaction = tl::types::ReactionEmoji { emoticon: "👍".into() }.into();
        let one = tl::types::MessagePeerReaction { big: false, unread, my, peer_id: peer_user(ANA), date: 0, reaction };
        let tl::enums::MessageReactions::Reactions(list) = reaction_list(false, vec![reaction_count("👍", 1, my)]);
        let reactions = tl::types::MessageReactions { recent_reactions: Some(vec![one.into()]), ..list }.into();
        b.update(tl::types::UpdateMessageReactions {
            peer: peer_user(ANA),
            msg_id: 10,
            top_msg_id: None,
            saved_peer_id: None,
            reactions,
        });
        b.errands.try_recv().ok()
    };
    assert_eq!(of(true, false), Some(Errand::Refresh(ANA)));
    assert_eq!((of(false, false), of(true, true)), (None, None));
    assert_eq!(b.message(ANA, 10).unwrap().reactions.len(), 1);
}

#[tokio::test]
async fn typing_shows_until_the_message_comes() {
    let b = bench("typing");
    let action = tl::enums::SendMessageAction::SendMessageTypingAction;
    b.update(tl::types::UpdateUserTyping { user_id: ANA, top_msg_id: None, action });
    b.live(text(10, ANA, "hi"));
    assert_eq!(*lock(&b.host.typing), [vec!["Ana".to_string()], vec![]]);
}

#[tokio::test]
async fn recording_is_told_apart_from_typing() {
    use tl::enums::SendMessageAction as A;
    let b = bench("recording");
    let acts = |action| b.update(tl::types::UpdateUserTyping { user_id: ANA, top_msg_id: None, action });
    let told = |list: &Mutex<Vec<Vec<String>>>| std::mem::take(&mut *lock(list));
    let ana = || vec!["Ana".to_string()];
    acts(A::SendMessageTypingAction);
    // One person is in one of the two lists only.
    acts(A::SendMessageRecordAudioAction);
    acts(A::SendMessageRecordAudioAction);
    acts(tl::types::SendMessageUploadAudioAction { progress: 0 }.into());
    assert_eq!((told(&b.host.typing), told(&b.host.recording)), (vec![ana(), vec![]], vec![ana()]));
    acts(A::SendMessageCancelAction);
    assert_eq!((told(&b.host.typing), told(&b.host.recording)), (vec![], vec![vec![]]));

    // In a group, two at a time.
    b.shared.learn(&[user(6, "Leo").into()], &[]);
    let in_group = |user_id, action| {
        let from_id = tl::types::PeerUser { user_id }.into();
        b.update(tl::types::UpdateChannelUserTyping { channel_id: 9, top_msg_id: None, from_id, action });
    };
    in_group(ANA, A::SendMessageRecordAudioAction);
    in_group(6, A::SendMessageTypingAction);
    in_group(ME, A::SendMessageTypingAction);
    assert_eq!((told(&b.host.typing), told(&b.host.recording)), (vec![vec!["Leo".into()]], vec![ana()]));
}

#[tokio::test]
async fn what_was_seen_elsewhere_and_is_not_here_has_the_chat_read_again() {
    let mut b = bench("seen-unknown");
    let trip = channel(9);
    let chats = |b: &mut Bench| std::iter::from_fn(|| b.errands.try_recv().ok()).collect::<Vec<_>>();
    let seen = |b: &Bench, messages| {
        b.update(tl::types::UpdateChannelReadMessagesContents {
            channel_id: 9,
            top_msg_id: None,
            saved_peer_id: None,
            messages,
        });
    };
    b.shared.update_chat(trip, |_| {});
    chats(&mut b);
    // Nothing waits there, as far as anybody has said.
    seen(&b, vec![4, 5]);
    assert_eq!(chats(&mut b), []);
    // Asked once, however many were seen.
    for (mentions, reactions) in [(2, 0), (-2, 1)] {
        b.shared.store.count_waiting(trip, mentions, reactions).unwrap();
        seen(&b, vec![4, 5]);
        assert_eq!(chats(&mut b), [Errand::Refresh(trip)]);
    }
}

/// A voice message from this user, listened to or not.
fn voice(id: i32, chat: i64, unheard: bool) -> tl::types::Message {
    let audio =
        tl::types::DocumentAttributeAudio { voice: true, duration: 3, title: None, performer: None, waveform: None };
    let mut m = text(id, chat, "");
    m.media = Some(document_media(doc(i64::from(id), "audio/ogg", vec![audio.into()])));
    m.media_unread = unheard;
    m
}

#[tokio::test]
async fn media_unread_maps_to_not_played() {
    let b = bench("heard");
    let played = |id| b.message(ANA, id).unwrap().played;
    b.live(voice(10, ANA, true));
    b.live(voice(11, ANA, false));
    b.live(text(12, ANA, "hi"));
    let mut own = voice(13, ANA, true);
    own.out = true;
    b.live(own);
    // Texts are not listened to.
    assert_eq!([10, 11, 12, 13].map(played), [false, true, false, false]);

    // Heard on the phone, and by Ana.
    let messages = vec![10, 12, 13, 99];
    b.update(tl::types::UpdateReadMessagesContents { messages, pts: 0, pts_count: 0, date: None });
    assert_eq!([10, 12, 13].map(played), [true, false, true]);
    // An older version of it does not take that back.
    b.live(voice(10, ANA, true));
    assert!(played(10));
}

#[tokio::test]
async fn voice_messages_of_a_group_are_heard_there_only() {
    let b = bench("heard-group");
    let mut m = voice(10, 0, true);
    m.peer_id = tl::types::PeerChannel { channel_id: 9 }.into();
    m.from_id = Some(tl::types::PeerUser { user_id: ANA }.into());
    b.update(tl::types::UpdateNewChannelMessage { message: m.into(), pts: 0, pts_count: 0 });
    // Another message of the same number.
    b.live(voice(10, ANA, true));
    b.update(tl::types::UpdateChannelReadMessagesContents {
        channel_id: 9,
        top_msg_id: None,
        saved_peer_id: None,
        messages: vec![10],
    });
    assert!(b.message(channel(9), 10).unwrap().played && !b.message(ANA, 10).unwrap().played);
}

#[tokio::test]
async fn notes_to_self_never_make_a_chat_without_a_number() {
    let b = bench("self");
    // As the library completes the answer to a text sent to Saved Messages:
    // it does not know the own number and leaves a zero.
    let mut note = text(10, 0, "note");
    note.out = true;
    b.live(note.clone());
    let kept = b.message(ME, 10).unwrap();
    assert_eq!((kept.outgoing, kept.status, kept.sender_name.as_str()), (true, Delivery::Read, "Me"));
    assert_eq!(b.chat(ME).unwrap().name, "Saved Messages");
    // The same with the number.
    b.live(text(11, ME, "another"));
    assert!(b.message(ME, 11).unwrap().outgoing);
    // Nothing else makes one either.
    let mut lost = text(12, 0, "x");
    lost.peer_id = tl::types::PeerChat { chat_id: 0 }.into();
    b.live(lost);
    b.shared.update_chat(0, |_| {});
    assert_eq!(lock(&b.host.chats).keys().collect::<Vec<_>>(), ["1"]);
    assert_eq!(lock(&b.host.messages).len(), 2);
    assert!(crate::shared::chat_id("0").is_err());

    // Before anybody is signed in there is no telling whose it is.
    let dir = scratch("nobody");
    let host = Daemon::at(&dir);
    let (errands, _todo) = mpsc::unbounded_channel();
    let (sticker_errands, _stickers) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared::new(host.clone(), "tg-1", SideStore::in_memory(), errands, sticker_errands));
    updates::receive(&shared, &note.into(), true);
    assert!(lock(&host.chats).is_empty() && lock(&host.messages).is_empty());
}

#[tokio::test]
async fn every_message_carries_its_number_as_its_order() {
    let b = bench("order");
    let order = |id| b.message(ANA, id).unwrap().order;
    b.live(text(20, ANA, "live"));
    let page: Vec<tl::enums::Message> = [12, 11, 10].map(|id| text(id, ANA, "x").into()).into();
    updates::keep_history(&b.shared, &page);
    let mut own = text(21, ANA, "own");
    own.out = true;
    updates::keep_sent(&b.shared, &own.into(), None, None);
    assert_eq!([10, 11, 12, 20, 21].map(order), [10, 11, 12, 20, 21]);
    assert_eq!(*lock(&b.host.pages), [["10", "11", "12"]]);

    let pinned = tl::types::MessageService {
        out: false,
        mentioned: false,
        media_unread: false,
        reactions_are_possible: false,
        silent: false,
        post: false,
        legacy: false,
        id: 23,
        from_id: None,
        peer_id: tl::types::PeerUser { user_id: ANA }.into(),
        saved_peer_id: None,
        reply_to: None,
        date: 1_700_000_023,
        action: tl::enums::MessageAction::PinMessage,
        reactions: None,
        ttl_period: None,
    };
    updates::receive(&b.shared, &pinned.into(), false);
    assert_eq!(order(23), 23);

    // One stored by an earlier version gets its own when it changes.
    let old = Message { order: 0, ..b.message(ANA, 10).unwrap() };
    b.host.upsert_message(old, false);
    updates::change(&b.shared, ANA, 10, |_| {});
    assert_eq!(order(10), 0);
    updates::change(&b.shared, ANA, 10, |m| m.edited = true);
    assert_eq!(order(10), 10);
}

#[tokio::test]
async fn a_message_deleted_for_everybody_goes_away_here_too() {
    let b = bench("deleted");
    b.live(text(10, ANA, "a"));
    let mut own = text(11, ANA, "b");
    own.out = true;
    b.live(own);
    updates::deleted(&b.shared, Some(ANA), &[11]);
    assert_eq!((b.message(ANA, 11), b.chat(ANA).unwrap().unread), (None, 1));
    // The news of it may come all the same.
    b.update(tl::types::UpdateDeleteMessages { messages: vec![11], pts: 0, pts_count: 0 });
    assert_eq!(b.chat(ANA).unwrap().unread, 1);
}

#[tokio::test]
async fn known_files_survive_new_versions_of_a_message() {
    let b = bench("files");
    let photo = |id| {
        let mut m = text(10, ANA, "look");
        m.media = Some(photo_media(id, vec![tl::types::PhotoSize { r#type: "x".into(), w: 8, h: 8, size: 9 }.into()]));
        m
    };
    b.live(photo(3));
    updates::change(&b.shared, ANA, 10, |m| {
        if let Content::Media(m) = &mut m.content {
            m.path = Some("/here.jpg".into());
        }
    });
    let path = |b: &Bench| match b.message(ANA, 10).unwrap().content {
        Content::Media(m) => m.path,
        other => panic!("{other:?}"),
    };
    b.update(tl::types::UpdateEditMessage { message: photo(3).into(), pts: 0, pts_count: 0 });
    assert_eq!(path(&b).as_deref(), Some("/here.jpg"));
    b.update(tl::types::UpdateEditMessage { message: photo(4).into(), pts: 0, pts_count: 0 });
    assert_eq!(path(&b), None);
}

#[tokio::test]
async fn moving_stickers_show_a_still_picture_until_they_are_converted() {
    let mut b = bench("moving");
    let sticker = |id| {
        let mut m = text(id, ANA, "");
        m.media = Some(document_media(sticker_doc(4, "video/webm")));
        m
    };
    b.live(sticker(10));
    let queued: Vec<_> = std::iter::from_fn(|| b.errands.try_recv().ok()).collect();
    assert!(queued.contains(&Errand::Thumbnail { chat: ANA, id: 10.into() }), "{queued:?}");
    std::fs::write(crate::media::sticker_thumbnail(&b.shared, 4), b"x").unwrap();
    b.live(sticker(11));
    let Content::Media(m) = b.message(ANA, 11).unwrap().content else { panic!() };
    assert_eq!((m.kind, m.mime.as_str()), (MediaKind::Sticker, "video/webm"));
    assert!(m.thumbnail.unwrap().ends_with("thumb-doc-4.webp"));
    assert_eq!(b.stickers.try_recv(), Ok(stickers::Errand::Animate { chat: ANA, id: 10 }));

    // Whatever the converter says about this file, the message stays.
    let record = stickers::from_document(&sticker_doc(4, "video/webm")).unwrap();
    b.shared.note_sticker(&record);
    let path = stickers::file(&b.shared, 4);
    let original = path.with_extension("webm");
    std::fs::write(&original, b"no video").unwrap();
    let failed = stickers::finish(&b.shared, 4, Some(Animated::Webm), &original, &path).await.unwrap_err();
    assert!(stickers::is_unconvertible(&failed));
    assert!(lock(&b.host.stickers).is_empty());

    // Once converted, new messages with it are drawable from the start.
    std::fs::write(&path, webp(6, 6)).unwrap();
    stickers::finish(&b.shared, 4, Some(Animated::Webm), &original, &path).await.unwrap();
    b.live(sticker(12));
    let Content::Media(m) = b.message(ANA, 12).unwrap().content else { panic!() };
    assert_eq!((m.mime.as_str(), m.path.as_deref()), ("image/webp", path.to_str()));
    // And its file leads back to the document, to send it again.
    let hash = stickers::file_hash(&webp(6, 6));
    assert_eq!(b.shared.store.stickers_with(&hash).unwrap()[0].doc, 4);
    b.shared.on_favorites(&[sticker_doc(4, "video/webm").into()], Missing::Removed);
    assert_eq!(lock(&b.host.stickers).pop().unwrap().0, path);
}

#[tokio::test]
async fn own_stickers_stay_drawable_when_the_server_repeats_them() {
    let b = bench("own");
    let mut m = text(10, ANA, "");
    m.out = true;
    m.media = Some(document_media(sticker_doc(4, "video/webm")));
    updates::keep_sent(&b.shared, &m.clone().into(), Some("/library/a.webp".into()), None);
    b.live(m);
    let Content::Media(m) = b.message(ANA, 10).unwrap().content else { panic!() };
    assert_eq!((m.mime.as_str(), m.path.as_deref()), ("image/webp", Some("/library/a.webp")));
}

#[tokio::test]
async fn the_chat_list_fills_gaps_without_losing_notifications() {
    let b = bench("dialogs");
    // First time: the list is history.
    let to_fill = show_dialog(&b.shared, dialog(ANA, 10, 8, 2), vec![text(10, ANA, "hi").into()], true);
    assert_eq!((to_fill, b.chat(ANA).unwrap().unread), (vec![ANA], 2));
    assert!(b.message(ANA, 10).is_some() && b.notified().is_empty());

    // Later: three more came while away.
    show_dialog(&b.shared, dialog(ANA, 13, 8, 5), vec![text(13, ANA, "d").into()], false);
    assert_eq!(b.shared.store.chat(ANA).unwrap().gap_from, Some(10));
    assert_eq!((b.chat(ANA).unwrap().unread, b.message(ANA, 13)), (5, None));
    let missed: Vec<tl::enums::Message> = [13, 12, 11].map(|id| text(id, ANA, "x").into()).into();
    dialogs::announce(&b.shared, &missed);
    assert_eq!(b.notified(), ["11", "12", "13"]);
    assert_eq!(b.chat(ANA).unwrap().unread, 5);
    b.live(text(14, ANA, "e"));
    assert_eq!(b.chat(ANA).unwrap().unread, 6);
}

#[tokio::test]
async fn history_reaches_the_daemon_oldest_first() {
    let b = bench("history");
    // As the server lists a page: newest first, the last two of the same
    // second.
    let page: Vec<tl::enums::Message> = [12, 11, 10]
        .map(|id| {
            let mut m = text(id, ANA, "x");
            m.date = 1_700_000_000 + id.min(11);
            m.into()
        })
        .into();
    updates::keep_history(&b.shared, &page);
    assert_eq!(*lock(&b.host.pages), [["10", "11", "12"]]);
    assert_eq!(b.message(ANA, 11).unwrap().ts, b.message(ANA, 12).unwrap().ts);
}

#[tokio::test]
async fn leaving_a_group_removes_it_and_new_names_show() {
    let b = bench("leaving");
    b.shared.update_chat(channel(9), |_| {});
    b.shared.learn(&[], &[supergroup(9, "Holidays").into()]);
    assert_eq!(b.chat(channel(9)).unwrap().name, "Holidays");
    let mut c = supergroup(9, "Holidays");
    c.left = true;
    b.shared.learn(&[], &[c.into()]);
    assert_eq!(b.chat(channel(9)), None);
}

#[tokio::test]
async fn muting_follows_the_chat_or_the_default() {
    let b = bench("muting");
    b.shared.update_chat(ANA, |_| {});
    let settings = |mute_until| {
        let mut s = tl::types::PeerNotifySettings::from_bytes(&[0; 4]).unwrap();
        s.mute_until = mute_until;
        let peer = tl::types::NotifyPeer { peer: tl::types::PeerUser { user_id: ANA }.into() }.into();
        tl::types::UpdateNotifySettings { peer, notify_settings: s.into() }
    };
    b.update(settings(Some(i32::MAX)));
    assert!(b.chat(ANA).unwrap().muted);
    b.update(settings(Some(0)));
    assert!(!b.chat(ANA).unwrap().muted);
    b.shared.set_muted_by_default(crate::peers::Kind::User, true);
    b.update(settings(None));
    assert!(b.chat(ANA).unwrap().muted);
}

// Stickers

/// Pretends to have downloaded a sticker and returns its hash.
async fn arrive(b: &Bench, doc: i64) -> String {
    let path = stickers::file(&b.shared, doc);
    let bytes = webp(doc as u32, 1);
    std::fs::write(&path, &bytes).unwrap();
    stickers::finish(&b.shared, doc, None, &path, &path).await.unwrap();
    stickers::deliver(&b.shared, doc, &path).unwrap();
    stickers::file_hash(&bytes)
}

fn favorites(b: &Bench, docs: &[i64], missing: Missing) {
    let docs: Vec<_> = docs.iter().map(|d| sticker_doc(*d, "image/webp").into()).collect();
    b.shared.on_favorites(&docs, missing);
}

#[tokio::test]
async fn favourites_reach_the_library_once_and_leave_it_when_removed() {
    let b = bench("favourites");
    favorites(&b, &[4, 5], Missing::Removed);
    assert!(lock(&b.host.stickers).is_empty());
    assert!(b.shared.store.next_sticker(now_ms()).unwrap().is_some());
    let hash = arrive(&b, 4).await;
    let (path, info) = lock(&b.host.stickers).pop().unwrap();
    assert_eq!(path, stickers::file(&b.shared, 4));
    assert_eq!(info, StickerInfo { favorite: true, keywords: vec!["😺".into()], ..StickerInfo::default() });
    arrive(&b, 5).await;
    lock(&b.host.stickers).clear();

    // The user may have deleted them from the library by now.
    favorites(&b, &[4, 5], Missing::Removed);
    assert!(lock(&b.host.stickers).is_empty());

    favorites(&b, &[5], Missing::Removed);
    assert_eq!(std::mem::take(&mut *lock(&b.host.unstarred)), [hash]);
    // One that had to make room is not the user's choice.
    favorites(&b, &[], Missing::PushedOut);
    favorites(&b, &[], Missing::Removed);
    assert!(lock(&b.host.unstarred).is_empty());
}

#[tokio::test]
async fn stickers_of_the_account_stay_out_when_nobody_wants_them() {
    use stickers::Errand as E;
    let mut b = bench("import");
    let mut queued = |shared: &Shared| {
        stickers::resume(shared);
        std::iter::from_fn(|| b.stickers.try_recv().ok()).collect::<Vec<_>>()
    };
    let lists = [E::Favorites, E::Recents, E::Packs, E::Downloads];
    assert_eq!(queued(&b.shared), [&[E::Uploads][..], &lists].concat());

    // Off, only what was chosen here goes on.
    b.shared.set_imports_stickers(false);
    let known = stickers::from_document(&sticker_doc(3, "image/webp")).unwrap();
    b.shared.store.note_sticker(&known).unwrap();
    b.shared.store.star_sticker(3, true, true).unwrap();
    assert_eq!(queued(&b.shared), [E::Star(3), E::Uploads]);
    lists.into_iter().for_each(|errand| b.shared.sticker_errand(errand));
    assert!(b.stickers.try_recv().is_err());

    // A list that was on its way brings nothing, and is news afterwards.
    favorites(&b, &[4], Missing::Removed);
    arrive(&b, 4).await;
    assert!(lock(&b.host.stickers).is_empty() && !b.shared.store.sticker(4).unwrap().unwrap().wanted(now_ms()));
    b.shared.set_imports_stickers(true);
    favorites(&b, &[4], Missing::Removed);
    assert_eq!(lock(&b.host.stickers).pop().unwrap().0, stickers::file(&b.shared, 4));

    // One whose file was on its way comes when they are wanted again.
    favorites(&b, &[4, 6], Missing::Removed);
    b.shared.set_imports_stickers(false);
    arrive(&b, 6).await;
    assert!(lock(&b.host.stickers).is_empty());
    // Also when it was shown in a chat meanwhile.
    b.shared.set_link(Some(Arc::new(crate::link::tests::dead_link())));
    let show = async |id| {
        let mut m = text(id, ANA, "");
        m.media = Some(document_media(sticker_doc(6, "image/webp")));
        b.live(m);
        crate::media::fetch(&b.shared, ANA, id.into()).await.unwrap()
    };
    let file = stickers::file(&b.shared, 6);
    assert_eq!(Path::new(&show(10).await), file);
    assert!(lock(&b.host.stickers).is_empty());
    b.shared.set_imports_stickers(true);
    let is_to_come = || b.shared.store.sticker(6).unwrap().unwrap().path.is_none();
    assert!(is_to_come());
    // Then that brings it as well as the download does, and once.
    show(11).await;
    assert_eq!(lock(&b.host.stickers).pop().map(|(path, info)| (path, info.favorite)), Some((file, true)));
    show(12).await;
    assert!(!is_to_come() && lock(&b.host.stickers).is_empty());
}

#[tokio::test]
async fn recents_and_packs_carry_what_telegram_knows() {
    let b = bench("packs");
    let lately = (now_ms() / 1000) as i32 - 60;
    b.shared.on_recents(&[sticker_doc(4, "image/webp").into()], &[lately]);
    arrive(&b, 4).await;
    assert_eq!(lock(&b.host.stickers).pop().unwrap().1.used_ts, i64::from(lately) * 1000);

    let set = |mask: bool| {
        let mut s = tl::types::StickerSet::from_bytes(&[0; 36]).unwrap();
        (s.id, s.access_hash, s.title, s.hash, s.masks) = (77, 78, "Cats".into(), 1, mask);
        tl::enums::StickerSet::from(s)
    };
    b.shared.on_packs(PackKind::Stickers, &[set(true)]);
    assert!(b.shared.store.packs().unwrap().is_empty());
    b.shared.on_packs(PackKind::Stickers, &[set(false)]);
    assert!(!b.shared.store.pack(77).unwrap().unwrap().synced);

    let pack = |emoji: &str, documents| tl::types::StickerPack { emoticon: emoji.into(), documents }.into();
    let mut full = tl::types::messages::StickerSet {
        set: set(false),
        packs: vec![pack("😺", vec![4, 6]), pack("🎉", vec![4])],
        keywords: Vec::new(),
        documents: vec![sticker_doc(4, "image/webp").into(), sticker_doc(6, crate::convert::TGS).into()],
    };
    b.shared.on_pack(&full);
    let (_, info) = lock(&b.host.stickers).pop().unwrap();
    assert_eq!((info.pack.as_deref(), info.keywords), (Some("Cats"), vec!["😺".to_string(), "🎉".into()]));
    b.shared.on_pack(&full);
    assert!(lock(&b.host.stickers).is_empty());
    assert_eq!(b.shared.store.sticker(6).unwrap().unwrap().mime, crate::convert::TGS);

    // One the app put there itself is no news.
    b.shared.store.set_mirrored("abc", 8, 77).unwrap();
    full.documents = vec![sticker_doc(8, "image/webp").into()];
    b.shared.on_pack(&full);
    assert!(lock(&b.host.stickers).is_empty());
    assert!(!b.shared.store.sticker(8).unwrap().unwrap().wanted(now_ms()));
}

#[tokio::test]
async fn mirrored_files_are_known_by_the_number_their_set_gave_them() {
    let b = bench("mirror");
    let set = OwnSet { id: 77, access_hash: 78, number: 1, count: 1 };
    let record = stickers::from_document(&sticker_doc(4, "image/webp")).unwrap();
    let answer = tl::types::messages::StickerSet {
        set: tl::types::StickerSet::from_bytes(&[0; 36]).unwrap().into(),
        packs: Vec::new(),
        keywords: Vec::new(),
        documents: vec![sticker_doc(8, "image/webp").into(), sticker_doc(9, "image/webp").into()],
    };
    crate::mirror::record_added(&b.shared, "abc", Path::new("/library/a.webp"), &record, set, &answer).unwrap();
    let store = &b.shared.store;
    assert_eq!(store.mirrored("abc").unwrap(), Some((9, 77)));
    assert!(store.is_mirror(9).unwrap() && !store.is_mirror(8).unwrap());
    assert_eq!(store.own_sets().unwrap()[0].count, 2);
    let known = &store.stickers_with("abc").unwrap()[0];
    assert_eq!((known.doc, known.wanted(now_ms())), (9, false));
    store.drop_own_set(77).unwrap();
    assert_eq!((store.mirrored("abc").unwrap(), store.own_sets().unwrap()), (None, Vec::new()));
}

#[tokio::test]
async fn own_sets_are_found_again_after_linking_anew() {
    let b = bench("relink");
    let set = |id, title: &str, creator| {
        let mut s = tl::types::StickerSet::from_bytes(&[0; 36]).unwrap();
        (s.id, s.access_hash, s.title, s.creator, s.count) = (id, id * 10, title.into(), creator, 3);
        tl::enums::StickerSet::from(s)
    };
    // Anybody may call theirs the same.
    let installed = [set(1, "Cats", true), set(2, "Confluence", false), set(3, "Confluence 2", true), set(4, "Confluence", true)];
    assert!(crate::mirror::adopt(&b.shared, &installed).unwrap());
    let own = |id, number| OwnSet { id, access_hash: id * 10, number, count: 3 };
    assert_eq!(b.shared.store.own_sets().unwrap(), [own(4, 1), own(3, 2)]);
    // Known ones are no find, and what is recorded about them stays.
    b.shared.store.save_own_set(&OwnSet { count: 120, ..own(4, 1) }).unwrap();
    assert!(!crate::mirror::adopt(&b.shared, &installed).unwrap());
    assert_eq!(b.shared.store.own_sets().unwrap()[0].count, 120);

    b.shared.store.save_set_name(1, "confluence_abc").unwrap();
    assert_eq!(b.shared.store.set_name(1).unwrap().as_deref(), Some("confluence_abc"));
    b.shared.store.drop_own_set(4).unwrap();
    assert_eq!(b.shared.store.set_name(1).unwrap(), None);
}

#[tokio::test]
async fn own_sets_are_no_packs_to_bring_in() {
    let mut b = bench("own-sets");
    // A set as another device of the account left it, or this one before it
    // was linked anew: nothing here says what is in it.
    let hash = "0123456789abcdef".repeat(4);
    let sets = [sticker_set(77, "Confluence", true), sticker_set(90, "Confluence", false)];
    b.shared.on_packs(PackKind::Stickers, &sets);
    assert_eq!(b.shared.store.own_sets().unwrap().iter().map(|s| s.id).collect::<Vec<_>>(), [77]);
    // Of these two, only that one is read without anybody looking at it.
    assert_eq!(b.shared.store.unread_copies().unwrap(), [77]);
    assert_eq!(std::mem::take(&mut *lock(&b.host.library)), ["pack telegram:90"]);
    let said = tl::types::StickerKeyword { document_id: 6, keyword: vec![hash[..32].to_string()] };
    let full = tl::types::messages::StickerSet {
        set: sticker_set(77, "Confluence", true),
        packs: vec![tl::types::StickerPack { emoticon: "😺".into(), documents: vec![4, 6] }.into()],
        keywords: vec![said.into()],
        documents: vec![sticker_doc(4, "image/webp").into(), sticker_doc(6, "video/webm").into()],
    };
    b.shared.on_pack(&full);
    // None of it is for the library,
    assert_eq!(b.shared.store.next_sticker(now_ms()).unwrap(), None);
    assert!(b.shared.store.unread_copies().unwrap().is_empty());
    assert!(lock(&b.host.stickers).is_empty() && b.stickers.try_recv().is_err());
    assert!(b.shared.store.sticker(4).unwrap().is_some_and(|s| s.pack.is_none()));
    // and the copy that says so is known for the file it was made from.
    assert_eq!(b.shared.store.mirrored(&hash).unwrap(), Some((6, 77)));
    assert_eq!(b.shared.store.own_sets().unwrap()[0].count, 2);
    assert!(b.shared.store.has_untraced_copies().unwrap());

    // A still copy is the file itself, so one that was downloaded is known
    // for it the next time the set is read.
    let still = arrive(&b, 4).await;
    b.shared.on_pack(&full);
    assert_eq!(b.shared.store.mirrored(&still).unwrap(), Some((4, 77)));
    assert!(!b.shared.store.has_untraced_copies().unwrap());
    assert!(lock(&b.host.stickers).is_empty());

    // Used on another device and seen in a chat, the moving one is still no
    // new sticker: converted back it is another file than the library's.
    let path = stickers::file(&b.shared, 6);
    std::fs::write(&path, webp(6, 6)).unwrap();
    stickers::finish(&b.shared, 6, Some(Animated::Webm), &path.with_extension("webm"), &path).await.unwrap();
    let lately = (now_ms() / 1000) as i32 - 60;
    b.shared.on_recents(&[sticker_doc(6, "video/webm").into()], &[lately]);
    b.shared.on_favorites(&[sticker_doc(6, "video/webm").into()], Missing::Removed);
    stickers::deliver(&b.shared, 6, &path).unwrap();
    assert!(lock(&b.host.stickers).is_empty() && b.stickers.try_recv().is_err());
    // The still one is the same file, and the library hears of its use.
    b.shared.on_recents(&[sticker_doc(4, "image/webp").into()], &[lately]);
    assert_eq!(lock(&b.host.stickers).pop().unwrap().0, stickers::file(&b.shared, 4));

    // Where the file the copy was made from is at hand, as on the device
    // that put it there, it is that file the library hears about.
    let set = b.shared.store.own_sets().unwrap().remove(0);
    let record = stickers::from_document(&sticker_doc(6, "video/webm")).unwrap();
    crate::mirror::record_added(&b.shared, &hash, &stickers::file(&b.shared, 4), &record, set, &full).unwrap();
    b.shared.on_recents(&[sticker_doc(6, "video/webm").into()], &[lately + 1]);
    assert_eq!(lock(&b.host.stickers).pop().unwrap().0, stickers::file(&b.shared, 4));
}

#[tokio::test]
async fn stars_set_here_wait_for_the_server() {
    let mut b = bench("stars");
    let mut m = text(10, ANA, "");
    m.media = Some(document_media(sticker_doc(4, "image/webp")));
    b.live(m);
    // Seen in a chat and downloaded: known, but not for the library.
    let record = stickers::from_document(&sticker_doc(4, "image/webp")).unwrap();
    b.shared.store.note_sticker(&record).unwrap();
    arrive(&b, 4).await;
    assert!(lock(&b.host.stickers).is_empty());

    let file = stickers::file(&b.shared, 4);
    b.shared.star_sticker(&file, true).await.unwrap();
    assert_eq!(b.stickers.try_recv(), Ok(stickers::Errand::Star(4)));
    // A list from before the star does not take it away.
    favorites(&b, &[], Missing::Removed);
    assert!(lock(&b.host.unstarred).is_empty());
    assert!(b.shared.store.sticker(4).unwrap().unwrap().favorite);
    assert_eq!(b.shared.store.unsent_stars().unwrap(), [4]);
    b.shared.star_sticker(&file, false).await.unwrap();
    // Nor does one from before it was taken back restore it.
    favorites(&b, &[4], Missing::Removed);
    assert!(!b.shared.store.sticker(4).unwrap().unwrap().favorite);

    let unseen = b.host.dir.join("unseen.webp");
    std::fs::write(&unseen, webp(3, 3)).unwrap();
    b.shared.star_sticker(&unseen, true).await.unwrap();
    assert_eq!(b.shared.store.owed_uploads().unwrap().len(), 1);
    b.shared.star_sticker(&unseen, false).await.unwrap();
    assert!(b.shared.store.owed_uploads().unwrap().is_empty());
}

#[tokio::test]
async fn files_that_are_not_pictures_are_dropped() {
    let b = bench("broken");
    favorites(&b, &[4], Missing::Removed);
    let path = stickers::file(&b.shared, 4);
    std::fs::write(&path, b"\x1f\x8b\x08").unwrap();
    assert!(stickers::finish(&b.shared, 4, None, &path, &path).await.is_err());
    assert!(!path.exists() && lock(&b.host.stickers).is_empty());
}

#[tokio::test]
async fn strangers_need_an_introduction() {
    let b = bench("strangers");
    assert!(b.shared.input(ANA).is_ok());
    b.shared.learn_peer(&Peer { id: 6, name: "Leo".into(), partial: true, ..Peer::default() });
    assert!(b.shared.input(6).is_err());
    assert_eq!((b.shared.person(6), b.shared.person(ME)), ("Leo".to_string(), "You".to_string()));
}

// Albums, copies, and a group that became a supergroup

fn in_channel(id: i32, channel_id: i64, body: &str) -> tl::types::Message {
    let mut m = text(id, ANA, body);
    (m.peer_id, m.from_id) = (tl::types::PeerChannel { channel_id }.into(), Some(peer_user(ANA)));
    m
}

pub fn in_group(id: i32, chat_id: i64, body: &str) -> tl::types::Message {
    let mut m = text(id, ANA, body);
    (m.peer_id, m.from_id) = (tl::types::PeerChat { chat_id }.into(), Some(peer_user(ANA)));
    m
}

fn peer_user(user_id: i64) -> tl::enums::Peer {
    tl::types::PeerUser { user_id }.into()
}

impl Bench {
    fn in_channel(&self, m: impl Into<tl::enums::Message>) {
        self.update(tl::types::UpdateNewChannelMessage { message: m.into(), pts: 0, pts_count: 0 });
    }
    pub fn keep_identity(&self, does: bool) {
        self.host.keeps_identity.store(does, Ordering::Relaxed);
    }
    fn renames(&self) -> Vec<(String, String, Option<String>)> {
        std::mem::take(&mut lock(&self.host.renames))
    }
    /// The messages of a chat in the order the daemon shows them.
    fn shown(&self, chat: i64) -> Vec<String> {
        let messages = lock(&self.host.messages);
        let mut all: Vec<&Message> = messages.values().filter(|m| m.chat == chat.to_string()).collect();
        all.sort_by_key(|m| (m.ts, m.order));
        all.into_iter().map(|m| m.id.clone()).collect()
    }
}

#[tokio::test]
async fn grouped_messages_share_album() {
    let b = bench("album");
    let of = |id, grouped_id| tl::types::Message { grouped_id, ..text(id, ANA, "") };
    b.live(of(10, Some(77)));
    updates::keep_history(&b.shared, &[of(12, Some(77)).into(), of(11, Some(77)).into()]);
    b.live(of(13, Some(78)));
    b.live(of(14, None));
    let album = |id| b.message(ANA, id).unwrap().album;
    let same = Some("77".to_string());
    assert_eq!([10, 11, 12].map(album), [same.clone(), same.clone(), same]);
    assert_eq!([13, 14].map(album), [Some("78".into()), None]);
}

pub const GROUP: i64 = -20;

/// A group with four messages, the last of which answers the one before. It
/// has become the supergroup `Trip`, and the messages that say so come in the
/// order the server sends them.
fn migrate(b: &Bench) {
    b.shared.learn(&[], &[group(20, "Trip").into()]);
    for id in [1, 2, 10] {
        b.live(in_group(id, 20, "before"));
    }
    b.live(tl::types::Message { reply_to: Some(reply(10).into()), ..in_group(11, 20, "answer") });
    let peer = tl::types::PeerChat { chat_id: 20 }.into();
    let to = tl::types::MessageActionChatMigrateTo { channel_id: 9 }.into();
    b.update(tl::types::UpdateNewMessage { message: service(12, peer, to), pts: 0, pts_count: 0 });
    let new = tl::types::InputChannel { channel_id: 9, access_hash: 90 }.into();
    let gone = tl::types::Chat { migrated_to: Some(new), deactivated: true, ..group(20, "Trip") };
    b.shared.learn(&[], &[gone.into(), supergroup(9, "Trip").into()]);
    let peer = tl::types::PeerChannel { channel_id: 9 }.into();
    let from = tl::types::MessageActionChannelMigrateFrom { title: "Trip".into(), chat_id: 20 }.into();
    let mut first = service(1, peer, from);
    let tl::enums::Message::Service(m) = &mut first else { unreachable!() };
    m.date += 100;
    b.in_channel(first);
    for id in [2, 10] {
        let m = in_channel(id, 9, "after");
        b.in_channel(tl::types::Message { date: m.date + 100, ..m });
    }
}

#[tokio::test]
async fn migrated_group_is_one_chat() {
    let b = bench("migrated");
    b.keep_identity(true);
    migrate(&b);
    let trip = channel(9);
    assert_eq!(b.shown(trip), ["g1", "g2", "g10", "g11", "1", "2", "10"]);
    assert!(b.chat(GROUP).is_none());
    let chat = b.chat(trip).unwrap();
    assert_eq!((chat.unread, chat.archived), (7, false));
    let get = |id: &str| b.host.get_message("", &trip.to_string(), id).unwrap();
    assert_eq!((get("g11").reply_to.as_deref(), get("g11").frozen, get("10").frozen), (Some("g10"), true, false));
    // One line where one became the other.
    let Content::Service(line) = get("1").content else { panic!() };
    assert_eq!((line.kind.as_str(), line.text.as_str()), ("migrated", "The group became a supergroup"));
    // Numbers in the supergroup mean its own messages.
    let answer = in_channel(11, 9, "to the new one");
    b.in_channel(tl::types::Message { reply_to: Some(reply(10).into()), date: answer.date + 100, ..answer });
    assert_eq!(get("11").reply_to.as_deref(), Some("10"));
    assert_eq!(b.renames().len(), 1);

    // What still comes of the group goes to the same place.
    b.update(tl::types::UpdateEditMessage { message: in_group(2, 20, "changed").into(), pts: 0, pts_count: 0 });
    assert_eq!(get("g2").content, Content::Text { body: "changed".into() });
    assert_eq!((get("g2").order, get("g2").frozen), (2 - 12 - 1, true));
    b.update(tl::types::UpdateDeleteMessages { messages: vec![10], pts: 0, pts_count: 0 });
    assert_eq!(b.shown(trip), ["g1", "g2", "g11", "1", "2", "10", "11"]);
    assert!(b.chat(GROUP).is_none());
}

#[tokio::test]
async fn what_the_group_said_last_counts_too() {
    let b = bench("late-group");
    b.keep_identity(true);
    let trip = channel(9);
    let unread = || b.chat(trip).unwrap().unread;
    b.shared.learn(&[], &[group(20, "Trip").into()]);
    b.live(in_group(1, 20, "before"));
    b.notified();
    // The account was away while the group became a supergroup: who is who is
    // told first, and what was missed comes after it.
    let new = tl::types::InputChannel { channel_id: 9, access_hash: 90 }.into();
    let gone = tl::types::Chat { migrated_to: Some(new), deactivated: true, ..group(20, "Trip") };
    b.shared.learn(&[], &[gone.into(), supergroup(9, "Trip").into()]);
    assert_eq!(unread(), 1);
    for id in [2, 3, 4] {
        b.live(in_group(id, 20, "missed"));
        b.live(in_group(id, 20, "missed"));
    }
    assert_eq!((b.shown(trip), unread()), (["g1", "g2", "g3", "g4"].map(String::from).to_vec(), 4));
    assert_eq!(b.notified(), ["g2", "g3", "g4"]);
    let after = |id| {
        let m = in_channel(id, 9, "after");
        tl::types::Message { date: m.date + 100, ..m }
    };
    b.in_channel(after(2));
    assert_eq!((unread(), b.notified()), (5, vec!["2".to_string()]));

    // Two of them were read on another device before that, and one is gone.
    let read = |max_id| tl::types::UpdateReadHistoryInbox {
        folder_id: None,
        peer: tl::types::PeerChat { chat_id: 20 }.into(),
        top_msg_id: None,
        max_id,
        still_unread_count: 2,
        pts: 0,
        pts_count: 0,
    };
    b.update(read(2));
    b.update(read(1));
    assert_eq!((unread(), b.chat(GROUP)), (3, None));
    b.update(tl::types::UpdateDeleteMessages { messages: vec![1, 4], pts: 0, pts_count: 0 });
    assert_eq!(unread(), 2);

    // Reading the chat reads all of it.
    b.shared.store.owe_read(trip).unwrap();
    b.shared.update_chat(trip, |c| c.unread = 0);
    b.in_channel(after(3));
    b.update(read(3));
    b.update(tl::types::UpdateDeleteMessages { messages: vec![3], pts: 0, pts_count: 0 });
    assert_eq!(unread(), 1);
}

#[tokio::test]
async fn the_rename_passes_the_prefix() {
    let b = bench("prefix");
    b.keep_identity(true);
    migrate(&b);
    let trip = channel(9).to_string();
    assert_eq!(b.renames(), [("-20".to_string(), trip, Some("g".to_string()))]);
    assert_eq!(b.chat(channel(9)).unwrap().replaces.as_deref(), Some("-20"));
}

#[tokio::test]
async fn no_rename_and_no_rewrite_without_identity() {
    let b = bench("no-identity");
    migrate(&b);
    let trip = channel(9);
    assert!(b.renames().is_empty() && b.chat(trip).unwrap().replaces.is_none());
    // Two chats, each with its own line about it, and the old one put away.
    assert_eq!(b.shown(GROUP), ["1", "2", "10", "11", "12"]);
    assert_eq!(b.shown(trip), ["1", "2", "10"]);
    assert!(b.chat(GROUP).unwrap().archived);
    let line = Content::Notice { body: "The group became a supergroup".into() };
    assert_eq!((b.message(GROUP, 12).unwrap().content, b.message(trip, 1).unwrap().content), (line.clone(), line));
    // The side store knows what is still to be done, and has done none of it.
    let store = &b.shared.store;
    assert_eq!(store.origin(trip).unwrap(), Some(Origin { peer: GROUP, last: Some(12) }));
    assert!(store.has(GROUP, 10).unwrap() && !store.has(trip, MessageRef::Old(10)).unwrap());
    assert_eq!(origin::before(&b.shared, trip).unwrap(), None);
}

#[tokio::test]
async fn the_rename_happens_when_the_service_can() {
    let b = bench("identity-later");
    b.shared.store.token("local-1", 0, "-20", None, now_ms()).unwrap();
    b.shared.store.settle("local-1", 0, "10").unwrap();
    migrate(&b);
    origin::settle_all(&b.shared);
    assert!(b.renames().is_empty());
    b.keep_identity(true);
    origin::settle_all(&b.shared);
    let trip = channel(9);
    assert_eq!(b.renames().len(), 1);
    assert_eq!(b.shown(trip), ["g1", "g2", "g10", "g11", "1", "2", "10"]);
    let chat = b.chat(trip).unwrap();
    assert_eq!((b.chat(GROUP), chat.unread, chat.archived), (None, 7, false));
    assert!(matches!(b.message(trip, 1).unwrap().content, Content::Service(line) if line.kind == "migrated"));
    let store = &b.shared.store;
    assert!(!store.has_any(GROUP).unwrap() && store.has(trip, MessageRef::Old(10)).unwrap());
    assert!(store.has(trip, 10).unwrap() && !store.has(trip, MessageRef::Old(12)).unwrap());
    assert_eq!(store.token_of(trip, "g10").unwrap().unwrap().local_id, "local-1");
    // Done once.
    origin::settle_all(&b.shared);
    assert!(b.renames().is_empty());
}

#[tokio::test]
async fn older_crosses_the_seam() {
    let b = bench("seam");
    b.keep_identity(true);
    // This device never saw the group: nothing to move, only to look back.
    b.shared.learn(&[], &[supergroup(9, "Trip").into()]);
    let trip = channel(9);
    b.in_channel(in_channel(30, 9, "after"));
    let mut full = channel_full(9);
    (full.migrated_from_chat_id, full.migrated_from_max_id) = (Some(20), Some(12));
    info::keep(&b.shared, trip, &Full::Channel(Box::new(full))).unwrap();
    assert!(b.renames().is_empty());
    let asked = || {
        let (own, before) = dialogs::testing::older_requests(&b.shared, trip, 50);
        (own.map(|r| r.offset_id), before.map(|r| (r.peer, r.offset_id, r.limit)))
    };
    let old: tl::enums::InputPeer = tl::types::InputPeerChat { chat_id: 20 }.into();
    assert_eq!(asked(), (Some(30), Some((old.clone(), 13, 50))));
    // With its first message here there is nothing more to ask of it.
    updates::keep_history(&b.shared, &[in_channel(1, 9, "first").into()]);
    assert_eq!(asked(), (None, Some((old.clone(), 13, 50))));
    let page = [in_group(11, 20, "b").into(), in_group(8, 20, "a").into()];
    updates::keep_history(&b.shared, &page);
    assert_eq!(asked(), (None, Some((old, 8, 50))));
    let get = |id: &str| b.host.get_message("", &trip.to_string(), id).unwrap();
    assert_eq!((get("g8").order, get("g11").order, get("g11").frozen), (-5, -2, true));
    assert!(b.chat(GROUP).is_none() && get("30").order == 30);
    assert_eq!(b.chat(trip).unwrap().unread, 1);
    // Another chat has nothing before its first message.
    assert_eq!(dialogs::testing::older_requests(&b.shared, ANA, 50).1, None);
}

#[tokio::test]
async fn linked_group_copy_does_not_notify() {
    let b = bench("copy");
    let news = tl::types::Channel { megagroup: false, broadcast: true, ..supergroup(30, "News") };
    b.shared.learn(&[], &[news.into(), tl::types::Channel { has_link: true, ..supergroup(9, "Talk") }.into()]);
    let from = |channel_id: i64| -> tl::enums::Peer { tl::types::PeerChannel { channel_id }.into() };
    let copy = |id, channel_id: i64, sender: tl::enums::Peer| {
        let mut forward = tl::types::MessageFwdHeader::from_bytes(&[0; 8]).unwrap();
        (forward.saved_from_peer, forward.saved_from_msg_id) = (Some(from(channel_id)), Some(1));
        let from_id = Some(sender);
        tl::types::Message { fwd_from: Some(forward.into()), from_id, ..in_channel(id, 9, "post") }
    };
    // As long as the channel is no chat here, the copy is the only news of it.
    b.in_channel(copy(1, 30, from(30)));
    assert_eq!(b.notified(), ["1"]);
    let mut post = in_channel(5, 30, "post");
    post.from_id = None;
    b.in_channel(post);
    assert_eq!(b.notified(), ["5"]);
    b.in_channel(copy(2, 30, from(30)));
    assert!(b.notified().is_empty());
    // It is there and counts all the same.
    assert_eq!((b.message(channel(9), 2).is_some(), b.chat(channel(9)).unwrap().unread), (true, 2));
    // What somebody passes on is news, and so is what others write.
    b.in_channel(copy(3, 30, peer_user(ANA)));
    b.in_channel(in_channel(4, 9, "hello"));
    assert_eq!(b.notified(), ["3", "4"]);
    // Once the group has told which channel it belongs to, that decides.
    let linked_chat_id = Some(31);
    let full = tl::types::ChannelFull { linked_chat_id, ..channel_full(9) };
    info::keep(&b.shared, channel(9), &Full::Channel(Box::new(full))).unwrap();
    b.in_channel(copy(6, 30, from(30)));
    assert_eq!(b.notified(), ["6"]);
}

// What is known of a peer

#[tokio::test]
async fn full_round_trips_through_the_store() {
    let b = bench("full");
    let mut channel_info = channel_full(9);
    (channel_info.about, channel_info.slowmode_seconds) = ("Us".into(), Some(30));
    let mut person = user_full(ANA);
    (person.about, person.blocked) = (Some("Hi".into()), true);
    for (id, full) in [
        (channel(9), Full::Channel(Box::new(channel_info))),
        (ANA, Full::User(Box::new(person))),
        (GROUP, Full::Chat(Box::new(chat_full(20, &[ME, ANA])))),
    ] {
        assert_eq!(info::kept(&b.shared, id), None);
        info::keep(&b.shared, id, &full).unwrap();
        assert_eq!(info::kept(&b.shared, id), Some((full, false)));
    }
    // Only a chat that is here has a page to change.
    assert!(lock(&b.host.pages_changed).is_empty());
    b.shared.update_chat(ANA, |_| {});
    let (full, _) = info::kept(&b.shared, ANA).unwrap();
    info::keep(&b.shared, ANA, &full).unwrap();
    assert_eq!(*lock(&b.host.pages_changed), ["5"]);
    let chat = b.chat(ANA).unwrap();
    assert!(chat.blocked && chat.closed.unwrap().reason == "blocked");
    // It goes with its chat.
    b.shared.store.delete_chat(ANA).unwrap();
    assert_eq!(info::kept(&b.shared, ANA), None);
}

#[tokio::test]
async fn updates_mark_stale_and_fetch_nothing() {
    let b = bench("stale");
    let (link, _pool) = silent_link();
    let link = Arc::new(link);
    b.shared.set_link(Some(link.clone()));
    b.shared.learn(&[], &[group(20, "Old").into()]);
    let trip = channel(9);
    let full = |id| match id {
        ANA => Full::User(Box::new(user_full(ANA))),
        GROUP => Full::Chat(Box::new(chat_full(20, &[ME]))),
        _ => Full::Channel(Box::new(channel_full(9))),
    };
    let there = |id: i64| peers::testing::peer(id);
    let bans = || banned_rights(0, 0);
    let ttl = |id| tl::types::UpdatePeerHistoryTtl { peer: there(id), ttl_period: Some(60) };
    let blocked = tl::types::UpdatePeerBlocked { blocked: true, blocked_my_stories_from: false, peer_id: there(ANA) };
    let members = tl::types::ChatParticipants { chat_id: 20, participants: Vec::new(), version: 2 };
    let updates: Vec<(i64, tl::enums::Update)> = vec![
        (trip, tl::types::UpdateChannel { channel_id: 9 }.into()),
        (GROUP, tl::types::UpdateChat { chat_id: 20 }.into()),
        (ANA, tl::types::UpdateUser { user_id: ANA }.into()),
        (ANA, blocked.into()),
        (ANA, ttl(ANA).into()),
        (trip, ttl(trip).into()),
        (
            trip,
            tl::types::UpdateChatDefaultBannedRights { peer: there(trip), default_banned_rights: bans(), version: 1 }
                .into(),
        ),
        (
            trip,
            tl::types::UpdatePendingJoinRequests { peer: there(trip), requests_pending: 1, recent_requesters: vec![] }
                .into(),
        ),
        (GROUP, tl::types::UpdateChatParticipants { participants: members.into() }.into()),
        (GROUP, tl::types::UpdateChatParticipantDelete { chat_id: 20, user_id: ANA, version: 3 }.into()),
        (
            GROUP,
            tl::types::UpdateChatParticipantAdd { chat_id: 20, user_id: ANA, inviter_id: ME, date: 0, version: 4 }
                .into(),
        ),
        (
            GROUP,
            tl::types::UpdateChatParticipantAdmin { chat_id: 20, user_id: ANA, is_admin: true, version: 5 }.into(),
        ),
        (ANA, tl::types::UpdatePeerSettings { peer: there(ANA), settings: user_full(ANA).settings }.into()),
        (
            trip,
            tl::types::UpdateChannelParticipant {
                via_chatlist: false,
                channel_id: 9,
                date: 0,
                actor_id: ANA,
                user_id: ME,
                prev_participant: None,
                new_participant: None,
                invite: None,
                qts: 0,
            }
            .into(),
        ),
    ];
    for (id, update) in updates {
        info::keep(&b.shared, id, &full(id)).unwrap();
        assert!(!info::kept(&b.shared, id).unwrap().1);
        b.update(update.clone());
        assert!(info::kept(&b.shared, id).unwrap().1, "{update:?}");
    }
    tokio::task::yield_now().await;
    assert_eq!(link.outstanding(), 0);
}

#[tokio::test]
async fn fresh_copy_is_served_without_a_request() {
    let b = bench("fresh");
    // Whatever is asked of this one waits for ever.
    let (link, _pool) = silent_link();
    b.shared.set_link(Some(Arc::new(link)));
    let full = Full::Channel(Box::new(channel_full(9)));
    info::keep(&b.shared, channel(9), &full).unwrap();
    let ask = async |age| {
        let answer = info::full(&b.shared, channel(9), Duration::from_secs(age));
        tokio::time::timeout(Duration::from_millis(200), answer).await.map(|full| full.unwrap())
    };
    assert_eq!(ask(300).await, Ok(full));
    // Changed since, so the server has to be asked.
    b.shared.store.mark_stale(channel(9)).unwrap();
    assert!(ask(300).await.is_err());
}

#[tokio::test]
async fn a_chat_from_the_dialog_list_has_caps() {
    let b = bench("list-caps");
    show_dialog(&b.shared, dialog(ANA, 12, 11, 1), vec![text(12, ANA, "last").into()], true);
    let chat = b.chat(ANA).unwrap();
    let caps = chat.caps.unwrap();
    assert!(caps.is_sorted() && ["send.text", "msg.react", "msg.edit"].iter().all(|c| caps.iter().any(|d| d == c)));
    assert_eq!((chat.closed, chat.membership, chat.shape.as_str()), (None, Membership::Member, ""));
    // The server has not said what holds.
    assert_eq!(chat.limits, None);

    // The chat with oneself says that it is that one, also while it is empty.
    b.shared.update_chat(ME, |_| {});
    assert_eq!(b.chat(ME).unwrap().shape, "saved");
}

#[tokio::test]
async fn full_information_widens_the_caps() {
    let b = bench("wider-caps");
    let trip = channel(9);
    b.shared.update_chat(trip, |_| {});
    let has = |name: &str| b.chat(trip).unwrap().caps.unwrap().iter().any(|c| c == name);
    assert!(has("send.text") && !has("msg.react"));
    let before = b.host.upserts.load(Ordering::Relaxed);
    let all = tl::types::ChatReactionsAll { allow_custom: false }.into();
    let full = tl::types::ChannelFull { available_reactions: Some(all), ..channel_full(9) };
    info::keep(&b.shared, trip, &Full::Channel(Box::new(full))).unwrap();
    assert_eq!(b.host.upserts.load(Ordering::Relaxed), before + 1);
    assert!(has("msg.react") && has("msg.react_any"));
    // The same again is no news.
    b.shared.update_chat(trip, |_| {});
    assert_eq!(b.host.upserts.load(Ordering::Relaxed), before + 1);
}

#[tokio::test]
async fn slow_mode_reaches_the_chat_limits() {
    let b = bench("slow-mode-known");
    let trip = channel(9);
    let slowed = || tl::types::Channel { slowmode_enabled: true, ..supergroup(9, "Trip") };
    b.shared.learn(&[], &[slowed().into()]);
    b.shared.update_chat(trip, |_| {});
    let limits = || b.chat(trip).unwrap().limits.unwrap();
    let next = (now_ms() / 1000 + 100) as i32;
    let mut full = channel_full(9);
    (full.slowmode_seconds, full.slowmode_next_send_date) = (Some(30), Some(next));
    info::keep(&b.shared, trip, &Full::Channel(Box::new(full))).unwrap();
    assert_eq!((limits().slow_mode, limits().next_send), (Some(30), Some(i64::from(next) * 1000)));
    // What a send has told since is later, and stays.
    let later = i64::from(next) * 1000 + 30_000;
    b.shared.next_send(trip, later);
    b.shared.update_chat(trip, |_| {});
    assert_eq!(limits().next_send, Some(later));
    // An admin does not have to wait.
    b.shared.learn(&[], &[tl::types::Channel { admin_rights: Some(admin_rights(0)), ..slowed() }.into()]);
    assert_eq!((limits().slow_mode, limits().next_send), (None, None));
    // Nor does anybody once it is switched off.
    b.shared.learn(&[], &[slowed().into()]);
    b.shared.next_send(trip, later);
    assert_eq!((limits().slow_mode, limits().next_send), (Some(30), Some(later)));
    b.shared.learn(&[], &[supergroup(9, "Trip").into()]);
    assert_eq!((limits().slow_mode, limits().next_send), (None, None));
    // A refusal tells that it is on, whatever was known.
    b.shared.slowed_down(trip, later);
    assert_eq!(limits().next_send, Some(later));
    assert!(info::kept(&b.shared, trip).unwrap().1);
}

#[tokio::test]
async fn the_timer_of_the_chat_list_wins() {
    let b = bench("timer");
    let person = tl::types::UserFull { ttl_period: Some(60), ..user_full(ANA) };
    let show = |ttl_period| {
        let d = tl::types::Dialog { ttl_period, ..dialog(ANA, 12, 12, 0) };
        show_dialog(&b.shared, d, vec![text(12, ANA, "last").into()], true);
        (b.chat(ANA).unwrap().disappearing, info::kept(&b.shared, ANA).unwrap().1)
    };
    info::keep(&b.shared, ANA, &Full::User(Box::new(person))).unwrap();
    assert_eq!(show(Some(60)), (Some(60), false));
    // Changed since, without a word: what was asked before is out of date.
    assert_eq!(show(Some(3600)), (Some(3600), true));
    assert_eq!(show(None), (None, true));
    b.shared.update_chat(ANA, |_| {});
    assert_eq!(b.chat(ANA).unwrap().disappearing, None);
}

// The chat on screen

/// Lets the tasks of the chat on screen get as far as they can.
async fn settle_down() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn header_of_a_group_counts_online() {
    let b = bench("header");
    let now = (now_ms() / 1000) as i32;
    let online = |expires| Some(tl::types::UserStatusOnline { expires }.into());
    let with = |id, name, status| tl::enums::User::from(tl::types::User { status, ..user(id, name) });
    let left = Some(tl::types::UserStatusOffline { was_online: now - 60 }.into());
    let all = [with(ANA, "Ana", online(now + 600)), with(6, "Leo", left), with(7, "Eva", online(now - 5))];
    b.shared.learn(&all, &[tl::types::Chat { participants_count: 4, ..group(20, "Home") }.into()]);
    b.shared.update_chat(GROUP, |_| {});
    focus::watch(&b.shared, Some(GROUP.into()));
    settle_down().await;
    let line = |members, online| Header {
        account: "tg-1".into(),
        chat: "-20".into(),
        members: Some(members),
        online,
        ..Header::default()
    };
    // Who they are is not known yet.
    assert_eq!(b.host.headers(), [line(4, None)]);
    info::keep(&b.shared, GROUP, &Full::Chat(Box::new(chat_full(20, &[ME, ANA, 6, 7])))).unwrap();
    let status = |user_id, status: tl::enums::UserStatus| b.update(tl::types::UpdateUserStatus { user_id, status });
    status(6, online(now + 300).unwrap());
    assert_eq!(b.host.headers(), [line(4, Some(2))]);
    // The same again, and somebody from elsewhere.
    status(6, online(now + 300).unwrap());
    b.shared.learn(&[user(8, "Max").into()], &[]);
    status(8, online(now + 300).unwrap());
    assert!(b.host.headers().is_empty());

    // A person, a channel, and those with words of their own.
    focus::watch(&b.shared, Some(ANA.into()));
    settle_down().await;
    let lines = b.host.headers();
    assert_eq!((lines[0].chat.as_str(), lines[0].presence.as_ref().unwrap().online), ("5", Some(true)));
    let news = tl::types::Channel { megagroup: false, broadcast: true, ..supergroup(30, "News") };
    let robot = tl::types::User { bot: true, ..user(40, "Robot") };
    b.shared.learn(&[robot.into()], &[tl::types::Channel { participants_count: Some(1500), ..news }.into()]);
    focus::watch(&b.shared, Some(channel(30).into()));
    settle_down().await;
    let lines = b.host.headers();
    assert_eq!((lines[0].members, lines[0].online, lines[0].subscribers), (Some(1500), None, true));
    for chat in [ME, 40, 777_000] {
        focus::watch(&b.shared, Some(chat.into()));
        settle_down().await;
        assert!(b.host.headers().is_empty(), "{chat}");
    }
    focus::watch(&b.shared, None);
    status(ANA, online(now + 900).unwrap());
    assert!(b.host.headers().is_empty());
}

// Who does what

fn acts(b: &Bench, user_id: i64, top_msg_id: Option<i32>, action: tl::enums::SendMessageAction) {
    let from_id = peer_user(user_id);
    b.update(tl::types::UpdateChannelUserTyping { channel_id: 9, top_msg_id, from_id, action });
}

fn busy(b: &Bench) -> Vec<Doings> {
    std::mem::take(&mut lock(&b.host.busy))
}

#[tokio::test]
async fn each_action_maps_to_its_kind() {
    use tl::enums::SendMessageAction as A;
    use tl::types as t;
    let b = bench("kinds");
    let progress = 0;
    for (action, kind) in [
        (A::SendMessageTypingAction, "typing"),
        (A::SendMessageRecordAudioAction, "recording_voice"),
        (A::SendMessageRecordRoundAction, "recording_video"),
        (A::SendMessageUploadAudioAction(t::SendMessageUploadAudioAction { progress }), "recording_voice"),
        (A::SendMessageUploadRoundAction(t::SendMessageUploadRoundAction { progress }), "recording_video"),
        (A::SendMessageUploadPhotoAction(t::SendMessageUploadPhotoAction { progress }), "sending_photo"),
        (A::SendMessageUploadVideoAction(t::SendMessageUploadVideoAction { progress }), "sending_video"),
        (A::SendMessageUploadDocumentAction(t::SendMessageUploadDocumentAction { progress }), "sending_file"),
        (A::SendMessageRecordVideoAction, "sending_video"),
        (A::SendMessageChooseStickerAction, "choosing_sticker"),
        (A::SendMessageGamePlayAction, "playing"),
    ] {
        acts(&b, ANA, None, action);
        let expected = vec![(channel(9).to_string(), vec![("Ana".to_string(), kind.to_string())])];
        assert_eq!(busy(&b), expected);
    }
    // These are none of them, and what one does oneself is no news.
    acts(&b, ANA, None, A::SendMessageGeoLocationAction);
    acts(&b, ANA, None, A::SpeakingInGroupCallAction);
    acts(&b, ME, None, A::SendMessageTypingAction);
    assert!(busy(&b).is_empty());
}

#[tokio::test]
async fn cancel_clears() {
    use tl::enums::SendMessageAction as A;
    let b = bench("cancel");
    acts(&b, ANA, None, A::SendMessageChooseStickerAction);
    acts(&b, ANA, None, A::SendMessageCancelAction);
    acts(&b, ANA, None, A::SendMessageCancelAction);
    let told: Vec<usize> = busy(&b).iter().map(|(_, users)| users.len()).collect();
    assert_eq!(told, [1, 0]);
}

#[tokio::test]
async fn a_message_ends_typing() {
    let b = bench("typing-ends");
    b.shared.learn(&[user(6, "Leo").into()], &[]);
    for user in [ANA, 6] {
        acts(&b, user, None, tl::enums::SendMessageAction::SendMessageTypingAction);
    }
    busy(&b);
    b.in_channel(in_channel(1, 9, "done"));
    assert_eq!(busy(&b), [(channel(9).to_string(), vec![("Leo".to_string(), "typing".to_string())])]);
}

#[tokio::test]
async fn topic_typing_goes_to_the_topic() {
    let b = bench("topic-typing");
    let typing = || tl::enums::SendMessageAction::SendMessageTypingAction;
    let topic = format!("{}/77", channel(9));
    let chat = Chat { account: "tg-1".into(), id: topic.clone(), ..Chat::default() };
    b.host.upsert_chat(chat);
    acts(&b, ANA, Some(77), typing());
    assert_eq!(busy(&b).last().unwrap().0, topic);
    // One that is no chat here shows in the whole.
    acts(&b, ANA, Some(78), typing());
    assert_eq!(busy(&b).last().unwrap().0, channel(9).to_string());
    // A message says enough, wherever it went.
    b.in_channel(in_channel(1, 9, "done"));
    let mut told = busy(&b);
    told.sort();
    assert_eq!(told, [(channel(9).to_string(), vec![]), (topic, vec![])]);
}
