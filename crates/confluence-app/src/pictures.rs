//! Picture decoding. WebP, the format of stickers, is decoded here so it
//! shows on systems without a WebP loader installed, and so are the frames of
//! a GIF; everything else goes through the toolkit.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};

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

/// Longest side the frames of a sticker are kept at; they are shown smaller.
pub const FRAME_SIDE: u32 = 192;
/// Frames kept of one animation, and bytes they take together, to bound its
/// memory.
const FRAME_LIMIT: usize = 120;
const FRAME_BYTES: usize = 48 << 20;

fn header(path: &str) -> Option<[u8; 21]> {
    let mut bytes = [0u8; 21];
    std::fs::File::open(path).ok()?.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn is_webp(path: &str) -> bool {
    header(path).is_some_and(|h| &h[..4] == b"RIFF" && &h[8..12] == b"WEBP")
}

fn is_gif(header: &[u8; 21]) -> bool {
    &header[..4] == b"GIF8"
}

/// An animated WebP declares it in the flags of its `VP8X` header. A GIF
/// does not: it is taken for one until its frames are counted.
pub fn is_animated(path: &str) -> bool {
    header(path).is_some_and(|h| {
        is_gif(&h) || &h[..4] == b"RIFF" && &h[8..12] == b"WEBP" && &h[12..16] == b"VP8X" && h[20] & 0x02 != 0
    })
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

/// Decodes the frames of an animated WebP or GIF, at most `side` pixels long
/// on their longest side. Safe to call off the main thread.
pub fn decode_frames(path: &str, side: u32) -> Option<Vec<Frame>> {
    let file = BufReader::new(std::fs::File::open(path).ok()?);
    let decoded = if is_gif(&header(path)?) {
        image::codecs::gif::GifDecoder::new(file).ok()?.into_frames()
    } else {
        image::codecs::webp::WebPDecoder::new(file).ok()?.into_frames()
    };
    let mut frames = Vec::new();
    let mut bytes = 0;
    for frame in decoded.take(FRAME_LIMIT) {
        let frame = frame.ok()?;
        let (numer, denom) = frame.delay().numer_denom_ms();
        let delay_ms = if denom == 0 { 100 } else { numer / denom };
        let pixels = shrink(frame.into_buffer(), side);
        bytes += pixels.rgba.len();
        frames.push(Frame { pixels, delay_ms });
        if bytes >= FRAME_BYTES {
            break;
        }
    }
    Some(frames)
}

pub fn texture(pixels: Pixels) -> gdk::Texture {
    let stride = pixels.width as usize * 4;
    let bytes = glib::Bytes::from_owned(pixels.rgba);
    gdk::MemoryTexture::new(pixels.width as i32, pixels.height as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, stride).upcast()
}

/// A decoded frame as the toolkit wants it, and how long it stays.
pub fn frame_texture(frame: Frame) -> (gdk::Texture, u32) {
    (texture(frame.pixels), frame.delay_ms)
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

/// A picture made small enough for its place, and the size of the original.
#[derive(Clone)]
pub struct Fitted {
    pub texture: gdk::Texture,
    pub width: u32,
    pub height: u32,
}

struct Kept {
    texture: glib::WeakRef<gdk::Texture>,
    width: u32,
    height: u32,
}

thread_local! {
    /// Pictures on show, by path and longest side: a bubble that is made
    /// again takes over the picture of the one before at once.
    static KEPT: RefCell<HashMap<(String, u32), Kept>> = RefCell::default();
    /// Files that say they are pictures and cannot be drawn.
    static REFUSED: RefCell<HashSet<String>> = RefCell::default();
}

/// Notes that a file cannot be drawn.
pub fn refuse(path: &str) {
    REFUSED.with_borrow_mut(|all| all.insert(path.to_string()));
}

pub fn is_refused(path: &str) -> bool {
    REFUSED.with_borrow(|all| all.contains(path))
}

/// A picture that is on show somewhere already at this size.
pub fn kept(path: &str, side: u32) -> Option<Fitted> {
    KEPT.with_borrow(|kept| {
        let k = kept.get(&(path.to_string(), side))?;
        Some(Fitted { texture: k.texture.upgrade()?, width: k.width, height: k.height })
    })
}

/// Loads a picture without blocking the interface, no longer than `side` on
/// its longest side: a photo at its full size takes some 50 MB.
pub async fn fitted(path: &str, side: u32) -> Option<Fitted> {
    let file = path.to_string();
    let decoded = gio::spawn_blocking(move || {
        if is_webp(&file) {
            let picture = image::load(BufReader::new(std::fs::File::open(&file).ok()?), image::ImageFormat::WebP).ok()?;
            let (width, height) = (picture.width(), picture.height());
            return Some((texture(shrink(picture.into_rgba8(), side)), width, height));
        }
        let whole = gdk::Texture::from_filename(&file).ok()?;
        let (width, height) = (whole.width() as u32, whole.height() as u32);
        if width.max(height) <= side {
            return Some((whole, width, height));
        }
        let mut downloader = gdk::TextureDownloader::new(&whole);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        // Rows of this format have no room between them.
        if stride != width as usize * 4 {
            return Some((whole, width, height));
        }
        let picture = image::RgbaImage::from_raw(width, height, bytes.to_vec())?;
        Some((texture(shrink(picture, side)), width, height))
    });
    let (texture, width, height) = decoded.await.ok()??;
    let kept = Kept { texture: texture.downgrade(), width, height };
    KEPT.with_borrow_mut(|all| {
        all.retain(|_, k| k.texture.upgrade().is_some());
        all.insert((path.to_string(), side), kept);
    });
    Some(Fitted { texture, width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frames_of_a_gif_are_read_and_kept_small() {
        let path = std::env::temp_dir().join(format!("confluence-pictures-{}.gif", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(file);
        for shade in [40u8, 200] {
            let picture = image::RgbaImage::from_pixel(64, 32, image::Rgba([shade, shade, shade, 255]));
            encoder.encode_frame(image::Frame::new(picture)).unwrap();
        }
        drop(encoder);
        let name = path.to_str().unwrap();
        assert!(is_animated(name));
        let frames = decode_frames(name, 16).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].pixels.width, frames[0].pixels.height), (16, 8));
        std::fs::remove_file(&path).unwrap();
        assert!(!is_animated(name));
        assert!(decode_frames(name, 16).is_none());
    }
}
