//! Video of a call. The daemon relays H.264 over a Unix socket (framing in
//! `confluence_core::video`); this side decodes the peer's pictures onto the
//! call screen and encodes the camera's.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use gst::prelude::*;
use gtk::{gdk, glib};
use confluence_core::video::{Packet, PacketKind};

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

pub struct VideoLink {
    socket: UnixStream,
    writer: Arc<Mutex<UnixStream>>,
    decoder: gst::Pipeline,
    camera: Option<gst::Pipeline>,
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

/// Sends decoded frames of a pipeline's `name` appsink to the main thread,
/// turned by the quarter turns `turns` holds at the time.
fn forward_pictures(
    pipeline: &gst::Pipeline,
    name: &str,
    local: bool,
    turns: Arc<AtomicU8>,
    tx: async_channel::Sender<ToScreen>,
) -> Result<()> {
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
                let picture = match turned {
                    Some((pixels, width, height)) => {
                        Picture { local, width: width as i32, height: height as i32, stride: width * 4, pixels }
                    }
                    None => Picture { local, width: width as i32, height: height as i32, stride, pixels: map.as_slice().to_vec() },
                };
                // A busy main loop drops pictures instead of queueing them.
                let _ = tx.try_send(ToScreen::Picture(picture));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    Ok(())
}

impl VideoLink {
    pub fn start(socket_path: &str, remote: &gtk::Picture, local: &gtk::Picture, camera_on: bool) -> Result<VideoLink> {
        let socket = UnixStream::connect(socket_path).with_context(|| format!("connecting to {socket_path}"))?;
        let writer = Arc::new(Mutex::new(socket.try_clone()?));
        let (tx, rx) = async_channel::bounded::<ToScreen>(4);

        let decoder = gst::parse::launch(
            "appsrc name=src is-live=true do-timestamp=true format=time \
               caps=video/x-h264,stream-format=byte-stream,alignment=au \
             ! h264parse ! decodebin ! videoconvert ! video/x-raw,format=RGBA \
             ! appsink name=sink max-buffers=2 drop=true sync=false",
        )?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow!("the decoder is not a pipeline"))?;
        // Quarter turns to give the peer's pictures, as the peer last said.
        let turns = Arc::new(AtomicU8::new(0));
        forward_pictures(&decoder, "sink", false, turns.clone(), tx.clone())?;
        let source = decoder
            .by_name("src")
            .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
            .ok_or_else(|| anyhow!("no decoder source"))?;
        decoder.set_state(gst::State::Playing).context("starting the video decoder")?;

        let camera = match Self::camera(writer.clone(), tx.clone()) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                log::warn!("[video] no camera pipeline: {e:#}");
                None
            }
        };

        // Socket to decoder. Ends when the daemon closes the socket.
        let mut reader = socket.try_clone()?;
        let (key_request_target, paused_tx) = (camera.clone(), tx);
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
                        if let Some(enc) = key_request_target.as_ref().and_then(|p| p.by_name("enc")) {
                            let event = gst_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
                            enc.send_event(event);
                        }
                    }
                    PacketKind::Paused => {
                        let _ = paused_tx.try_send(ToScreen::RemotePaused);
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

        let link = VideoLink { socket, writer, decoder, camera };
        link.set_camera(camera_on);
        Ok(link)
    }

    /// Builds the camera pipeline: one branch to the preview, one encoded to
    /// the socket.
    fn camera(writer: Arc<Mutex<UnixStream>>, tx: async_channel::Sender<ToScreen>) -> Result<gst::Pipeline> {
        let encoder = encoder().ok_or_else(|| anyhow!("GStreamer has no H.264 encoder installed"))?;
        // Phones differ in how their camera shows up; let it be overridden.
        let source = std::env::var("CONFLUENCE_CAMERA").unwrap_or_else(|_| "autovideosrc".into());
        let description = format!(
            "{source} ! videoconvert ! videoscale ! videorate \
             ! video/x-raw,width=640,height=480,framerate=15/1 ! tee name=t \
             t. ! queue leaky=downstream max-size-buffers=2 ! videoconvert ! video/x-raw,format=RGBA \
                ! appsink name=preview max-buffers=1 drop=true sync=false \
             t. ! queue leaky=downstream max-size-buffers=4 ! videoconvert ! video/x-raw,format=I420 ! {encoder} \
                ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au \
                ! appsink name=enc max-buffers=30 sync=false"
        );
        let pipeline = gst::parse::launch(&description)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow!("the camera is not a pipeline"))?;
        // The camera's own picture is shown as it comes.
        forward_pictures(&pipeline, "preview", true, Arc::new(AtomicU8::new(0)), tx)?;
        let encoded = pipeline
            .by_name("enc")
            .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
            .ok_or_else(|| anyhow!("no encoder sink"))?;
        encoded.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                    let packet = Packet {
                        kind: if buffer.flags().contains(gst::BufferFlags::DELTA_UNIT) { PacketKind::Delta } else { PacketKind::Key },
                        pts_ms: buffer.pts().map(|t| t.mseconds()).unwrap_or(0),
                        payload: map.as_slice().to_vec(),
                    };
                    let mut socket = writer.lock().map_err(|_| gst::FlowError::Error)?;
                    packet.write_to(&mut *socket).map_err(|_| gst::FlowError::Eos)?;
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        Ok(pipeline)
    }

    /// Turns the camera on or off. Off releases the device and tells the peer.
    pub fn set_camera(&self, on: bool) {
        let Some(camera) = &self.camera else { return };
        let target = if on { gst::State::Playing } else { gst::State::Null };
        if camera.current_state() == target {
            return;
        }
        if let Err(e) = camera.set_state(target) {
            log::warn!("[video] camera: {e}");
        }
        if !on && let Ok(mut socket) = self.writer.lock() {
            let _ = Packet { kind: PacketKind::Paused, pts_ms: 0, payload: Vec::new() }.write_to(&mut *socket);
            let _ = socket.flush();
        }
    }
}

impl Drop for VideoLink {
    fn drop(&mut self) {
        if let Some(camera) = &self.camera {
            let _ = camera.set_state(gst::State::Null);
        }
        let _ = self.decoder.set_state(gst::State::Null);
        // Unblocks the reading thread.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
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
    fn a_picture_shorter_than_it_says_is_left_alone() {
        assert!(rotate(&[0; 8], 3, 2, 16, 1).is_none());
        assert!(rotate(&[], 0, 0, 0, 1).is_none());
        assert!(rotate(&[0; 32], 3, 2, 8, 1).is_none());
    }
}
