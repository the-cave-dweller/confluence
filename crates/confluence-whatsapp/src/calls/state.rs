//! What is known of a call and what follows from it. Nothing here waits or
//! touches the network: facts and times go in, states come out.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use whatsapp_rust::voip::CallEvent;
use whatsapp_rust::wacore::voip_control::MediaCloseReason;
use whatsapp_rust::wacore::voip_control::media_stats::CallMediaStats;

use super::sound::SoundTiming;

/// Why a call ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Hangup,
    Declined,
    Busy,
    Missed,
    ConnectionLost,
    Failed,
    Elsewhere,
    NoAudio,
}

impl End {
    /// The word the interfaces know it by.
    pub fn as_str(self) -> &'static str {
        match self {
            End::Hangup => "hangup",
            End::Declined => "declined",
            End::Busy => "busy",
            End::Missed => "missed",
            End::ConnectionLost => "connection_lost",
            End::Failed => "failed",
            End::Elsewhere => "elsewhere",
            End::NoAudio => "no_audio",
        }
    }

    /// What a `<terminate>` from the network says.
    pub fn of_terminate(reason: Option<&str>, answered: bool, outgoing: bool) -> End {
        match reason {
            Some("accepted_elsewhere") => End::Elsewhere,
            Some("rejected_elsewhere") => End::Declined,
            Some("timeout") => End::Missed,
            _ if answered || outgoing => End::Hangup,
            _ => End::Missed,
        }
    }

    /// What an event of the library means for the call, if it is its end.
    pub fn of_event(event: &CallEvent) -> Option<End> {
        match event {
            // After the last one the library hangs up by itself.
            CallEvent::RelayAllocateFailed(_)
            | CallEvent::RelayAllocateTimedOut
            | CallEvent::MediaSetupFailed(_)
            | CallEvent::AudioFormatMismatch { .. } => Some(End::Failed),
            CallEvent::RelayReconnectTimedOut => Some(End::ConnectionLost),
            CallEvent::Closed(MediaCloseReason::SetupFailed(_)) => Some(End::Failed),
            // Also `Local`: when the network ended the call its signal says
            // why, and that comes first.
            CallEvent::Closed(_) => Some(End::ConnectionLost),
            _ => None,
        }
    }
}

/// Every delay of a call. Tests shorten them.
#[derive(Clone, Debug)]
pub struct Timing {
    /// How long an incoming call may ring.
    pub ring_in: Duration,
    /// How long a placed call may ring.
    pub ring_out: Duration,
    /// How long another device may take to ring after one said it is busy.
    pub busy_grace: Duration,
    /// Without media for this long after the answer, the log says so.
    pub no_media_note: Duration,
    /// Without media for this long after the answer, the call ends.
    pub first_media: Duration,
    /// Media that stopped for this long ends the call.
    pub lost_media: Duration,
    /// Media that stopped for this long shows as reconnecting.
    pub stall: Duration,
    /// How often the counters are read.
    pub look: Duration,
    /// How often they are written to the log.
    pub tick: Duration,
    /// How long the network's reason may come after the end itself.
    pub settle: Duration,
    /// How long telling the other side about the end may take.
    pub farewell: Duration,
    /// The stretch the quality is measured over.
    pub quality_window: Duration,
    /// How long a new quality has to hold before it is shown.
    pub quality_hold: Duration,
    pub sound: SoundTiming,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ring_in: Duration::from_secs(60),
            ring_out: Duration::from_secs(90),
            busy_grace: Duration::from_secs(2),
            no_media_note: Duration::from_secs(8),
            first_media: Duration::from_secs(20),
            lost_media: Duration::from_secs(30),
            stall: Duration::from_secs(3),
            look: Duration::from_millis(200),
            tick: Duration::from_secs(1),
            settle: Duration::from_millis(500),
            farewell: Duration::from_secs(2),
            quality_window: Duration::from_secs(5),
            quality_hold: Duration::from_secs(3),
            sound: SoundTiming::default(),
        }
    }
}

/// What the devices of the person called have said while it rings.
#[derive(Default, Debug)]
pub struct Ring {
    /// One of them rings.
    pub ringing: bool,
    busy: bool,
}

/// What to do about a device that refused the call.
#[derive(PartialEq, Eq, Debug)]
pub enum Refusal {
    /// It speaks for itself only.
    Ignore,
    /// The call ends unless another device rings soon.
    Wait,
    End(End),
}

impl Ring {
    pub fn rejected(&mut self, reason: Option<&str>) -> Refusal {
        match reason {
            // That device could not read the offer; the others can.
            Some("enc") => Refusal::Ignore,
            Some("busy") => {
                self.busy = true;
                if self.ringing { Refusal::Ignore } else { Refusal::Wait }
            }
            _ => Refusal::End(End::Declined),
        }
    }

    /// Whether everybody asked turned out to be busy, once the grace is over.
    pub fn is_busy(&self) -> bool {
        self.busy && !self.ringing
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum SoundState {
    /// The devices are not open, or are being opened again.
    #[default]
    Opening,
    Running,
    GaveUp,
}

#[derive(Clone, Default, Debug)]
pub struct Facts {
    pub answered: bool,
    /// The library has a relay and the keys. It proves no sound.
    pub ready: bool,
    /// When something of the other side was first received.
    pub media: Option<Instant>,
    pub answered_at: Option<Instant>,
    /// When something of the other side was last received.
    pub last_media: Option<Instant>,
    pub sound: SoundState,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// Nobody has answered yet.
    Waiting,
    Connecting,
    Active,
    Reconnecting,
    End(End),
}

pub fn stage(f: &Facts, now: Instant, t: &Timing) -> Stage {
    if f.sound == SoundState::GaveUp {
        return Stage::End(End::NoAudio);
    }
    if !f.answered {
        return Stage::Waiting;
    }
    let since = |at: Option<Instant>| at.map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
    if f.media.is_none() {
        let waited = since(f.answered_at);
        return if waited >= t.first_media { Stage::End(End::ConnectionLost) } else { Stage::Connecting };
    }
    match since(f.last_media) {
        quiet if quiet >= t.lost_media => Stage::End(End::ConnectionLost),
        quiet if quiet >= t.stall => Stage::Reconnecting,
        _ => Stage::Active,
    }
}

/// What the relay delivered of the other side's sound.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Arrived {
    pub packets: u64,
    /// Packets that never came, seen by the gaps in their numbers.
    pub lost: u64,
}

/// Follows the counters of the library and turns them into facts.
#[derive(Default, Debug)]
pub struct Progress {
    pub facts: Facts,
    received: u64,
    noted: bool,
    quality: Quality,
}

impl Progress {
    pub fn answer(&mut self, now: Instant) {
        self.facts.answered = true;
        self.facts.answered_at.get_or_insert(now);
    }

    /// Takes the counters in; `peer_muted` keeps the quality as it is.
    pub fn sample(
        &mut self,
        now: Instant,
        stats: &CallMediaStats,
        arrived: Arrived,
        peer_muted: bool,
        t: &Timing,
    ) -> Stage {
        let received = [stats.rtp_received, stats.piggybacked_audio_received, stats.video_rtp_received];
        let received = received.into_iter().map(u64::from).sum();
        if received > self.received {
            self.received = received;
            self.facts.media.get_or_insert(now);
            self.facts.last_media = Some(now);
        }
        let stage = stage(&self.facts, now, t);
        self.quality.sample(now, arrived, u64::from(stats.audio_frames_concealed), stage, peer_muted, t);
        stage
    }

    /// The library says that nothing arrives any more. It measures from the
    /// last packet, which is more exact than reading counters now and then.
    pub fn stalled(&mut self, now: Instant, silent: Duration) {
        if let (Some(last), Some(at)) = (self.facts.last_media, now.checked_sub(silent)) {
            self.facts.last_media = Some(last.min(at));
        }
    }

    /// How long the call has waited for media, once, when it gets long.
    pub fn late(&mut self, now: Instant, t: &Timing) -> Option<Duration> {
        let waited = now.saturating_duration_since(self.facts.answered_at?);
        if self.noted || self.facts.media.is_some() || waited < t.no_media_note {
            return None;
        }
        self.noted = true;
        Some(waited)
    }

    pub fn quality(&self) -> Option<u8> {
        self.quality.shown
    }
}

/// Up to this share of the sound may be missing in a good call.
const GOOD: f32 = 0.03;
/// Up to this one in a fair call.
const FAIR: f32 = 0.10;

#[derive(Default, Debug)]
struct Quality {
    /// What arrived and how many frames could not be read, over time.
    samples: VecDeque<(Instant, Arrived, u64)>,
    /// A value that differs from the one shown, and since when.
    next: Option<(u8, Instant)>,
    shown: Option<u8>,
}

impl Quality {
    fn sample(&mut self, now: Instant, arrived: Arrived, unread: u64, stage: Stage, peer_muted: bool, t: &Timing) {
        self.samples.push_back((now, arrived, unread));
        // One sample older than the window stays, to measure from.
        while self.samples.get(1).is_some_and(|s| now.saturating_duration_since(s.0) >= t.quality_window) {
            self.samples.pop_front();
        }
        match stage {
            // Known for some seconds already: no need to wait again.
            Stage::Reconnecting => {
                self.shown = Some(0);
                self.next = None;
            }
            Stage::Active if !peer_muted => {
                if let Some(value) = self.measure() {
                    self.offer(value, now, t.quality_hold);
                }
            }
            _ => self.next = None,
        }
    }

    fn measure(&self) -> Option<u8> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let packets = last.1.packets.saturating_sub(first.1.packets);
        let lost = last.1.lost.saturating_sub(first.1.lost);
        let unread = last.2.saturating_sub(first.2);
        if packets + lost == 0 {
            return None;
        }
        Some(match (lost + unread) as f32 / (packets + lost) as f32 {
            share if share < GOOD => 2,
            share if share < FAIR => 1,
            _ => 0,
        })
    }

    /// Shows a value once it has held, so that the sign does not flicker.
    fn offer(&mut self, value: u8, now: Instant, hold: Duration) {
        if self.shown == Some(value) {
            self.next = None;
            return;
        }
        match self.next {
            Some((next, since)) if next == value => {
                if now.saturating_duration_since(since) >= hold {
                    self.shown = Some(value);
                    self.next = None;
                }
            }
            _ => self.next = Some((value, now)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn stats(received: u32) -> CallMediaStats {
        let mut stats = CallMediaStats::default();
        stats.rtp_received = received;
        stats
    }

    const NOTHING: Arrived = Arrived { packets: 0, lost: 0 };

    #[test]
    fn a_terminate_says_why() {
        let end = |reason, answered, outgoing| End::of_terminate(reason, answered, outgoing).as_str();
        for (answered, outgoing) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(end(Some("accepted_elsewhere"), answered, outgoing), "elsewhere");
            assert_eq!(end(Some("rejected_elsewhere"), answered, outgoing), "declined");
            assert_eq!(end(Some("timeout"), answered, outgoing), "missed");
        }
        for reason in [None, Some("group_call_ended"), Some("whatever")] {
            assert_eq!(end(reason, true, true), "hangup");
            assert_eq!(end(reason, true, false), "hangup");
            assert_eq!(end(reason, false, false), "missed");
            assert_eq!(end(reason, false, true), "hangup");
        }
    }

    #[test]
    fn events_of_the_library_that_end_a_call() {
        let closed = |why| End::of_event(&CallEvent::Closed(why));
        assert_eq!(End::of_event(&CallEvent::RelayAllocateFailed(486)), Some(End::Failed));
        assert_eq!(End::of_event(&CallEvent::RelayAllocateTimedOut), Some(End::Failed));
        assert_eq!(End::of_event(&CallEvent::MediaSetupFailed("dtls".into())), Some(End::Failed));
        assert_eq!(closed(MediaCloseReason::SetupFailed("dtls".into())), Some(End::Failed));
        let other_rate = CallEvent::AudioFormatMismatch { expected_rate: 16000, received_rates: vec![8000] };
        assert_eq!(End::of_event(&other_rate), Some(End::Failed));
        assert_eq!(End::of_event(&CallEvent::RelayReconnectTimedOut), Some(End::ConnectionLost));
        assert_eq!(closed(MediaCloseReason::RelayDisconnected), Some(End::ConnectionLost));
        assert_eq!(closed(MediaCloseReason::SendFailed("closed".into())), Some(End::ConnectionLost));
        assert_eq!(End::of_event(&CallEvent::MediaConnected), None);
        assert_eq!(End::of_event(&CallEvent::AudioReceptionStalled { silent_for_ms: 3000 }), None);
    }

    #[test]
    fn a_busy_device_does_not_speak_for_one_that_rings() {
        let mut alone = Ring::default();
        assert_eq!(alone.rejected(Some("busy")), Refusal::Wait);
        assert!(alone.is_busy());

        let mut other_rings = Ring::default();
        assert_eq!(other_rings.rejected(Some("busy")), Refusal::Wait);
        other_rings.ringing = true;
        assert!(!other_rings.is_busy());
        assert_eq!(other_rings.rejected(Some("busy")), Refusal::Ignore);
    }

    #[test]
    fn who_cannot_read_the_offer_never_ends_the_call() {
        let mut ring = Ring::default();
        assert_eq!(ring.rejected(Some("enc")), Refusal::Ignore);
        assert!(!ring.is_busy());
        assert_eq!(ring.rejected(None), Refusal::End(End::Declined));
        assert_eq!(ring.rejected(Some("something new")), Refusal::End(End::Declined));
    }

    #[test]
    fn stages_follow_the_facts() {
        let t = Timing::default();
        let start = Instant::now();
        // A relay that answers while the other phone rings changes nothing.
        let mut f = Facts { ready: true, ..Facts::default() };
        assert_eq!(stage(&f, start + 80 * SECOND, &t), Stage::Waiting);
        f.answered = true;
        f.answered_at = Some(start);
        for (after, expected) in [
            (0, Stage::Connecting),
            (8, Stage::Connecting),
            (19, Stage::Connecting),
            (20, Stage::End(End::ConnectionLost)),
        ] {
            assert_eq!(stage(&f, start + after * SECOND, &t), expected, "{after} s after the answer");
        }
        let media = start + 15 * SECOND;
        f.media = Some(media);
        f.last_media = Some(media);
        for (quiet, expected) in [
            (0, Stage::Active),
            (2, Stage::Active),
            (3, Stage::Reconnecting),
            (29, Stage::Reconnecting),
            (30, Stage::End(End::ConnectionLost)),
        ] {
            assert_eq!(stage(&f, media + quiet * SECOND, &t), expected, "{quiet} s after the last packet");
        }
        for answered in [false, true] {
            let given_up = Facts { answered, sound: SoundState::GaveUp, ..f.clone() };
            assert_eq!(stage(&given_up, media, &t), Stage::End(End::NoAudio));
        }
    }

    #[test]
    fn a_stall_recovers_and_the_first_media_stays() {
        let t = Timing::default();
        let start = Instant::now();
        let mut p = Progress::default();
        assert_eq!(p.sample(start, &stats(0), NOTHING, false, &t), Stage::Waiting);
        p.answer(start);
        // Answering twice does not restart the clock.
        p.answer(start + SECOND);
        assert_eq!(p.facts.answered_at, Some(start));
        assert_eq!(p.sample(start + SECOND, &stats(0), NOTHING, false, &t), Stage::Connecting);
        let first = start + 2 * SECOND;
        assert_eq!(p.sample(first, &stats(17), NOTHING, false, &t), Stage::Active);
        assert_eq!(p.sample(first + 4 * SECOND, &stats(17), NOTHING, false, &t), Stage::Reconnecting);
        assert_eq!(p.sample(first + 5 * SECOND, &stats(18), NOTHING, false, &t), Stage::Active);
        assert_eq!(p.facts.media, Some(first));
        // The library notices a stall between two samples.
        p.stalled(first + 6 * SECOND, 3 * SECOND);
        assert_eq!(p.sample(first + 6 * SECOND, &stats(18), NOTHING, false, &t), Stage::Reconnecting);
        assert_eq!(p.sample(first + 7 * SECOND, &stats(19), NOTHING, false, &t), Stage::Active);
        // Pictures alone also prove that the line works.
        let mut video = stats(19);
        video.video_rtp_received = 30;
        assert_eq!(p.sample(first + 12 * SECOND, &video, NOTHING, false, &t), Stage::Active);
    }

    #[test]
    fn a_stall_before_the_first_media_is_no_media() {
        let t = Timing::default();
        let now = Instant::now() + 10 * SECOND;
        let mut p = Progress::default();
        p.answer(now);
        p.stalled(now, 3 * SECOND);
        assert_eq!(p.sample(now + SECOND, &stats(0), NOTHING, false, &t), Stage::Connecting);
    }

    #[test]
    fn late_media_is_noted_once() {
        let t = Timing::default();
        let start = Instant::now();
        let mut p = Progress::default();
        assert_eq!(p.late(start + 30 * SECOND, &t), None);
        p.answer(start);
        assert_eq!(p.late(start + 7 * SECOND, &t), None);
        assert_eq!(p.late(start + 8 * SECOND, &t), Some(8 * SECOND));
        assert_eq!(p.late(start + 9 * SECOND, &t), None);

        let mut quick = Progress::default();
        quick.answer(start);
        quick.sample(start + SECOND, &stats(1), NOTHING, false, &t);
        assert_eq!(quick.late(start + 9 * SECOND, &t), None);
    }

    /// Runs one sample a second, each with this many packets lost of 50.
    fn feed(p: &mut Progress, at: &mut (Instant, Arrived), lost: &[u64], muted: bool, t: &Timing) {
        for lost in lost {
            at.0 += SECOND;
            at.1.packets += 50 - lost;
            at.1.lost += lost;
            // Enough else arrives to know that the line works.
            p.sample(at.0, &stats((at.1.packets + at.1.lost) as u32), at.1, muted, t);
        }
    }

    #[test]
    fn quality_is_measured_over_seconds_and_does_not_flicker() {
        let t = Timing::default();
        let mut p = Progress::default();
        let mut at = (Instant::now(), NOTHING);
        p.answer(at.0);
        feed(&mut p, &mut at, &[0, 0, 0], false, &t);
        assert_eq!(p.quality(), None);
        feed(&mut p, &mut at, &[0, 0, 0], false, &t);
        assert_eq!(p.quality(), Some(2));
        // One bad second out of five does not last.
        feed(&mut p, &mut at, &[8], false, &t);
        assert_eq!(p.quality(), Some(2));
        feed(&mut p, &mut at, &[3; 8], false, &t);
        assert_eq!(p.quality(), Some(1));
        feed(&mut p, &mut at, &[20; 8], false, &t);
        assert_eq!(p.quality(), Some(0));
        // What is missing while the other side is muted says nothing.
        feed(&mut p, &mut at, &[0; 8], false, &t);
        assert_eq!(p.quality(), Some(2));
        feed(&mut p, &mut at, &[50; 20], true, &t);
        assert_eq!(p.quality(), Some(2));
        // Nothing arrives.
        let quiet = stats((at.1.packets + at.1.lost) as u32);
        p.sample(at.0 + 4 * SECOND, &quiet, at.1, false, &t);
        assert_eq!(p.quality(), Some(0));
    }
}
