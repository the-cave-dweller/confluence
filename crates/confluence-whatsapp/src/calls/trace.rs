//! What a call writes to the log, so that one call on the device tells what
//! was wrong with it.
//!
//! Every line is `[call] {id} ...`. It holds no address of a person, no name
//! and no sound; the address of the relay is the only one.

use std::fmt::Display;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use whatsapp_rust::TokioRuntime;
use whatsapp_rust::types::call::CallAction as Signal;
use whatsapp_rust::voip::transport::RelayMediaChannelFactory;
use whatsapp_rust::voip::{
    CallEvent, RelayEndpointParams, RelayResult, RelayTransportFactory, RelayTransportProvider,
};
use whatsapp_rust::wacore::runtime::Runtime;
use whatsapp_rust::wacore::voip::demux::{RelayPacketKind, classify_relay_packet};
use whatsapp_rust::wacore::voip::tap::{PacketDir, PacketTap, TappedFactory};
use whatsapp_rust::wacore::voip::{rtp, stun};
use whatsapp_rust::wacore::voip_control::media_stats::CallMediaStats;

use super::sound::{Snapshot, SoundEvent};
use super::state::Arrived;
use crate::shared::lock;

/// Writes one line about a call.
pub fn say(id: &str, text: impl Display) {
    log::info!("[call] {id} {text}");
}

/// Packets that went to and came from the relay.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Wire {
    /// STUN, RTCP and RTP.
    pub out: [u64; 3],
    pub r#in: [u64; 3],
    /// Anything else, both ways.
    pub other: u64,
    /// What arrived of the other side's sound. The library does not count
    /// packets that never came.
    pub sound: Arrived,
}

/// Payload types of sound: Opus, and MLow in its three forms.
const SOUND_OPUS: u8 = rtp::RTP_PAYLOAD_TYPE_OPUS;
const SOUND_FIRST: u8 = rtp::RTP_PAYLOAD_TYPE_MLOW;
const SOUND_LAST: u8 = SOUND_FIRST + 2;

const KINDS: [&str; 3] = ["stun", "rtcp", "rtp"];

/// Something that happened on the way to the relay for the first time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Note {
    AllocateSent,
    Allocated { ms: u32 },
    Refused { code: u16 },
    First { out: bool, kind: &'static str, ms: u32 },
}

impl Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Note::AllocateSent => write!(f, "relay allocate sent"),
            Note::Allocated { ms } => write!(f, "relay allocated {ms} ms after dial"),
            Note::Refused { code } => write!(f, "relay refused code={code}"),
            Note::First { out, kind, ms } => {
                write!(f, "first {} {kind} {ms} ms after dial", if *out { "out" } else { "in" })
            }
        }
    }
}

/// The numbers of the other side's sound packets. Packets come in on one task,
/// so its steps need not be one.
#[derive(Default)]
struct Row {
    /// The source and the highest number of it, or 0 before the first packet.
    last: AtomicU64,
    packets: AtomicU64,
    lost: AtomicU64,
}

impl Row {
    /// A longer step is a new beginning.
    const MAX_STEP: i16 = 500;

    fn take(&self, packet: &[u8]) {
        let Some(header) = rtp::parse_rtp_header(packet) else { return };
        if !matches!(header.payload_type, SOUND_OPUS | SOUND_FIRST..=SOUND_LAST) {
            return;
        }
        self.packets.fetch_add(1, Relaxed);
        let source = 1 << 48 | u64::from(header.ssrc) << 16;
        let last = self.last.load(Relaxed);
        let mut step = 1;
        if last >> 16 == source >> 16 {
            step = header.sequence_number.wrapping_sub(last as u16) as i16;
        }
        if step > 0 {
            self.last.store(source | u64::from(header.sequence_number), Relaxed);
            if step <= Self::MAX_STEP {
                self.lost.fetch_add(step as u64 - 1, Relaxed);
            }
        } else if step < 0 {
            // Late, not lost.
            self.lost.store(self.lost.load(Relaxed).saturating_sub(1), Relaxed);
        }
    }
}

/// One connection to a relay. Runs on the way of every packet: it only counts,
/// takes no lock and allocates nothing.
pub struct Dial {
    at: Instant,
    /// The three kinds going out, then coming in.
    packets: [AtomicU64; 6],
    other: AtomicU64,
    sound: Row,
    /// Which notes were already made, one bit each.
    noted: AtomicU32,
    notes: async_channel::Sender<Note>,
}

impl Dial {
    fn new(notes: async_channel::Sender<Note>) -> Self {
        Dial {
            at: Instant::now(),
            packets: Default::default(),
            other: AtomicU64::new(0),
            sound: Row::default(),
            noted: AtomicU32::new(0),
            notes,
        }
    }

    fn note(&self, bit: usize, note: Note) {
        let bit = 1 << bit;
        if self.noted.load(Relaxed) & bit == 0 && self.noted.fetch_or(bit, Relaxed) & bit == 0 {
            let _ = self.notes.try_send(note);
        }
    }

    fn ms(&self) -> u32 {
        self.at.elapsed().as_millis() as u32
    }
}

impl PacketTap for Dial {
    fn on_packet(&self, dir: PacketDir, data: &[u8]) {
        let out = dir == PacketDir::Outbound;
        let kind = match classify_relay_packet(data) {
            RelayPacketKind::Stun => 0,
            RelayPacketKind::Rtcp => 1,
            RelayPacketKind::Rtp => 2,
            _ => {
                self.other.fetch_add(1, Relaxed);
                return;
            }
        };
        let slot = if out { kind } else { 3 + kind };
        self.packets[slot].fetch_add(1, Relaxed);
        self.note(slot, Note::First { out, kind: KINDS[kind], ms: self.ms() });
        if kind == 2 && !out {
            self.sound.take(data);
        }
        if kind == 0 {
            match stun::stun_message_type(data) {
                Some(stun::MSG_ALLOCATE_REQUEST) if out => self.note(6, Note::AllocateSent),
                Some(stun::MSG_ALLOCATE_SUCCESS) if !out => self.note(7, Note::Allocated { ms: self.ms() }),
                Some(stun::MSG_ALLOCATE_ERROR) if !out => {
                    self.note(8, Note::Refused { code: stun::parse_stun_error_code(data).unwrap_or(0) });
                }
                _ => {}
            }
        }
    }
}

#[derive(Default)]
struct Current {
    /// `None` until the network gave the call an id.
    id: Option<String>,
    /// A call that changes its relay dials again.
    dials: Vec<Arc<Dial>>,
}

/// Follows the packets of the call that is going on.
pub struct Trace {
    count: bool,
    current: Mutex<Current>,
    notes: (async_channel::Sender<Note>, async_channel::Receiver<Note>),
}

impl Trace {
    /// `count`: whether packets are counted. It costs one more step for each;
    /// without it a call shows no quality.
    pub fn new(count: bool) -> Self {
        Trace { count, current: Mutex::default(), notes: async_channel::bounded(64) }
    }

    /// Starts with a new call.
    pub fn begin(&self, id: Option<&str>) {
        *lock(&self.current) = Current { id: id.map(str::to_string), dials: Vec::new() };
        while self.notes.1.try_recv().is_ok() {}
    }

    pub fn name(&self, id: &str) {
        lock(&self.current).id = Some(id.to_string());
    }

    /// The next thing that happened on the way to the relay.
    pub async fn note(&self) -> String {
        match self.notes.1.recv().await {
            Ok(note) => note.to_string(),
            Err(_) => std::future::pending().await,
        }
    }

    pub fn wire(&self) -> Wire {
        let mut wire = Wire::default();
        for dial in &lock(&self.current).dials {
            for (i, packets) in dial.packets.iter().enumerate() {
                let side = if i < 3 { &mut wire.out } else { &mut wire.r#in };
                side[i % 3] += packets.load(Relaxed);
            }
            wire.other += dial.other.load(Relaxed);
            wire.sound.packets += dial.sound.packets.load(Relaxed);
            wire.sound.lost += dial.sound.lost.load(Relaxed);
        }
        wire
    }

    pub fn dial(&self, addr: SocketAddr) -> Arc<Dial> {
        let dial = Arc::new(Dial::new(self.notes.0.clone()));
        let mut current = lock(&self.current);
        say(current.id.as_deref().unwrap_or("-"), format_args!("relay dial addr={addr}"));
        current.dials.push(dial.clone());
        dial
    }
}

/// Dials relays as the library would by itself, and lets `Trace` watch.
pub struct Traced(pub Arc<Trace>);

#[async_trait::async_trait]
impl RelayTransportProvider for Traced {
    async fn factory(&self, relay: &RelayEndpointParams) -> RelayResult<Arc<dyn RelayTransportFactory>> {
        // The rest of `relay` is secret.
        let dial = self.0.dial(relay.addr);
        let runtime: Arc<dyn Runtime> = Arc::new(TokioRuntime);
        let plain = Arc::new(RelayMediaChannelFactory::new(relay.addr, runtime.clone()));
        if !self.0.count {
            return Ok(plain);
        }
        Ok(Arc::new(TappedFactory::new(plain, dial, runtime)))
    }
}

/// The counters of a call in one line, totals since it began. `camera`: the
/// pictures of our camera, in a video call.
///
/// Two counters of the library stay at zero with sound in samples or in Opus,
/// so two values are put together here: `dec` holds the frames of both
/// decoders, and `played` the pieces that the call had for the speaker,
/// whether or not it took them (`spk`).
pub fn line(t: u64, n: &Snapshot, m: &CallMediaStats, w: &Wire, ready: bool, camera: Option<u64>) -> String {
    let ([out_stun, out_rtcp, out_rtp], [in_stun, in_rtcp, in_rtp]) = (w.out, w.r#in);
    let mut line = format!(
        "t={t} mic={} fill={} mic_drop={} bad={} peak={} spk={} rtp_in={} dec={} played={} conceal={} unprot_fail={} \
         pt_bad={}/{} no_enc={} sink_drop={} in_drop={} ready={ready} \
         | wire out stun={out_stun} rtcp={out_rtcp} rtp={out_rtp} in stun={in_stun} rtcp={in_rtcp} rtp={in_rtp} \
         other={} lost={}",
        n.mic,
        n.fill,
        n.mic_drop,
        n.bad,
        n.peak,
        n.spk,
        m.rtp_received,
        m.audio_frames_decoded + m.foreign_frames_decoded,
        n.spk + n.spk_drop + u64::from(m.audio_sink_dropped),
        m.audio_frames_concealed,
        m.srtp_unprotect_failed,
        m.rtp_payload_type_unexpected,
        m.last_unexpected_payload_type,
        m.outbound_frames_without_encoder,
        m.audio_sink_dropped,
        m.inbound_pipe_dropped,
        w.other,
        w.sound.lost,
    );
    if let Some(camera) = camera {
        line += &format!(
            " | video in={} fail={} lost={} audio_in_video={} cam={camera}",
            m.video_rtp_received, m.video_srtp_unprotect_failed, m.video_rtp_lost, m.piggybacked_audio_received,
        );
    }
    line
}

/// A signal of the network: its name and the reason it gives.
pub fn signal_text(signal: &Signal) -> String {
    let (name, reason) = match signal {
        Signal::Offer { .. } => ("offer", None),
        Signal::OfferNotice { .. } => ("offer_notice", None),
        Signal::PreAccept { .. } => ("preaccept", None),
        Signal::Accept { .. } => ("accept", None),
        Signal::Transport { .. } => ("transport", None),
        Signal::RelayLatency { .. } => ("relaylatency", None),
        Signal::Reject { reason, .. } => ("reject", reason.as_deref()),
        Signal::Terminate { reason, .. } => ("terminate", reason.as_deref()),
        Signal::VideoState { .. } => ("video", None),
        Signal::MuteV2 { .. } => ("mute", None),
        _ => ("other", None),
    };
    format!("signal {name} reason={}", reason.unwrap_or("-"))
}

/// An event of the library without anything personal in it: several hold the
/// address of the other person, and some hold sound.
pub fn event_text(event: &CallEvent) -> String {
    use CallEvent::*;
    match event {
        RelayAllocated => "RelayAllocated".into(),
        MediaConnected => "MediaConnected".into(),
        ForeignAudio(sound) => format!("ForeignAudio bytes={}", sound.len()),
        ForeignGroupAudio(_) => "ForeignGroupAudio".into(),
        AudioFormatMismatch { expected_rate, received_rates } => {
            format!("AudioFormatMismatch expected={expected_rate} received={received_rates:?}")
        }
        RelayAllocateFailed(code) => format!("RelayAllocateFailed code={code}"),
        RelayAllocateTimedOut => "RelayAllocateTimedOut".into(),
        MediaSetupFailed(why) => format!("MediaSetupFailed {why}"),
        RelayReconnectTimedOut => "RelayReconnectTimedOut".into(),
        PeerVideoStateChanged { state, orientation, .. } => {
            format!("PeerVideoStateChanged state={state:?} orientation={orientation:?}")
        }
        VideoKeyframeNeeded => "VideoKeyframeNeeded".into(),
        GroupUpdated(_) => "GroupUpdated".into(),
        WaitingRoomUpdated(_) => "WaitingRoomUpdated".into(),
        WaitingRoomHeartbeatFailed => "WaitingRoomHeartbeatFailed".into(),
        GroupControlRejected { control } => format!("GroupControlRejected control={control:?}"),
        GroupRekeyFailed => "GroupRekeyFailed".into(),
        HandRaised { raised, .. } => format!("HandRaised raised={raised}"),
        ScreenShareChanged { .. } => "ScreenShareChanged".into(),
        PeerMuteChanged { muted, .. } => format!("PeerMuteChanged muted={muted}"),
        Reaction { removed, .. } => format!("Reaction removed={removed}"),
        RtcpReceived { packet_types, reports_audio, reports_video, .. } => {
            format!("RtcpReceived types={packet_types:?} audio={reports_audio} video={reports_video}")
        }
        OutboundMediaDropped { video_access_units, packets } => {
            format!("OutboundMediaDropped pictures={video_access_units} packets={packets}")
        }
        AudioSilent { silent_for_ms, rtp_received, frames_produced, dominant_reason } => format!(
            "AudioSilent silent_for_ms={silent_for_ms} rtp_received={rtp_received} frames_produced={frames_produced} \
             dominant_reason={dominant_reason:?}"
        ),
        AudioCodecSwitched { from, to, packets_observed, .. } => {
            format!("AudioCodecSwitched from={from:?} to={to:?} packets={packets_observed}")
        }
        AudioCodecSourceIsFixed { sending, peer_expects, .. } => {
            format!("AudioCodecSourceIsFixed sending={sending:?} peer_expects={peer_expects:?}")
        }
        AudioReceptionStalled { silent_for_ms } => format!("AudioReceptionStalled silent_for_ms={silent_for_ms}"),
        Closed(why) => format!("Closed {why:?}"),
        _ => "other".into(),
    }
}

pub fn sound_text(event: &SoundEvent) -> Option<String> {
    Some(match event {
        SoundEvent::Started(s) => format!(
            "sound backend={} attempt={} source={} port={} sink={} port={} echo={} rate={}",
            s.backend, s.attempt, s.source.name, s.source.port, s.sink.name, s.sink.port, s.echo, s.rate
        ),
        SoundEvent::Stopped { why } => format!("sound stopped: {why}"),
        SoundEvent::NoMicrophone => "sound has no microphone".into(),
        SoundEvent::SilentMicrophone => "sound: the microphone gives only silence".into(),
        SoundEvent::MicrophoneBack => "sound: the microphone is back".into(),
        SoundEvent::GaveUp { attempts, why, skipped } => {
            format!("sound gave up after {attempts} attempts: {why}; skipped {skipped}")
        }
        // The caller knows since when.
        SoundEvent::FirstFrame => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::prelude::Jid;

    #[test]
    fn the_counter_line_reads_as_it_should() {
        let n = Snapshot { mic: 16, fill: 1, mic_drop: 2, bad: 3, peak: 1200, spk: 50, spk_drop: 2 };
        let mut m = CallMediaStats::default();
        m.rtp_received = 17;
        m.audio_frames_decoded = 11;
        m.foreign_frames_decoded = 4;
        m.audio_frames_concealed = 4;
        m.srtp_unprotect_failed = 5;
        m.rtp_payload_type_unexpected = 6;
        m.last_unexpected_payload_type = 111;
        m.outbound_frames_without_encoder = 7;
        m.audio_sink_dropped = 8;
        m.inbound_pipe_dropped = 9;
        m.video_rtp_received = 30;
        m.video_srtp_unprotect_failed = 31;
        m.video_rtp_lost = 32;
        m.piggybacked_audio_received = 33;
        let w = Wire { out: [21, 22, 23], r#in: [24, 25, 26], other: 27, sound: Arrived { packets: 26, lost: 28 } };
        let expected = "t=12 mic=16 fill=1 mic_drop=2 bad=3 peak=1200 spk=50 rtp_in=17 dec=15 played=60 conceal=4 \
                        unprot_fail=5 pt_bad=6/111 no_enc=7 sink_drop=8 in_drop=9 ready=true | wire out stun=21 \
                        rtcp=22 rtp=23 in stun=24 rtcp=25 rtp=26 other=27 lost=28";
        assert_eq!(line(12, &n, &m, &w, true, None), expected);
        let video = line(12, &n, &m, &w, true, Some(34));
        assert_eq!(video, format!("{expected} | video in=30 fail=31 lost=32 audio_in_video=33 cam=34"));
    }

    /// A STUN message without attributes.
    fn stun_packet(kind: u16) -> Vec<u8> {
        let mut packet = kind.to_be_bytes().to_vec();
        packet.extend([0, 0, 0x21, 0x12, 0xA4, 0x42]);
        packet.extend([7; 12]);
        packet
    }

    #[test]
    fn packets_are_counted_by_kind_and_noted_once() {
        let trace = Trace::new(true);
        trace.begin(Some("CALL"));
        let dial = trace.dial("203.0.113.7:3478".parse().unwrap());
        let (out, r#in) = (PacketDir::Outbound, PacketDir::Inbound);
        let mut rtp = vec![0x80, 120];
        rtp.extend([0; 30]);
        let mut rtcp = vec![0x80, 200, 0, 6];
        rtcp.extend([0; 24]);
        let mut refused = stun_packet(stun::MSG_ALLOCATE_ERROR);
        // An error code attribute: class 4, number 86.
        refused[3] = 8;
        refused.extend([0, 9, 0, 4, 0, 0, 4, 86]);
        for (dir, packet) in [
            (out, stun_packet(stun::MSG_ALLOCATE_REQUEST)),
            (out, stun_packet(stun::MSG_ALLOCATE_REQUEST)),
            (r#in, stun_packet(stun::MSG_ALLOCATE_SUCCESS)),
            (out, stun_packet(stun::MSG_WHATSAPP_PING)),
            (r#in, refused),
            (out, rtp.clone()),
            (out, rtp.clone()),
            (r#in, rtp),
            (r#in, rtcp),
            (r#in, vec![1]),
        ] {
            dial.on_packet(dir, &packet);
        }
        // A second connection of the same call adds to the first.
        trace.dial("203.0.113.8:3480".parse().unwrap()).on_packet(out, &[0x80, 120, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let sound = Arrived { packets: 1, lost: 0 };
        assert_eq!(trace.wire(), Wire { out: [3, 0, 3], r#in: [2, 1, 1], other: 1, sound });

        let notes: Vec<String> = std::iter::from_fn(|| trace.notes.1.try_recv().ok()).map(|n| n.to_string()).collect();
        let starts = |with: &str| notes.iter().filter(|n| n.starts_with(with)).count();
        assert_eq!(starts("relay allocate sent"), 1);
        assert_eq!(starts("relay allocated "), 1);
        assert_eq!(starts("relay refused code=486"), 1);
        assert_eq!((starts("first out stun"), starts("first in stun")), (1, 1));
        // One for each connection.
        assert_eq!((starts("first out rtp"), starts("first in rtp"), starts("first in rtcp")), (2, 1, 1));

        trace.begin(None);
        assert_eq!(trace.wire(), Wire::default());
    }

    #[test]
    fn packets_that_never_came_are_counted() {
        let row = Row::default();
        let packet = |kind: u8, number: u16, source: u8| {
            let mut packet = vec![0x80, kind];
            packet.extend(number.to_be_bytes());
            packet.extend([0, 0, 0, 0, 0, 0, 0, source, 1, 2, 3, 4]);
            row.take(&packet);
        };
        let counts = || (row.packets.load(Relaxed), row.lost.load(Relaxed));
        for number in [65_534, 65_535, 0, 1] {
            packet(120, number, 1);
        }
        assert_eq!(counts(), (4, 0));
        // 2 to 4 are missing, and 3 is only late.
        packet(121, 5, 1);
        assert_eq!(counts(), (5, 3));
        packet(120, 3, 1);
        assert_eq!(counts(), (6, 2));
        // Pictures have numbers of their own, and so has a new source.
        packet(97, 900, 1);
        packet(120, 700, 2);
        packet(120, 701, 2);
        assert_eq!(counts(), (8, 2));
        // Too far to be a loss.
        packet(120, 9_000, 2);
        assert_eq!(counts(), (9, 2));
    }

    #[test]
    fn nothing_personal_reaches_the_log() {
        let who: Jid = "34600111222@s.whatsapp.net".parse().unwrap();
        let events = [
            CallEvent::PeerMuteChanged { participant: who.clone(), muted: true },
            CallEvent::HandRaised { participant: who.clone(), raised: true },
            CallEvent::ForeignAudio(vec![1, 2, 3].into()),
        ];
        let texts = events.map(|e| event_text(&e));
        assert_eq!(texts, ["PeerMuteChanged muted=true", "HandRaised raised=true", "ForeignAudio bytes=3"]);
        let signal = Signal::Reject { call_id: "CALL".into(), call_creator: who, reason: Some("busy".into()) };
        assert_eq!(signal_text(&signal), "signal reject reason=busy");
    }
}
