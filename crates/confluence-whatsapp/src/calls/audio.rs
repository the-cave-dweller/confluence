//! Microphone and speaker of a call.
//!
//! A `gst-launch-1.0` child talks to PulseAudio and exchanges raw samples with
//! us over its standard streams, which keeps audio libraries and their threads
//! out of the daemon. Capture and playback share one pipeline because the echo
//! canceller needs to hear what the speaker plays.

use std::os::fd::AsRawFd;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

/// Samples in one 60 ms frame at 16 kHz, the only size the library takes.
pub const FRAME: usize = 960;
const FRAME_BYTES: usize = FRAME * 2;
const FRAME_TIME: Duration = Duration::from_millis(60);
/// Playback waiting beyond this many frames is dropped to keep up.
const MAX_BACKLOG: usize = 4;
const MAX_RESTARTS: u32 = 3;
const LAUNCH: &str = "gst-launch-1.0";

/// The library's ends of the audio channels.
pub struct Ports {
    pub microphone: async_channel::Receiver<Vec<i16>>,
    pub speaker: async_channel::Sender<Vec<i16>>,
}

pub struct Audio {
    to_peer: async_channel::Sender<Vec<i16>>,
    from_peer: async_channel::Receiver<Vec<i16>>,
    muted: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
}

impl Audio {
    /// Prepares the channels without opening any device.
    pub fn new() -> (Self, Ports) {
        let (to_peer, microphone) = async_channel::bounded(8);
        let (speaker, from_peer) = async_channel::bounded(32);
        (Audio { to_peer, from_peer, muted: Arc::default(), task: None }, Ports { microphone, speaker })
    }

    /// Opens the devices; does nothing if they are open.
    pub fn start(&mut self) {
        if self.task.is_none() {
            let (to_peer, from_peer, muted) = (self.to_peer.clone(), self.from_peer.clone(), self.muted.clone());
            self.task = Some(tokio::spawn(run(to_peer, from_peer, muted)));
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // The child is killed together with the task that owns it.
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

async fn run(
    to_peer: async_channel::Sender<Vec<i16>>,
    from_peer: async_channel::Receiver<Vec<i16>>,
    muted: Arc<AtomicBool>,
) {
    let mut echo = has_echo_canceller().await;
    if !echo {
        log::warn!("[whatsapp] webrtcdsp is missing, leaving echo cancellation to PulseAudio");
    }
    for attempt in 0..=MAX_RESTARTS {
        let started = Instant::now();
        match session(echo, &to_peer, &from_peer, &muted).await {
            Ok(()) => return,
            Err(e) => log::error!("[whatsapp] call audio stopped: {e:#}"),
        }
        // A pipeline that dies at once may be choking on the canceller.
        if attempt == 0 && started.elapsed() < Duration::from_secs(3) {
            echo = false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    log::error!("[whatsapp] giving up on call audio");
}

async fn has_echo_canceller() -> bool {
    let check = |element: &'static str| async move {
        Command::new("gst-inspect-1.0")
            .args(["--exists", element])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .is_ok_and(|s| s.success())
    };
    check("webrtcdsp").await && check("webrtcechoprobe").await
}

/// Device elements. The role lets PulseAudio pick the call route and silence
/// music; the filter hint loads its own canceller when ours is missing.
fn devices(echo: bool) -> (String, String) {
    let hint = if echo { "" } else { ",filter.want=echo-cancel" };
    let properties = format!("stream-properties=props,media.role=phone{hint}");
    (
        format!("pulsesrc client-name=Confluence {properties} buffer-time=120000 latency-time=20000"),
        format!("pulsesink client-name=Confluence {properties} buffer-time=120000 latency-time=20000"),
    )
}

/// Arguments for `gst-launch-1.0`: microphone to standard output, standard
/// input to speaker, both 16 kHz mono.
fn pipeline(source: &str, sink: &str, echo: bool) -> Vec<String> {
    const RAW: &str = "audio/x-raw,format=S16LE,rate=16000,channels=1,layout=interleaved";
    let (clean, probe) = if echo {
        ("! webrtcdsp probe=speaker ", "! webrtcechoprobe name=speaker ")
    } else {
        ("", "")
    };
    let text = format!(
        "-q {source} ! audioconvert ! audioresample ! {RAW} {clean}! fdsink fd=1 sync=false \
         fdsrc fd=0 blocksize={FRAME_BYTES} do-timestamp=true ! {RAW} \
         ! queue leaky=downstream max-size-buffers=4 max-size-bytes=0 max-size-time=0 \
         {probe}! audioconvert ! audioresample ! {sink}"
    );
    text.split_whitespace().map(str::to_string).collect()
}

/// Limits how much sound a pipe can hold back; the default is two seconds.
fn shrink_pipe(pipe: &impl AsRawFd) {
    // SAFETY: plain fcntl on a descriptor the borrow keeps open.
    let result = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    if result < 0 {
        log::debug!("[whatsapp] pipe size: {}", std::io::Error::last_os_error());
    }
}

fn spawn(arguments: &[String]) -> Result<(Child, ChildStdin, ChildStdout)> {
    let mut child = Command::new(LAUNCH)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting {LAUNCH}"))?;
    let input = child.stdin.take().context("no input pipe")?;
    let output = child.stdout.take().context("no output pipe")?;
    shrink_pipe(&input);
    shrink_pipe(&output);
    if let Some(errors) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(errors).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    log::warn!("[whatsapp] call audio: {line}");
                }
            }
        });
    }
    Ok((child, input, output))
}

/// Runs one pipeline until the channels close (`Ok`) or it fails.
async fn session(
    echo: bool,
    to_peer: &async_channel::Sender<Vec<i16>>,
    from_peer: &async_channel::Receiver<Vec<i16>>,
    muted: &AtomicBool,
) -> Result<()> {
    let (source, sink) = devices(echo);
    let (mut child, input, output) = spawn(&pipeline(&source, &sink, echo))?;
    tokio::select! {
        r = capture(output, to_peer, muted) => r,
        r = playback(input, from_peer) => r,
        s = child.wait() => bail!("{LAUNCH} exited: {}", s?),
    }
}

async fn capture(mut output: ChildStdout, to_peer: &async_channel::Sender<Vec<i16>>, muted: &AtomicBool) -> Result<()> {
    let mut bytes = [0u8; FRAME_BYTES];
    loop {
        output.read_exact(&mut bytes).await.context("reading the microphone")?;
        let frame = if muted.load(Ordering::Relaxed) { vec![0; FRAME] } else { samples(&bytes) };
        match to_peer.try_send(frame) {
            // Nobody is listening yet, or the network is behind: late sound
            // is worse than lost sound.
            Ok(()) | Err(async_channel::TrySendError::Full(_)) => {}
            Err(async_channel::TrySendError::Closed(_)) => return Ok(()),
        }
    }
}

async fn playback(mut input: ChildStdin, from_peer: &async_channel::Receiver<Vec<i16>>) -> Result<()> {
    let silence = [0u8; FRAME_BYTES];
    loop {
        while from_peer.len() > MAX_BACKLOG {
            let _ = from_peer.try_recv();
        }
        // The speaker needs a steady stream even when the peer sends nothing.
        match tokio::time::timeout(FRAME_TIME * 2, from_peer.recv()).await {
            Ok(Ok(frame)) => input.write_all(&bytes(&frame)).await,
            Ok(Err(_)) => return Ok(()),
            Err(_) => input.write_all(&silence).await,
        }
        .context("writing to the speaker")?;
    }
}

fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
}

fn bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_round_trip() {
        let s = vec![0, 1, -1, i16::MAX, i16::MIN];
        assert_eq!(samples(&bytes(&s)), s);
    }

    #[test]
    fn only_pulseaudio_devices() {
        for echo in [true, false] {
            let (source, sink) = devices(echo);
            let line = pipeline(&source, &sink, echo).join(" ");
            assert!(line.contains("pulsesrc") && line.contains("pulsesink"));
            assert!(!line.contains("pipewire"));
            assert_eq!(line.contains("webrtcdsp"), echo);
            assert_eq!(line.contains("filter.want=echo-cancel"), !echo);
        }
    }

    /// Runs the real pipeline with a test tone and a silent sink in place of
    /// the devices. Skipped where GStreamer is not installed.
    #[tokio::test]
    async fn pipeline_carries_sound_both_ways() {
        let echo = has_echo_canceller().await;
        let line = pipeline("audiotestsrc is-live=true", "fakesink sync=true", echo);
        let Ok((mut child, mut input, mut output)) = spawn(&line) else { return };
        let writer = tokio::spawn(async move {
            let frame = vec![0u8; FRAME_BYTES];
            // Far more than the pipes hold, so the speaker side must drain.
            for _ in 0..25 {
                input.write_all(&frame).await?;
                tokio::time::sleep(FRAME_TIME).await;
            }
            std::io::Result::Ok(())
        });
        let mut loudest = 0;
        let mut frame = [0u8; FRAME_BYTES];
        for _ in 0..15 {
            let read = tokio::time::timeout(Duration::from_secs(10), output.read_exact(&mut frame)).await;
            read.expect("the microphone side stalled").unwrap();
            loudest = samples(&frame).into_iter().map(|s| s.unsigned_abs()).max().unwrap_or(0).max(loudest);
        }
        assert!(loudest > 500, "no sound came through");
        tokio::time::timeout(Duration::from_secs(10), writer).await.expect("the speaker side stalled").unwrap().unwrap();
        child.kill().await.unwrap();
    }
}
