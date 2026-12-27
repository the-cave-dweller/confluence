//! Conversion of animated stickers between the formats networks use, so a
//! sticker of one network can be sent on, and kept in, another:
//!
//! - Telegram: Lottie (`.tgs`, gzip-compressed JSON) and video (`.webm`,
//!   VP9 with transparency).
//! - WhatsApp and Matrix: animated WebP.
//!
//! [`voice`] does the same for voice notes and audio files. [`helper`] draws
//! Lottie in a process of its own, which can be stopped.
//!
//! Every function here blocks while it works, for seconds on a phone: call
//! them from a blocking task, never from an async one.

mod frames;
pub mod helper;
mod lottie;
mod process;
#[cfg(test)]
mod tests;
pub mod voice;
mod vp9;
mod webm;
mod webp;

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

use helper::Picture;
pub use vp9::{TELEGRAM_BYTES, TELEGRAM_FPS, TELEGRAM_MAX_DURATION_MS};
pub use webp::{
    WHATSAPP_ANIMATED_BYTES, WHATSAPP_MAX_DURATION_MS, WHATSAPP_MIN_FRAME_MS, WHATSAPP_STILL_BYTES,
};

/// Larger files are no stickers.
const MAX_INPUT: u64 = 8 << 20;
/// No sticker plays for longer; the rest is cut.
const MAX_DURATION_MS: f64 = WHATSAPP_MAX_DURATION_MS;
/// Each decoded frame takes a megabyte: long animations get fewer frames per
/// second instead of more memory.
const MAX_FRAMES: usize = 120;
/// Limit for each stage of a conversion and for each program it runs.
const CONVERSION_TIMEOUT: Duration = Duration::from_secs(120);

/// Which conversions work on this machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Capabilities {
    /// `.tgs` to WebP. Built in, always there.
    pub lottie_to_webp: bool,
    /// Video stickers to WebP: needs a program that decodes VP9.
    pub webm_to_webp: bool,
    /// WebP to video stickers: needs a program that encodes VP9.
    pub webp_to_webm: bool,
}

/// Tells which conversions work. The first call runs a few short programs to
/// find out, the rest are free; a program installed later is seen after a
/// restart.
pub fn capabilities() -> Capabilities {
    let tools = vp9::tools();
    Capabilities {
        lottie_to_webp: true,
        webm_to_webp: !tools.decode.is_empty(),
        webp_to_webm: !tools.encode.is_empty(),
    }
}

/// One conversion at a time: each takes over a hundred megabytes and every
/// core, too much for a phone to do twice.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(file: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(file)
        .and_then(|file| file.take(MAX_INPUT + 1).read_to_end(&mut bytes))
        .with_context(|| format!("reading {}", file.display()))?;
    ensure!(!bytes.is_empty(), "the file is empty");
    ensure!(
        bytes.len() as u64 <= MAX_INPUT,
        "the file is too large for a sticker"
    );
    Ok(bytes)
}

/// Fit one library WebP to an Android sticker pack. Never turn an animated
/// selection into a still without the user's knowledge. Preserve compatible
/// bytes, including the original frame timing, whenever possible.
pub fn pack_webp(bytes: &[u8], animated: bool) -> Result<Vec<u8>> {
    use frames::{SIDE, pad};
    use image::{ImageDecoder, codecs::webp::WebPDecoder};
    ensure!(bytes.len() as u64 <= MAX_INPUT, "Sticker too large");
    let decoder = WebPDecoder::new(std::io::Cursor::new(bytes))?;
    ensure!(decoder.has_animation() == animated, "Sticker type changed");
    let square = decoder.dimensions() == (SIDE as u32, SIDE as u32);
    let limit = if animated {
        WHATSAPP_ANIMATED_BYTES
    } else {
        WHATSAPP_STILL_BYTES
    };
    // Walk RIFF chunk boundaries without decoding every frame into memory.
    let mut offset = 12usize;
    let mut total = 0u64;
    let mut timing_ok = true;
    let mut frame_count = 0;
    while offset + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into()?) as usize;
        let end = offset + 8 + size;
        ensure!(end <= bytes.len(), "Invalid WebP chunk");
        if &bytes[offset..offset + 4] == b"ANMF" {
            ensure!(size >= 16, "Invalid WebP frame");
            let p = &bytes[offset + 20..offset + 23];
            let ms = u32::from_le_bytes([p[0], p[1], p[2], 0]);
            timing_ok &= ms >= WHATSAPP_MIN_FRAME_MS as u32;
            total += u64::from(ms);
            frame_count += 1;
        }
        offset = end + (size & 1);
    }
    ensure!(
        !animated || (frame_count > 1 && total <= WHATSAPP_MAX_DURATION_MS as u64),
        "Invalid animation duration"
    );
    if square && bytes.len() <= limit && timing_ok {
        return Ok(bytes.to_vec());
    }
    let _turn = turn();
    let mut clip = webp::decode(bytes, 12.0, WHATSAPP_MAX_DURATION_MS)?;
    if (clip.width, clip.height) != (SIDE, SIDE) {
        for frame in &mut clip.frames {
            *frame = pad(frame, clip.width, clip.height, (SIDE, SIDE));
        }
        clip.width = SIDE;
        clip.height = SIDE;
    }
    let out = webp::animate(&clip)?;
    let result = WebPDecoder::new(std::io::Cursor::new(&out))?;
    ensure!(
        out.len() <= limit && result.has_animation() == animated,
        "Cannot preserve sticker type"
    );
    Ok(out)
}

/// The animated formats that are converted to WebP.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Animated {
    /// Telegram's `.tgs`: Lottie JSON, gzip-compressed or plain.
    Lottie,
    /// Telegram's video stickers: WebM, VP9, with or without transparency.
    Webm,
}

/// Converts an animated sticker to an animated WebP that WhatsApp accepts
/// as a sticker: 512x512 with transparent padding and within its size
/// limit for animated stickers.
pub fn to_webp(file: &Path, kind: Animated) -> Result<Vec<u8>> {
    let bytes = read(file)?;
    let _turn = turn();
    let started = Instant::now();
    if kind == Animated::Lottie
        && let Some(drawn) = helper::draw(&bytes, Picture::Animated)
    {
        let webp = drawn?;
        log::info!(
            "[convert] {kind:?} to WebP with {}: {} bytes in {:?}",
            helper::NAME,
            webp.len(),
            started.elapsed()
        );
        return Ok(webp);
    }
    animated_here(&bytes, kind)
}

/// [`to_webp`] without the drawing program.
fn animated_here(bytes: &[u8], kind: Animated) -> Result<Vec<u8>> {
    let started = Instant::now();
    let clip = match kind {
        Animated::Lottie => lottie::render(bytes, 30.0)?,
        Animated::Webm => vp9::decode(bytes, false, &vp9::tools().decode)?,
    };
    let webp = webp::animate(&clip)?;
    log::info!(
        "[convert] {kind:?} to WebP: {} frames, {:.0} ms, {} bytes in {:?}",
        clip.frames.len(),
        clip.total_ms,
        webp.len(),
        started.elapsed()
    );
    Ok(webp)
}

/// The first frame of an animated sticker as a still 512x512 WebP, for
/// when the animation itself cannot be converted.
pub fn still(file: &Path, kind: Animated) -> Result<Vec<u8>> {
    let bytes = read(file)?;
    let _turn = turn();
    if kind == Animated::Lottie
        && let Some(drawn) = helper::draw(&bytes, Picture::Still)
    {
        return drawn;
    }
    still_here(&bytes, kind)
}

/// [`still`] without the drawing program.
fn still_here(bytes: &[u8], kind: Animated) -> Result<Vec<u8>> {
    match kind {
        Animated::Lottie => webp::still(&lottie::first_frame(bytes)?),
        Animated::Webm => {
            let clip = vp9::decode(bytes, true, &vp9::tools().decode)?;
            webp::still(&clip.frames[clip.first_visible()])
        }
    }
}

/// Converts an animated WebP to a Telegram video sticker: WebM, VP9 with
/// transparency, one side of 512 pixels, at most three seconds and within
/// Telegram's size limit.
pub fn webp_to_webm(file: &Path) -> Result<Vec<u8>> {
    let bytes = read(file)?;
    let _turn = turn();
    let started = Instant::now();
    let clip = webp::decode(&bytes, TELEGRAM_FPS as f64, TELEGRAM_MAX_DURATION_MS)?;
    let webm = vp9::encode(&clip, &vp9::tools().encode)?;
    log::info!(
        "[convert] WebP to WebM: {} frames, {:.0} ms, {} bytes in {:?}",
        clip.frames.len(),
        clip.total_ms,
        webm.len(),
        started.elapsed()
    );
    Ok(webm)
}
