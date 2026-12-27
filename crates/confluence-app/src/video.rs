//! Video of a call. The daemon relays H.264 over a Unix socket (framing in
//! `confluence_core::video`); this side decodes the peer's pictures onto the
//! call screen and encodes the camera's.

use std::cell::Cell;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use gst::prelude::*;
use gtk::{gdk, glib};
use confluence_core::video::{Packet, PacketKind};

use crate::cameras::{self, Camera, Facing};

/// How long a camera has to give its first picture.
const FIRST_PICTURE: Duration = Duration::from_secs(8);
/// How often a camera that is waited for, or in use, is looked after.
const LOOK: Duration = Duration::from_millis(50);
const LOOK_AFTER: Duration = Duration::from_millis(500);

/// A decoded picture on its way to the screen.
struct Picture {
    local: bool,
    width: i32,
    height: i32,
    stride: usize,
    pixels: Vec<u8>,
}

enum ToScreen {
    Picture(Picture),
    /// The peer stopped its camera.
    RemotePaused,
}

/// A camera and the quarter turns its pictures get, clockwise.
#[derive(Clone, PartialEq, Debug)]
pub struct Shot {
    pub camera: Camera,
    pub turns: u8,
}

/// What became of a camera. The number is the one `VideoLink::open` gave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Told {
    /// Its pictures come.
    Open(u64),
    /// It could not be started. `back`: the one before is in use again.
    Failed { ticket: u64, back: bool },
    /// It stopped by itself, as one that is unplugged does.
    Lost(u64),
}

enum Job {
    /// Changes over to a camera, and back to `before` when it does not start.
    Open { ticket: u64, shot: Shot, before: Option<Shot> },
    Close,
}

pub struct VideoLink {
    socket: UnixStream,
    decoder: gst::Pipeline,
    /// What the camera is to do. It is let go when this goes.
    jobs: mpsc::Sender<Job>,
    tickets: Cell<u64>,
}

/// The time of the pictures sent. It goes on from one camera to the next, as
/// the other side takes one that is older than the last for a late one.
struct Clock {
    begun: Instant,
    /// Of the last picture, in milliseconds.
    last: AtomicU64,
}

impl Clock {
    /// Where the pictures of a camera that starts now begin.
    fn start(&self) -> u64 {
        let now = self.begun.elapsed().as_millis() as u64;
        now.max(self.last.load(Ordering::Relaxed) + 1)
    }
}

/// The first H.264 encoder this system has, with low-latency settings.
/// WhatsApp takes Constrained Baseline with the parameter sets repeated.
fn encoder() -> Option<&'static str> {
    [
        ("x264enc", "x264enc tune=zerolatency speed-preset=ultrafast bitrate=500 key-int-max=45 bframes=0 ! video/x-h264,profile=constrained-baseline"),
        ("openh264enc", "openh264enc bitrate=500000 gop-size=45 complexity=low rate-control=bitrate"),
        ("v4l2h264enc", "v4l2h264enc"),
        ("vah264enc", "vah264enc bitrate=500 key-int-max=45"),
    ]
    .into_iter()
    .find(|(name, _)| gst::ElementFactory::find(name).is_some())
    .map(|(_, description)| description)
}

/// The size of the pictures sent: as large as fits into 640 by 640 with the
/// proportion of the camera, which on a phone is higher than wide, in square
/// pixels and even numbers, as the encoders want them. Naming a width and a
/// height here would press every camera into that shape.
const SIZE: &str = "video/x-raw,pixel-aspect-ratio=1/1,width=[2,640,2],height=[2,640,2]";

/// What turns the peer's H.264 into pictures in ordinary memory. A decoder
/// of the device itself, which `decodebin` would take first on a phone, keeps
/// its pictures where nothing here can read them, and none is shown.
fn h264_decoder() -> &'static str {
    [
        // One thread: more of them hold pictures back.
        ("avdec_h264", "avdec_h264 max-threads=1"),
        ("openh264dec", "openh264dec"),
        ("droidvdec", "droidvdec ! video/x-raw,format=I420"),
    ]
    .into_iter()
    .find(|(name, _)| gst::ElementFactory::find(name).is_some())
    .map_or("decodebin", |(_, description)| description)
}

/// Turns an RGBA picture clockwise by `turns` quarter turns. Returns the
/// pixels without padding between the rows, and the new width and height;
/// `None` when the picture is not as large as it says.
fn rotate(pixels: &[u8], width: usize, height: usize, stride: usize, turns: u8) -> Option<(Vec<u8>, usize, usize)> {
    if width == 0 || height == 0 || stride < width * 4 || pixels.len() < stride * (height - 1) + width * 4 {
        return None;
    }
    let turns = turns & 3;
    let (w, h) = if turns % 2 == 1 { (height, width) } else { (width, height) };
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            // Where the pixel at (x, y) of the turned picture comes from.
            let (from_x, from_y) = match turns {
                1 => (y, height - 1 - x),
                2 => (width - 1 - x, height - 1 - y),
                3 => (width - 1 - y, x),
                _ => (x, y),
            };
            let (from, to) = (from_y * stride + from_x * 4, (y * w + x) * 4);
            out[to..to + 4].copy_from_slice(&pixels[from..from + 4]);
        }
    }
    Some((out, w, h))
}

/// Turns each row of an RGBA picture round, as a mirror does.
fn mirror(pixels: &mut [u8], width: usize, stride: usize) {
    if stride < width * 4 {
        return;
    }
    for row in pixels.chunks_mut(stride).filter(|row| row.len() >= width * 4) {
        for x in 0..width / 2 {
            for byte in 0..4 {
                row.swap(x * 4 + byte, (width - 1 - x) * 4 + byte);
            }
        }
    }
}

/// How the pictures of a pipeline are shown.
enum Shown {
    /// The peer's, with the quarter turns this holds at the time.
    Remote(Arc<AtomicU8>),
    /// One's own.
    Local { mirrored: bool },
}

/// Sends decoded frames of a pipeline's `name` appsink to the main thread.
fn forward_pictures(pipeline: &gst::Pipeline, name: &str, shown: Shown, tx: async_channel::Sender<ToScreen>) -> Result<()> {
    let (local, mirrored, turns) = match shown {
        Shown::Remote(turns) => (false, false, turns),
        Shown::Local { mirrored } => (true, mirrored, Arc::default()),
    };
    let sink = pipeline
        .by_name(name)
        .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
        .ok_or_else(|| anyhow!("no {name} sink"))?;
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |sink| {
                let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let info = sample
                    .caps()
                    .and_then(|c| gst_video::VideoInfo::from_caps(c).ok())
                    .ok_or(gst::FlowError::NotNegotiated)?;
                let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                let (width, height, stride) = (info.width() as usize, info.height() as usize, info.stride()[0] as usize);
                // A phone held another way sends its pictures lying down
                // and says by how much to turn them back.
                let turned = match turns.load(Ordering::Relaxed) & 3 {
                    0 => None,
                    turns => rotate(map.as_slice(), width, height, stride, turns),
                };
                let (mut pixels, width, height, stride) = match turned {
                    Some((pixels, width, height)) => (pixels, width, height, width * 4),
                    None => (map.as_slice().to_vec(), width, height, stride),
                };
                if mirrored {
                    mirror(&mut pixels, width, stride);
                }
                let picture = Picture { local, width: width as i32, height: height as i32, stride, pixels };
                // A busy main loop drops pictures instead of queueing them.
                let _ = tx.try_send(ToScreen::Picture(picture));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    Ok(())
}

/// The pipeline of a camera: its pictures, as this side sees them, and
/// encoded for the socket. `came` is told of the first one that left.
fn capture(shot: &Shot, eye: &Eye, came: mpsc::SyncSender<()>) -> Result<gst::Pipeline> {
    let encoder = encoder().ok_or_else(|| anyhow!("GStreamer has no H.264 encoder installed"))?;
    // Turned once they are small, which costs less.
    let turn = match shot.turns & 3 {
        0 => "",
        1 => "! videoflip method=clockwise",
        2 => "! videoflip method=rotate-180",
        _ => "! videoflip method=counterclockwise",
    };
    let description = format!(
        "videoconvert ! videoscale ! videorate ! {SIZE},framerate=15/1 {turn} ! tee name=t \
         t. ! queue leaky=downstream max-size-buffers=2 ! videoconvert ! video/x-raw,format=RGBA \
            ! appsink name=preview max-buffers=1 drop=true sync=false \
         t. ! queue leaky=downstream max-size-buffers=4 ! videoconvert ! video/x-raw,format=I420 ! {encoder} \
            ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
            ! appsink name=enc max-buffers=30 sync=false"
    );
    let rest = gst::parse::bin_from_description(&description, true)?;
    let source = cameras::element(&shot.camera)?;
    let pipeline = gst::Pipeline::new();
    pipeline.add_many([&source, rest.upcast_ref()])?;
    source.link(&rest)?;
    // People know themselves from the mirror. The others are not in one.
    let mirrored = shot.camera.facing == Facing::Front;
    forward_pictures(&pipeline, "preview", Shown::Local { mirrored }, eye.screen.clone())?;
    let encoded = pipeline
        .by_name("enc")
        .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
        .ok_or_else(|| anyhow!("no encoder sink"))?;
    let (writer, clock) = (eye.writer.clone(), eye.clock.clone());
    // What the time of the first picture was, here and in the pipeline.
    let mut begun: Option<(u64, u64)> = None;
    encoded.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |sink| {
                let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                let kind = if buffer.flags().contains(gst::BufferFlags::DELTA_UNIT) { PacketKind::Delta } else { PacketKind::Key };
                if begun.is_none() && kind == PacketKind::Delta {
                    // Nobody can see it without the ones before.
                    return Ok(gst::FlowSuccess::Ok);
                }
                let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                let at = buffer.pts().map(|t| t.mseconds()).unwrap_or(0);
                let (start, first) = *begun.get_or_insert_with(|| (clock.start(), at));
                let pts_ms = start + at.saturating_sub(first);
                clock.last.store(pts_ms, Ordering::Relaxed);
                let packet = Packet { kind, pts_ms, payload: map.as_slice().to_vec() };
                let mut socket = writer.lock().map_err(|_| gst::FlowError::Error)?;
                packet.write_to(&mut *socket).map_err(|_| gst::FlowError::Eos)?;
                let _ = came.try_send(());
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    Ok(pipeline)
}

/// How opening a camera went.
enum Opening {
    Done,
    /// There is something else to do by now.
    Overtaken,
    Failed(anyhow::Error),
}

/// Looks after the camera, on a thread of its own: opening and closing one
/// takes time, and one has to be closed before the next can be opened.
struct Eye {
    jobs: mpsc::Receiver<Job>,
    /// Taken from `jobs` while a camera was waited for.
    next: Option<Job>,
    /// Nobody gives jobs any more.
    over: bool,
    /// The peer may have pictures, and was not told yet that no more come.
    seen: bool,
    /// The camera in use, also for who is asked for a key picture.
    running: Arc<Mutex<Option<gst::Pipeline>>>,
    writer: Arc<Mutex<UnixStream>>,
    clock: Arc<Clock>,
    screen: async_channel::Sender<ToScreen>,
    told: async_channel::Sender<Told>,
}

impl Eye {
    fn work(mut self) {
        let mut open = 0;
        while !self.over {
            match self.wait() {
                Ok(Some(Job::Open { ticket, shot, before })) => {
                    open = ticket;
                    self.close();
                    let told = match self.open(&shot) {
                        Opening::Done => Told::Open(ticket),
                        Opening::Overtaken => continue,
                        Opening::Failed(e) => {
                            log::warn!("[video] camera {}: {e:#}", cameras::described(&shot.camera));
                            let back = match before.map(|before| self.open(&before)) {
                                Some(Opening::Done) => true,
                                Some(Opening::Overtaken) => continue,
                                Some(Opening::Failed(_)) | None => false,
                            };
                            if !back {
                                self.pause();
                            }
                            Told::Failed { ticket, back }
                        }
                    };
                    let _ = self.told.try_send(told);
                }
                Ok(Some(Job::Close)) => {
                    self.close();
                    self.pause();
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("[video] the camera stopped: {e:#}");
                    self.close();
                    self.pause();
                    let _ = self.told.try_send(Told::Lost(open));
                }
            }
        }
        self.close();
    }

    /// The next job, or what went wrong with the camera in use meanwhile.
    fn wait(&mut self) -> Result<Option<Job>> {
        if let Some(job) = self.next.take() {
            return Ok(Some(job));
        }
        let running = self.running.lock().ok().and_then(|running| running.clone());
        let Some(running) = running else {
            let job = self.jobs.recv();
            self.over = job.is_err();
            return Ok(job.ok());
        };
        match self.jobs.recv_timeout(LOOK_AFTER) {
            Ok(job) => Ok(Some(job)),
            Err(RecvTimeoutError::Disconnected) => {
                self.over = true;
                Ok(None)
            }
            Err(RecvTimeoutError::Timeout) => trouble(&running).map(|()| None),
        }
    }

    /// Whether something else is to be done by now.
    fn overtaken(&mut self) -> bool {
        loop {
            match self.jobs.try_recv() {
                // Of several only the last one counts.
                Ok(job) => self.next = Some(job),
                Err(e) => {
                    self.over |= e == TryRecvError::Disconnected;
                    return self.next.is_some() || self.over;
                }
            }
        }
    }

    fn open(&mut self, shot: &Shot) -> Opening {
        let opening = self.start(shot);
        if !matches!(opening, Opening::Done) {
            self.close();
        }
        opening
    }

    /// Starts a camera and waits until its pictures come.
    fn start(&mut self, shot: &Shot) -> Opening {
        log::info!("[video] camera on: {}, {} quarter turns", cameras::described(&shot.camera), shot.turns);
        let (came, first) = mpsc::sync_channel(1);
        let pipeline = match capture(shot, self, came) {
            Ok(pipeline) => pipeline,
            Err(e) => return Opening::Failed(e),
        };
        if let Ok(mut running) = self.running.lock() {
            *running = Some(pipeline.clone());
        }
        self.seen = true;
        let started = pipeline.set_state(gst::State::Playing);
        // Its own words say more than that it did not start.
        if let Err(e) = trouble(&pipeline).and_then(|()| Ok(started.map(|_| ())?)) {
            return Opening::Failed(e);
        }
        let begun = Instant::now();
        while first.recv_timeout(LOOK).is_err() {
            if let Err(e) = trouble(&pipeline) {
                return Opening::Failed(e);
            }
            if self.overtaken() {
                return Opening::Overtaken;
            }
            if begun.elapsed() > FIRST_PICTURE {
                return Opening::Failed(anyhow!("no picture came"));
            }
        }
        log::info!("[video] its pictures come after {} ms", begun.elapsed().as_millis());
        Opening::Done
    }

    /// Lets go of the camera in use, if there is one.
    fn close(&self) {
        let running = self.running.lock().ok().and_then(|mut running| running.take());
        let Some(pipeline) = running else { return };
        if let Err(e) = pipeline.set_state(gst::State::Null) {
            log::warn!("[video] camera: {e}");
        }
        log::info!("[video] camera off");
    }

    /// Tells the peer that no more pictures come.
    fn pause(&mut self) {
        if self.seen
            && let Ok(mut socket) = self.writer.lock() {
            let _ = Packet { kind: PacketKind::Paused, pts_ms: 0, payload: Vec::new() }.write_to(&mut *socket);
            let _ = socket.flush();
        }
        self.seen = false;
    }
}

/// What a pipeline reported to have gone wrong, if anything.
fn trouble(pipeline: &gst::Pipeline) -> Result<()> {
    let Some(message) = pipeline.bus().and_then(|bus| bus.pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos])) else {
        return Ok(());
    };
    match message.view() {
        gst::MessageView::Error(e) => bail!("{} ({})", e.error(), e.debug().unwrap_or_default()),
        _ => bail!("it gives no more pictures"),
    }
}

impl VideoLink {
    /// Shows the peer's pictures and is ready to send one's own. `told` hears
    /// of the cameras opened with `open`.
    pub fn start(socket_path: &str, remote: &gtk::Picture, local: &gtk::Picture, told: impl Fn(Told) + 'static) -> Result<VideoLink> {
        let socket = UnixStream::connect(socket_path).with_context(|| format!("connecting to {socket_path}"))?;
        let writer = Arc::new(Mutex::new(socket.try_clone()?));
        let (tx, rx) = async_channel::bounded::<ToScreen>(4);

        let decoder = gst::parse::launch(&format!(
            "appsrc name=src is-live=true do-timestamp=true format=time \
               caps=video/x-h264,stream-format=byte-stream,alignment=au \
             ! h264parse ! {} ! videoconvert ! video/x-raw,format=RGBA \
             ! appsink name=sink max-buffers=2 drop=true sync=false",
            h264_decoder()
        ))?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow!("the decoder is not a pipeline"))?;
        log::info!("[video] the peer's pictures are decoded by {}", h264_decoder());
        // Without this a decoder that fails leaves an empty screen and no word.
        if let Some(bus) = decoder.bus() {
            bus.set_sync_handler(|_, message| {
                if let gst::MessageView::Error(e) = message.view() {
                    log::warn!("[video] decoder: {} ({})", e.error(), e.debug().unwrap_or_default());
                }
                gst::BusSyncReply::Drop
            });
        }
        // Quarter turns to give the peer's pictures, as the peer last said.
        let turns = Arc::new(AtomicU8::new(0));
        forward_pictures(&decoder, "sink", Shown::Remote(turns.clone()), tx.clone())?;
        let source = decoder
            .by_name("src")
            .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
            .ok_or_else(|| anyhow!("no decoder source"))?;
        decoder.set_state(gst::State::Playing).context("starting the video decoder")?;

        let running: Arc<Mutex<Option<gst::Pipeline>>> = Arc::default();
        let (jobs, to_do) = mpsc::channel();
        let (told_tx, told_rx) = async_channel::unbounded();
        let eye = Eye {
            jobs: to_do,
            next: None,
            over: false,
            seen: false,
            running: running.clone(),
            writer,
            clock: Arc::new(Clock { begun: Instant::now(), last: AtomicU64::new(0) }),
            screen: tx.clone(),
            told: told_tx,
        };
        std::thread::spawn(move || eye.work());
        glib::spawn_future_local(async move {
            while let Ok(news) = told_rx.recv().await {
                told(news);
            }
        });

        // Socket to decoder. Ends when the daemon closes the socket.
        let mut reader = socket.try_clone()?;
        std::thread::spawn(move || {
            while let Ok(packet) = Packet::read_from(&mut reader) {
                match packet.kind {
                    PacketKind::Key | PacketKind::Delta => {
                        let mut buffer = gst::Buffer::from_slice(packet.payload);
                        if packet.kind == PacketKind::Delta
                            && let Some(b) = buffer.get_mut()
                        {
                            b.set_flags(gst::BufferFlags::DELTA_UNIT);
                        }
                        if source.push_buffer(buffer).is_err() {
                            break;
                        }
                    }
                    PacketKind::KeyRequest => {
                        // The peer lost pictures: have the encoder start afresh.
                        let camera = running.lock().ok().and_then(|running| running.clone());
                        if let Some(enc) = camera.and_then(|camera| camera.by_name("enc")) {
                            let event = gst_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
                            enc.send_event(event);
                        }
                    }
                    PacketKind::Paused => {
                        // Never dropped, as a picture is.
                        let _ = tx.send_blocking(ToScreen::RemotePaused);
                    }
                    PacketKind::Rotation => {
                        if let Some(quarters) = packet.payload.first() {
                            turns.store(quarters & 3, Ordering::Relaxed);
                        }
                    }
                    _ => {}
                }
            }
            let _ = source.end_of_stream();
        });

        let (remote, local) = (remote.downgrade(), local.downgrade());
        glib::spawn_future_local(async move {
            while let Ok(item) = rx.recv().await {
                match item {
                    ToScreen::Picture(p) => {
                        let Some(target) = (if p.local { local.upgrade() } else { remote.upgrade() }) else { break };
                        let bytes = glib::Bytes::from_owned(p.pixels);
                        let texture = gdk::MemoryTexture::new(p.width, p.height, gdk::MemoryFormat::R8g8b8a8, &bytes, p.stride);
                        target.set_paintable(Some(&texture));
                    }
                    ToScreen::RemotePaused => {
                        if let Some(remote) = remote.upgrade() {
                            remote.set_paintable(gdk::Paintable::NONE);
                        }
                    }
                }
            }
        });

        Ok(VideoLink { socket, decoder, jobs, tickets: Cell::new(0) })
    }

    /// Sends the pictures of a camera, instead of those of the one in use.
    /// `before` is gone back to when it cannot be started. Gives the number
    /// that what is told of it has.
    pub fn open(&self, shot: Shot, before: Option<Shot>) -> u64 {
        let ticket = self.tickets.get() + 1;
        self.tickets.set(ticket);
        let _ = self.jobs.send(Job::Open { ticket, shot, before });
        ticket
    }

    /// Lets go of the camera and tells the peer.
    pub fn close_camera(&self) {
        let _ = self.jobs.send(Job::Close);
    }
}

impl Drop for VideoLink {
    fn drop(&mut self) {
        // Unblocks the threads that read and write. The camera is let go as
        // soon as there is nobody left who could ask for it.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        let _ = self.decoder.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture three pixels wide and two high, each pixel numbered, in
    /// rows padded to sixteen bytes as a decoder may hand them over.
    fn numbered() -> Vec<u8> {
        let mut pixels = vec![0xee; 32];
        for (i, at) in [0, 4, 8, 16, 20, 24].into_iter().enumerate() {
            pixels[at..at + 4].copy_from_slice(&[i as u8 + 1; 4]);
        }
        pixels
    }

    /// The number of each pixel, row after row.
    fn numbers(pixels: &[u8]) -> Vec<u8> {
        pixels.chunks_exact(4).map(|p| p[0]).collect()
    }

    #[test]
    fn pictures_are_turned_by_quarter_turns() {
        // 1 2 3
        // 4 5 6
        let picture = numbered();
        let (same, w, h) = rotate(&picture, 3, 2, 16, 0).unwrap();
        assert_eq!((numbers(&same), w, h), (vec![1, 2, 3, 4, 5, 6], 3, 2));
        // Clockwise: the left column becomes the top row.
        let (once, w, h) = rotate(&picture, 3, 2, 16, 1).unwrap();
        assert_eq!((numbers(&once), w, h), (vec![4, 1, 5, 2, 6, 3], 2, 3));
        let (twice, w, h) = rotate(&picture, 3, 2, 16, 2).unwrap();
        assert_eq!((numbers(&twice), w, h), (vec![6, 5, 4, 3, 2, 1], 3, 2));
        let (thrice, w, h) = rotate(&picture, 3, 2, 16, 3).unwrap();
        assert_eq!((numbers(&thrice), w, h), (vec![3, 6, 2, 5, 1, 4], 2, 3));
        // A quarter turn after another is a half turn.
        let (again, w, h) = rotate(&once, 2, 3, 8, 1).unwrap();
        assert_eq!((again, w, h), (twice, 3, 2));
        // More than three is counted round.
        assert_eq!(rotate(&picture, 3, 2, 16, 5).unwrap().0, once);
    }

    #[test]
    fn a_mirror_turns_each_row_round() {
        let mut picture = numbered();
        mirror(&mut picture, 3, 16);
        let rows: Vec<u8> = picture.chunks(16).flat_map(|row| numbers(&row[..12])).collect();
        assert_eq!(rows, [3, 2, 1, 6, 5, 4]);
        // What is behind a row stays there, and twice is as never.
        assert_eq!(picture[12..16], [0xee; 4]);
        mirror(&mut picture, 3, 16);
        assert_eq!(picture, numbered());
        // The last row may come without what fills the others up.
        let mut short = numbered()[..28].to_vec();
        mirror(&mut short, 3, 16);
        assert_eq!(numbers(&short[16..28]), [6, 5, 4]);
        // One that is shorter than it says is left as it is.
        let mut nothing = vec![1; 8];
        mirror(&mut nothing, 3, 16);
        assert_eq!(nothing, [1; 8]);
        mirror(&mut nothing, 3, 4);
        assert_eq!(nothing, [1; 8]);
    }

    #[test]
    fn the_time_of_the_pictures_never_goes_back() {
        let clock = Clock { begun: Instant::now(), last: AtomicU64::new(0) };
        assert!(clock.start() >= 1);
        // A camera whose pictures ran ahead was changed for another one.
        clock.last.store(90_000, Ordering::Relaxed);
        assert_eq!(clock.start(), 90_001);
    }

    #[test]
    fn a_picture_shorter_than_it_says_is_left_alone() {
        assert!(rotate(&[0; 8], 3, 2, 16, 1).is_none());
        assert!(rotate(&[], 0, 0, 0, 1).is_none());
        assert!(rotate(&[0; 32], 3, 2, 8, 1).is_none());
    }
}
