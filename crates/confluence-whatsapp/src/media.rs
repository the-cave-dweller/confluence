//! Sending and fetching files.

use std::hash::{BuildHasher, RandomState};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use image::metadata::Orientation;
use image::{ImageDecoder, ImageFormat};
use confluence_core::backend::{MediaGone, Refused, SendFailed};
use confluence_core::model::*;
use whatsapp_rust::download::{ClientDownloadError, DownloadParams, DownloadWriter};
use whatsapp_rust::media::{
    AudioOptions, DocumentOptions, ImageOptions, VideoOptions, audio_message, document_message, image_message,
    video_message,
};
use whatsapp_rust::prelude::*;
use whatsapp_rust::upload::{UploadOptions, UploadResponse};
use whatsapp_rust::wacore::download::{Downloadable, MediaType};
use whatsapp_rust::waproto::codec;
use whatsapp_rust::{ClientUploadError, MediaRetryResult, MediaReuploadError, MediaReuploadRequest};

use crate::errors::Failure;
use crate::jid::Target;
use crate::shared::{Shared, message_file};
use crate::store::Entry;
use crate::{convert, stickers, texts};

/// Longest side of the preview sent inside a picture message.
const THUMBNAIL_SIDE: u32 = 96;
/// Side of the picture of a group.
const GROUP_SIDE: u32 = 640;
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

/// Whether an encoded message has all a download needs.
pub fn has_keys(proto: &[u8]) -> bool {
    let message = codec::message_decode(proto).ok();
    message.as_ref().and_then(downloadable).is_some_and(|file| file.media_key().is_some_and(|key| !key.is_empty()))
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

/// Takes away the hash of the encrypted file.
fn forget_encrypted_hash(m: &mut wa::Message) {
    macro_rules! forget {
        ($($field:ident),*) => {$(
            if let Some(x) = m.$field.as_option_mut() {
                x.file_enc_sha256 = None;
            }
        )*};
    }
    forget!(image_message, video_message, ptv_message, audio_message, document_message, sticker_message);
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

fn jpeg(picture: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    picture.to_rgb8().write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}

/// Reads a picture and turns it the way its notes say is up.
fn upright(bytes: &[u8]) -> Option<(image::DynamicImage, ImageFormat, Orientation)> {
    let format = image::guess_format(bytes).ok()?;
    let orientation = image::ImageReader::with_format(std::io::Cursor::new(bytes), format)
        .into_decoder()
        .and_then(|mut d| d.orientation())
        .unwrap_or(Orientation::NoTransforms);
    let mut picture = image::load_from_memory_with_format(bytes, format).ok()?;
    picture.apply_orientation(orientation);
    Some((picture, format, orientation))
}

/// Makes a picture one of a group: the square in its middle, in the size and
/// the format WhatsApp keeps.
pub fn group_picture(bytes: &[u8]) -> Option<Vec<u8>> {
    let (picture, ..) = upright(bytes)?;
    jpeg(&picture.resize_to_fill(GROUP_SIDE, GROUP_SIDE, image::imageops::FilterType::Triangle))
}

/// Reads a picture, converting what WhatsApp does not show inline to JPEG.
/// What goes out is the picture alone, without the notes a camera or an
/// editor leaves in the file: place, date, device, comments, previews.
/// `None` when it is in a format we cannot read.
fn prepare_picture(bytes: Vec<u8>) -> Option<Picture> {
    // Which side is up is one of those notes, so the picture is turned here.
    let (picture, format, orientation) = upright(&bytes)?;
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

/// Why a file was not sent, as the service files it.
fn not_sent(why: impl Into<Failure>) -> anyhow::Error {
    SendFailed::from(why.into()).into()
}

fn unreadable(e: std::io::Error) -> anyhow::Error {
    log::warn!("[whatsapp] a file to send cannot be read: {e}");
    not_sent(Failure::new(fail::FILE_MISSING, texts::FILE_MISSING))
}

/// What a file is sent as, with what the network wants to know of it.
#[derive(Clone)]
pub enum Shape {
    Image(ImageOptions, u32, u32),
    Video(VideoOptions),
    Audio(AudioOptions),
    Document(DocumentOptions),
    Sticker(stickers::WebpInfo),
}

/// Where the files of messages go.
#[async_trait]
pub trait Uploads: Send + Sync {
    /// Uploads a file and returns a message that carries it and nothing else.
    async fn upload(&self, bytes: Vec<u8>, shape: Shape) -> Result<wa::Message, ClientUploadError>;
}

#[async_trait]
impl Uploads for Client {
    async fn upload(&self, bytes: Vec<u8>, shape: Shape) -> Result<wa::Message, ClientUploadError> {
        let kind = match &shape {
            Shape::Image(..) => MediaType::Image,
            Shape::Video(_) => MediaType::Video,
            Shape::Audio(_) => MediaType::Audio,
            Shape::Document(_) => MediaType::Document,
            Shape::Sticker(_) => MediaType::Sticker,
        };
        let uploaded = Client::upload(self, bytes, kind, UploadOptions::default()).await?;
        Ok(match shape {
            Shape::Image(options, width, height) => {
                let mut m = image_message(uploaded, options);
                if let Some(i) = m.image_message.as_option_mut() {
                    (i.width, i.height) = (Some(width), Some(height));
                }
                m
            }
            Shape::Video(options) => video_message(uploaded, options),
            Shape::Audio(options) => audio_message(uploaded, options),
            Shape::Document(options) => document_message(uploaded, options),
            Shape::Sticker(info) => sticker_message(uploaded, &info),
        })
    }
}

/// What is uploaded: a file as it is, or something made of one.
enum Bytes<'a> {
    File(&'a Path),
    Made(Vec<u8>),
}

/// Pauses between the tries to upload a file.
const TRY_AGAIN: [Duration; 3] = if cfg!(test) {
    [Duration::from_millis(1); 3]
} else {
    [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(9)]
};

/// Uploads a file, trying again when it fails.
async fn upload(to: &dyn Uploads, bytes: Bytes<'_>, shape: Shape) -> Result<wa::Message> {
    let mut pauses = TRY_AGAIN.iter();
    loop {
        let read = match &bytes {
            // Read each time: a large one is not held twice.
            Bytes::File(path) => tokio::fs::read(path).await.map_err(unreadable)?,
            Bytes::Made(bytes) => bytes.clone(),
        };
        let why = match to.upload(read, shape.clone()).await {
            Ok(message) => return Ok(message),
            Err(e) => e,
        };
        match &why {
            // Its whole answer has no place here.
            ClientUploadError::Status { status, .. } => log::warn!("[whatsapp] uploading a file: answer {status}"),
            why => log::warn!("[whatsapp] uploading a file: {why}"),
        }
        let why = Failure::from(why);
        match pauses.next().filter(|_| why.code == fail::UPLOAD) {
            Some(pause) => tokio::time::sleep(*pause).await,
            None => return Err(not_sent(why)),
        }
    }
}

/// Uploads a file and builds the message that carries it, without the words
/// under it or what it answers.
pub async fn outgoing(to: &dyn Uploads, media: &OutgoingMedia) -> Result<wa::Message> {
    let path = PathBuf::from(&media.path);
    if tokio::fs::metadata(&path).await.map_err(unreadable)?.len() > MAX_UPLOAD {
        return Err(not_sent(Failure::new(fail::TOO_LARGE, texts::TOO_LARGE)));
    }
    let mime = media.mime.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| guess_mime(&path, media.kind).into());

    match media.kind {
        MediaKind::Image => {
            let source = tokio::fs::read(&path).await.map_err(unreadable)?;
            if let Some(p) = tokio::task::spawn_blocking(move || prepare_picture(source)).await? {
                let options = ImageOptions::default().with_mimetype(p.mime).with_jpeg_thumbnail(p.thumbnail);
                return upload(to, Bytes::Made(p.bytes), Shape::Image(options, p.width, p.height)).await;
            }
            // Falls through: a picture nobody could show still arrives as a file.
        }
        MediaKind::Video => {
            let mut options = VideoOptions::default().with_mimetype(mime);
            if let Some(s) = seconds(media) {
                options = options.with_duration_seconds(s);
            }
            return upload(to, Bytes::File(&path), Shape::Video(options)).await;
        }
        MediaKind::Voice | MediaKind::Audio => {
            let options = audio_options(media, mime)?;
            return upload(to, Bytes::File(&path), Shape::Audio(options)).await;
        }
        MediaKind::Sticker => {
            return sticker(to, tokio::fs::read(&path).await.map_err(unreadable)?).await;
        }
        MediaKind::File => {}
    }

    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let options = DocumentOptions::default().with_mimetype(mime).with_file_name(name.clone()).with_title(name);
    upload(to, Bytes::File(&path), Shape::Document(options)).await
}

/// Length for the network, which counts whole seconds.
fn seconds(media: &OutgoingMedia) -> Option<u32> {
    media.duration_ms.map(|ms| ms.div_ceil(1000) as u32)
}

/// What tells a voice message from an audio file, and how each is described.
fn audio_options(media: &OutgoingMedia, mime: String) -> Result<AudioOptions> {
    let voice = media.kind == MediaKind::Voice;
    if voice && !mime.starts_with("audio/ogg") {
        // Phones could not play it, and as a document nobody would listen.
        return Err(Refused("A voice message has to be Ogg/Opus".into()).into());
    }
    // Phones play a voice note only when the type names the codec.
    let mime = if voice { "audio/ogg; codecs=opus".into() } else { mime };
    let mut options = AudioOptions::default().with_mimetype(mime).with_ptt(voice);
    if let Some(s) = seconds(media) {
        options = options.with_duration_seconds(s);
    }
    if voice && !media.waveform.is_empty() {
        options = options.with_waveform(bars(&media.waveform));
    }
    Ok(options)
}

/// The waveform as phones draw it: always as many bars, however short.
fn bars(samples: &[u8]) -> Vec<u8> {
    let samples = convert::waveform(samples);
    (0..convert::WAVEFORM_SAMPLES).map(|i| samples[i * samples.len() / convert::WAVEFORM_SAMPLES]).collect()
}

/// Uploads a sticker and builds its message, without sending it.
pub async fn sticker(to: &dyn Uploads, bytes: Vec<u8>) -> Result<wa::Message> {
    let prepared = tokio::task::spawn_blocking(move || stickers::prepare(bytes)).await?;
    let (bytes, info) = prepared.map_err(|e| {
        log::warn!("[whatsapp] a sticker cannot be sent: {e:#}");
        not_sent(Failure::new(fail::BAD_MEDIA, texts::BAD_MEDIA))
    })?;
    upload(to, Bytes::Made(bytes), Shape::Sticker(info)).await
}

fn sticker_message(uploaded: UploadResponse, info: &stickers::WebpInfo) -> wa::Message {
    // There is no builder for stickers; a picture has the same fields.
    let mut m = image_message(uploaded, ImageOptions::default());
    let i = m.image_message.take().unwrap_or_default();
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
    m
}

/// Downloads a message's media and returns its local path.
pub async fn fetch(shared: &Shared, chat: &str, id: &str) -> Result<String> {
    fetch_from(shared, chat, id, || Ok(shared.online()? as Arc<dyn Source>)).await
}

/// Same, of the best copy there is of it: a picture often comes twice. `from`
/// is asked for only when something has to come from there.
async fn fetch_from(
    shared: &Shared,
    chat: &str,
    id: &str,
    from: impl Fn() -> Result<Arc<dyn Source>> + Send + Sync,
) -> Result<String> {
    let stored = shared.host.get_message(&shared.account, chat, id).context("no such message")?;
    let Content::Media(info) = stored.content else { bail!("the message has no media") };
    let here = info.path.clone().filter(|p| Path::new(p).exists());
    let entry = shared.store.entry(chat, id)?;
    let Some(entry) = entry else {
        // Without its keys a file cannot be had from anywhere.
        return here.ok_or_else(|| MediaGone.into());
    };
    let mut copy = shared.chosen(&entry);
    loop {
        if let Some(path) = &here
            && entry.have.as_deref().unwrap_or(id) == copy.id
        {
            return Ok(path.clone());
        }
        let own = copy.id == entry.id;
        let why = match fetch_copy(shared, &entry, &copy, &info, &from).await {
            Ok(path) => return Ok(path),
            Err(e) if own => return Err(e),
            Err(e) => e,
        };
        if why.downcast_ref::<MediaGone>().is_none() {
            // It may come another time; until then there is the other one.
            return here.ok_or(why);
        }
        log::info!("[whatsapp] the better copy of a file is gone: {why:#}");
        if shared.host.transfer_is_manual(&shared.account, chat, id) {
            // Then the phone was asked for it, and has it no more.
            shared.drop_part(chat, &copy.id);
            copy = shared.chosen(&entry);
        } else {
            copy = entry.clone();
        }
    }
}

/// Downloads one of the copies of a file and makes it the one of its message.
async fn fetch_copy(
    shared: &Shared,
    whole: &Entry,
    copy: &Entry,
    info: &Media,
    from: impl Fn() -> Result<Arc<dyn Source>>,
) -> Result<String> {
    let (chat, id) = (whole.chat.as_str(), whole.id.as_str());
    let proto = copy.proto.as_ref().ok_or(MediaGone)?;
    let mut message = codec::message_decode(proto).map_err(|e| anyhow!("stored message: {e}"))?;
    let own = copy.id == whole.id;
    let (name, extension) = match copy.link.filter(|_| !own) {
        // Another name than that of the copy before it, for who shows it.
        Some(link) => {
            let mime = shared.stored_file(copy).map_or_else(|| info.mime.clone(), |file| file.mime);
            (format!("{}-{}", message_file(chat, id), link.code()), extension(&mime, None))
        }
        None => (message_file(chat, id), extension(&info.mime, info.file_name.as_deref())),
    };
    let path = shared.media_dir().join(format!("{name}.{extension}"));
    let done = |path: &Path| {
        let path = path.to_string_lossy().into_owned();
        shared.set_file(chat, id, &copy.id, &path);
        path
    };

    let sticker = stickers::from_message(&message, 0);
    // The same few stickers come up again and again.
    let known = sticker.as_ref().and_then(|s| shared.store.sticker(&s.hash).ok().flatten()).and_then(|s| s.path);
    if let Some(known) = known.filter(|c| Path::new(c).exists()) {
        // Copying a file onto itself would empty it.
        if Path::new(&known) != path {
            let part = Aside::of(&path);
            tokio::fs::copy(&known, &part.0).await?;
            part.finish(&path).await?;
        }
        return Ok(done(&path));
    }

    let size = downloadable(&message).and_then(|file| file.file_length()).or(info.size);
    obtain(shared, &*from()?, copy, id, &mut message, size, &path).await?;

    if sticker.is_some()
        && let Some(sticker) = stickers::from_message(&message, 0)
    {
        // Its keys are needed if the user makes it a favourite.
        shared.note_sticker(stickers::Record { path: Some(path.to_string_lossy().into_owned()), ..sticker });
    }
    Ok(done(&path))
}

/// Downloads the film of a photo and returns its local path.
pub async fn fetch_film(shared: &Shared, chat: &str, id: &str) -> Result<String> {
    fetch_film_from(shared, chat, id, || Ok(shared.online()? as Arc<dyn Source>)).await
}

async fn fetch_film_from(
    shared: &Shared,
    chat: &str,
    id: &str,
    from: impl Fn() -> Result<Arc<dyn Source>>,
) -> Result<String> {
    let whole = shared.store.entry(chat, id)?.context("no such message")?;
    let film = shared.film_of(&whole).ok_or(MediaGone)?;
    let path = shared.media_dir().join(format!("motion-{}.mp4", message_file(chat, id)));
    if !path.exists() {
        let mut message = codec::message_decode(film.proto.as_ref().ok_or(MediaGone)?)
            .map_err(|e| anyhow!("stored message: {e}"))?;
        let size = downloadable(&message).and_then(|file| file.file_length());
        obtain(shared, &*from()?, &film, id, &mut message, size, &path).await?;
    }
    let path = path.to_string_lossy().into_owned();
    // Read again: the message may have changed during the download.
    if let Some(mut m) = shared.host.get_message(&shared.account, chat, id)
        && let Content::Media(info) = &mut m.content
        && info.motion_path.as_ref() != Some(&path)
    {
        info.motion_path = Some(path.clone());
        shared.host.upsert_message(m, false);
    }
    Ok(path)
}

/// Hears how many bytes of a file there are.
type Told = Box<dyn FnMut(u64) + Send>;

/// Where the files of messages come from.
#[async_trait]
trait Source: Send + Sync {
    async fn download(&self, message: &wa::Message, path: &Path, told: Told) -> Result<()>;
    /// Asks the phone to upload a file again and returns its new address.
    async fn ask_phone(&self, target: &Target, key: &[u8; 32]) -> Result<String>;
}

#[async_trait]
impl Source for Client {
    async fn download(&self, message: &wa::Message, path: &Path, told: Told) -> Result<()> {
        download(self, message, path, told).await
    }
    async fn ask_phone(&self, target: &Target, key: &[u8; 32]) -> Result<String> {
        let request = MediaReuploadRequest { target: target.reference()?, media_key: key };
        uploaded_again(self.media_reupload().request(&request).await)
    }
}

/// Downloads the file of a message and, when the user wants it, one the server
/// no longer has. `shown` is the message the user sees it in.
async fn obtain(
    shared: &Shared,
    from: &dyn Source,
    entry: &Entry,
    shown: &str,
    message: &mut wa::Message,
    size: Option<u64>,
    path: &Path,
) -> Result<()> {
    let (chat, id) = (entry.chat.as_str(), entry.id.as_str());
    let told = || -> Told {
        let (host, account) = (shared.host.clone(), shared.account.clone());
        let (chat, id) = (chat.to_string(), shown.to_string());
        let total = size.filter(|size| *size > 0);
        Box::new(move |done| host.transfer_progress(&account, &chat, &id, done, total))
    };
    let Err(first) = from.download(message, path, told()).await else { return Ok(()) };
    if is_local(&first) {
        return Err(first);
    }
    // The server drops files after some weeks; the phone can upload again.
    // That is for the file somebody wants now, not for every old one of a page
    // of history.
    let manual = shared.host.transfer_is_manual(&shared.account, chat, shown);
    let key = downloadable(message).and_then(|d| d.media_key()).and_then(|k| <[u8; 32]>::try_from(k).ok());
    let Some(key) = key.filter(|_| manual) else {
        return Err(if is_refused(&first) { first.context(MediaGone) } else { first });
    };
    log::info!("[whatsapp] asking the phone for a file again: {first:#}");
    let address = from.ask_phone(&Target::of(entry)?, &key).await?;
    set_direct_path(message, &address);
    if let Err(second) = from.download(message, path, told()).await {
        if is_local(&second) {
            return Err(second);
        }
        // The phone may have encrypted it anew, and then the message has the
        // hash of another file. It is left out only when it is in the way:
        // whoever this message is passed on to needs it.
        log::info!("[whatsapp] trying a file sent again without its old hash: {second:#}");
        forget_encrypted_hash(message);
        from.download(message, path, told()).await?;
    }
    shared.store.set_proto(chat, id, &codec::message_to_vec(message))
}

/// Why the library gave up on a download, without what happened afterwards.
fn reason(error: &anyhow::Error) -> Option<&ClientDownloadError> {
    let mut error = error.downcast_ref::<ClientDownloadError>()?;
    while let ClientDownloadError::WriterCleanup { failure, .. } = error {
        error = failure;
    }
    Some(error)
}

/// Whether the server refuses the address of the file, also a renewed one.
fn is_refused(error: &anyhow::Error) -> bool {
    use ClientDownloadError::{NoHostsAfterRefresh, ReferenceRejected};
    matches!(reason(error), Some(ReferenceRejected(_) | NoHostsAfterRefresh(_)))
}

/// Whether the file could not be written here, which no phone can help.
fn is_local(error: &anyhow::Error) -> bool {
    matches!(reason(error), Some(ClientDownloadError::WriterIo(_))) || error.is::<std::io::Error>()
}

/// What the answer of the phone means. The file is gone only when it says so:
/// a phone that is off or without a network may still have it.
fn uploaded_again(answer: Result<MediaRetryResult, MediaReuploadError>) -> Result<String> {
    match answer {
        Ok(MediaRetryResult::Success { direct_path, .. }) => return Ok(direct_path),
        Ok(MediaRetryResult::NotFound) => return Err(MediaGone.into()),
        Ok(other) => log::info!("[whatsapp] the phone did not upload a file again: {other:?}"),
        Err(e) => log::info!("[whatsapp] the phone did not upload a file again: {e}"),
    }
    bail!("The phone did not send the file again; it has to be online")
}

/// A file that is not whole yet, under a name that says so. It goes away with
/// this, also when whoever writes it is given up on, unless it got its own name.
struct Aside(PathBuf);

impl Aside {
    /// A name next to `path` that nobody else uses.
    fn of(path: &Path) -> Self {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{:016x}.part", RandomState::new().hash_one(())));
        Aside(name.into())
    }

    async fn finish(self, path: &Path) -> std::io::Result<()> {
        tokio::fs::rename(&self.0, path).await
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Counts what is written. The library empties the file to begin again with
/// another server, and there the count starts over. Going back to the start is
/// no such thing: that is also how a finished download ends.
struct Counted<W> {
    file: W,
    done: u64,
    told: Told,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.file.write(bytes)?;
        self.done += written as u64;
        (self.told)(self.done);
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl<W: Seek> Seek for Counted<W> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

impl<W: DownloadWriter> DownloadWriter for Counted<W> {
    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.done = self.done.min(len);
        self.file.truncate(len)
    }
}

/// How to get an encrypted file without the hash it has in that state. Its key
/// and the hash of its content still tell whether it is the right one. `None`
/// when the message has all that is needed.
fn without_encrypted_hash(file: &dyn Downloadable) -> Result<Option<DownloadParams>> {
    let Some(key) = file.media_key().filter(|_| file.file_enc_sha256().is_none()) else { return Ok(None) };
    let (path, hash) = (file.direct_path().unwrap_or_default(), file.file_sha256().unwrap_or_default());
    Ok(Some(DownloadParams::reupload(path, key, hash, file.file_length().unwrap_or(0), file.app_info())?))
}

/// Downloads a file, written aside so that a cut download never looks like a
/// finished one.
pub async fn download(client: &Client, message: &wa::Message, path: &Path, told: Told) -> Result<()> {
    let source = downloadable(message).context("the message has no media")?;
    let bare = without_encrypted_hash(source)?;
    let source = bare.as_ref().map_or(source, |bare| bare as &dyn Downloadable);
    let part = Aside::of(path);
    let file = Counted { file: std::fs::File::create(&part.0)?, done: 0, told };
    client.download_to_writer(source, file, Default::default()).await?;
    Ok(part.finish(path).await?)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    use whatsapp_rust::download::DownloadCause;
    use whatsapp_rust::test_support::CallFixture;
    use whatsapp_rust::wacore::error::BoxedErrorSource;
    use whatsapp_rust::waproto::whatsapp::message_association::AssociationType;

    use super::*;
    use crate::parts::tests as parts;
    use crate::shared::lock;
    use crate::tests::{Bench, Scratch, bench_in, envelope};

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

    fn outgoing_sound(kind: MediaKind, mime: &str) -> OutgoingMedia {
        OutgoingMedia {
            kind,
            path: "/notes/a.ogg".into(),
            mime: Some(mime.into()),
            duration_ms: Some(2_001),
            waveform: vec![0, 40, 255, 80],
            ..OutgoingMedia::default()
        }
    }

    #[test]
    fn voice_note_is_ptt_with_opus_mime_and_waveform() {
        let note = |media: &OutgoingMedia| {
            let mime = media.mime.clone().unwrap();
            audio_options(media, mime).unwrap()
        };
        // Phones want the codec in the type, however it was given.
        for mime in ["audio/ogg", "audio/ogg; codecs=opus"] {
            let o = note(&outgoing_sound(MediaKind::Voice, mime));
            assert_eq!((o.ptt, o.mimetype.as_deref()), (Some(true), Some("audio/ogg; codecs=opus")));
            // Never shorter than it is.
            assert_eq!(o.duration_seconds, Some(3));
        }
        let mut media = outgoing_sound(MediaKind::Voice, "audio/ogg");
        // Always as many bars, and none higher than the highest.
        let bars = note(&media).waveform.unwrap();
        assert_eq!((bars.len(), bars[0], bars[16], bars[32], bars[63]), (64, 0, 40, 100, 80));
        media.waveform = (0..=255).collect();
        let bars = note(&media).waveform.unwrap();
        assert!(bars.len() == 64 && bars.is_sorted() && bars[63] == 100);
        media.waveform = (0..64).collect();
        assert_eq!(note(&media).waveform.unwrap(), media.waveform);
        media.waveform.clear();
        assert!(note(&media).waveform.is_none());
    }

    #[test]
    fn voice_with_another_mime_is_refused() {
        for mime in ["audio/mpeg", "audio/mp4", "application/ogg"] {
            let e = audio_options(&outgoing_sound(MediaKind::Voice, mime), mime.into()).unwrap_err();
            assert_eq!(e.downcast_ref::<Refused>().unwrap().0, "A voice message has to be Ogg/Opus");
        }
    }

    #[test]
    fn audio_keeps_the_mime_it_was_given() {
        for mime in ["audio/mpeg", "audio/mp4", "audio/ogg; codecs=opus"] {
            let o = audio_options(&outgoing_sound(MediaKind::Audio, mime), mime.into()).unwrap();
            assert_eq!((o.ptt, o.mimetype.as_deref()), (Some(false), Some(mime)));
            assert_eq!((o.duration_seconds, o.waveform), (Some(3), None));
        }
    }

    #[test]
    fn counting_writer_reports_every_chunk_and_restarts_after_truncate() {
        let (tx, told) = std::sync::mpsc::channel();
        let told = || told.try_iter().collect::<Vec<u64>>();
        let mut file = Counted {
            file: std::io::Cursor::new(Vec::new()),
            done: 0,
            told: Box::new(move |done| tx.send(done).unwrap()),
        };
        // How the library begins an attempt.
        file.truncate(0).unwrap();
        file.rewind().unwrap();
        file.write_all(b"half of").unwrap();
        file.write_all(b" it").unwrap();
        assert_eq!(told(), [7, 10]);
        // The next server.
        file.truncate(0).unwrap();
        file.rewind().unwrap();
        assert!(told().is_empty());
        file.write_all(b"all").unwrap();
        file.write_all(b" of it").unwrap();
        file.flush().unwrap();
        file.rewind().unwrap();
        assert_eq!(told(), [3, 9]);
        assert_eq!(file.file.into_inner(), b"all of it");
    }

    #[test]
    fn the_phone_means_gone_only_when_it_says_not_found() {
        let sent = MediaRetryResult::Success { direct_path: "/new".into(), message_secret: None };
        assert_eq!(uploaded_again(Ok(sent)).unwrap(), "/new");
        assert!(uploaded_again(Ok(MediaRetryResult::NotFound)).unwrap_err().is::<MediaGone>());
        for answer in [
            Ok(MediaRetryResult::GeneralError),
            Ok(MediaRetryResult::DecryptionError),
            Err(MediaReuploadError::NotLoggedIn),
            Err(MediaReuploadError::ClientUnavailable),
        ] {
            let e = uploaded_again(answer).unwrap_err();
            assert!(!e.is::<MediaGone>());
            assert_eq!(format!("{e:#}"), "The phone did not send the file again; it has to be online");
        }
    }

    /// The failures of a download that matter here.
    fn failure(kind: &str) -> ClientDownloadError {
        use ClientDownloadError as E;
        let io = |kind: std::io::ErrorKind| BoxedErrorSource::new(DownloadCause::Io(kind.into()));
        match kind {
            "refused" => E::ReferenceRejected(BoxedErrorSource::new(DownloadCause::NoHosts)),
            "refused twice" => E::NoHostsAfterRefresh(BoxedErrorSource::new(DownloadCause::NoHosts)),
            "refused, not emptied" => E::WriterCleanup {
                failure: BoxedErrorSource::new(failure("refused")),
                cleanup: std::io::ErrorKind::PermissionDenied.into(),
            },
            "timeout" => E::HostsUnreachable(io(std::io::ErrorKind::TimedOut)),
            "disk full" => E::WriterIo(io(std::io::ErrorKind::StorageFull)),
            _ => E::NoHosts,
        }
    }

    /// A server and a phone made up for a test.
    #[derive(Default)]
    struct Fake {
        /// Why the server does not give the file, at the first and the second try.
        fails: Vec<&'static str>,
        /// What the phone answers.
        answer: Option<MediaRetryResult>,
        /// The addresses, and whether the encrypted file had to have its hash.
        tried: Mutex<Vec<(String, bool)>>,
        asked: Mutex<u32>,
    }

    #[async_trait]
    impl Source for Fake {
        async fn download(&self, message: &wa::Message, path: &Path, mut told: Told) -> Result<()> {
            let mut tried = lock(&self.tried);
            let file = downloadable(message).unwrap();
            tried.push((file.direct_path().unwrap().into(), file.file_enc_sha256().is_some()));
            if let Some(why) = self.fails.get(tried.len() - 1) {
                return Err(failure(why).into());
            }
            told(4);
            Ok(std::fs::write(path, b"file")?)
        }
        async fn ask_phone(&self, _: &Target, key: &[u8; 32]) -> Result<String> {
            assert_eq!(*key, [7; 32]);
            *lock(&self.asked) += 1;
            uploaded_again(self.answer.clone().ok_or(MediaReuploadError::ClientUnavailable))
        }
    }

    const ANA: &str = "34600111222@s.whatsapp.net";

    fn video(address: &str) -> wa::Message {
        let mut v = wa::message::VideoMessage::default();
        v.direct_path = Some(address.into());
        v.media_key = Some(vec![7; 32]);
        v.file_sha256 = Some(vec![8; 32]);
        v.file_enc_sha256 = Some(vec![9; 32]);
        let mut m = wa::Message::default();
        m.video_message = MessageField::some(v);
        m
    }

    /// Downloads a video of Ana, asked for by the user or not.
    async fn take(b: &Bench, from: &Fake, manual: bool) -> Result<()> {
        b.host.unasked.store(!manual, Ordering::Relaxed);
        let entry = Entry {
            chat: ANA.into(),
            id: "V1".into(),
            wire_chat: ANA.into(),
            sender: ANA.into(),
            proto: Some(Vec::new()),
            ..Entry::default()
        };
        b.shared.store.add(std::slice::from_ref(&entry)).unwrap();
        obtain(&b.shared, from, &entry, "V1", &mut video("/old"), Some(4), &b.shared.media_dir().join("v.mp4")).await
    }

    #[tokio::test]
    async fn automatic_transfers_do_not_ask_the_phone() {
        let dir = Scratch::new("automatic");
        let b = bench_in(dir.path());
        for (why, gone) in [
            ("refused", true),
            ("refused twice", true),
            ("refused, not emptied", true),
            ("timeout", false),
            ("no hosts", false),
        ] {
            let fake = Fake { fails: vec![why], answer: Some(MediaRetryResult::NotFound), ..Fake::default() };
            let e = take(&b, &fake, false).await.unwrap_err();
            assert_eq!(e.downcast_ref::<MediaGone>().is_some(), gone, "{why}: {e:#}");
            assert!(e.downcast_ref::<ClientDownloadError>().is_some());
            assert_eq!((*lock(&fake.asked), lock(&fake.tried).len()), (0, 1), "{why}");
        }
    }

    #[tokio::test]
    async fn a_tap_asks_the_phone() {
        let dir = Scratch::new("manual");
        let b = bench_in(dir.path());
        // Whatever the reason, a phone that has it can help.
        for why in ["refused", "timeout"] {
            let sent = MediaRetryResult::Success { direct_path: "/new".into(), message_secret: None };
            let fake = Fake { fails: vec![why], answer: Some(sent), ..Fake::default() };
            lock(&b.host.progress).clear();
            take(&b, &fake, true).await.unwrap();
            assert_eq!(*lock(&fake.tried), [("/old".into(), true), ("/new".into(), true)]);
            assert_eq!(*lock(&b.host.progress), [("V1".to_string(), 4, Some(4))]);
            // The new address is kept for the next time.
            let kept = b.shared.store.entry(ANA, "V1").unwrap().unwrap().proto.unwrap();
            let kept = codec::message_decode(&kept).unwrap();
            let file = downloadable(&kept).unwrap();
            assert_eq!((file.direct_path(), file.file_enc_sha256()), (Some("/new"), Some(&[9; 32][..])));
        }
        let gone = Fake { fails: vec!["timeout"], answer: Some(MediaRetryResult::NotFound), ..Fake::default() };
        assert!(take(&b, &gone, true).await.unwrap_err().is::<MediaGone>());
        // A phone that is off knows nothing about the file.
        let off = Fake { fails: vec!["refused"], ..Fake::default() };
        assert!(!take(&b, &off, true).await.unwrap_err().is::<MediaGone>());
        assert_eq!((*lock(&off.asked), lock(&off.tried).len()), (1, 1));
    }

    #[tokio::test]
    async fn a_file_encrypted_anew_is_taken_without_its_old_hash() {
        let dir = Scratch::new("anew");
        let b = bench_in(dir.path());
        let sent = || Some(MediaRetryResult::Success { direct_path: "/new".into(), message_secret: None });
        let kept = || b.shared.store.entry(ANA, "V1").unwrap().unwrap().proto.unwrap();
        let tries =
            |n: usize| [("/old".to_string(), true), ("/new".into(), true), ("/new".into(), false)][..n].to_vec();

        // Neither a full disk nor a file that does not come changes what is kept.
        for (fails, n) in [(vec!["refused", "disk full"], 2), (vec!["refused", "no hosts", "timeout"], 3)] {
            let fake = Fake { fails, answer: sent(), ..Fake::default() };
            assert!(take(&b, &fake, true).await.is_err());
            assert_eq!(*lock(&fake.tried), tries(n));
            assert!(kept().is_empty());
        }

        let fake = Fake { fails: vec!["refused", "no hosts"], answer: sent(), ..Fake::default() };
        take(&b, &fake, true).await.unwrap();
        assert_eq!((lock(&fake.tried).clone(), *lock(&fake.asked)), (tries(3), 1));
        // Nor does the next download ask for that hash.
        let kept = codec::message_decode(&kept()).unwrap();
        let file = downloadable(&kept).unwrap();
        assert_eq!((file.direct_path(), file.file_enc_sha256()), (Some("/new"), None));
        let bare = without_encrypted_hash(file).unwrap().unwrap();
        assert!(!bare.requires_encrypted_hash());
        assert_eq!((bare.direct_path(), bare.media_key()), (Some("/new"), file.media_key()));
        assert_eq!((bare.file_sha256(), bare.app_info()), (file.file_sha256(), MediaType::Video));
    }

    #[test]
    fn a_file_with_its_hashes_is_downloaded_as_it_is() {
        let mut m = video("/old");
        assert!(without_encrypted_hash(downloadable(&m).unwrap()).unwrap().is_none());
        // Channels do not encrypt theirs.
        let v = m.video_message.as_option_mut().unwrap();
        (v.media_key, v.file_enc_sha256) = (None, None);
        assert!(without_encrypted_hash(downloadable(&m).unwrap()).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_full_disk_is_told_and_nobody_is_asked() {
        let dir = Scratch::new("full");
        let b = bench_in(dir.path());
        let fake = Fake { fails: vec!["disk full"], ..Fake::default() };
        let e = take(&b, &fake, true).await.unwrap_err();
        assert_eq!(*lock(&fake.asked), 0);
        let full = |e: &(dyn std::error::Error + 'static)| {
            e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull)
        };
        assert!(e.chain().any(full), "{e:#}");
    }

    #[tokio::test]
    async fn a_message_without_keys_is_gone() {
        let dir = Scratch::new("keys");
        let b = bench_in(dir.path());
        for (id, recorded) in [("V1", true), ("V2", false)] {
            let info = Media { kind: MediaKind::Video, mime: "video/mp4".into(), ..Media::default() };
            let m = Message { chat: ANA.into(), id: id.into(), content: Content::Media(info), ..Message::default() };
            b.shared.host.upsert_message(m, false);
            if recorded {
                let entry = Entry { chat: ANA.into(), id: id.into(), wire_chat: ANA.into(), ..Entry::default() };
                b.shared.store.add(&[entry]).unwrap();
            }
            // Without a connection too: there is nothing to try.
            for manual in [true, false] {
                b.host.unasked.store(!manual, Ordering::Relaxed);
                assert!(fetch(&b.shared, ANA, id).await.unwrap_err().is::<MediaGone>());
            }
        }
    }

    // One message with more than one file

    async fn take_best(b: &Bench, from: &Arc<Fake>) -> Result<String> {
        fetch_from(&b.shared, ANA, "P", || Ok(from.clone() as Arc<dyn Source>)).await
    }

    fn shown(b: &Bench) -> Media {
        match b.message(ANA, "P").content {
            Content::Media(m) => m,
            other => panic!("not a file: {other:?}"),
        }
    }

    fn addresses(fake: &Fake) -> Vec<String> {
        lock(&fake.tried).iter().map(|(address, _)| address.clone()).collect()
    }

    #[tokio::test]
    async fn fetch_prefers_better_copy() {
        let dir = Scratch::new("better");
        let b = bench_in(dir.path());
        let fake = Arc::new(Fake::default());
        b.receive("P", ANA, ANA, None, &parts::photo(1600, 1200, "/sd"));
        let first = take_best(&b, &fake).await.unwrap();
        assert_eq!((shown(&b).path.as_ref(), shown(&b).quality), (Some(&first), MediaQuality::Standard));

        // The file that is here stays until the better one is.
        b.receive("C", ANA, ANA, None, &parts::hd("P"));
        assert_eq!((shown(&b).path.as_ref(), shown(&b).quality), (Some(&first), MediaQuality::Hd));
        let second = take_best(&b, &fake).await.unwrap();
        assert_ne!(first, second);
        assert_eq!(shown(&b).path.as_ref(), Some(&second));
        assert!(Path::new(&second).exists() && !Path::new(&first).exists());
        assert_eq!(b.shared.store.entry(ANA, "P").unwrap().unwrap().have.as_deref(), Some("C"));

        // Nor is it had twice, or is there anything but it.
        assert_eq!(take_best(&b, &fake).await.unwrap(), second);
        assert_eq!(addresses(&fake), ["/sd", "/hd"]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(lock(&b.host.progress).iter().all(|(id, ..)| id == "P"));
    }

    #[tokio::test]
    async fn hd_gone_falls_back_to_standard() {
        let dir = Scratch::new("fall-back");
        let b = bench_in(dir.path());
        b.receive("P", ANA, ANA, None, &parts::photo(1600, 1200, "/sd"));
        b.receive("C", ANA, ANA, None, &parts::hd("P"));
        // Nobody asked for it, so nobody asks the phone, which may have it.
        b.host.unasked.store(true, Ordering::Relaxed);
        let fake = Arc::new(Fake { fails: vec!["refused"], ..Fake::default() });
        let standard = take_best(&b, &fake).await.unwrap();
        assert_eq!((addresses(&fake), *lock(&fake.asked)), (vec!["/hd".to_string(), "/sd".into()], 0));
        assert_eq!((shown(&b).path.as_ref(), shown(&b).quality), (Some(&standard), MediaQuality::Hd));

        // Without a network there is still the one that is here.
        let fake = Arc::new(Fake { fails: vec!["timeout"], ..Fake::default() });
        assert_eq!(take_best(&b, &fake).await.unwrap(), standard);
        assert_eq!(addresses(&fake), ["/hd"]);

        // Tapped, the phone says that it is gone: then it is no HD photo.
        b.host.unasked.store(false, Ordering::Relaxed);
        let answer = Some(MediaRetryResult::NotFound);
        let fake = Arc::new(Fake { fails: vec!["refused"], answer, ..Fake::default() });
        assert_eq!(take_best(&b, &fake).await.unwrap(), standard);
        assert_eq!((addresses(&fake), *lock(&fake.asked)), (vec!["/hd".to_string()], 1));
        assert_eq!((shown(&b).quality, shown(&b).width), (MediaQuality::Standard, Some(1600)));
        // And nobody is asked again.
        let fake = Arc::new(Fake::default());
        assert_eq!(take_best(&b, &fake).await.unwrap(), standard);
        assert!(addresses(&fake).is_empty());
    }

    #[tokio::test]
    async fn motion_part_chooses_the_child() {
        let dir = Scratch::new("motion");
        let b = bench_in(dir.path());
        let fake = Arc::new(Fake::default());
        let film = || fetch_film_from(&b.shared, ANA, "P", || Ok(fake.clone() as Arc<dyn Source>));
        b.receive("P", ANA, ANA, None, &parts::photo(1600, 1200, "/still"));
        // It has none.
        assert!(film().await.unwrap_err().is::<MediaGone>());
        b.receive("F", ANA, ANA, None, &parts::of("P", AssociationType::MOTION_PHOTO, video("/film")));
        assert!(shown(&b).motion && shown(&b).motion_path.is_none());
        let still = take_best(&b, &fake).await.unwrap();
        let path = film().await.unwrap();
        assert_eq!(addresses(&fake), ["/still", "/film"]);
        assert!(path.ends_with(".mp4") && Path::new(&path).exists() && Path::new(&still).exists());
        assert_eq!((shown(&b).motion_path.as_ref(), shown(&b).path.as_ref()), (Some(&path), Some(&still)));
        // Once is enough.
        assert_eq!(film().await.unwrap(), path);
        assert_eq!(addresses(&fake).len(), 2);
    }

    /// The real client against the library's made-up server, which gives no
    /// file and has no phone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_that_fails_leaves_nothing_behind() {
        let dir = Scratch::new("nothing");
        let b = bench_in(dir.path());
        let fixture = CallFixture::new().await.unwrap();
        b.shared.set_client(Some(fixture.client().clone()));
        b.shared.on_message(&video("/old"), &envelope("V1", ANA, ANA, None), None);
        b.host.unasked.store(true, Ordering::Relaxed);
        let e = fetch(&b.shared, ANA, "V1").await.unwrap_err();
        assert!(e.is::<ClientDownloadError>() && !e.is::<MediaGone>(), "{e:#}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let asked = || fixture.outgoing_stanzas().unwrap().into_iter().find(|n| n.tag == "receipt");
        assert!(asked().is_none());

        // For the user the phone is asked, and may take its time.
        b.host.unasked.store(false, Ordering::Relaxed);
        let request = async {
            loop {
                match asked() {
                    Some(request) => return request,
                    None => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        };
        let request = tokio::select! {
            ended = fetch(&b.shared, ANA, "V1") => panic!("nobody was asked: {ended:?}"),
            request = tokio::time::timeout(Duration::from_secs(20), request) => request.unwrap(),
        };
        let attr = |name: &str| request.attrs.get(name).map(|v| v.as_str().to_string());
        assert_eq!((attr("type").as_deref(), attr("id").as_deref()), (Some("server-error"), Some("V1")));
        // Given up on in the middle.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_file_gets_its_name_when_it_is_whole() {
        let dir = Scratch::new("aside");
        let path = dir.path().join("a.mp4");
        let (one, other) = (Aside::of(&path), Aside::of(&path));
        assert_ne!(one.0, other.0);
        for part in [&one, &other] {
            assert!(part.0.parent() == path.parent() && part.0.extension().is_some_and(|e| e == "part"));
            std::fs::write(&part.0, b"whole").unwrap();
        }
        drop(other);
        one.finish(&path).await.unwrap();
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|f| f.unwrap().path()).collect();
        assert_eq!(left, [path]);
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
