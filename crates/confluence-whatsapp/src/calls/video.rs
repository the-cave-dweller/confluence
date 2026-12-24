//! Relays a call's H.264 between the network and the UI's socket.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use confluence_core::paths;
use confluence_core::video::{HEADER_LEN, Packet, PacketKind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whatsapp_rust::voip::{TimedVideoFrame, VideoFrame, VideoSource};

use crate::shared::safe_name;

/// Video clock of RTP, per millisecond.
const TICKS_PER_MS: u64 = 90;

/// What the UI's side of the socket asks of the call.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// The UI needs a picture it can start decoding from.
    PeerKeyframe,
    /// Quarter turns clockwise to apply to our camera's picture.
    Rotation(u8),
}

/// The camera as the library wants it.
pub struct Camera {
    timed: async_channel::Receiver<TimedVideoFrame>,
    /// Never used: with timed frames the library ignores it.
    plain: async_channel::Receiver<Vec<u8>>,
}

impl VideoSource for Camera {
    fn frames(&self) -> async_channel::Receiver<Vec<u8>> {
        self.plain.clone()
    }

    fn timed_frames(&self) -> Option<async_channel::Receiver<TimedVideoFrame>> {
        Some(self.timed.clone())
    }
}

pub struct VideoLink {
    path: PathBuf,
    camera: async_channel::Receiver<TimedVideoFrame>,
    peer: async_channel::Sender<VideoFrame>,
    /// Packets for the UI that do not come from the peer's camera.
    control: mpsc::UnboundedSender<Packet>,
    task: JoinHandle<()>,
}

impl VideoLink {
    /// Starts listening for the UI on a socket of its own.
    pub fn open(call: &str, requests: mpsc::UnboundedSender<Request>) -> Result<Self> {
        Self::open_in(&paths::runtime_dir(), call, requests)
    }

    fn open_in(dir: &Path, call: &str, requests: mpsc::UnboundedSender<Request>) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        // Socket paths are limited to some hundred bytes.
        let name = safe_name(call);
        let path = dir.join(format!("call-{}.sock", &name[name.len().saturating_sub(24)..]));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).with_context(|| path.display().to_string())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        // Small on purpose: old pictures are of no use to a live call.
        let (to_network, camera) = async_channel::bounded(8);
        let (peer, from_network) = async_channel::bounded(64);
        let (control, controls) = mpsc::unbounded_channel();
        let task = tokio::spawn(serve(listener, to_network, from_network, controls, requests));
        Ok(VideoLink { path, camera, peer, control, task })
    }

    pub fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    pub fn camera(&self) -> Camera {
        Camera { timed: self.camera.clone(), plain: async_channel::bounded(1).1 }
    }

    pub fn screen(&self) -> async_channel::Sender<VideoFrame> {
        self.peer.clone()
    }

    /// Asks the UI's encoder for a key picture.
    pub fn need_keyframe(&self) {
        self.send(PacketKind::KeyRequest);
    }

    /// Tells the UI that the peer's camera is off.
    pub fn peer_paused(&self) {
        self.send(PacketKind::Paused);
    }

    fn send(&self, kind: PacketKind) {
        let _ = self.control.send(Packet { kind, pts_ms: 0, payload: Vec::new() });
    }
}

impl Drop for VideoLink {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn serve(
    listener: UnixListener,
    camera: async_channel::Sender<TimedVideoFrame>,
    peer: async_channel::Receiver<VideoFrame>,
    mut controls: mpsc::UnboundedReceiver<Packet>,
    requests: mpsc::UnboundedSender<Request>,
) {
    let mut client: Option<OwnedWriteHalf> = None;
    let mut reader: Option<AbortOnDrop> = None;
    let mut relay = Relay::default();
    loop {
        let packets = tokio::select! {
            accepted = listener.accept() => {
                let stream: UnixStream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        log::error!("[whatsapp] video socket: {e}");
                        return;
                    }
                };
                // The newest client wins; a restarted UI replaces its old self.
                let (read, write) = stream.into_split();
                client = Some(write);
                reader = Some(AbortOnDrop(tokio::spawn(read_camera(read, camera.clone(), requests.clone()))));
                relay = Relay::default();
                let _ = requests.send(Request::PeerKeyframe);
                continue;
            }
            frame = peer.recv() => match frame {
                Ok(frame) => relay.picture(frame),
                Err(_) => return,
            },
            control = controls.recv() => match control {
                Some(packet) => vec![packet],
                None => return,
            },
        };
        let Some(writer) = &mut client else { continue };
        for packet in packets {
            if let Err(e) = write_packet(writer, &packet).await {
                log::debug!("[whatsapp] video client left: {e}");
                client = None;
                reader = None;
                break;
            }
        }
        // Read only through its Drop.
        let _ = &reader;
    }
}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn write_packet(writer: &mut OwnedWriteHalf, packet: &Packet) -> std::io::Result<()> {
    writer.write_all(&packet.header()).await?;
    writer.write_all(&packet.payload).await
}

async fn read_camera(
    mut from: OwnedReadHalf,
    camera: async_channel::Sender<TimedVideoFrame>,
    requests: mpsc::UnboundedSender<Request>,
) {
    let mut broken = false;
    loop {
        let packet = match read_packet(&mut from).await {
            Ok(p) => p,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::UnexpectedEof {
                    log::warn!("[whatsapp] video client: {e}");
                }
                return;
            }
        };
        match packet.kind {
            PacketKind::Key | PacketKind::Delta => {
                // After dropping one picture the ones built on it are useless.
                if broken && packet.kind == PacketKind::Delta {
                    continue;
                }
                let frame = TimedVideoFrame::builder()
                    .data(packet.payload)
                    .timestamp(ticks(packet.pts_ms))
                    .build();
                broken = camera.try_send(frame).is_err();
            }
            PacketKind::KeyRequest => {
                let _ = requests.send(Request::PeerKeyframe);
            }
            PacketKind::Rotation => {
                let _ = requests.send(Request::Rotation(packet.payload.first().copied().unwrap_or(0) & 3));
            }
            // The camera is switched with `CallAction::Camera`.
            PacketKind::Paused => {}
            _ => {}
        }
    }
}

async fn read_packet(from: &mut OwnedReadHalf) -> std::io::Result<Packet> {
    let mut header = [0u8; HEADER_LEN];
    from.read_exact(&mut header).await?;
    let (kind, pts_ms, len) = Packet::parse_header(&header)?;
    let mut payload = vec![0; len];
    from.read_exact(&mut payload).await?;
    Ok(Packet { kind, pts_ms, payload })
}

/// The 32-bit RTP clock; it is meant to wrap.
fn ticks(pts_ms: u64) -> u32 {
    pts_ms.wrapping_mul(TICKS_PER_MS) as u32
}

/// WhatsApp states how the device is turned; the UI wants how to turn the
/// picture back. Its own inverse.
pub fn turns(orientation: u8) -> u8 {
    (4 - (orientation & 3)) & 3
}

/// Converts the peer's pictures for one client.
#[derive(Default)]
struct Relay {
    started: bool,
    orientation: u8,
    /// Last RTP time and the unwrapped time it stands for.
    clock: Option<(u32, u64)>,
}

impl Relay {
    fn picture(&mut self, frame: VideoFrame) -> Vec<Packet> {
        // Nothing before the first key picture can be decoded.
        if !self.started && !frame.keyframe {
            return Vec::new();
        }
        self.started = true;
        let elapsed = match self.clock {
            None => 0,
            Some((last, total)) => {
                let step = frame.timestamp.wrapping_sub(last) as i32;
                total.saturating_add_signed(i64::from(step))
            }
        };
        self.clock = Some((frame.timestamp, elapsed));
        let pts_ms = elapsed / TICKS_PER_MS;
        let mut packets = Vec::with_capacity(2);
        let orientation = frame.orientation & 3;
        if orientation != self.orientation {
            self.orientation = orientation;
            packets.push(Packet { kind: PacketKind::Rotation, pts_ms, payload: vec![turns(orientation)] });
        }
        let kind = if frame.keyframe { PacketKind::Key } else { PacketKind::Delta };
        packets.push(Packet { kind, pts_ms, payload: frame.data });
        packets
    }
}

/// Keeps the link alive for as long as anything uses it.
pub type SharedLink = Arc<VideoLink>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn frame(timestamp: u32, keyframe: bool, orientation: u8) -> VideoFrame {
        VideoFrame::builder()
            .data(vec![0, 0, 0, 1, if keyframe { 0x65 } else { 0x41 }])
            .keyframe(keyframe)
            .orientation(orientation)
            .timestamp(timestamp)
            .generation(0)
            .build()
    }

    #[test]
    fn waits_for_a_key_picture_and_counts_time_across_the_wrap() {
        let mut r = Relay::default();
        assert!(r.picture(frame(0, false, 0)).is_empty());
        assert_eq!(r.picture(frame(u32::MAX - 89, true, 0))[0].pts_ms, 0);
        let next = r.picture(frame(8910, false, 0));
        assert_eq!((next[0].kind, next[0].pts_ms), (PacketKind::Delta, 100));
    }

    #[test]
    fn announces_rotation_once() {
        let mut r = Relay::default();
        let first = r.picture(frame(0, true, 1));
        assert_eq!((first[0].kind, first[0].payload.as_slice()), (PacketKind::Rotation, &[3u8][..]));
        assert_eq!(r.picture(frame(90, false, 1)).len(), 1);
        assert_eq!(r.picture(frame(180, false, 0))[0].payload, [0]);
        assert_eq!([0, 1, 2, 3].map(turns), [0, 3, 2, 1]);
    }

    #[tokio::test]
    async fn relays_both_ways() {
        let dir = std::env::temp_dir().join(format!("confluence-video-test-{}", std::process::id()));
        let (tx, mut requests) = mpsc::unbounded_channel();
        let link = VideoLink::open_in(&dir, "CALL/../ID", tx).unwrap();
        let stream = UnixStream::connect(link.path()).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        assert_eq!(requests.recv().await, Some(Request::PeerKeyframe));

        link.screen().send(frame(900, true, 0)).await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), read_packet(&mut read)).await.unwrap().unwrap();
        assert_eq!((got.kind, got.payload[4]), (PacketKind::Key, 0x65));
        link.need_keyframe();
        assert_eq!(read_packet(&mut read).await.unwrap().kind, PacketKind::KeyRequest);

        let packet = |kind, pts_ms, payload| Packet { kind, pts_ms, payload };
        write_packet(&mut write, &packet(PacketKind::Rotation, 0, vec![1])).await.unwrap();
        assert_eq!(requests.recv().await, Some(Request::Rotation(1)));
        write_packet(&mut write, &packet(PacketKind::Key, 40, vec![7])).await.unwrap();
        let sent = link.camera().timed_frames().unwrap().recv().await.unwrap();
        assert_eq!((sent.data.as_slice(), sent.timestamp), (&[7u8][..], 3600));

        let path = link.path();
        drop(link);
        assert!(!Path::new(&path).exists());
        let _ = std::fs::remove_dir(&dir);
    }
}
