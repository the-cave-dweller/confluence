//! VP9 pictures to and from pixels, through whichever program is installed.
//!
//! Colour and transparency are coded as two ordinary streams, see
//! [`crate::webm`], so neither program has to know about transparency.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use tempfile::TempDir;

use crate::frames::{Clip, SIDE, fitted, pad, resize};
use crate::process::run;
use crate::webm::{self, Packet, Video};
use crate::{CONVERSION_TIMEOUT, MAX_DURATION_MS, MAX_FRAMES};

/// Telegram's limits for video stickers
/// (https://core.telegram.org/stickers/webm-vp9-encoding): WebM with VP9 and
/// no audio, one side of exactly 512 pixels and the other of 512 or less,
/// at most 3 seconds, at most 30 frames per second and at most 256 KB.
pub const TELEGRAM_BYTES: usize = 256_000;
pub const TELEGRAM_MAX_DURATION_MS: f64 = 3000.0;
pub const TELEGRAM_FPS: usize = 30;

/// What is aimed for, a little under the limit.
const TARGET: usize = TELEGRAM_BYTES - 6_000;

/// The largest side of a video that is decoded.
const MAX_INPUT_SIDE: usize = 2048;

/// Memory a decoder without a limit of its own may ask for, in kilobytes.
/// The largest video accepted takes some 64 MB of it, but what counts is
/// what is asked for, not what is used: with 32 processors `gst-launch-1.0`
/// asks for more than 256 MB before the first picture.
const DECODER_KILOBYTES: usize = 1 << 20;

/// Decoded video held at once, for each of colour and transparency: more
/// than three times what a full sticker takes. Longer videos are cut.
const MAX_DECODED: usize = 128 << 20;

/// A program that codes VP9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Ffmpeg,
    GStreamer,
}

/// The programs that work here, best first.
#[derive(Debug, Default)]
pub struct Tools {
    pub decode: Vec<Tool>,
    pub encode: Vec<Tool>,
}

/// Looked for once and remembered.
pub fn tools() -> &'static Tools {
    static FOUND: OnceLock<Tools> = OnceLock::new();
    FOUND.get_or_init(|| {
        let ask = |command: &mut Command| {
            run(command, &[], 1 << 20, Duration::from_secs(30))
                .map(|text| String::from_utf8_lossy(&text).into_owned())
        };
        let mut found = Tools::default();
        let lists = |kind: &str, name: &str| {
            ask(Command::new("ffmpeg").args(["-nostdin", "-hide_banner", kind]))
                .is_ok_and(|text| text.split_whitespace().any(|word| word == name))
        };
        if lists("-decoders", "vp9") {
            found.decode.push(Tool::Ffmpeg);
        }
        if lists("-encoders", "libvpx-vp9") {
            found.encode.push(Tool::Ffmpeg);
        }
        // The launcher and the inspector come in the same package.
        let has = |names: &[&str]| {
            names
                .iter()
                .all(|name| ask(Command::new("gst-inspect-1.0").args(["--exists", name])).is_ok())
        };
        if has(&["matroskademux", "vp9dec", "videoconvert"]) {
            found.decode.push(Tool::GStreamer);
        }
        if has(&["rawvideoparse", "vp9enc", "webmmux"]) {
            found.encode.push(Tool::GStreamer);
        }
        log::info!("[convert] VP9 programs: {found:?}");
        found
    })
}

/// A directory only this user can enter, removed when dropped.
pub(crate) fn private_dir() -> Result<TempDir> {
    use std::os::unix::fs::PermissionsExt;
    let mut builder = tempfile::Builder::new();
    builder
        .prefix("confluence-convert-")
        .permissions(fs::Permissions::from_mode(0o700));
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .and_then(|path| builder.tempdir_in(path).ok())
        .map_or_else(|| builder.tempdir(), Ok)
        .context("no private temporary directory")
}

/// A program that fails when it asks for more memory than this, instead of
/// taking it from everything else. Where the shell cannot set the limit
/// the program runs without it.
fn limited(program: &str, kilobytes: usize) -> Command {
    let mut command = Command::new("sh");
    command
        .args(["-c", r#"ulimit -d "$0"; exec "$@""#])
        .arg(kilobytes.to_string())
        .arg(program);
    command
}

/// What the header of a key frame says.
#[derive(Debug, PartialEq)]
struct Header {
    width: usize,
    height: usize,
    /// Colours follow BT.709 instead of BT.601.
    bt709: bool,
    full_range: bool,
}

/// Reads the uncompressed header, section 6.2 of the VP9 bitstream
/// specification. Only for key frames.
fn header(packet: &[u8]) -> Result<Header> {
    let mut at = 0;
    let mut bits = |count: usize| -> Result<usize> {
        let mut value = 0;
        for _ in 0..count {
            let byte = packet.get(at / 8).context("damaged VP9 frame")?;
            value = value << 1 | usize::from(byte >> (7 - at % 8) & 1);
            at += 1;
        }
        Ok(value)
    };
    ensure!(bits(2)? == 2, "not a VP9 frame");
    let profile = bits(1)? | bits(1)? << 1;
    if profile == 3 {
        bits(1)?;
    }
    let shown_again = bits(1)? == 1;
    let inter = bits(1)? == 1;
    ensure!(!shown_again && !inter, "the video starts mid-stream");
    bits(2)?;
    ensure!(bits(24)? == 0x49_8342, "not a VP9 frame");
    if profile >= 2 {
        bits(1)?;
    }
    let space = bits(3)?;
    let mut full_range = true;
    if space == 7 {
        // RGB, only in the profiles with more colour detail.
        ensure!(profile & 1 == 1, "damaged VP9 frame");
        bits(1)?;
    } else {
        full_range = bits(1)? == 1;
        if profile & 1 == 1 {
            bits(3)?;
        }
    }
    Ok(Header {
        width: bits(16)? + 1,
        height: bits(16)? + 1,
        bt709: space == 2,
        full_range,
    })
}

/// Decodes a video sticker to frames of 512x512 with transparent padding.
/// `only_first` stops at the first picture with something in it.
pub fn decode(bytes: &[u8], only_first: bool, tools: &[Tool]) -> Result<Clip> {
    let mut video = webm::parse(bytes)?;
    ensure!(
        !tools.is_empty(),
        "no program to decode VP9: install ffmpeg or gstreamer1.0-tools"
    );
    // Nothing past the limit is worth the memory. Cutting packets off the
    // end leaves the rest decodable.
    video
        .packets
        .retain(|packet| packet.start_ms < MAX_DURATION_MS);
    video.total_ms = video.total_ms.min(MAX_DURATION_MS);

    let shape = header(&video.packets[0].color)?;
    ensure!(
        shape.width <= MAX_INPUT_SIDE && shape.height <= MAX_INPUT_SIDE,
        "absurd video size {}x{}",
        shape.width,
        shape.height
    );
    let layout = Layout::tight(shape.width, shape.height);
    let most = (MAX_DECODED / layout.length).max(1);
    if let Some(cut) = video.packets.get(most) {
        video.total_ms = cut.start_ms;
        video.packets.truncate(most);
    }
    let alphas: Vec<Packet> = video
        .packets
        .iter()
        .filter_map(|packet| {
            Some(Packet {
                start_ms: packet.start_ms,
                key: packet.key,
                color: packet.alpha.clone()?,
                alpha: None,
            })
        })
        .collect();
    let starts: Vec<f64> = video.packets.iter().map(|packet| packet.start_ms).collect();
    let has_alpha: Vec<bool> = video
        .packets
        .iter()
        .map(|packet| packet.alpha.is_some())
        .collect();
    let total_ms = video.total_ms;

    // Pictures that an output of 30 frames per second would never show are
    // dropped as they come, which bounds the memory.
    let spacing = (total_ms / MAX_FRAMES as f64).max(1000.0 / 60.0);

    let color = plain(&shape, video.packets);
    let color = decode_stream(&color, &shape, tools)?;
    let alpha = if alphas.is_empty() {
        None
    } else {
        let inner = header(&alphas[0].color)?;
        ensure!(
            (inner.width, inner.height) == (shape.width, shape.height),
            "transparency of another size"
        );
        Some(decode_stream(&plain(&inner, alphas), &inner, tools)?)
    };

    let (width, height) = (shape.width, shape.height);
    let size = fitted(width, height);
    let mut clip = Clip {
        width: SIDE,
        height: SIDE,
        frames: Vec::new(),
        starts: Vec::new(),
        total_ms,
    };
    let mut alpha_index = 0;
    let mut last_kept = f64::NEG_INFINITY;
    for (index, planes) in color.chunks_exact(layout.length).enumerate() {
        let Some(&start) = starts.get(index) else {
            break;
        };
        if has_alpha[index] {
            alpha_index += 1;
        }
        if start - last_kept < spacing - 1.0 {
            continue;
        }
        // A picture without its own transparency keeps the last one.
        let mask = alpha.as_ref().and_then(|alpha| {
            alpha
                .chunks_exact(layout.length)
                .nth(alpha_index.max(1) - 1)
        });
        let rgba = to_rgba(planes, mask, &layout, &shape);
        let frame = pad(
            &resize(&rgba, width, height, size),
            size.0,
            size.1,
            (SIDE, SIDE),
        );
        last_kept = start;
        let blank = crate::frames::is_blank(&frame);
        clip.frames.push(frame);
        clip.starts.push(start);
        if only_first && !blank {
            break;
        }
    }
    ensure!(!clip.frames.is_empty(), "the video has no frames");
    Ok(clip)
}

/// A stream without transparency, in a file any player reads.
fn plain(shape: &Header, packets: Vec<Packet>) -> Video {
    let total_ms = packets.last().map_or(0.0, |last| last.start_ms) + 33.0;
    Video {
        width: shape.width,
        height: shape.height,
        packets: packets
            .into_iter()
            .map(|packet| Packet {
                alpha: None,
                ..packet
            })
            .collect(),
        total_ms,
    }
}

/// Where the planes of a 4:2:0 picture are.
struct Layout {
    width: usize,
    height: usize,
    luma: usize,
    chroma: usize,
    length: usize,
}

impl Layout {
    fn new(width: usize, height: usize, luma: usize, chroma: usize, rows: usize) -> Self {
        Self {
            width,
            height,
            luma,
            chroma,
            length: luma * rows + 2 * chroma * rows.div_ceil(2),
        }
    }

    /// Rows without padding, as ffmpeg writes them and everything here uses.
    fn tight(width: usize, height: usize) -> Self {
        Self::new(width, height, width, width.div_ceil(2), height)
    }

    /// Rows padded to four bytes, GStreamer's default for I420.
    fn gstreamer(width: usize, height: usize) -> Self {
        let luma = width.next_multiple_of(4);
        let chroma = width.div_ceil(2).next_multiple_of(4);
        Self::new(width, height, luma, chroma, height.next_multiple_of(2))
    }

    /// Copies a picture without the padding of its rows.
    fn tighten(&self, planes: &[u8], out: &mut Vec<u8>) {
        let rows = self.height.next_multiple_of(2);
        let (luma, chroma) = planes.split_at(self.luma * rows);
        for row in luma.chunks_exact(self.luma).take(self.height) {
            out.extend_from_slice(&row[..self.width]);
        }
        for plane in chroma.chunks_exact(self.chroma * rows / 2).take(2) {
            for row in plane.chunks_exact(self.chroma) {
                out.extend_from_slice(&row[..self.width.div_ceil(2)]);
            }
        }
    }
}

/// Decodes a stream to consecutive I420 pictures without padding.
fn decode_stream(video: &Video, shape: &Header, tools: &[Tool]) -> Result<Vec<u8>> {
    let dir = private_dir()?;
    fs::write(dir.path().join("in.webm"), webm::write(video))?;
    let mut failure = anyhow!("no program to decode VP9");
    for tool in tools {
        let layout = match tool {
            Tool::Ffmpeg => Layout::tight(shape.width, shape.height),
            Tool::GStreamer => Layout::gstreamer(shape.width, shape.height),
        };
        let most = layout.length * (video.packets.len() + 1);
        // File names are relative so that nothing outside is ever parsed.
        let mut command = match tool {
            Tool::Ffmpeg => {
                let mut command = Command::new("ffmpeg");
                command
                    .args([
                        "-nostdin",
                        "-v",
                        "error",
                        "-protocol_whitelist",
                        "file,pipe",
                    ])
                    // Only the first picture was measured, and every later
                    // one can state a size of its own.
                    .args([
                        "-max_pixels",
                        &(MAX_INPUT_SIDE * MAX_INPUT_SIDE).to_string(),
                    ])
                    .args(["-f", "matroska", "-i", "in.webm", "-map", "0:v:0"])
                    .args(["-fps_mode", "passthrough", "-pix_fmt", "yuv420p"])
                    .args(["-f", "rawvideo", "pipe:1"]);
                command
            }
            Tool::GStreamer => {
                // It decodes pictures of any size, so its memory is bounded
                // from outside.
                let mut command = limited("gst-launch-1.0", DECODER_KILOBYTES);
                command
                    .args(["-q", "filesrc", "location=in.webm", "!", "matroskademux"])
                    .args(["!", "vp9dec", "!", "videoconvert"])
                    .args(["!", "video/x-raw,format=I420"])
                    .args(["!", "fdsink", "fd=1", "sync=false"]);
                command
            }
        };
        let result = run(
            command.current_dir(dir.path()),
            &[],
            most,
            CONVERSION_TIMEOUT,
        )
        .and_then(|pictures| {
            ensure!(
                !pictures.is_empty() && pictures.len() % layout.length == 0,
                "{tool:?} returned {} bytes, not whole pictures",
                pictures.len()
            );
            Ok(pictures)
        });
        match result {
            Ok(pictures) if *tool == Tool::Ffmpeg => return Ok(pictures),
            Ok(pictures) => {
                let mut out = Vec::with_capacity(pictures.len());
                for picture in pictures.chunks_exact(layout.length) {
                    layout.tighten(picture, &mut out);
                }
                return Ok(out);
            }
            Err(error) => {
                log::warn!("[convert] decoding with {tool:?}: {error:#}");
                failure = error;
            }
        }
    }
    Err(failure)
}

fn to_rgba(planes: &[u8], mask: Option<&[u8]>, layout: &Layout, shape: &Header) -> Vec<u8> {
    let (width, height) = (layout.width, layout.height);
    let (luma, chroma) = planes.split_at(width * height);
    let (blue, red) = chroma.split_at(chroma.len() / 2);
    let (kr, kb) = if shape.bt709 {
        (0.2126, 0.0722)
    } else {
        (0.299, 0.114)
    };
    let kg = 1.0 - kr - kb;
    let (offset, luma_gain, chroma_gain) = if shape.full_range {
        (0.0, 1.0, 1.0)
    } else {
        (16.0, 255.0 / 219.0, 255.0 / 224.0)
    };
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let at = y * width + x;
            let half = y / 2 * layout.chroma + x / 2;
            let l = (f32::from(luma[at]) - offset) * luma_gain;
            let b = (f32::from(blue[half]) - 128.0) * chroma_gain;
            let r = (f32::from(red[half]) - 128.0) * chroma_gain;
            let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
            let alpha = mask.map_or(255, |mask| mask[at]);
            if alpha == 0 {
                out.extend_from_slice(&[0; 4]);
                continue;
            }
            out.extend_from_slice(&[
                byte(l + 2.0 * (1.0 - kr) * r),
                byte(l - (2.0 * kb * (1.0 - kb) * b + 2.0 * kr * (1.0 - kr) * r) / kg),
                byte(l + 2.0 * (1.0 - kb) * b),
                alpha,
            ]);
        }
    }
    out
}

/// Encodes an animation as a Telegram video sticker.
pub fn encode(clip: &Clip, tools: &[Tool]) -> Result<Vec<u8>> {
    ensure!(
        !tools.is_empty(),
        "no program to encode VP9: install ffmpeg or gstreamer1.0-tools"
    );
    // Sides that are multiples of eight need no row padding in any program.
    let (width, height) = (
        clip.width.next_multiple_of(8).min(SIDE),
        clip.height.next_multiple_of(8).min(SIDE),
    );
    let total_ms = clip.total_ms.min(TELEGRAM_MAX_DURATION_MS);
    let fps = TELEGRAM_FPS as f64;
    let count = ((total_ms * fps / 1000.0 + 1e-6).floor() as usize).max(1);
    let total_ms = count as f64 * 1000.0 / fps;

    let mut color = Vec::with_capacity(count * width * height * 3 / 2);
    let mut alpha = Vec::with_capacity(color.capacity());
    for index in 0..count {
        let frame = &clip.frames[clip.index_at(index as f64 * 1000.0 / fps)];
        let frame = pad(frame, clip.width, clip.height, (width, height));
        to_i420(&frame, width, height, &mut color, &mut alpha);
    }

    let deadline = Instant::now() + CONVERSION_TIMEOUT;
    let mut failure = anyhow!("no program to encode VP9");
    'tools: for tool in tools {
        // Transparency is mostly flat: a small share is plenty.
        let mut bitrate = TARGET as f64 * 8.0 * 1000.0 / total_ms * 0.95;
        for _ in 0..6 {
            if Instant::now() >= deadline {
                failure = anyhow!("encoding takes too long");
                break;
            }
            let attempt =
                encode_stream(*tool, &color, width, height, bitrate * 0.8).and_then(|color| {
                    let alpha = encode_stream(*tool, &alpha, width, height, bitrate * 0.2)?;
                    join(color, alpha, count, width, height, total_ms)
                });
            match attempt {
                Ok(file) if file.len() <= TARGET => return Ok(file),
                Ok(file) => {
                    log::debug!(
                        "[convert] {tool:?} at {bitrate:.0} b/s: {} bytes",
                        file.len()
                    );
                    failure = anyhow!("the animation does not fit in a video sticker");
                    bitrate *= (TARGET as f64 / file.len() as f64 * 0.9).min(0.8);
                }
                Err(error) => {
                    log::warn!("[convert] encoding with {tool:?}: {error:#}");
                    failure = error;
                    continue 'tools;
                }
            }
        }
    }
    Err(failure)
}

/// Puts the two streams in one file.
fn join(
    color: Video,
    alpha: Video,
    count: usize,
    width: usize,
    height: usize,
    total_ms: f64,
) -> Result<Vec<u8>> {
    ensure!(
        color.packets.len() == count && alpha.packets.len() == count,
        "the encoder returned {} and {} frames of {count}",
        color.packets.len(),
        alpha.packets.len()
    );
    let packets = color
        .packets
        .into_iter()
        .zip(alpha.packets)
        .enumerate()
        .map(|(index, (color, alpha))| Packet {
            start_ms: index as f64 * 1000.0 / TELEGRAM_FPS as f64,
            // Playing can only start where both streams can.
            key: color.key && alpha.key,
            color: color.color,
            alpha: Some(alpha.color),
        })
        .collect();
    Ok(webm::write(&Video {
        width,
        height,
        packets,
        total_ms,
    }))
}

fn encode_stream(
    tool: Tool,
    pictures: &[u8],
    width: usize,
    height: usize,
    bitrate: f64,
) -> Result<Video> {
    let dir = private_dir()?;
    let threads = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let bitrate = bitrate as u64;
    // Both: the quality asked for unless it needs more than the bitrate, one
    // key frame, and no hidden frames, so each picture is one packet.
    let mut command = match tool {
        Tool::Ffmpeg => {
            let mut command = Command::new("ffmpeg");
            command
                .args(["-v", "error", "-f", "rawvideo", "-pix_fmt", "yuv420p"])
                .args(["-s", &format!("{width}x{height}")])
                .args(["-r", &TELEGRAM_FPS.to_string(), "-i", "pipe:0"])
                .args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p"])
                .args(["-crf", "18", "-b:v", &bitrate.to_string()])
                .args(["-deadline", "good", "-cpu-used", "4", "-row-mt", "1"])
                .args(["-auto-alt-ref", "0", "-g", "300"])
                .args(["-threads", &threads.to_string()])
                .args(["-f", "webm", "-y", "out.webm"]);
            command
        }
        Tool::GStreamer => {
            let mut command = Command::new("gst-launch-1.0");
            command
                .args(["-q", "fdsrc", "fd=0", "!", "rawvideoparse", "format=i420"])
                .arg(format!("width={width}"))
                .arg(format!("height={height}"))
                .arg(format!("framerate={TELEGRAM_FPS}/1"))
                .args(["!", "vp9enc", "end-usage=cq", "cq-level=18"])
                .arg(format!("target-bitrate={bitrate}"))
                .args(["deadline=1000000", "cpu-used=4", "row-mt=true"])
                .args(["auto-alt-ref=false", "keyframe-max-dist=300"])
                .arg(format!("threads={threads}"))
                .args(["!", "webmmux", "!", "filesink", "location=out.webm"]);
            command
        }
    };
    run(
        command.current_dir(dir.path()),
        pictures,
        1 << 16,
        CONVERSION_TIMEOUT,
    )?;
    webm::parse(&fs::read(dir.path().join("out.webm"))?)
}

/// Converts a picture to BT.601 4:2:0 and its transparency to the luma of a
/// second picture, each appended to its stream.
fn to_i420(rgba: &[u8], width: usize, height: usize, color: &mut Vec<u8>, alpha: &mut Vec<u8>) {
    let filled = fill_hidden(rgba, width, height);
    let mut luma = Vec::with_capacity(width * height);
    for p in filled.as_chunks::<4>().0 {
        let [r, g, b] = [p[0], p[1], p[2]].map(f32::from);
        let y = 16.0 + (0.299 * r + 0.587 * g + 0.114 * b) * 219.0 / 255.0;
        luma.push(y.round() as u8);
    }
    let (mut blue, mut red) = (Vec::new(), Vec::new());
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            // Visible pixels decide the colour the four share.
            let (mut sum, mut total) = ([0f32; 3], 0f32);
            for at in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)]
                .map(|(x, y)| (y.min(height - 1) * width + x.min(width - 1)) * 4)
            {
                let weight = f32::from(filled[at + 3]) + 0.01;
                for c in 0..3 {
                    sum[c] += f32::from(filled[at + c]) * weight;
                }
                total += weight;
            }
            let [r, g, b] = sum.map(|value| value / total);
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let gain = 224.0 / 255.0;
            blue.push((128.0 + (b - l) / 1.772 * gain).round() as u8);
            red.push((128.0 + (r - l) / 1.402 * gain).round() as u8);
        }
    }
    color.extend(luma);
    color.extend(blue);
    color.extend(red);
    alpha.extend(rgba.as_chunks::<4>().0.iter().map(|p| p[3]));
    alpha.resize(
        alpha.len() + 2 * width.div_ceil(2) * height.div_ceil(2),
        128,
    );
}

/// Gives the invisible pixels around an edge the colour of the visible ones,
/// so the edge does not turn dark once compressed. Works in blocks of 16.
fn fill_hidden(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    const BLOCK: usize = 16;
    let mut out = rgba.to_vec();
    for top in (0..height).step_by(BLOCK) {
        for left in (0..width).step_by(BLOCK) {
            let places = || {
                (top..(top + BLOCK).min(height))
                    .flat_map(move |y| (left..(left + BLOCK).min(width)).map(move |x| (y, x)))
                    .map(|(y, x)| (y * width + x) * 4)
            };
            let (mut sum, mut total) = ([0u32; 3], 0u32);
            for at in places() {
                let alpha = u32::from(rgba[at + 3]);
                for c in 0..3 {
                    sum[c] += u32::from(rgba[at + c]) * alpha;
                }
                total += alpha;
            }
            let mean = sum.map(|value| value.checked_div(total).unwrap_or(0) as u8);
            for at in places().filter(|at| rgba[at + 3] == 0) {
                out[at..at + 3].copy_from_slice(&mean);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_inter_frames_and_noise() {
        assert!(header(&[]).is_err());
        assert!(header(&[0x86, 0, 0x40, 0x92, 0x9c]).is_err());
        assert!(header(b"not a video frame").is_err());
    }

    #[test]
    fn a_limited_program_cannot_take_more_memory() {
        // A text doubled so many times: a megabyte fits, 256 do not.
        let double = |times: u32| {
            let script = format!("x=a; i=0; while [ $i -lt {times} ]; do x=$x$x; i=$((i+1)); done");
            run(
                limited("sh", 64 << 10).args(["-c", &script]),
                &[],
                1000,
                Duration::from_secs(60),
            )
        };
        double(20).unwrap();
        assert!(double(28).is_err());
    }

    #[test]
    fn removes_the_row_padding_of_gstreamer() {
        // 3x3: luma rows of 4 and 4 rows, chroma rows of 4 and 2 rows.
        let layout = Layout::gstreamer(3, 3);
        assert_eq!(layout.length, 32);
        let planes: Vec<u8> = (0..32).collect();
        let mut out = Vec::new();
        layout.tighten(&planes, &mut out);
        assert_eq!(out.len(), Layout::tight(3, 3).length);
        assert_eq!(
            out,
            [0, 1, 2, 4, 5, 6, 8, 9, 10, 16, 17, 20, 21, 24, 25, 28, 29]
        );
    }

    #[test]
    fn colours_survive_the_change_of_space() {
        let colours = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [250, 200, 40]];
        for [r, g, b] in colours {
            let rgba = [r, g, b, 255].repeat(16 * 16);
            let (mut color, mut alpha) = (Vec::new(), Vec::new());
            to_i420(&rgba, 16, 16, &mut color, &mut alpha);
            let layout = Layout::tight(16, 16);
            assert_eq!((color.len(), alpha.len()), (layout.length, layout.length));
            let shape = Header {
                width: 16,
                height: 16,
                bt709: false,
                full_range: false,
            };
            let back = to_rgba(&color, Some(&alpha), &layout, &shape);
            for (a, b) in back.iter().zip(&rgba) {
                assert!(a.abs_diff(*b) <= 3, "{a} {b}");
            }
        }
    }
}
