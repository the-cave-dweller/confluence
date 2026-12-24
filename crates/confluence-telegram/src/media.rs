//! Sending and fetching files.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result, bail};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use image::{AnimationDecoder, ImageFormat};
use confluence_core::backend::MediaGone;
use confluence_core::model::*;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

use crate::background::Errand;
use crate::ids::{ChatRef, MessageRef};
use crate::link::{Link, flood, is};
use crate::outgoing::Said;
use crate::peers::Peer;
use crate::shared::{Shared, lock};
use crate::{convert, dialogs, errors, info, stickers, typing, updates, words};

/// Bytes asked for at once; the most the server gives.
const CHUNK: i32 = 512 * 1024;
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
/// Longest pause, in seconds, that a download sits out between two parts, and
/// how often before one of them. The daemon gives up on a download it has not
/// heard of for 90, so each is told before and after.
const CHUNK_WAIT: u32 = 60;
const CHUNK_WAITS: u32 = 3;
/// What Telegram takes from an account without a subscription.
pub const MAX_UPLOAD: u64 = 2000 * 1024 * 1024;
/// How long a file on the server is good for a message that did not leave.
const UPLOAD_KEPT: Duration = Duration::from_secs(600);
/// Limits of what is sent as a photo and not as a file.
const MAX_PHOTO: usize = 10 * 1024 * 1024;
const MAX_PHOTO_SIDES: u32 = 10_000;
/// Longest side of a photo Telegram keeps.
const PHOTO_SIDE: u32 = 2560;
/// What a voice message is to Telegram, whatever its recorder calls it.
const VOICE_MIME: &str = "audio/ogg";
const VOICE_NAME: &str = "voice.ogg";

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
    /// Its bytes, when the server says so.
    size: Option<u64>,
}

fn document_source(d: &tl::types::Document, thumb_size: &str, size: i64) -> Source {
    let location = tl::types::InputDocumentFileLocation {
        id: d.id,
        access_hash: d.access_hash,
        file_reference: d.file_reference.clone(),
        thumb_size: thumb_size.to_string(),
    };
    Source { dc: d.dc_id, location: location.into(), size: u64::try_from(size).ok().filter(|s| *s > 0) }
}

fn source(media: &tl::enums::MessageMedia) -> Option<Source> {
    if let tl::enums::MessageMedia::Photo(m) = media {
        let Some(tl::enums::Photo::Photo(p)) = &m.photo else { return None };
        let largest = convert::largest(&p.sizes)?;
        let location = tl::types::InputPhotoFileLocation {
            id: p.id,
            access_hash: p.access_hash,
            file_reference: p.file_reference.clone(),
            thumb_size: largest.name,
        };
        let size = u64::try_from(largest.bytes).ok().filter(|s| *s > 0);
        return Some(Source { dc: p.dc_id, location: location.into(), size });
    }
    convert::document_of(media).map(|d| document_source(d, "", d.size))
}

/// Hears how many bytes of a file got through so far.
pub type Told<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// For files whose way nobody follows.
pub fn unheard(_: u64) {}

/// Who hands over a file in parts.
trait Parts: Sync {
    /// The data centre that knows the account from the start.
    fn home(&self) -> i32;
    fn introduce(&self, dc: i32) -> impl Future<Output = Result<(), InvocationError>> + Send;
    fn part(
        &self,
        dc: i32,
        request: &tl::functions::upload::GetFile,
    ) -> impl Future<Output = Result<tl::enums::upload::File, InvocationError>> + Send;
}

impl Parts for Link {
    fn home(&self) -> i32 {
        Link::home(self)
    }
    async fn introduce(&self, dc: i32) -> Result<(), InvocationError> {
        Link::introduce(self, dc).await
    }
    async fn part(
        &self,
        dc: i32,
        request: &tl::functions::upload::GetFile,
    ) -> Result<tl::enums::upload::File, InvocationError> {
        Link::part(self, dc, request).await
    }
}

/// A file that is not whole yet, under a name that says so. It goes away with
/// this, also when whoever writes it is given up on, unless it got its own name.
pub struct Aside(PathBuf);

impl Aside {
    /// A name next to `path` that nobody else uses.
    pub fn of(path: &Path) -> Self {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}.part", crate::link::random_id()));
        Aside(name.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub async fn finish(self, path: &Path) -> std::io::Result<()> {
        tokio::fs::rename(&self.0, path).await
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Downloads a file, written aside so that a cut download never looks like a
/// finished one.
pub async fn download(
    link: &Link,
    dc: i32,
    location: tl::enums::InputFileLocation,
    path: &Path,
    told: Told<'_>,
) -> Result<()> {
    take(link, dc, location, path, told).await
}

async fn take(
    from: &impl Parts,
    dc: i32,
    location: tl::enums::InputFileLocation,
    path: &Path,
    told: Told<'_>,
) -> Result<()> {
    let part = Aside::of(path);
    write(from, dc, location, part.path(), told).await?;
    Ok(part.finish(path).await?)
}

async fn write(
    from: &impl Parts,
    mut dc: i32,
    location: tl::enums::InputFileLocation,
    part: &Path,
    told: Told<'_>,
) -> Result<()> {
    let mut file = tokio::fs::File::create(part).await?;
    let mut request =
        tl::functions::upload::GetFile { precise: false, cdn_supported: false, location, offset: 0, limit: CHUNK };
    let (mut moves, mut introduced, mut waits) = (0, false, 0);
    loop {
        let answer = tokio::time::timeout(CHUNK_TIMEOUT, from.part(dc, &request))
            .await
            .map_err(|_| InvocationError::Dropped("the download stalled"))?;
        match answer {
            Ok(tl::enums::upload::File::File(f)) => {
                file.write_all(&f.bytes).await?;
                request.offset += f.bytes.len() as i64;
                waits = 0;
                told(request.offset as u64);
                if f.bytes.len() < CHUNK as usize {
                    break;
                }
            }
            Ok(tl::enums::upload::File::CdnRedirect(_)) => bail!(words::KEPT_ELSEWHERE),
            Err(InvocationError::Rpc(e)) if e.code == 303 && moves < 3 && e.value.is_some() => {
                dc = e.value.unwrap_or_default() as i32;
                moves += 1;
            }
            // Only the account's own data centre knows us from the start.
            Err(InvocationError::Rpc(e)) if e.code == 401 && dc != from.home() && !introduced => {
                from.introduce(dc).await?;
                introduced = true;
            }
            // Whoever asked waits and asks again, unless part of the file is
            // here: starting over would run into the same pause at the same
            // place, since the server slows long files down this way.
            Err(e) => match flood(&e).filter(|s| request.offset > 0 && *s <= CHUNK_WAIT && waits < CHUNK_WAITS) {
                Some(seconds) => {
                    log::info!("[telegram] the server asks to wait {seconds} s before the rest of a file");
                    told(request.offset as u64);
                    tokio::time::sleep(Duration::from_secs(u64::from(seconds))).await;
                    told(request.offset as u64);
                    waits += 1;
                }
                None => return Err(e.into()),
            },
        }
    }
    file.flush().await?;
    if request.offset == 0 {
        bail!(words::DOWNLOAD_EMPTY);
    }
    Ok(())
}

/// Whether the permit to download a file is over.
fn is_expired(e: &Error) -> bool {
    is(e, "FILE_REFERENCE_*") || is(e, "FILE_ID_INVALID")
}

/// What an error means once the permit is as new as it gets: a file the server
/// still does not find is gone.
fn gone(e: Error) -> Error {
    if is_expired(&e) { e.context(MediaGone) } else { e }
}

/// Downloads a message's media and returns its local path.
pub async fn fetch(shared: &Shared, chat: i64, id: MessageRef) -> Result<String> {
    let stored =
        shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string()).context(words::NO_SUCH_MESSAGE)?;
    let Content::Media(info) = &stored.content else { bail!(words::NOTHING_TO_DOWNLOAD) };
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
    let from = source(&media).context(words::NOT_DOWNLOADABLE)?;
    let told = follow(shared, chat, id, from.size);
    if let Err(first) = download(&link, from.dc, from.location, &path, &told).await {
        if !is_expired(&first) {
            return Err(first);
        }
        media = renew(shared, &link, chat, id).await?;
        let from = source(&media).ok_or(MediaGone)?;
        let told = follow(shared, chat, id, from.size);
        download(&link, from.dc, from.location, &path, &told).await.map_err(gone)?;
    }
    Ok(set_path(shared, chat, id, &path))
}

/// Tells the daemon how far the file of a message has come, by the number of
/// the message, or by its name here while it is being sent.
fn follow(
    shared: &Shared,
    chat: impl ToString,
    id: impl ToString,
    size: Option<u64>,
) -> impl Fn(u64) + Send + Sync {
    let (chat, id) = (chat.to_string(), id.to_string());
    move |done| shared.host.transfer_progress(&shared.account, &chat, &id, done, size)
}

/// Gets a sticker of a message as a WebP the UI can draw, moving or not.
async fn fetch_sticker(
    shared: &Shared,
    link: &Link,
    chat: i64,
    id: MessageRef,
    record: stickers::Record,
) -> Result<String> {
    // Its number is needed to send it or make it a favourite. Seeing it in a
    // chat does not put it in the library.
    shared.note_sticker(&record);
    let known = shared.store.sticker(record.doc)?.unwrap_or(record);
    let told = follow(shared, chat, id, u64::try_from(known.size).ok().filter(|s| *s > 0));
    let path = match stickers::obtain(shared, link, &known, &told).await {
        Err(e) if is(&e, "FILE_REFERENCE_*") => {
            let media = renew(shared, link, chat, id).await?;
            let record = convert::document_of(&media).and_then(stickers::from_document).ok_or(MediaGone)?;
            stickers::obtain(shared, link, &record, &told).await.map_err(gone)?
        }
        done => done?,
    };
    if known.path.is_none() {
        // One of the account's may have been waiting for its file.
        stickers::deliver(shared, known.doc, &path)?;
    }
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
    fetch_sticker(shared, link, chat, id.into(), record).await.map(|_| ())
}

/// Permits to download expire after some hours; the message brings a new one.
async fn renew(shared: &Shared, link: &Link, chat: i64, id: MessageRef) -> Result<tl::enums::MessageMedia> {
    let message = dialogs::message(shared, link, chat, id).await?;
    file_of(shared, message)
}

/// The file of a message read again, or word that there is none any more.
fn file_of(shared: &Shared, message: Option<tl::enums::Message>) -> Result<tl::enums::MessageMedia> {
    let message = message.ok_or(MediaGone)?;
    updates::keep_history(shared, std::slice::from_ref(&message));
    match message {
        tl::enums::Message::Message(m) => Ok(m.media.ok_or(MediaGone)?),
        _ => Err(MediaGone.into()),
    }
}

/// Records where a message's file is.
fn set_path(shared: &Shared, chat: i64, id: MessageRef, path: &Path) -> String {
    let path = path.to_string_lossy().into_owned();
    updates::change(shared, chat, id, |m| {
        if let Content::Media(info) = &mut m.content {
            info.path = Some(path.clone());
        }
    });
    path
}

fn avatar_file(shared: &Shared, id: i64, photo: i64) -> PathBuf {
    shared.media_dir().join(format!("avatar-{id}-{photo}.jpg"))
}

fn picture_file(shared: &Shared, id: i64, photo: i64) -> PathBuf {
    shared.media_dir().join(format!("picture-{id}-{photo}.jpg"))
}

fn if_here(path: PathBuf) -> Option<String> {
    path.exists().then(|| path.to_string_lossy().into_owned())
}

/// The small picture of somebody, if it is here. Nothing fetches it for a list
/// of people.
pub fn avatar(shared: &Shared, peer: &Peer) -> Option<String> {
    if_here(avatar_file(shared, peer.id, peer.photo?))
}

/// The large one. When it is not here it is fetched, and the page of the chat
/// told once it is.
pub fn picture(shared: &Shared, peer: &Peer) -> Option<String> {
    let here = if_here(picture_file(shared, peer.id, peer.photo?));
    if here.is_none() {
        shared.errand(Errand::Picture(peer.id));
    }
    here
}

/// Where a picture of a peer is on the server.
fn photo_location(shared: &Shared, id: i64, photo_id: i64, big: bool) -> Result<tl::enums::InputFileLocation> {
    Ok(tl::types::InputPeerPhotoFileLocation { big, peer: shared.input(id)?, photo_id }.into())
}

pub async fn fetch_picture(shared: &Shared, link: &Link, id: i64) -> Result<()> {
    let Some(photo) = shared.peer(id).and_then(|p| p.photo) else { return Ok(()) };
    let path = picture_file(shared, id, photo);
    if !path.exists() {
        download(link, link.home(), photo_location(shared, id, photo, true)?, &path, &unheard).await?;
        info::tell(shared, id);
    }
    Ok(())
}

pub async fn fetch_avatar(shared: &Shared, link: &Link, id: i64) -> Result<()> {
    let Some(peer) = shared.peer(id) else { return Ok(()) };
    let had = shared.store.chat(id)?.avatar;
    let file = |photo: i64| avatar_file(shared, id, photo);
    let path = peer.photo.map(file);
    if let (Some(photo), Some(path)) = (peer.photo, &path)
        && !path.exists()
    {
        download(link, link.home(), photo_location(shared, id, photo, false)?, path, &unheard).await?;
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

pub async fn fetch_thumbnail(shared: &Shared, link: &Link, chat: i64, id: MessageRef) -> Result<()> {
    let Some(stored) = shared.store.media(chat, id)? else { return Ok(()) };
    let mut media = convert::decode(&stored)?;
    let Some(doc) = convert::document_of(&media).map(|d| d.id) else { return Ok(()) };
    let path = sticker_thumbnail(shared, doc);
    let mut renewed = false;
    while !path.exists() {
        let Some(d) = convert::document_of(&media) else { return Ok(()) };
        let Some(size) = convert::largest(d.thumbs.as_deref().unwrap_or_default()) else { return Ok(()) };
        let from = document_source(d, &size.name, i64::from(size.bytes));
        match download(link, from.dc, from.location, &path, &unheard).await {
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
/// so every read tells the link that the upload gets through. What was read
/// runs ahead of what the server has by the parts still under way.
struct Upload<'a, R> {
    link: &'a Link,
    from: R,
    read: u64,
    told: Told<'a>,
}

impl<'a, R> Upload<'a, R> {
    fn new(link: &'a Link, from: R, told: Told<'a>) -> Self {
        link.upload_started();
        Upload { link, from, read: 0, told }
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
        let before = buf.filled().len();
        let result = Pin::new(&mut self.from).poll_read(cx, buf);
        let new = buf.filled().len() - before;
        if new > 0 {
            self.read += new as u64;
            (self.told)(self.read);
        }
        result
    }
}

/// The message a file goes up for: its chat, and its name here until it is
/// sent. `None` when nobody follows the file.
pub type Bound<'a> = Option<(ChatRef, &'a str)>;

pub async fn upload(
    shared: &Shared,
    link: &Link,
    bytes: Vec<u8>,
    name: &str,
    bound: Bound<'_>,
) -> Result<tl::enums::InputFile> {
    let size = bytes.len();
    upload_from(shared, link, std::io::Cursor::new(bytes), size, name, bound, None).await
}

/// Same, for what does not have to be in memory. A chat may be told that it is
/// on its way.
async fn upload_from(
    shared: &Shared,
    link: &Link,
    from: impl AsyncRead + Unpin,
    size: usize,
    name: &str,
    bound: Bound<'_>,
    seen: Option<typing::Upload>,
) -> Result<tl::enums::InputFile> {
    let follower = bound.map(|(chat, id)| follow(shared, chat, id, Some(size as u64)));
    let read = AtomicU64::new(0);
    let told = |done| {
        read.store(done, Ordering::Relaxed);
        if let Some(follower) = &follower {
            follower(done);
        }
    };
    let percent = || (read.load(Ordering::Relaxed) * 100 / (size as u64).max(1)) as i32;
    let mut stream = Upload::new(link, from, &told);
    let file = tokio::select! {
        biased;
        file = link.client.upload_stream(&mut stream, size, name.to_string()) => file.context(words::UPLOADING)?,
        _ = typing::while_uploading(shared, link, seen, percent), if seen.is_some() => unreachable!("it goes on"),
    };
    link.heard();
    Ok(file.raw)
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

/// What the server has to know about a file that goes out as a document: its
/// type and its attributes.
fn describe(
    media: &OutgoingMedia,
    path: &Path,
    name: &str,
    gif: bool,
    film: Mp4,
) -> (String, Vec<tl::enums::DocumentAttribute>) {
    let mut attributes = vec![tl::types::DocumentAttributeFilename { file_name: name.to_string() }.into()];
    let mut mime =
        media.mime.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| guess_mime(path, media.kind).to_string());
    if gif {
        mime = "image/gif".into();
    }
    match media.kind {
        MediaKind::Voice | MediaKind::Audio => {
            let voice = media.kind == MediaKind::Voice;
            if voice {
                // Without the codec that recorders put behind the type.
                mime = VOICE_MIME.into();
                attributes.clear();
            }
            // One that lasts no time at all looks broken.
            let seconds = media.duration_ms.map(|ms| ms.div_ceil(1000).clamp(1, i32::MAX as u64) as i32);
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
        MediaKind::Video => attributes.push(
            tl::types::DocumentAttributeVideo {
                round_message: false,
                supports_streaming: mime == "video/mp4",
                nosound: false,
                duration: media.duration_ms.map_or(film.seconds, |ms| ms as f64 / 1000.0),
                w: film.width,
                h: film.height,
                preload_prefix_size: None,
                video_start_ts: None,
                video_codec: None,
            }
            .into(),
        ),
        MediaKind::Sticker | MediaKind::Image | MediaKind::File => {}
    }
    (mime, attributes)
}

/// A file that is on the server and in no message yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Uploaded {
    path: String,
    len: u64,
    file: tl::enums::InputFile,
    /// Whether it is a picture that goes out as a photo.
    photo: bool,
    /// Whether it is a GIF, which goes out as one.
    gif: bool,
    at: Instant,
}

/// A file about to be sent.
pub struct Outgoing {
    pub media: tl::enums::InputMedia,
    /// What to know its message by.
    pub said: Said,
    /// Whether it went up for an earlier try. The server may have let go of it
    /// since.
    pub kept: bool,
}

/// The bytes of a file that can be sent.
async fn size_of(media: &OutgoingMedia) -> Result<u64> {
    let size = tokio::fs::metadata(&media.path).await.with_context(|| media.path.clone())?.len();
    match size {
        0 => bail!(words::FILE_EMPTY),
        size if size > MAX_UPLOAD => Err(errors::not_sent(fail::TOO_LARGE, words::FILE_TOO_LARGE)),
        size => Ok(size),
    }
}

/// The file of this message, when it is on the server already.
fn uploaded(shared: &Shared, media: &OutgoingMedia, size: u64) -> Option<Uploaded> {
    let known = lock(&shared.uploaded).get(media.local_id.as_ref()?).cloned()?;
    (known.path == media.path && known.len == size && known.at.elapsed() < UPLOAD_KEPT).then_some(known)
}

/// Forgets the file of a message that was sent, or that the server no longer
/// has whole.
pub fn forget_upload(shared: &Shared, local_id: &str) {
    lock(&shared.uploaded).remove(local_id);
}

/// Uploads a file and keeps it for the message with its name. Nothing is kept
/// of a file that did not get there whole.
async fn raise(
    shared: &Shared,
    link: &Link,
    chat: ChatRef,
    media: &OutgoingMedia,
    size: u64,
) -> Result<Uploaded> {
    let path = Path::new(&media.path);
    let bound = media.local_id.as_deref().map(|id| (chat, id));
    let up = |file, photo, gif| Uploaded { path: media.path.clone(), len: size, file, photo, gif, at: Instant::now() };
    let mut gif = false;
    let mut picture = None;
    if media.kind == MediaKind::Image {
        let source = tokio::fs::read(path).await?;
        gif = image::guess_format(&source).is_ok_and(|format| format == ImageFormat::Gif);
        // A picture Telegram would refuse, or one that moves, still arrives
        // as a file.
        picture = tokio::task::spawn_blocking(move || prepare_picture(source)).await?;
    }
    let up = if let Some(bytes) = picture {
        // What goes out may be smaller than the file.
        let (size, from) = (bytes.len(), std::io::Cursor::new(bytes));
        let seen = Some(typing::Upload { chat, kind: MediaKind::Image, round: false });
        up(upload_from(shared, link, from, size, "photo.jpg", bound, seen).await?, true, false)
    } else {
        // Read from disk as it goes: videos do not fit in a phone's memory.
        let from = tokio::fs::File::open(path).await?;
        let size = usize::try_from(size)?;
        // A picture that comes here goes out as a file.
        let kind = if media.kind == MediaKind::Image { MediaKind::File } else { media.kind };
        let seen = Some(typing::Upload { chat, kind, round: media.round });
        up(upload_from(shared, link, from, size, &sent_name(media), bound, seen).await?, false, gif)
    };
    keep_upload(shared, media, &up);
    Ok(up)
}

fn keep_upload(shared: &Shared, media: &OutgoingMedia, up: &Uploaded) {
    let Some(id) = &media.local_id else { return };
    let mut all = lock(&shared.uploaded);
    all.retain(|_, up| up.at.elapsed() < UPLOAD_KEPT);
    all.insert(id.clone(), up.clone());
}

fn sent_name(media: &OutgoingMedia) -> String {
    match media.kind {
        MediaKind::Voice => VOICE_NAME.into(),
        _ => {
            let name = Path::new(&media.path).file_name();
            name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into())
        }
    }
}

/// The bytes of a file that can go up before its message is sent. What cannot
/// is left to the send, which has the words for it.
pub async fn to_prepare(media: &OutgoingMedia) -> Option<u64> {
    if media.kind == MediaKind::Sticker || media.local_id.as_ref().is_none_or(String::is_empty) {
        return None;
    }
    size_of(media).await.ok()
}

/// Uploads such a file, for `outgoing` to find it.
pub async fn prepare(shared: &Shared, link: &Link, chat: ChatRef, media: &OutgoingMedia, size: u64) -> Result<()> {
    if uploaded(shared, media, size).is_none() {
        raise(shared, link, chat, media, size).await?;
    }
    Ok(())
}

/// Uploads a file, unless it is on the server already, and describes it for
/// the message that carries it.
pub async fn outgoing(shared: &Shared, link: &Link, chat: ChatRef, media: &OutgoingMedia) -> Result<Outgoing> {
    let size = size_of(media).await?;
    let known = uploaded(shared, media, size);
    let kept = known.is_some();
    let up = match known {
        Some(up) => up,
        None => raise(shared, link, chat, media, size).await?,
    };
    let caption = media.caption.clone().unwrap_or_default();
    let said = match &up {
        up if up.photo => Said::Photo { caption },
        up if up.gif => Said::Gif { caption },
        _ => Said::File { caption, size },
    };
    if up.photo {
        let photo = tl::types::InputMediaUploadedPhoto {
            spoiler: false,
            live_photo: false,
            file: up.file,
            stickers: None,
            ttl_seconds: None,
            video: None,
        };
        return Ok(Outgoing { media: photo.into(), said, kept });
    }
    let path = PathBuf::from(&media.path);
    let mut film = Mp4::default();
    if media.kind == MediaKind::Video {
        let from = path.clone();
        film = tokio::task::spawn_blocking(move || mp4_info(&from)).await?.unwrap_or_default();
    }
    let (mime, attributes) = describe(media, &path, &sent_name(media), up.gif, film);
    let sent = uploaded_document(up.file, &mime, attributes, as_file(media.kind, up.gif));
    Ok(Outgoing { media: sent, said, kept })
}

/// Whether what goes out as a document has to stay a plain file. Left to
/// itself, Telegram plays a GIF as the animation it is.
fn as_file(kind: MediaKind, gif: bool) -> bool {
    matches!(kind, MediaKind::File | MediaKind::Image) && !gif
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{ANA, bench, scratch, user};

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

    #[tokio::test]
    async fn the_picture_path_differs_from_the_avatar() {
        let mut b = bench("picture");
        let photo = tl::types::UserProfilePhoto {
            has_video: false,
            personal: false,
            photo_id: 77,
            stripped_thumb: None,
            dc_id: 2,
        };
        assert_eq!(picture(&b.shared, &b.shared.peer(ANA).unwrap()), None);
        assert!(b.errands.try_recv().is_err());
        b.shared.learn(&[tl::types::User { photo: Some(photo.into()), ..user(ANA, "Ana") }.into()], &[]);
        let ana = b.shared.peer(ANA).unwrap();
        let (small, large) = (avatar_file(&b.shared, ANA, 77), picture_file(&b.shared, ANA, 77));
        assert_ne!(small, large);
        // Only the large one is fetched for a page, and neither in its place.
        std::fs::write(&small, b"x").unwrap();
        assert_eq!((avatar(&b.shared, &ana).as_deref(), picture(&b.shared, &ana)), (small.to_str(), None));
        assert!(std::iter::from_fn(|| b.errands.try_recv().ok()).any(|e| e == Errand::Picture(ANA)));
        std::fs::write(&large, b"x").unwrap();
        assert_eq!(picture(&b.shared, &ana).as_deref(), large.to_str());
        assert!(b.errands.try_recv().is_err());
        let of = |big| photo_location(&b.shared, ANA, 77, big).unwrap();
        assert!(matches!(of(true), tl::enums::InputFileLocation::InputPeerPhotoFileLocation(l) if l.big));
        assert_ne!(of(true), of(false));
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

    fn file(kind: MediaKind) -> OutgoingMedia {
        OutgoingMedia {
            kind,
            path: "/notes/recording.ogg".into(),
            mime: Some("audio/ogg; codecs=opus".into()),
            caption: None,
            duration_ms: Some(2_300),
            waveform: vec![0, 50, 100],
            reply_to: None,
            local_id: None,
            entities: Vec::new(),
            motion_path: None,
            quality: Default::default(),
            gif: false,
            round: false,
            view_once: false,
            spoiler: false,
        }
    }

    fn described(media: &OutgoingMedia) -> (String, Vec<tl::enums::DocumentAttribute>) {
        describe(media, Path::new(&media.path), "recording.ogg", false, Mp4::default())
    }

    #[test]
    fn voice_note_has_the_voice_attribute_and_plain_ogg_mime() {
        use tl::enums::DocumentAttribute as A;
        for mime in [Some("audio/ogg; codecs=opus"), Some("audio/x-opus+ogg"), Some(""), None] {
            let (sent, attributes) = described(&OutgoingMedia { mime: mime.map(Into::into), ..file(MediaKind::Voice) });
            assert_eq!(sent, "audio/ogg");
            let [A::Audio(a)] = attributes.as_slice() else { panic!("{attributes:?}") };
            assert!(a.voice && a.title.is_none());
            assert_eq!((a.duration, a.waveform.as_ref().map(Vec::len)), (3, Some(63)));
        }
        // A song keeps its name and is no voice message.
        let song = OutgoingMedia { mime: Some("audio/mpeg".into()), ..file(MediaKind::Audio) };
        let (sent, attributes) = described(&song);
        assert_eq!(sent, "audio/mpeg");
        let [A::Filename(name), A::Audio(a)] = attributes.as_slice() else { panic!("{attributes:?}") };
        assert_eq!((name.file_name.as_str(), a.voice, &a.waveform), ("recording.ogg", false, &None));
    }

    #[test]
    fn voice_duration_is_never_zero() {
        let seconds = |duration_ms| {
            let (_, attributes) = described(&OutgoingMedia { duration_ms, ..file(MediaKind::Voice) });
            let Some(tl::enums::DocumentAttribute::Audio(a)) = attributes.last() else { panic!() };
            a.duration
        };
        assert_eq!([0, 1, 999, 1000, 1001].map(|ms| seconds(Some(ms))), [1, 1, 1, 1, 2]);
        // Nobody knows how long this one is.
        assert_eq!(seconds(None), 0);
    }

    /// A server that answers with what it was told to, in turn.
    struct Script {
        answers: std::sync::Mutex<std::collections::VecDeque<Result<usize, InvocationError>>>,
        asked: std::sync::Mutex<Vec<(i32, i64)>>,
        introduced: std::sync::Mutex<Vec<i32>>,
    }

    impl Script {
        fn new(answers: impl IntoIterator<Item = Result<usize, InvocationError>>) -> Self {
            Script {
                answers: std::sync::Mutex::new(answers.into_iter().collect()),
                asked: Default::default(),
                introduced: Default::default(),
            }
        }
    }

    impl Parts for Script {
        fn home(&self) -> i32 {
            2
        }
        async fn introduce(&self, dc: i32) -> Result<(), InvocationError> {
            self.introduced.lock().unwrap().push(dc);
            Ok(())
        }
        async fn part(
            &self,
            dc: i32,
            request: &tl::functions::upload::GetFile,
        ) -> Result<tl::enums::upload::File, InvocationError> {
            self.asked.lock().unwrap().push((dc, request.offset));
            let bytes = vec![7; self.answers.lock().unwrap().pop_front().expect("asked too often")?];
            Ok(tl::types::upload::File { r#type: tl::enums::storage::FileType::FileUnknown, mtime: 0, bytes }.into())
        }
    }

    /// Runs a download, and gives its outcome, what was told meanwhile and the
    /// files it left.
    async fn run(name: &str, script: &Script) -> (Result<()>, Vec<u64>, Vec<String>) {
        let dir = scratch(name);
        let steps = std::sync::Mutex::new(Vec::new());
        let told = |done| steps.lock().unwrap().push(done);
        let location = document_source(&crate::tests::doc(4, "video/mp4", Vec::new()), "", 1).location;
        let result = take(script, 2, location, &dir.path().join("a.mp4"), &told).await;
        let left = std::fs::read_dir(dir.path()).unwrap();
        let left = left.map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        (result, steps.into_inner().unwrap(), left)
    }

    const FULL: usize = CHUNK as usize;

    #[tokio::test]
    async fn downloads_tell_how_far_they_are_after_every_part() {
        use crate::link::tests::rpc;
        // Sent to another data centre, which does not know us yet.
        let script = Script::new([
            Err(rpc(303, "FILE_MIGRATE_4")),
            Err(rpc(401, "AUTH_KEY_UNREGISTERED")),
            Ok(FULL),
            Ok(FULL),
            Ok(100),
        ]);
        let (result, steps, left) = run("parts", &script).await;
        result.unwrap();
        let full = FULL as u64;
        assert_eq!(steps, [full, 2 * full, 2 * full + 100]);
        assert_eq!(left, ["a.mp4"]);
        assert_eq!(*script.introduced.lock().unwrap(), [4]);
        let (first, second) = (FULL as i64, 2 * FULL as i64);
        assert_eq!(*script.asked.lock().unwrap(), [(2, 0), (4, 0), (4, 0), (4, first), (4, second)]);
    }

    #[tokio::test]
    async fn downloads_wait_only_with_part_of_the_file_here() {
        use crate::link::{flood_wait, tests::rpc};
        // Before the first part whoever asked waits, and asks again.
        let (result, steps, left) = run("first", &Script::new([Err(rpc(420, "FLOOD_WAIT_30"))])).await;
        assert_eq!((flood_wait(&result.unwrap_err()), steps, left), (Some(30), vec![], vec![]));
        // Later the parts that are here would be lost.
        let slowed = || Err(rpc(420, "FLOOD_PREMIUM_WAIT_0"));
        let script = Script::new([Ok(FULL), slowed(), slowed(), Ok(FULL), slowed(), Ok(1)]);
        let (result, steps, left) = run("later", &script).await;
        result.unwrap();
        assert_eq!(left, ["a.mp4"]);
        // Each pause is told before and after, or it would pass for silence.
        let (one, two) = (FULL as u64, 2 * FULL as u64);
        assert_eq!(steps, [one, one, one, one, one, two, two, two, two + 1]);
        // Not for ever, nor for long.
        let script = Script::new([Ok(FULL), slowed(), slowed(), slowed(), slowed()]);
        assert_eq!(flood_wait(&run("often", &script).await.0.unwrap_err()), Some(0));
        let script = Script::new([Ok(FULL), Err(rpc(420, "FLOOD_WAIT_61"))]);
        let (result, _, left) = run("long", &script).await;
        assert_eq!((flood_wait(&result.unwrap_err()), left), (Some(61), vec![]));
    }

    #[tokio::test]
    async fn downloads_leave_nothing_half_done() {
        use crate::link::tests::rpc;
        let (result, _, left) = run("cut", &Script::new([Ok(FULL), Err(InvocationError::Dropped("x"))])).await;
        assert!(result.is_err() && left.is_empty());
        let (result, _, left) = run("empty", &Script::new([Ok(0)])).await;
        assert!(result.is_err() && left.is_empty());

        // Nor when whoever asked gives up on it.
        let dir = scratch("dropped");
        let part = Aside::of(&dir.path().join("a.mp4"));
        std::fs::write(part.path(), b"half").unwrap();
        assert!(part.path().extension().is_some_and(|e| e == "part"));
        drop(part);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        // Only a file the server does not find is gone; not one it could not
        // be asked for.
        let is_gone = |e: InvocationError| gone(e.into()).downcast_ref::<MediaGone>().is_some();
        assert!(is_gone(rpc(400, "FILE_REFERENCE_EXPIRED")) && is_gone(rpc(400, "FILE_ID_INVALID")));
        assert!(!is_gone(InvocationError::Dropped("x")) && !is_gone(rpc(420, "FLOOD_WAIT_30")));
    }

    #[tokio::test]
    async fn transfers_are_told_under_the_name_of_their_message() {
        let b = bench("transfers");
        follow(&b.shared, 5, 10, Some(1000))(600);
        follow(&b.shared, 5, "local-7", None)(20);
        let told = |id: &str, done, size| ("5".to_string(), id.to_string(), done, size);
        assert_eq!(b.host.transfers(), [told("10", 600, Some(1000)), told("local-7", 20, None)]);
        // Sizes come from the server, which may not know them.
        let document = |size| tl::types::Document { size, ..crate::tests::doc(4, "video/mp4", Vec::new()) };
        let size = |size| source(&crate::tests::document_media(document(size))).unwrap().size;
        assert_eq!((size(1000), size(0)), (Some(1000), None));
    }

    #[tokio::test]
    async fn a_file_whose_message_is_gone_is_gone_too() {
        let b = bench("file-gone");
        let is_gone = |m| file_of(&b.shared, m).unwrap_err().downcast_ref::<MediaGone>().is_some();
        assert!(is_gone(None));
        assert!(is_gone(Some(tl::types::MessageEmpty { id: 10, peer_id: None }.into())));
        // Its author took the file out and left the words.
        assert!(is_gone(Some(crate::tests::text(10, 5, "words").into())));
        let mut whole = crate::tests::text(11, 5, "");
        whole.media = Some(crate::tests::document_media(crate::tests::doc(4, "video/mp4", Vec::new())));
        assert!(file_of(&b.shared, Some(whole.into())).is_ok());
    }

    /// A file of so many bytes that is to go out as this message.
    fn to_send(dir: &Path, bytes: u64) -> OutgoingMedia {
        let path = dir.join("a.bin");
        std::fs::File::create(&path).unwrap().set_len(bytes).unwrap();
        let path = path.to_string_lossy().into_owned();
        OutgoingMedia { path, local_id: Some("local-7".into()), mime: None, ..file(MediaKind::File) }
    }

    /// What an upload of it leaves.
    fn there(media: &OutgoingMedia, len: u64) -> Uploaded {
        let file = tl::types::InputFile { id: 70, parts: 1, name: "a.bin".into(), md5_checksum: String::new() }.into();
        Uploaded { path: media.path.clone(), len, file, photo: false, gif: false, at: Instant::now() }
    }

    #[tokio::test]
    async fn a_prepared_file_is_not_uploaded_twice() {
        let b = bench("prepared");
        // Nothing can go up through this one.
        let link = crate::link::tests::dead_link();
        let media = to_send(b.shared.media_dir().as_path(), 100);
        assert!(outgoing(&b.shared, &link, 5.into(), &media).await.is_err());
        keep_upload(&b.shared, &media, &there(&media, 100));
        prepare(&b.shared, &link, 5.into(), &media, 100).await.unwrap();
        for _ in 0..2 {
            let ready = outgoing(&b.shared, &link, 5.into(), &media).await.unwrap();
            assert_eq!((ready.kept, ready.said), (true, Said::File { caption: String::new(), size: 100 }));
            let tl::enums::InputMedia::UploadedDocument(d) = ready.media else { panic!("{:?}", ready.media) };
            assert!(matches!(&d.file, tl::enums::InputFile::File(f) if f.id == 70));
        }
        // It is of that message and no other, and goes with it.
        let other = OutgoingMedia { local_id: Some("local-8".into()), ..media.clone() };
        assert!(uploaded(&b.shared, &other, 100).is_none());
        forget_upload(&b.shared, "local-7");
        assert!(uploaded(&b.shared, &media, 100).is_none());
    }

    #[tokio::test]
    async fn a_changed_file_is_uploaded_again() {
        let b = bench("prepared-changed");
        let link = crate::link::tests::dead_link();
        let dir = b.shared.media_dir();
        let media = to_send(&dir, 100);
        keep_upload(&b.shared, &media, &there(&media, 100));
        assert!(outgoing(&b.shared, &link, 5.into(), &media).await.is_ok());
        let longer = to_send(&dir, 101);
        assert!(outgoing(&b.shared, &link, 5.into(), &longer).await.is_err());
        // Another file under the same name of the message.
        std::fs::copy(&media.path, dir.join("b.bin")).unwrap();
        let other = OutgoingMedia { path: dir.join("b.bin").to_string_lossy().into_owned(), ..longer };
        keep_upload(&b.shared, &media, &there(&media, 101));
        assert!(uploaded(&b.shared, &media, 101).is_some() && uploaded(&b.shared, &other, 101).is_none());
        // The server does not keep it for ever.
        let old = Instant::now().checked_sub(UPLOAD_KEPT).unwrap();
        lock(&b.shared.uploaded).get_mut("local-7").unwrap().at = old;
        assert!(uploaded(&b.shared, &media, 101).is_none());
    }

    #[tokio::test]
    async fn an_aborted_prepare_leaves_nothing() {
        let b = bench("prepared-aborted");
        let minute = Duration::from_secs(60);
        let (link, _pool) = crate::link::tests::silent_link();
        let media = to_send(b.shared.media_dir().as_path(), 100);
        let mut going = Box::pin(prepare(&b.shared, &link, 5.into(), &media, 100));
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut going).await.is_err());
        assert!(link.uploading(minute));
        drop(going);
        assert!(!link.uploading(minute) && lock(&b.shared.uploaded).is_empty());
    }

    #[tokio::test]
    async fn what_cannot_go_up_ahead_is_left_to_the_send() {
        let dir = scratch("prepare-what");
        let media = to_send(dir.path(), 100);
        assert_eq!(to_prepare(&media).await, Some(100));
        let sticker = OutgoingMedia { kind: MediaKind::Sticker, ..media.clone() };
        let nameless = OutgoingMedia { local_id: None, ..media.clone() };
        let empty = OutgoingMedia { local_id: Some(String::new()), ..media.clone() };
        let missing = OutgoingMedia { path: "/nowhere".into(), ..media };
        for media in [sticker, nameless, empty, missing, to_send(dir.path(), 0), to_send(dir.path(), MAX_UPLOAD + 1)] {
            assert_eq!(to_prepare(&media).await, None, "{media:?}");
        }
    }

    #[tokio::test]
    async fn uploads_tell_the_link_while_they_are_read() {
        use tokio::io::AsyncReadExt;
        let minute = Duration::from_secs(60);
        let (link, _ends) = Link::open(&std::sync::Arc::new(crate::store::SideStore::in_memory()), 1);
        let steps = std::sync::Mutex::new(Vec::new());
        let told = |read| steps.lock().unwrap().push(read);
        let mut upload = Upload::new(&link, std::io::Cursor::new(vec![7u8; 100]), &told);
        assert!(link.uploading(minute));
        let mut read = Vec::new();
        upload.read_exact(&mut [0; 30]).await.unwrap();
        upload.read_to_end(&mut read).await.unwrap();
        assert_eq!(read.len(), 70);
        drop(upload);
        assert!(!link.uploading(minute));
        // And whoever follows it how far it is, counted from the start.
        let steps = steps.into_inner().unwrap();
        assert_eq!((steps.first(), steps.last()), (Some(&30), Some(&100)));
        assert!(steps.is_sorted());
    }

    #[test]
    fn extensions_come_from_the_sender_only_when_sane() {
        assert_eq!(extension("application/pdf", Some("a.TXT")), "txt");
        assert_eq!(extension("application/pdf", Some("a.../../x")), "pdf");
        assert_eq!(extension("video/webm", None), "webm");
    }
}
