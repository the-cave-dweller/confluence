//! Calls against the library's made-up server: a real client, in memory. There
//! is no relay, so no media ever comes.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use confluence_core::model::*;
use whatsapp_rust::NodeBuilder;
use whatsapp_rust::prelude::*;
use whatsapp_rust::test_support::CallFixture;
use whatsapp_rust::wacore::types::events::Subscription;
use whatsapp_rust::wacore_binary::Node;

use super::sound::tests::{devices, has_elements};
use super::sound::{Devices, SoundTiming};
use super::state::Timing;
use super::{Calls, End, NO_MICROPHONE, NOT_ANSWERED, NOT_PLACED};
use crate::shared::lock;
use crate::tests::{Bench, bench_with};

const TONE: &str = "audiotestsrc is-live=true wave=sine freq=440";

struct Line {
    fixture: Arc<CallFixture>,
    bench: Bench,
    _events: Subscription,
}

/// Passes on what a session passes on.
struct Forward(Arc<crate::shared::Shared>);

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        if matches!(&*event, Event::IncomingCall(_) | Event::MissedCall(_) | Event::CallEndedElsewhere(_)) {
            self.0.calls.clone().on_event(&self.0, event);
        }
    }
}

fn short() -> Timing {
    Timing {
        busy_grace: Duration::from_millis(300),
        first_media: Duration::from_millis(1500),
        settle: Duration::from_millis(200),
        look: Duration::from_millis(50),
        ..Timing::default()
    }
}

async fn line(timing: Timing, devices: Devices) -> Line {
    let fixture = Arc::new(CallFixture::new().await.unwrap());
    let bench = bench_with(Default::default(), Calls::with(timing, devices));
    bench.shared.set_client(Some(fixture.client().clone()));
    let events = fixture.client().subscribe_handler(Arc::new(Forward(bench.shared.clone())));
    Line { fixture, bench, _events: events }
}

/// A line whose sound works, or `None` where GStreamer is not installed.
async fn sound_line() -> Option<Line> {
    if !has_elements(TONE, true).await {
        return None;
    }
    Some(line(short(), devices(TONE)).await)
}

impl Line {
    fn chat(&self) -> String {
        self.fixture.peer().to_string()
    }

    async fn act(&self, action: CallAction) -> anyhow::Result<Option<String>> {
        self.bench.shared.calls.clone().act(&self.bench.shared, action).await
    }

    fn start(&self) -> CallAction {
        CallAction::Start { chat: self.chat(), video: false }
    }

    async fn place(&self) -> String {
        let offer = async { self.fixture.next_offer().await.unwrap().complete().unwrap() };
        let (id, ()) = tokio::join!(self.act(self.start()), offer);
        id.unwrap().unwrap()
    }

    /// Something the other person's device says about a call of ours.
    async fn says(&self, id: &str, device: u16, tag: &'static str, reason: Option<&str>) {
        let creator = self.fixture.client().lid().unwrap();
        self.inject(action(id, creator, tag, reason, &[]), self.fixture.peer().clone().with_device(device)).await;
    }

    /// Something about a call that the other person placed.
    async fn told(&self, id: &str, tag: &'static str, reason: Option<&str>, more: &[(&'static str, &str)]) {
        let peer = self.fixture.peer().clone().with_device(0);
        self.inject(action(id, peer.clone(), tag, reason, more), peer).await;
    }

    async fn inject(&self, action: Node, from: Jid) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let call = NodeBuilder::new("call").attr("from", from).attr("id", "STANZA").attr("t", now.to_string());
        self.fixture.inject(call.children([action]).build()).await.unwrap();
    }

    /// What another device of the user says about a call.
    async fn own_device_says(&self, id: &str, tag: &'static str, reason: Option<&str>) {
        let own = self.fixture.client().lid().unwrap().with_device(7);
        self.inject(action(id, self.fixture.peer().clone().with_device(0), tag, reason, &[]), own).await;
    }

    /// Waits until a stanza of a call with this name went to this address.
    async fn until_sent(&self, tag: &str, to: &str) {
        let start = Instant::now();
        while !self.sent(tag).iter().any(|sent| sent == to) {
            assert!(start.elapsed() < Duration::from_secs(3), "no {tag} to {to}: {:?}", self.sent(tag));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Waits until the last thing told about the call is so.
    async fn until(&self, what: &str, so: impl Fn(&CallInfo) -> bool) -> CallInfo {
        let start = Instant::now();
        loop {
            let last = lock(&self.bench.host.calls).last().cloned();
            if let Some(info) = last.as_ref().filter(|i| so(i)) {
                return info.clone();
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never {what}: {last:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn ends(&self, reason: &str) -> CallInfo {
        let info = self.until(reason, |i| matches!(i.state, CallState::Ended { .. })).await;
        assert_eq!(info.state, CallState::Ended { reason: reason.into() });
        assert_eq!(info.ended.as_deref(), Some(reason));
        info
    }

    /// Where stanzas of a call with this name went.
    fn sent(&self, tag: &str) -> Vec<String> {
        let stanzas = self.fixture.outgoing_stanzas().unwrap();
        let mut sent = Vec::new();
        for stanza in &stanzas {
            let node = stanza.as_node_ref();
            if node.tag == "call" && node.get_optional_child(tag).is_some() {
                sent.push(node.attrs().optional_string("to").unwrap_or_default().into_owned());
            }
        }
        sent
    }

    /// The calls written into the chat.
    fn logged(&self) -> Vec<Content> {
        lock(&self.bench.host.messages).values().map(|m| m.content.clone()).collect()
    }

    fn states(&self) -> Vec<CallState> {
        let mut states: Vec<CallState> = lock(&self.bench.host.calls).iter().map(|i| i.state.clone()).collect();
        states.dedup();
        states
    }
}

fn action(id: &str, creator: Jid, tag: &'static str, reason: Option<&str>, more: &[(&'static str, &str)]) -> Node {
    let mut action = NodeBuilder::new(tag).attr("call-id", id).attr("call-creator", creator);
    if let Some(reason) = reason {
        action = action.attr("reason", reason);
    }
    for (name, value) in more {
        action = action.attr(name, *value);
    }
    if matches!(tag, "accept" | "offer") {
        action = action.children([NodeBuilder::new("audio").attr("enc", "opus").attr("rate", "16000").build()]);
    }
    action.build()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_placed_call_rings_connects_and_is_never_active_without_media() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    let first = lock(&l.bench.host.calls)[0].clone();
    assert_eq!((first.id.as_str(), &first.state, first.ringing), (id.as_str(), &CallState::Dialing, false));
    l.says(&id, 0, "preaccept", None).await;
    let info = l.until("ringing", |i| i.ringing).await;
    assert_eq!(info.state, CallState::Dialing);
    l.says(&id, 0, "accept", None).await;
    let info = l.until("connecting", |i| i.state == CallState::Connecting).await;
    assert!(!info.ringing);
    let end = l.ends("connection_lost").await;
    assert_eq!(l.states(), [CallState::Dialing, CallState::Connecting, end.state]);
    let talked = Content::Call { video: false, missed: false, duration_ms: None, result: None };
    assert_eq!(l.logged(), [talked]);
}

/// The answer of a quick person comes before the library has told the id.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_before_the_call_has_an_id_is_not_lost() {
    let Some(l) = sound_line().await else { return };
    let answered = async {
        let offer = l.fixture.next_offer().await.unwrap();
        let id = {
            let node = offer.stanza().as_node_ref();
            let child = node.get_optional_child("offer").unwrap();
            child.attrs().optional_string("call-id").unwrap().into_owned()
        };
        l.says(&id, 0, "preaccept", None).await;
        offer.complete().unwrap();
        id
    };
    let (placed, id) = tokio::join!(l.act(l.start()), answered);
    assert_eq!(placed.unwrap(), Some(id));
    l.until("ringing", |i| i.ringing).await;
    assert!(!lock(&l.bench.host.calls)[0].ringing, "the call has to be told before what happens to it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_ends_the_call_as_declined() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    l.says(&id, 0, "reject", None).await;
    l.ends("declined").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_ends_the_call_unless_another_device_rings() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    l.says(&id, 0, "reject", Some("enc")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(l.states(), [CallState::Dialing]);
    l.says(&id, 0, "reject", Some("busy")).await;
    l.ends("busy").await;
    let started = Instant::now();
    while l.sent("terminate").is_empty() {
        assert!(started.elapsed() < Duration::from_secs(3), "the other devices go on ringing");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let id = l.place().await;
    l.says(&id, 0, "reject", Some("busy")).await;
    l.says(&id, 2, "preaccept", None).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    l.until("ringing on", |i| i.id == id && i.ringing && i.state == CallState::Dialing).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_network_says_why_a_call_ended() {
    let Some(l) = sound_line().await else { return };
    for (reason, answered, end) in [
        (Some("timeout"), false, "missed"),
        (Some("rejected_elsewhere"), false, "declined"),
        (None, false, "hangup"),
        (None, true, "hangup"),
    ] {
        let id = l.place().await;
        if answered {
            l.says(&id, 0, "accept", None).await;
        }
        l.says(&id, 0, "terminate", reason).await;
        assert_eq!(l.ends(end).await.id, id);
        // The library closed the call before: no second end comes of that.
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(l.ends(end).await.id, id);
    }
    assert_eq!(l.logged().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_up_tells_the_other_side_once() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    l.says(&id, 0, "preaccept", None).await;
    l.act(CallAction::Hangup { call: id.clone() }).await.unwrap();
    l.ends("hangup").await;
    // A second end of the same call: nothing more is told, sent or written.
    l.says(&id, 0, "terminate", None).await;
    assert!(l.act(CallAction::Hangup { call: id }).await.is_err());
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Each device that was called hears it, and only once.
    let mut sent = l.sent("terminate");
    sent.sort();
    assert_eq!(sent, [l.fixture.peer().clone().with_device(2).to_string(), l.chat()]);
    assert_eq!(l.logged().len(), 1);
    assert_eq!(l.states().len(), 2);
}

/// A second interface may still offer to decline a call that has its connection.
#[tokio::test(flavor = "multi_thread")]
async fn declining_a_call_that_goes_on_hangs_up() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    l.says(&id, 0, "preaccept", None).await;
    l.until("ringing", |i| i.ringing).await;
    l.act(CallAction::Reject { call: id }).await.unwrap();
    l.ends("hangup").await;
    let other = l.fixture.peer().clone().with_device(2).to_string();
    for device in [&l.chat(), &other] {
        l.until_sent("terminate", device).await;
    }

    let l = sound_line().await.unwrap();
    let id = l.place().await;
    l.says(&id, 0, "accept", None).await;
    l.until("connecting", |i| i.state == CallState::Connecting).await;
    // Only the device that did not answer has been told to stop.
    assert_eq!(l.sent("terminate"), [other]);
    l.act(CallAction::Reject { call: id }).await.unwrap();
    l.ends("hangup").await;
    l.until_sent("terminate", &l.chat()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(l.sent("terminate").len(), 2);
}

/// Whoever ends a call without telling the other side leaves that to the task
/// that follows the call.
#[tokio::test(flavor = "multi_thread")]
async fn an_end_that_told_nobody_is_told_afterwards() {
    let Some(l) = sound_line().await else { return };
    l.place().await;
    l.bench.shared.calls.drop_all(&l.bench.shared, End::ConnectionLost);
    l.ends("connection_lost").await;
    l.until_sent("terminate", &l.chat()).await;
}

/// The devices open while the call is being placed, and the log counts from
/// there.
#[tokio::test(flavor = "multi_thread")]
async fn a_placed_call_counts_from_before_its_sound() {
    let Some(l) = sound_line().await else { return };
    let held = Duration::from_millis(700);
    let offer = async {
        let offer = l.fixture.next_offer().await.unwrap();
        tokio::time::sleep(held).await;
        offer.complete().unwrap();
    };
    let (placed, ()) = tokio::join!(l.act(l.start()), offer);
    placed.unwrap();
    let state = l.bench.shared.calls.state();
    let call = state.call.as_ref().unwrap();
    assert!(call.began.elapsed() >= held);
    if let Some(first) = call.sound.counters().first_mic() {
        assert!(first > call.began, "the first sound came before the start");
    }
}

/// The library hangs up by itself then, and no connection was involved.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_with_another_rate_is_a_failed_call() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    let audio = NodeBuilder::new("audio").attr("enc", "opus").attr("rate", "8000").build();
    let creator = l.fixture.client().lid().unwrap();
    let accept = NodeBuilder::new("accept").attr("call-id", &id).attr("call-creator", creator).children([audio]);
    l.inject(accept.build(), l.fixture.peer().clone().with_device(0)).await;
    l.ends("failed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_answers() {
    if !has_elements(TONE, true).await {
        return;
    }
    let l = line(Timing { ring_out: Duration::from_millis(500), ..short() }, devices(TONE)).await;
    l.place().await;
    l.ends("missed").await;
    let missed = Content::Call { video: false, missed: false, duration_ms: None, result: None };
    assert_eq!(l.logged(), [missed]);
}

/// Nobody is made to answer a call that has no sound.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_without_sound_ends_while_it_rings() {
    let broken = Devices {
        microphone: Some("no-such-element".into()),
        sink: Some("no-such-element".into()),
        launcher: "/no/such/program".into(),
        ..Devices::default()
    };
    let timing = Timing { sound: SoundTiming { between: Duration::from_millis(50), ..Default::default() }, ..short() };
    let l = line(timing, broken).await;
    l.place().await;
    l.ends("no_audio").await;
    let started = Instant::now();
    while l.sent("terminate").is_empty() {
        assert!(started.elapsed() < Duration::from_secs(3), "the other side was not told");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_cannot_be_placed_is_no_call() {
    let Some(l) = sound_line().await else { return };
    let fail = async { l.fixture.next_offer().await.unwrap().fail().unwrap() };
    let (placed, ()) = tokio::join!(l.act(l.start()), fail);
    assert_eq!(placed.unwrap_err().to_string(), NOT_PLACED);
    assert!(lock(&l.bench.host.calls).is_empty());
    // It is not in the way of the next one. The made-up connection does not
    // come back, so that one fails too, before or after the client knows.
    let again = tokio::time::timeout(Duration::from_secs(5), l.act(l.start())).await.unwrap();
    let error = again.unwrap_err().to_string();
    assert!([NOT_PLACED, "WhatsApp is offline"].contains(&error.as_str()), "{error}");

    let deaf = line(short(), Devices { has_microphone: Some(false), ..devices(TONE) }).await;
    assert_eq!(deaf.act(deaf.start()).await.unwrap_err().to_string(), NO_MICROPHONE);
    assert!(deaf.sent("offer").is_empty());
    assert!(lock(&deaf.bench.host.calls).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incoming_call_can_be_answered_elsewhere() {
    let Some(l) = sound_line().await else { return };
    for (reason, end, missed) in [
        (Some("accepted_elsewhere"), "elsewhere", false),
        (Some("rejected_elsewhere"), "declined", false),
        (Some("timeout"), "missed", true),
        (None, "missed", true),
    ] {
        let id = format!("IN-{end}-{}", reason.is_some());
        l.told(&id, "offer", None, &[]).await;
        let info = l.until("ringing", |i| i.id == id && i.state == CallState::Ringing).await;
        assert!(!info.outgoing && !info.ringing);
        l.told(&id, "terminate", reason, &[]).await;
        assert_eq!(l.ends(end).await.id, id);
        let logged = lock(&l.bench.host.messages).get(&(info.chat, format!("call-{id}"))).unwrap().content.clone();
        assert_eq!(logged, Content::Call { video: false, missed, duration_ms: None, result: None });
    }
}

/// The phone may decline while this device has just answered.
#[tokio::test(flavor = "multi_thread")]
async fn another_own_device_declines_only_what_still_rings() {
    let Some(l) = sound_line().await else { return };
    l.told("RINGS", "offer", None, &[]).await;
    l.until("ringing", |i| i.state == CallState::Ringing).await;
    l.own_device_says("RINGS", "reject", None).await;
    l.ends("declined").await;

    l.told("ANSWERED", "offer", None, &[]).await;
    l.until("ringing", |i| i.state == CallState::Ringing).await;
    let calls = &l.bench.shared.calls;
    calls.change(&l.bench.shared, "ANSWERED", |c| c.progress.answer(Instant::now())).unwrap();
    l.own_device_says("ANSWERED", "reject", None).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let last = lock(&l.bench.host.calls).last().cloned().unwrap();
    assert_eq!((last.id.as_str(), last.state), ("ANSWERED", CallState::Connecting));
}

/// The end of the call says what became of it, not the notice.
#[tokio::test(flavor = "multi_thread")]
async fn a_notice_about_the_call_that_rings_writes_nothing() {
    let Some(l) = sound_line().await else { return };
    l.told("X", "offer", None, &[]).await;
    l.until("ringing", |i| i.state == CallState::Ringing).await;
    l.told("X", "offer_notice", None, &[]).await;
    // What comes after it shows that it was read.
    l.told("Y", "offer_notice", None, &[]).await;
    let missed = Content::Call { video: false, missed: true, duration_ms: None, result: None };
    assert_eq!(l.logged(), std::slice::from_ref(&missed));
    l.told("X", "terminate", Some("accepted_elsewhere"), &[]).await;
    let info = l.ends("elsewhere").await;
    let messages = lock(&l.bench.host.messages);
    let logged = |id: &str| messages[&(info.chat.clone(), format!("call-{id}"))].content.clone();
    assert_eq!(logged("X"), Content::Call { video: false, missed: false, duration_ms: None, result: None });
    assert_eq!(logged("Y"), missed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_call_is_left_alone() {
    let Some(l) = sound_line().await else { return };
    let id = l.place().await;
    let before = l.fixture.outgoing_stanzas().unwrap().len();
    l.told("SECOND", "offer", None, &[]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(lock(&l.bench.host.calls).iter().all(|i| i.id == id));
    for tag in ["reject", "terminate", "accept"] {
        assert!(l.sent(tag).is_empty(), "sent {tag}");
    }
    // The receipt that the offer arrived is all that goes out.
    let after = l.fixture.outgoing_stanzas().unwrap();
    assert!(after[before..].iter().all(|n| n.as_node_ref().tag != "call"), "{:?}", &after[before..]);
    let error = l.act(l.start()).await.unwrap_err().to_string();
    assert_eq!(error, "another call is in progress");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_was_over_before_it_arrived_is_written_down() {
    let Some(l) = sound_line().await else { return };
    l.told("NOTICE", "offer_notice", None, &[("media", "video")]).await;
    l.told("GROUP", "offer_notice", None, &[("type", "group")]).await;
    let missed = Content::Call { video: true, missed: true, duration_ms: None, result: None };
    assert_eq!(l.logged(), [missed]);
    assert!(lock(&l.bench.host.calls).is_empty());
}

/// The offer of this test holds no keys, so answering it cannot work.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_fails_ends_the_call() {
    let Some(l) = sound_line().await else { return };
    l.told("KEYLESS", "offer", None, &[]).await;
    l.until("ringing", |i| i.state == CallState::Ringing).await;
    let error = l.act(CallAction::Accept { call: "KEYLESS".into() }).await.unwrap_err();
    assert_eq!(error.to_string(), NOT_ANSWERED);
    l.ends("failed").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_tells_the_caller() {
    let Some(l) = sound_line().await else { return };
    l.told("NO", "offer", None, &[]).await;
    l.until("ringing", |i| i.state == CallState::Ringing).await;
    l.act(CallAction::Reject { call: "NO".into() }).await.unwrap();
    l.ends("declined").await;
    assert_eq!(l.sent("reject").len(), 1);
}
