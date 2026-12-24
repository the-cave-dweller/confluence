//! Sending and fetching files.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use image::{AnimationDecoder, ImageFormat};
use confluence_core::model::*;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

use crate::link::{Link, is};
use crate::shared::Shared;
use crate::{convert, dialogs, stickers, updates};

/// Bytes asked for at once; the most the server gives.
const CHUNK: i32 = 512 * 1024;
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
/// What Telegram takes from an account without a subscription.
const MAX_UPLOAD: u64 = 2000 * 1024 * 1024;
/// Limits of what is sent as a photo and not as a file.
const MAX_PHOTO: usize = 10 * 1024 * 1024;
const MAX_PHOTO_SIDES: u32 = 10_000;
/// Longest side of a photo Telegram keeps.
const PHOTO_SIDE: u32 = 2560;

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
        convert::TGS => "tgs",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/ogg" => "ogg",
        "audio/mpeg" => "mp3",
        "audio/mp4" | "audio/aac" => "m4a",
        "application/pdf" => "pdf",
        _ => "bin",
    }
    .into()
}

fn guess_mime(path: &Path, kind: MediaKind) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match (ext.as_str(), kind) {
        ("jpg" | "jpeg", _) => "image/jpeg",
        ("png", _) => "image/png",
        ("webp", _) => "image/webp",
        ("gif", _) => "image/gif",
        ("mp4" | "m4v", _) => "video/mp4",
        ("mov", _) => "video/quicktime",
        ("3gp", _) => "video/3gpp",
        ("webm", _) => "video/webm",
        ("mkv", _) => "video/x-matroska",
        ("ogg" | "opus" | "oga", _) => "audio/ogg",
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
        _ => "application/octet-stream",
    }
}

// Receiving

/// Where the server keeps a file.
struct Source {
    dc: i32,
    location: tl::enums::InputFileLocation,
}

fn document_source(d: &tl::types::Document, thumb_size: &str) -> Source {
    let location = tl::types::InputDocumentFileLocation {
        id: d.id,
        access_hash: d.access_hash,
        file_reference: d.file_reference.clone(),
        thumb_size: thumb_size.to_string(),
    };
    Source { dc: d.dc_id, location: location.into() }
}

fn source(media: &tl::enums::MessageMedia) -> Option<Source> {
    if let tl::enums::MessageMedia::Photo(m) = media {
        let Some(tl::enums::Photo::Photo(p)) = &m.photo else { return None };
        let location = tl::types::InputPhotoFileLocation {
            id: p.id,
            access_hash: p.access_hash,
            file_reference: p.file_reference.clone(),
            thumb_size: convert::largest(&p.sizes)?.name,
        };
        return Some(Source { dc: p.dc_id, location: location.into() });
    }
    convert::document_of(media).map(|d| document_source(d, ""))
}

/// Downloads a file, written aside so that a cut download never looks like a
/// finished one.
pub async fn download(link: &Link, dc: i32, location: tl::enums::InputFileLocation, path: &Path) -> Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}.part", crate::link::random_id()));
    let part = PathBuf::from(part);
    let result = write(link, dc, location, &part).await;
    match result {
        Ok(()) => Ok(tokio::fs::rename(&part, path).await?),
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

async fn write(link: &Link, mut dc: i32, location: tl::enums::InputFileLocation, part: &Path) -> Result<()> {
    let mut file = tokio::fs::File::create(part).await?;
    let mut request =
        tl::functions::upload::GetFile { precise: false, cdn_supported: false, location, offset: 0, limit: CHUNK };
    let (mut moves, mut introduced) = (0, false);
    loop {
        let answer = tokio::time::timeout(CHUNK_TIMEOUT, link.client.invoke_in_dc(dc, &request))
            .await
            .map_err(|_| InvocationError::Dropped("the download stalled"))?;
        match answer {
            Ok(tl::enums::upload::File::File(f)) => {
                file.write_all(&f.bytes).await?;
                request.offset += f.bytes.len() as i64;
                if f.bytes.len() < CHUNK as usize {
                    break;
                }
            }
            Ok(tl::enums::upload::File::CdnRedirect(_)) => bail!("the server keeps this file elsewhere"),
            Err(InvocationError::Rpc(e)) if e.code == 303 && moves < 3 && e.value.is_some() => {
                dc = e.value.unwrap_or_default() as i32;
                moves += 1;
            }
            // Only the account's own data centre knows us from the start.
            Err(InvocationError::Rpc(e)) if e.code == 401 && dc != link.home() && !introduced => {
                link.introduce(dc).await?;
                introduced = true;
            }
            Err(e) => return Err(e.into()),
        }
    }
    file.flush().await?;
    if request.offset == 0 {
        bail!("the server sent an empty file");
    }
    Ok(())
}

/// Downloads a message's media and returns its local path.
pub async fn fetch(shared: &Shared, chat: i64, id: i32) -> Result<String> {
    let stored =
        shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string()).context("no such message")?;
    let Content::Media(info) = &stored.content else { bail!("the message has no media") };
    if let Some(path) = info.path.clone().filter(|p| Path::new(p).exists()) {
        return Ok(path);
    }
    let link = shared.online()?;
    let mut media = match shared.store.media(chat, id)?.map(|m| convert::decode(&m)) {
        Some(Ok(media)) => media,
        // Written by another version of the program.
        _ => renew(shared, &link, chat, id).await?,
    };
    if info.kind == MediaKind::Sticker
        && let Some(record) = convert::document_of(&media).and_then(stickers::from_document)
    {
        match fetch_sticker(shared, &link, chat, id, record).await {
            Err(e) if stickers::is_unconvertible(&e) => {
                log::info!("[telegram] a sticker stays as it is: {e:#}");
                if let Some(original) = convert::document_of(&media).and_then(|d| stickers::original(shared, d)) {
                    return Ok(set_path(shared, chat, id, &original));
                }
            }
            done => return done,
        }
    }
    let path = shared.media_dir().join(format!("{chat}-{id}.{}", extension(&info.mime, info.file_name.as_deref())));
    let from = source(&media).context("this file cannot be downloaded")?;
    if let Err(first) = download(&link, from.dc, from.location, &path).await {
        if !is(&first, "FILE_REFERENCE_*") && !is(&first, "FILE_ID_INVALID") {
            return Err(first);
        }
        media = renew(shared, &link, chat, id).await?;
        let from = source(&media).context("this file cannot be downloaded")?;
        download(&link, from.dc, from.location, &path).await?;
    }
    Ok(set_path(shared, chat, id, &path))
}

/// Gets a sticker of a message as a WebP the UI can draw, moving or not.
async fn fetch_sticker(shared: &Shared, link: &Link, chat: i64, id: i32, record: stickers::Record) -> Result<String> {
    // Its number is needed to send it or make it a favourite. Seeing it in a
    // chat does not put it in the library.
    shared.note_sticker(&record);
    let known = shared.store.sticker(record.doc)?.unwrap_or(record);
    let path = match stickers::obtain(shared, link, &known).await {
        Err(e) if is(&e, "FILE_REFERENCE_*") => {
            let media = renew(shared, link, chat, id).await?;
            let record = convert::document_of(&media).and_then(stickers::from_document).context("not a sticker")?;
            stickers::obtain(shared, link, &record).await?
        }
        done => done?,
    };
    updates::change(shared, chat, id, |m| {
        if let Content::Media(info) = &mut m.content {
            info.path = Some(path.to_string_lossy().into_owned());
            info.mime = "image/webp".into();
        }
    });
    Ok(path.to_string_lossy().into_owned())
}

/// Converts the moving sticker of a message that has just arrived.
pub async fn animate(shared: &Shared, link: &Link, chat: i64, id: i32) -> Result<()> {
    let Some(stored) = shared.store.media(chat, id)? else { return Ok(()) };
    let media = convert::decode(&stored)?;
    let Some(record) = convert::document_of(&media).and_then(stickers::from_document) else { return Ok(()) };
    fetch_sticker(shared, link, chat, id, record).await.map(|_| ())
}

/// Permits to download expire after some hours; the message brings a new one.
async fn renew(shared: &Shared, link: &Link, chat: i64, id: i32) -> Result<tl::enums::MessageMedia> {
    let message = dialogs::message(shared, link, chat, id).await?;
    updates::keep_history(shared, std::slice::from_ref(&message));
    match message {
        tl::enums::Message::Message(m) => m.media.context("the file is no longer available"),
        _ => bail!("the file is no longer available"),
    }
}

/// Records where a message's file is.
fn set_path(shared: &Shared, chat: i64, id: i32, path: &Path) -> String {
    let path = path.to_string_lossy().into_owned();
    updates::change(shared, chat, id, |m| {
        if let Content::Media(info) = &mut m.content {
            info.path = Some(path.clone());
        }
    });
    path
}

pub async fn fetch_avatar(shared: &Shared, link: &Link, id: i64) -> Result<()> {
    let Some(peer) = shared.peer(id) else { return Ok(()) };
    let had = shared.store.chat(id)?.avatar;
    let file = |photo: i64| shared.media_dir().join(format!("avatar-{id}-{photo}.jpg"));
    let path = peer.photo.map(file);
    if let (Some(photo), Some(path)) = (peer.photo, &path)
        && !path.exists()
    {
        let location =
            tl::types::InputPeerPhotoFileLocation { big: false, peer: shared.input(id)?, photo_id: photo };
        download(link, link.home(), location.into(), path).await?;
    }
    shared.update_known_chat(id, |c| c.avatar = path.map(|p| p.to_string_lossy().into_owned()));
    if had != peer.photo {
        shared.store.set_avatar(id, peer.photo)?;
        if let Some(old) = had {
            let _ = tokio::fs::remove_file(file(old)).await;
        }
    }
    Ok(())
}

/// Where the still picture of a moving sticker goes.
pub fn sticker_thumbnail(shared: &Shared, doc: i64) -> PathBuf {
    shared.media_dir().join(format!("thumb-doc-{doc}.webp"))
}

pub async fn fetch_thumbnail(shared: &Shared, link: &Link, chat: i64, id: i32) -> Result<()> {
    let Some(stored) = shared.store.media(chat, id)? else { return Ok(()) };
    let mut media = convert::decode(&stored)?;
    let Some(doc) = convert::document_of(&media).map(|d| d.id) else { return Ok(()) };
    let path = sticker_thumbnail(shared, doc);
    let mut renewed = false;
    while !path.exists() {
        let Some(d) = convert::document_of(&media) else { return Ok(()) };
        let Some(size) = convert::largest(d.thumbs.as_deref().unwrap_or_default()) else { return Ok(()) };
        let from = document_source(d, &size.name);
        match download(link, from.dc, from.location, &path).await {
            Err(e) if is(&e, "FILE_REFERENCE_*") && !renewed => {
                media = renew(shared, link, chat, id).await?;
                renewed = true;
            }
            other => other?,
        }
    }
    updates::change(shared, chat, id, |m| {
        if let Content::Media(info) = &mut m.content {
            info.thumbnail = Some(path.to_string_lossy().into_owned());
        }
    });
    Ok(())
}

// Sending

/// Whether a picture moves. A photo would keep its first frame only.
fn moves(bytes: &[u8], format: ImageFormat) -> bool {
    let source = std::io::Cursor::new(bytes);
    match format {
        ImageFormat::Gif => {
            image::codecs::gif::GifDecoder::new(source).is_ok_and(|gif| gif.into_frames().take(2).count() > 1)
        }
        ImageFormat::WebP => stickers::webp_info(bytes).is_some_and(|info| info.animated),
        ImageFormat::Png => image::codecs::png::PngDecoder::new(source).is_ok_and(|png| png.is_apng().unwrap_or(false)),
        _ => false,
    }
}

/// Reads a picture and makes it fit to be sent as a photo. `None` when it has
/// to go as a file.
fn prepare_picture(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let format = image::guess_format(&bytes).ok()?;
    if moves(&bytes, format) {
        return None;
    }
    let picture = image::load_from_memory_with_format(&bytes, format).ok()?;
    let (width, height) = (picture.width(), picture.height());
    if width.max(height) > 20 * width.min(height) {
        // Telegram refuses strips.
        return None;
    }
    let plain = matches!(format, ImageFormat::Jpeg | ImageFormat::Png);
    if plain && bytes.len() <= MAX_PHOTO && width + height <= MAX_PHOTO_SIDES {
        return Some(bytes);
    }
    let picture = if width.max(height) > PHOTO_SIDE { picture.thumbnail(PHOTO_SIDE, PHOTO_SIDE) } else { picture };
    let mut out = std::io::Cursor::new(Vec::new());
    picture.to_rgb8().write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}

/// Length and picture size of an MP4 file, from its index.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Mp4 {
    seconds: f64,
    width: i32,
    height: i32,
}

fn mp4_info(path: &Path) -> Option<Mp4> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let mut at = 0u64;
    while at + 16 <= end {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head).ok()?;
        let size = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => end - at,
            1 => u64::from_be_bytes(head[8..].try_into().ok()?),
            n => u64::from(n),
        };
        if &head[4..8] == b"moov" {
            // An index larger than this is not worth reading.
            let mut index = vec![0u8; usize::try_from(size.min(end - at)).ok().filter(|n| *n < 64 << 20)?];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut index).ok()?;
            let mut info = Mp4::default();
            read_boxes(index.get(8..)?, &mut info);
            return Some(info);
        }
        at = at.checked_add(size.max(8))?;
    }
    None
}

fn read_boxes(mut data: &[u8], info: &mut Mp4) {
    while let Some(size) = data.get(..4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize) {
        let Some(this) = data.get(..size).filter(|_| size >= 8) else { return };
        let body = &this[8..];
        let u32_at = |at: usize| body.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let long = body.first() == Some(&1);
        match &this[4..8] {
            b"trak" => read_boxes(body, info),
            b"mvhd" => {
                let (scale, length) = if long {
                    let high = u32_at(24).map(u64::from);
                    (u32_at(20), high.zip(u32_at(28)).map(|(h, l)| h << 32 | u64::from(l)))
                } else {
                    (u32_at(12), u32_at(16).map(u64::from))
                };
                if let (Some(scale), Some(length)) = (scale.filter(|s| *s > 0), length) {
                    info.seconds = length as f64 / f64::from(scale);
                }
            }
            b"tkhd" => {
                let base = if long { 52 } else { 40 };
                // The matrix tells whether the picture is turned on its side.
                let turned = u32_at(base) == Some(0);
                if let (Some(w), Some(h)) = (u32_at(base + 36), u32_at(base + 40))
                    && w > 0
                    && h > 0
                {
                    let (w, h) = ((w >> 16) as i32, (h >> 16) as i32);
                    (info.width, info.height) = if turned { (h, w) } else { (w, h) };
                }
            }
            _ => {}
        }
        data = &data[size..];
    }
}

/// A file on its way up. The next part is read once the server has taken one,
/// so every read tells the link that the upload gets through.
struct Upload<'a, R> {
    link: &'a Link,
    from: R,
}

impl<'a, R> Upload<'a, R> {
    fn new(link: &'a Link, from: R) -> Self {
        link.upload_started();
        Upload { link, from }
    }
}

impl<R> Drop for Upload<'_, R> {
    fn drop(&mut self) {
        self.link.upload_ended();
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Upload<'_, R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.link.upload_moved();
        Pin::new(&mut self.from).poll_read(cx, buf)
    }
}

pub async fn upload(link: &Link, bytes: Vec<u8>, name: &str) -> Result<tl::enums::InputFile> {
    let size = bytes.len();
    let mut stream = Upload::new(link, std::io::Cursor::new(bytes));
    Ok(link.client.upload_stream(&mut stream, size, name.to_string()).await.context("uploading the file")?.raw)
}

pub fn uploaded_document(
    file: tl::enums::InputFile,
    mime: &str,
    attributes: Vec<tl::enums::DocumentAttribute>,
    force_file: bool,
) -> tl::enums::InputMedia {
    tl::types::InputMediaUploadedDocument {
        nosound_video: false,
        force_file,
        spoiler: false,
        file,
        thumb: None,
        mime_type: mime.to_string(),
        attributes,
        stickers: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    }
    .into()
}

/// Uploads a file and describes it for the message that carries it.
pub async fn outgoing(link: &Link, media: &OutgoingMedia) -> Result<tl::enums::InputMedia> {
    let path = PathBuf::from(&media.path);
    let size = tokio::fs::metadata(&path).await.with_context(|| media.path.clone())?.len();
    if size == 0 {
        bail!("the file is empty");
    }
    if size > MAX_UPLOAD {
        bail!("the file is too large to send ({} MB)", size / 1024 / 1024);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());

    let mut gif = false;
    if media.kind == MediaKind::Image {
        let source = tokio::fs::read(&path).await?;
        gif = image::guess_format(&source).is_ok_and(|format| format == ImageFormat::Gif);
        if let Some(bytes) = tokio::task::spawn_blocking(move || prepare_picture(source)).await? {
            let file = upload(link, bytes, "photo.jpg").await?;
            let photo = tl::types::InputMediaUploadedPhoto {
                spoiler: false,
                live_photo: false,
                file,
                stickers: None,
                ttl_seconds: None,
                video: None,
            };
            return Ok(photo.into());
        }
        // A picture Telegram would refuse, or one that moves, still arrives
        // as a file.
    }

    let mut attributes = vec![tl::types::DocumentAttributeFilename { file_name: name.clone() }.into()];
    let seconds = media.duration_ms.map(|ms| ms.div_ceil(1000).min(i32::MAX as u64) as i32);
    let mut mime =
        media.mime.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| guess_mime(&path, media.kind).to_string());
    if gif {
        mime = "image/gif".into();
    }
    match media.kind {
        MediaKind::Voice | MediaKind::Audio => {
            let voice = media.kind == MediaKind::Voice;
            if voice {
                mime = "audio/ogg".into();
                attributes.clear();
            }
            attributes.push(
                tl::types::DocumentAttributeAudio {
                    voice,
                    duration: seconds.unwrap_or(0),
                    title: None,
                    performer: None,
                    waveform: convert::pack_waveform(&media.waveform).filter(|_| voice),
                }
                .into(),
            );
        }
        MediaKind::Video => {
            let from = path.clone();
            let info = tokio::task::spawn_blocking(move || mp4_info(&from)).await?.unwrap_or_default();
            attributes.push(
                tl::types::DocumentAttributeVideo {
                    round_message: false,
                    supports_streaming: mime == "video/mp4",
                    nosound: false,
                    duration: media.duration_ms.map_or(info.seconds, |ms| ms as f64 / 1000.0),
                    w: info.width,
                    h: info.height,
                    preload_prefix_size: None,
                    video_start_ts: None,
                    video_codec: None,
                }
                .into(),
            );
        }
        MediaKind::Sticker => bail!("stickers are sent another way"),
        MediaKind::Image | MediaKind::File => {}
    }
    // Read from disk as it goes: videos do not fit in a phone's memory.
    let mut stream = Upload::new(link, tokio::fs::File::open(&path).await?);
    let file = link
        .client
        .upload_stream(&mut stream, usize::try_from(size)?, name)
        .await
        .context("uploading the file")?
        .raw;
    Ok(uploaded_document(file, &mime, attributes, as_file(media.kind, gif)))
}

/// Whether what goes out as a document has to stay a plain file. Left to
/// itself, Telegram plays a GIF as the animation it is.
fn as_file(kind: MediaKind, gif: bool) -> bool {
    matches!(kind, MediaKind::File | MediaKind::Image) && !gif
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::scratch;

    fn atom(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat()
    }

    #[test]
    fn mp4_files_tell_their_size() {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&2500u32.to_be_bytes());
        let tkhd = |turned: bool| {
            let mut t = vec![0u8; 84];
            if !turned {
                t[40..44].copy_from_slice(&0x10000u32.to_be_bytes());
            }
            t[76..80].copy_from_slice(&(640u32 << 16).to_be_bytes());
            t[80..84].copy_from_slice(&(360u32 << 16).to_be_bytes());
            t
        };
        let dir = scratch("mp4");
        let path = dir.path().join("a.mp4");
        for (turned, width, height) in [(false, 640, 360), (true, 360, 640)] {
            let sound = atom(b"trak", &atom(b"tkhd", &[0; 84]));
            let tracks = [atom(b"mvhd", &mvhd), atom(b"trak", &atom(b"tkhd", &tkhd(turned))), sound].concat();
            let file = [atom(b"ftyp", b"isom0000"), atom(b"mdat", &[0; 50]), atom(b"moov", &tracks)].concat();
            std::fs::write(&path, &file).unwrap();
            assert_eq!(mp4_info(&path), Some(Mp4 { seconds: 2.5, width, height }));
            std::fs::write(&path, &file[..file.len() - 30]).unwrap();
            mp4_info(&path);
        }
        std::fs::write(&path, b"not a video at all, really").unwrap();
        assert_eq!(mp4_info(&path), None);
    }

    #[test]
    fn photos_go_as_they_are_when_telegram_takes_them() {
        let encode = |w, h, format| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbImage::new(w, h).write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let jpeg = encode(40, 30, ImageFormat::Jpeg);
        assert_eq!(prepare_picture(jpeg.clone()), Some(jpeg));
        let from_webp = prepare_picture(encode(40, 30, ImageFormat::WebP)).unwrap();
        assert_eq!(image::guess_format(&from_webp).unwrap(), ImageFormat::Jpeg);
        assert_eq!(prepare_picture(encode(210, 10, ImageFormat::Png)), None);
        assert_eq!(prepare_picture(b"plain text".to_vec()), None);
    }

    #[test]
    fn pictures_that_move_are_not_made_photos() {
        let gif = |frames: usize| {
            let mut out = Vec::new();
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
            for _ in 0..frames {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::new(8, 8))).unwrap();
            }
            drop(encoder);
            out
        };
        assert_eq!(prepare_picture(gif(3)), None);
        let still = prepare_picture(gif(1)).unwrap();
        assert_eq!(image::guess_format(&still).unwrap(), ImageFormat::Jpeg);
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        webp.extend([0x02, 0, 0, 0, 7, 0, 0, 7, 0, 0]);
        assert_eq!(prepare_picture(webp), None);
        // A GIF goes out as the animation it is, anything else as a file.
        assert!(!as_file(MediaKind::Image, true));
        assert!(as_file(MediaKind::Image, false) && as_file(MediaKind::File, false));
        assert!(!as_file(MediaKind::Video, false));
    }

    #[tokio::test]
    async fn uploads_tell_the_link_while_they_are_read() {
        use tokio::io::AsyncReadExt;
        let minute = Duration::from_secs(60);
        let (link, _ends) = Link::open(&std::sync::Arc::new(crate::store::SideStore::in_memory()), 1);
        let mut upload = Upload::new(&link, std::io::Cursor::new(vec![7u8; 100]));
        assert!(link.uploading(minute));
        let mut read = Vec::new();
        upload.read_to_end(&mut read).await.unwrap();
        assert_eq!(read.len(), 100);
        drop(upload);
        assert!(!link.uploading(minute));
    }

    #[test]
    fn extensions_come_from_the_sender_only_when_sane() {
        assert_eq!(extension("application/pdf", Some("a.TXT")), "txt");
        assert_eq!(extension("application/pdf", Some("a.../../x")), "pdf");
        assert_eq!(extension("video/webm", None), "webm");
    }
}
