//! Voice messages: recording to Opus in Ogg, and the one player of the whole
//! program, both on GStreamer.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use gst::prelude::*;
use gtk::glib;
use confluence_core::ipc::{Request, feature};
use confluence_core::model::*;
use confluence_core::paths;

use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::motion::Playhead;
use crate::toasts::Toast;
use crate::transfers::{self, Key};

/// Samples of a voice message's waveform, as the protocols carry it.
const WAVEFORM_POINTS: usize = 64;
/// A recording shorter than this is a slip of the finger.
const SHORTEST_RECORDING: Duration = Duration::from_millis(700);
/// Voice messages that wait to be played after the one that plays.
const QUEUE_LIMIT: usize = 50;
/// Speeds of the player in percent, in the order a tap goes through them.
const SPEEDS: [u32; 3] = [100, 150, 200];
/// How often the position is reported while something plays.
const REPORT_EVERY: Duration = Duration::from_millis(200);
/// Shortest time between two seeks while a finger drags the position.
const SEEK_EVERY: Duration = Duration::from_millis(150);
/// Going to the previous message starts the one that plays again when it is
/// further than this.
const RESTART_AFTER_MS: u64 = 3000;

/// The GStreamer element that `CONFLUENCE_MICROPHONE` names to record from
/// instead of the microphone. Tests set it: they must reach no real one.
fn microphone(named: Option<String>) -> String {
    named.filter(|text| !text.trim().is_empty()).unwrap_or_else(|| "autoaudiosrc".into())
}

/// Mono 48 kHz Opus at voice bitrate is what both WhatsApp and the Matrix
/// voice-message convention expect. What is recorded goes in the file ten times
/// a second and at once: one that is paused can be played as far as it got,
/// without coming to an end.
fn recording_pipeline(source: &str) -> String {
    format!(
        "{source} ! audioconvert ! audioresample \
             ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! tee name=t \
             t. ! queue ! opusenc bitrate=24000 audio-type=voice ! oggmux max-delay=100000000 max-page-delay=100000000 \
             ! filesink name=out buffer-mode=unbuffered \
             t. ! queue leaky=downstream ! appsink name=meter sync=false"
    )
}

/// The element that `CONFLUENCE_AUDIO_SINK` names to play into instead of
/// the sound card, for the same reason. One that cannot be made is left out.
/// Whatever plays a file asks here.
pub fn audio_sink() -> Option<gst::Element> {
    let text = std::env::var("CONFLUENCE_AUDIO_SINK").ok().filter(|text| !text.trim().is_empty())?;
    match gst::parse::bin_from_description(&text, true) {
        Ok(sink) => Some(sink.upcast()),
        Err(e) => {
            log::warn!("[audio] CONFLUENCE_AUDIO_SINK is not a GStreamer element: {e}");
            None
        }
    }
}

/// Loudness of one tenth of a second of 16-bit samples, 0–100.
fn loudness(sum_squares: f64, count: usize) -> u8 {
    if count == 0 {
        return 0;
    }
    let rms = (sum_squares / count as f64).sqrt() / 32768.0;
    if rms <= 0.0 {
        return 0;
    }
    // -50 dB and below reads as silence, 0 dB as full scale.
    let db = 20.0 * rms.log10();
    ((db + 50.0) * 2.0).clamp(0.0, 100.0) as u8
}

/// Reduces any number of loudness samples to the waveform's fixed length,
/// keeping the peak of each stretch.
pub fn waveform(levels: &[u8]) -> Vec<u8> {
    if levels.is_empty() {
        return Vec::new();
    }
    (0..WAVEFORM_POINTS)
        .map(|i| {
            let from = i * levels.len() / WAVEFORM_POINTS;
            let to = (((i + 1) * levels.len()).div_ceil(WAVEFORM_POINTS)).clamp(from + 1, levels.len());
            levels[from.min(levels.len() - 1)..to].iter().copied().max().unwrap_or(0)
        })
        .collect()
}

/// The directory for the voice messages recorded for an account, made for
/// the user alone. It lies inside the account's media, so the daemon
/// deletes the recordings together with the account, and nothing else on
/// the system can listen to them.
pub fn outgoing_dir(cache: &Path, account: &str) -> Result<PathBuf> {
    let mut name = Path::new(account).components();
    if !matches!((name.next(), name.next()), (Some(Component::Normal(_)), None)) {
        return Err(anyhow!("{account:?} is not the name of an account"));
    }
    let dir = cache.join("media").join(account).join("outgoing");
    // Every directory made on the way is private: the daemon keeps the
    // ones it finds as they are.
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("closing {}", dir.display()))?;
    Ok(dir)
}

/// Whether there is what a voice message is recorded with.
pub fn can_record() -> bool {
    ["opusenc", "oggmux"].iter().all(|name| gst::ElementFactory::find(name).is_some())
}

fn too_short(recorded: Duration) -> bool {
    recorded < SHORTEST_RECORDING
}

pub struct Recording {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub waveform: Vec<u8>,
}

/// How long something was recorded, without the times it was paused.
#[derive(Clone, Copy, Debug)]
struct Clock {
    /// Up to the last pause.
    before: Duration,
    /// When it went on, unless it is paused.
    since: Option<Instant>,
}

impl Clock {
    fn start(now: Instant) -> Clock {
        Clock { before: Duration::ZERO, since: Some(now) }
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }

    fn pause(&mut self, now: Instant) {
        self.before = self.elapsed(now);
        self.since = None;
    }

    fn resume(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    fn is_paused(&self) -> bool {
        self.since.is_none()
    }
}

pub struct Recorder {
    pipeline: gst::Pipeline,
    levels: Arc<Mutex<Vec<u8>>>,
    clock: Clock,
    path: PathBuf,
}

impl Recorder {
    /// Starts recording a voice message for a chat of `account`.
    pub fn start(account: &str) -> Result<Recorder> {
        let dir = outgoing_dir(&paths::cache_dir(), account)?;
        let stamp = glib::DateTime::now_local().and_then(|d| d.format("%Y%m%d-%H%M%S")).map(|s| s.to_string());
        let path = dir.join(format!("voice-{}.ogg", stamp.unwrap_or_else(|_| "now".into())));

        let source = microphone(std::env::var("CONFLUENCE_MICROPHONE").ok());
        let pipeline = gst::parse::launch(&recording_pipeline(&source))?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("the recording pipeline is not a pipeline"))?;
        pipeline
            .by_name("out")
            .ok_or_else(|| anyhow!("no file sink"))?
            .set_property("location", path.to_string_lossy().as_ref());

        let levels = Arc::new(Mutex::new(Vec::new()));
        let meter = pipeline
            .by_name("meter")
            .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
            .ok_or_else(|| anyhow!("no level meter"))?;
        let shared = levels.clone();
        let (mut sum, mut count) = (0.0f64, 0usize);
        meter.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                    for s in map.as_slice().chunks_exact(2) {
                        let v = i16::from_le_bytes([s[0], s[1]]) as f64;
                        sum += v * v;
                        count += 1;
                        // One loudness sample per tenth of a second.
                        if count == 4800 {
                            if let Ok(mut l) = shared.lock() {
                                l.push(loudness(sum, count));
                            }
                            sum = 0.0;
                            count = 0;
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        pipeline.set_state(gst::State::Playing).context("starting the microphone")?;
        Ok(Recorder { pipeline, levels, clock: Clock::start(Instant::now()), path })
    }

    /// How long it recorded so far.
    pub fn elapsed(&self) -> Duration {
        self.clock.elapsed(Instant::now())
    }

    pub fn is_paused(&self) -> bool {
        self.clock.is_paused()
    }

    /// Rests, and keeps what it has. The microphone is not heard meanwhile.
    pub fn pause(&mut self) -> Result<()> {
        self.pipeline.set_state(gst::State::Paused).context("pausing the microphone")?;
        self.clock.pause(Instant::now());
        Ok(())
    }

    /// Goes on in the same file.
    pub fn resume(&mut self) -> Result<()> {
        self.pipeline.set_state(gst::State::Playing).context("starting the microphone again")?;
        self.clock.resume(Instant::now());
        Ok(())
    }

    /// What it recorded so far. While it is paused its file can be played, up to
    /// a tenth of a second from its end.
    pub fn so_far(&self) -> Recording {
        let levels = self.levels.lock().map(|l| l.clone()).unwrap_or_default();
        Recording { path: self.path.clone(), duration_ms: self.elapsed().as_millis() as u64, waveform: waveform(&levels) }
    }

    /// Loudness right now, 0–100, for the recording indicator.
    pub fn level(&self) -> u8 {
        self.levels.lock().ok().and_then(|l| l.last().copied()).unwrap_or(0)
    }

    /// Stops and returns the finished file, or nothing when it is too short
    /// to be meant: that one is thrown away.
    pub fn finish(self) -> Result<Option<Recording>> {
        if too_short(self.elapsed()) {
            self.cancel();
            return Ok(None);
        }
        let recorded = self.so_far();
        // The muxer writes its last page on end of stream; wait for it. A
        // pipeline that rests lets it through once it goes on, and records
        // nothing more.
        self.pipeline.send_event(gst::event::Eos::new());
        if self.is_paused() {
            let _ = self.pipeline.set_state(gst::State::Playing);
        }
        if let Some(bus) = self.pipeline.bus() {
            let _ = bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(3),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            );
        }
        let _ = self.pipeline.set_state(gst::State::Null);
        let size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            let _ = std::fs::remove_file(&self.path);
            return Err(anyhow!("nothing was recorded"));
        }
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        Ok(Some(recorded))
    }

    pub fn cancel(self) {
        let _ = self.pipeline.set_state(gst::State::Null);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Something the player can play: a voice message or an audio file.
#[derive(Clone, PartialEq, Debug)]
pub struct Track {
    /// The message it came with. A file of no message has an empty id.
    pub key: Key,
    pub path: Option<String>,
    pub kind: MediaKind,
    /// Who sent it.
    pub title: String,
    pub file_name: Option<String>,
    pub duration_ms: u64,
    pub outgoing: bool,
    /// It came in and was not listened to yet.
    pub unheard: bool,
    ts: Timestamp,
    /// The server has it no more.
    gone: bool,
}

impl Track {
    /// The track a message is, if it is one.
    pub fn of(m: &Message) -> Option<Track> {
        let Content::Media(media) = &m.content else { return None };
        if !matches!(media.kind, MediaKind::Voice | MediaKind::Audio) {
            return None;
        }
        Some(Track {
            key: transfers::key_of(m),
            path: media.path.clone(),
            kind: media.kind,
            title: if m.outgoing { tr("You").to_string() } else { m.sender_name.clone() },
            file_name: media.file_name.clone(),
            duration_ms: media.duration_ms.unwrap_or(0),
            outgoing: m.outgoing,
            unheard: !m.outgoing && !m.played,
            ts: m.ts,
            gone: media.state == MediaState::Gone,
        })
    }

    /// A recording that was not sent yet, to be heard before that. It is of no
    /// message, and nothing that arrives is played after it.
    pub fn take(recording: &Path, duration_ms: u64) -> Track {
        Track {
            key: Key::default(),
            path: Some(recording.to_string_lossy().into_owned()),
            kind: MediaKind::Voice,
            title: String::new(),
            file_name: None,
            duration_ms,
            outgoing: true,
            unheard: false,
            ts: Timestamp::MAX,
            gone: false,
        }
    }

    /// Whether it is one of those.
    pub fn is_take(&self) -> bool {
        self.key.2.is_empty()
    }

    fn is_here(&self) -> bool {
        self.path.as_deref().is_some_and(|path| Path::new(path).is_file())
    }

    /// What it is called where the sender is named beside it.
    pub fn label(&self) -> String {
        match self.file_name.as_ref().filter(|name| self.kind == MediaKind::Audio && !name.is_empty()) {
            Some(name) => name.clone(),
            None => tr(if self.kind == MediaKind::Audio { "Audio" } else { "Voice message" }).to_string(),
        }
    }
}

/// The voice messages to play after the one that plays, the next one first.
#[derive(Clone, Default)]
pub struct Queue(VecDeque<Track>);

impl Queue {
    /// Those that come after the message `id` in a conversation, whose
    /// `messages` are given in their order. Other kinds of message are left
    /// out, and an audio file is followed by nothing.
    pub fn after<'a>(messages: impl IntoIterator<Item = &'a Message>, id: &str) -> Queue {
        let mut rest = messages.into_iter().skip_while(|m| m.id != id);
        let first = rest.next().and_then(Track::of);
        if first.is_none_or(|track| track.kind != MediaKind::Voice) {
            return Queue::default();
        }
        Queue(rest.filter_map(Track::of).filter(|t| t.kind == MediaKind::Voice).take(QUEUE_LIMIT).collect())
    }

    /// Takes in a message reported while `current` plays: one that waits
    /// here changed, or a new one came after it.
    fn take_in(&mut self, m: &Message, current: &Track) {
        let id = &m.id;
        let track = Track::of(m).filter(|t| t.kind == MediaKind::Voice);
        let Some(track) = track else { return self.forget(id) };
        if let Some(known) = self.0.iter_mut().find(|t| is_of(&t.key, m)) {
            *known = track;
        } else if track.ts > current.ts && *id != current.key.2 && self.0.len() < QUEUE_LIMIT {
            let at = self.0.partition_point(|t| t.ts <= track.ts);
            self.0.insert(at, track);
        }
    }

    fn forget(&mut self, id: &str) {
        self.0.retain(|t| t.key.2 != id);
    }

    /// Takes the next one out. One that nobody has any more is passed over.
    fn next(&mut self) -> Option<Track> {
        while let Some(track) = self.0.pop_front() {
            if !track.gone || track.is_here() {
                return Some(track);
            }
        }
        None
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|t| t.gone && !t.is_here())
    }
}

/// The speed after `speed`, in percent.
fn next_speed(speed: u32) -> u32 {
    let at = SPEEDS.iter().position(|s| *s == speed);
    SPEEDS[at.map_or(0, |at| (at + 1) % SPEEDS.len())]
}

/// The allowed speed closest to one asked for from outside.
fn nearest_speed(speed: u32) -> u32 {
    SPEEDS.into_iter().min_by_key(|s| s.abs_diff(speed)).unwrap_or(100)
}

/// A speed as its button says it, with the decimal mark of the language.
pub fn speed_label(speed: u32, mark: char) -> String {
    match speed % 100 {
        0 => format!("{}×", speed / 100),
        rest => format!("{}{mark}{}×", speed / 100, rest / 10),
    }
}

/// What the player is doing, as told to the widgets that show it.
#[derive(Clone)]
pub struct PlayState {
    pub track: Option<Track>,
    /// Plays, or will as soon as the file has come.
    pub playing: bool,
    /// The file of the track is still being fetched.
    pub waiting: bool,
    pub position_ms: u64,
    /// Since when it goes on from there. Not while its file is being opened, nor
    /// under a finger.
    pub since: Option<Instant>,
    pub duration_ms: u64,
    /// In percent.
    pub speed: u32,
    /// Another one follows.
    pub has_next: bool,
    /// Counts the times the position was changed from outside.
    pub jumps: u32,
    /// Files that could not be played.
    pub broken: Rc<HashSet<Key>>,
}

impl Default for PlayState {
    fn default() -> Self {
        PlayState {
            track: None,
            playing: false,
            waiting: false,
            position_ms: 0,
            since: None,
            duration_ms: 0,
            speed: SPEEDS[0],
            has_next: false,
            jumps: 0,
            broken: Rc::default(),
        }
    }
}

impl PlayState {
    /// Whether this message is the one loaded.
    pub fn is(&self, key: &Key) -> bool {
        self.track.as_ref().is_some_and(|t| t.key == *key)
    }

    /// Whether a recording that was not sent yet is loaded.
    pub fn is_take(&self) -> bool {
        self.track.as_ref().is_some_and(Track::is_take)
    }

    /// How far it is, 0 to 1.
    pub fn fraction(&self) -> f64 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (self.position_ms as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }

    /// The same, to tell where it is until the next report.
    pub fn playhead(&self) -> Playhead {
        let now = Instant::now();
        let runs = self.playing && !self.waiting && self.since.is_some();
        Playhead::new(self.position_ms, self.duration_ms, f64::from(self.speed) / 100.0, runs, self.since.unwrap_or(now))
    }
}

type Listener = Box<dyn Fn(&PlayState) -> bool>;

/// One audio player for the whole app: starting a track stops the previous
/// one.
pub struct Player {
    client: Client,
    toast: Toast,
    playbin: Option<gst::Element>,
    state: RefCell<PlayState>,
    queue: RefCell<Queue>,
    /// What was played before the track of now, the latest last.
    past: RefCell<Vec<Track>>,
    /// Whether the next voice message plays by itself.
    continue_next: Cell<bool>,
    /// What the user asked to hear and has to be fetched first.
    wanted: RefCell<Option<(Track, Queue)>>,
    /// Counts what the user started: a file that comes after something else
    /// was started is not played.
    wishes: Cell<u64>,
    /// Counts the tracks loaded, so that a late answer is not taken for one
    /// about the track of now.
    turn: Cell<u64>,
    /// Where the track begins, as a part of its length, until its file is
    /// open.
    opening: Cell<Option<f64>>,
    /// The track of now was heard, if only its beginning, and the daemon
    /// told so.
    begun: Cell<bool>,
    /// A finger holds the position, and when it last sought.
    dragging: Cell<Option<Instant>>,
    /// The user was told that something could not be played.
    told: Cell<bool>,
    listeners: RefCell<Vec<Listener>>,
    ticking: Cell<bool>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
}

impl Player {
    pub fn new(client: Client, toast: Toast) -> Rc<Player> {
        let playbin = gst::ElementFactory::make("playbin").build().ok();
        if playbin.is_none() {
            log::error!("[audio] GStreamer has no playbin; audio playback is off");
        }
        if let Some(playbin) = &playbin {
            if let Some(sink) = audio_sink() {
                playbin.set_property("audio-sink", &sink);
            }
            if gst::ElementFactory::find("scaletempo").is_none() {
                log::info!("[audio] no scaletempo: a faster voice sounds higher");
            }
        }
        Player::with(playbin, client, toast)
    }

    fn with(playbin: Option<gst::Element>, client: Client, toast: Toast) -> Rc<Player> {
        let player = Rc::new(Player {
            client,
            toast,
            playbin,
            state: RefCell::new(PlayState::default()),
            queue: RefCell::new(Queue::default()),
            past: RefCell::new(Vec::new()),
            continue_next: Cell::new(PlaybackSettings::default().continue_next),
            wanted: RefCell::new(None),
            wishes: Cell::new(0),
            turn: Cell::new(0),
            opening: Cell::new(None),
            begun: Cell::new(false),
            dragging: Cell::new(None),
            told: Cell::new(false),
            listeners: RefCell::new(Vec::new()),
            ticking: Cell::new(false),
            watch: RefCell::new(None),
        });
        if let Some(bus) = player.playbin.as_ref().and_then(|p| p.bus()) {
            let weak = Rc::downgrade(&player);
            let guard = bus.add_watch_local(move |_, msg| {
                let Some(player) = weak.upgrade() else { return glib::ControlFlow::Break };
                match msg.view() {
                    gst::MessageView::Eos(_) => player.ended(),
                    gst::MessageView::Error(e) => {
                        log::warn!("[audio] playback failed: {}", e.error());
                        player.failed();
                    }
                    gst::MessageView::AsyncDone(_) => player.opened(),
                    _ => {}
                }
                glib::ControlFlow::Continue
            });
            *player.watch.borrow_mut() = guard.ok();
        }
        player
    }

    /// Registers a widget's update function. It is dropped once it returns
    /// `false`, which a widget does when it no longer exists.
    pub fn listen(&self, f: impl Fn(&PlayState) -> bool + 'static) {
        let state = self.state.borrow().clone();
        if f(&state) {
            self.listeners.borrow_mut().push(Box::new(f));
        }
    }

    fn publish(&self) {
        self.state.borrow_mut().has_next = !self.queue.borrow().is_empty();
        let state = self.state.borrow().clone();
        // Taken out while running so a listener may register another.
        let mut current = std::mem::take(&mut *self.listeners.borrow_mut());
        current.retain(|f| f(&state));
        let mut listeners = self.listeners.borrow_mut();
        current.append(&mut listeners);
        *listeners = current;
    }

    pub fn state(&self) -> PlayState {
        self.state.borrow().clone()
    }

    /// Whether the file of this message is open, so that it plays on even
    /// when it is deleted meanwhile.
    pub fn holds(&self, key: &Key) -> bool {
        let state = self.state.borrow();
        state.is(key) && !state.waiting
    }

    /// Plays a track, from a part of its length, and then the voice messages
    /// of `queue`. One that is not here is fetched first; it then plays by
    /// itself, unless the user started something else meanwhile.
    pub fn play(self: &Rc<Self>, track: Track, queue: Queue, from: f64) {
        let wish = self.wish();
        self.told.set(false);
        Rc::make_mut(&mut self.state.borrow_mut().broken).remove(&track.key);
        if track.is_here() {
            self.past.borrow_mut().clear();
            *self.queue.borrow_mut() = queue;
            self.load(track, from, true);
            return;
        }
        let (key, ts) = (track.key.clone(), track.ts);
        *self.wanted.borrow_mut() = Some((track, queue));
        let this = self.clone();
        glib::spawn_future_local(async move {
            let dropped = || this.wishes.get() != wish;
            let known = || dropped() || this.wanted.borrow().as_ref().is_some_and(|(track, _)| track.is_here());
            let answer = transfers::bring(&this.client, &key, ts, known).await;
            if dropped() {
                return;
            }
            let Some((mut track, queue)) = this.wanted.borrow_mut().take() else { return };
            match answer {
                Ok(message) => {
                    if let Some(m) = &message {
                        refresh(&mut track, m);
                    }
                    this.past.borrow_mut().clear();
                    *this.queue.borrow_mut() = queue;
                    this.load(track, from, true);
                }
                Err(e) => tell_failed_fetch(&this.toast, &e),
            }
        });
    }

    /// Notes that the user started something, so that what was asked for
    /// before does not come in between.
    pub fn wish(&self) -> u64 {
        self.wishes.set(self.wishes.get() + 1);
        self.wanted.borrow_mut().take();
        self.wishes.get()
    }

    /// Opens the file of a track. It starts once that is done.
    fn load(self: &Rc<Self>, track: Track, from: f64, playing: bool) {
        self.turn.set(self.turn.get() + 1);
        self.dragging.set(None);
        self.begun.set(false);
        self.opening.set(Some(from.clamp(0.0, 1.0)));
        let path = track.path.clone().unwrap_or_default();
        {
            let mut state = self.state.borrow_mut();
            state.duration_ms = track.duration_ms;
            state.position_ms = (track.duration_ms as f64 * from) as u64;
            state.since = None;
            state.track = Some(track);
            state.playing = playing;
            state.waiting = false;
        }
        if let Err(e) = self.open(&path) {
            log::warn!("[audio] {e:#}");
            self.failed();
            return;
        }
        self.tick();
        self.publish();
    }

    fn open(&self, path: &str) -> Result<()> {
        let playbin = self.playbin.as_ref().ok_or_else(|| anyhow!("no audio output"))?;
        playbin.set_state(gst::State::Null)?;
        // Keeps the pitch of a voice that is played faster. One for each
        // file: used again for a sound of another rate it keeps lengths of
        // the one before, and crashes.
        if let Ok(tempo) = gst::ElementFactory::make("scaletempo").build() {
            playbin.set_property("audio-filter", &tempo);
        }
        let uri = glib::filename_to_uri(path, None)?;
        playbin.set_property("uri", uri.as_str());
        playbin.set_state(gst::State::Paused)?;
        Ok(())
    }

    /// The file is open: goes to where it is to begin and starts.
    fn opened(self: &Rc<Self>) {
        // Every seek ends here too.
        let Some(from) = self.opening.take() else { return };
        let Some(playbin) = &self.playbin else { return };
        let (speed, playing) = {
            let mut state = self.state.borrow_mut();
            if let Some(length) = playbin.query_duration::<gst::ClockTime>().filter(|d| d.mseconds() > 0) {
                state.duration_ms = length.mseconds();
            }
            state.position_ms = (state.duration_ms as f64 * from) as u64;
            state.since = Some(Instant::now());
            (state.speed, state.playing)
        };
        if from > 0.0 || speed != 100 {
            let to = self.state.borrow().position_ms;
            self.send_seek(to);
        }
        // One that was paused meanwhile stands ready, and nobody has heard
        // any of it.
        if playing {
            if let Err(e) = playbin.set_state(gst::State::Playing) {
                log::warn!("[audio] {e}");
                self.failed();
                return;
            }
            self.started();
        }
        self.publish();
    }

    /// Tells the daemon, once, that the track of now is being listened to.
    fn started(&self) {
        let Some(track) = self.state.borrow().track.clone() else { return };
        let (account, chat, message) = track.key.clone();
        if message.is_empty() || self.begun.replace(true) {
            return;
        }
        // Its age counts from its last use, not from its download.
        if self.client.has(feature::TRANSFERS) {
            self.client.send(transfers::fetch(track.key));
        }
        if track.unheard && self.client.has(feature::PLAYED) {
            if let Some(track) = self.state.borrow_mut().track.as_mut() {
                track.unheard = false;
            }
            self.client.send(Request::MarkPlayed { account, chat, message });
        }
    }

    /// Goes to a position. Exact, as people look for a word.
    fn send_seek(&self, to_ms: u64) {
        let Some(playbin) = &self.playbin else { return };
        let speed = self.state.borrow().speed;
        let done = playbin.seek(
            speed as f64 / 100.0,
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            gst::ClockTime::from_mseconds(to_ms),
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        if let Err(e) = done {
            log::warn!("[audio] seeking: {e}");
        }
    }

    /// Goes to a part of the length of the track. While a finger holds the
    /// position (`held`) the sound follows it only now and then.
    pub fn seek(&self, fraction: f64, held: bool) {
        let fraction = fraction.clamp(0.0, 1.0);
        let to = {
            let mut state = self.state.borrow_mut();
            if state.track.is_none() || state.waiting {
                return;
            }
            state.position_ms = (state.duration_ms as f64 * fraction) as u64;
            state.since = (!held && self.opening.get().is_none()).then(Instant::now);
            if !held {
                state.jumps = state.jumps.wrapping_add(1);
            }
            state.position_ms
        };
        let rested = self.dragging.get().is_none_or(|last| last.elapsed() >= SEEK_EVERY);
        if self.opening.get().is_some() {
            // Its file is not open yet: that is where it will begin.
            self.opening.set(Some(fraction));
        } else if !held || rested {
            self.send_seek(to);
            self.dragging.set(Some(Instant::now()));
        }
        if !held {
            self.dragging.set(None);
        }
        self.publish();
    }

    /// Goes to a position in milliseconds; past the end, to what follows.
    pub fn seek_to(self: &Rc<Self>, to_ms: i64) {
        let duration = self.state.borrow().duration_ms;
        if duration == 0 {
            return;
        }
        if to_ms > duration as i64 {
            self.next();
        } else {
            self.seek(to_ms.max(0) as f64 / duration as f64, false);
        }
    }

    /// Where it is right now, more exact than the last report.
    pub fn position_ms(&self) -> u64 {
        let state = self.state.borrow();
        if state.track.is_none() || state.waiting || self.opening.get().is_some() {
            return state.position_ms;
        }
        let now = self.playbin.as_ref().and_then(|p| p.query_position::<gst::ClockTime>());
        now.map_or(state.position_ms, |p| p.mseconds())
    }

    /// Notes where it is right now, unless its file is still being opened.
    fn look_at_position(&self) {
        let position = self.position_ms();
        let mut state = self.state.borrow_mut();
        state.position_ms = position;
        state.since = self.opening.get().is_none().then(Instant::now);
    }

    /// Goes on after a pause.
    pub fn resume(self: &Rc<Self>) {
        self.set_playing(true);
    }

    /// Keeps the track and its place. Called too when something else needs
    /// the ears: a call, a recording, a video.
    pub fn pause(self: &Rc<Self>) {
        // Nor does what is still on its way start then.
        self.wish();
        self.set_playing(false);
    }

    pub fn toggle(self: &Rc<Self>) {
        let playing = self.state.borrow().playing;
        if playing { self.pause() } else { self.resume() }
    }

    fn set_playing(self: &Rc<Self>, playing: bool) {
        // What is told now is where it stops, and not the last report.
        self.look_at_position();
        {
            let mut state = self.state.borrow_mut();
            if state.track.is_none() || state.playing == playing {
                return;
            }
            state.playing = playing;
        }
        if playing {
            self.wish();
        }
        // While its file is on its way or being opened there is nothing to
        // stop yet: it starts, or does not, when that is done.
        let ready = !self.state.borrow().waiting && self.opening.get().is_none();
        if ready && let Some(playbin) = &self.playbin {
            let state = if playing { gst::State::Playing } else { gst::State::Paused };
            if let Err(e) = playbin.set_state(state) {
                log::warn!("[audio] {e}");
                self.failed();
                return;
            }
            if playing {
                self.started();
            }
        }
        self.tick();
        self.publish();
    }

    /// Stops and lets go of the track.
    pub fn stop(&self) {
        self.wish();
        self.unload();
    }

    fn unload(&self) {
        self.turn.set(self.turn.get() + 1);
        if let Some(p) = &self.playbin {
            let _ = p.set_state(gst::State::Null);
        }
        self.opening.set(None);
        self.dragging.set(None);
        *self.queue.borrow_mut() = Queue::default();
        self.past.borrow_mut().clear();
        {
            let mut state = self.state.borrow_mut();
            let (speed, broken) = (state.speed, state.broken.clone());
            *state = PlayState { speed, broken, ..PlayState::default() };
        }
        self.publish();
    }

    /// The track came to its end.
    fn ended(self: &Rc<Self>) {
        let voice = self.state.borrow().track.as_ref().is_some_and(|t| t.kind == MediaKind::Voice);
        if voice && self.continue_next.get() { self.next() } else { self.unload() }
    }

    /// The track cannot be played: tells so once, marks it and goes on.
    fn failed(self: &Rc<Self>) {
        let track = self.state.borrow().track.clone();
        if let Some(track) = track {
            Rc::make_mut(&mut self.state.borrow_mut().broken).insert(track.key);
        }
        if !self.told.replace(true) {
            (self.toast)(tr("Could not play the audio").to_string());
        }
        self.ended();
    }

    /// Goes on with the next voice message, or ends when there is none.
    pub fn next(self: &Rc<Self>) {
        let next = self.queue.borrow_mut().next();
        let Some(track) = next else { return self.unload() };
        if let Some(played) = self.state.borrow().track.clone() {
            self.past.borrow_mut().push(played);
        }
        self.go(track);
    }

    /// Back to the start, or to the one before when it has just started.
    pub fn previous(self: &Rc<Self>) {
        let before = if self.position_ms() > RESTART_AFTER_MS { None } else { self.past.borrow_mut().pop() };
        match before {
            Some(track) => {
                if let Some(current) = self.state.borrow().track.clone() {
                    self.queue.borrow_mut().0.push_front(current);
                }
                self.go(track);
            }
            None => self.seek(0.0, false),
        }
    }

    /// Plays a track of the queue. One that is not here is fetched while the
    /// player waits; when it does not come, whatever the reason, the one
    /// after it is next.
    fn go(self: &Rc<Self>, track: Track) {
        if track.is_here() {
            self.load(track, 0.0, true);
            return;
        }
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        if let Some(p) = &self.playbin {
            let _ = p.set_state(gst::State::Null);
        }
        self.opening.set(None);
        let (key, ts) = (track.key.clone(), track.ts);
        {
            let mut state = self.state.borrow_mut();
            state.position_ms = 0;
            state.since = None;
            state.duration_ms = track.duration_ms;
            state.track = Some(track);
            state.playing = true;
            state.waiting = true;
        }
        self.publish();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let dropped = || this.turn.get() != turn;
            let known = || dropped() || this.state.borrow().track.as_ref().is_some_and(Track::is_here);
            let answer = transfers::bring(&this.client, &key, ts, known).await;
            if dropped() {
                return;
            }
            let (track, playing) = {
                let state = this.state.borrow();
                (state.track.clone(), state.playing)
            };
            match (track, answer) {
                (Some(mut track), Ok(message)) => {
                    if let Some(m) = &message {
                        refresh(&mut track, m);
                    }
                    this.load(track, 0.0, playing);
                }
                (_, answer) => {
                    if let Err(e) = answer {
                        log::info!("[audio] the next voice message did not come: {e:#}");
                    }
                    this.ended();
                }
            }
        });
    }

    /// Changes the speed, in percent, at once and for every later track.
    pub fn set_speed(&self, speed: u32) {
        let speed = nearest_speed(speed);
        if self.state.borrow().speed == speed {
            return;
        }
        self.look_at_position();
        let position = self.state.borrow().position_ms;
        let open = {
            let mut state = self.state.borrow_mut();
            state.speed = speed;
            state.track.is_some() && !state.waiting && self.opening.get().is_none()
        };
        if open {
            self.send_seek(position);
        }
        self.publish();
    }

    /// The next speed, chosen by the user: the daemon keeps it.
    pub fn cycle_speed(&self) {
        let speed = self.state.borrow().speed;
        self.choose_speed(next_speed(speed));
    }

    pub fn choose_speed(&self, speed: u32) {
        self.set_speed(speed);
        if self.client.has(feature::SETTINGS) {
            let speed = self.state.borrow().speed;
            self.client.send(Request::SetSettings { changes: serde_json::json!({ "playback": { "speed": speed } }) });
        }
    }

    /// Takes over what the settings of the daemon say about playing.
    pub fn settings(&self, playback: &PlaybackSettings) {
        self.continue_next.set(playback.continue_next);
        self.set_speed(playback.speed);
    }

    /// Takes in what the daemon reported about messages: files that came,
    /// voice messages to play later.
    pub fn messages(&self, account: &str, chat: &str, messages: &[Message]) {
        if let Some((track, queue)) = self.wanted.borrow_mut().as_mut()
            && track.key.0 == account
            && track.key.1 == chat
        {
            for m in messages {
                refresh(track, m);
                queue.take_in(m, track);
            }
        }
        let current = {
            let mut state = self.state.borrow_mut();
            let Some(track) = state.track.as_mut().filter(|t| t.key.0 == account && t.key.1 == chat) else { return };
            messages.iter().for_each(|m| refresh(track, m));
            track.clone()
        };
        if current.kind == MediaKind::Voice {
            let mut queue = self.queue.borrow_mut();
            messages.iter().for_each(|m| queue.take_in(m, &current));
        }
        self.publish();
    }

    /// A conversation has another id now, and with it what plays of it.
    pub fn renamed(&self, account: &str, old: &str, new: &str) {
        let moves = |key: &mut Key| {
            if key.0 == account && key.1 == old {
                key.1 = new.to_string();
            }
        };
        if let Some((track, queue)) = self.wanted.borrow_mut().as_mut() {
            moves(&mut track.key);
            queue.0.iter_mut().for_each(|t| moves(&mut t.key));
        }
        self.queue.borrow_mut().0.iter_mut().for_each(|t| moves(&mut t.key));
        self.past.borrow_mut().iter_mut().for_each(|t| moves(&mut t.key));
        if let Some(track) = self.state.borrow_mut().track.as_mut() {
            moves(&mut track.key);
        }
        self.publish();
    }

    /// A message was deleted. The one that plays goes on to its end.
    pub fn forget(&self, account: &str, chat: &str, message: &str) {
        if self.state.borrow().track.as_ref().is_some_and(|t| t.key.0 == account && t.key.1 == chat) {
            self.queue.borrow_mut().forget(message);
            self.publish();
        }
    }

    /// Reports the position a few times a second while something plays.
    fn tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(REPORT_EVERY, move || {
            let Some(player) = weak.upgrade() else { return glib::ControlFlow::Break };
            let (playing, waiting) = {
                let state = player.state.borrow();
                (state.playing, state.waiting)
            };
            if !playing || waiting {
                player.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            if player.opening.get().is_some() || player.dragging.get().is_some() {
                return glib::ControlFlow::Continue;
            }
            player.look_at_position();
            player.publish();
            glib::ControlFlow::Continue
        });
    }
}

/// Whether a message is the one with this key, which may have been its name
/// until it was sent.
fn is_of(key: &Key, m: &Message) -> bool {
    key.2 == m.id || m.replaces.as_ref() == Some(&key.2)
}

/// Takes over what a message says about its own track.
fn refresh(track: &mut Track, m: &Message) {
    if is_of(&track.key, m)
        && let Some(now) = Track::of(m)
    {
        // Whether it was listened to is decided when it starts.
        *track = Track { unheard: track.unheard && now.unheard, ..now };
    }
}

/// Says why a file did not come. That the user stopped it is known, and that
/// the server has it no more is written where it would be.
pub fn tell_failed_fetch(toast: &Toast, error: &anyhow::Error) {
    let text = format!("{error:#}");
    if text != "Cancelled" && text != "The file is no longer on the server" {
        toast(explain(error, "Could not download"));
    }
}

#[cfg(test)]
mod tests {
    use confluence_core::ipc::{Event, Reply};

    use super::*;
    use crate::client::tests::{Peer, on_a_loop};

    #[test]
    fn loudness_scale() {
        assert_eq!(loudness(0.0, 100), 0);
        assert_eq!(loudness(0.0, 0), 0);
        // Full-scale square wave.
        assert_eq!(loudness(32768.0 * 32768.0 * 10.0, 10), 100);
        // -25 dB sits in the middle.
        let amp = 32768.0 * 10f64.powf(-25.0 / 20.0);
        assert_eq!(loudness(amp * amp * 10.0, 10), 50);
    }

    #[test]
    fn the_microphone_can_be_replaced() {
        assert_eq!(microphone(None), "autoaudiosrc");
        assert_eq!(microphone(Some(" ".into())), "autoaudiosrc");
        let source = microphone(Some("audiotestsrc is-live=true".into()));
        assert!(recording_pipeline(&source).starts_with("audiotestsrc is-live=true ! audioconvert ! "));
    }

    #[test]
    fn recordings_go_into_a_private_directory_of_their_account() {
        let cache = std::env::temp_dir().join(format!("confluence-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let dir = outgoing_dir(&cache, "whatsapp-1").unwrap();
        // Inside what the daemon removes with the account.
        assert_eq!(dir, cache.join("media").join("whatsapp-1").join("outgoing"));
        for made in [&dir, &cache.join("media").join("whatsapp-1"), &cache.join("media")] {
            let mode = std::fs::metadata(made).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", made.display());
        }
        // One left open by an earlier version is closed.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        outgoing_dir(&cache, "whatsapp-1").unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        // An account is one directory, never a way out of the media.
        assert!(outgoing_dir(&cache, "../elsewhere").is_err());
        assert!(outgoing_dir(&cache, "").is_err());
        assert!(outgoing_dir(&cache, "..").is_err());
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn waveform_has_fixed_length_and_keeps_peaks() {
        assert!(waveform(&[]).is_empty());
        let short = waveform(&[10, 90]);
        assert_eq!(short.len(), WAVEFORM_POINTS);
        assert_eq!((short[0], short[WAVEFORM_POINTS - 1]), (10, 90));
        let mut long = vec![5u8; 640];
        long[7] = 99;
        let w = waveform(&long);
        assert_eq!(w.len(), WAVEFORM_POINTS);
        assert_eq!(w[0], 99);
        assert!(w[1..].iter().all(|v| *v == 5));
    }

    #[test]
    fn recording_shorter_than_700_ms_is_discarded() {
        assert!(too_short(Duration::from_millis(0)));
        assert!(too_short(Duration::from_millis(699)));
        assert!(!too_short(Duration::from_millis(700)));
        assert!(!too_short(Duration::from_secs(60)));
    }

    #[test]
    fn a_pause_is_no_part_of_a_recording() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut clock = Clock::start(start);
        assert_eq!((clock.elapsed(at(2000)), clock.is_paused()), (Duration::from_millis(2000), false));
        clock.pause(at(2000));
        assert_eq!((clock.elapsed(at(9000)), clock.is_paused()), (Duration::from_millis(2000), true));
        // Once more changes nothing.
        clock.pause(at(9500));
        clock.resume(at(10_000));
        clock.resume(at(10_500));
        assert_eq!((clock.elapsed(at(11_000)), clock.is_paused()), (Duration::from_millis(3000), false));
        clock.pause(at(11_000));
        clock.resume(at(60_000));
        assert_eq!(clock.elapsed(at(60_250)), Duration::from_millis(3250));
        // A slip of the finger is one of what was recorded.
        let mut slip = Clock::start(start);
        slip.pause(at(400));
        assert!(too_short(slip.elapsed(at(30_000))));
    }

    #[test]
    fn a_recording_is_written_as_it_comes() {
        // The one that is paused is played from its file.
        let pipeline = recording_pipeline("audiotestsrc");
        assert!(pipeline.contains("oggmux max-delay=100000000 max-page-delay=100000000 "), "{pipeline}");
        assert!(pipeline.contains("filesink name=out buffer-mode=unbuffered "), "{pipeline}");
    }

    #[test]
    fn nothing_follows_a_recording_that_is_heard_before_it_is_sent() {
        let take = Track::take(Path::new("/nowhere/voice.ogg"), 4200);
        assert!(take.is_take() && !take.unheard && !take.is_here());
        assert_eq!((take.label(), take.duration_ms), (tr("Voice message").to_string(), 4200));
        assert!(!Track::of(&message("one", 1, MediaKind::Voice)).unwrap().is_take());
        // A voice message that comes meanwhile waits for its own time.
        let mut queue = Queue::default();
        queue.take_in(&message("new", i64::MAX - 1, MediaKind::Voice), &take);
        assert!(queue.is_empty() && queue.0.is_empty());
    }

    #[test]
    fn speed_cycles_100_150_200() {
        assert_eq!(next_speed(100), 150);
        assert_eq!(next_speed(150), 200);
        assert_eq!(next_speed(200), 100);
        // One this version does not offer.
        assert_eq!(next_speed(175), 100);
        assert_eq!((nearest_speed(0), nearest_speed(120), nearest_speed(130), nearest_speed(900)), (100, 100, 150, 200));
    }

    #[test]
    fn speed_label_uses_the_decimal_mark() {
        assert_eq!(speed_label(100, ','), "1×");
        assert_eq!(speed_label(150, ','), "1,5×");
        assert_eq!(speed_label(150, '.'), "1.5×");
        assert_eq!(speed_label(200, '.'), "2×");
    }

    fn message(id: &str, ts: Timestamp, kind: MediaKind) -> Message {
        Message {
            account: "a".into(),
            chat: "c".into(),
            id: id.into(),
            sender_name: "Ana".into(),
            ts,
            content: Content::Media(Media { kind, ..Default::default() }),
            ..Default::default()
        }
    }

    fn with_state(mut m: Message, state: MediaState) -> Message {
        if let Content::Media(media) = &mut m.content {
            media.state = state;
        }
        m
    }

    fn ids(queue: &Queue) -> Vec<&str> {
        queue.0.iter().map(|t| t.key.2.as_str()).collect()
    }

    #[test]
    fn queue_is_the_later_voice_notes_only() {
        let text = Message { content: Content::Text { body: "hello".into() }, ..message("text", 3, MediaKind::Voice) };
        let conversation = [
            message("before", 1, MediaKind::Voice),
            message("now", 2, MediaKind::Voice),
            text,
            message("song", 4, MediaKind::Audio),
            message("one", 5, MediaKind::Voice),
            message("photo", 6, MediaKind::Image),
            message("two", 7, MediaKind::Voice),
        ];
        assert_eq!(ids(&Queue::after(&conversation, "now")), ["one", "two"]);
        assert!(Queue::after(&conversation, "two").0.is_empty());
        assert!(Queue::after(&conversation, "nowhere").0.is_empty());
        // An audio file is followed by nothing.
        assert!(Queue::after(&conversation, "song").0.is_empty());
        let many: Vec<Message> = (0..80).map(|i| message(&i.to_string(), i, MediaKind::Voice)).collect();
        assert_eq!(Queue::after(&many, "0").0.len(), QUEUE_LIMIT);
    }

    #[test]
    fn queue_takes_in_what_arrives_after_the_one_that_plays() {
        let conversation = [message("now", 10, MediaKind::Voice), message("one", 20, MediaKind::Voice)];
        let now = Track::of(&conversation[0]).unwrap();
        let mut queue = Queue::after(&conversation, "now");
        queue.take_in(&message("three", 40, MediaKind::Voice), &now);
        queue.take_in(&message("two", 30, MediaKind::Voice), &now);
        // An older page of the conversation, another kind, the one that plays.
        queue.take_in(&message("old", 5, MediaKind::Voice), &now);
        queue.take_in(&message("photo", 50, MediaKind::Image), &now);
        queue.take_in(&message("now", 10, MediaKind::Voice), &now);
        assert_eq!(ids(&queue), ["one", "two", "three"]);
        // One that waits is changed in its place, and leaves when deleted.
        let mut heard = message("two", 30, MediaKind::Voice);
        heard.played = true;
        queue.take_in(&heard, &now);
        assert_eq!(ids(&queue), ["one", "two", "three"]);
        assert!(!queue.0[1].unheard);
        queue.take_in(&Message { content: Content::Deleted, ..message("one", 20, MediaKind::Voice) }, &now);
        queue.forget("three");
        assert_eq!(ids(&queue), ["two"]);
    }

    #[test]
    fn queue_skips_a_note_that_failed() {
        let conversation = [
            message("now", 1, MediaKind::Voice),
            with_state(message("failed", 2, MediaKind::Voice), MediaState::Failed),
            message("after", 3, MediaKind::Voice),
        ];
        let mut queue = Queue::after(&conversation, "now");
        // It is tried once more; when it fails again the one after follows,
        // also when the daemon reports the failure while it was tried.
        let tried = queue.next().unwrap();
        assert_eq!(tried.key.2, "failed");
        queue.take_in(&conversation[1], &tried);
        assert_eq!(queue.next().unwrap().key.2, "after");
        assert!(queue.next().is_none());
    }

    #[test]
    fn queue_skips_a_note_that_is_gone() {
        let conversation = [
            message("now", 1, MediaKind::Voice),
            with_state(message("gone", 2, MediaKind::Voice), MediaState::Gone),
            message("after", 3, MediaKind::Voice),
            with_state(message("last", 4, MediaKind::Voice), MediaState::Gone),
        ];
        let mut queue = Queue::after(&conversation, "now");
        assert!(!queue.is_empty());
        assert_eq!(queue.next().unwrap().key.2, "after");
        // Nothing that can be played is left.
        assert!(queue.is_empty());
        assert!(queue.next().is_none());
    }

    /// Twenty seconds of silence in a file of its own.
    fn sound(name: &str) -> PathBuf {
        let rate = 8000u32;
        let bytes = rate * 2 * 20;
        let mut wav = Vec::from(*b"RIFF");
        wav.extend((36 + bytes).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        // Samples as they are, one channel.
        wav.extend([1u16, 1].map(u16::to_le_bytes).concat());
        wav.extend([rate, rate * 2].map(u32::to_le_bytes).concat());
        wav.extend([2u16, 16].map(u16::to_le_bytes).concat());
        wav.extend(b"data");
        wav.extend(bytes.to_le_bytes());
        wav.resize(44 + bytes as usize, 0);
        let path = std::env::temp_dir().join(format!("confluence-{name}-{}.wav", std::process::id()));
        std::fs::write(&path, wav).unwrap();
        path
    }

    /// A player that plays to nobody. `None` where GStreamer lacks the parts.
    fn silent_player(client: Client) -> Option<Rc<Player>> {
        gst::init().ok()?;
        let make = |name: &str| gst::ElementFactory::make(name).build().ok();
        make("wavparse")?;
        let (playbin, sink) = (make("playbin")?, make("fakesink")?);
        sink.set_property("sync", true);
        playbin.set_property("audio-sink", &sink);
        Some(Player::with(Some(playbin), client, Rc::new(|text| panic!("the user was told: {text}"))))
    }

    /// The next request, which has to ask for the file of a message.
    async fn fetch_of(peer: &Peer, id: &str) -> u64 {
        match peer.asked().await {
            (asked, Request::FetchMedia { message, .. }) if message == id => asked,
            (_, other) => panic!("not the file of {id}: {other:?}"),
        }
    }

    /// Has the player told that a message is listened to, and nothing more.
    async fn listened(peer: &Peer, id: &str) {
        // Its file is in use.
        fetch_of(peer, id).await;
        let (_, request) = peer.asked().await;
        assert!(matches!(&request, Request::MarkPlayed { message, .. } if message == id), "{request:?}");
    }

    fn with_file(mut m: Message, file: &Path) -> Message {
        if let Content::Media(media) = &mut m.content {
            media.path = Some(file.to_string_lossy().into_owned());
        }
        m
    }

    #[test]
    fn a_note_plays_whichever_comes_first_and_counts_as_heard_once_it_sounds() {
        let file = sound("notes");
        let notes = [("one", 1), ("two", 2), ("three", 3)].map(|(id, ts)| message(id, ts, MediaKind::Voice));
        let come = notes.clone().map(|m| with_file(m, &file));
        on_a_loop(async {
            let (client, peer) = Peer::meet(&[feature::TRANSFERS, feature::PLAYED]).await;
            let Some(player) = silent_player(client.clone()) else {
                return println!("not run: GStreamer lacks playbin or wavparse");
            };
            let hears = player.clone();
            client.on_event(move |event| {
                if let Event::Messages { account, chat, messages } = event {
                    hears.messages(&account, &chat, &messages);
                }
            });
            let from_store = async |m: &Message| {
                let (id, request) = peer.asked().await;
                assert!(matches!(request, Request::GetMessages { .. }), "{request:?}");
                peer.answer(id, Reply::Messages { messages: vec![m.clone()], more: false });
            };

            // The answer comes before the message with its file.
            player.play(Track::of(&notes[0]).unwrap(), Queue::after(&notes, "one"), 0.0);
            peer.answer(fetch_of(&peer, "one").await, Reply::Ok);
            from_store(&come[0]).await;
            listened(&peer, "one").await;
            assert!(player.state().playing && player.state().is(&transfers::key_of(&notes[0])));

            // The same for the one after it, paused while it is on its way:
            // it stands ready and nobody has heard it.
            player.next();
            let asked = fetch_of(&peer, "two").await;
            player.pause();
            peer.answer(asked, Reply::Ok);
            from_store(&come[1]).await;
            assert!(peer.hears_nothing().await, "a note nobody has heard was told as heard");
            let state = player.state();
            assert!(state.is(&transfers::key_of(&notes[1])) && !state.waiting && !state.playing);
            assert!(state.track.unwrap().unheard);
            player.resume();
            listened(&peer, "two").await;
            // Once is enough.
            player.pause();
            player.resume();
            assert!(peer.hears_nothing().await);

            // The usual order: the message, then the answer.
            player.next();
            let asked = fetch_of(&peer, "three").await;
            peer.tell(Event::Messages { account: "a".into(), chat: "c".into(), messages: vec![come[2].clone()] });
            peer.answer(asked, Reply::Ok);
            listened(&peer, "three").await;
            player.stop();
        });
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_state_says_how_far_it_is() {
        let mut state = PlayState { position_ms: 3000, duration_ms: 12_000, ..PlayState::default() };
        assert_eq!(state.fraction(), 0.25);
        state.position_ms = 13_000;
        assert_eq!(state.fraction(), 1.0);
        state.duration_ms = 0;
        assert_eq!(state.fraction(), 0.0);
    }
}
