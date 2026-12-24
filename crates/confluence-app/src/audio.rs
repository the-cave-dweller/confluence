//! Voice messages: recording to Opus in Ogg and playback, both on GStreamer.

use std::cell::{Cell, RefCell};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use gst::prelude::*;
use gtk::glib;
use confluence_core::paths;

/// Samples of a voice message's waveform, as the protocols carry it.
const WAVEFORM_POINTS: usize = 64;

/// The GStreamer element that `CONFLUENCE_MICROPHONE` names to record from
/// instead of the microphone. Tests set it: they must reach no real one.
fn microphone(named: Option<String>) -> String {
    named.filter(|text| !text.trim().is_empty()).unwrap_or_else(|| "autoaudiosrc".into())
}

/// Mono 48 kHz Opus at voice bitrate is what both WhatsApp and the Matrix
/// voice-message convention expect.
fn recording_pipeline(source: &str) -> String {
    format!(
        "{source} ! audioconvert ! audioresample \
             ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! tee name=t \
             t. ! queue ! opusenc bitrate=24000 audio-type=voice ! oggmux ! filesink name=out \
             t. ! queue leaky=downstream ! appsink name=meter sync=false"
    )
}

/// The element that `CONFLUENCE_AUDIO_SINK` names to play into instead of
/// the sound card, for the same reason. One that cannot be made is left out.
fn audio_sink() -> Option<gst::Element> {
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
fn outgoing_dir(cache: &Path, account: &str) -> Result<PathBuf> {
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

pub struct Recording {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub waveform: Vec<u8>,
}

pub struct Recorder {
    pipeline: gst::Pipeline,
    levels: Arc<Mutex<Vec<u8>>>,
    started: Instant,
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
        Ok(Recorder { pipeline, levels, started: Instant::now(), path })
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Loudness right now, 0–100, for the recording indicator.
    pub fn level(&self) -> u8 {
        self.levels.lock().ok().and_then(|l| l.last().copied()).unwrap_or(0)
    }

    /// Stops and returns the finished file.
    pub fn finish(self) -> Result<Recording> {
        let duration_ms = self.started.elapsed().as_millis() as u64;
        // The muxer writes its last page on end of stream; wait for it.
        self.pipeline.send_event(gst::event::Eos::new());
        if let Some(bus) = self.pipeline.bus() {
            let _ = bus.timed_pop_filtered(
                gst::ClockTime::from_seconds(3),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            );
        }
        let _ = self.pipeline.set_state(gst::State::Null);
        let levels = self.levels.lock().map(|l| l.clone()).unwrap_or_default();
        let size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            let _ = std::fs::remove_file(&self.path);
            return Err(anyhow!("nothing was recorded"));
        }
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        Ok(Recording { path: self.path.clone(), duration_ms, waveform: waveform(&levels) })
    }

    pub fn cancel(self) {
        let _ = self.pipeline.set_state(gst::State::Null);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What the player is doing, as told to the widgets that show it.
#[derive(Clone, Default)]
pub struct PlayState {
    pub path: Option<String>,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
}

type Listener = Box<dyn Fn(&PlayState) -> bool>;

/// One audio player for the whole app: starting a file stops the previous one.
pub struct Player {
    playbin: Option<gst::Element>,
    state: RefCell<PlayState>,
    listeners: RefCell<Vec<Listener>>,
    ticking: Cell<bool>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
}

impl Player {
    pub fn new() -> Rc<Player> {
        let playbin = gst::ElementFactory::make("playbin").build().ok();
        if playbin.is_none() {
            log::error!("[audio] GStreamer has no playbin; audio playback is off");
        }
        if let (Some(playbin), Some(sink)) = (&playbin, audio_sink()) {
            playbin.set_property("audio-sink", &sink);
        }
        let player = Rc::new(Player {
            playbin,
            state: RefCell::new(PlayState::default()),
            listeners: RefCell::new(Vec::new()),
            ticking: Cell::new(false),
            watch: RefCell::new(None),
        });
        if let Some(bus) = player.playbin.as_ref().and_then(|p| p.bus()) {
            let weak = Rc::downgrade(&player);
            let guard = bus.add_watch_local(move |_, msg| {
                let Some(player) = weak.upgrade() else { return glib::ControlFlow::Break };
                match msg.view() {
                    gst::MessageView::Eos(_) => player.stop(),
                    gst::MessageView::Error(e) => {
                        log::warn!("[audio] playback failed: {}", e.error());
                        player.stop();
                    }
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
        f(&self.state.borrow());
        self.listeners.borrow_mut().push(Box::new(f));
    }

    fn publish(&self) {
        let state = self.state.borrow().clone();
        // Taken out while running so a listener may register another.
        let mut current = std::mem::take(&mut *self.listeners.borrow_mut());
        current.retain(|f| f(&state));
        let mut listeners = self.listeners.borrow_mut();
        current.append(&mut listeners);
        *listeners = current;
    }

    /// Plays the file, or pauses it when it is the one playing.
    pub fn toggle(self: &Rc<Self>, path: &str) -> Result<()> {
        let playbin = self.playbin.as_ref().ok_or_else(|| anyhow!("no audio output"))?;
        let (same, playing) = {
            let s = self.state.borrow();
            (s.path.as_deref() == Some(path), s.playing)
        };
        if same && playing {
            playbin.set_state(gst::State::Paused)?;
            self.state.borrow_mut().playing = false;
        } else {
            if !same {
                playbin.set_state(gst::State::Null)?;
                let uri = glib::filename_to_uri(path, None)?;
                playbin.set_property("uri", uri.as_str());
                *self.state.borrow_mut() = PlayState { path: Some(path.to_string()), ..PlayState::default() };
            }
            playbin.set_state(gst::State::Playing)?;
            self.state.borrow_mut().playing = true;
            self.tick();
        }
        self.publish();
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(p) = &self.playbin {
            let _ = p.set_state(gst::State::Null);
        }
        *self.state.borrow_mut() = PlayState::default();
        self.publish();
    }

    /// Reports the position a few times a second while something plays.
    fn tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let Some(player) = weak.upgrade() else { return glib::ControlFlow::Break };
            if !player.state.borrow().playing {
                player.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            if let Some(p) = &player.playbin {
                let mut s = player.state.borrow_mut();
                if let Some(pos) = p.query_position::<gst::ClockTime>() {
                    s.position_ms = pos.mseconds();
                }
                if let Some(dur) = p.query_duration::<gst::ClockTime>() {
                    s.duration_ms = dur.mseconds();
                }
            }
            player.publish();
            glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
