//! One-to-one voice and video calls, one at a time.
//!
//! The library owns signalling and the media connection. This module keeps the
//! call's state for the UI, joins it to the sound devices (`audio`) and to the
//! UI's camera and screen (`video`), and logs it in the chat.

mod audio;
mod video;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use confluence_core::model::*;
use tokio::sync::mpsc;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::call::{CallAction as Signal, ElsewhereOutcome, IncomingCall};
use whatsapp_rust::voip::{CallEvent, CallEvents, CallHandle, KeyframeUrgency, VideoState, VideoUpgradeToken};

use crate::jid;
use crate::shared::{Shared, check, lock, now_ms};
use crate::worker::Job;
use audio::Audio;
use video::{Request, SharedLink, VideoLink, turns};

/// How long a call may ring before it counts as unanswered.
const RING_TIME: Duration = Duration::from_secs(75);

struct Call {
    info: CallInfo,
    /// The offer of an incoming call, needed to answer or reject it.
    offer: Option<Box<IncomingCall>>,
    handle: Option<CallHandle>,
    audio: Option<Audio>,
    video: Option<SharedLink>,
    /// The peer's pending wish to turn the call into a video call.
    upgrade: Option<VideoUpgradeToken>,
    answered: bool,
    /// Whether sound can flow.
    connected: bool,
}

#[derive(Default)]
struct State {
    call: Option<Call>,
    /// An outgoing call is being placed and has no id yet.
    placing: bool,
}

#[derive(Clone)]
pub struct Calls(Arc<Mutex<State>>);

impl Calls {
    pub fn new() -> Self {
        Calls(Arc::default())
    }

    /// Changes the call with this id and reports it to the UI if it differs.
    fn change<T>(&self, shared: &Shared, id: &str, change: impl FnOnce(&mut Call) -> T) -> Option<T> {
        let (result, info) = {
            let mut state = lock(&self.0);
            let call = state.call.as_mut().filter(|c| c.info.id == id)?;
            let before = call.info.clone();
            let result = change(call);
            if call.answered && call.connected && call.info.state != CallState::Active {
                call.info.state = CallState::Active;
                call.info.started_ts = now_ms();
            }
            (result, (call.info != before).then(|| call.info.clone()))
        };
        if let Some(info) = info {
            shared.host.call(info);
        }
        Some(result)
    }

    fn handle(&self, id: &str) -> Result<CallHandle> {
        let state = lock(&self.0);
        let call = state.call.as_ref().filter(|c| c.info.id == id).context("no such call")?;
        call.handle.clone().context("the call is not connected yet")
    }

    /// Ends the call for the UI and logs it. Does nothing for other calls, so
    /// every sign of the end can report it.
    fn finish(&self, shared: &Shared, id: &str, reason: &str) {
        let Some(mut call) = lock(&self.0).call.take_if(|c| c.info.id == id) else { return };
        // Closes the devices and the socket before anybody hears of the end.
        call.audio = None;
        call.video = None;
        let talked = call.info.state == CallState::Active;
        let missed = !call.answered && !call.info.outgoing && reason == MISSED;
        let duration_ms = talked.then(|| (now_ms() - call.info.started_ts).max(0) as u64);
        log::info!("[whatsapp] call ended: {reason}");
        let content = Content::Call { video: call.info.video, missed, duration_ms, result: None };
        let start = if talked { call.info.started_ts } else { now_ms() };
        log_call(shared, &call.info.chat, id, start, call.info.outgoing, content);
        call.info.state = CallState::Ended { reason: reason.into() };
        call.info.camera_on = false;
        call.info.video_socket = None;
        shared.host.call(call.info);
    }

    // Events from the network

    /// Called on the client's own task; must not wait.
    pub fn on_event(self, shared: &Arc<Shared>, event: Arc<Event>) {
        match &*event {
            Event::IncomingCall(c) => self.on_signal(shared, c),
            Event::MissedCall(m) => {
                let ringing = lock(&self.0).call.as_ref().is_some_and(|c| c.info.id == m.call_id);
                if ringing {
                    self.finish(shared, &m.call_id, MISSED);
                } else {
                    let content = Content::Call { video: false, missed: true, duration_ms: None, result: None };
                    let chat = shared.canonical(&m.from);
                    log_call(shared, &chat, &m.call_id, m.timestamp.as_millis(), false, content);
                }
            }
            Event::CallEndedElsewhere(e) => {
                let reason = match e.outcome {
                    ElsewhereOutcome::Accepted => "answered on another device",
                    ElsewhereOutcome::Rejected => "declined on another device",
                    _ => "ended on another device",
                };
                self.finish(shared, &e.call_id, reason);
            }
            _ => {}
        }
    }

    fn on_signal(self, shared: &Arc<Shared>, c: &IncomingCall) {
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
            Signal::Accept { call_id, .. } => {
                self.change(shared, call_id, |call| {
                    if call.info.outgoing {
                        call.answered = true;
                        call.info.state = CallState::Connecting;
                        call.open_audio();
                    }
                });
            }
            Signal::Reject { call_id, reason, .. } => {
                // One device that is busy or cannot read the offer does not
                // speak for the others still ringing.
                if !matches!(reason.as_deref(), Some("busy" | "enc")) {
                    self.finish(shared, call_id, "declined");
                }
            }
            Signal::Terminate { call_id, .. } => {
                let unanswered = lock(&self.0)
                    .call
                    .as_ref()
                    .is_some_and(|c| c.info.id == *call_id && !c.answered && !c.info.outgoing);
                self.finish(shared, call_id, if unanswered { MISSED } else { "ended" });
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
            let mut state = lock(&self.0);
            if state.placing || state.call.is_some() {
                // The phone still rings; rejecting would silence it too.
                log::info!("[whatsapp] second call left to the phone");
                return;
            }
            state.call = Some(Call::new(info.clone(), Some(Box::new(offer.clone()))));
        }
        shared.host.call(info);
        self.expire(shared, id, MISSED);
    }

    /// Ends a call nobody answers, in case the network never says so.
    fn expire(self, shared: &Arc<Shared>, id: &str, reason: &'static str) {
        let (shared, id) = (shared.clone(), id.to_string());
        let runtime = shared.runtime.clone();
        runtime.spawn(async move {
            tokio::time::sleep(RING_TIME).await;
            let waiting = lock(&self.0).call.as_ref().is_some_and(|c| c.info.id == id && !c.answered);
            if waiting {
                if let Ok(handle) = self.handle(&id) {
                    let _ = handle.terminate().await;
                }
                self.finish(&shared, &id, reason);
            }
        });
    }

    /// Follows the media connection of a call until it closes.
    async fn follow(self, shared: Arc<Shared>, id: String, handle: CallHandle, mut events: CallEvents) {
        let mut reason = "ended";
        loop {
            let event = tokio::select! {
                event = events.recv() => event,
                // A call that ends while still ringing has no media to close.
                _ = handle.wait_ended() => break,
            };
            let Ok(event) = event else { break };
            match event {
                CallEvent::RelayAllocated | CallEvent::MediaConnected => {
                    self.change(&shared, &id, |c| c.connected = true);
                }
                CallEvent::RelayAllocateFailed(code) => {
                    log::error!("[whatsapp] call relay refused: {code}");
                    reason = FAILED;
                    break;
                }
                CallEvent::RelayAllocateTimedOut | CallEvent::RelayReconnectTimedOut => {
                    reason = "connection lost";
                    break;
                }
                CallEvent::MediaSetupFailed(e) => {
                    log::error!("[whatsapp] call media: {e}");
                    reason = FAILED;
                    break;
                }
                CallEvent::VideoKeyframeNeeded => {
                    if let Some(link) = self.link(&id) {
                        link.need_keyframe();
                    }
                }
                CallEvent::PeerVideoStateChanged { state, orientation: _, upgrade_token, .. } => {
                    self.on_peer_video(&shared, &id, state, upgrade_token);
                }
                CallEvent::Closed(why) => {
                    log::info!("[whatsapp] call media closed: {why:?}");
                    break;
                }
                _ => {}
            }
        }
        // Also tells the peer when it was our side that failed.
        let _ = handle.terminate().await;
        self.finish(&shared, &id, reason);
    }

    fn link(&self, id: &str) -> Option<SharedLink> {
        lock(&self.0).call.as_ref().filter(|c| c.info.id == id).and_then(|c| c.video.clone())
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
                    if let Some(a) = &c.audio {
                        a.set_muted(muted);
                    }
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
        let client = shared.online()?;
        {
            let mut state = lock(&self.0);
            if state.placing || state.call.is_some() {
                bail!("another call is in progress");
            }
            state.placing = true;
        }
        let placed = self.place(shared, &client, &peer, &chat, video).await;
        lock(&self.0).placing = false;
        let (id, handle) = placed?;
        self.clone().watch(shared, &id, handle);
        self.expire(shared, &id, "no answer");
        Ok(id)
    }

    async fn place(
        &self,
        shared: &Arc<Shared>,
        client: &Arc<Client>,
        peer: &Jid,
        chat: &str,
        video: bool,
    ) -> Result<(String, CallHandle)> {
        let (sound, ports) = Audio::new();
        let voip = client.voip();
        let mut builder = voip.call(peer).audio(ports.microphone, ports.speaker);
        // The call's id comes with the answer, but the socket is needed before.
        let opened = if video { Some(open_link(shared, &format!("out-{}", now_ms()))?) } else { None };
        let (link, requests) = opened.unzip();
        if let Some(link) = &link {
            builder = builder.video(link.camera(), link.screen());
        }
        let handle = builder.start().await?;
        let id = handle.call_id().to_string();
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
        let mut call = Call::new(info.clone(), None);
        call.handle = Some(handle.clone());
        call.audio = Some(sound);
        call.video = link;
        lock(&self.0).call = Some(call);
        if let Some(requests) = requests {
            self.serve_link(shared, &id, requests);
        }
        shared.host.call(info);
        Ok((id, handle))
    }

    fn watch(self, shared: &Arc<Shared>, id: &str, handle: CallHandle) {
        match handle.take_events() {
            Some(events) => {
                tokio::spawn(self.follow(shared.clone(), id.to_string(), handle, events));
            }
            None => log::error!("[whatsapp] the call reports no events"),
        }
    }

    async fn accept(self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        let client = shared.online()?;
        let offer = self
            .change(shared, id, |c| {
                let offer = c.offer.take();
                if offer.is_some() {
                    c.answered = true;
                    c.info.state = CallState::Connecting;
                }
                offer
            })
            .context("no such call")?
            .context("the call was already answered")?;
        let result = self.answer(shared, &client, id, &offer).await;
        if let Err(e) = &result {
            log::error!("[whatsapp] answering: {e:#}");
            self.finish(shared, id, FAILED);
        }
        result
    }

    async fn answer(&self, shared: &Arc<Shared>, client: &Arc<Client>, id: &str, offer: &IncomingCall) -> Result<()> {
        let video = matches!(offer.action, Signal::Offer { is_video: true, .. });
        let (sound, ports) = Audio::new();
        let voip = client.voip();
        let mut builder = voip.accept(offer).audio(ports.microphone, ports.speaker);
        if video {
            let link = self.ensure_link(shared, id)?;
            builder = builder.video(link.camera(), link.screen());
        }
        let handle = builder.start().await?;
        let kept = self.change(shared, id, |c| {
            c.handle = Some(handle.clone());
            c.audio = Some(sound);
            c.open_audio();
            c.info.camera_on = video;
            c.info.muted
        });
        match kept {
            Some(muted) => {
                if muted {
                    handle.set_muted(true).await?;
                }
                self.clone().watch(shared, id, handle);
                Ok(())
            }
            None => {
                // Hung up while answering.
                let _ = handle.terminate().await;
                Ok(())
            }
        }
    }

    async fn reject(&self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        let offer = self.change(shared, id, |c| c.offer.take()).context("no such call")?;
        self.finish(shared, id, "declined");
        if let Some(offer) = offer {
            shared.online()?.voip().reject(&offer).await?;
        }
        Ok(())
    }

    async fn hang_up(&self, shared: &Arc<Shared>, id: &str) -> Result<()> {
        match self.handle(id) {
            Ok(handle) => {
                // The user is done talking whether or not the peer gets told.
                self.finish(shared, id, "ended");
                let _ = handle.terminate().await;
                Ok(())
            }
            Err(_) => self.reject(shared, id).await,
        }
    }

    async fn camera(&self, shared: &Arc<Shared>, id: &str, enabled: bool) -> Result<()> {
        let handle = self.handle(id)?;
        if !enabled {
            self.change(shared, id, |c| c.info.camera_on = false);
            handle.stop_video().await?;
            return Ok(());
        }
        let already = lock(&self.0).call.as_ref().is_some_and(|c| c.info.id == id && c.info.camera_on);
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
        let current = lock(&self.0).call.as_ref().map(|c| (c.info.id.clone(), c.handle.clone()));
        if let Some((id, handle)) = current {
            self.finish(shared, &id, "ended");
            if let Some(handle) = handle {
                let _ = tokio::time::timeout(Duration::from_secs(2), handle.terminate()).await;
            }
        }
    }

    /// Forgets the call of a client that is gone.
    pub fn drop_all(&self, shared: &Shared, reason: &str) {
        let id = lock(&self.0).call.as_ref().map(|c| c.info.id.clone());
        if let Some(id) = id {
            self.finish(shared, &id, reason);
        }
    }
}

const MISSED: &str = "missed";
const FAILED: &str = "could not connect";

impl Call {
    fn new(info: CallInfo, offer: Option<Box<IncomingCall>>) -> Self {
        Call { info, offer, handle: None, audio: None, video: None, upgrade: None, answered: false, connected: false }
    }

    fn open_audio(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.set_muted(self.info.muted);
            audio.start();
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
