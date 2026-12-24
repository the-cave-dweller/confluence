//! Calls of the demo account. Nobody is at the other end: each goes the way it
//! was asked to go, and the other side's camera is one's own.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use confluence_core::backend::HostRef;
use confluence_core::model::*;
use confluence_core::paths;
use confluence_core::video::{HEADER_LEN, Packet, PacketKind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};

use crate::demo::ms;
use crate::hub::{lock, now_ms};

/// Pictures on their way back to who sent them. What does not fit is old.
const PICTURES: usize = 32;

/// How a call goes when nobody does anything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plot {
    /// The other side answers after a moment.
    Answered,
    /// The same, and later its sound stops arriving for some seconds.
    Falters,
    /// It is never established.
    Stuck,
    /// It ends before it is established, for this reason.
    Ends(&'static str),
    /// The other side calls, for as long as somebody waits.
    Rings,
    /// It was answered here.
    Taken,
}

/// The call that a text asks for, and whether with video, if it is one of the
/// commands of the demo.
pub fn asked_for(body: &str) -> Option<(bool, Plot)> {
    let mut words = body.split_whitespace();
    let video = match words.next()? {
        "/call" => false,
        "/videocall" => true,
        _ => return None,
    };
    let plot = match words.next() {
        None => Plot::Rings,
        Some("busy") => Plot::Ends("busy"),
        Some("declined") => Plot::Ends("declined"),
        Some("missed") => Plot::Ends("missed"),
        Some("lost") => Plot::Ends("connection_lost"),
        Some("failed") => Plot::Ends("failed"),
        Some("elsewhere") => Plot::Ends("elsewhere"),
        Some("noaudio") => Plot::Ends("no_audio"),
        Some("reconnecting") => Plot::Falters,
        Some("connecting") => Plot::Stuck,
        Some(_) => return None,
    };
    words.next().is_none().then_some((video, plot))
}

pub struct Calls {
    host: HostRef,
    running: Mutex<HashMap<String, Running>>,
}

struct Running {
    info: CallInfo,
    mirror: Option<Mirror>,
    /// What happens to it by itself.
    plot: JoinHandle<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.plot.abort();
    }
}

impl Calls {
    pub fn new(host: HostRef) -> Arc<Self> {
        Arc::new(Calls { host, running: Mutex::default() })
    }

    /// Begins a call. `info` says between whom, and which: the rest follows
    /// from `plot`.
    pub fn begin(self: &Arc<Self>, info: CallInfo, plot: Plot) {
        let outgoing = plot != Plot::Rings;
        let state = match plot {
            Plot::Rings => CallState::Ringing,
            Plot::Stuck => CallState::Connecting,
            _ => CallState::Dialing,
        };
        // The camera of one who is called stays off until it is answered.
        let mirror = if outgoing && info.video { Mirror::open(&info.id) } else { None };
        let video_socket = mirror.as_ref().map(Mirror::path);
        let info = CallInfo { outgoing, state, started_ts: now_ms(), camera_on: info.video, video_socket, ..info };
        let mut running = lock(&self.running);
        self.host.call(info.clone());
        let plot = self.go(&info.id, plot);
        running.insert(info.id.clone(), Running { info, mirror, plot });
    }

    /// The other side calls a moment later.
    pub fn ring_back(self: &Arc<Self>, info: CallInfo) {
        let calls = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ms(2000)).await;
            calls.begin(info, Plot::Rings);
        });
    }

    fn go(self: &Arc<Self>, call: &str, plot: Plot) -> JoinHandle<()> {
        let (calls, call) = (self.clone(), call.to_string());
        tokio::spawn(async move {
            match plot {
                Plot::Answered => {
                    tokio::time::sleep(ms(2000)).await;
                    calls.established(&call);
                }
                Plot::Falters => {
                    tokio::time::sleep(ms(2000)).await;
                    calls.established(&call);
                    tokio::time::sleep(ms(3000)).await;
                    calls.change(&call, |c| c.info.reconnecting = true);
                    tokio::time::sleep(ms(5000)).await;
                    calls.change(&call, |c| c.info.reconnecting = false);
                }
                Plot::Taken => {
                    tokio::time::sleep(ms(500)).await;
                    calls.established(&call);
                }
                Plot::Stuck => {
                    tokio::time::sleep(ms(20_000)).await;
                    calls.end(&call, "connection_lost");
                }
                Plot::Ends(reason) => {
                    tokio::time::sleep(ms(2000)).await;
                    calls.end(&call, reason);
                }
                Plot::Rings => {
                    tokio::time::sleep(ms(45_000)).await;
                    calls.end(&call, "missed");
                }
            }
        })
    }

    /// Changes a call that is there, and tells of it.
    fn change(&self, call: &str, change: impl FnOnce(&mut Running)) {
        let mut running = lock(&self.running);
        let Some(one) = running.get_mut(call) else { return };
        let before = one.info.clone();
        change(one);
        if one.info != before {
            self.host.call(one.info.clone());
        }
    }

    fn established(&self, call: &str) {
        self.change(call, |c| {
            (c.info.state, c.info.started_ts) = (CallState::Active, now_ms());
            if let Some(mirror) = &c.mirror {
                mirror.live.send_replace(true);
            }
        });
    }

    /// Answers a call of the other side.
    pub fn accept(self: &Arc<Self>, call: &str) {
        self.change(call, |c| {
            if c.info.state != CallState::Ringing {
                return;
            }
            c.mirror = if c.info.video { Mirror::open(call) } else { None };
            c.info.video_socket = c.mirror.as_ref().map(Mirror::path);
            c.info.state = CallState::Connecting;
            c.plot.abort();
            c.plot = self.go(call, Plot::Taken);
        });
    }

    pub fn mute(&self, call: &str, muted: bool) {
        self.change(call, |c| c.info.muted = muted);
    }

    pub fn camera(&self, call: &str, enabled: bool) {
        self.change(call, |c| c.info.camera_on = enabled && c.info.video);
    }

    /// Ends a call, for one of the reasons of `CallInfo::ended`. One that has
    /// ended by itself meanwhile is no error.
    pub fn end(&self, call: &str, reason: &str) {
        let Some(one) = lock(&self.running).remove(call) else { return };
        let state = CallState::Ended { reason: reason.into() };
        let info = CallInfo { state, ended: Some(reason.into()), reconnecting: false, video_socket: None, ..one.info.clone() };
        self.host.call(info);
    }

    /// Ends all there are.
    pub fn end_all(&self, reason: &str) {
        let calls: Vec<String> = lock(&self.running).keys().cloned().collect();
        for call in calls {
            self.end(&call, reason);
        }
    }
}

/// The video socket of a call, which gives back what it gets. Nobody has to be
/// connected to it.
struct Mirror {
    path: PathBuf,
    /// The other side is there: before that, nothing comes back.
    live: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Mirror {
    /// Without a socket the call goes on, without pictures.
    fn open(call: &str) -> Option<Self> {
        let path = paths::runtime_dir().join(format!("call-{call}.sock"));
        let listener = (|| -> io::Result<UnixListener> {
            std::fs::create_dir_all(paths::runtime_dir())?;
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            Ok(listener)
        })();
        let listener = listener.inspect_err(|e| log::error!("[demo] {}: {e}", path.display())).ok()?;
        let (live, seen) = watch::channel(false);
        Some(Mirror { path, live, task: tokio::spawn(serve(listener, seen)) })
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn serve(listener: UnixListener, live: watch::Receiver<bool>) {
    // The newest client wins; a restarted interface replaces its old self.
    let mut client = JoinSet::new();
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => return log::error!("[demo] video socket: {e}"),
        };
        client.abort_all();
        let live = live.clone();
        client.spawn(async move {
            if let Err(e) = reflect(stream, live).await {
                log::debug!("[demo] video client left: {e}");
            }
        });
    }
}

/// Gives a client its own pictures back. It is asked for one that can be seen
/// without the ones before when it connects, when the other side is there, and
/// when some were lost because it did not read them.
async fn reflect(stream: UnixStream, mut live: watch::Receiver<bool>) -> io::Result<()> {
    let ask = || Packet { kind: PacketKind::KeyRequest, pts_ms: 0, payload: Vec::new() };
    let (mut from, mut to) = stream.into_split();
    let (queue, mut queued) = mpsc::channel(PICTURES);
    let _ = queue.try_send(ask());
    let (seen, asking) = (live.clone(), queue.clone());

    let write = async {
        while let Some(packet) = queued.recv().await {
            to.write_all(&packet.header()).await?;
            to.write_all(&packet.payload).await?;
        }
        Ok(())
    };
    let begin = async {
        if !*live.borrow_and_update() && live.changed().await.is_ok() {
            let _ = asking.send(ask()).await;
        }
        std::future::pending().await
    };
    let read = async {
        // A key picture came, and all of those after it.
        let mut clear = false;
        let mut lost = false;
        loop {
            let packet = read_packet(&mut from).await?;
            let picture = matches!(packet.kind, PacketKind::Key | PacketKind::Delta);
            if picture && !*seen.borrow() {
                continue;
            }
            match packet.kind {
                PacketKind::Bitrate | PacketKind::Unknown => continue,
                PacketKind::Key => clear = true,
                PacketKind::Delta if !clear => {
                    if lost && queue.try_send(ask()).is_ok() {
                        lost = false;
                    }
                    continue;
                }
                _ => {}
            }
            if queue.try_send(packet).is_err() && picture {
                (clear, lost) = (false, true);
            }
        }
    };
    tokio::select! {
        end = write => end,
        end = read => end,
        end = begin => end,
    }
}

async fn read_packet(from: &mut (impl AsyncReadExt + Unpin)) -> io::Result<Packet> {
    let mut header = [0; HEADER_LEN];
    from.read_exact(&mut header).await?;
    let (kind, pts_ms, length) = Packet::parse_header(&header)?;
    let mut payload = vec![0; length];
    from.read_exact(&mut payload).await?;
    Ok(Packet { kind, pts_ms, payload })
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use confluence_core::ipc::Event;
    use tokio::sync::broadcast;

    use super::*;
    use crate::hub::tests::hub;
    use crate::stickers::tests::{ENV, Folder};

    fn between(id: &str, video: bool) -> CallInfo {
        let (account, chat, peer_name) = ("demo-1".into(), "ana".into(), "Ana".into());
        CallInfo { id: id.into(), account, chat, peer_name, video, ..Default::default() }
    }

    fn calls(name: &str) -> (Arc<Calls>, broadcast::Receiver<Event>, Folder) {
        let (hub, dir) = hub(name);
        (Calls::new(hub.clone()), hub.subscribe(), dir)
    }

    /// The next thing that is told of a call.
    async fn next(events: &mut broadcast::Receiver<Event>) -> CallInfo {
        let look = async {
            loop {
                if let Event::Call { call } = events.recv().await.unwrap() {
                    return call;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), look).await.expect("news of the call")
    }

    async fn receive(client: &mut UnixStream) -> Packet {
        tokio::time::timeout(Duration::from_secs(10), read_packet(client)).await.expect("a packet").unwrap()
    }

    async fn show(client: &mut UnixStream, packet: &Packet) {
        client.write_all(&packet.header()).await.unwrap();
        client.write_all(&packet.payload).await.unwrap();
    }

    #[test]
    fn commands_of_calls_are_told_from_texts() {
        assert_eq!(asked_for("/call"), Some((false, Plot::Rings)));
        assert_eq!(asked_for(" /videocall\n"), Some((true, Plot::Rings)));
        assert_eq!(asked_for("/call lost"), Some((false, Plot::Ends("connection_lost"))));
        assert_eq!(asked_for("/videocall connecting"), Some((true, Plot::Stuck)));
        for text in ["", "call", "/calls", "/call me", "/call busy now", "please /call"] {
            assert_eq!(asked_for(text), None, "{text}");
        }
    }

    #[tokio::test]
    async fn each_command_ends_as_it_says() {
        let _guard = lock(&ENV);
        let (calls, mut events, _dir) = calls("calls-ends");
        let words = ["busy", "declined", "missed", "lost", "failed", "elsewhere", "noaudio"];
        let reasons = ["busy", "declined", "missed", "connection_lost", "failed", "elsewhere", "no_audio"];
        for (word, reason) in words.into_iter().zip(reasons) {
            let (video, plot) = asked_for(&format!("/call {word}")).unwrap();
            calls.begin(between(word, video), plot);
            let call = next(&mut events).await;
            assert_eq!((call.outgoing, call.state, call.ended), (true, CallState::Dialing, None));
            let call = next(&mut events).await;
            assert_eq!((call.state, call.ended.as_deref()), (CallState::Ended { reason: reason.into() }, Some(reason)));
            // It is still known who it was with.
            assert_eq!((call.chat.as_str(), call.peer_name.as_str()), ("ana", "Ana"));
        }
        assert!(lock(&calls.running).is_empty());

        calls.begin(between("stuck", false), Plot::Stuck);
        assert_eq!(next(&mut events).await.state, CallState::Connecting);
        assert_eq!(next(&mut events).await.ended.as_deref(), Some("connection_lost"));
        // Unless it is hung up before.
        calls.begin(between("stuck", false), Plot::Stuck);
        next(&mut events).await;
        calls.end("stuck", "hangup");
        calls.end("stuck", "hangup");
        assert_eq!(next(&mut events).await.ended.as_deref(), Some("hangup"));
        tokio::time::sleep(ms(21_000)).await;
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_call_may_lose_its_sound_for_a_while() {
        let _guard = lock(&ENV);
        let (calls, mut events, _dir) = calls("calls-falters");
        calls.begin(between("a", false), Plot::Falters);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let call = next(&mut events).await;
            seen.push((call.state, call.reconnecting));
        }
        use CallState::*;
        assert_eq!(seen, [(Dialing, false), (Active, false), (Active, true), (Active, false)]);
        calls.mute("a", true);
        assert!(next(&mut events).await.muted);
        // There is no camera in it.
        calls.camera("a", true);
        calls.end_all("hangup");
        assert_eq!(next(&mut events).await.ended.as_deref(), Some("hangup"));
    }

    #[tokio::test]
    async fn the_other_side_calls_back() {
        let _guard = lock(&ENV);
        let (calls, mut events, _dir) = calls("calls-back");
        calls.ring_back(between("a", true));
        let call = next(&mut events).await;
        assert_eq!((call.outgoing, call.state, call.video_socket), (false, CallState::Ringing, None));
        calls.accept("a");
        // A second tap changes nothing.
        calls.accept("a");
        let call = next(&mut events).await;
        assert_eq!(call.state, CallState::Connecting);
        let socket = call.video_socket.unwrap();
        assert!(Path::new(&socket).exists());
        assert_eq!(next(&mut events).await.state, CallState::Active);
        calls.end("a", "hangup");
        assert_eq!(next(&mut events).await.video_socket, None);
        assert!(!Path::new(&socket).exists());

        // Nobody answers.
        calls.ring_back(between("b", false));
        assert_eq!(next(&mut events).await.state, CallState::Ringing);
        assert_eq!(next(&mut events).await.ended.as_deref(), Some("missed"));
    }

    #[tokio::test]
    async fn pictures_come_back() {
        let _guard = lock(&ENV);
        let (calls, mut events, _dir) = calls("calls-video");
        calls.begin(between("a", true), Plot::Answered);
        let socket = next(&mut events).await.video_socket.unwrap();
        let picture = |kind, pts_ms| Packet { kind, pts_ms, payload: vec![pts_ms as u8; 5000] };
        let mut client = UnixStream::connect(&socket).await.unwrap();
        assert_eq!(receive(&mut client).await.kind, PacketKind::KeyRequest);
        // Nobody is there to send any, but how the camera is held is not lost.
        show(&mut client, &picture(PacketKind::Key, 1)).await;
        let held = Packet { kind: PacketKind::Rotation, pts_ms: 0, payload: vec![1] };
        show(&mut client, &held).await;
        assert_eq!(receive(&mut client).await, held);
        assert_eq!(next(&mut events).await.state, CallState::Active);
        assert_eq!(receive(&mut client).await.kind, PacketKind::KeyRequest);
        // None comes back that cannot be seen by itself, until one can.
        show(&mut client, &picture(PacketKind::Delta, 2)).await;
        for (kind, n) in [(PacketKind::Key, 3), (PacketKind::Delta, 4), (PacketKind::Paused, 5), (PacketKind::Key, 6)] {
            show(&mut client, &picture(kind, n)).await;
            assert_eq!(receive(&mut client).await, picture(kind, n));
        }

        // Another client takes the place of the first.
        let mut other = UnixStream::connect(&socket).await.unwrap();
        assert_eq!(receive(&mut other).await.kind, PacketKind::KeyRequest);
        show(&mut other, &picture(PacketKind::Key, 7)).await;
        assert_eq!(receive(&mut other).await, picture(PacketKind::Key, 7));
        assert!(read_packet(&mut client).await.is_err());

        // One that does not read does not get stuck while it sends, and is
        // asked for a key picture when it reads again.
        for n in 10..200 {
            let large = Packet { payload: vec![0; 50_000], ..picture(PacketKind::Delta, n) };
            tokio::time::timeout(Duration::from_secs(10), show(&mut other, &large)).await.unwrap();
        }
        let sending = async {
            loop {
                show(&mut other, &picture(PacketKind::Delta, 200)).await;
                if receive(&mut other).await.kind == PacketKind::KeyRequest {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), sending).await.unwrap();
        calls.end_all("hangup");
        assert!(!Path::new(&socket).exists());
    }
}
