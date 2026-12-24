//! Sending and fetching files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use image::metadata::Orientation;
use image::{ImageDecoder, ImageFormat};
use confluence_core::model::*;
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message, image_message,
    video_message,
};
use whatsapp_rust::prelude::*;
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::download::{Downloadable, MediaType};
use whatsapp_rust::waproto::codec;
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest, MessageRef};

use crate::jid;
use crate::shared::{Shared, message_file};
use crate::stickers;

/// Longest side of the preview sent inside a picture message.
const THUMBNAIL_SIDE: u32 = 96;
/// WhatsApp refuses anything larger, and the upload is held in memory.
const MAX_UPLOAD: u64 = 200 * 1024 * 1024;

fn downloadable(m: &wa::Message) -> Option<&dyn Downloadable> {
    let base = m.get_base_message();
    if let Some(x) = base.image_message.as_option() {
        return Some(x);
    }
    if let Some(x) = base.video_message.as_option().or(base.ptv_message.as_option()) {
        return Some(x);
    }
    if let Some(x) = base.audio_message.as_option() {
        return Some(x);
    }
    if let Some(x) = base.document_message.as_option() {
        return Some(x);
    }
    if let Some(x) = base.sticker_pack_message.as_option() {
        return Some(x);
    }
    base.sticker_message.as_option().map(|x| x as &dyn Downloadable)
}

fn set_direct_path(m: &mut wa::Message, path: &str) {
    macro_rules! set {
        ($($field:ident),*) => {$(
            if let Some(x) = m.$field.as_option_mut() {
                x.direct_path = Some(path.to_string());
                x.url = None;
            }
        )*};
    }
    set!(image_message, video_message, ptv_message, audio_message, document_message, sticker_message);
}

/// File extension for a type, preferring the one the sender used.
fn extension(mime: &str, file_name: Option<&str>) -> String {
    let given = file_name.and_then(|n| Path::new(n).extension()).and_then(|e| e.to_str());
    if let Some(e) = given.filter(|e| e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric())) {
        return e.to_ascii_lowercase();
    }
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        stickers::LOTTIE => "was",
        "video/mp4" => "mp4",
        "video/3gpp" => "3gp",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/aac" => "m4a",
        "application/pdf" => "pdf",
        _ => "bin",
    }
    .into()
}

pub fn guess_mime(path: &Path, kind: MediaKind) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match (ext.as_str(), kind) {
        (_, MediaKind::Voice) => "audio/ogg; codecs=opus",
        ("jpg" | "jpeg", _) => "image/jpeg",
        ("png", _) => "image/png",
        ("webp", _) => "image/webp",
        ("gif", _) => "image/gif",
        ("mp4" | "m4v", _) => "video/mp4",
        ("3gp", _) => "video/3gpp",
        ("webm", _) => "video/webm",
        ("mkv", _) => "video/x-matroska",
        ("ogg" | "opus" | "oga", _) => "audio/ogg; codecs=opus",
        ("mp3", _) => "audio/mpeg",
        ("m4a" | "aac", _) => "audio/mp4",
        ("wav", _) => "audio/wav",
        ("pdf", _) => "application/pdf",
        ("txt", _) => "text/plain",
        ("zip", _) => "application/zip",
        ("vcf", _) => "text/vcard",
        (_, MediaKind::Image) => "image/jpeg",
        (_, MediaKind::Video) => "video/mp4",
        (_, MediaKind::Audio) => "audio/mpeg",
        (_, MediaKind::Sticker) => "image/webp",
        _ => "application/octet-stream",
    }
}

/// A picture ready to upload.
struct Picture {
    bytes: Vec<u8>,
    mime: &'static str,
    width: u32,
    height: u32,
    thumbnail: Vec<u8>,
}

/// Reads a picture, converting what WhatsApp does not show inline to JPEG.
/// What goes out is the picture alone, without the notes a camera or an
/// editor leaves in the file: place, date, device, comments, previews.
/// `None` when it is in a format we cannot read.
fn prepare_picture(bytes: Vec<u8>) -> Option<Picture> {
    let format = image::guess_format(&bytes).ok()?;
    let orientation = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
        .into_decoder()
        .and_then(|mut d| d.orientation())
        .unwrap_or(Orientation::NoTransforms);
    let mut picture = image::load_from_memory_with_format(&bytes, format).ok()?;
    // Which side is up is one of those notes, so the picture is turned here.
    picture.apply_orientation(orientation);
    let jpeg = |i: &image::DynamicImage| {
        let mut out = std::io::Cursor::new(Vec::new());
        i.to_rgb8().write_to(&mut out, ImageFormat::Jpeg).ok()?;
        Some(out.into_inner())
    };
    let thumbnail = jpeg(&picture.thumbnail(THUMBNAIL_SIDE, THUMBNAIL_SIDE))?;
    let (width, height) = (picture.width(), picture.height());
    // A picture that needed no turning keeps its own encoding.
    let kept = match format {
        _ if orientation != Orientation::NoTransforms => None,
        ImageFormat::Jpeg => strip_jpeg(&bytes),
        ImageFormat::Png => strip_png(&bytes),
        _ => None,
    };
    let (bytes, mime) = match (format, kept) {
        (ImageFormat::Png, Some(bytes)) => (bytes, "image/png"),
        (ImageFormat::Png, None) => {
            let mut out = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut out, ImageFormat::Png).ok()?;
            (out.into_inner(), "image/png")
        }
        (_, Some(bytes)) => (bytes, "image/jpeg"),
        (_, None) => (jpeg(&picture)?, "image/jpeg"),
    };
    Some(Picture { bytes, mime, width, height, thumbnail })
}

/// A JPEG with only the segments that draw it. Everything else an application
/// or a camera adds (Exif, XMP, IPTC, comments, previews) is left out, and so
/// is whatever follows the end of the picture, such as a second picture or a
/// short video. `None` when the file is not laid out as expected.
fn strip_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(bytes.get(..2).filter(|start| *start == [0xFF, 0xD8])?);
    let mut at = 2;
    loop {
        let marker = match bytes.get(at..at + 2)? {
            // Padding before a marker.
            [0xFF, 0xFF] => {
                at += 1;
                continue;
            }
            [0xFF, marker] => *marker,
            _ => return None,
        };
        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            return Some(out);
        }
        let length = usize::from(u16::from_be_bytes(bytes.get(at + 2..at + 4)?.try_into().ok()?));
        let segment = bytes.get(at..at + 2 + length).filter(|_| length >= 2)?;
        let keep = match marker {
            // The JFIF header, the colour profile and Adobe's colour model.
            0xE0 => segment[4..].starts_with(b"JFIF\0"),
            0xE2 => segment[4..].starts_with(b"ICC_PROFILE\0"),
            0xEE => true,
            // Any other application segment, and comments.
            0xE1..=0xEF | 0xFE => false,
            // These have no length and do not belong between segments.
            0x00 | 0x01 | 0xD0..=0xD8 => return None,
            _ => true,
        };
        if keep {
            out.extend_from_slice(segment);
        }
        at += segment.len();
        if marker == 0xDA {
            // A scan has no length: it runs up to the next marker. Inside it
            // FF 00 is data and FF D0 to FF D7 are restart points.
            let start = at;
            loop {
                at += bytes.get(at..)?.iter().position(|b| *b == 0xFF)?;
                match *bytes.get(at + 1)? {
                    0x00 | 0xD0..=0xD7 => at += 2,
                    0xFF => at += 1,
                    _ => break,
                }
            }
            out.extend_from_slice(&bytes[start..at]);
        }
    }
}

/// The chunks of a PNG that draw it: pixels, palette, transparency, colour
/// and animation.
const PNG_DRAWING: [&[u8]; 16] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP", b"sBIT", b"pHYs",
    b"bKGD", b"acTL", b"fcTL", b"fdAT",
];

/// A PNG with only the chunks that draw it: no texts, dates or camera data,
/// and nothing after its end. `None` when the file is not laid out as
/// expected.
fn strip_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = bytes.get(..8)?.to_vec();
    let mut at = 8;
    loop {
        let length = u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize;
        // Length, kind, data and checksum.
        let chunk = bytes.get(at..at.checked_add(length)?.checked_add(12)?)?;
        let kind = &chunk[4..8];
        if PNG_DRAWING.contains(&kind) {
            out.extend_from_slice(chunk);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        at += chunk.len();
    }
}

/// Uploads a file and builds the message that carries it.
pub async fn outgoing(client: &Client, media: &OutgoingMedia) -> Result<wa::Message> {
    let path = PathBuf::from(&media.path);
    let size = tokio::fs::metadata(&path).await.with_context(|| media.path.clone())?.len();
    if size > MAX_UPLOAD {
        bail!("the file is too large to send ({} MB)", size / 1024 / 1024);
    }
    let bytes = tokio::fs::read(&path).await.with_context(|| media.path.clone())?;
    let mime = media.mime.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| guess_mime(&path, media.kind).into());
    let caption = media.caption.clone().filter(|c| !c.is_empty());
    let seconds = media.duration_ms.map(|ms| ms.div_ceil(1000) as u32);
    let upload = |bytes: Vec<u8>, kind: MediaType| client.upload(bytes, kind, UploadOptions::default());

    match media.kind {
        MediaKind::Image => {
            let source = bytes.clone();
            if let Some(p) = tokio::task::spawn_blocking(move || prepare_picture(source)).await? {
                let mut options = ImageOptions::default().with_mimetype(p.mime).with_jpeg_thumbnail(p.thumbnail);
                if let Some(c) = caption {
                    options = options.with_caption(c);
                }
                let mut m = image_message(upload(p.bytes, MediaType::Image).await?, options);
                if let Some(i) = m.image_message.as_option_mut() {
                    (i.width, i.height) = (Some(p.width), Some(p.height));
                }
                return Ok(m);
            }
            // Falls through: a picture nobody could show still arrives as a file.
        }
        MediaKind::Video => {
            let mut options = VideoOptions::default().with_mimetype(mime);
            if let Some(c) = caption {
                options = options.with_caption(c);
            }
            if let Some(s) = seconds {
                options = options.with_duration_seconds(s);
            }
            return Ok(video_message(upload(bytes, MediaType::Video).await?, options));
        }
        MediaKind::Voice | MediaKind::Audio => {
            let voice = media.kind == MediaKind::Voice;
            // Phones play a voice note only when the type names the codec.
            let mime = if voice { "audio/ogg; codecs=opus".into() } else { mime };
            let mut options = AudioOptions::default().with_mimetype(mime).with_ptt(voice);
            if let Some(s) = seconds {
                options = options.with_duration_seconds(s);
            }
            if voice && !media.waveform.is_empty() {
                options = options.with_waveform(crate::convert::waveform(&media.waveform));
            }
            return Ok(audio_message(upload(bytes, MediaType::Audio).await?, options));
        }
        MediaKind::Sticker => {
            return sticker(client, bytes).await;
        }
        MediaKind::File => {}
    }

    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let mut options = DocumentOptions::default().with_mimetype(mime).with_file_name(name.clone()).with_title(name);
    if let Some(c) = media.caption.clone().filter(|c| !c.is_empty()) {
        options = options.with_caption(c);
    }
    Ok(document_message(upload(bytes, MediaType::Document).await?, options))
}

/// Uploads a sticker and builds its message, without sending it.
pub async fn sticker(client: &Client, bytes: Vec<u8>) -> Result<wa::Message> {
    let (bytes, info) = tokio::task::spawn_blocking(move || stickers::prepare(bytes)).await??;
    let uploaded = client.upload(bytes, MediaType::Sticker, UploadOptions::default()).await?;
    // There is no builder for stickers; a picture has the same fields.
    let mut m = image_message(uploaded, ImageOptions::default());
    let i = m.image_message.take().context("no upload")?;
    let mut s = wa::message::StickerMessage::default();
    s.url = i.url;
    s.direct_path = i.direct_path;
    s.media_key = i.media_key;
    s.media_key_timestamp = i.media_key_timestamp;
    s.file_sha256 = i.file_sha256;
    s.file_enc_sha256 = i.file_enc_sha256;
    s.file_length = i.file_length;
    s.mimetype = Some("image/webp".into());
    (s.width, s.height) = (Some(info.width), Some(info.height));
    s.is_animated = Some(info.animated);
    let mut m = wa::Message::default();
    m.sticker_message = MessageField::some(s);
    Ok(m)
}

/// Downloads a message's media and returns its local path.
pub async fn fetch(shared: &Shared, chat: &str, id: &str) -> Result<String> {
    let stored = shared.host.get_message(&shared.account, chat, id).context("no such message")?;
    let Content::Media(info) = &stored.content else { bail!("the message has no media") };
    if let Some(path) = info.path.clone().filter(|p| Path::new(p).exists()) {
        return Ok(path);
    }
    let entry = shared.store.entry(chat, id)?.context("no such message")?;
    let proto = entry.proto.as_ref().context("the keys of this file are gone")?;
    let mut message = codec::message_decode(proto).map_err(|e| anyhow!("stored message: {e}"))?;
    let name = format!("{}.{}", message_file(chat, id), extension(&info.mime, info.file_name.as_deref()));
    let path = shared.media_dir().join(name);

    let sticker = stickers::from_message(&message, 0);
    // The same few stickers come up again and again.
    let copy = sticker.as_ref().and_then(|s| shared.store.sticker(&s.hash).ok().flatten()).and_then(|s| s.path);
    if let Some(copy) = copy.filter(|c| Path::new(c).exists()) {
        // Copying a file onto itself would empty it.
        if Path::new(&copy) != path {
            tokio::fs::copy(&copy, &path).await?;
        }
        return Ok(set_path(shared, chat, id, &path));
    }

    let client = shared.online()?;
    if let Err(first) = download(&client, &message, &path).await {
        // The server drops files after some weeks; the phone can upload again.
        log::info!("[whatsapp] asking the phone for a file again: {first:#}");
        let wire = jid::parse(&entry.wire_chat).context("bad chat address")?;
        let sender = jid::parse(&entry.sender);
        let key: [u8; 32] = downloadable(&message)
            .and_then(|d| d.media_key())
            .and_then(|k| k.try_into().ok())
            .ok_or(first)?;
        let target = MessageRef::new(&wire, MessageId::new(id)?, sender.as_ref(), entry.from_me)?;
        let request = MediaReuploadRequest { target, media_key: &key };
        match client.media_reupload().request(&request).await {
            Ok(MediaRetryResult::Success { direct_path, .. }) => set_direct_path(&mut message, &direct_path),
            _ => bail!("the file is no longer available"),
        }
        download(&client, &message, &path).await?;
        shared.store.set_proto(chat, id, &codec::message_to_vec(&message))?;
    }

    if sticker.is_some()
        && let Some(sticker) = stickers::from_message(&message, 0)
    {
        // Its keys are needed if the user makes it a favourite.
        shared.note_sticker(stickers::Record { path: Some(path.to_string_lossy().into_owned()), ..sticker });
    }
    Ok(set_path(shared, chat, id, &path))
}

/// Records where a message's file is.
fn set_path(shared: &Shared, chat: &str, id: &str, path: &Path) -> String {
    let path = path.to_string_lossy().into_owned();
    // Read again: the message may have changed during the download.
    if let Some(mut m) = shared.host.get_message(&shared.account, chat, id)
        && let Content::Media(info) = &mut m.content
    {
        info.path = Some(path.clone());
        shared.host.upsert_message(m, false);
    }
    path
}

pub async fn download(client: &Client, message: &wa::Message, path: &Path) -> Result<()> {
    let source = downloadable(message).context("the message has no media")?;
    // Written aside so that a cut download never looks like a finished one.
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let file = std::fs::File::create(&part)?;
    match client.download_to_writer(source, file, Default::default()).await {
        Ok(_) => Ok(tokio::fs::rename(&part, path).await?),
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension("image/jpeg", None), "jpg");
        assert_eq!(extension("application/x-odd", Some("notes.TXT")), "txt");
        assert_eq!(extension("application/pdf", Some("no extension")), "pdf");
        assert_eq!(extension("application/x-odd", Some("a.b/../c")), "bin");
        assert_eq!(extension("image/webp", None), "webp");
        assert_eq!(extension("application/was", None), "was");
    }

    #[test]
    fn mimes() {
        assert_eq!(guess_mime(Path::new("/a/b.PNG"), MediaKind::Image), "image/png");
        assert_eq!(guess_mime(Path::new("/a/voice"), MediaKind::Voice), "audio/ogg; codecs=opus");
        assert_eq!(guess_mime(Path::new("/a/b"), MediaKind::File), "application/octet-stream");
    }

    #[test]
    fn pictures_get_a_small_jpeg_preview() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(400, 200).write_to(&mut png, ImageFormat::Png).unwrap();
        let p = prepare_picture(png.into_inner()).unwrap();
        assert_eq!((p.width, p.height, p.mime), (400, 200, "image/png"));
        let t = image::load_from_memory_with_format(&p.thumbnail, ImageFormat::Jpeg).unwrap();
        assert_eq!((t.width(), t.height()), (96, 48));
        assert!(prepare_picture(b"not a picture".to_vec()).is_none());
    }

    #[test]
    fn webp_and_gif_go_out_as_jpeg() {
        let mut gif = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(8, 8).write_to(&mut gif, ImageFormat::Gif).unwrap();
        let p = prepare_picture(gif.into_inner()).unwrap();
        assert_eq!(p.mime, "image/jpeg");
        assert_eq!(image::guess_format(&p.bytes).unwrap(), ImageFormat::Jpeg);
    }

    /// A JPEG segment with its length.
    fn segment(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, marker];
        s.extend_from_slice(&(data.len() as u16 + 2).to_be_bytes());
        s.extend_from_slice(data);
        s
    }

    /// Exif holding the side that is up, followed by `more`.
    fn exif(orientation: u8, more: &[u8]) -> Vec<u8> {
        let mut e = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
        e.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0]);
        e.extend_from_slice(more);
        segment(0xE1, &e)
    }

    fn encoded(picture: &image::RgbImage, format: ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn contains(bytes: &[u8], what: &[u8]) -> bool {
        bytes.windows(what.len()).any(|w| w == what)
    }

    #[test]
    fn a_photo_goes_out_without_the_notes_of_the_camera() {
        let clean = encoded(&image::RgbImage::new(16, 8), ImageFormat::Jpeg);
        // The same picture as a phone leaves it.
        let mut taken = clean[..2].to_vec();
        taken.extend(exif(1, b"GPS 40.4168 -3.7038"));
        taken.extend(segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta/>"));
        taken.extend(segment(0xE2, b"MPF\0II*\0"));
        taken.extend(segment(0xED, b"Photoshop 3.0\0caption"));
        taken.extend(segment(0xFE, b"at home"));
        taken.extend_from_slice(&clean[2..]);
        taken.extend_from_slice(b"a short video");
        assert!(image::load_from_memory_with_format(&taken, ImageFormat::Jpeg).is_ok());
        let p = prepare_picture(taken).unwrap();
        assert_eq!((p.width, p.height, p.mime), (16, 8, "image/jpeg"));
        // The picture itself is untouched.
        assert!(p.bytes == clean);

        // What draws the picture stays, also when the scan holds markers.
        let mut drawn = clean[..2].to_vec();
        drawn.extend(segment(0xE2, b"ICC_PROFILE\0\x01\x01profile"));
        drawn.extend(segment(0xEE, b"Adobe\0\x64\0\0\0\0\x01"));
        drawn.extend(segment(0xDA, b"\x01\x01\0\0\x3F\0"));
        drawn.extend_from_slice(b"\x12\xFF\0\x34\xFF\xD0\x56\xFF\xFF\xD9");
        assert!(strip_jpeg(&drawn).unwrap() == drawn);
        // Cut short, or not a JPEG at all.
        assert!(strip_jpeg(&clean[..clean.len() - 2]).is_none());
        assert!(strip_jpeg(b"\x89PNG").is_none());
    }

    #[test]
    fn a_photo_taken_sideways_is_turned() {
        // Light on the left, dark on the right, to be turned a quarter clockwise.
        let lying = image::RgbImage::from_fn(16, 8, |x, _| image::Rgb([if x < 8 { 255 } else { 0 }; 3]));
        let clean = encoded(&lying, ImageFormat::Jpeg);
        let mut taken = clean[..2].to_vec();
        taken.extend(exif(6, b"GPS 40.4168 -3.7038"));
        taken.extend_from_slice(&clean[2..]);
        let p = prepare_picture(taken).unwrap();
        assert_eq!((p.width, p.height, p.mime), (8, 16, "image/jpeg"));
        assert!(!contains(&p.bytes, b"Exif") && !contains(&p.bytes, b"GPS"));
        let sent = image::load_from_memory_with_format(&p.bytes, ImageFormat::Jpeg).unwrap().to_rgb8();
        assert_eq!(sent.dimensions(), (8, 16));
        assert!(sent.get_pixel(4, 2).0[0] > 200 && sent.get_pixel(4, 13).0[0] < 50);
        let t = image::load_from_memory_with_format(&p.thumbnail, ImageFormat::Jpeg).unwrap();
        assert_eq!((t.width(), t.height()), (48, 96));
    }

    #[test]
    fn a_png_goes_out_without_its_texts() {
        fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut c = (data.len() as u32).to_be_bytes().to_vec();
            c.extend_from_slice(kind);
            c.extend_from_slice(data);
            let mut crc = !0u32;
            for byte in &c[4..] {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
                }
            }
            c.extend_from_slice(&(!crc).to_be_bytes());
            c
        }
        let clean = encoded(&image::RgbImage::new(8, 4), ImageFormat::Png);
        // Texts and dates go between the header and the pixels.
        let header = 8 + 25;
        let mut saved = clean[..header].to_vec();
        saved.extend(chunk(b"tEXt", b"Comment\0at home"));
        saved.extend(chunk(b"tIME", &[0x07, 0xEA, 12, 23, 10, 0, 0]));
        saved.extend(chunk(b"eXIf", b"MM\0*\0\0\0\x08\0\0"));
        saved.extend_from_slice(&clean[header..]);
        saved.extend_from_slice(b"more after the end");
        assert!(image::load_from_memory_with_format(&saved, ImageFormat::Png).is_ok());
        let p = prepare_picture(saved).unwrap();
        assert_eq!((p.width, p.height, p.mime), (8, 4, "image/png"));
        assert!(p.bytes == clean);
        assert!(strip_png(&clean[..clean.len() - 1]).is_none());
    }

    #[test]
    fn stored_media_can_be_downloaded_again() {
        let mut a = wa::message::AudioMessage::default();
        a.direct_path = Some("/old".into());
        let mut m = wa::Message::default();
        m.audio_message = MessageField::some(a);
        assert_eq!(downloadable(&m).unwrap().direct_path(), Some("/old"));
        set_direct_path(&mut m, "/new");
        assert_eq!(downloadable(&m).unwrap().direct_path(), Some("/new"));
        assert!(downloadable(&wa::Message::text("x")).is_none());
    }
}
