//! Picture decoding. WebP, the format of stickers, is decoded here so it
//! shows on systems without a WebP loader installed; everything else goes
//! through the toolkit.

use std::io::{BufReader, Read};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use image::AnimationDecoder;

/// Decoded pixels, plain RGBA, that can cross threads.
pub struct Pixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

pub struct Frame {
    pixels: Pixels,
    delay_ms: u32,
}

/// Longest side animated frames are kept at; they are shown smaller.
const FRAME_SIDE: u32 = 256;
/// Frames kept of one animation, to bound its memory.
const FRAME_LIMIT: usize = 120;

fn header(path: &str) -> Option<[u8; 21]> {
    let mut bytes = [0u8; 21];
    std::fs::File::open(path).ok()?.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn is_webp(path: &str) -> bool {
    header(path).is_some_and(|h| &h[..4] == b"RIFF" && &h[8..12] == b"WEBP")
}

/// An animated WebP declares it in the flags of its `VP8X` header.
pub fn is_animated(path: &str) -> bool {
    header(path).is_some_and(|h| &h[..4] == b"RIFF" && &h[8..12] == b"WEBP" && &h[12..16] == b"VP8X" && h[20] & 0x02 != 0)
}

fn shrink(picture: image::RgbaImage, max: u32) -> Pixels {
    let (w, h) = picture.dimensions();
    let picture = if max > 0 && (w > max || h > max) {
        let scale = (max as f32 / w as f32).min(max as f32 / h as f32);
        image::imageops::thumbnail(&picture, ((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1))
    } else {
        picture
    };
    Pixels { width: picture.width(), height: picture.height(), rgba: picture.into_raw() }
}

/// Decodes a WebP file, scaled down to `max` pixels on its longest side
/// (zero keeps its size). Safe to call off the main thread.
pub fn decode_webp(path: &str, max: u32) -> Option<Pixels> {
    let file = BufReader::new(std::fs::File::open(path).ok()?);
    let picture = image::load(file, image::ImageFormat::WebP).ok()?;
    Some(shrink(picture.into_rgba8(), max))
}

/// Decodes the frames of an animated WebP. Safe to call off the main thread.
pub fn decode_frames(path: &str) -> Option<Vec<Frame>> {
    let file = BufReader::new(std::fs::File::open(path).ok()?);
    let decoder = image::codecs::webp::WebPDecoder::new(file).ok()?;
    let mut frames = Vec::new();
    for frame in decoder.into_frames().take(FRAME_LIMIT) {
        let frame = frame.ok()?;
        let (numer, denom) = frame.delay().numer_denom_ms();
        let delay_ms = if denom == 0 { 100 } else { numer / denom };
        frames.push(Frame { pixels: shrink(frame.into_buffer(), FRAME_SIDE), delay_ms });
    }
    Some(frames)
}

pub fn texture(pixels: Pixels) -> gdk::Texture {
    let stride = pixels.width as usize * 4;
    let bytes = glib::Bytes::from_owned(pixels.rgba);
    gdk::MemoryTexture::new(pixels.width as i32, pixels.height as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, stride).upcast()
}

/// Loads a picture file of any supported format.
pub fn load(path: &str) -> Option<gdk::Texture> {
    if is_webp(path) {
        return decode_webp(path, 0).map(texture);
    }
    gdk::Texture::from_filename(path).ok()
}

/// Loads a small version of a sticker without blocking the interface.
pub async fn thumbnail(path: String, max: u32) -> Option<gdk::Texture> {
    let pixels = gio::spawn_blocking(move || {
        if is_webp(&path) {
            return decode_webp(&path, max);
        }
        None
    })
    .await
    .ok()??;
    Some(texture(pixels))
}

fn next_frame(picture: glib::WeakRef<gtk::Picture>, frames: Rc<Vec<(gdk::Texture, u32)>>, index: usize) {
    // Browsers treat very short delays as a tenth of a second; so do we.
    let delay = if frames[index].1 < 20 { 100 } else { frames[index].1 };
    glib::timeout_add_local_once(Duration::from_millis(delay as u64), move || {
        // The animation ends with its picture.
        let Some(shown) = picture.upgrade() else { return };
        if !shown.is_mapped() {
            // Off screen: nothing to draw, look again later.
            let frames_again = frames.clone();
            glib::timeout_add_local_once(Duration::from_millis(400), move || next_frame(picture, frames_again, index));
            return;
        }
        let next = (index + 1) % frames.len();
        shown.set_paintable(Some(&frames[next].0));
        next_frame(picture, frames, next);
    });
}

/// Plays an animated WebP in a picture that already shows its first frame.
pub fn animate(picture: &gtk::Picture, path: &str) {
    if !is_animated(path) {
        return;
    }
    let path = path.to_string();
    let weak = picture.downgrade();
    glib::spawn_future_local(async move {
        let Ok(Some(frames)) = gio::spawn_blocking(move || decode_frames(&path)).await else { return };
        if frames.len() < 2 {
            return;
        }
        let frames: Vec<(gdk::Texture, u32)> = frames.into_iter().map(|f| (texture(f.pixels), f.delay_ms)).collect();
        next_frame(weak, Rc::new(frames), 0);
    });
}
