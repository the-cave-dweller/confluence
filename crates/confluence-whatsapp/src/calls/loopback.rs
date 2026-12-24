//! Two ends of a call in one process, joined by a relay in memory. The media
//! path is the real one: the library's engine on both sides, with our sound
//! and test elements in place of the devices.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whatsapp_rust::TokioRuntime;
use whatsapp_rust::voip::audio::{WaOpusDecoder, WaOpusEncoder};
use whatsapp_rust::voip::{AudioConfig, CallEvent, RelayResult, RelayTransport, RelayTransportEvent};
use whatsapp_rust::wacore::voip::audio::{ForeignAudioCodec, ForeignCodecError};
use whatsapp_rust::wacore::voip::demux::{RelayPacketKind, classify_relay_packet};
use whatsapp_rust::wacore::voip::driver::{CallChannels, run_call};
use whatsapp_rust::wacore::voip::engine::{CallConfig, CallEngine, SequentialTxIds};
use whatsapp_rust::wacore::voip::tap::{PacketDir, PacketTap};
use whatsapp_rust::wacore::voip::{MediaStatsCell, ssrc, stun};
use whatsapp_rust::wacore::voip_control::control::{PeerAnswer, video_control_channel};
use whatsapp_rust::wacore::voip_control::media_stats::CallMediaStats;
use whatsapp_rust::wacore::voip_control::transport::RelayDisconnectReason;
use whatsapp_rust::wacore::voip_control::{CallDirection, MediaCloseReason};

use super::sound::tests::{devices, has_elements};
use super::sound::{Devices, Sound, SoundEvent, SoundTiming};
use super::state::{End, Progress, Stage, Timing};
use super::trace::Trace;
use crate::shared::lock;

const CALL: &str = "LOOPBACK";
const CALLER: &str = "111111111111111:0@lid";
const CALLEE: &str = "222222222222222:0@lid";
const RATE: f64 = 16_000.0;

/// What the relay does with the packets of one side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Relay {
    Clean,
    /// Loses this many of a hundred.
    Loss(u32),
    /// Takes media and gives it to nobody.
    Swallow,
    /// Gives media to the other side only after this long.
    Late(Duration),
    /// Refuses the allocation with this code.
    Refuse(u16),
    /// Never answers.
    Mute,
}

/// One side's connection to the relay.
struct Wire {
    relay: Relay,
    since: Instant,
    back: async_channel::Sender<RelayTransportEvent>,
    other: async_channel::Sender<RelayTransportEvent>,
    dice: AtomicU32,
    /// What is counted of the packets, as in a real call: both sides see
    /// their own.
    mine: Arc<dyn PacketTap>,
    theirs: Arc<dyn PacketTap>,
}

impl Wire {
    /// The same row of numbers in every run.
    fn roll(&self) -> u32 {
        let mut x = self.dice.load(Relaxed);
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dice.store(x, Relaxed);
        x % 100
    }

    fn passes(&self) -> bool {
        match self.relay {
            Relay::Loss(percent) => self.roll() >= percent,
            Relay::Late(after) => self.since.elapsed() >= after,
            Relay::Swallow => false,
            _ => true,
        }
    }

    /// An answer to a request, with its transaction id.
    fn answer(&self, kind: u16, request: &[u8], attributes: &[u8]) {
        let mut packet = kind.to_be_bytes().to_vec();
        packet.extend((attributes.len() as u16).to_be_bytes());
        packet.extend(&request[4..20]);
        packet.extend(attributes);
        if kind == stun::MSG_ALLOCATE_SUCCESS {
            assert!(stun::is_allocate_or_binding_success(&packet));
        }
        let _ = self.back.try_send(RelayTransportEvent::PacketReceived(packet.into()));
    }
}

#[async_trait::async_trait]
impl RelayTransport for Wire {
    async fn send(&self, data: Bytes) -> RelayResult<()> {
        self.mine.on_packet(PacketDir::Outbound, &data);
        match classify_relay_packet(&data) {
            RelayPacketKind::Stun if self.relay != Relay::Mute => match (stun::stun_message_type(&data), self.relay) {
                (Some(stun::MSG_ALLOCATE_REQUEST), Relay::Refuse(code)) => {
                    let error = [0, 9, 0, 4, 0, 0, (code / 100) as u8, (code % 100) as u8];
                    self.answer(stun::MSG_ALLOCATE_ERROR, &data, &error);
                }
                (Some(stun::MSG_ALLOCATE_REQUEST), _) => self.answer(stun::MSG_ALLOCATE_SUCCESS, &data, &[]),
                (Some(stun::MSG_WHATSAPP_PING), _) => self.answer(stun::MSG_WHATSAPP_PONG, &data, &[]),
                _ => {}
            },
            RelayPacketKind::Rtp | RelayPacketKind::Rtcp if self.passes() => {
                self.theirs.on_packet(PacketDir::Inbound, &data);
                let _ = self.other.try_send(RelayTransportEvent::PacketReceived(data));
            }
            _ => {}
        }
        Ok(())
    }

    async fn disconnect(&self) {}
}

/// The library keeps its own to itself.
struct Opus {
    encoder: WaOpusEncoder,
    decoder: WaOpusDecoder,
}

impl ForeignAudioCodec for Opus {
    fn decode(&mut self, payload: &[u8], out: &mut Vec<i16>) -> Result<(), ForeignCodecError> {
        out.extend(self.decoder.decode(payload).map_err(|_| ForeignCodecError::InvalidPayload)?);
        Ok(())
    }

    fn conceal(&mut self, samples: usize, out: &mut Vec<i16>) {
        out.resize(out.len() + samples, 0);
    }

    fn encode(&mut self, pcm: &[i16], out: &mut Vec<u8>) -> Result<(), ForeignCodecError> {
        out.extend(self.encoder.encode(pcm).map_err(|_| ForeignCodecError::BadFrameSize)?);
        Ok(())
    }
}

/// How one side of a test is set up.
struct Setup {
    devices: Devices,
    relay: Relay,
    audio: AudioConfig,
    key: Vec<u8>,
}

impl Setup {
    fn new(devices: Devices) -> Self {
        Setup { devices, relay: Relay::Clean, audio: AudioConfig::MLOW_PCM, key: (0..32).collect() }
    }

    fn relay(self, relay: Relay) -> Self {
        Setup { relay, ..self }
    }

    fn audio(self, audio: AudioConfig) -> Self {
        Setup { audio, ..self }
    }
}

struct Side {
    sound: Sound,
    reports: mpsc::UnboundedReceiver<SoundEvent>,
    stats: Arc<MediaStatsCell>,
    trace: Arc<Trace>,
    events: async_channel::Receiver<CallEvent>,
    /// What the speaker got, all of it.
    heard: Arc<Mutex<Vec<i16>>>,
    relay: async_channel::Sender<RelayTransportEvent>,
    engine: JoinHandle<MediaCloseReason>,
}

impl Side {
    fn stats(&self) -> CallMediaStats {
        self.stats.snapshot()
    }

    fn sample(&self, progress: &mut Progress, now: Instant, t: &Timing) -> Stage {
        progress.sample(now, &self.stats(), self.trace.wire().sound, false, t)
    }

    /// The last second that was heard.
    fn last_second(&self) -> Vec<i16> {
        let heard = lock(&self.heard);
        heard[heard.len().saturating_sub(RATE as usize)..].to_vec()
    }

    /// Waits until this tone is most of what is heard.
    async fn hears(&self, tone: f64, within: Duration) {
        let start = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let share = share_of(&self.last_second(), tone);
            if share > 0.5 {
                return;
            }
            assert!(start.elapsed() < within, "{tone} Hz is {share:.2} of the sound, {:?}", self.stats());
        }
    }

    /// The next event that ends a call, within a time.
    async fn end(&self, within: Duration) -> CallEvent {
        let end = async {
            loop {
                let event = self.events.recv().await.expect("the call ended without a word");
                if End::of_event(&event).is_some() {
                    return event;
                }
            }
        };
        tokio::time::timeout(within, end).await.expect("the call did not end")
    }

    /// Watches the counters as a call does, until it would end.
    async fn watch(&self, t: &Timing, answered: Instant) -> (End, Duration, u32) {
        let mut progress = Progress::default();
        progress.answer(answered);
        let mut notes = 0;
        loop {
            tokio::time::sleep(t.look).await;
            let now = Instant::now();
            let stage = self.sample(&mut progress, now, t);
            notes += u32::from(progress.late(now, t).is_some());
            if let Stage::End(end) = stage {
                return (end, now - answered, notes);
            }
        }
    }

    /// Closes the relay and waits for the engine, which must not hang.
    async fn close(self) -> MediaCloseReason {
        let _ = self.relay.try_send(RelayTransportEvent::Disconnected(RelayDisconnectReason::Closed));
        self.relay.close();
        tokio::time::timeout(Duration::from_secs(5), self.engine).await.expect("the engine is left running").unwrap()
    }
}

/// How much of a sound is a tone of this frequency, from 0 to 1. Measured in
/// short blocks: where a packet is missing the tone goes on with another
/// phase, and over a longer stretch the two would cancel out.
fn share_of(sound: &[i16], tone: f64) -> f64 {
    const BLOCK: usize = 320;
    let power = |sound: &[i16]| sound.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
    let all = power(sound);
    // Rounding errors are no sound.
    if sound.is_empty() || all / (sound.len() as f64) < 100.0 {
        return 0.0;
    }
    let step = 2.0 * std::f64::consts::PI * tone / RATE;
    let of_tone = |block: &[i16]| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in block.iter().enumerate() {
            re += f64::from(*s) * (step * i as f64).cos();
            im += f64::from(*s) * (step * i as f64).sin();
        }
        2.0 * (re * re + im * im) / block.len() as f64
    };
    sound.chunks(BLOCK).map(of_tone).sum::<f64>() / all
}

#[test]
fn a_tone_is_told_from_others_also_with_gaps() {
    let tone = |freq: f64, len: usize| -> Vec<i16> {
        let step = 2.0 * std::f64::consts::PI * freq / RATE;
        (0..len).map(|i| (8000.0 * (step * i as f64).sin()) as i16).collect()
    };
    let whole = tone(440.0, 16_000);
    assert!(share_of(&whole, 440.0) > 0.95);
    assert!(share_of(&whole, 620.0) < 0.05);
    // Every fifth packet of 60 ms is missing.
    let kept = whole.chunks(960).enumerate().filter(|(i, _)| i % 5 != 4);
    let gaps: Vec<i16> = kept.flat_map(|(_, packet)| packet).copied().collect();
    assert!(share_of(&gaps, 440.0) > 0.9, "{}", share_of(&gaps, 440.0));
    assert!(share_of(&gaps, 620.0) < 0.05);
    assert_eq!(share_of(&[0; 16_000], 440.0), 0.0);
}

fn side(
    setup: Setup,
    outgoing: bool,
    trace: Arc<Trace>,
    wire: Wire,
    from_relay: async_channel::Receiver<RelayTransportEvent>,
) -> Side {
    let (me, other) = if outgoing { (CALLER, CALLEE) } else { (CALLEE, CALLER) };
    let config = CallConfig {
        call_id: CALL.into(),
        direction: if outgoing { CallDirection::Outgoing } else { CallDirection::Incoming },
        self_lid: me.into(),
        peer_lid: other.into(),
        call_key: setup.key,
        ssrc: ssrc::derive_wasm_participant_ssrc(CALL, &ssrc::format_e2e_srtp_participant_id(me), 0),
        audio: setup.audio,
        relay_token: vec![0xAB; 16],
        auth_token: vec![0xCD; 8],
        relay_ip: "203.0.113.7".into(),
        relay_port: 3478,
        integrity_key: b"relay-key".to_vec(),
        warp_mi_tag_len: 4,
        enable_media: true,
        enable_video: false,
        enable_sframe: false,
    };
    let codec = Opus { encoder: WaOpusEncoder::new().unwrap(), decoder: WaOpusDecoder::new().unwrap() };
    let engine = CallEngine::new(config, Box::new(SequentialTxIds::new())).unwrap();
    let engine = engine.with_foreign_audio_codec(Box::new(codec));

    let (sound, ports, reports) = Sound::new(&Handle::current(), &SoundTiming::default(), setup.devices);
    let (speaker, played) = async_channel::bounded::<Vec<i16>>(32);
    let heard = Arc::<Mutex<Vec<i16>>>::default();
    let (tell, events) = async_channel::unbounded();
    let rekey = outgoing.then(|| {
        let (tx, rx) = async_channel::bounded(1);
        tx.try_send(PeerAnswer::builder().answering_lid(CALLEE.into()).build()).unwrap();
        rx
    });
    let relay = wire.back.clone();
    let stats = Arc::<MediaStatsCell>::default();
    let engine = {
        let (heard, stats) = (heard.clone(), stats.clone());
        tokio::spawn(async move {
            // Kept until the end: closed channels mean something else.
            let (_encoded, encoded_audio_in) = async_channel::bounded(1);
            let (encoded_audio_out, _encoded_out) = async_channel::bounded(1);
            let (_pictures, video_in) = async_channel::bounded(1);
            let (video_out, _pictures_out) = async_channel::bounded(1);
            let (_control, video_ctl) = video_control_channel();
            let channels = CallChannels {
                mic: ports.microphone,
                speaker,
                encoded_audio_in,
                encoded_audio_out,
                events: tell,
                rekey,
                video_in,
                timed_video_in: None,
                video_out,
                video_ctl,
                group_ctl: None,
                media_stats: stats,
            };
            let listen = async {
                while let Ok(piece) = played.recv().await {
                    lock(&heard).extend(&piece);
                    // Without a speaker nobody takes it.
                    let _ = ports.speaker.try_send(piece);
                }
            };
            let run = run_call(Arc::new(TokioRuntime), Arc::new(wire), from_relay, channels, engine);
            tokio::join!(run, listen).0
        })
    };
    Side { sound, reports, stats, trace, events, heard, relay, engine }
}

/// A call that was just answered: both sides are connected and have their
/// devices open, and the microphones pass if `passing`.
fn call(caller: Setup, callee: Setup, passing: bool) -> (Side, Side) {
    let (to_caller, caller_events) = async_channel::unbounded();
    let (to_callee, callee_events) = async_channel::unbounded();
    let traces = [Arc::new(Trace::new(true)), Arc::new(Trace::new(true))];
    let taps = traces.each_ref().map(|t| t.dial("203.0.113.7:3478".parse().unwrap()));
    let wire = |me: usize, relay, back: &async_channel::Sender<_>, other: &async_channel::Sender<_>| {
        back.try_send(RelayTransportEvent::Connected).unwrap();
        Wire {
            relay,
            since: Instant::now(),
            back: back.clone(),
            other: other.clone(),
            dice: AtomicU32::new(0x9E37_79B9),
            mine: taps[me].clone(),
            theirs: taps[1 - me].clone(),
        }
    };
    let a = wire(0, caller.relay, &to_caller, &to_callee);
    let b = wire(1, callee.relay, &to_callee, &to_caller);
    let [of_caller, of_callee] = traces;
    let sides =
        (side(caller, true, of_caller, a, caller_events), side(callee, false, of_callee, b, callee_events));
    for side in [&sides.0, &sides.1] {
        side.sound.open();
        if passing {
            side.sound.pass_microphone();
        }
    }
    sides
}

/// A voice of one tone.
fn voice(tone: u32) -> Setup {
    Setup::new(devices(&format!("audiotestsrc is-live=true wave=sine freq={tone} volume=0.5")))
}

/// Devices that cannot be opened at all.
fn no_devices() -> Setup {
    let nothing = Some("no-such-element".to_string());
    let launcher = "/no/such/program".into();
    Setup::new(Devices { microphone: nothing.clone(), sink: nothing, launcher, ..Devices::default() })
}

async fn can_run() -> bool {
    has_elements("audiotestsrc", true).await
}

#[tokio::test(flavor = "multi_thread")]
async fn tone_reaches_the_other_side() {
    if !can_run().await {
        return;
    }
    let (a, b) = call(voice(440), voice(620), true);
    let within = Duration::from_secs(5);
    tokio::join!(b.hears(440.0, within), a.hears(620.0, within));
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opus() {
    if !can_run().await {
        return;
    }
    let (a, b) = call(voice(440).audio(AudioConfig::OPUS_PCM), voice(620).audio(AudioConfig::OPUS_PCM), true);
    let within = Duration::from_secs(5);
    tokio::join!(b.hears(440.0, within), a.hears(620.0, within));
    for side in [&a, &b] {
        let stats = side.stats();
        assert_eq!((stats.outbound_frames_without_encoder, stats.rtp_payload_type_unexpected), (0, 0));
    }
    a.close().await;
    b.close().await;
}

/// The fault that made calls end in "Reconnecting…": no devices, and with them
/// nothing on the wire.
#[tokio::test(flavor = "multi_thread")]
async fn no_microphone_still_sends() {
    for audio in [AudioConfig::MLOW_PCM, AudioConfig::OPUS_PCM] {
        let (mut a, b) = call(no_devices().audio(audio), no_devices().audio(audio), true);
        while !matches!(a.reports.recv().await, Some(SoundEvent::GaveUp { .. })) {}
        tokio::time::sleep(Duration::from_millis(500)).await;
        let before = b.stats().rtp_received;
        tokio::time::sleep(Duration::from_secs(2)).await;
        let packets = b.stats().rtp_received - before;
        assert!((30..=37).contains(&packets), "{packets} packets in two seconds, {audio:?}");
        assert_eq!(a.sound.counters().snapshot().mic, 0);
        a.close().await;
        b.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ringing_sends_no_room_sound() {
    if !can_run().await {
        return;
    }
    let (a, b) = call(voice(440), voice(620), false);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(a.sound.counters().snapshot().mic > 20);
    assert!(b.stats().rtp_received > 20);
    let loudest = lock(&b.heard).iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(loudest < 10, "the room was heard before the answer: {loudest}");
    a.sound.pass_microphone();
    b.hears(440.0, Duration::from_secs(5)).await;
    a.close().await;
    b.close().await;
}

fn short() -> Timing {
    Timing {
        no_media_note: Duration::from_millis(800),
        first_media: Duration::from_secs(3),
        lost_media: Duration::from_secs(2),
        stall: Duration::from_millis(500),
        look: Duration::from_millis(50),
        ..Timing::default()
    }
}

/// Whichever side placed the call, who hears nothing ends it, and not before
/// its time.
#[tokio::test(flavor = "multi_thread")]
async fn one_way_is_connection_lost() {
    let t = short();
    for deaf_caller in [true, false] {
        let (mute, talks) = (Relay::Swallow, Relay::Clean);
        let (from_caller, from_callee) = if deaf_caller { (talks, mute) } else { (mute, talks) };
        let (a, b) = call(no_devices().relay(from_caller), no_devices().relay(from_callee), true);
        let (deaf, hears) = if deaf_caller { (&a, &b) } else { (&b, &a) };
        let (end, after, notes) = deaf.watch(&t, Instant::now()).await;
        assert_eq!((end, notes), (End::ConnectionLost, 1));
        assert!(after >= t.first_media && after < t.first_media + Duration::from_secs(1), "{after:?}");
        assert_eq!(deaf.stats().rtp_received, 0);
        assert!(hears.stats().rtp_received > 20);
        a.close().await;
        b.close().await;
    }
}

/// Media that is late but comes keeps the call; only the log says so.
#[tokio::test(flavor = "multi_thread")]
async fn late_media_is_not_the_end() {
    let t = short();
    let late = Relay::Late(t.first_media * 3 / 4);
    let (a, b) = call(no_devices(), no_devices().relay(late), true);
    let answered = Instant::now();
    let watched = tokio::time::timeout(t.first_media + Duration::from_secs(2), a.watch(&t, answered)).await;
    assert!(watched.is_err(), "the call ended: {watched:?}");
    assert!(a.stats().rtp_received > 20);
    // The other side goes away: that is the end, after a while.
    let mut progress = Progress::default();
    progress.answer(answered);
    assert_eq!(a.sample(&mut progress, Instant::now(), &t), Stage::Active);
    b.close().await;
    let mut seen = Vec::new();
    let end = loop {
        tokio::time::sleep(t.look).await;
        let stage = a.sample(&mut progress, Instant::now(), &t);
        if seen.last() != Some(&stage) {
            seen.push(stage);
        }
        if let Stage::End(end) = stage {
            break end;
        }
    };
    assert_eq!(end, End::ConnectionLost);
    assert!(seen.ends_with(&[Stage::Reconnecting, Stage::End(End::ConnectionLost)]), "{seen:?}");
    a.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_and_wedged_relay() {
    let refused = call(no_devices().relay(Relay::Refuse(486)), no_devices(), true);
    assert_eq!(refused.0.end(Duration::from_secs(5)).await, CallEvent::RelayAllocateFailed(486));
    let wedged = call(no_devices().relay(Relay::Mute), no_devices(), true);
    // Ten seconds in the library.
    assert_eq!(wedged.0.end(Duration::from_secs(15)).await, CallEvent::RelayAllocateTimedOut);
    for side in [refused.0, refused.1, wedged.0, wedged.1] {
        side.close().await;
    }
}

/// Packets that cannot be read do not count as received, so the log can tell
/// a wrong key from a relay that delivers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_key() {
    let (a, b) = call(no_devices(), Setup { key: vec![7; 32], ..no_devices() }, true);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let stats = b.stats();
    assert!(stats.srtp_unprotect_failed > 10, "{stats:?}");
    assert_eq!(stats.rtp_received, 0);
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_percent_loss() {
    if !can_run().await {
        return;
    }
    let (a, b) = call(voice(440).relay(Relay::Loss(10)), voice(620), true);
    let mut progress = Progress::default();
    progress.answer(Instant::now());
    b.hears(440.0, Duration::from_secs(5)).await;
    let t = Timing::default();
    for _ in 0..60 {
        tokio::time::sleep(t.look).await;
        b.sample(&mut progress, Instant::now(), &t);
    }
    assert!(matches!(progress.quality(), Some(0 | 1)), "{:?} {:?}", progress.quality(), b.stats());
    b.hears(440.0, Duration::from_millis(500)).await;
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn relay_drops() {
    let (a, b) = call(no_devices(), no_devices(), true);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(a.stats().rtp_received > 5);
    a.relay.try_send(RelayTransportEvent::Disconnected(RelayDisconnectReason::Closed)).unwrap();
    // The library tells it with these words.
    let end = CallEvent::Closed(a.close().await);
    assert_eq!(end, CallEvent::Closed(MediaCloseReason::RelayDisconnected));
    assert_eq!(End::of_event(&end), Some(End::ConnectionLost));
    b.close().await;
}
