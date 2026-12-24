//! Whole chats, changed from the phone and from here.

use std::sync::Mutex;

use confluence_core::backend::{Backend, Host, Refused};
use tokio::runtime::Handle;
use whatsapp_rust::NodeBuilder;
use whatsapp_rust::test_support::CallFixture;
use whatsapp_rust::types::presence::ChatActivity;
use whatsapp_rust::wacore::appstate::hash::HashState;
use whatsapp_rust::wacore::appstate::{decode_record, expand_app_state_keys};
use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
use whatsapp_rust::wacore::store::traits::AppStateSyncKey;
use whatsapp_rust::wacore::time::from_secs;
use whatsapp_rust::wacore_binary::Node;
use whatsapp_rust::wacore_binary::node::NodeContent;
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::whatsapp::message as pb;
use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type;
use whatsapp_rust::waproto::whatsapp::syncd_mutation::SyncdOperation;

use super::*;
use crate::backend::Whatsapp;
use crate::backend::tests::{attr, connected, sent, until};
use crate::convert::Link;
use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, bench_in, conversation, envelope, protocol, stored, unreadable};
use crate::tests::{Daemon, Scratch};

pub const LUIS: &str = "34600999888@s.whatsapp.net";
pub const EVA: &str = "34600777666@s.whatsapp.net";
pub const ME_PN: &str = "34999@s.whatsapp.net";
pub const CHANNEL: &str = "120363000000000009@newsletter";
/// When most of it happens, in seconds.
pub const THEN: i64 = 1_700_000_000;
const HOUR: Timestamp = 3_600_000;

// What the phone tells

pub fn moment(secs: i64) -> Moment {
    from_secs(secs).unwrap()
}

fn upto(last: i64) -> SyncActionMessageRange {
    let mut range = SyncActionMessageRange::default();
    range.last_message_timestamp = Some(last);
    range
}

/// Builds an update of a chat's settings, as one that comes now or as part of
/// a first sync.
macro_rules! update {
    ($event:ident, $kind:ident, $chat:expr, $secs:expr, $full:expr, $action:expr) => {
        Event::$event(
            said::$event::builder()
                .jid($chat.parse().unwrap())
                .timestamp(moment($secs))
                .action_timestamp(moment($secs))
                .action(Box::new($action))
                .from_full_sync($full)
                .build(),
        )
    };
}

fn archive(chat: &str, on: bool, secs: i64) -> Event {
    let mut did = action::ArchiveChatAction::default();
    did.archived = Some(on);
    update!(ArchiveUpdate, archive, chat, secs, false, did)
}

fn pin(chat: &str, on: bool, secs: i64) -> Event {
    let mut did = action::PinAction::default();
    did.pinned = Some(on);
    update!(PinUpdate, pin, chat, secs, false, did)
}

fn mute(chat: &str, muted: bool, end: Option<i64>, everyone: Option<i64>, secs: i64) -> Event {
    let mut did = action::MuteAction::default();
    did.muted = Some(muted);
    did.mute_end_timestamp = end;
    did.mute_everyone_mention_end_timestamp = everyone;
    update!(MuteUpdate, mute, chat, secs, false, did)
}

fn read(chat: &str, read: bool, last: Option<i64>, secs: i64) -> Event {
    let mut did = action::MarkChatAsReadAction::default();
    did.read = Some(read);
    did.message_range = last.map(upto).map_or_else(MessageField::none, MessageField::some);
    update!(MarkChatAsReadUpdate, read, chat, secs, false, did)
}

fn clear(chat: &str, starred_too: bool, last: i64, full: bool) -> Event {
    let mut did = action::ClearChatAction::default();
    did.message_range = MessageField::some(upto(last));
    let u = said::ClearChatUpdate::builder().jid(chat.parse().unwrap()).delete_starred(starred_too).delete_media(false);
    let u = u.timestamp(moment(last + 60)).action_timestamp(moment(last + 60)).action(Box::new(did));
    Event::ClearChatUpdate(u.from_full_sync(full).build())
}

fn delete(chat: &str, last: i64) -> Event {
    let mut did = action::DeleteChatAction::default();
    did.message_range = MessageField::some(upto(last));
    let u = said::DeleteChatUpdate::builder().jid(chat.parse().unwrap()).delete_media(false);
    let u = u.timestamp(moment(last + 60)).action_timestamp(moment(last + 60)).action(Box::new(did));
    Event::DeleteChatUpdate(u.from_full_sync(false).build())
}

/// The part of a first sync that says that a chat was once deleted.
fn once_deleted(chat: &str, last: i64) -> Event {
    let Event::DeleteChatUpdate(mut u) = delete(chat, last) else { unreachable!() };
    u.from_full_sync = true;
    Event::DeleteChatUpdate(u)
}

fn deleted_for_me(chat: &str, id: &str) -> Event {
    let u = said::DeleteMessageForMeUpdate::builder().chat_jid(chat.parse().unwrap()).message_id(id.to_string());
    let u = u.from_me(false).timestamp(moment(THEN + 60)).action(Box::default());
    Event::DeleteMessageForMeUpdate(u.from_full_sync(false).build())
}

pub fn person(address: &str) -> GroupParticipantInfo {
    GroupParticipantInfo::builder().jid(address.parse().unwrap()).build()
}

pub fn in_group(id: &str, by: &str, did: GroupNotificationAction) -> Event {
    let u = said::GroupUpdate::builder().group_jid(GROUP.parse().unwrap()).notification_id(id.to_string());
    let u = u.participant(by.parse::<Jid>().unwrap()).timestamp(moment(THEN + 50)).action(Box::new(did));
    Event::GroupUpdate(u.is_lid_addressing_mode(false).build())
}

/// Receives something `after` seconds later than the first.
pub fn later(shared: &Arc<Shared>, id: &str, chat: &str, sender: &str, after: i64, message: &wa::Message) {
    let mut info = envelope(id, chat, sender, None);
    info.timestamp = moment(THEN + after);
    shared.on_message(message, &info, None);
}

pub fn text(b: &Bench, chat: &str, id: &str, after: i64) {
    later(&b.shared, id, chat, if chat == GROUP { ANA } else { chat }, after, &wa::Message::text(id));
}

/// The chats that are pinned, first one on top.
fn pinned(b: &Bench) -> Vec<String> {
    let chats = [ANA, LUIS, EVA, GROUP, CHANNEL].map(|c| b.host.get_chat("", c));
    let mut chats: Vec<_> = chats.into_iter().flatten().filter(|c| c.pinned).collect();
    chats.sort_by_key(|c| c.pin_order);
    assert!(chats.iter().all(|c| c.pin_order.is_some()));
    chats.into_iter().map(|c| c.id).collect()
}

fn is_here(host: &Daemon, chat: &str, id: &str) -> bool {
    host.get_message("", chat, id).is_some()
}

// A server that accepts what it is asked for

type Answer = dyn Fn(&Node) -> Option<NodeBuilder> + Send + Sync;

/// Answers requests before the library's made-up server does, which refuses
/// them all: its refusal waits until the answer went in.
struct Server {
    fixture: Arc<CallFixture>,
    answer: Box<Answer>,
    answered: Mutex<HashSet<String>>,
}

impl EventHandler for Server {
    fn handle_event(&self, event: Arc<Event>) {
        let Event::RawNode(refusal) = &*event else { return };
        let refusal = refusal.get().to_owned();
        let Some(id) = attr(&refusal, "id").filter(|_| refusal.tag == "iq") else { return };
        if attr(&refusal, "type").as_deref() != Some("error") || !lock(&self.answered).insert(id.clone()) {
            return;
        }
        let asked = sent(&self.fixture, "iq").into_iter().find(|n| attr(n, "id").as_ref() == Some(&id));
        let Some(asked) = asked else { return };
        let Some(answer) = (self.answer)(&asked) else { return };
        let from = attr(&asked, "to").unwrap_or_default();
        let answer = answer.attr("id", id).attr("from", from).build();
        let fixture = self.fixture.clone();
        tokio::task::block_in_place(|| Handle::current().block_on(fixture.inject(answer))).unwrap();
    }
}

pub fn result() -> NodeBuilder {
    NodeBuilder::new("iq").attr("type", "result")
}

pub fn refusal(code: &str) -> NodeBuilder {
    let why = NodeBuilder::new("error").attr("code", code.to_string()).attr("text", "no").build();
    NodeBuilder::new("iq").attr("type", "error").children([why])
}

/// Whether a request changes the settings of the account.
pub fn patch(iq: &Node) -> Option<Vec<u8>> {
    let collection = iq.children()?.first()?.children()?.first()?;
    let patch = collection.children()?.iter().find(|n| n.tag == "patch")?;
    match &patch.content {
        Some(NodeContent::Bytes(bytes)) => Some(bytes.to_vec()),
        _ => None,
    }
}

const KEY: [u8; 6] = [0, 0, 0, 0, 0, 1];

/// An account whose settings came long ago, with a server that takes changes
/// of them, and that answers the rest with `other`.
pub async fn account(
    name: &str,
    other: impl Fn(&Node) -> Option<NodeBuilder> + Send + Sync + 'static,
) -> (Scratch, Arc<Daemon>, Whatsapp, Arc<CallFixture>) {
    let (dir, host, wa, fixture) = connected(name).await;
    let fixture = Arc::new(fixture);
    wa.shared().settings.linked_long_ago(&wa.shared().store);
    let store = fixture.client().persistence_manager().backend();
    let key = AppStateSyncKey { key_data: vec![5; 32], fingerprint: Vec::new(), timestamp: 1 };
    store.set_sync_key(&KEY, key).await.unwrap();
    for collection in ["critical_unblock_low", "regular_low", "regular_high"] {
        let state = HashState { version: 7, bootstrapped: true, ..HashState::default() };
        store.set_version(collection, state).await.unwrap();
    }
    let answer = move |iq: &Node| if patch(iq).is_some() { Some(result()) } else { other(iq) };
    let server = Server { fixture: fixture.clone(), answer: Box::new(answer), answered: Mutex::default() };
    std::mem::forget(fixture.client().acquire_raw_node_forwarding());
    fixture.client().subscribe_handler(Arc::new(server)).detach();
    (dir, host, wa, fixture)
}

pub async fn plain(name: &str) -> (Scratch, Arc<Daemon>, Whatsapp, Arc<CallFixture>) {
    account(name, |_| None).await
}

/// The changes that went out, as another device reads them.
fn changes(fixture: &CallFixture) -> Vec<(Vec<String>, SyncActionValue)> {
    let keys = expand_app_state_keys(&[5; 32]);
    let patches = sent(fixture, "iq").iter().filter_map(patch).collect::<Vec<_>>();
    let patches = patches.iter().map(|bytes| codec::syncd_patch_decode(bytes).unwrap());
    let read = |m: &wa::SyncdMutation| {
        let record = m.record.as_option().unwrap();
        let (change, _) = decode_record(SyncdOperation::SET, record, &keys, &KEY, false).unwrap();
        (change.index.clone(), change.action_value.clone().unwrap())
    };
    patches.flat_map(|patch| patch.mutations.iter().map(read).collect::<Vec<_>>()).collect()
}

fn indexes(fixture: &CallFixture) -> Vec<Vec<String>> {
    changes(fixture).into_iter().map(|(index, _)| index).collect()
}

pub fn why(e: anyhow::Error) -> String {
    e.downcast::<Refused>().unwrap().0
}

/// A chat with somebody of the made-up server, with some texts of a minute
/// ago in it.
fn with_texts(wa: &Whatsapp, chat: &str, sender: &str, ids: &[&str]) -> i64 {
    let secs = now_ms() / 1000 - 60;
    for (n, id) in ids.iter().enumerate() {
        later(wa.shared(), id, chat, sender, secs - THEN + n as i64, &wa::Message::text(*id));
    }
    secs
}

// What a chat allows

#[tokio::test]
async fn a_chat_says_what_it_allows_and_when_that_changes() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    let allows = |b: &Bench, c: &str| b.chat(GROUP).caps.unwrap().iter().any(|has| has == c);
    assert!(allows(&b, cap::CHAT_PIN) && allows(&b, cap::CHAT_LEAVE) && !allows(&b, cap::MSG_DELETE_OTHERS));
    let limits = b.chat(GROUP).limits.unwrap();
    assert_eq!((limits.edit_window, limits.delete_window), (Some(900), Some(216_000)));
    assert_eq!((b.chat(GROUP).membership, b.chat(GROUP).closed), (Membership::Member, None));

    // Only admins write from now on, and then I am one.
    b.shared.on_event(&in_group("N1", ANA, GroupNotificationAction::Announce));
    assert_eq!(b.chat(GROUP).closed.unwrap().reason, "admins_only");
    let promoted = GroupNotificationAction::promote().participants(vec![person("5555@lid")]).build();
    b.shared.on_event(&in_group("N2", ANA, promoted));
    assert!(b.chat(GROUP).closed.is_none() && allows(&b, cap::MSG_DELETE_OTHERS));
    // The chat with oneself is one of its own.
    text(&b, ME_PN, "A2", 1);
    assert_eq!(b.chat(ME_PN).shape, shape::SAVED);
}

#[tokio::test]
async fn a_poll_can_be_copied_and_not_forwarded() {
    let b = bench();
    let mut poll = pb::PollCreationMessage::default();
    poll.name = Some("Lunch?".into());
    let mut m = wa::Message::default();
    m.poll_creation_message_v3 = MessageField::some(poll);
    b.receive("P1", ANA, ANA, None, &m);
    let poll = b.message(ANA, "P1");
    // There is something to copy, and nobody forbids it.
    assert!(poll.content.preview().contains("Lunch?"));
    assert_eq!((poll.no_forward, poll.protected), (true, false));
    text(&b, ANA, "A1", 0);
    assert!(!b.message(ANA, "A1").no_forward);
}

/// A message that says whether its chat is for phones only.
fn setting(on: bool, since: Option<i64>) -> wa::Message {
    let mut setting = wa::ACP2Setting::default();
    (setting.enabled, setting.setting_timestamp) = (Some(on), since);
    let mut m = protocol(Type::ACP2_SETTING, "", None);
    m.protocol_message.as_option_mut().unwrap().acp2_setting = MessageField::some(setting);
    m
}

/// The same beside a text.
fn beside(on: bool, since: i64) -> wa::Message {
    let mut context = wa::MessageContextInfo::default();
    let alone = setting(on, Some(since));
    context.acp2_setting = alone.protocol_message.as_option().unwrap().acp2_setting.clone();
    let mut m = wa::Message::text("hi");
    m.message_context_info = MessageField::some(context);
    m
}

#[tokio::test]
async fn the_setting_closes_and_opens_the_chat() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    later(&b.shared, "S1", ANA, ANA, 10, &setting(true, None));
    let closed = b.chat(ANA).closed.unwrap();
    assert_eq!((closed.reason.as_str(), closed.remedy), ("phone_only", None));
    let lines = || {
        let messages = lock(&b.host.messages);
        let mut lines: Vec<_> = messages.values().filter(|m| m.id.starts_with("notice")).collect();
        lines.sort_by_key(|m| m.ts);
        let said = |m: &Message| match &m.content {
            Content::Service(line) => (line.kind.clone(), line.text.clone()),
            other => panic!("{other:?}"),
        };
        lines.into_iter().map(said).collect::<Vec<_>>()
    };
    assert_eq!(lines(), [("settings".to_string(), texts::PHONE_ONLY.to_string())]);
    // What came without its content says where it can be read.
    b.shared.on_event(&unreadable("U1", ANA, ANA));
    let only = Content::Unsupported { description: "This message can only be viewed on your primary phone.".into() };
    assert_eq!(b.message(ANA, "U1").content, only);
    // Said again beside another message, it is no news. Off, it is.
    later(&b.shared, "A2", ANA, ANA, 20, &beside(true, THEN + 10));
    assert_eq!(lines().len(), 1);
    later(&b.shared, "S2", ANA, ANA, 30, &setting(false, None));
    assert!(b.chat(ANA).closed.is_none());
    assert_eq!(lines()[1], ("settings".to_string(), texts::OPEN_AGAIN.to_string()));

    // A group tells it with a word of its own.
    text(&b, GROUP, "G1", 0);
    let limited = GroupNotificationAction::unknown().tag("limit_companion_sharing_enabled".to_string()).build();
    b.shared.on_event(&in_group("N1", ANA, limited));
    assert_eq!(b.chat(GROUP).closed.unwrap().reason, "phone_only");
}

#[tokio::test]
async fn the_newest_setting_wins() {
    let b = bench();
    // In seconds or in milliseconds, and in whatever order.
    later(&b.shared, "A1", ANA, ANA, 50, &beside(true, (THEN + 40) * 1000));
    later(&b.shared, "A2", ANA, ANA, 60, &beside(false, THEN + 30));
    assert!(b.chat(ANA).closed.is_some());
    let mut old = conversation(ANA, vec![]);
    let set = setting(false, Some(THEN + 20));
    old.acp2_setting = set.protocol_message.as_option().unwrap().acp2_setting.clone();
    b.shared.on_conversation(&old, false);
    assert!(b.chat(ANA).closed.is_some());
    // The history of a new account says it without a line.
    let b = bench();
    let mut c = conversation(ANA, vec![stored("H1", false, THEN as u64, Some(wa::Message::text("hi")))]);
    let set = setting(true, Some(THEN));
    c.acp2_setting = set.protocol_message.as_option().unwrap().acp2_setting.clone();
    b.shared.on_conversation(&c, false);
    assert_eq!(b.chat(ANA).closed.unwrap().reason, "phone_only");
    assert_eq!(lock(&b.host.messages).len(), 1);
}

#[tokio::test]
async fn a_restricted_chat_refuses_everything_from_here() {
    let (_dir, _, wa, fixture) = connected("restricted").await;
    let peer = fixture.peer().to_string();
    let secs = with_texts(&wa, &peer, &peer, &["A1"]);
    later(wa.shared(), "M1", &peer, ME_PN, secs - THEN, &wa::Message::text("mine"));
    later(wa.shared(), "S1", &peer, &peer, secs - THEN + 1, &setting(true, None));
    let call = CallAction::Start { chat: peer.clone(), video: false };
    for refused in [
        wa.react(&peer, "A1", "👍").await,
        wa.edit_text(&peer, "M1", "other").await,
        wa.delete_message(&peer, "M1").await,
        wa.load_older(&peer, 10).await.map(drop),
        wa.call(call).await.map(drop),
    ] {
        assert_eq!(why(refused.unwrap_err()), texts::PHONE_ONLY);
    }
    assert!(sent(&fixture, "message").is_empty() && sent(&fixture, "call").is_empty());
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_setting_of_a_time_to_come_does_not_last_for_ever() {
    let b = bench();
    for chat in [ANA, GROUP] {
        later(&b.shared, "A1", chat, ANA, 10, &beside(true, i64::MAX / 2));
        assert!(b.chat(chat).closed.is_some());
        later(&b.shared, "S1", chat, ANA, 20, &setting(false, Some(THEN + 20)));
        assert!(b.chat(chat).closed.is_none());
        later(&b.shared, "A2", chat, ANA, 30, &beside(true, THEN + 30));
        later(&b.shared, "S2", chat, ANA, 40, &setting(false, None));
        assert!(b.chat(chat).closed.is_none());
    }
    // The history has no message to go by.
    let mut c = conversation(LUIS, vec![stored("H1", false, THEN as u64, Some(wa::Message::text("hi")))]);
    let set = setting(true, Some(i64::MAX / 2));
    c.acp2_setting = set.protocol_message.as_option().unwrap().acp2_setting.clone();
    b.shared.on_conversation(&c, false);
    assert!(b.chat(LUIS).closed.is_some());
    later(&b.shared, "S3", LUIS, LUIS, now_ms() / 1000 - THEN + 60, &setting(false, None));
    assert!(b.chat(LUIS).closed.is_none());
}

// Archived

#[tokio::test]
async fn archive_from_the_phone() {
    let b = bench();
    // It is said before the chat is here, as in a first sync.
    b.shared.on_event(&archive(LUIS, true, THEN));
    assert!(b.host.get_chat("", LUIS).is_none());
    text(&b, LUIS, "L1", 5);
    text(&b, ANA, "A1", 5);
    assert_eq!((b.chat(LUIS).archived, b.chat(ANA).archived), (true, false));
    b.shared.on_event(&archive(ANA, true, THEN + 10));
    assert!(b.chat(ANA).archived);
    // A message does not take it out.
    text(&b, ANA, "A2", 20);
    assert!(b.chat(ANA).archived);
    b.shared.on_event(&archive(ANA, false, THEN + 30));
    assert!(!b.chat(ANA).archived);
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_unpins() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&pin(ANA, true, THEN + 1));
    b.shared.on_event(&archive(ANA, true, THEN + 2));
    assert_eq!((b.chat(ANA).archived, b.chat(ANA).pinned, b.chat(ANA).pin_order), (true, false, None));
    // And the other way around.
    b.shared.on_event(&pin(ANA, true, THEN + 3));
    assert_eq!((b.chat(ANA).archived, b.chat(ANA).pin_order), (false, Some(0)));

    // From here it is one change, not two.
    let (_dir, host, wa, fixture) = plain("archive").await;
    let peer = fixture.peer().to_string();
    let secs = with_texts(&wa, &peer, &peer, &["A1", "A2"]);
    wa.set_pinned(&peer, true).await.unwrap();
    wa.set_archived(&peer, true).await.unwrap();
    let chat = host.get_chat("", &peer).unwrap();
    assert_eq!((chat.archived, chat.pinned), (true, false));
    let sent = changes(&fixture);
    assert_eq!(indexes(&fixture), [["pin_v1", &peer], ["archive", &peer]]);
    let did = sent[1].1.archive_chat_action.as_option().unwrap();
    let range = did.message_range.as_option().unwrap();
    // It says up to where, for whoever has something newer.
    assert_eq!((did.archived, range.last_message_timestamp), (Some(true), Some(secs + 1)));
    let named: Vec<_> = range.messages.iter().map(|m| m.key.as_option().unwrap().id.clone().unwrap()).collect();
    assert_eq!(named, ["A2"]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_refuses_stays_as_it_was() {
    let (_dir, host, wa, fixture) = connected("refused").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    wa.shared().settings.linked_long_ago(&wa.shared().store);
    let before = host.get_chat("", &peer).unwrap();
    assert!(wa.set_archived(&peer, true).await.is_err() && wa.set_pinned(&peer, true).await.is_err());
    assert!(wa.set_muted(&peer, Some(0)).await.is_err() && wa.set_unread(&peer, true).await.is_err());
    assert!(wa.clear_chat(&peer, false, false).await.is_err() && wa.delete_chat(&peer).await.is_err());
    assert!(wa.delete_messages(&peer, &["A1".into()], false).await.is_err());
    assert_eq!(host.get_chat("", &peer).unwrap(), before);
    assert!(is_here(&host, &peer, "A1"));
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_older_archive_is_ignored() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&archive(ANA, false, THEN + 100));
    b.shared.on_event(&archive(ANA, true, THEN + 50));
    assert!(!b.chat(ANA).archived);
    // One of a first sync that does not say when is older than any other.
    let mut did = action::ArchiveChatAction::default();
    did.archived = Some(true);
    let undated = said::ArchiveUpdate::builder().jid(ANA.parse().unwrap()).timestamp(moment(THEN + 200));
    let undated = undated.action(Box::new(did)).from_full_sync(true).build();
    b.shared.on_event(&Event::ArchiveUpdate(undated));
    assert!(!b.chat(ANA).archived);
}

#[tokio::test]
async fn history_brings_archived() {
    let b = bench();
    let hi = |id: &str| stored(id, false, THEN as u64, Some(wa::Message::text("hi")));
    let mut c = conversation(ANA, vec![hi("H1")]);
    (c.archived, c.marked_as_unread, c.mute_end_time) = (Some(true), Some(true), Some(u64::MAX));
    b.shared.on_conversation(&c, false);
    let chat = b.chat(ANA);
    assert_eq!((chat.archived, chat.muted, chat.muted_until), (true, true, None));
    assert_eq!((chat.marked_unread, chat.unread), (true, 0));
    // A later part of it that says nothing of that takes nothing away.
    b.shared.on_conversation(&conversation(ANA, vec![hi("H2")]), false);
    assert_eq!(b.chat(ANA), chat);
    // What the settings of the account say counts more than the history.
    b.shared.on_event(&archive(ANA, false, THEN));
    b.shared.on_conversation(&c, false);
    assert!(!b.chat(ANA).archived);
}

#[tokio::test]
async fn an_old_deletion_takes_nothing_from_what_was_said_later() {
    let b = bench();
    // A first sync tells what was put away before it tells what was deleted.
    let mut did = action::ArchiveChatAction::default();
    did.archived = Some(true);
    b.shared.on_event(&update!(ArchiveUpdate, archive, LUIS, THEN + 1000, true, did));
    let mut did = action::PinAction::default();
    did.pinned = Some(true);
    let exact = Moment::from_millis((THEN + 1000) * 1000 + 345).unwrap();
    let u = said::PinUpdate::builder().jid(ANA.parse().unwrap()).timestamp(exact).action_timestamp(exact);
    b.shared.on_event(&Event::PinUpdate(u.action(Box::new(did)).from_full_sync(true).build()));
    b.shared.on_event(&archive(EVA, true, THEN - 5));
    b.shared.on_event(&read(LUIS, false, None, THEN + 1000));
    for chat in [LUIS, ANA, EVA] {
        b.shared.on_event(&once_deleted(chat, THEN));
        let old = stored(chat, false, (THEN + 500) as u64, Some(wa::Message::text("newer")));
        let mut c = conversation(chat, vec![old]);
        (c.archived, c.pinned) = (Some(chat == LUIS), Some(if chat == ANA { (THEN + 1000) as u32 } else { 0 }));
        b.shared.on_conversation(&c, false);
    }
    assert_eq!([LUIS, ANA, EVA].map(|c| b.chat(c).archived), [true, false, false]);
    assert_eq!((pinned(&b), b.chat(LUIS).marked_unread), (vec![ANA.to_string()], true));
}

#[tokio::test]
async fn what_an_older_version_left_with_the_service_is_known() {
    let b = bench();
    for (n, chat) in [ANA, LUIS, EVA].into_iter().enumerate() {
        text(&b, chat, chat, n as i64);
    }
    b.shared.store.undo(CHATS_KNOWN).unwrap();
    b.shared.update_known_chat(ANA, |c| c.pinned = true);
    b.shared.update_known_chat(LUIS, |c| (c.archived, c.muted) = (true, true));
    // That version noted the time and not what was done.
    b.shared.store.saw_change(ANA, Dated::Pin, 5).unwrap();
    b.shared.store.saw_change(LUIS, Dated::Mute, 5).unwrap();
    b.shared.remember_chats();
    b.shared.redescribe_all();
    b.shared.order_pins();
    assert_eq!(pinned(&b), [ANA]);
    b.shared.on_event(&mute(ANA, false, None, None, THEN));
    b.shared.on_event(&pin(EVA, true, THEN));
    assert_eq!(pinned(&b), [EVA, ANA]);
    let luis = b.chat(LUIS);
    assert_eq!((luis.archived, luis.muted, luis.muted_until), (true, true, None));
}

// Pinned

#[tokio::test]
async fn pin_order_follows_the_phone() {
    let b = bench();
    for chat in [ANA, LUIS, EVA] {
        text(&b, chat, chat, 0);
    }
    b.shared.on_event(&pin(ANA, true, THEN + 1));
    b.shared.on_event(&pin(LUIS, true, THEN + 3));
    b.shared.on_event(&pin(EVA, true, THEN + 2));
    assert_eq!(pinned(&b), [LUIS, EVA, ANA]);
    b.shared.on_event(&pin(LUIS, false, THEN + 4));
    assert_eq!(pinned(&b), [EVA, ANA]);
    assert_eq!((b.chat(LUIS).pin_order, b.chat(EVA).pin_order), (None, Some(0)));
    // One whose chat comes later is there when it does.
    b.shared.on_event(&pin(GROUP, true, THEN + 9));
    assert_eq!(pinned(&b), [EVA, ANA]);
    text(&b, GROUP, "G1", 10);
    assert_eq!(pinned(&b), [GROUP, EVA, ANA]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fourth_pin_is_refused() {
    let (_dir, host, wa, fixture) = plain("pins").await;
    for chat in [ANA, LUIS, EVA, GROUP] {
        with_texts(&wa, chat, ANA, &[chat]);
    }
    for chat in [ANA, LUIS, EVA] {
        wa.set_pinned(chat, true).await.unwrap();
    }
    assert_eq!(why(wa.set_pinned(GROUP, true).await.unwrap_err()), "The limit of pinned chats is reached");
    assert!(!host.get_chat("", GROUP).unwrap().pinned && changes(&fixture).len() == 3);
    // Channels are counted apart, and one that is pinned can be so again.
    wa.set_pinned(CHANNEL, true).await.unwrap();
    wa.set_pinned("120363000000000008@newsletter", true).await.unwrap();
    assert!(wa.set_pinned("120363000000000007@newsletter", true).await.is_err());
    wa.set_pinned(EVA, true).await.unwrap();
    wa.set_pinned(LUIS, false).await.unwrap();
    wa.set_pinned(GROUP, true).await.unwrap();
    assert_eq!(host.get_chat("", GROUP).unwrap().pin_order, Some(0));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fourth_pin_from_the_phone_shows_three_and_sends_nothing() {
    let dir = Scratch::new("fourth");
    let b = bench_in(dir.path());
    let fixture = CallFixture::new().await.unwrap();
    b.shared.set_client(Some(fixture.client().clone()));
    for (n, chat) in [ANA, LUIS, EVA, GROUP].into_iter().enumerate() {
        text(&b, chat, chat, 0);
        b.shared.on_event(&pin(chat, true, THEN + n as i64));
    }
    assert_eq!(pinned(&b), [GROUP, EVA, LUIS]);
    // The phone takes the oldest away itself. If it takes another one, that
    // one makes room.
    b.shared.on_event(&pin(EVA, false, THEN + 9));
    assert_eq!(pinned(&b), [GROUP, LUIS, ANA]);
    assert!(sent(&fixture, "iq").iter().all(|iq| attr(iq, "xmlns").as_deref() != Some("w:sync:app:state")));
    fixture.shutdown().await.unwrap();
}

// Muted

/// The mutes that went out: whether, until when, and until when everybody.
fn mutes(fixture: &CallFixture) -> Vec<(Option<bool>, Option<i64>, Option<i64>)> {
    let read = |(_, value): (_, SyncActionValue)| {
        let did = value.mute_action.as_option().unwrap();
        (did.muted, did.mute_end_timestamp, did.mute_everyone_mention_end_timestamp)
    };
    changes(fixture).into_iter().map(read).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn mute_end_in_milliseconds() {
    let now = 1_700_000_000_000;
    // Whatever unit the phone gives it in.
    assert_eq!(mute_end(1_800_000_000_000, now), Some(1_800_000_000_000));
    assert_eq!(mute_end(1_800_000_000, now), Some(1_800_000_000_000));
    assert_eq!((mute_end(1_600_000_000, now), mute_end(0, now)), (None, None));
    assert_eq!((mute_end(i64::MIN + 5, now), mute_end(i64::MAX, now)), (None, Some(i64::MAX)));

    let b = bench();
    text(&b, ANA, "A1", 0);
    let end = now_ms() + HOUR;
    b.shared.on_event(&mute(ANA, true, Some(end), None, THEN));
    assert_eq!((b.chat(ANA).muted, b.chat(ANA).muted_until), (true, Some(end)));
    // One that is over by now mutes nothing.
    b.shared.on_event(&mute(ANA, true, Some(now), None, THEN + 1));
    assert_eq!((b.chat(ANA).muted, b.chat(ANA).muted_until), (false, None));

    let (_dir, host, wa, fixture) = plain("mute").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    wa.set_muted(&peer, Some(end)).await.unwrap();
    assert_eq!(host.get_chat("", &peer).unwrap().muted_until, Some(end));
    wa.set_muted(&peer, None).await.unwrap();
    assert!(!host.get_chat("", &peer).unwrap().muted);
    assert_eq!(indexes(&fixture), [["mute", &peer], ["mute", &peer]]);
    assert_eq!(mutes(&fixture), [(Some(true), Some(end), Some(0)), (Some(false), Some(0), Some(0))]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn mute_without_end_is_ignored() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    let end = now_ms() + HOUR;
    b.shared.on_event(&mute(ANA, true, Some(end), None, THEN));
    b.shared.on_event(&mute(ANA, true, None, None, THEN + 1));
    b.shared.on_event(&mute(ANA, true, Some(i64::MIN + 5), None, THEN + 1));
    assert_eq!((b.chat(ANA).muted, b.chat(ANA).muted_until), (true, Some(end)));
    b.shared.on_event(&mute(ANA, false, None, None, THEN + 2));
    b.shared.on_event(&mute(ANA, true, None, None, THEN + 3));
    assert!(!b.chat(ANA).muted);
}

#[tokio::test(flavor = "multi_thread")]
async fn minus_one_is_always() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&mute(ANA, true, Some(-1), None, THEN));
    assert_eq!((b.chat(ANA).muted, b.chat(ANA).muted_until), (true, None));

    let (_dir, host, wa, fixture) = plain("always").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    wa.set_muted(&peer, Some(0)).await.unwrap();
    let chat = host.get_chat("", &peer).unwrap();
    assert_eq!((chat.muted, chat.muted_until), (true, None));
    let sent = changes(&fixture);
    assert_eq!(sent[0].1.mute_action.as_option().unwrap().mute_end_timestamp, Some(-1));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn muting_everyone_keeps_the_chats_own_mute() {
    let (_dir, host, wa, fixture) = plain("everyone").await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    let end = now_ms() + HOUR;
    wa.set_muted(GROUP, Some(end)).await.unwrap();
    wa.mute_everyone(GROUP, Some(0)).await.unwrap();
    let state = |host: &Daemon| {
        let chat = host.get_chat("", GROUP).unwrap();
        (chat.muted, chat.muted_until, chat.everyone_muted_until)
    };
    assert_eq!(state(&host), (true, Some(end), Some(0)));
    // Nor does the chat's own take the other one away.
    wa.set_muted(GROUP, None).await.unwrap();
    assert_eq!(state(&host), (false, None, Some(0)));
    wa.mute_everyone(GROUP, None).await.unwrap();
    assert_eq!(state(&host), (false, None, None));
    let all = [
        (Some(true), Some(end), Some(0)),
        (Some(true), Some(end), Some(-1)),
        (Some(false), Some(0), Some(-1)),
        (Some(false), Some(0), Some(0)),
    ];
    assert_eq!(mutes(&fixture), all);
    assert!(wa.mute_everyone(ANA, Some(0)).await.is_err());
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_mutes_at_once_keep_each_other() {
    let (_dir, host, wa, fixture) = plain("both").await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    let end = now_ms() + HOUR;
    let (own, everyone) = tokio::join!(wa.set_muted(GROUP, Some(end)), wa.mute_everyone(GROUP, Some(0)));
    own.unwrap();
    everyone.unwrap();
    let chat = host.get_chat("", GROUP).unwrap();
    assert_eq!((chat.muted_until, chat.everyone_muted_until), (Some(end), Some(0)));
    assert_eq!(mutes(&fixture).pop(), Some((Some(true), Some(end), Some(-1))));
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn at_all_is_quiet_while_muted() {
    let b = bench();
    let calling = |people: &[&str]| {
        let mut context = wa::ContextInfo::default();
        context.non_jid_mentions = Some(1);
        context.mentioned_jid = people.iter().map(|p| p.to_string()).collect();
        let mut m = pb::ExtendedTextMessage::default();
        (m.text, m.context_info) = (Some("@all".into()), MessageField::some(context));
        let mut message = wa::Message::default();
        message.extended_text_message = MessageField::some(m);
        message
    };
    let mentioned = |id: &str, people: &[&str]| {
        b.receive(id, GROUP, ANA, None, &calling(people));
        b.message(GROUP, id).mention
    };
    assert!(mentioned("G1", &[]));
    b.shared.on_event(&mute(GROUP, false, None, Some(-1), THEN));
    assert_eq!((b.chat(GROUP).muted, b.chat(GROUP).everyone_muted_until), (false, Some(0)));
    assert!(!mentioned("G2", &[]));
    // Whoever names me as well still calls me.
    assert!(mentioned("G3", &["5555@lid"]));
    b.shared.on_event(&mute(GROUP, false, None, Some(0), THEN + 1));
    assert!(mentioned("G4", &[]));
}

// Read and unread

#[tokio::test(flavor = "multi_thread")]
async fn mark_unread_is_a_flag_not_a_count() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&read(ANA, true, Some(THEN), THEN + 1));
    b.shared.on_event(&read(ANA, false, Some(THEN), THEN + 2));
    assert_eq!((b.chat(ANA).marked_unread, b.chat(ANA).unread), (true, 0));

    let (_dir, host, wa, fixture) = plain("unread").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    wa.mark_read(&peer).await.unwrap();
    wa.shared().update_known_chat(&peer, |c| c.unread = 0);
    wa.set_unread(&peer, true).await.unwrap();
    let chat = host.get_chat("", &peer).unwrap();
    assert_eq!((chat.marked_unread, chat.unread), (true, 0));
    let (index, value) = changes(&fixture).pop().unwrap();
    assert_eq!(index, ["markChatAsRead", &peer]);
    assert_eq!(value.mark_chat_as_read_action.as_option().unwrap().read, Some(false));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_clears_the_flag_everywhere() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&read(ANA, false, None, THEN + 1));
    b.shared.on_event(&read(ANA, true, None, THEN + 2));
    assert_eq!((b.chat(ANA).marked_unread, b.chat(ANA).unread), (false, 0));

    let (_dir, host, wa, fixture) = plain("read").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    let marked = || host.get_chat("", &peer).unwrap().marked_unread;
    let told = || {
        let sent = changes(&fixture).into_iter();
        sent.filter_map(|(_, value)| value.mark_chat_as_read_action.as_option()?.read).collect::<Vec<_>>()
    };
    wa.set_unread(&peer, true).await.unwrap();
    assert!(marked());
    wa.mark_read(&peer).await.unwrap();
    until("the flag falls", || !marked()).await;
    assert_eq!(told(), [false, true]);
    // One that is not marked needs no word of its own: the receipts say it.
    wa.mark_read(&peer).await.unwrap();
    wa.set_unread(&peer, true).await.unwrap();
    wa.set_unread(&peer, false).await.unwrap();
    assert!(!marked());
    assert_eq!(told(), [false, true, false, true]);

    // Read without receipts, the other devices are told all the same.
    host.set(|s| s.privacy.read_receipts = false);
    wa.set_unread(&peer, true).await.unwrap();
    wa.mark_read(&peer).await.unwrap();
    until("the flag falls", || !marked()).await;
    assert_eq!(told().len(), 6);
    fixture.shutdown().await.unwrap();
}

/// What went out of chats that were read or marked as unread: which of the
/// two, and the messages it names.
fn reads(fixture: &CallFixture) -> Vec<(bool, Vec<String>)> {
    let read = |(_, value): (_, SyncActionValue)| {
        let did = value.mark_chat_as_read_action.as_option()?;
        let range = did.message_range.as_option()?;
        let named = range.messages.iter().filter_map(|m| m.key.as_option()?.id.clone());
        Some((did.read?, named.collect()))
    };
    changes(fixture).into_iter().filter_map(read).collect()
}

const A_WHILE: Duration = Duration::from_millis(400);

#[tokio::test(flavor = "multi_thread")]
async fn what_comes_after_a_quiet_read_stays_unread() {
    let (_dir, host, wa, fixture) = plain("quiet-new").await;
    let peer = fixture.peer().to_string();
    let secs = with_texts(&wa, &peer, &peer, &["A1"]);
    let unread = || host.get_chat("", &peer).unwrap().unread;
    let read = || {
        wa.shared().read_here(&peer, A_WHILE);
        wa.shared().store.mark_read(&peer, Timestamp::MAX, false).unwrap();
        wa.shared().update_known_chat(&peer, |c| c.unread = 0);
    };
    read();
    later(wa.shared(), "A2", &peer, &peer, secs - THEN + 5, &wa::Message::text("new"));
    until("it is told", || !reads(&fixture).is_empty()).await;
    assert_eq!(reads(&fixture), [(true, vec!["A1".to_string()])]);
    tokio::time::sleep(A_WHILE / 4).await;
    assert_eq!((unread(), wa.shared().store.unread_count(&peer).unwrap()), (1, 1));
    // Read again before it is told, the last time counts, and it is told once.
    read();
    later(wa.shared(), "A3", &peer, &peer, secs - THEN + 6, &wa::Message::text("newer"));
    read();
    until("it is told again", || reads(&fixture).len() > 1).await;
    tokio::time::sleep(A_WHILE * 2).await;
    assert_eq!(reads(&fixture)[1..], [(true, vec!["A3".to_string()])]);
    assert_eq!(unread(), 0);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_marked_as_unread_after_a_quiet_read_stays_so() {
    let (_dir, host, wa, fixture) = plain("quiet-mark").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    let marked = || host.get_chat("", &peer).unwrap().marked_unread;
    wa.shared().read_here(&peer, A_WHILE);
    wa.set_unread(&peer, true).await.unwrap();
    tokio::time::sleep(A_WHILE * 2).await;
    assert_eq!((marked(), reads(&fixture)), (true, vec![(false, vec!["A1".to_string()])]));
    // The same when it is marked while the change waits for its turn.
    wa.set_unread(&peer, false).await.unwrap();
    wa.shared().read_here(&peer, Duration::ZERO);
    wa.set_unread(&peer, true).await.unwrap();
    tokio::time::sleep(A_WHILE).await;
    assert!(marked() && !reads(&fixture).pop().unwrap().0);
    // Or on the phone.
    wa.set_unread(&peer, false).await.unwrap();
    let told = reads(&fixture).len();
    wa.shared().read_here(&peer, A_WHILE);
    wa.shared().on_event(&read(&peer, false, None, now_ms() / 1000 + 1));
    tokio::time::sleep(A_WHILE * 2).await;
    assert_eq!((marked(), reads(&fixture).len()), (true, told));
    // What the phone said before it was read here changes nothing.
    wa.shared().read_here(&peer, A_WHILE);
    wa.shared().on_event(&read(&peer, false, None, THEN));
    until("it is told", || reads(&fixture).len() > told).await;
    assert!(lock(&wa.shared().reading).is_empty());
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_quiet_read_that_cannot_be_told_waits_for_nobody() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.read_here(ANA, Duration::ZERO);
    assert_eq!(lock(&b.shared.reading).len(), 1);
    until("it is given up", || lock(&b.shared.reading).is_empty()).await;
}

#[tokio::test]
async fn an_old_read_does_not_hide_newer_messages() {
    let b = bench();
    for (id, after) in [("A1", 0), ("A2", 10), ("A3", 20)] {
        text(&b, ANA, id, after);
    }
    assert_eq!(b.chat(ANA).unread, 3);
    // The phone read it after the last one came, and had not got that one.
    b.shared.on_event(&read(ANA, true, Some(THEN + 10), THEN + 30));
    assert_eq!(b.chat(ANA).unread, 1);
    b.shared.on_event(&read(ANA, true, Some(THEN), THEN + 5));
    assert_eq!(b.chat(ANA).unread, 1);
}

// Emptied

fn picture() -> wa::Message {
    let mut picture = pb::ImageMessage::default();
    picture.jpeg_thumbnail = Some(vec![1, 2, 3]);
    picture.media_key = Some(vec![3; 32]);
    let mut m = wa::Message::default();
    m.image_message = MessageField::some(picture);
    m
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_keeps_starred() {
    for starred_too in [false, true] {
        let b = bench();
        text(&b, ANA, "A1", 0);
        text(&b, ANA, "A2", 1);
        b.shared.on_event(&unreadable("U1", ANA, ANA));
        b.shared.star(ANA, "A1", true, THEN);
        b.shared.on_event(&clear(ANA, starred_too, THEN + 1, false));
        assert_eq!(is_here(&b.host, ANA, "A1"), !starred_too);
        assert!(!is_here(&b.host, ANA, "A2") && !is_here(&b.host, ANA, "U1"));
        // The chat stays.
        assert_eq!(b.chat(ANA).unread, u32::from(!starred_too));
    }

    let (_dir, host, wa, fixture) = plain("clear").await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1", "A2"]);
    wa.shared().star(&peer, "A1", true, THEN);
    assert_eq!(
        why(wa.clear_chat(&peer, true, true).await.unwrap_err()),
        "Here a chat can only be emptied for yourself"
    );
    wa.clear_chat(&peer, false, true).await.unwrap();
    assert_eq!((is_here(&host, &peer, "A1"), is_here(&host, &peer, "A2")), (true, false));
    wa.clear_chat(&peer, false, false).await.unwrap();
    assert!(!is_here(&host, &peer, "A1") && host.get_chat("", &peer).is_some());
    // Without the starred ones, then with them, and never what the phone keeps
    // in its gallery.
    assert_eq!(indexes(&fixture), [["clearChat", &peer, "0", "0"], ["clearChat", &peer, "1", "0"]]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn history_does_not_refill_a_cleared_chat() {
    let old = |id: &str, after: i64| stored(id, false, (THEN + after) as u64, Some(wa::Message::text("old")));
    let starred = |id: &str, after: i64| {
        let mut kept = old(id, after);
        kept.starred = Some(true);
        kept
    };
    for starred_too in [false, true] {
        let b = bench();
        text(&b, ANA, "A9", 90);
        b.shared.on_event(&clear(ANA, starred_too, THEN + 90, false));
        let page = vec![old("A9", 90), old("A3", 30), starred("A2", 20), old("A1", 10)];
        let filed = b.shared.on_conversation(&conversation(ANA, page), true);
        let here = ["A1", "A2", "A3", "A9"].map(|id| is_here(&b.host, ANA, id));
        // The starred ones come back only where they were left.
        assert_eq!(here, [false, !starred_too, false, false]);
        // Nobody goes on asking for more of it.
        assert_eq!(filed.more, Some(false));
    }
    // Emptied but for them after it was deleted, it has those since then.
    let b = bench();
    text(&b, ANA, "A9", 10);
    b.shared.on_event(&delete(ANA, THEN + 10));
    b.shared.on_event(&clear(ANA, false, THEN + 90, false));
    let page = vec![starred("A3", 80), starred("A2", 10), starred("A1", 0)];
    b.shared.on_conversation(&conversation(ANA, page), true);
    assert_eq!(["A1", "A2", "A3"].map(|id| is_here(&b.host, ANA, id)), [false, false, true]);
    // The same in the first sync, whichever comes first.
    let b = bench();
    b.shared.on_event(&clear(LUIS, true, THEN + 50, true));
    let page = vec![old("L2", 60), old("L1", 40)];
    b.shared.on_conversation(&conversation(LUIS, page), false);
    assert_eq!((is_here(&b.host, LUIS, "L1"), is_here(&b.host, LUIS, "L2")), (false, true));
}

#[tokio::test]
async fn newer_messages_stay() {
    let b = bench();
    for (id, after) in [("A1", 0), ("A2", 10), ("A3", 11)] {
        text(&b, ANA, id, after);
    }
    b.shared.on_event(&clear(ANA, true, THEN + 10, false));
    assert_eq!(["A1", "A2", "A3"].map(|id| is_here(&b.host, ANA, id)), [false, false, true]);
    assert_eq!(b.chat(ANA).unread, 1);
    // Of the last second only those the phone names went.
    let mut last = upto(THEN + 20);
    let mut named = action::SyncActionMessage::default();
    let mut key = wa::MessageKey::default();
    key.id = Some("B1".into());
    named.key = MessageField::some(key);
    last.messages = vec![named];
    let reach = Reach::of(Some(&last)).unwrap();
    let ms = (THEN + 20) * 1000;
    assert!(reach.covers("B1", ms, false) && !reach.covers("B2", ms, false) && reach.covers("B2", ms - 1000, false));
    assert!(reach.covers("line", ms, true) && !reach.covers("line", ms + 1000, true));
    // Times that are none do no harm.
    assert_eq!(Reach::of(Some(&upto(i64::MIN + 5))), None);
    assert_eq!(Reach::of(Some(&upto(i64::MAX))).unwrap().end(), i64::MAX);
}

/// Something that came now and cannot be read, of the made-up peer.
fn unreadable_now(wa: &Whatsapp, id: &str, peer: &str) {
    let Event::UndecryptableMessage(mut u) = unreadable(id, peer, peer) else { unreachable!() };
    Arc::get_mut(&mut u.info).unwrap().timestamp = moment(now_ms() / 1000);
    wa.shared().on_event(&Event::UndecryptableMessage(u));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_emptied_here_is_all_that_was_there() {
    let (_dir, host, wa, fixture) = plain("all").await;
    let peer = fixture.peer().to_string();
    let call = |id: &str| {
        let call = Content::Call { video: false, missed: false, duration_ms: None, result: None };
        wa.shared().notice(&peer, id, now_ms(), false, call);
    };
    let ranges = || {
        let range = |(_, value): (_, SyncActionValue)| {
            let cleared = value.clear_chat_action.as_option().and_then(|did| did.message_range.as_option());
            let deleted = value.delete_chat_action.as_option().and_then(|did| did.message_range.as_option());
            let range = cleared.or(deleted)?;
            let ids = range.messages.iter().filter_map(|m| m.key.as_option()?.id.clone()).collect::<Vec<_>>();
            Some((ids, range.last_system_message_timestamp.is_some()))
        };
        changes(&fixture).into_iter().filter_map(range).collect::<Vec<_>>()
    };
    // The last thing in it is a call.
    with_texts(&wa, &peer, &peer, &["A1"]);
    call("call-1");
    wa.clear_chat(&peer, false, false).await.unwrap();
    assert!(lock(&host.messages).is_empty() && host.get_chat("", &peer).is_some());
    assert_eq!(ranges(), [(vec!["A1".to_string()], true)]);
    // Or something nobody can read here.
    with_texts(&wa, &peer, &peer, &["A2"]);
    unreadable_now(&wa, "U1", &peer);
    wa.clear_chat(&peer, false, false).await.unwrap();
    assert!(lock(&host.messages).is_empty());
    assert_eq!(ranges()[1].0, ["U1"]);
    // The same for a chat that is deleted, which is pinned no more.
    with_texts(&wa, &peer, &peer, &["A3"]);
    wa.set_pinned(&peer, true).await.unwrap();
    unreadable_now(&wa, "U2", &peer);
    call("call-2");
    wa.delete_chat(&peer).await.unwrap();
    assert!(host.get_chat("", &peer).is_none() && lock(&host.messages).is_empty());
    assert_eq!(ranges()[2].0, ["U2"]);
    assert!(wa.shared().store.pinned_chats().unwrap().is_empty());

    // What comes while the network is asked was not there.
    let secs = with_texts(&wa, &peer, &peer, &["A4"]);
    let reach = wa.shared().everything(&peer).unwrap();
    later(wa.shared(), "A5", &peer, &peer, secs - THEN, &wa::Message::text("just now"));
    wa.shared().deleted(&peer, &reach, now_ms());
    assert_eq!((is_here(&host, &peer, "A4"), is_here(&host, &peer, "A5")), (false, true));
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn what_cannot_be_read_keeps_its_key_when_it_is_deleted() {
    let b = bench();
    b.shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    b.shared.on_event(&unreadable("U1", ANA_LID, ANA_LID));
    let named = || {
        let range = appstate::range(&b.shared, ANA).unwrap().unwrap();
        range.messages[0].key.as_option().unwrap().remote_jid.clone().unwrap()
    };
    assert_eq!(named(), ANA_LID);
    later(&b.shared, "D1", ANA_LID, ANA_LID, 10, &protocol(Type::REVOKE, "U1", None));
    assert_eq!((b.message(ANA, "U1").content, named().as_str()), (Content::Deleted, ANA_LID));
}

#[tokio::test]
async fn a_cleared_chat_leaves_no_proto() {
    let dir = Scratch::new("cleared");
    let b = bench_in(dir.path());
    b.receive("P1", ANA, ANA, None, &crate::outgoing::with_secret(picture(), [7; 32]));
    b.shared.reaction(ANA, "P1", ANA, "👍", 1);
    let file = dir.path().join("picture.jpg");
    let elsewhere = Scratch::new("elsewhere");
    let saved = elsewhere.path().join("saved.jpg");
    for path in [&file, &saved] {
        std::fs::write(path, b"x").unwrap();
    }
    b.shared.set_file(ANA, "P1", "P1", &file.to_string_lossy());
    let preview = b.shared.preview_file(ANA, "P1");
    assert!(preview.exists());
    let call = Content::Call { video: false, missed: false, duration_ms: None, result: None };
    b.shared.notice(ANA, "call-1", (THEN + 1) * 1000, false, call);
    b.shared.on_event(&clear(ANA, true, THEN + 1, false));
    assert!(!file.exists() && !preview.exists() && saved.exists());
    let entry = b.shared.store.entry(ANA, "P1").unwrap().unwrap();
    assert_eq!((entry.proto, entry.secret, entry.gone), (None, None, true));
    assert!(b.shared.store.reactions(ANA, "P1").unwrap().is_empty());
    assert!(lock(&b.host.messages).is_empty() && b.host.get_chat("", ANA).is_some());
    // The server repeats it: it is not taken for a new one.
    b.receive("P1", ANA, ANA, None, &picture());
    assert!(!is_here(&b.host, ANA, "P1") && b.chat(ANA).unread == 0);
}

// Deleted

#[tokio::test]
async fn delete_from_the_phone_keeps_newer_messages() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    text(&b, ANA, "A2", 20);
    b.shared.on_event(&delete(ANA, THEN + 10));
    assert_eq!((is_here(&b.host, ANA, "A1"), is_here(&b.host, ANA, "A2")), (false, true));
    assert_eq!(b.chat(ANA).unread, 1);
    b.shared.on_event(&delete(ANA, THEN + 20));
    assert!(b.host.get_chat("", ANA).is_none());
    assert!(b.shared.store.message(ANA, "A2").unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_group_leaves_it_first() {
    let is_leave = |iq: &Node| iq.children().is_some_and(|c| c.iter().any(|n| n.tag == "leave"));
    let (_dir, host, wa, fixture) = account("delete", move |iq| is_leave(iq).then(result)).await;
    let peer = fixture.peer().to_string();
    with_texts(&wa, &peer, &peer, &["A1"]);
    with_texts(&wa, GROUP, ANA, &["G1"]);
    wa.delete_chat(&peer).await.unwrap();
    assert!(host.get_chat("", &peer).is_none() && !sent(&fixture, "iq").iter().any(is_leave));
    wa.delete_chat(GROUP).await.unwrap();
    assert!(host.get_chat("", GROUP).is_none());
    let asked = sent(&fixture, "iq");
    let left = asked.iter().position(is_leave).unwrap();
    let last = asked.iter().rposition(|iq| patch(iq).is_some()).unwrap();
    assert!(left < last);
    assert_eq!(indexes(&fixture), [["deleteChat", &peer, "0"], ["deleteChat", GROUP, "0"]]);
    // Nothing is left twice.
    wa.shared().update_chat(GROUP, |_| {});
    assert_eq!(host.get_chat("", GROUP).unwrap().closed.unwrap().reason, "not_member");
    wa.delete_chat(GROUP).await.unwrap();
    assert_eq!(sent(&fixture, "iq").iter().filter(|iq| is_leave(iq)).count(), 1);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_deleted_chat_comes_back_with_a_new_message() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    b.shared.on_event(&pin(ANA, true, THEN + 1));
    b.shared.on_event(&delete(ANA, THEN));
    assert!(b.host.get_chat("", ANA).is_none());
    // Neither a late copy nor an old page brings it back.
    text(&b, ANA, "A1", 0);
    let mut old = stored("A0", false, (THEN - 10) as u64, Some(wa::Message::text("old")));
    old.starred = Some(true);
    b.shared.on_conversation(&conversation(ANA, vec![old]), false);
    assert!(!is_here(&b.host, ANA, "A1") && !is_here(&b.host, ANA, "A0"));
    text(&b, ANA, "A2", 100);
    let chat = b.chat(ANA);
    assert_eq!((chat.unread, chat.pinned, chat.archived), (1, false, false));
    assert_eq!(lock(&b.host.messages).len(), 1);
}

// Groups that are left

#[tokio::test(flavor = "multi_thread")]
async fn leaving_keeps_the_history() {
    let answer = |iq: &Node| iq.children()?.iter().any(|n| n.tag == "leave").then(result);
    let (_dir, host, wa, fixture) = account("leave", answer).await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    wa.leave_chat(GROUP, false).await.unwrap();
    let chat = host.get_chat("", GROUP).unwrap();
    assert_eq!((chat.membership, chat.closed.unwrap().reason.as_str()), (Membership::Left, "not_member"));
    assert!(is_here(&host, GROUP, "G1"));
    let lines = || {
        let messages = lock(&host.messages);
        let lines = messages.values().filter_map(|m| match &m.content {
            Content::Service(line) => Some((line.kind.clone(), line.text.clone())),
            _ => None,
        });
        lines.collect::<Vec<_>>()
    };
    assert_eq!(lines(), [("left".to_string(), "You left the group".to_string())]);
    // The word of the network about it adds no other one.
    let me = wa.shared().me().pn.unwrap();
    let gone = GroupNotificationAction::remove().participants(vec![person(&me)]).build();
    wa.shared().on_event(&in_group("N1", &me, gone));
    assert_eq!((lines().len(), lock(&host.messages).len()), (1, 2));
    assert!(wa.leave_chat(ANA, false).await.is_err());
    fixture.shutdown().await.unwrap();

    // Left from the phone, it has its line too.
    let b = bench();
    text(&b, GROUP, "G1", 0);
    let gone = GroupNotificationAction::remove().participants(vec![person("5555@lid")]).build();
    b.shared.on_event(&in_group("N1", ME_PN, gone));
    assert_eq!(b.chat(GROUP).membership, Membership::Left);
    assert!(matches!(b.message(GROUP, "notice-N1-0").content, Content::Service(line) if line.kind == "left"));
}

#[tokio::test(flavor = "multi_thread")]
async fn not_a_member_counts_as_left() {
    for (code, done) in [("403", true), ("404", true), ("500", false)] {
        let answer = move |iq: &Node| iq.children()?.iter().any(|n| n.tag == "leave").then(|| refusal(code));
        let (_dir, host, wa, fixture) = account(&format!("outside-{code}"), answer).await;
        with_texts(&wa, GROUP, ANA, &["G1"]);
        let left = wa.leave_chat(GROUP, true).await;
        assert_eq!(host.get_chat("", GROUP).is_none(), done, "{code}");
        if !done {
            // It stops there: nothing is deleted.
            assert_eq!(why(left.unwrap_err()), "Couldn't exit group.");
            assert!(is_here(&host, GROUP, "G1") && changes(&fixture).is_empty());
            assert_eq!(host.get_chat("", GROUP).unwrap().membership, Membership::Member);
        }
        fixture.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn removed_by_an_admin() {
    let b = bench();
    text(&b, GROUP, "G1", 0);
    let of = |who: &str| GroupNotificationAction::remove().participants(vec![person(who)]).build();
    // Somebody else, first.
    b.shared.on_event(&in_group("N1", ANA, of(LUIS)));
    assert_eq!(b.chat(GROUP).membership, Membership::Member);
    b.shared.on_event(&in_group("N2", ANA, of(ME_PN)));
    let chat = b.chat(GROUP);
    assert_eq!((chat.membership, chat.closed.unwrap().reason.as_str()), (Membership::Removed, "not_member"));
    assert!(is_here(&b.host, GROUP, "notice-N2-0"));
    let back = GroupNotificationAction::add().participants(vec![person(ME_PN)]).build();
    b.shared.on_event(&in_group("N3", ANA, back));
    assert_eq!((b.chat(GROUP).membership, b.chat(GROUP).closed), (Membership::Member, None));
}

// Blocked and reported

#[tokio::test(flavor = "multi_thread")]
async fn block_closes_the_composer() {
    let blocks = |iq: &Node| (attr(iq, "xmlns").as_deref() == Some("blocklist")).then(result);
    let (_dir, host, wa, fixture) = account("block", blocks).await;
    let phone = fixture.cache_peer_phone("34600111222").await.to_string();
    with_texts(&wa, &phone, &phone, &["A1"]);
    wa.set_blocked(&phone, true).await.unwrap();
    let chat = host.get_chat("", &phone).unwrap();
    let closed = chat.closed.unwrap();
    assert_eq!((chat.blocked, closed.reason.as_str(), closed.remedy.as_deref()), (true, "blocked", Some("unblock")));
    wa.set_blocked(&phone, false).await.unwrap();
    // The library asks for the whole list by itself too, which has no action.
    let asked = sent(&fixture, "iq").into_iter().filter(|iq| attr(iq, "xmlns").as_deref() == Some("blocklist"));
    let did: Vec<_> = asked.filter_map(|iq| attr(iq.children()?.first()?, "action")).collect();
    assert_eq!(did, ["block", "unblock"]);
    let chat = host.get_chat("", &phone).unwrap();
    assert!(!chat.blocked && chat.closed.is_none());
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_from_the_phone_replaces_ours() {
    let list = |iq: &Node| {
        (attr(iq, "xmlns").as_deref() == Some("blocklist")).then(|| {
            let item = NodeBuilder::new("item").attr("jid", LUIS.to_string()).build();
            result().children([NodeBuilder::new("list").children([item]).build()])
        })
    };
    let (_dir, host, wa, fixture) = account("blocked", list).await;
    for chat in [ANA, LUIS] {
        with_texts(&wa, chat, chat, &[chat]);
    }
    wa.shared().blocked(ANA, true);
    let blocked = |chat: &str| host.get_chat("", chat).unwrap().blocked;
    assert_eq!((blocked(ANA), blocked(LUIS)), (true, false));
    // It is asked for when a chat with a person opens.
    wa.watch(Some(ANA)).await;
    until("the list comes", || !blocked(ANA) && blocked(LUIS)).await;
    // And not again right after.
    let asked = *lock(&wa.shared().blocked_asked);
    wa.watch(Some(LUIS)).await;
    assert_eq!(*lock(&wa.shared().blocked_asked), asked);
    fixture.shutdown().await.unwrap();
}

/// The reports that went out: how, and what each one names.
fn reports(fixture: &CallFixture) -> Vec<(Node, Node)> {
    let asked = sent(fixture, "iq").into_iter().filter(|iq| attr(iq, "xmlns").as_deref() == Some("spam"));
    let list = |iq: Node| iq.children().unwrap()[0].clone();
    asked.map(list).map(|list| (list.clone(), list.children().unwrap()[0].clone())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn report_uses_received_messages_only() {
    let spam = |iq: &Node| (attr(iq, "xmlns").as_deref() == Some("spam")).then(result);
    let (_dir, _, wa, fixture) = account("report", spam).await;
    let peer = fixture.peer().to_string();
    let secs = now_ms() / 1000 - 60;
    later(wa.shared(), "M1", &peer, ME_PN, secs - THEN, &wa::Message::text("mine"));
    let e = wa.report(&peer, &[], None, None).await.unwrap_err();
    assert_eq!(why(e), "There is no received message to report yet");
    assert!(reports(&fixture).is_empty());
    with_texts(&wa, &peer, &peer, &["A1", "A2", "A3", "A4", "A5", "A6"]);
    assert!(wa.report(&peer, &[], None, None).await.unwrap().done);
    let sent = reports(&fixture);
    let ids: Vec<_> = sent.iter().map(|(_, message)| attr(message, "id").unwrap()).collect();
    assert_eq!(ids, ["A6", "A5", "A4", "A3", "A2"]);
    assert_eq!(attr(&sent[0].0, "spam_flow").as_deref(), Some("ContactInfo"));
    assert_eq!(attr(&sent[4].1, "t"), Some((secs + 1).to_string()));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_report_names_the_group() {
    let spam = |iq: &Node| (attr(iq, "xmlns").as_deref() == Some("spam")).then(result);
    let (_dir, _, wa, fixture) = account("report-group", spam).await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    wa.shared().store.set_group(GROUP, Some("Family"), None).unwrap();
    assert!(wa.report(GROUP, &[], None, None).await.unwrap().done);
    let (list, message) = reports(&fixture).remove(0);
    assert_eq!(attr(&list, "spam_flow").as_deref(), Some("GroupInfoReport"));
    assert_eq!((attr(&list, "jid").as_deref(), attr(&list, "subject").as_deref()), (Some(GROUP), Some("Family")));
    assert_eq!(attr(&message, "participant").as_deref(), Some(ANA));
    fixture.shutdown().await.unwrap();
}

// Who is there, and who does what

#[tokio::test]
async fn presence_reaches_the_header() {
    let b = bench();
    text(&b, ANA, "A1", 0);
    let came = |who: &str, status, seen: Option<i64>| {
        let u = said::PresenceUpdate::builder().from(who.parse().unwrap()).status(status);
        Event::Presence(u.maybe_last_seen(seen.map(moment)).build())
    };
    // Of somebody whose chat is not open nothing is told.
    b.shared.on_event(&came(ANA, PresenceStatus::Available, None));
    assert!(lock(&b.host.headers).is_empty());
    *lock(&b.shared.watched) = Some(ANA.into());
    b.shared.on_event(&came(ANA, PresenceStatus::Available, None));
    b.shared.on_event(&came(ANA, PresenceStatus::Unavailable, Some(THEN)));
    b.shared.on_event(&came(ANA, PresenceStatus::Unavailable, None));
    b.shared.on_event(&came(LUIS, PresenceStatus::Available, None));
    let told: Vec<_> = lock(&b.host.headers).iter().map(|h| h.presence.clone().unwrap()).collect();
    let presence = |online, last_seen, about: Option<&str>| Presence {
        online: Some(online),
        last_seen,
        about: about.map(str::to_string),
    };
    let hidden = presence(false, None, Some("hidden"));
    assert_eq!(told, [presence(true, None, None), presence(false, Some(THEN * 1000), None), hidden]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_chat_is_watched() {
    let (_dir, host, wa, fixture) = connected("watch").await;
    let asked = || {
        let presences = sent(&fixture, "presence").into_iter();
        presences.filter_map(|n| Some((attr(&n, "type")?, attr(&n, "to")?))).collect::<Vec<_>>()
    };
    let ask = |what: &str, who: &str| (what.to_string(), who.to_string());
    wa.watch(Some(ANA)).await;
    until("the first is asked for", || asked().len() == 1).await;
    wa.watch(Some(LUIS)).await;
    wa.watch(Some(LUIS)).await;
    let both = [ask("subscribe", ANA), ask("unsubscribe", ANA), ask("subscribe", LUIS)];
    assert_eq!(asked(), both);
    // A group has nobody to ask for, only how many they are.
    wa.shared().store.set_group(GROUP, Some("Us"), Some(7)).unwrap();
    wa.watch(Some(GROUP)).await;
    assert_eq!(asked()[3..], [ask("unsubscribe", LUIS)]);
    let header = lock(&host.headers).pop().unwrap();
    assert_eq!((header.chat.as_str(), header.members, header.presence), (GROUP, Some(7), None));
    wa.watch(None).await;
    // Who is not shown does not get to see others.
    host.set(|s| s.privacy.online = false);
    wa.watch(Some(ANA)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(asked().len(), 4);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn two_people_type_in_a_group() {
    let b = bench();
    for (id, who) in [("G1", ANA), ("G2", LUIS)] {
        b.receive(id, GROUP, who, None, &wa::Message::text(id));
    }
    lock(&b.host.activity).clear();
    let doing = |who: &str, what| b.shared.doing(GROUP, who, what);
    doing(ANA, ChatActivity::Typing);
    doing(LUIS, ChatActivity::Typing);
    let people = |list: &[Activity]| list.iter().map(|a| (a.user.clone(), a.kind.clone())).collect::<Vec<_>>();
    let typing = |who: &str| (who.to_string(), "typing".to_string());
    let told = |b: &Bench| lock(&b.host.activity).last().map(|list| people(list)).unwrap();
    assert_eq!(told(&b), [typing(ANA), typing(LUIS)]);
    doing(ANA, ChatActivity::Idle);
    assert_eq!(told(&b), [typing(LUIS)]);
    doing(LUIS, ChatActivity::Idle);
    assert!(told(&b).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn recording_is_told_apart() {
    let b = bench();
    b.receive("G1", GROUP, ANA, None, &wa::Message::text("hi"));
    b.shared.doing(GROUP, ANA, ChatActivity::Typing);
    b.shared.doing(GROUP, LUIS, ChatActivity::RecordingAudio);
    let kinds: Vec<_> = lock(&b.host.activity).last().unwrap().iter().map(|a| a.kind.clone()).collect();
    assert_eq!(kinds, ["typing", "recording_voice"]);

    // Told again and again from here, it goes out once in a while.
    let (_dir, _, wa, fixture) = connected("doing").await;
    for _ in 0..3 {
        wa.set_typing(ANA, true).await.unwrap();
    }
    wa.set_recording(ANA, true).await.unwrap();
    wa.set_recording(ANA, true).await.unwrap();
    assert_eq!(sent(&fixture, "chatstate").len(), 2);
    let long_ago = Instant::now().checked_sub(Duration::from_secs(11)).unwrap();
    lock(&wa.shared().told_doing).as_mut().unwrap().2 = long_ago;
    wa.set_recording(ANA, true).await.unwrap();
    wa.set_recording(ANA, false).await.unwrap();
    assert_eq!(sent(&fixture, "chatstate").len(), 4);
    fixture.shutdown().await.unwrap();
}

// Messages that are deleted

/// How each deletion that went out was marked, and what it deletes.
fn revoked(fixture: &CallFixture) -> Vec<String> {
    sent(fixture, "message").iter().filter_map(|n| attr(n, "edit")).collect()
}

fn admin(shared: &Shared, chat: &str) {
    let admin = |group: &mut crate::store::GroupRow| group.role = Some(MemberRole::Admin);
    shared.store.change_group(chat, admin).unwrap();
    shared.redescribe(chat);
}

#[tokio::test(flavor = "multi_thread")]
async fn own_message_is_revoked() {
    let (_dir, host, wa, fixture) = connected("revoke-own").await;
    let peer = fixture.peer().to_string();
    let secs = now_ms() / 1000 - 60;
    for id in ["M1", "M2"] {
        later(wa.shared(), id, &peer, ME_PN, secs - THEN, &wa::Message::text("mine"));
    }
    with_texts(&wa, &peer, &peer, &["A1"]);
    // What cannot go does not keep the others.
    let e = wa.delete_messages(&peer, &["M1".into(), "A1".into(), "M2".into()], true).await.unwrap_err();
    assert_eq!(why(e), "Only your own messages can be deleted for everyone");
    let gone = ["M1", "A1", "M2"].map(|id| host.get_message("", &peer, id).unwrap().content == Content::Deleted);
    assert_eq!((gone, revoked(&fixture)), ([true, false, true], vec!["7".to_string(), "7".to_string()]));
    let m = host.get_message("", &peer, "M1").unwrap();
    assert_eq!((m.note, m.deleted_by), (None, None));
    assert!(wa.shared().store.entry(&peer, "M1").unwrap().unwrap().proto.is_none());
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_revokes_somebody_elses() {
    // Who is not known to be an admin cannot.
    let (_dir, _, wa, fixture) = connected("revoke-member").await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    assert_eq!(why(wa.delete_message(GROUP, "G1").await.unwrap_err()), texts::NOT_MINE);
    fixture.shutdown().await.unwrap();

    let node = |tag: &'static str, inside: Node| NodeBuilder::new(tag).children([inside]);
    let group = move |iq: &Node| match attr(iq, "xmlns")?.as_str() {
        "w:g2" => {
            let person = |p: &str| NodeBuilder::new("participant").attr("jid", p.to_string());
            let me = person("111111111111111@lid").attr("type", "admin".to_string());
            let people = [me.build(), person("333333333333333@lid").build()];
            let group = NodeBuilder::new("group").attr("id", GROUP.to_string()).attr("subject", "Us".to_string());
            Some(result().children([group.attr("addressing_mode", "lid".to_string()).children(people).build()]))
        }
        // The account has no other device to write to.
        "usync" => {
            let first = NodeBuilder::new("device").attr("id", "1").build();
            let devices = node("devices", node("device-list", first).build()).build();
            let me = node("user", devices).attr("jid", "111111111111111@lid").build();
            Some(node("iq", node("usync", node("list", me).build()).build()).attr("type", "result"))
        }
        _ => None,
    };
    let (_dir, host, wa, fixture) = account("revoke-admin", group).await;
    with_texts(&wa, GROUP, ANA, &["G1"]);
    let may = || host.get_chat("", GROUP).unwrap().caps.unwrap().iter().any(|c| c == cap::MSG_DELETE_OTHERS);
    until("the group says who is an admin", may).await;
    wa.delete_messages(GROUP, &["G1".into()], true).await.unwrap();
    let m = host.get_message("", GROUP, "G1").unwrap();
    assert_eq!((m.content, m.note.as_deref()), (Content::Deleted, Some(texts::BY_ADMIN)));
    assert_eq!(revoked(&fixture), ["8"]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_is_checked() {
    let (_dir, host, wa, fixture) = connected("revoke-late").await;
    let peer = fixture.peer().to_string();
    let long_ago = now_ms() / 1000 - 61 * 3600;
    later(wa.shared(), "M1", &peer, ME_PN, long_ago - THEN, &wa::Message::text("mine"));
    later(wa.shared(), "G1", GROUP, ANA, long_ago - THEN, &wa::Message::text("hers"));
    admin(wa.shared(), GROUP);
    for (chat, id) in [(peer.as_str(), "M1"), (GROUP, "G1")] {
        let e = wa.delete_messages(chat, &[id.into()], true).await.unwrap_err();
        assert_eq!(why(e), "Messages can only be deleted for everyone during 2 days and 12 hours");
        assert_ne!(host.get_message("", chat, id).unwrap().content, Content::Deleted);
    }
    assert!(revoked(&fixture).is_empty());
    fixture.shutdown().await.unwrap();
}

/// Files a better copy of a picture under it.
fn better_copy(shared: &Shared, chat: &str, sender: &str, of: &str, id: &str, secs: i64) {
    let whole = shared.store.entry(chat, of).unwrap().unwrap();
    let link = Some(Link::Copy(MediaQuality::Hd));
    let part = Entry { id: id.into(), sender: sender.into(), ts: secs * 1000, parent: Some(of.into()), link, ..whole };
    assert_eq!(shared.store.add(&[part]).unwrap(), [true]);
}

#[tokio::test(flavor = "multi_thread")]
async fn hd_children_go_with_the_parent() {
    let (_dir, host, wa, fixture) = connected("revoke-hd").await;
    let peer = fixture.peer().to_string();
    let secs = now_ms() / 1000 - 60;
    later(wa.shared(), "P1", &peer, ME_PN, secs - THEN, &picture());
    better_copy(wa.shared(), &peer, ME_PN, "P1", "P1-hd", secs);
    wa.delete_messages(&peer, &["P1".into()], true).await.unwrap();
    assert_eq!(revoked(&fixture), ["7", "7"]);
    assert_eq!(host.get_message("", &peer, "P1").unwrap().content, Content::Deleted);
    for id in ["P1", "P1-hd"] {
        let entry = wa.shared().store.entry(&peer, id).unwrap().unwrap();
        assert!(entry.gone && entry.proto.is_none(), "{id}");
    }
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_for_me_sends_seconds() {
    let (_dir, host, wa, fixture) = plain("for-me").await;
    let peer = fixture.peer().to_string();
    let secs = with_texts(&wa, &peer, &peer, &["A1"]);
    later(wa.shared(), "P1", &peer, ME_PN, secs - THEN, &picture());
    better_copy(wa.shared(), &peer, ME_PN, "P1", "P1-hd", secs);
    with_texts(&wa, GROUP, ANA, &["G1"]);
    wa.shared().line(&peer, "notice-1", secs * 1000, Content::Notice { body: "a line".into() });
    host.upsert_message(Message { chat: peer.clone(), id: "local-7".into(), ..Message::default() }, false);

    let all = ["A1", "P1", "notice-1", "local-7"].map(str::to_string);
    wa.delete_messages(&peer, &all, false).await.unwrap();
    wa.delete_messages(GROUP, &["G1".into()], false).await.unwrap();
    assert!(lock(&host.messages).is_empty());
    assert_eq!(host.get_chat("", &peer).unwrap().unread, 0);
    // Each with its copies, and nothing of what only this device had.
    let index = |chat: &str, id: &str, me: &str, who: &str| {
        ["deleteMessageForMe", chat, id, me, who].map(str::to_string).to_vec()
    };
    let expected = [
        index(&peer, "A1", "0", "0"),
        index(&peer, "P1-hd", "1", "0"),
        index(&peer, "P1", "1", "0"),
        index(GROUP, "G1", "0", ANA),
    ];
    assert_eq!(indexes(&fixture), expected);
    for (_, value) in changes(&fixture) {
        let did = value.delete_message_for_me_action.as_option().unwrap();
        assert_eq!((did.message_timestamp, did.delete_media), (Some(secs), Some(false)));
    }
    // It does not come back when the server repeats it.
    later(wa.shared(), "A1", &peer, &peer, secs - THEN, &wa::Message::text("A1"));
    assert!(!is_here(&host, &peer, "A1"));
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_phones_deletion_removes_the_row() {
    let dir = Scratch::new("for-me-phone");
    let b = bench_in(dir.path());
    b.receive("P1", ANA, ANA, None, &picture());
    better_copy(&b.shared, ANA, ANA, "P1", "P1-hd", THEN);
    text(&b, ANA, "A1", 1);
    // One copy of a picture, which goes on without it.
    b.shared.on_event(&deleted_for_me(ANA, "P1-hd"));
    assert!(is_here(&b.host, ANA, "P1"));
    b.shared.on_event(&deleted_for_me(ANA, "P1"));
    assert!(!is_here(&b.host, ANA, "P1") && is_here(&b.host, ANA, "A1"));
    assert_eq!(b.chat(ANA).unread, 1);
    for id in ["P1", "P1-hd"] {
        assert!(b.shared.store.entry(ANA, id).unwrap().unwrap().proto.is_none(), "{id}");
    }
    assert!(!b.shared.preview_file(ANA, "P1").exists());
}

#[tokio::test]
async fn an_admins_deletion_says_so() {
    let b = bench();
    b.shared.learn_names(LUIS, Some("Luis"), None);
    for id in ["G1", "G2"] {
        b.receive(id, GROUP, ANA, None, &wa::Message::text("hers"));
    }
    let mut info = envelope("D1", GROUP, LUIS, None);
    info.edit = whatsapp_rust::types::message::EditAttribute::AdminRevoke;
    b.shared.on_message(&protocol(Type::REVOKE, "G1", None), &info, None);
    let m = b.message(GROUP, "G1");
    // The name has a place of its own.
    assert_eq!((m.content, m.note.as_deref()), (Content::Deleted, Some("This message was deleted by an admin")));
    assert_eq!(m.deleted_by.as_deref(), Some("Luis"));
    assert_eq!(b.shared.store.gone_by(GROUP, "G1").as_deref(), Some(LUIS));
    // Her own deletion says nothing of anybody.
    b.receive("D2", GROUP, ANA, None, &protocol(Type::REVOKE, "G2", None));
    let m = b.message(GROUP, "G2");
    assert_eq!((m.content, m.note, m.deleted_by), (Content::Deleted, None, None));
    // One that came before the message is the same.
    let mut info = envelope("D3", GROUP, LUIS, None);
    info.edit = whatsapp_rust::types::message::EditAttribute::AdminRevoke;
    b.shared.on_message(&protocol(Type::REVOKE, "G3", None), &info, None);
    b.receive("G3", GROUP, ANA, None, &wa::Message::text("late"));
    assert_eq!(b.message(GROUP, "G3").deleted_by.as_deref(), Some("Luis"));
    assert!(!is_here(&b.host, GROUP, "D1") && b.host.get_chat("", ANA_LID).is_none());
}
