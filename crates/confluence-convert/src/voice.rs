//! Voice notes and audio files: tells which ones a network takes as they are,
//! and converts the others to Opus in Ogg through whichever program is
//! installed.
//!
//! Nothing here waits for a sticker conversion: a voice note takes little
//! memory and must not queue behind a pack of stickers.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, ensure};
use tempfile::TempDir;

use crate::CONVERSION_TIMEOUT;
use crate::process::run;
use crate::vp9::private_dir;

/// MIME type of every voice note that leaves.
pub const MIME: &str = "audio/ogg; codecs=opus";
/// A larger file is no voice note.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// A longer sound is no voice note.
pub const MAX_MS: u64 = 30 * 60 * 1000;

/// What is read of each end of a file. An Ogg page is never larger, so the
/// last one always starts within it.
const END: u64 = 64 << 10;

/// How the first packet of an Opus stream begins (RFC 7845, section 5.1) and
/// the length of its fixed part.
const OPUS_HEAD: &[u8] = b"OpusHead";
const OPUS_HEAD_LENGTH: usize = 19;

/// Samples of a voice note's waveform, as the protocols carry it.
const WAVEFORM_POINTS: usize = 64;
/// Samples per second of the sound a waveform is taken from.
const WAVEFORM_RATE: u64 = 8000;
/// The longest voice note at that rate, in samples of 16 bits.
const WAVEFORM_BYTES: usize = (MAX_MS / 1000 * WAVEFORM_RATE * 2) as usize;

/// What a file is, seen as a voice note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inspection {
    /// One Ogg stream of mono Opus, mapping family 0: leaves as it is.
    /// `duration_ms` when the last page could be read.
    Voice { duration_ms: Option<u64> },
    /// Anything else. `reason` is one of "not an Ogg file", "not Opus",
    /// "not mono", "more than one stream" and "damaged file".
    Other { reason: &'static str },
}

/// Tells whether a file can leave as a voice note. Reads at most the first
/// and the last 64 KiB, and never runs a program.
pub fn inspect(path: &Path) -> io::Result<Inspection> {
    let (head, tail) = ends(path)?;
    Ok(match opus(&head, &tail) {
        Ok(stream) if stream.is_voice() => Inspection::Voice {
            duration_ms: stream.duration_ms,
        },
        Ok(_) => Inspection::Other { reason: "not mono" },
        Err(reason) => Inspection::Other { reason },
    })
}

/// The first and the last [`END`] bytes of a file, the same ones when it has
/// no more.
fn ends(path: &Path) -> io::Result<(Vec<u8>, Vec<u8>)> {
    // Opening a pipe would wait for whoever writes to it.
    let length = regular(path)?;
    let mut file = File::open(path)?;
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    file.by_ref().take(END).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(length.saturating_sub(END)))?;
    file.take(END).read_to_end(&mut tail)?;
    Ok((head, tail))
}

/// The size of a file that is neither a directory, a pipe nor a device.
fn regular(path: &Path) -> io::Result<u64> {
    let about = fs::metadata(path)?;
    if !about.is_file() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "not a file"));
    }
    Ok(about.len())
}

/// A page of an Ogg file (RFC 3533, section 6). Its checksum is not verified.
struct Page<'a> {
    /// The first page of a stream.
    first: bool,
    /// Position of the last sample that ends in this page; -1 without one.
    granule: i64,
    serial: u32,
    /// What it carries, as far as the bytes given go.
    body: &'a [u8],
    /// Its whole length, header included.
    length: usize,
}

/// The page these bytes begin with.
fn page(bytes: &[u8]) -> Option<Page<'_>> {
    // The version is 0 and three flags exist.
    if !bytes.starts_with(b"OggS\0") || *bytes.get(5)? > 7 {
        return None;
    }
    let start = 27 + usize::from(*bytes.get(26)?);
    let segments = bytes.get(27..start)?;
    let length = start + segments.iter().copied().map(usize::from).sum::<usize>();
    Some(Page {
        first: bytes[5] & 2 != 0,
        granule: i64::from_le_bytes(bytes[6..14].try_into().ok()?),
        serial: u32::from_le_bytes(bytes[14..18].try_into().ok()?),
        body: &bytes[start..length.min(bytes.len())],
        length,
    })
}

/// A file with a single stream of Opus.
struct Opus {
    channels: u8,
    /// How the channels are arranged: 0 for mono and plain stereo.
    family: u8,
    duration_ms: Option<u64>,
}

impl Opus {
    /// What voice notes are made of.
    fn is_voice(&self) -> bool {
        self.channels == 1 && self.family == 0
    }
}

/// Reads the stream from both ends of a file, or tells why there is none.
fn opus(head: &[u8], tail: &[u8]) -> Result<Opus, &'static str> {
    const DAMAGED: &str = "damaged file";
    const SEVERAL: &str = "more than one stream";
    if !head.starts_with(b"OggS") {
        return Err("not an Ogg file");
    }
    let start = page(head).filter(|page| page.first).ok_or(DAMAGED)?;
    let info = start.body;
    if !info.starts_with(OPUS_HEAD) {
        // It may have been cut before the name ends.
        let cut = OPUS_HEAD.starts_with(info);
        return Err(if cut { DAMAGED } else { "not Opus" });
    }
    if info.len() < OPUS_HEAD_LENGTH {
        return Err(DAMAGED);
    }
    // Streams that play together all begin before anything else.
    let rest = head.get(start.length..).unwrap_or_default();
    match page(rest) {
        Some(next) if next.first => return Err(SEVERAL),
        None if !rest.is_empty() => return Err(DAMAGED),
        _ => {}
    }
    let mut last = (0..tail.len())
        .rev()
        .filter_map(|at| page(&tail[at..]))
        .peekable();
    // Of streams that play one after the other, the last one ends the file.
    if last.peek().is_some_and(|page| page.serial != start.serial) {
        return Err(SEVERAL);
    }
    let skipped = i64::from(u16::from_le_bytes([info[10], info[11]]));
    let duration_ms = last
        .find(|page| page.serial == start.serial && page.granule >= 0)
        // Opus always counts 48 samples per millisecond.
        .map(|page| (page.granule - skipped) / 48)
        .and_then(|ms| u64::try_from(ms).ok())
        .filter(|ms| *ms > 0);
    Ok(Opus {
        channels: info[9],
        family: info[18],
        duration_ms,
    })
}

/// A program that converts sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Converter {
    Ffmpeg,
    Gstreamer,
}

impl Converter {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Gstreamer => "gstreamer",
        }
    }

    /// Runs one or a few short programs to find out.
    fn works(self) -> bool {
        let ask = |command: &mut Command| run(command, &[], 1 << 20, Duration::from_secs(30));
        match self {
            Self::Ffmpeg => {
                ask(Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-encoders"]))
                    .is_ok_and(|text| {
                        String::from_utf8_lossy(&text)
                            .split_whitespace()
                            .any(|word| word == "libopus")
                    })
            }
            // The launcher and the inspector come in the same package.
            Self::Gstreamer => [
                "decodebin",
                "audioconvert",
                "audioresample",
                "opusenc",
                "oggmux",
            ]
            .iter()
            .all(|name| ask(Command::new("gst-inspect-1.0").args(["--exists", name])).is_ok()),
        }
    }
}

/// The converter installed on this machine. One that was found is remembered
/// for the life of the process; none is not, and the next call looks again,
/// since it may have been installed meanwhile. Looking takes a few short
/// programs: call it from a blocking task. `CONFLUENCE_NO_CONVERTER=1` forces
/// `None`.
pub fn converter() -> Option<Converter> {
    static FOUND: OnceLock<Converter> = OnceLock::new();
    if switched_off(std::env::var_os("CONFLUENCE_NO_CONVERTER").as_deref()) {
        return None;
    }
    find(
        &FOUND,
        || Converter::Ffmpeg.works(),
        || Converter::Gstreamer.works(),
    )
}

fn switched_off(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty() && value != "0")
}

fn find(
    found: &OnceLock<Converter>,
    ffmpeg: impl FnOnce() -> bool,
    gstreamer: impl FnOnce() -> bool,
) -> Option<Converter> {
    if let Some(known) = found.get() {
        return Some(*known);
    }
    let now = if ffmpeg() {
        Converter::Ffmpeg
    } else if gstreamer() {
        Converter::Gstreamer
    } else {
        return None;
    };
    Some(*found.get_or_init(|| {
        log::info!("[convert] audio is converted with {}", now.name());
        now
    }))
}

/// Why a sound cannot leave. The text is for the user.
#[derive(Debug)]
pub enum VoiceError {
    NoConverter,
    TooLong,
    /// With the detail, which is already in the log.
    Failed(String),
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoConverter => {
                "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"
            }
            Self::TooLong => "Too long for a voice message",
            Self::Failed(_) => "Could not convert the audio",
        })
    }
}

impl std::error::Error for VoiceError {}

fn failed(error: anyhow::Error) -> VoiceError {
    let detail = format!("{error:#}");
    log::warn!("[convert] audio: {detail}");
    VoiceError::Failed(detail)
}

/// A voice note ready to leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub path: PathBuf,
    /// 0 when a file that was already a voice note does not tell.
    pub duration_ms: u64,
    /// Empty when nobody gave one and it cannot be taken from the sound.
    pub waveform: Vec<u8>,
    /// Whether `path` is a new file in the directory given.
    pub converted: bool,
}

/// Makes `input` fit to leave as a voice note: as it is when it is one, else
/// converted into `out_dir`, which is made if needed. `waveform` is what the
/// caller already has, kept when it has 1 to 64 values. Blocks: converting and
/// taking the waveform run a program each, for up to two minutes. A voice note
/// that lasts more than [`MAX_MS`] is `TooLong` as well. Nothing is left in
/// `out_dir` after an error.
pub fn prepare(input: &Path, out_dir: &Path, waveform: Vec<u8>) -> Result<Prepared, VoiceError> {
    prepare_with(input, out_dir, waveform, converter)
}

fn prepare_with(
    input: &Path,
    out_dir: &Path,
    waveform: Vec<u8>,
    converter: impl Fn() -> Option<Converter>,
) -> Result<Prepared, VoiceError> {
    let size = regular(input).context("reading the file").map_err(failed)?;
    if size > MAX_BYTES {
        return Err(VoiceError::TooLong);
    }
    let seen = inspect(input).context("reading the file").map_err(failed)?;
    let (path, duration_ms, converted) = match seen {
        Inspection::Voice { duration_ms } => {
            let duration_ms = duration_ms.unwrap_or(0);
            if duration_ms > MAX_MS {
                return Err(VoiceError::TooLong);
            }
            (input.to_path_buf(), duration_ms, false)
        }
        Inspection::Other { reason } => {
            log::info!("[convert] a voice note needs converting: {reason}");
            let tool = converter().ok_or(VoiceError::NoConverter)?;
            let (path, duration_ms) = convert(input, out_dir, Purpose::Voice, tool)?;
            (path, duration_ms, true)
        }
    };
    let waveform = if (1..=WAVEFORM_POINTS).contains(&waveform.len()) {
        waveform
    } else {
        converter()
            .and_then(|tool| waveform_with(&path, tool))
            .unwrap_or_default()
    };
    Ok(Prepared {
        path,
        duration_ms,
        waveform,
        converted,
    })
}

/// The MIME type under which WhatsApp takes this file as audio, from its
/// first bytes: "audio/ogg; codecs=opus", "audio/mpeg", "audio/mp4",
/// "audio/aac" or "audio/amr". `None` for every other format and for a file
/// that cannot be read. Never runs a program.
pub fn audio_mime(path: &Path) -> Option<&'static str> {
    let (head, _) = ends(path).ok()?;
    if head.starts_with(b"OggS") {
        return page(&head)?.body.starts_with(OPUS_HEAD).then_some(MIME);
    }
    if head.starts_with(b"#!AMR") {
        return Some("audio/amr");
    }
    if head.get(4..8) == Some(b"ftyp") {
        return Some("audio/mp4");
    }
    if head.starts_with(b"ID3") {
        return Some("audio/mpeg");
    }
    // Both begin with ones; the two bits of the layer, never zero in an MPEG
    // audio frame, are always zero in AAC.
    match head[..] {
        [0xFF, second, ..] if second & 0xF6 == 0xF0 => Some("audio/aac"),
        [0xFF, second, ..] if second & 0xE0 == 0xE0 && second & 6 != 0 => Some("audio/mpeg"),
        _ => None,
    }
}

/// An audio file ready to leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedAudio {
    pub path: PathBuf,
    pub duration_ms: u64,
}

/// Converts an audio file of any format to Opus in Ogg, to send as an audio
/// message and not as a voice note: 48 kHz, the channels of the source up to
/// two, 64 kbit/s. The new file is in `out_dir`, which is made if needed; an
/// error leaves nothing there. Fails with `NoConverter` or `Failed`. Blocks,
/// for up to two minutes.
pub fn prepare_audio(input: &Path, out_dir: &Path) -> Result<PreparedAudio, VoiceError> {
    prepare_audio_with(input, out_dir, converter)
}

fn prepare_audio_with(
    input: &Path,
    out_dir: &Path,
    converter: impl Fn() -> Option<Converter>,
) -> Result<PreparedAudio, VoiceError> {
    let tool = converter().ok_or(VoiceError::NoConverter)?;
    let (path, duration_ms) = convert(input, out_dir, Purpose::Audio, tool)?;
    Ok(PreparedAudio { path, duration_ms })
}

/// What a sound is converted for.
#[derive(Debug, Clone, Copy)]
enum Purpose {
    Voice,
    Audio,
}

/// Converts `input` and, once the result is known to be good, moves it into
/// `out_dir`. Returns where it is and how long it lasts.
fn convert(
    input: &Path,
    out_dir: &Path,
    purpose: Purpose,
    tool: Converter,
) -> Result<(PathBuf, u64), VoiceError> {
    let started = Instant::now();
    let (dir, _) = run_on(input, &mut encoder(tool, purpose), 1 << 16).map_err(failed)?;
    let made = dir.path().join("out.ogg");
    let duration_ms = length_of(&made, purpose)
        .context("the result is no use")
        .map_err(failed)?;
    if matches!(purpose, Purpose::Voice) && duration_ms > MAX_MS {
        return Err(VoiceError::TooLong);
    }
    let prefix = match purpose {
        Purpose::Voice => "voice",
        Purpose::Audio => "audio",
    };
    let path = keep(&made, out_dir, prefix)
        .context("keeping the result")
        .map_err(failed)?;
    log::info!(
        "[convert] {purpose:?} with {}: {duration_ms} ms in {:?}",
        tool.name(),
        started.elapsed()
    );
    Ok((path, duration_ms))
}

/// How long a converted file lasts, provided that it is what was asked for.
fn length_of(made: &Path, purpose: Purpose) -> Result<u64> {
    let (head, tail) = ends(made)?;
    let stream = opus(&head, &tail).map_err(|reason| anyhow!(reason))?;
    if matches!(purpose, Purpose::Voice) {
        ensure!(stream.is_voice(), "not mono");
    }
    stream.duration_ms.context("no sound in it")
}

/// Runs a program on a file, which it finds as `in` in a directory of its
/// own: the name the file has never reaches a command line. Returns the
/// directory, for what the program wrote there, and what it printed.
fn run_on(input: &Path, command: &mut Command, max_output: usize) -> Result<(TempDir, Vec<u8>)> {
    regular(input).context("reading the file")?;
    let input = fs::canonicalize(input).context("finding the file")?;
    let dir = private_dir()?;
    let place = dir.path().join("in");
    // The directory is usually memory, too little for a large file.
    if symlink(&input, &place).is_err() {
        fs::copy(&input, &place).context("copying the file")?;
    }
    let printed = run(
        command.current_dir(dir.path()),
        &[],
        max_output,
        CONVERSION_TIMEOUT,
    )?;
    Ok((dir, printed))
}

/// The start of every ffmpeg command: only the first sound of the file.
fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-v", "error"])
        .args(["-protocol_whitelist", "file,pipe", "-i", "in"])
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn"]);
    command
}

/// The start of every GStreamer pipeline.
fn gstreamer() -> Command {
    let mut command = Command::new("gst-launch-1.0");
    command
        .args(["-q", "filesrc", "location=in", "!", "decodebin"])
        .args(["!", "audioconvert", "!", "audioresample", "!"]);
    command
}

/// Turns `in` into `out.ogg`.
fn encoder(tool: Converter, purpose: Purpose) -> Command {
    let mut command = match tool {
        Converter::Ffmpeg => ffmpeg(),
        Converter::Gstreamer => gstreamer(),
    };
    match (tool, purpose) {
        (Converter::Ffmpeg, Purpose::Voice) => command
            // A voice note says nothing about where it comes from.
            .args(["-map_metadata", "-1", "-ac", "1", "-ar", "48000"])
            .args(["-c:a", "libopus", "-b:a", "24k", "-vbr", "on"])
            .args(["-application", "voip", "-frame_duration", "20"])
            .args(["-avoid_negative_ts", "make_zero"])
            .args(["-f", "ogg", "-y", "out.ogg"]),
        (Converter::Ffmpeg, Purpose::Audio) => command
            .args(["-af", "aformat=channel_layouts=mono|stereo", "-ar", "48000"])
            .args(["-c:a", "libopus", "-b:a", "64k", "-vbr", "on"])
            .args(["-application", "audio", "-f", "ogg", "-y", "out.ogg"]),
        (Converter::Gstreamer, Purpose::Voice) => command
            .args(["audio/x-raw,rate=48000,channels=1", "!"])
            .args(["opusenc", "bitrate=24000", "audio-type=voice"])
            .args(["!", "oggmux", "!", "filesink", "location=out.ogg"]),
        (Converter::Gstreamer, Purpose::Audio) => command
            // One or two channels, stated one by one: of a range, more than
            // two would become one.
            .args([
                "audio/x-raw,rate=48000,channels=2;audio/x-raw,rate=48000,channels=1",
                "!",
            ])
            .args(["opusenc", "bitrate=64000"])
            .args(["!", "oggmux", "!", "filesink", "location=out.ogg"]),
    };
    command
}

/// Prints the sound of `in`: 16 bits, one channel, [`WAVEFORM_RATE`].
fn decoder(tool: Converter) -> Command {
    match tool {
        Converter::Ffmpeg => {
            let mut command = ffmpeg();
            command
                .args(["-t", &(MAX_MS / 1000).to_string(), "-ac", "1"])
                .args(["-ar", &WAVEFORM_RATE.to_string()])
                .args(["-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"]);
            command
        }
        Converter::Gstreamer => {
            let mut command = gstreamer();
            command
                .arg(format!(
                    "audio/x-raw,format=S16LE,rate={WAVEFORM_RATE},channels=1"
                ))
                .args(["!", "fdsink", "fd=1", "sync=false"]);
            command
        }
    }
}

/// Moves a finished file into `dir`, which is made if needed, under a name of
/// its own that only the user can read.
fn keep(made: &Path, dir: &Path, prefix: &str) -> io::Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let (path, mut place) = loop {
        let path = dir.join(format!("{prefix}-{stamp}-{}.ogg", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => break (path, file),
            // Another one was ready in the same millisecond.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(error),
        }
    };
    fs::set_permissions(made, fs::Permissions::from_mode(0o600))
        .and_then(|()| fs::rename(made, &path))
        // On another file system it has to be copied; the original goes away
        // with its directory.
        .or_else(|_| io::copy(&mut File::open(made)?, &mut place).map(drop))
        .inspect_err(|_| {
            let _ = fs::remove_file(&path);
        })?;
    Ok(path)
}

/// 64 values from 0 to 100 taken from the sound of a file, or `None` without
/// a converter or when it cannot be decoded. Blocks, for up to two minutes.
pub fn waveform_of(path: &Path) -> Option<Vec<u8>> {
    waveform_with(path, converter()?)
}

fn waveform_with(path: &Path, tool: Converter) -> Option<Vec<u8>> {
    // ffmpeg stops at the longest voice note; GStreamer prints too much then,
    // which is an error here.
    let (_, sound) = run_on(path, &mut decoder(tool), WAVEFORM_BYTES)
        .inspect_err(|error| log::warn!("[convert] no waveform: {error:#}"))
        .ok()?;
    // One loudness sample per tenth of a second.
    let levels: Vec<u8> = sound
        .as_chunks::<2>()
        .0
        .chunks(WAVEFORM_RATE as usize / 10)
        .map(|block| {
            let sum = block
                .iter()
                .map(|sample| f64::from(i16::from_le_bytes(*sample)).powi(2))
                .sum();
            loudness(sum, block.len())
        })
        .collect();
    Some(waveform(&levels)).filter(|points| !points.is_empty())
}

/// Loudness of a stretch of 16-bit samples, 0–100, from the sum of their
/// squares and their number.
pub fn loudness(sum_squares: f64, count: usize) -> u8 {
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
            let to = ((i + 1) * levels.len())
                .div_ceil(WAVEFORM_POINTS)
                .clamp(from + 1, levels.len());
            levels[from.min(levels.len() - 1)..to]
                .iter()
                .copied()
                .max()
                .unwrap_or(0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::skipped;

    const SERIAL: u32 = 7;

    /// A page with one packet. Its checksum is left at zero.
    fn paged(flags: u8, granule: i64, serial: u32, packet: &[u8]) -> Vec<u8> {
        let mut page = b"OggS\0".to_vec();
        page.push(flags);
        page.extend(granule.to_le_bytes());
        page.extend(serial.to_le_bytes());
        page.extend([0; 8]);
        let mut sizes = vec![255; packet.len() / 255];
        sizes.push((packet.len() % 255) as u8);
        page.push(sizes.len() as u8);
        page.extend(sizes);
        page.extend(packet);
        page
    }

    fn opus_head(channels: u8, family: u8) -> Vec<u8> {
        let mut packet = b"OpusHead\x01".to_vec();
        packet.push(channels);
        packet.extend(312u16.to_le_bytes());
        packet.extend(48_000u32.to_le_bytes());
        packet.extend([0, 0, family]);
        packet
    }

    /// The two pages every stream begins with.
    fn start(channels: u8, serial: u32) -> Vec<u8> {
        let mut file = paged(2, 0, serial, &opus_head(channels, 0));
        file.extend(paged(0, 0, serial, b"OpusTags\0\0\0\0\0\0\0\0"));
        file
    }

    /// A stream whose last page ends at a position.
    fn stream(channels: u8, granule: i64) -> Vec<u8> {
        let mut file = start(channels, SERIAL);
        file.extend(paged(0, 960, SERIAL, &[1; 300]));
        file.extend(paged(4, granule, SERIAL, &[2; 300]));
        file
    }

    struct Files(TempDir);

    impl Files {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        }

        fn out(&self) -> PathBuf {
            self.0.path().join("new").join("out")
        }

        /// What was left in the directory for results.
        fn left(&self) -> usize {
            fs::read_dir(self.out()).map_or(0, Iterator::count)
        }
    }

    fn seen(bytes: &[u8]) -> Inspection {
        inspect(&Files::new().put("file", bytes)).unwrap()
    }

    fn other(reason: &'static str) -> Inspection {
        Inspection::Other { reason }
    }

    const SEVEN_SECONDS: Inspection = Inspection::Voice {
        duration_ms: Some(7000),
    };

    #[test]
    fn mono_opus_is_a_voice_note() {
        assert_eq!(seen(&stream(1, 336_312)), SEVEN_SECONDS);
        // Without sound there is no length to tell.
        for silent in [paged(2, 0, SERIAL, &opus_head(1, 0)), start(1, SERIAL)] {
            assert_eq!(seen(&silent), Inspection::Voice { duration_ms: None });
        }
    }

    #[test]
    fn stereo_is_not() {
        assert_eq!(seen(&stream(2, 336_312)), other("not mono"));
        // One channel whose place is described by a table.
        let mut file = paged(2, 0, SERIAL, &opus_head(1, 1));
        file.extend(paged(4, 336_312, SERIAL, &[1; 300]));
        assert_eq!(seen(&file), other("not mono"));
    }

    #[test]
    fn vorbis_is_not() {
        let mut file = paged(2, 0, SERIAL, b"\x01vorbis\0\0\0\0\x01\x44\xac\0\0");
        file.extend(paged(4, 44_100, SERIAL, &[1; 300]));
        assert_eq!(seen(&file), other("not Opus"));
    }

    #[test]
    fn mp3_is_not() {
        assert_eq!(seen(b"ID3\x04\0\0\0\0\0\0"), other("not an Ogg file"));
        assert_eq!(seen(b""), other("not an Ogg file"));
    }

    #[test]
    fn two_streams_are_not() {
        // One beside the other.
        let mut file = paged(2, 0, SERIAL, &opus_head(1, 0));
        file.extend(paged(2, 0, SERIAL + 1, &opus_head(1, 0)));
        file.extend(paged(4, 336_312, SERIAL, &[1; 300]));
        assert_eq!(seen(&file), other("more than one stream"));
        // One after the other.
        let mut file = stream(1, 336_312);
        file.extend(start(1, SERIAL + 1));
        file.extend(paged(4, 336_312, SERIAL + 1, &[1; 300]));
        assert_eq!(seen(&file), other("more than one stream"));
    }

    #[test]
    fn truncated_header_is_damaged() {
        let file = stream(1, 336_312);
        let first = paged(2, 0, SERIAL, &opus_head(1, 0)).len();
        for cut in 4..first {
            assert_eq!(seen(&file[..cut]), other("damaged file"), "{cut} bytes");
        }
        // Cut at the front, and something else after the first page.
        assert_eq!(seen(&file[first..]), other("damaged file"));
        let mut noise = file[..first].to_vec();
        noise.extend([9; 100]);
        assert_eq!(seen(&noise), other("damaged file"));
        // Anything beyond is a voice note, and no cut panics.
        for cut in first..file.len() {
            let _ = seen(&file[..cut]);
        }
    }

    #[test]
    fn duration_from_last_granule() {
        // Only both ends of a long file are read.
        let mut long = start(1, SERIAL);
        for index in 1..=1000 {
            long.extend(paged(0, index * 336, SERIAL, &[3; 400]));
        }
        assert!(long.len() as u64 > 2 * END);
        long.extend(paged(0, 336_312, SERIAL, &[3; 400]));
        assert_eq!(seen(&long), SEVEN_SECONDS);
        // No packet ends in this page, so it has no position.
        long.extend(paged(4, -1, SERIAL, &[3; 400]));
        assert_eq!(seen(&long), SEVEN_SECONDS);
    }

    #[test]
    fn only_files_are_read() {
        let files = Files::new();
        assert!(inspect(files.0.path()).is_err());
        assert!(inspect(&files.0.path().join("missing")).is_err());
        assert_eq!(audio_mime(files.0.path()), None);
        let missing = files.0.path().join("missing");
        let error = prepare_with(&missing, &files.out(), vec![], || None).unwrap_err();
        assert!(matches!(error, VoiceError::Failed(_)));
    }

    #[test]
    fn no_converter_when_the_environment_says_so() {
        const SWITCH: &str = "CONFLUENCE_NO_CONVERTER";
        for (value, off) in [("1", true), ("", false), ("0", false)] {
            assert_eq!(switched_off(Some(OsStr::new(value))), off, "{value:?}");
        }
        assert!(!switched_off(None));
        if std::env::var_os(SWITCH).is_some_and(|value| value == "1") {
            assert_eq!(converter(), None);
            return;
        }
        // The variable is the whole process's, so another one has it.
        let test = "voice::tests::no_converter_when_the_environment_says_so";
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(SWITCH, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    #[test]
    fn a_negative_probe_is_not_remembered() {
        let found = OnceLock::new();
        let unasked = || -> bool { panic!("looked for again") };
        assert_eq!(find(&found, || false, || false), None);
        assert_eq!(
            find(&found, || false, || true),
            Some(Converter::Gstreamer),
            "installed meanwhile"
        );
        assert_eq!(
            find(&found, unasked, unasked),
            Some(Converter::Gstreamer),
            "remembered"
        );
        let found = OnceLock::new();
        assert_eq!(find(&found, || true, unasked), Some(Converter::Ffmpeg));
    }

    #[test]
    fn prepare_keeps_a_good_file_and_its_waveform() {
        let files = Files::new();
        let path = files.put("note.ogg", &stream(1, 336_312));
        let nobody = || -> Option<Converter> { panic!("no program is needed") };
        for points in [1, 64] {
            let given = vec![40; points];
            let note = prepare_with(&path, &files.out(), given.clone(), nobody).unwrap();
            assert_eq!(
                note,
                Prepared {
                    path: path.clone(),
                    duration_ms: 7000,
                    waveform: given,
                    converted: false,
                }
            );
        }
        // One of another length is taken from the sound, or left out.
        let note = prepare_with(&path, &files.out(), vec![40; 65], || None).unwrap();
        assert!(note.waveform.is_empty() && !note.converted);
        assert!(!files.out().exists());
    }

    #[test]
    fn prepare_without_converter_reports_it() {
        let files = Files::new();
        let path = files.put("sound.wav", &wav(1));
        let error = prepare_with(&path, &files.out(), vec![40; 64], || None).unwrap_err();
        assert!(matches!(error, VoiceError::NoConverter));
        assert_eq!(
            error.to_string(),
            "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"
        );
        let error = prepare_audio_with(&path, &files.out(), || None).unwrap_err();
        assert!(matches!(error, VoiceError::NoConverter));
        assert!(!files.out().exists());
    }

    #[test]
    fn a_voice_file_over_the_limit_is_too_long() {
        let files = Files::new();
        let limit = 312 + 48 * MAX_MS as i64;
        let longest = files.put("longest.ogg", &stream(1, limit));
        let note = prepare_with(&longest, &files.out(), vec![40], || None).unwrap();
        assert_eq!(note.duration_ms, MAX_MS);
        for granule in [limit + 48, i64::MAX] {
            let path = files.put("long.ogg", &stream(1, granule));
            let error = prepare_with(&path, &files.out(), vec![40], || None).unwrap_err();
            assert!(matches!(error, VoiceError::TooLong));
            assert_eq!(error.to_string(), "Too long for a voice message");
        }
        // Too many bytes, whatever is in them. The file has a hole for them.
        let large = files.put("large.wav", b"RIFF");
        let file = OpenOptions::new().write(true).open(&large).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        let error = prepare_with(&large, &files.out(), vec![40], || None).unwrap_err();
        assert!(matches!(error, VoiceError::TooLong));
    }

    #[test]
    fn audio_mime_names_the_five_formats_and_nothing_else() {
        let files = Files::new();
        let named = |bytes: &[u8]| audio_mime(&files.put("file", bytes));
        assert_eq!(named(&stream(1, 336_312)), Some("audio/ogg; codecs=opus"));
        assert_eq!(named(&stream(2, 336_312)), Some(MIME));
        assert_eq!(named(b"ID3\x04\0\0\0\0\0\0"), Some("audio/mpeg"));
        for frame in [[0xFF, 0xFB], [0xFF, 0xF3], [0xFF, 0xE3]] {
            assert_eq!(named(&[frame[0], frame[1], 0x90, 0x64]), Some("audio/mpeg"));
        }
        assert_eq!(named(b"\0\0\0\x20ftypM4A \0\0\0\0"), Some("audio/mp4"));
        for second in [0xF1, 0xF9, 0xF0] {
            assert_eq!(named(&[0xFF, second, 0x50, 0x80]), Some("audio/aac"));
        }
        assert_eq!(named(b"#!AMR\n\x3c"), Some("audio/amr"));

        assert_eq!(named(&wav(1)), None);
        assert_eq!(named(b"fLaC\0\0\0\x22"), None);
        let vorbis = paged(2, 0, SERIAL, b"\x01vorbis\0\0\0\0\x01\x44\xac\0\0");
        assert_eq!(named(&vorbis), None);
        for nothing in [&b""[..], b"\xFF", b"\xFF\xD8\xFF\xE0", b"OggS"] {
            assert_eq!(named(nothing), None);
        }
        assert_eq!(audio_mime(&files.0.path().join("missing")), None);
    }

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

    /// Two seconds at 44.1 kHz: a second of silence and one of a loud tone.
    fn wav(channels: u16) -> Vec<u8> {
        const RATE: u32 = 44_100;
        let frame = channels * 2;
        let size = 2 * RATE * u32::from(frame);
        let mut file = b"RIFF".to_vec();
        file.extend((36 + size).to_le_bytes());
        file.extend(b"WAVEfmt \x10\0\0\0\x01\0");
        file.extend(channels.to_le_bytes());
        file.extend(RATE.to_le_bytes());
        file.extend((RATE * u32::from(frame)).to_le_bytes());
        file.extend(frame.to_le_bytes());
        file.extend(16u16.to_le_bytes());
        file.extend(b"data");
        file.extend(size.to_le_bytes());
        for index in 0..2 * RATE {
            let turns = f64::from(index) * 440.0 / f64::from(RATE);
            let loud = if index < RATE { 0.0 } else { 20_000.0 };
            let sample = ((turns * std::f64::consts::TAU).sin() * loud) as i16;
            for _ in 0..channels {
                file.extend(sample.to_le_bytes());
            }
        }
        file
    }

    /// The converters that work here, each of which is tried.
    fn installed() -> Vec<Converter> {
        if converter().is_none() {
            skipped("no converter is installed");
            return Vec::new();
        }
        let mut found = vec![Converter::Ffmpeg, Converter::Gstreamer];
        found.retain(|tool| {
            let works = tool.works();
            if !works {
                skipped(&format!("{} cannot convert audio here", tool.name()));
            }
            works
        });
        found
    }

    fn check_note(note: &Prepared, files: &Files) {
        assert!(note.converted);
        assert!(note.duration_ms.abs_diff(2000) <= 100, "{note:?}");
        assert_eq!(
            inspect(&note.path).unwrap(),
            Inspection::Voice {
                duration_ms: Some(note.duration_ms)
            }
        );
        assert_eq!(audio_mime(&note.path), Some(MIME));
        // The silence and the tone, each where it was.
        assert_eq!(note.waveform.len(), WAVEFORM_POINTS);
        assert!(
            note.waveform[..28].iter().all(|point| *point < 20),
            "{note:?}"
        );
        assert!(
            note.waveform[36..60].iter().all(|point| *point > 60),
            "{note:?}"
        );
        assert_eq!(note.path.parent(), Some(files.out().as_path()));
        let name = note.path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("voice-") && name.ends_with(".ogg"));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&note.path), mode(&files.out())), (0o600, 0o700));
    }

    #[test]
    fn wav_becomes_mono_opus() {
        for tool in installed() {
            let files = Files::new();
            let path = files.put("sound.wav", &wav(2));
            let note = prepare_with(&path, &files.out(), vec![], || Some(tool)).unwrap();
            check_note(&note, &files);
            // The result needs nothing more, and has the same waveform.
            let again = prepare(&note.path, &files.out(), vec![]).unwrap();
            assert!(!again.converted && again.path == note.path);
            check_note(
                &Prepared {
                    converted: true,
                    ..again
                },
                &files,
            );
            assert_eq!(files.left(), 1);
            assert!(fs::read(&path).unwrap() == wav(2), "left as it was");
        }
    }

    #[test]
    fn a_name_with_spaces_and_a_dash_converts() {
        for tool in installed() {
            let files = Files::new();
            let path = files.put("-a b!.wav", &wav(2));
            let note = prepare_with(&path, &files.out(), vec![], || Some(tool)).unwrap();
            check_note(&note, &files);
        }
    }

    #[test]
    fn wav_becomes_opus_audio_with_its_channels() {
        for tool in installed() {
            for (channels, kept) in [(1, 1), (2, 2), (6, 2)] {
                let files = Files::new();
                let path = files.put("sound.wav", &wav(channels));
                let audio = prepare_audio_with(&path, &files.out(), || Some(tool)).unwrap();
                assert!(audio.duration_ms.abs_diff(2000) <= 100, "{audio:?}");
                assert_eq!(audio_mime(&audio.path), Some(MIME));
                let (head, tail) = ends(&audio.path).unwrap();
                let stream = opus(&head, &tail).unwrap();
                assert_eq!((stream.channels, stream.family), (kept, 0), "{tool:?}");
                let name = audio.path.file_name().unwrap().to_string_lossy();
                assert!(name.starts_with("audio-") && name.ends_with(".ogg"));
                assert_eq!(files.left(), 1);
            }
        }
    }

    #[test]
    fn what_cannot_be_decoded_fails_and_leaves_nothing() {
        for tool in installed() {
            let files = Files::new();
            let text = files.put("text.wav", &b"This is no sound. ".repeat(500));
            let note = prepare_with(&text, &files.out(), vec![], || Some(tool)).unwrap_err();
            assert!(matches!(note, VoiceError::Failed(_)), "{note:?}");
            assert_eq!(note.to_string(), "Could not convert the audio");
            let audio = prepare_audio_with(&text, &files.out(), || Some(tool)).unwrap_err();
            assert!(matches!(audio, VoiceError::Failed(_)), "{audio:?}");
            assert_eq!(waveform_with(&text, tool), None);
            assert_eq!(files.left(), 0);
        }
    }

    #[test]
    fn results_of_the_same_moment_have_names_of_their_own() {
        let files = Files::new();
        let paths: Vec<PathBuf> = (0..50u8)
            .map(|index| {
                let made = files.put("made", &[index]);
                keep(&made, &files.out(), "voice").unwrap()
            })
            .collect();
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), [index as u8]);
        }
        assert_eq!(files.left(), 50);
    }
}
