//! One-to-one voice and video calls, one at a time.
//!
//! The library owns signalling and the media connection. This module keeps the
//! call's state for the UI (`state`), joins it to the sound devices (`sound`)
//! and to the UI's camera and screen (`video`), tells the log how it goes
//! (`trace`) and writes it into the chat.
//!
//! A call has sound or ends with a reason. It never goes on in silence, and it
//! is never placed again by itself.

#[cfg(test)]
mod loopback;
#[cfg(test)]
mod signal_tests;
mod sound;
mod state;
mod trace;
mod video;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use confluence_core::model::*;
use tokio::sync::mpsc;
use whatsapp_rust::CallError;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::call::{CallAction as Signal, ElsewhereOutcome, IncomingCall};
use whatsapp_rust::voip::{
    CallEvent, CallEvents, CallHandle, CallTermination, KeyframeUrgency, RelayTransportProvider, VideoState,
    VideoUpgradeToken,
};

use crate::jid;
use crate::shared::{Shared, check, lock, now_ms};
use crate::worker::Job;
use sound::{Devices, Ports, Sound, SoundEvent};
pub use state::End;
use state::{Progress, Refusal, Ring, SoundState, Stage, Timing, stage};
use trace::{Trace, Traced, say};
use video::{Request, SharedLink, VideoLink, turns};

// Shown to the user; their translations are in `TEXTS.md`.
const NO_PERSON: &str = "This person cannot be called";
const NOT_PLACED: &str = "The call could not be placed";
const NOT_ANSWERED: &str = "The call could not be answered";
const NO_MICROPHONE: &str = "No microphone was found";

/// How many signals of a call that is being placed are kept for it.
const MAX_EARLY: usize = 32;

/// How the voice is packed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Codec {
    Mlow,
    Opus,
}

impl Codec {
    /// Opus, unless the environment asks for the other one: with MLow the
    /// first second of whoever answers gets lost.
    fn wanted() -> Self {
        Self::named(std::env::var("CONFLUENCE_CALL_CODEC").ok().as_deref())
    }

    fn named(name: Option<&str>) -> Self {
        if name == Some("mlow") { Codec::Mlow } else { Codec::Opus }
    }

    fn name(self) -> &'static str {
        match self {
            Codec::Mlow => "mlow",
            Codec::Opus => "opus",
        }
    }
}

/// The call's ends of the sound and what the sound tells.
type SoundEnds = (Ports, mpsc::UnboundedReceiver<SoundEvent>);

struct Call {
    info: CallInfo,
    /// The offer of an incoming call, needed to answer or reject it.
    offer: Option<Box<IncomingCall>>,
    handle: Option<CallHandle>,
    sound: Sound,
    /// Kept while the call rings, for the answer.
    ends: Option<SoundEnds>,
    video: Option<SharedLink>,
    /// The peer's pending wish to turn the call into a video call.
    upgrade: Option<VideoUpgradeToken>,
    progress: Progress,
    ring: Ring,
    began: Instant,
}

#[derive(Default)]
struct State {
    call: Option<Call>,
    /// An outgoing call is being placed.
    placing: bool,
    /// What the network said in the meantime. An answer may be quicker than
    /// the library is in telling the call's id.
    early: Vec<IncomingCall>,
}

struct Inner {
    state: Mutex<State>,
    trace: Arc<Trace>,
    timing: Timing,
    devices: Devices,
}

#[derive(Clone)]
pub struct Calls(Arc<Inner>);

impl Calls {
    pub fn new() -> Self {
        Self::with(Timing::default(), Devices::from_environment())
    }

    fn with(timing: Timing, devices: Devices) -> Self {
        let count = std::env::var("CONFLUENCE_CALL_TAP").as_deref() != Ok("0");
        Calls(Arc::new(Inner { state: Mutex::default(), trace: Arc::new(Trace::new(count)), timing, devices }))
    }

    /// The way to the relays, for the client to use.
    pub fn relays(&self) -> Arc<dyn RelayTransportProvider> {
        Arc::new(Traced(self.0.trace.clone()))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.0.state)
    }

    /// Changes the call with this id and reports it to the UI if it differs.
    fn change<T>(&self, shared: &Shared, id: &str, change: impl FnOnce(&mut Call) -> T) -> Option<T> {
        let (result, info) = {
            let mut state = self.state();
            let call = state.call.as_mut().filter(|c| c.info.id == id)?;
            let before = call.info.clone();
            let result = change(call);
            call.show(stage(&call.progress.facts, Instant::now(), &self.0.timing));
            (result, (call.info != before).then(|| call.info.clone()))
        };
        if let Some(info) = info {
            shared.host.call(info);
        }
        Some(result)
    }

    fn handle(&self, id: &str) -> Result<CallHandle> {
        let state = self.state();
        let call = state.call.as_ref().filter(|c| c.info.id == id).context("no such call")?;
        call.handle.clone().context("the call is not connected yet")
    }

    /// Ends the call for the UI and logs it. Does nothing for other calls, so
    /// every sign of the end can report it. Returns what is left to close.
    fn finish(&self, shared: &Shared, id: &str, end: End) -> Option<CallHandle> {
        let call = self.state().call.take_if(|c| c.info.id == id)?;
        let last_line = self.counters(&call);
        let Call { mut info, handle, sound, ends, video, progress, .. } = call;
        // Closes the devices and the socket before anybody hears of the end.
        drop((sound, ends, video));
        let talked = info.state == CallState::Active;
        let missed = !progress.facts.answered && !info.outgoing && end == End::Missed;
        let duration_ms = talked.then(|| (now_ms() - info.started_ts).max(0) as u64);
        say(id, format_args!("ended reason={} length={}", end.as_str(), duration_ms.unwrap_or(0) / 1000));
        if handle.is_some() {
            say(id, last_line);
        }
        let content = Content::Call { video: info.video, missed, duration_ms, result: None };
        let start = if talked { info.started_ts } else { now_ms() };
        log_call(shared, &info.chat, id, start, info.outgoing, content);
        info.state = CallState::Ended { reason: end.as_str().into() };
        info.ended = Some(end.as_str().into());
        info.ringing = false;
        info.reconnecting = false;
        info.camera_on = false;
        info.video_socket = None;
        shared.host.call(info);
        handle
    }

    /// Ends the call from this side. The UI hears of it first: the user is
    /// done whether or not the other side can be told.
    async fn end(&self, shared: &Shared, id: &str, end: End) {
        if let Some(handle) = self.finish(shared, id, end) {
            self.farewell(id, &handle).await;
        }
    }

    /// Tells the other side, unless it already knows.
    async fn farewell(&self, id: &str, handle: &CallHandle) {
        let told = match tokio::time::timeout(self.0.timing.farewell, handle.terminate()).await {
            Ok(CallTermination::AlreadyEnded) => return,
            Ok(told) => told.peer_notified(),
            Err(_) => false,
        };
        say(id, format_args!("sent terminate ok={told}"));
    }

    /// The counters of the call, for the log.
    fn counters(&self, call: &Call) -> String {
        let (stats, ready) = call.handle.as_ref().map(|h| (h.media_stats(), h.media_connected())).unwrap_or_default();
        trace::line(
            call.began.elapsed().as_secs(),
            &call.sound.counters().snapshot(),
            &stats,
            &self.0.trace.wire(),
            ready,
            call.video.as_ref().map(|v| v.pictures()),
        )
    }

    // Events from the network

    /// Called on the client's own task; must not wait.
    pub fn on_event(self, shared: &Arc<Shared>, event: Arc<Event>) {
        match &*event {
            Event::IncomingCall(c) => self.on_signal(shared, c),
            Event::MissedCall(m) => {
                let ringing = self.state().call.as_ref().is_some_and(|c| c.info.id == m.call_id);
                if ringing {
                    self.finish(shared, &m.call_id, End::Missed);
                } else {
                    let content = Content::Call { video: false, missed: true, duration_ms: None, result: None };
                    let chat = shared.canonical(&m.from);
                    log_call(shared, &chat, &m.call_id, m.timestamp.as_millis(), false, content);
                }
            }
            Event::CallEndedElsewhere(e) => {
                let end = match e.outcome {
                    ElsewhereOutcome::Accepted => End::Elsewhere,
                    ElsewhereOutcome::Rejected => End::Declined,
                    _ => End::Hangup,
                };
                self.finish(shared, &e.call_id, end);
            }
            _ => {}
        }
    }

    fn on_signal(self, shared: &Arc<Shared>, c: &IncomingCall) {
        say(c.action.call_id(), trace::signal_text(&c.action));
        if !matches!(c.action, Signal::Offer { .. } | Signal::OfferNotice { .. }) {
            let mut state = self.state();
            if state.placing {
                if state.early.len() < MAX_EARLY {
                    state.early.push(c.clone());
                }
                return;
            }
        }
        self.obey(shared, c);
    }

    /// Does what a signal says.
    fn obey(self, shared: &Arc<Shared>, c: &IncomingCall) {
        match &c.action {
            Signal::Offer { call_id, call_creator, caller_pn, is_video, group_jid, .. } => {
                if let Some(pair) = caller_pn.as_ref().and_then(|pn| jid::lid_pair(call_creator, pn)) {
                    // Joining chats belongs to the worker.
                    let _ = shared.jobs.try_send(Job::Learned(vec![pair]));
                }
                let chat = shared.canonical(caller_pn.as_ref().unwrap_or(call_creator));
                if c.is_stale_offer() || shared.is_me(&chat) {
                    return;
                }
                if group_jid.is_some() || c.group.is_some() {
                    log::info!("[whatsapp] group call left to the phone");
                    return;
                }
                self.ring(shared, call_id, chat, *is_video, c);
            }
            // A call that rang elsewhere and was over before this device came
            // to know of it.
            Signal::OfferNotice { call_id, call_creator, is_video, is_group } => {
                let chat = shared.canonical(call_creator);
                // One that rings here is written down when it ends.
                let ringing = self.state().call.as_ref().is_some_and(|c| c.info.id == *call_id);
                if ringing || shared.is_me(&chat) {
                    return;
                }
                if *is_group {
                    log::info!("[whatsapp] group call left to the phone");
                    return;
                }
                let content = Content::Call { video: *is_video, missed: true, duration_ms: None, result: None };
                let at = c.timestamp.map_or_else(now_ms, |t| t.as_millis());
                log_call(shared, &chat, call_id, at, false, content);
            }
            Signal::PreAccept { call_id, .. } => {
                self.change(shared, call_id, |call| {
                    if call.info.outgoing && !call.progress.facts.answered {
                        call.ring.ringing = true;
                        call.info.ringing = true;
                    }
                });
            }
            Signal::Accept { call_id, .. } => {
                self.change(shared, call_id, |call| {
                    if call.info.outgoing {
                        call.info.ringing = false;
                        call.progress.answer(Instant::now());
                        call.sound.pass_microphone();
                    }
                });
            }
            Signal::Reject { call_id, reason, .. } => {
                let refusal = self.change(shared, call_id, |call| {
                    // For an incoming call this is another device of the user.
                    // It has no say in a call that was answered here.
                    if !call.info.outgoing && call.progress.facts.answered {
                        return Refusal::Ignore;
                    }
                    let refusal = call.ring.rejected(reason.as_deref());
                    if call.info.outgoing || refusal != Refusal::Wait { refusal } else { Refusal::Ignore }
                });
                match refusal {
                    Some(Refusal::End(end)) => {
                        self.finish(shared, call_id, end);
                    }
                    Some(Refusal::Wait) => self.await_another(shared, call_id),
                    Some(Refusal::Ignore) | None => {}
                }
            }
            Signal::Terminate { call_id, reason, .. } => {
                let known = self.change(shared, call_id, |c| (c.progress.facts.answered, c.info.outgoing));
                if let Some((answered, outgoing)) = known {
                    self.finish(shared, call_id, End::of_terminate(reason.as_deref(), answered, outgoing));
                }
            }
            _ => {}
        }
    }

    fn ring(self, shared: &Arc<Shared>, id: &str, chat: String, video: bool, offer: &IncomingCall) {
        let info = CallInfo {
            id: id.to_string(),
            account: shared.account.clone(),
            peer_name: shared.chat_name(&chat),
            chat,
            video,
            outgoing: false,
            state: CallState::Ringing,
            started_ts: now_ms(),
            muted: false,
            camera_on: false,
            video_socket: None,
            ..Default::default()
        };
        {
            let mut state = self.state();
            if state.placing || state.call.is_some() {
                // The phone still rings; rejecting would silence it too.
                log::info!("[whatsapp] second call left to the phone");
                return;
            }
            let devices = self.0.devices.clone();
            let (sound, ports, reports) = Sound::new(&shared.runtime, &self.0.timing.sound, devices);
            // Listening now would record the room before anybody answered.
            sound.warm();
            let mut call = Call::new(info.clone(), sound);
            call.offer = Some(Box::new(offer.clone()));
            call.ends = Some((ports, reports));
            state.call = Some(call);
        }
        shared.host.call(info);
        self.expire(shared, id, self.0.timing.ring_in);
    }

    /// Ends a call nobody answers, in case the network never says so.
    fn expire(&self, shared: &Arc<Shared>, id: &str, after: Duration) {
        self.end_later(shared, id, after, End::Missed, |call| !call.progress.facts.answered);
    }

    /// One device is busy. The person is, unless another one rings soon.
    fn await_another(&self, shared: &Arc<Shared>, id: &str) {
        let busy = |call: &Call| call.ring.is_busy() && !call.progress.facts.answered;
        self.end_later(shared, id, self.0.timing.busy_grace, End::Busy, busy);
    }

    /// Ends the call after a while if it is still as `then` says.
    fn end_later(&self, shared: &Arc<Shared>, id: &str, after: Duration, end: End, then: fn(&Call) -> bool) {
        let (calls, shared, id) = (self.clone(), shared.clone(), id.to_string());
        let runtime = shared.runtime.clone();
        runtime.spawn(async move {
            tokio::time::sleep(after).await;
            if calls.state().call.as_ref().is_some_and(|c| c.info.id == id && then(c)) {
                calls.end(&shared, &id, end).await;
            }
        });
    }

    /// Follows a call that has its connection until it ends.
    async fn follow(
        self,
        shared: Arc<Shared>,
        id: String,
        handle: CallHandle,
        mut events: Option<CallEvents>,
        mut reports: mpsc::UnboundedReceiver<SoundEvent>,
    ) {
        let t = &self.0.timing;
        let mut looks = tokio::time::interval(t.look);
        looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut told = Told { line: Instant::now(), attempt: 0, first_mic: false, first_speaker: false };
        let end = loop {
            let mut now_stage = None;
            tokio::select! {
                // In this order: an event that says why the call ends is there
                // before the end itself.
                biased;
                event = next_event(&mut events) => {
                    let Some(event) = event else { break self.settled().await };
                    let text = trace::event_text(&event);
                    if matches!(event, CallEvent::RtcpReceived { .. }) {
                        log::debug!("[call] {id} event {text}");
                    } else {
                        say(&id, format_args!("event {text}"));
                    }
                    if let Some(end) = End::of_event(&event) {
                        if matches!(event, CallEvent::Closed(_)) {
                            self.settled().await;
                        }
                        break end;
                    }
                    self.on_call_event(&shared, &id, event);
                }
                // The library ends the call before it passes on the signal
                // that says why.
                _ = handle.wait_ended() => break self.settled().await,
                Some(report) = reports.recv() => self.on_sound(&shared, &id, report, &mut told),
                note = self.0.trace.note() => say(&id, note),
                _ = looks.tick() => now_stage = self.look(&shared, &id, &handle, &mut told),
            }
            let Some(now_stage) = now_stage.or_else(|| self.stage(&id)) else {
                // Ended from outside of this loop, maybe without telling the
                // other side.
                return self.farewell(&id, &handle).await;
            };
            if let Stage::End(end) = now_stage {
                if end == End::ConnectionLost {
                    self.note_no_media(&id, &told);
                }
                break end;
            }
        };
        self.finish(&shared, &id, end);
        self.farewell(&id, &handle).await;
    }

    /// Leaves the network time to say why the call ended. Without a word of
    /// it the connection was lost.
    async fn settled(&self) -> End {
        tokio::time::sleep(self.0.timing.settle).await;
        End::ConnectionLost
    }

    fn stage(&self, id: &str) -> Option<Stage> {
        let state = self.state();
        let call = state.call.as_ref().filter(|c| c.info.id == id)?;
        Some(stage(&call.progress.facts, Instant::now(), &self.0.timing))
    }

    /// Reads the counters: what arrives decides about the state of a call.
    fn look(&self, shared: &Shared, id: &str, handle: &CallHandle, told: &mut Told) -> Option<Stage> {
        let (stats, ready, arrived) = (handle.media_stats(), handle.media_connected(), self.0.trace.wire().sound);
        let (now, t) = (Instant::now(), &self.0.timing);
        let (stage, late, first_speaker, answered_at) = self.change(shared, id, |c| {
            c.progress.facts.ready |= ready;
            let stage = c.progress.sample(now, &stats, arrived, c.info.peer_muted, t);
            c.info.quality = c.progress.quality();
            (stage, c.progress.late(now, t), c.sound.counters().first_spk(), c.progress.facts.answered_at)
        })?;
        if late.is_some() {
            self.note_no_media(id, told);
        }
        if let Some((at, answered)) = first_speaker.zip(answered_at).filter(|_| !told.first_speaker) {
            told.first_speaker = true;
            let ms = at.saturating_duration_since(answered).as_millis();
            say(id, format_args!("first speaker frame {ms} ms after accept"));
        }
        if told.line.elapsed() >= t.tick {
            told.line = now;
            let line = self.state().call.as_ref().filter(|c| c.info.id == id).map(|c| self.counters(c));
            if let Some(line) = line {
                say(id, line);
            }
        }
        Some(stage)
    }

    /// Tells what is missing while nothing of the other side arrives.
    fn note_no_media(&self, id: &str, told: &Told) {
        let waited = {
            let state = self.state();
            let facts = state.call.as_ref().filter(|c| c.info.id == id).map(|c| &c.progress.facts);
            facts.filter(|f| f.media.is_none()).and_then(|f| f.answered_at).map(|at| at.elapsed())
        };
        let Some(waited) = waited else { return };
        let [stun, rtcp, rtp] = self.0.trace.wire().r#in;
        say(
            id,
            format_args!(
                "no media {} s after accept, wire in stun={stun} rtcp={rtcp} rtp={rtp}, sound attempt={}",
                waited.as_secs(),
                told.attempt
            ),
        );
    }

    fn on_sound(&self, shared: &Shared, id: &str, report: SoundEvent, told: &mut Told) {
        if let Some(text) = trace::sound_text(&report) {
            say(id, text);
        }
        let first = self.change(shared, id, |c| {
            let sound = &mut c.progress.facts.sound;
            match &report {
                SoundEvent::Started(started) => told.attempt = started.attempt,
                SoundEvent::FirstFrame => *sound = SoundState::Running,
                SoundEvent::Stopped { .. } => *sound = SoundState::Opening,
                SoundEvent::GaveUp { .. } => *sound = SoundState::GaveUp,
                SoundEvent::NoMicrophone => c.info.notice = Some("no_microphone".into()),
                SoundEvent::SilentMicrophone => c.info.notice = Some("silent_microphone".into()),
                SoundEvent::MicrophoneBack => c.info.notice = None,
            }
            // A placed call listens before the answer.
            let answered = c.progress.facts.answered_at;
            let since = if c.info.outgoing { ("start", Some(c.began)) } else { ("accept", answered) };
            (c.sound.counters().first_mic(), since)
        });
        if let Some((Some(at), (what, Some(since)))) = first.filter(|_| !told.first_mic) {
            told.first_mic = true;
            let ms = at.saturating_duration_since(since).as_millis();
            say(id, format_args!("first mic frame {ms} ms after {what}"));
        }
    }

    /// Events of the library that do not end the call.
    fn on_call_event(&self, shared: &Arc<Shared>, id: &str, event: CallEvent) {
        match event {
            CallEvent::MediaConnected => {
                self.change(shared, id, |c| c.progress.facts.ready = true);
            }
            CallEvent::AudioReceptionStalled { silent_for_ms } => {
                let silent = Duration::from_millis(silent_for_ms);
                self.change(shared, id, |c| c.progress.stalled(Instant::now(), silent));
            }
            CallEvent::PeerMuteChanged { muted, .. } => {
                self.change(shared, id, |c| c.info.peer_muted = muted);
            }
            CallEvent::VideoKeyframeNeeded => {
                if let Some(link) = self.link(id) {
                    link.need_keyframe();
                }
            }
            CallEvent::PeerVideoStateChanged { state, orientation: _, upgrade_token, .. } => {
                self.on_peer_video(shared, id, state, upgrade_token);
            }
            _ => {}
        }
    }

    fn link(&self, id: &str) -> Option<SharedLink> {
        self.state().call.as_ref().filter(|c| c.info.id == id).and_then(|c| c.video.clone())
    }

    fn on_peer_video(&self, shared: &Arc<Shared>, id: &str, state: VideoState, token: Option<VideoUpgradeToken>) {
        match state {
            VideoState::UpgradeRequest | VideoState::UpgradeRequestV2 => {
                // The UI sees a video call whose camera is off. Turning the
                // camera on is the consent the request waits for.
                let opened = self.ensure_link(shared, id);
                self.change(shared, id, |c| {
                    c.upgrade = token;
                    c.info.video |= opened.is_ok();
                });
                if let Err(e) = opened {
                    log::error!("[whatsapp] video: {e:#}");
                }
            }
            VideoState::Enabled | VideoState::UpgradeAccept => {
                self.change(shared, id, |c| c.info.video |= c.video.is_some());
            }
            VideoState::Paused | VideoState::Stopped | VideoState::Disabled => {
                if let Some(link) = self.link(id) {
                    link.peer_paused();
                }
            }
            VideoState::UpgradeReject | VideoState::UpgradeRejectByTimeout => {
                self.change(shared, id, |c| {
                    c.info.camera_on = false;
                    c.info.video = false;
                });
            }
            VideoState::UpgradeCancel | VideoState::UpgradeCancelByTimeout => {
                self.change(shared, id, |c| {
                    c.upgrade = None;
                    c.info.video = c.info.camera_on;
                });
            }
            _ => {}
        }
    }

    /// Opens the call's video socket if it has none.
    fn ensure_link(&self, shared: &Arc<Shared>, id: &str) -> Result<SharedLink> {
        if let Some(link) = self.link(id) {
            return Ok(link);
        }
        let (link, requests) = open_link(shared, id)?;
        self.serve_link(shared, id, requests);
        let stored = link.clone();
        self.change(shared, id, |c| {
            c.info.video_socket = Some(stored.path());
            c.video = Some(stored);
        })
        .context("the call is over")?;
        Ok(link)
    }

    /// Carries out what the UI asks through the call's video socket.
    fn serve_link(&self, shared: &Arc<Shared>, id: &str, mut requests: mpsc::UnboundedReceiver<Request>) {
        let (calls, id) = (self.clone(), id.to_string());
        shared.runtime.spawn(async move {
            while let Some(request) = requests.recv().await {
                let Ok(handle) = calls.handle(&id) else { continue };
                match request {
                    Request::PeerKeyframe => handle.request_peer_keyframe(KeyframeUrgency::Immediate),
                    Request::Rotation(t) => {
                        if let Err(e) = handle.set_video_orientation(turns(t)).await {
                            log::debug!("[whatsapp] camera orientation: {e}");
                        }
                    }
                }
            }
        });
    }

    // Actions of the user

    pub async fn act(self, shared: &Arc<Shared>, action: CallAction) -> Result<Option<String>> {
        match action {
            CallAction::Start { chat, video } => return self.start(shared, chat, video).await.map(Some),
            CallAction::Accept { call } => self.accept(shared, &call).await?,
            CallAction::Reject { call } => self.reject(shared, &call).await?,
            CallAction::Hangup { call } => self.hang_up(shared, &call).await?,
            CallAction::Mute { call, muted } => {
                // The microphone goes silent first, whatever the peer hears of it.
                self.change(shared, &call, |c| {
                    c.info.muted = muted;
                    c.sound.set_muted(muted);
                })
                .context("no such call")?;
                if let Ok(handle) = self.handle(&call) {
                    handle.set_muted(muted).await?;
                }
            }
            CallAction::Camera { call, enabled } => self.camera(shared, &call, enabled).await?,
            _ => bail!("not supported here"),
        }
        Ok(None)
    }

    async fn start(self, shared: &Arc<Shared>, chat: String, video: bool) -> Result<String> {
        if jid::kind(&chat) != ChatKind::Direct {
            bail!("group calls are not supported yet");
        }
        let peer = jid::parse(&chat).context("not a WhatsApp chat")?;
        if shared.is_me(&chat) {
            bail!("you cannot call yourself");
        }
        shared.may_reach(&chat)?;
        let client = shared.online()?;
        {
            let mut state = self.state();
            if state.placing || state.call.is_some() {
                bail!("another call is in progress");
            }
            state.placing = true;
        }
        let placed = self.place(shared, &client, &peer, &chat, video).await;
        // What the network said in the meantime comes after the news that
        // there is a call.
        loop {
            let early = {
                let mut state = self.state();
                if state.early.is_empty() || placed.is_err() {
                    state.early.clear();
                    state.placing = false;
                    break;
                }
                std::mem::take(&mut state.early)
            };
            for signal in &early {
                self.clone().obey(shared, signal);
            }
        }
        if let Ok(id) = &placed {
            self.expire(shared, id, self.0.timing.ring_out);
        }
        placed
    }

    async fn place(
        &self,
        shared: &Arc<Shared>,
        client: &Arc<Client>,
        peer: &Jid,
        chat: &str,
        video: bool,
    ) -> Result<String> {
        let devices = self.0.devices.clone().look().await;
        if devices.has_microphone == Some(false) {
            bail!(NO_MICROPHONE);
        }
        let codec = Codec::wanted();
        self.0.trace.begin(None);
        let began = Instant::now();
        say("-", format_args!("start outgoing=true video={video} codec={}", codec.name()));
        // Before the call goes out: nobody should be made to answer a call
        // without sound.
        let (sound, ports, reports) = Sound::new(&shared.runtime, &self.0.timing.sound, devices);
        sound.open();
        let voip = client.voip();
        let builder = voip.call(peer);
        let mut builder = match codec {
            Codec::Mlow => builder.audio(ports.microphone, ports.speaker),
            Codec::Opus => builder.audio_opus(ports.microphone, ports.speaker),
        };
        // The call's id comes with the answer, but the socket is needed before.
        let opened = video.then(|| open_link(shared, &format!("out-{}", now_ms()))).transpose();
        let (link, requests) = opened.map_err(|e| not_placed(&e, false))?.unzip();
        if let Some(link) = &link {
            builder = builder.video(link.camera(), link.screen());
        }
        let handle = match builder.start().await {
            Ok(handle) => handle,
            Err(e) => {
                say("-", "sent offer ok=false");
                let nobody = matches!(e, CallError::NoDevices);
                return Err(not_placed(&e.into(), nobody));
            }
        };
        let id = handle.call_id().to_string();
        self.0.trace.name(&id);
        say(&id, "sent offer ok=true");
        let info = CallInfo {
            id: id.clone(),
            account: shared.account.clone(),
            chat: chat.to_string(),
            peer_name: shared.chat_name(chat),
            video,
            outgoing: true,
            state: CallState::Dialing,
            started_ts: now_ms(),
            muted: false,
            camera_on: video,
            video_socket: link.as_ref().map(|l| l.path()),
            ..Default::default()
        };
        let mut call = Call::new(info.clone(), sound);
        call.handle = Some(handle.clone());
        call.video = link;
        // The sound has been opening since then.
        call.began = began;
        self.state().call = Some(call);
        if let Some(requests) = requests {
            self.serve_link(shared, &id, requests);
        }
        shared.host.call(info);
        self.clone().watch(shared, &id, handle, reports);
        Ok(id)
    }

    fn watch(self, shared: &Arc<Shared>, id: &str, handle: CallHandle, reports: mpsc::UnboundedReceiver<SoundEvent>) {
        let events = handle.take_events();
        if events.is_none() {
            log::error!("[whatsapp] the call reports no events");
        }
        shared.runtime.spawn(self.follow(shared.clone(), id.to_string(), handle, events, reports));
    }

    async fn accept(self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        let client = shared.online()?;
        let (offer, ends) = self
            .change(shared, id, |c| {
                let taken = c.offer.take().zip(c.ends.take());
                if taken.is_some() {
                    c.progress.answer(Instant::now());
                    c.began = Instant::now();
                    c.sound.open();
                    c.sound.pass_microphone();
                }
                taken
            })
            .context("no such call")?
            .context("the call was already answered")?;
        self.0.trace.begin(Some(id));
        if let Err(e) = self.answer(shared, &client, id, &offer, ends).await {
            log::error!("[whatsapp] answering: {e:#}");
            self.finish(shared, id, End::Failed);
            bail!(NOT_ANSWERED);
        }
        Ok(())
    }

    async fn answer(
        &self,
        shared: &Arc<Shared>,
        client: &Arc<Client>,
        id: &str,
        offer: &IncomingCall,
        (ports, reports): SoundEnds,
    ) -> Result<()> {
        let video = matches!(offer.action, Signal::Offer { is_video: true, .. });
        let codec = Codec::wanted();
        say(id, format_args!("start outgoing=false video={video} codec={}", codec.name()));
        let voip = client.voip();
        let builder = voip.accept(offer);
        let mut builder = match codec {
            Codec::Mlow => builder.audio(ports.microphone, ports.speaker),
            Codec::Opus => builder.audio_opus(ports.microphone, ports.speaker),
        };
        if video {
            let link = self.ensure_link(shared, id)?;
            builder = builder.video(link.camera(), link.screen());
        }
        let started = builder.start().await;
        say(id, format_args!("sent accept ok={}", started.is_ok()));
        let handle = started?;
        let kept = self.change(shared, id, |c| {
            c.handle = Some(handle.clone());
            c.info.camera_on = video;
            c.info.muted
        });
        match kept {
            Some(muted) => {
                self.clone().watch(shared, id, handle.clone(), reports);
                if muted && let Err(e) = handle.set_muted(true).await {
                    // Nothing is heard here anyway, only the sign is missing.
                    log::warn!("[whatsapp] telling that the microphone is off: {e}");
                }
            }
            // Hung up while answering.
            None => self.farewell(id, &handle).await,
        }
        Ok(())
    }

    async fn reject(&self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        let Some(offer) = self.change(shared, id, |c| c.offer.take()).context("no such call")? else {
            // Placed from here, or answered a moment ago: there is nothing to
            // decline any more, only a call to end.
            self.end(shared, id, End::Hangup).await;
            return Ok(());
        };
        self.finish(shared, id, End::Declined);
        let sent = shared.online()?.voip().reject(&offer).await;
        say(id, format_args!("sent reject ok={}", sent.is_ok()));
        sent?;
        Ok(())
    }

    async fn hang_up(&self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        if self.handle(id).is_err() {
            return self.reject(shared, id).await;
        }
        self.end(shared, id, End::Hangup).await;
        Ok(())
    }

    async fn camera(&self, shared: &Arc<Shared>, id: &str, enabled: bool) -> Result<()> {
        let handle = self.handle(id)?;
        if !enabled {
            self.change(shared, id, |c| c.info.camera_on = false);
            handle.stop_video().await?;
            return Ok(());
        }
        let already = self.state().call.as_ref().is_some_and(|c| c.info.id == id && c.info.camera_on);
        if already {
            return Ok(());
        }
        let link = self.ensure_link(shared, id)?;
        let token = self.change(shared, id, |c| c.upgrade.take()).flatten();
        if let Some(token) = token {
            handle.accept_video(token, link.camera(), link.screen()).await?;
        } else if let Err(e) = handle.resume_video(link.camera(), link.screen()).await {
            // Not a video call yet: the peer has to agree first.
            log::debug!("[whatsapp] asking for a video call: {e}");
            handle.start_video(link.camera(), link.screen()).await?;
        }
        self.change(shared, id, |c| {
            c.info.camera_on = true;
            c.info.video = true;
        });
        Ok(())
    }

    /// Hangs up before the account disconnects.
    pub async fn hang_up_all(&self, shared: &Arc<Shared>) {
        let id = self.state().call.as_ref().map(|c| c.info.id.clone());
        if let Some(id) = id {
            self.end(shared, &id, End::Hangup).await;
        }
    }

    /// Forgets the call of a client that is gone.
    pub fn drop_all(&self, shared: &Shared, end: End) {
        let id = self.state().call.as_ref().map(|c| c.info.id.clone());
        if let Some(id) = id {
            self.finish(shared, &id, end);
        }
    }
}

/// Loads what the sound of calls needs, so that the first call does not wait.
pub async fn prepare() {
    sound::prepare().await;
}

/// Puts the cause into the log and gives the user a sentence. `nobody`: there
/// is no device to call.
fn not_placed(cause: &anyhow::Error, nobody: bool) -> anyhow::Error {
    log::error!("[whatsapp] placing a call: {cause:#}");
    anyhow!(if nobody { NO_PERSON } else { NOT_PLACED })
}

/// What the log already knows of a call.
struct Told {
    /// When the counters were last written.
    line: Instant,
    /// Which attempt at the sound devices runs.
    attempt: u32,
    first_mic: bool,
    first_speaker: bool,
}

/// The library's next event; never comes back if it gives none.
async fn next_event(events: &mut Option<CallEvents>) -> Option<CallEvent> {
    match events {
        Some(events) => events.recv().await.ok(),
        None => std::future::pending().await,
    }
}

impl Call {
    fn new(info: CallInfo, sound: Sound) -> Self {
        Call {
            info,
            offer: None,
            handle: None,
            sound,
            ends: None,
            video: None,
            upgrade: None,
            progress: Progress::default(),
            ring: Ring::default(),
            began: Instant::now(),
        }
    }

    /// Puts what follows from the facts into what the UI sees.
    fn show(&mut self, stage: Stage) {
        match stage {
            Stage::Waiting => {
                self.info.state = if self.info.outgoing { CallState::Dialing } else { CallState::Ringing };
            }
            Stage::Connecting => self.info.state = CallState::Connecting,
            Stage::Active | Stage::Reconnecting => {
                // The time counts from the first sound, and once.
                if self.info.state != CallState::Active {
                    self.info.state = CallState::Active;
                    self.info.started_ts = now_ms();
                }
                self.info.reconnecting = stage == Stage::Reconnecting;
            }
            // Whoever follows the call ends it.
            Stage::End(_) => {}
        }
    }
}

fn open_link(shared: &Shared, name: &str) -> Result<(SharedLink, mpsc::UnboundedReceiver<Request>)> {
    let (tx, requests) = mpsc::unbounded_channel();
    // The daemon's runtime, because events come in on the client's tasks.
    let _runtime = shared.runtime.enter();
    Ok((Arc::new(VideoLink::open(name, tx)?), requests))
}

/// Writes a call into its chat, once.
fn log_call(shared: &Shared, chat: &str, id: &str, ts: Timestamp, outgoing: bool, content: Content) {
    let entry = format!("call-{id}");
    if shared.host.get_message(&shared.account, chat, &entry).is_some() {
        return;
    }
    let missed = matches!(content, Content::Call { missed: true, .. });
    shared.update_chat(chat, |c| c.unread += u32::from(missed));
    shared.notice(chat, &entry, ts, outgoing, content);
    if outgoing {
        check("marking a chat read", shared.store.mark_read(chat, ts, false));
    }
}
