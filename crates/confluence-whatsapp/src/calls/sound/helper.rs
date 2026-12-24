//! The devices through a program of their own, for when GStreamer does not
//! work inside this process.
//!
//! A `gst-launch-1.0` child talks to the sound server and exchanges raw
//! samples with us over its standard streams.

use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{ExitStatus, Stdio};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{Capture, FRAME, PIECE, Playback, RAW};

const FRAME_BYTES: usize = FRAME * 2;
const PIECE_BYTES: usize = PIECE * 2;

/// Whether the program is there to be started.
pub fn installed(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Dropping it ends the program.
pub struct Helper {
    pub faults: mpsc::UnboundedReceiver<String>,
    task: JoinHandle<()>,
}

impl Helper {
    pub fn start(
        launcher: &str,
        source: &str,
        sink: &str,
        capture: Capture,
        playback: Playback,
        runtime: &Handle,
    ) -> Result<Self, String> {
        let (mut child, input, output) = spawn(launcher, &pipeline(source, sink))?;
        let (tell, faults) = mpsc::unbounded_channel();
        let launcher = launcher.to_string();
        let task = runtime.spawn(async move {
            // Its end says more than a pipe that broke because of it.
            let why = tokio::select! {
                biased;
                status = child.wait() => ended(&launcher, status),
                _ = async { tokio::join!(record(output, &capture), play(input, playback)) } => {
                    ended(&launcher, child.wait().await)
                }
            };
            let _ = tell.send(why);
        });
        Ok(Helper { faults, task })
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // The child is killed together with the task that owns it.
        self.task.abort();
    }
}

fn ended(launcher: &str, status: std::io::Result<ExitStatus>) -> String {
    match status {
        Ok(status) => match status.code() {
            Some(code) => format!("{launcher} ended with {code}"),
            None => format!("{launcher} was stopped: {status}"),
        },
        Err(e) => format!("{launcher}: {e}"),
    }
}

/// Arguments for `gst-launch-1.0`: microphone to standard output, standard
/// input to speaker, both 16 kHz mono.
fn pipeline(source: &str, sink: &str) -> Vec<String> {
    let text = format!(
        "-q {source} ! audioconvert ! audioresample ! {RAW} ! fdsink fd=1 sync=false \
         fdsrc fd=0 blocksize={PIECE_BYTES} do-timestamp=true ! {RAW} \
         ! queue leaky=downstream max-size-buffers=6 max-size-bytes=0 max-size-time=0 \
         ! audioconvert ! audioresample ! {sink}"
    );
    text.split_whitespace().map(str::to_string).collect()
}

/// Limits how much sound a pipe can hold back; the default is two seconds.
fn shrink_pipe(pipe: &impl AsRawFd) {
    // SAFETY: plain fcntl on a descriptor the borrow keeps open.
    let result = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, 4096) };
    if result < 0 {
        log::debug!("[sound] pipe size: {}", std::io::Error::last_os_error());
    }
}

fn spawn(launcher: &str, arguments: &[String]) -> Result<(Child, ChildStdin, ChildStdout), String> {
    let mut child = Command::new(launcher)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{launcher}: {e}"))?;
    let input = child.stdin.take().ok_or("no input pipe")?;
    let output = child.stdout.take().ok_or("no output pipe")?;
    shrink_pipe(&input);
    shrink_pipe(&output);
    if let Some(errors) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(errors).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    log::warn!("[sound] helper: {line}");
                }
            }
        });
    }
    Ok((child, input, output))
}

/// Passes the microphone on until the pipe breaks.
async fn record(mut output: ChildStdout, capture: &Capture) {
    let mut bytes = [0u8; FRAME_BYTES];
    while output.read_exact(&mut bytes).await.is_ok() {
        capture.frame(samples(&bytes));
    }
}

/// Feeds the speaker until the pipe breaks.
async fn play(mut input: ChildStdin, mut playback: Playback) {
    while let Some(piece) = playback.next().await {
        if input.write_all(&bytes(&piece)).await.is_err() {
            return;
        }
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
    use super::super::{Devices, Way};
    use super::*;
    use std::time::Duration;

    #[test]
    fn samples_round_trip() {
        let s = vec![0, 1, -1, i16::MAX, i16::MIN];
        assert_eq!(samples(&bytes(&s)), s);
    }

    #[test]
    fn only_pulseaudio_devices() {
        for way in Way::ALL {
            let (source, sink) = way.devices(&Devices::default());
            assert!(source.starts_with("pulsesrc ") && sink.starts_with("pulsesink "));
            assert_eq!(source.contains("filter.want=echo-cancel"), way == Way::Server);
            assert_eq!(source.contains("media.role=phone"), matches!(way, Way::Webrtc | Way::Server));
        }
        let (source, sink) = Way::Helper.devices(&Devices::default());
        let line = pipeline(&source, &sink).join(" ");
        assert!(line.contains("pulsesrc") && line.contains("pulsesink"));
        assert!(!line.contains("pipewire") && !line.contains('"'));
    }

    #[test]
    fn a_program_is_found_by_name_or_by_path() {
        assert!(installed("sh") && installed("/bin/sh"));
        assert!(!installed("no-such-program") && !installed("/no/such/program"));
    }

    /// Runs the real program with a test tone and a silent sink in place of
    /// the devices.
    #[tokio::test]
    async fn the_program_carries_sound_both_ways() {
        if !super::super::tests::has_tools(installed("gst-launch-1.0"), "gst-launch-1.0") {
            return;
        }
        let line = pipeline("audiotestsrc is-live=true", "fakesink sync=true");
        let (mut child, mut input, mut output) = spawn("gst-launch-1.0", &line).unwrap();
        let writer = tokio::spawn(async move {
            let piece = vec![0u8; PIECE_BYTES];
            // Far more than the pipes hold, so the speaker side must drain.
            for _ in 0..75 {
                input.write_all(&piece).await?;
                tokio::time::sleep(Duration::from_millis(20)).await;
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
        let written = tokio::time::timeout(Duration::from_secs(10), writer).await;
        written.expect("the speaker side stalled").unwrap().unwrap();
        child.kill().await.unwrap();
    }
}
