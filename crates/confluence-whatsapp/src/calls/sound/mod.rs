//! Microphone and speaker of a call.
//!
//! `gst` keeps the devices open inside this process, `helper` is the plain way
//! through a program for when that fails, and `feeder` stands between the
//! microphone and the call so that the call is never without something to
//! send. `Sound` tries the ways to open the devices from the best to the
//! plainest and tells what became of each.

mod feeder;
mod gst;
mod helper;
pub mod routes;

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;

/// Samples in one 60 ms frame at 16 kHz, the only size a call takes.
pub const FRAME: usize = 960;
pub const FRAME_TIME: Duration = Duration::from_millis(60);
/// Samples of the pieces the other side's sound comes in, 20 ms each.
const PIECE: usize = 320;
const PIECE_TIME: Duration = Duration::from_millis(20);
/// Sound for the speaker that waits beyond this many pieces is dropped.
const MAX_BACKLOG: usize = 6;
/// The form of all sound outside of the devices.
pub const RAW: &str = "audio/x-raw,format=S16LE,rate=16000,channels=1,layout=interleaved";
/// How often a microphone that gives only zeros is opened again in one call.
const MAX_REBUILDS: u32 = 3;
/// How long looking up the names of the devices may hold back the report.
const LOOK_UP: Duration = Duration::from_millis(500);

/// The call's ends of the channels.
pub struct Ports {
    pub microphone: async_channel::Receiver<Vec<i16>>,
    pub speaker: async_channel::Sender<Vec<i16>>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SoundEvent {
    Started(Started),
    /// The microphone gave its first frame since the devices were opened.
    FirstFrame,
    /// An attempt failed; another follows.
    Stopped { why: String },
    /// There is no microphone at all: the other side hears nothing.
    NoMicrophone,
    /// The microphone gives nothing but zeros, whatever is tried.
    SilentMicrophone,
    MicrophoneBack,
    /// No attempt is left. `skipped`: the ways that never ran, and why.
    GaveUp { attempts: u32, why: String, skipped: String },
}

/// The devices that were opened, and how.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Started {
    /// "gstreamer" or "helper".
    pub backend: &'static str,
    pub attempt: u32,
    /// Who takes the speaker out of the microphone: "webrtc", "server", "none".
    pub echo: &'static str,
    pub source: End,
    pub sink: End,
    /// Samples a second at the microphone; 0 when it is not known.
    pub rate: i32,
}

/// One device as the sound server names it; "-" for what is not known.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct End {
    pub name: String,
    pub port: String,
}

impl End {
    fn unknown() -> Self {
        End { name: "-".into(), port: "-".into() }
    }
}

#[derive(Clone, Debug)]
pub struct SoundTiming {
    /// How much later than its turn a frame may come before a silent one goes
    /// out in its place.
    pub frame_late: Duration,
    /// Limit of the first attempt for the devices to run.
    pub open: Duration,
    /// Limit of the first attempt for a frame of the microphone.
    pub no_mic: Duration,
    /// The same two for every later attempt.
    pub open_again: Duration,
    pub no_mic_again: Duration,
    /// Pause between attempts.
    pub between: Duration,
    /// Limit of all attempts together, not counting while there was sound.
    pub all: Duration,
    /// Sound for this long makes the next failure a new one.
    pub healthy: Duration,
    /// A microphone that gives only zeros for this long is opened again.
    pub silent: Duration,
}

impl Default for SoundTiming {
    fn default() -> Self {
        SoundTiming {
            frame_late: Duration::from_millis(30),
            open: Duration::from_secs(3),
            no_mic: Duration::from_secs(3),
            open_again: Duration::from_millis(1500),
            no_mic_again: Duration::from_millis(1500),
            between: Duration::from_millis(300),
            all: Duration::from_secs(16),
            healthy: Duration::from_secs(10),
            silent: Duration::from_secs(3),
        }
    }
}

/// Which devices to use.
#[derive(Clone, Debug)]
pub struct Devices {
    /// Elements to use in place of the microphone and the speaker.
    pub microphone: Option<String>,
    pub sink: Option<String>,
    /// The program behind the last attempt.
    pub launcher: String,
    /// Whether there is a microphone; `None` until somebody looked.
    pub has_microphone: Option<bool>,
}

impl Default for Devices {
    fn default() -> Self {
        Devices { microphone: None, sink: None, launcher: "gst-launch-1.0".into(), has_microphone: None }
    }
}

impl Devices {
    /// The devices of the user, unless the environment names others.
    pub fn from_environment() -> Self {
        let named = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Devices {
            microphone: named("CONFLUENCE_MICROPHONE"),
            sink: named("CONFLUENCE_AUDIO_SINK"),
            ..Devices::default()
        }
    }

    /// Finds out whether there is a microphone. When nobody can tell, there is.
    pub async fn look(mut self) -> Self {
        if self.has_microphone.is_none() {
            self.has_microphone = Some(match &self.microphone {
                Some(_) => true,
                None => routes::has_microphone(&routes::Pactl).await.unwrap_or(true),
            });
        }
        self
    }
}

/// What a call has captured, sent and played so far.
#[derive(Default)]
pub struct Counters {
    mic: AtomicU64,
    fill: AtomicU64,
    mic_drop: AtomicU64,
    bad: AtomicU64,
    peak: AtomicU32,
    spk: AtomicU64,
    spk_drop: AtomicU64,
    first_mic: OnceLock<Instant>,
    first_spk: OnceLock<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Snapshot {
    /// Frames of the microphone.
    pub mic: u64,
    /// Silent frames sent because the microphone had none.
    pub fill: u64,
    /// Frames of the microphone thrown away because they came too late.
    pub mic_drop: u64,
    /// Frames of a wrong length.
    pub bad: u64,
    /// The loudest sample since the last snapshot, also while muted.
    pub peak: u32,
    /// Pieces of the other side's sound given to the speaker.
    pub spk: u64,
    /// Pieces thrown away because the speaker was behind.
    pub spk_drop: u64,
}

impl Counters {
    /// Reads the counters and starts looking for the next peak.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            mic: self.mic.load(Relaxed),
            fill: self.fill.load(Relaxed),
            mic_drop: self.mic_drop.load(Relaxed),
            bad: self.bad.load(Relaxed),
            peak: self.peak.swap(0, Relaxed),
            spk: self.spk.load(Relaxed),
            spk_drop: self.spk_drop.load(Relaxed),
        }
    }

    /// When the microphone gave its first frame.
    pub fn first_mic(&self) -> Option<Instant> {
        self.first_mic.get().copied()
    }

    /// When the speaker got its first piece of the other side.
    pub fn first_spk(&self) -> Option<Instant> {
        self.first_spk.get().copied()
    }

    fn add(counter: &AtomicU64) {
        counter.fetch_add(1, Relaxed);
    }
}

/// What the devices, the feeder and the owner of the call share.
#[derive(Default)]
struct Line {
    /// Whether the call may have the microphone's sound. Before the answer
    /// nobody is to hear the room.
    passing: AtomicBool,
    muted: AtomicBool,
    counters: Arc<Counters>,
    /// Frames of the microphone, of all devices opened for this call.
    captured: AtomicU64,
    /// How many of the last ones held only zeros while the other side should
    /// have heard them.
    zeros: AtomicU64,
    /// Tells of each new frame.
    frame: Notify,
}

impl Line {
    fn live(&self) -> bool {
        self.passing.load(Relaxed) && !self.muted.load(Relaxed)
    }
}

/// Where the devices put the microphone's sound. Never waits: it is called on
/// threads that are not ours.
#[derive(Clone)]
struct Capture {
    to: async_channel::Sender<Vec<i16>>,
    line: Arc<Line>,
}

impl Capture {
    fn frame(&self, frame: Vec<i16>) {
        let n = &self.line.counters;
        let peak = frame.iter().map(|s| u32::from(s.unsigned_abs())).max().unwrap_or(0);
        n.peak.fetch_max(peak, Relaxed);
        // Measured before muting, or muting would look like a fault.
        if peak == 0 && self.line.live() {
            Counters::add(&self.line.zeros);
        } else {
            self.line.zeros.store(0, Relaxed);
        }
        n.first_mic.get_or_init(Instant::now);
        Counters::add(&self.line.captured);
        // The feeder counts what it gets; what is pushed out never gets there.
        if let Ok(Some(_)) = self.to.force_send(frame) {
            Counters::add(&n.mic);
            Counters::add(&n.mic_drop);
        }
        self.line.frame.notify_one();
    }
}

/// The other side's sound on its way to the speaker.
#[derive(Clone)]
struct Playback {
    from: async_channel::Receiver<Vec<i16>>,
    counters: Arc<Counters>,
    /// How long to wait for a piece before playing silence.
    patience: Duration,
}

impl Playback {
    fn new(from: async_channel::Receiver<Vec<i16>>, counters: Arc<Counters>) -> Self {
        Playback { from, counters, patience: Duration::ZERO }
    }

    /// The next piece to play, silence when nothing came in time: the speaker
    /// needs a steady stream. `None` when the call is over.
    async fn next(&mut self) -> Option<Vec<i16>> {
        while self.from.len() > MAX_BACKLOG {
            if self.from.try_recv().is_ok() {
                Counters::add(&self.counters.spk_drop);
            }
        }
        match tokio::time::timeout(self.patience, self.from.recv()).await {
            Ok(Ok(piece)) => {
                self.patience = PIECE_TIME * 2;
                self.counters.first_spk.get_or_init(Instant::now);
                Counters::add(&self.counters.spk);
                Some(piece)
            }
            Ok(Err(_)) => None,
            Err(_) => {
                self.patience = PIECE_TIME;
                Some(vec![0; PIECE])
            }
        }
    }
}

/// How the devices are opened, from the best way to the plainest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Here, with an echo canceller of our own.
    Webrtc,
    /// Here, asking the sound server for its canceller.
    Server,
    /// Here, asking for nothing.
    Plain,
    /// The same as plain in a program of its own.
    Helper,
}

impl Way {
    const ALL: [Way; 4] = [Way::Webrtc, Way::Server, Way::Plain, Way::Helper];

    fn name(self) -> &'static str {
        match self {
            Way::Webrtc => "webrtc",
            Way::Server => "server",
            Way::Plain => "plain",
            Way::Helper => "helper",
        }
    }

    fn echo(self) -> &'static str {
        match self {
            Way::Webrtc => "webrtc",
            Way::Server => "server",
            Way::Plain | Way::Helper => "none",
        }
    }

    /// The elements that stand for the microphone and the speaker.
    fn devices(self, devices: &Devices) -> (String, String) {
        let properties = match self {
            // The role lets the sound server pick the way of calls and
            // silence music.
            Way::Webrtc => "stream-properties=\"props,media.role=phone\" ",
            Way::Server => "stream-properties=\"props,media.role=phone,filter.want=echo-cancel\" ",
            Way::Plain | Way::Helper => "",
        };
        let device = |element: &str, name: &str| {
            format!("{element} name={name} client-name=Confluence {properties}buffer-time=120000 latency-time=20000")
        };
        let source = match &devices.microphone {
            Some(other) => other.clone(),
            None if devices.has_microphone == Some(false) => "audiotestsrc is-live=true wave=silence".into(),
            None => device("pulsesrc", "mic"),
        };
        (source, devices.sink.clone().unwrap_or_else(|| device("pulsesink", "out")))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
enum Wish {
    Closed,
    Warm,
    Open,
}

/// The sound of one call. Dropping it releases the devices.
pub struct Sound {
    line: Arc<Line>,
    wish: watch::Sender<Wish>,
    tasks: [JoinHandle<()>; 2],
}

impl Sound {
    /// Prepares the sound without opening any device. The call gets silence
    /// from now on.
    pub fn new(
        runtime: &Handle,
        timing: &SoundTiming,
        devices: Devices,
    ) -> (Sound, Ports, mpsc::UnboundedReceiver<SoundEvent>) {
        let (from_devices, to_feeder) = async_channel::bounded(4);
        let (to_call, microphone) = async_channel::bounded(2);
        let (speaker, from_call) = async_channel::bounded(32);
        let (events, reports) = mpsc::unbounded_channel();
        let (wish, wishes) = watch::channel(Wish::Closed);
        let line = Arc::new(Line::default());
        let ladder = Ladder {
            runtime: runtime.clone(),
            timing: timing.clone(),
            devices,
            capture: Capture { to: from_devices, line: line.clone() },
            playback: Playback::new(from_call, line.counters.clone()),
            events,
            rebuilds: 0,
            silent: false,
        };
        let tasks = [
            runtime.spawn(feeder::feed(to_feeder, to_call, line.clone(), timing.frame_late)),
            runtime.spawn(ladder.run(wishes)),
        ];
        (Sound { line, wish, tasks }, Ports { microphone, speaker }, reports)
    }

    /// Connects to the sound server and opens nothing, so that opening is
    /// quick. For a call that rings.
    pub fn warm(&self) {
        self.want(Wish::Warm);
    }

    /// Opens the devices. The call still gets silence.
    pub fn open(&self) {
        self.want(Wish::Open);
    }

    fn want(&self, wish: Wish) {
        self.wish.send_if_modified(|w| {
            let more = wish > *w;
            if more {
                *w = wish;
            }
            more
        });
    }

    /// Lets the call have the microphone's sound, from the answer on.
    pub fn pass_microphone(&self) {
        self.line.passing.store(true, Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        self.line.muted.store(muted, Relaxed);
    }

    pub fn counters(&self) -> Arc<Counters> {
        self.line.counters.clone()
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // The devices are closed together with the task that owns them.
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Loads what opening the devices needs. It may take seconds the first time.
pub async fn prepare() {
    if let Err(e) = gst::init().await {
        log::warn!("[sound] {e}");
    }
}

/// Devices that run, by either way.
enum Running {
    Here(gst::Pipeline),
    Helper(helper::Helper),
}

impl Running {
    fn faults(&mut self) -> &mut mpsc::UnboundedReceiver<String> {
        match self {
            Running::Here(p) => &mut p.faults,
            Running::Helper(h) => &mut h.faults,
        }
    }
}

/// How an attempt ended.
enum Outcome {
    Failed { why: String, ran: Duration },
    /// The microphone gives only zeros: worth opening it again.
    Silent { ran: Duration },
}

/// Keeps the devices open, one way after another.
struct Ladder {
    runtime: Handle,
    timing: SoundTiming,
    devices: Devices,
    capture: Capture,
    playback: Playback,
    events: mpsc::UnboundedSender<SoundEvent>,
    /// How often a silent microphone was opened again in this call.
    rebuilds: u32,
    /// Whether the microphone was reported as silent.
    silent: bool,
}

impl Ladder {
    fn tell(&self, event: SoundEvent) {
        let _ = self.events.send(event);
    }

    async fn run(mut self, mut wishes: watch::Receiver<Wish>) {
        let mut warm = None;
        loop {
            let wish = *wishes.borrow_and_update();
            if wish >= Wish::Warm && self.devices.has_microphone.is_none() {
                self.devices = self.devices.clone().look().await;
                if self.devices.has_microphone == Some(false) {
                    self.tell(SoundEvent::NoMicrophone);
                }
            }
            match wish {
                Wish::Closed => {}
                Wish::Warm => warm = self.warm().await,
                Wish::Open => break,
            }
            if wishes.changed().await.is_err() {
                return;
            }
        }
        while self.climb(&mut warm).await {}
        // Keeps the channels open: the feeder goes on until the call ends.
        std::future::pending::<()>().await;
    }

    /// Prepares the first way that can work. If that fails, opening finds out
    /// again and tells.
    async fn warm(&self) -> Option<(Way, gst::Pipeline)> {
        gst::init().await.ok()?;
        let way = Way::ALL.into_iter().find(|w| *w != Way::Helper && self.cannot(*w).is_none())?;
        match self.build(way) {
            Ok(pipeline) => match pipeline.warm(self.timing.open).await {
                Ok(()) => return Some((way, pipeline)),
                Err(e) => log::warn!("[sound] not ready yet: {e}"),
            },
            Err(e) => log::warn!("[sound] not ready yet: {e}"),
        }
        None
    }

    fn build(&self, way: Way) -> Result<gst::Pipeline, String> {
        let (source, sink) = way.devices(&self.devices);
        gst::Pipeline::build(&source, &sink, way == Way::Webrtc, self.capture.clone(), &self.runtime)
    }

    /// Why a way cannot even be tried, in short and in full.
    fn cannot(&self, way: Way) -> Option<(String, String)> {
        if way == Way::Helper {
            let why = format!("{} is not installed", self.devices.launcher);
            return (!helper::installed(&self.devices.launcher)).then(|| (why.clone(), why));
        }
        let (source, sink) = way.devices(&self.devices);
        gst::missing(&source, &sink, way == Way::Webrtc)
    }

    /// Goes through the ways once. Returns whether to start over, because the
    /// devices worked for a good while.
    async fn climb(&mut self, warm: &mut Option<(Way, gst::Pipeline)>) -> bool {
        let here = gst::init().await;
        let mut deadline = Instant::now() + self.timing.all;
        let mut attempt = 0;
        let mut last = None;
        let mut skipped: Vec<(&str, String)> = Vec::new();
        for way in Way::ALL {
            let cannot = match &here {
                Err(e) if way != Way::Helper => Some((e.clone(), e.clone())),
                _ => self.cannot(way),
            };
            if let Some((short, full)) = cannot {
                log::warn!("[sound] {} passed over: {full}", way.name());
                last.get_or_insert(full);
                skipped.push((way.name(), short));
                continue;
            }
            if attempt > 0 {
                tokio::time::sleep(self.timing.between).await;
            }
            if Instant::now() >= deadline {
                skipped.push((way.name(), "no time left".into()));
                continue;
            }
            attempt += 1;
            loop {
                let ready = warm.take().filter(|(w, _)| *w == way).map(|(_, p)| p);
                match self.attempt(way, attempt, ready, deadline).await {
                    Outcome::Silent { ran } => {
                        self.rebuilds += 1;
                        deadline += ran;
                        self.tell(SoundEvent::Stopped { why: "the microphone gives only silence".into() });
                        tokio::time::sleep(self.timing.between).await;
                    }
                    Outcome::Failed { why, ran } => {
                        // While there was sound no time was lost.
                        deadline += ran;
                        self.tell(SoundEvent::Stopped { why: why.clone() });
                        if ran >= self.timing.healthy {
                            tokio::time::sleep(self.timing.between).await;
                            return true;
                        }
                        last = Some(why);
                        break;
                    }
                }
            }
        }
        let why = last.unwrap_or_else(|| "nothing to try".into());
        self.tell(SoundEvent::GaveUp { attempts: attempt, why, skipped: list(&skipped) });
        false
    }

    /// Opens the devices in one way and stays until they fail.
    async fn attempt(&mut self, way: Way, attempt: u32, ready: Option<gst::Pipeline>, deadline: Instant) -> Outcome {
        let t = &self.timing;
        let (open, no_mic) = if attempt == 1 { (t.open, t.no_mic) } else { (t.open_again, t.no_mic_again) };
        let left = |limit: Duration| limit.min(deadline.saturating_duration_since(Instant::now()));
        let failed = |why: String| Outcome::Failed { why, ran: Duration::ZERO };
        let line = self.capture.line.clone();
        let before = line.captured.load(Relaxed);
        line.zeros.store(0, Relaxed);

        // The helper tells nothing until its first frame, so it gets the time
        // of both steps for that.
        let mut first_frame = open + no_mic;
        let mut started = Started {
            backend: "helper",
            attempt,
            echo: way.echo(),
            source: End::unknown(),
            sink: End::unknown(),
            rate: 0,
        };
        let mut running = if way == Way::Helper {
            let (source, sink) = way.devices(&self.devices);
            let run = helper::Helper::start(
                &self.devices.launcher,
                &source,
                &sink,
                self.capture.clone(),
                self.playback.clone(),
                &self.runtime,
            );
            match run {
                Ok(helper) => Running::Helper(helper),
                Err(e) => return failed(e),
            }
        } else {
            first_frame = no_mic;
            let ready = ready.filter(|p| p.faults.is_empty());
            let pipeline = match ready.map_or_else(|| self.build(way), Ok) {
                Ok(p) => p,
                Err(e) => return failed(e),
            };
            let mut pipeline = pipeline;
            if let Err(e) = pipeline.open(left(open), self.playback.clone()).await {
                return failed(e);
            }
            started.backend = "gstreamer";
            (started.source.name, started.sink.name, started.rate) = pipeline.devices().await;
            if self.devices.microphone.is_none() && self.devices.sink.is_none() {
                let ports = routes::ports(&routes::Pactl, &started.source.name, &started.sink.name);
                if let Ok((source, sink)) = tokio::time::timeout(LOOK_UP, ports).await {
                    (started.source.port, started.sink.port) = (source, sink);
                }
            }
            Running::Here(pipeline)
        };
        self.tell(SoundEvent::Started(started));

        let silent_frames = frames(self.timing.silent);
        // Silence made here is no fault of the microphone.
        let has_microphone = self.devices.has_microphone != Some(false);
        let mut first = None;
        let mut limit = left(first_frame);
        loop {
            let ran = |first: Option<Instant>| first.map_or(Duration::ZERO, |f| f.elapsed());
            tokio::select! {
                biased;
                fault = running.faults().recv() => {
                    let why = fault.unwrap_or_else(|| "the devices are gone".into());
                    return Outcome::Failed { why, ran: ran(first) };
                }
                frame = tokio::time::timeout(limit, line.frame.notified()) => {
                    if frame.is_err() {
                        let why = format!("nothing from the microphone for {} ms", limit.as_millis());
                        return Outcome::Failed { why, ran: ran(first) };
                    }
                }
            }
            // The notice may be one left by the devices before these.
            if line.captured.load(Relaxed) == before {
                continue;
            }
            if first.is_none() {
                first = Some(Instant::now());
                limit = no_mic;
                self.tell(SoundEvent::FirstFrame);
            }
            let zeros = line.zeros.load(Relaxed);
            if self.silent && zeros == 0 && line.live() {
                self.silent = false;
                self.tell(SoundEvent::MicrophoneBack);
            } else if !self.silent && has_microphone && zeros >= silent_frames {
                if self.rebuilds < MAX_REBUILDS {
                    return Outcome::Silent { ran: ran(first) };
                }
                self.silent = true;
                self.tell(SoundEvent::SilentMicrophone);
            }
        }
    }
}

/// How many frames make up this much time.
fn frames(time: Duration) -> u64 {
    (time.as_millis() / FRAME_TIME.as_millis()).max(1) as u64
}

/// The ways not tried, those with one reason together.
fn list(skipped: &[(&str, String)]) -> String {
    let mut groups: Vec<(Vec<&str>, &str)> = Vec::new();
    for (name, why) in skipped {
        match groups.last_mut().filter(|(_, w)| w == why) {
            Some((names, _)) => names.push(name),
            None => groups.push((vec![name], why)),
        }
    }
    if groups.is_empty() {
        return "none".into();
    }
    groups.iter().map(|(names, why)| format!("{} ({why})", names.join(", "))).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::process::Command;

    const TONE: &str = "audiotestsrc is-live=true freq=440 volume=0.5";
    const SINK: &str = "fakesink sync=true";

    /// Whether a test can run. Without its tools it says so and passes, unless
    /// `CONFLUENCE_REQUIRE_TOOLS` asks for all of them.
    pub fn has_tools(found: bool, what: &str) -> bool {
        if !found {
            assert_ne!(std::env::var("CONFLUENCE_REQUIRE_TOOLS").as_deref(), Ok("1"), "{what} is not installed");
            eprintln!("not run: {what} is not installed");
        }
        found
    }

    /// Whether GStreamer has all it needs here.
    pub async fn has_elements(source: &str, echo: bool) -> bool {
        let missing = match gst::init().await {
            Ok(()) => gst::missing(source, SINK, echo).map(|(short, _)| short),
            Err(e) => Some(e),
        };
        has_tools(missing.is_none(), missing.as_deref().unwrap_or_default())
    }

    pub fn devices(source: &str) -> Devices {
        Devices { microphone: Some(source.into()), sink: Some(SINK.into()), ..Devices::default() }
    }

    fn quick() -> SoundTiming {
        SoundTiming {
            open: Duration::from_secs(3),
            no_mic: Duration::from_millis(600),
            open_again: Duration::from_secs(2),
            no_mic_again: Duration::from_millis(600),
            between: Duration::from_millis(50),
            silent: Duration::from_millis(300),
            ..SoundTiming::default()
        }
    }

    async fn next(events: &mut mpsc::UnboundedReceiver<SoundEvent>, seconds: u64) -> SoundEvent {
        let event = tokio::time::timeout(Duration::from_secs(seconds), events.recv()).await;
        event.expect("the sound says nothing").expect("the sound is gone")
    }

    /// Everything the sound tells up to its last word.
    async fn until_given_up(
        events: &mut mpsc::UnboundedReceiver<SoundEvent>,
    ) -> (Vec<SoundEvent>, (u32, String, String)) {
        let mut before = Vec::new();
        loop {
            match next(events, 20).await {
                SoundEvent::GaveUp { attempts, why, skipped } => return (before, (attempts, why, skipped)),
                event => before.push(event),
            }
        }
    }

    fn peak(frame: &[i16]) -> u16 {
        frame.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pipeline_carries_sound_both_ways() {
        for echo in [false, true] {
            if !has_elements(TONE, echo).await {
                continue;
            }
            let (to, frames) = async_channel::bounded(64);
            let (speaker, from) = async_channel::bounded(32);
            let line = Arc::new(Line::default());
            let capture = Capture { to, line: line.clone() };
            let mut pipeline = gst::Pipeline::build(TONE, SINK, echo, capture, &Handle::current()).unwrap();
            pipeline.open(Duration::from_secs(5), Playback::new(from, line.counters.clone())).await.unwrap();
            let talk = tokio::spawn(async move {
                let mut beat = tokio::time::interval(PIECE_TIME);
                loop {
                    beat.tick().await;
                    let _ = speaker.try_send(vec![1000; PIECE]);
                }
            });
            let first = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await;
            first.expect("no sound from the microphone").unwrap();
            tokio::time::sleep(Duration::from_millis(1020)).await;
            let got: Vec<Vec<i16>> = std::iter::from_fn(|| frames.try_recv().ok()).collect();
            assert!((15..=19).contains(&got.len()), "{} frames in a second, echo canceller {echo}", got.len());
            assert!(got.iter().all(|f| f.len() == FRAME));
            assert!(got.iter().any(|f| peak(f) > 500), "no sound came through, echo canceller {echo}");
            assert!(line.counters.snapshot().spk >= 40);
            assert_eq!(pipeline.faults.try_recv().ok(), None);
            talk.abort();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ringing_opens_no_microphone_and_makes_answering_quick() {
        if !has_elements(TONE, true).await {
            return;
        }
        let (sound, _ports, mut events) = Sound::new(&Handle::current(), &quick(), devices(TONE));
        sound.warm();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(sound.counters().snapshot().mic, 0);
        assert!(events.try_recv().is_err());
        let answered = Instant::now();
        sound.open();
        assert!(matches!(next(&mut events, 5).await, SoundEvent::Started(s) if s.attempt == 1 && s.echo == "webrtc"));
        assert_eq!(next(&mut events, 5).await, SoundEvent::FirstFrame);
        let first = sound.counters().first_mic().unwrap() - answered;
        assert!(first < Duration::from_millis(500), "the first frame took {} ms", first.as_millis());
    }

    /// Names of the threads of this process.
    fn threads() -> Vec<String> {
        let tasks = std::fs::read_dir("/proc/self/task").unwrap().flatten();
        tasks.filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok()).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dropping_the_sound_closes_everything() {
        let source = format!("{TONE} name=dropped");
        if !has_elements(&source, true).await {
            return;
        }
        let (sound, ports, mut events) = Sound::new(&Handle::current(), &quick(), devices(&source));
        sound.open();
        while next(&mut events, 5).await != SoundEvent::FirstFrame {}
        assert!(threads().iter().any(|t| t.starts_with("dropped")));
        drop(sound);
        let gone = async {
            while threads().iter().any(|t| t.starts_with("dropped")) {
                // A thread that ended its work waits a while for more, with
                // its old name. Only one that is still at work stays.
                ::gst::glib::ThreadPool::stop_unused_threads();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), gone).await.expect("a thread of the pipeline is left");
        assert!(ports.microphone.is_closed());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn devices_that_do_not_exist_lead_to_giving_up() {
        if !has_elements(TONE, true).await || !has_tools(helper::installed("gst-launch-1.0"), "gst-launch-1.0") {
            return;
        }
        let mut wrong = devices(TONE);
        wrong.sink = Some("no-such-sink".into());
        let (sound, ports, mut events) = Sound::new(&Handle::current(), &quick(), wrong.clone());
        sound.open();
        let (before, (attempts, why, skipped)) = until_given_up(&mut events).await;
        let stops: Vec<&String> =
            before.iter().filter_map(|e| if let SoundEvent::Stopped { why } = e { Some(why) } else { None }).collect();
        assert_eq!(stops.len(), 4, "{before:?}");
        assert!(stops[..3].iter().all(|why| why.contains("no-such-sink")), "{stops:?}");
        assert!(why.starts_with("gst-launch-1.0 ended with "), "{why}");
        assert_eq!((attempts, skipped.as_str()), (4, "none"));
        // The call goes on getting silence until somebody ends it.
        while ports.microphone.try_recv().is_ok() {}
        assert_eq!(ports.microphone.recv().await.unwrap(), vec![0; FRAME]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_the_program_it_gives_up_at_once() {
        let mut wrong = devices(TONE);
        wrong.sink = Some("no-such-sink".into());
        wrong.launcher = "/no/such/program".into();
        // Loading the library is not what is measured.
        prepare().await;
        let (sound, _ports, mut events) = Sound::new(&Handle::current(), &SoundTiming::default(), wrong);
        let started = Instant::now();
        sound.open();
        let (_, (_, _, skipped)) = until_given_up(&mut events).await;
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(skipped.ends_with("helper (/no/such/program is not installed)"), "{skipped}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_microphone_that_says_nothing_gets_every_way_tried() {
        if !has_elements(TONE, true).await || !has_tools(helper::installed("gst-launch-1.0"), "gst-launch-1.0") {
            return;
        }
        let mute = devices(&format!("{TONE} ! identity drop-probability=1"));
        let (sound, _ports, mut events) = Sound::new(&Handle::current(), &quick(), mute.clone());
        let started = Instant::now();
        sound.open();
        let (before, (attempts, why, skipped)) = until_given_up(&mut events).await;
        let ways: Vec<(&str, u32, &str)> = before
            .iter()
            .filter_map(|e| if let SoundEvent::Started(s) = e { Some((s.backend, s.attempt, s.echo)) } else { None })
            .collect();
        let expected =
            [("gstreamer", 1, "webrtc"), ("gstreamer", 2, "server"), ("gstreamer", 3, "none"), ("helper", 4, "none")];
        assert_eq!(ways, expected);
        assert!(why.starts_with("nothing from the microphone"), "{why}");
        assert_eq!((attempts, skipped.as_str()), (4, "none"));
        assert!(started.elapsed() < quick().all);
        drop(sound);

        // No time for more than one.
        let short = SoundTiming { all: Duration::from_millis(500), ..quick() };
        let (sound, _ports, mut events) = Sound::new(&Handle::current(), &short, mute);
        sound.open();
        let (_, (attempts, _, skipped)) = until_given_up(&mut events).await;
        assert_eq!((attempts, skipped.as_str()), (1, "server, plain, helper (no time left)"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_microphone_is_opened_again_three_times() {
        let silence = "audiotestsrc is-live=true wave=silence";
        if !has_elements(silence, true).await {
            return;
        }
        let (sound, _ports, mut events) = Sound::new(&Handle::current(), &quick(), devices(silence));
        sound.open();
        // Before the answer nobody could hear it anyway.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        sound.set_muted(true);
        sound.pass_microphone();
        tokio::time::sleep(Duration::from_millis(500)).await;
        sound.set_muted(false);
        let mut started = 0;
        loop {
            match next(&mut events, 10).await {
                SoundEvent::Started(s) => {
                    assert_eq!(s.attempt, 1);
                    started += 1;
                }
                SoundEvent::Stopped { why } => assert_eq!(why, "the microphone gives only silence"),
                SoundEvent::FirstFrame => {}
                SoundEvent::SilentMicrophone => break,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(started, 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silent_microphone_that_speaks_again_is_reported() {
        let (to, _frames) = async_channel::bounded(4);
        let line = Arc::new(Line::default());
        line.passing.store(true, Relaxed);
        let capture = Capture { to, line: line.clone() };
        for _ in 0..5 {
            capture.frame(vec![0; FRAME]);
        }
        assert_eq!(line.zeros.load(Relaxed), 5);
        line.muted.store(true, Relaxed);
        capture.frame(vec![0; FRAME]);
        assert_eq!(line.zeros.load(Relaxed), 0);
        line.muted.store(false, Relaxed);
        capture.frame(vec![0; FRAME]);
        let mut sample = vec![0; FRAME];
        sample[7] = -3;
        capture.frame(sample);
        assert_eq!(line.zeros.load(Relaxed), 0);
        assert_eq!(line.counters.snapshot().peak, 3);
        // The next look starts from nothing.
        assert_eq!(line.counters.snapshot().peak, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_microphone_that_stops_is_opened_again() {
        // Two seconds of sound at 16 kHz, 1024 samples at a time.
        let ending = format!("{TONE} samplesperbuffer=1024 num-buffers=31");
        if !has_elements(&ending, true).await {
            return;
        }
        let timing = SoundTiming { between: Duration::from_millis(300), ..quick() };
        let (sound, ports, mut events) = Sound::new(&Handle::current(), &timing, devices(&ending));
        sound.open();
        sound.pass_microphone();
        let heard = tokio::spawn(async move {
            let mut frames = 0;
            while let Ok(frame) = ports.microphone.recv().await {
                assert_eq!(frame.len(), FRAME);
                frames += 1;
            }
            frames
        });
        assert!(matches!(next(&mut events, 5).await, SoundEvent::Started(s) if s.attempt == 1));
        assert_eq!(next(&mut events, 5).await, SoundEvent::FirstFrame);
        assert_eq!(next(&mut events, 5).await, SoundEvent::Stopped { why: "the microphone ended".into() });
        assert!(matches!(next(&mut events, 5).await, SoundEvent::Started(s) if s.attempt == 2));
        assert_eq!(next(&mut events, 5).await, SoundEvent::FirstFrame);
        let n = sound.counters().snapshot();
        assert!(n.fill >= 1 && n.mic > 20, "{n:?}");
        drop(sound);
        assert!(heard.await.unwrap() > 20);
    }

    /// Runs itself again where GStreamer finds no plugins.
    #[tokio::test(flavor = "multi_thread")]
    async fn without_the_plugins_the_helper_is_left() {
        const CHILD: &str = "CONFLUENCE_SOUND_TEST_CHILD";
        if !has_tools(helper::installed("gst-launch-1.0"), "gst-launch-1.0") {
            return;
        }
        if std::env::var_os(CHILD).is_some() {
            let real = Devices { has_microphone: Some(true), ..Devices::default() };
            let (sound, _ports, mut events) = Sound::new(&Handle::current(), &quick(), real);
            sound.warm();
            sound.open();
            let (_, told) = until_given_up(&mut events).await;
            let skipped = "webrtc, server, plain (element pulsesrc is missing)";
            assert_eq!(told, (1, "gst-launch-1.0 ended with 1".into(), skipped.into()));
            let (_, full) = gst::missing("pulsesrc", "pulsesink", false).unwrap();
            assert_eq!(full, "element pulsesrc is missing (gstreamer1.0-pulseaudio)");
            return;
        }
        let dir = std::env::temp_dir().join(format!("confluence-no-plugins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let test = "calls::sound::tests::without_the_plugins_the_helper_is_left";
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, "1")
            .env("GST_PLUGIN_SYSTEM_PATH_1_0", &dir)
            .env("GST_REGISTRY_1_0", dir.join("registry"))
            .env_remove("GST_PLUGIN_PATH_1_0")
            .env("PULSE_SERVER", "unix:/nonexistent")
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
    }
}
