//! The devices inside this process, through GStreamer's library.
//!
//! One pipeline holds both directions, because the echo canceller has to hear
//! what the speaker plays. Whatever may wait for the sound server happens on
//! a thread of the pipeline's own: a server that hangs then costs that thread
//! and nothing else.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use gst::prelude::*;
use tokio::runtime::Handle;
use tokio::sync::{OnceCell, mpsc, oneshot};
use tokio::task::JoinHandle;

use super::{Capture, FRAME, Playback, RAW};

/// How long the library may take to load; it looks through all plugins the
/// first time.
const LOAD_TIME: Duration = Duration::from_secs(10);
/// Closing the devices for longer than this is worth a line in the log.
const CLOSE_TIME: Duration = Duration::from_secs(2);
/// The reason of a failure may come a little after the failure.
const REASON_TIME: Duration = Duration::from_millis(100);

/// Each element used here with the package that brings it.
const ELEMENTS: [(&str, &str); 11] = [
    ("pulsesrc", "gstreamer1.0-pulseaudio"),
    ("pulsesink", "gstreamer1.0-pulseaudio"),
    ("audiotestsrc", "gstreamer1.0-plugins-base"),
    ("appsrc", "gstreamer1.0-plugins-base"),
    ("appsink", "gstreamer1.0-plugins-base"),
    ("audioconvert", "gstreamer1.0-plugins-base"),
    ("audioresample", "gstreamer1.0-plugins-base"),
    ("queue", "libgstreamer1.0-0"),
    ("capsfilter", "libgstreamer1.0-0"),
    ("webrtcdsp", "gstreamer1.0-plugins-bad"),
    ("webrtcechoprobe", "gstreamer1.0-plugins-bad"),
];

/// Loads the library, once for the whole process.
pub async fn init() -> Result<(), String> {
    static LOADED: OnceCell<Result<(), String>> = OnceCell::const_new();
    let load = LOADED.get_or_init(|| async {
        let started = std::time::Instant::now();
        let loaded = tokio::task::spawn_blocking(gst::init).await;
        log::info!("[sound] GStreamer loaded in {} ms", started.elapsed().as_millis());
        match loaded {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(format!("GStreamer: {e}")),
            Err(e) => Err(format!("GStreamer: {e}")),
        }
    });
    match tokio::time::timeout(LOAD_TIME, load).await {
        Ok(loaded) => loaded.clone(),
        Err(_) => Err("GStreamer takes too long to load".into()),
    }
}

/// The first element that is not installed, in short and with its package.
pub fn missing(source: &str, sink: &str, echo: bool) -> Option<(String, String)> {
    let first = |text: &str| text.split_whitespace().next().unwrap_or_default().to_string();
    let (source, sink) = (first(source), first(sink));
    let mut needed = vec![source.as_str(), &sink, "appsrc", "appsink", "audioconvert", "audioresample", "queue"];
    needed.push("capsfilter");
    if echo {
        needed.extend(["webrtcdsp", "webrtcechoprobe"]);
    }
    // Elements that somebody else named are not in the table: building the
    // pipeline tells about them.
    let known = needed.iter().filter_map(|name| ELEMENTS.iter().find(|(element, _)| element == name));
    let (element, package) = known.into_iter().find(|(element, _)| gst::ElementFactory::find(element).is_none())?;
    Some((format!("element {element} is missing"), format!("element {element} is missing ({package})")))
}

fn description(number: u32, source: &str, sink: &str, echo: bool) -> String {
    let (clean, probe) = if echo {
        (
            format!(
                "! webrtcdsp probe=speaker-{number} echo-cancel=true noise-suppression=true gain-control=true \
                 high-pass-filter=true "
            ),
            format!("! webrtcechoprobe name=speaker-{number} "),
        )
    } else {
        Default::default()
    };
    // The microphone's end does not hold up the start: a microphone that
    // opens and says nothing is found out by the clock.
    format!(
        "{source} ! queue name=mic{number} leaky=downstream max-size-buffers=0 max-size-bytes=0 \
         max-size-time=200000000 ! audioconvert ! audioresample ! {RAW} {clean}\
         ! appsink name=captured sync=false async=false max-buffers=20 drop=true \
         appsrc name=heard is-live=true do-timestamp=true format=time leaky-type=downstream max-buffers=10 \
         caps=\"{RAW}\" {probe}! queue name=heard{number} leaky=downstream max-size-buffers=6 max-size-bytes=0 \
         max-size-time=0 ! audioconvert ! audioresample ! {sink}"
    )
}

type Job = Box<dyn FnOnce(&gst::Pipeline) + Send>;

/// Dropping it closes the devices.
pub struct Pipeline {
    /// What went wrong, in the words of the element concerned.
    pub faults: mpsc::UnboundedReceiver<String>,
    number: u32,
    heard: gst_app::AppSrc,
    /// Work for the thread that owns the pipeline.
    jobs: std::sync::mpsc::Sender<Job>,
    closed: Option<oneshot::Receiver<()>>,
    playing: Option<JoinHandle<()>>,
    runtime: Handle,
}

impl Pipeline {
    pub fn build(source: &str, sink: &str, echo: bool, capture: Capture, runtime: &Handle) -> Result<Self, String> {
        // Echo probes are found by name in the whole process.
        static NUMBER: AtomicU32 = AtomicU32::new(1);
        let number = NUMBER.fetch_add(1, Relaxed);
        let built = gst::parse::launch(&description(number, source, sink, echo)).map_err(|e| e.to_string())?;
        let pipeline = built.downcast::<gst::Pipeline>().map_err(|_| "not a pipeline".to_string())?;
        let captured = pipeline.by_name("captured").and_then(|e| e.downcast::<gst_app::AppSink>().ok());
        let heard = pipeline.by_name("heard").and_then(|e| e.downcast::<gst_app::AppSrc>().ok());
        let (captured, heard) = captured.zip(heard).ok_or("the pipeline has no ends")?;
        let (tell, faults) = mpsc::unbounded_channel();

        let mut cutter = Cutter::default();
        let ended = tell.clone();
        captured.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(data) = sample.buffer().and_then(|b| b.map_readable().ok()) {
                        cutter.cut(&data, |frame| capture.frame(frame));
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .eos(move |_| {
                    let _ = ended.send("the microphone ended".into());
                })
                .build(),
        );
        if let Some(bus) = pipeline.bus() {
            let weak = pipeline.downgrade();
            bus.set_sync_handler(move |_, message| {
                match message.view() {
                    gst::MessageView::Error(e) => {
                        let element = e.src().and_then(|s| s.downcast_ref::<gst::Element>()).and_then(|e| e.factory());
                        let name = element.map_or_else(|| "pipeline".into(), |f| f.name().to_string());
                        log::debug!("[sound] {name}: {}", e.debug().unwrap_or_default());
                        let _ = tell.send(format!("{name}: {}", e.error()));
                    }
                    gst::MessageView::Eos(_) => {
                        let _ = tell.send("the devices ended".into());
                    }
                    gst::MessageView::Latency(_) => {
                        // Not here: this is a thread of the pipeline.
                        if let Some(pipeline) = weak.upgrade() {
                            pipeline.call_async(|p| {
                                let _ = p.recalculate_latency();
                            });
                        }
                    }
                    _ => {}
                }
                gst::BusSyncReply::Drop
            });
        }

        let (jobs, work) = std::sync::mpsc::channel::<Job>();
        let (done, closed) = oneshot::channel();
        let thread = move || {
            for job in work {
                job(&pipeline);
            }
            let _ = pipeline.set_state(gst::State::Null);
            let _ = done.send(());
        };
        std::thread::Builder::new().name(format!("sound{number}")).spawn(thread).map_err(|e| e.to_string())?;
        Ok(Pipeline { faults, number, heard, jobs, closed: Some(closed), playing: None, runtime: runtime.clone() })
    }

    /// Connects to the sound server without opening a device.
    pub async fn warm(&self, limit: Duration) -> Result<(), String> {
        self.ask(limit, |p| p.set_state(gst::State::Ready).map(|_| ()).map_err(|e| e.to_string()))
            .await
            .unwrap_or_else(|| Err("the sound server does not answer".into()))
    }

    /// Opens the devices and starts playing.
    pub async fn open(&mut self, limit: Duration, mut playback: Playback) -> Result<(), String> {
        let heard = self.heard.clone();
        // From the start: the speaker is not open before it has something.
        self.playing = Some(self.runtime.spawn(async move {
            while let Some(piece) = playback.next().await {
                let bytes: Vec<u8> = piece.iter().flat_map(|s| s.to_le_bytes()).collect();
                // Refused until the pipeline starts, which is no loss.
                let _ = heard.push_buffer(gst::Buffer::from_mut_slice(bytes));
            }
        }));
        let opened = self.ask(limit, move |p| {
            p.set_state(gst::State::Playing).map_err(|e| e.to_string())?;
            let wait = gst::ClockTime::from_mseconds(limit.as_millis() as u64);
            let (result, now, _) = p.state(wait);
            result.map_err(|e| e.to_string())?;
            Ok(now == gst::State::Playing)
        });
        let late = || format!("the devices did not open in {} ms", limit.as_millis());
        let opened = match opened.await {
            Some(Ok(true)) => Ok(()),
            Some(Ok(false)) | None => Err(late()),
            Some(Err(e)) => Err(e),
        };
        match opened {
            Ok(()) => Ok(()),
            // The element concerned knows better.
            Err(e) => match tokio::time::timeout(REASON_TIME, self.faults.recv()).await {
                Ok(Some(fault)) => Err(fault),
                _ => Err(e),
            },
        }
    }

    /// The names of the devices that were opened, and the microphone's rate.
    pub async fn devices(&self) -> (String, String, i32) {
        let number = self.number;
        let names = self.ask(REASON_TIME, move |p| {
            let current = |element: &str| {
                let element = p.by_name(element)?;
                element.has_property("current-device").then(|| element.property::<Option<String>>("current-device"))?
            };
            let pad = p.by_name(&format!("mic{number}")).and_then(|q| q.static_pad("sink"));
            let caps = pad.and_then(|p| p.current_caps());
            let rate = caps.and_then(|c| c.structure(0).and_then(|s| s.get::<i32>("rate").ok()));
            (current("mic"), current("out"), rate.unwrap_or(0))
        });
        let (source, sink, rate) = names.await.unwrap_or_default();
        (source.unwrap_or_else(|| "-".into()), sink.unwrap_or_else(|| "-".into()), rate)
    }

    /// Has the pipeline's thread do something, and waits this long for it.
    async fn ask<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce(&gst::Pipeline) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, answered) = oneshot::channel();
        self.jobs
            .send(Box::new(move |p| {
                let _ = answer.send(work(p));
            }))
            .ok()?;
        tokio::time::timeout(limit, answered).await.ok()?.ok()
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        if let Some(playing) = &self.playing {
            playing.abort();
        }
        // The thread closes the devices when `jobs` goes.
        if let Some(closed) = self.closed.take() {
            let number = self.number;
            self.runtime.spawn(async move {
                if tokio::time::timeout(CLOSE_TIME, closed).await.is_err() {
                    log::warn!("[sound] the sound server does not let go of pipeline {number}");
                }
            });
        }
    }
}

/// Cuts sound that comes in pieces of any length into frames.
#[derive(Default)]
struct Cutter(Vec<i16>);

impl Cutter {
    fn cut(&mut self, bytes: &[u8], mut frame: impl FnMut(Vec<i16>)) {
        self.0.extend(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        while self.0.len() >= FRAME {
            let rest = self.0.split_off(FRAME);
            frame(std::mem::replace(&mut self.0, rest));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_cut_from_pieces_of_any_length() {
        let sound: Vec<i16> = (0..3000).collect();
        let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut cutter = Cutter::default();
        let mut frames = Vec::new();
        for piece in bytes.chunks(442) {
            cutter.cut(piece, |f| frames.push(f));
        }
        assert_eq!(frames.iter().map(Vec::len).collect::<Vec<_>>(), [FRAME; 3]);
        assert_eq!(frames.concat(), sound[..3 * FRAME]);
        assert_eq!(cutter.0, sound[3 * FRAME..]);
    }

    #[test]
    fn each_pipeline_has_an_echo_probe_of_its_own() {
        let text = description(7, "pulsesrc", "pulsesink", true);
        assert!(text.contains("webrtcdsp probe=speaker-7 ") && text.contains("webrtcechoprobe name=speaker-7 "));
        let plain = description(8, "pulsesrc", "pulsesink", false);
        assert!(!plain.contains("webrtc"));
    }
}
