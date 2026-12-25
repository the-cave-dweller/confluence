//! Files: naming, downloading, and describing the ones to send.

use std::future::IntoFuture;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;

use anyhow::{Context, Result};
use matrix_sdk::attachment::{AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::UInt;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::{ImageInfo, MediaSource};
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use matrix_sdk::{Client, Subscriber, TransmissionProgress};
use mime::Mime;
use tokio::sync::Notify;
use confluence_core::model::{MediaKind, OutgoingMedia, fail};

use crate::caps::{self, FileFeatures, RoomFeatures};
use crate::errors::{absent, not_sent};
use crate::say;

/// The SDK downloads without a time limit, which would leave a request hanging
/// when the phone changes networks.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(15 * 60);
/// The bridges to WhatsApp and Telegram count a voice note in whole seconds and
/// drop the rest, so a shorter one would last nothing.
const SHORTEST_BRIDGED: Duration = Duration::from_secs(1);
/// Bars sent for a voice note without its own: the SDK describes a voice note
/// only when it has some.
const FLAT_WAVEFORM: [f32; 32] = [0.1; 32];

/// Turns a protocol identifier into a safe file name.
pub fn file_stem(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect()
}

/// Extension for a received file. The name comes from the sender, so only a
/// short alphanumeric extension is taken from it.
pub fn extension(file_name: Option<&str>, mime: &str) -> String {
    let named = file_name
        .and_then(|name| Path::new(name).extension())
        .and_then(|ext| ext.to_str())
        .filter(|ext| (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()));
    named.or_else(|| mime2ext::mime2ext(mime)).unwrap_or("bin").to_ascii_lowercase()
}

/// Counts the bytes of the attempt under way. The SDK repeats a request that
/// the server could not serve and goes on counting where the last one ended.
#[derive(Default)]
struct Attempt {
    /// Size of the file, where it is known beforehand.
    size: Option<usize>,
    total: usize,
    before: usize,
}

impl Attempt {
    /// Bytes moved, and how many there are if that is known.
    fn count(&mut self, now: TransmissionProgress) -> (u64, Option<u64>) {
        if now.total != self.total {
            self.before = if self.total == 0 { 0 } else { now.current };
            self.total = now.total;
        }
        let done = now.current.saturating_sub(self.before);
        // The SDK gives an unknown size as 0.
        match self.size.unwrap_or(now.total) {
            0 => (done as u64, None),
            size => (done.min(size) as u64, Some(size as u64)),
        }
    }
}

/// Waits for a request and tells `report` how far it is, in bytes. `size` is
/// that of the file, where it is known beforehand, as it is for an upload. A
/// download is reported as complete only once it has succeeded.
pub async fn watched<T, E>(
    request: impl IntoFuture<Output = Result<T, E>>,
    mut progress: Subscriber<TransmissionProgress>,
    size: Option<usize>,
    mut report: impl FnMut(u64, Option<u64>),
) -> Result<T, E> {
    let mut request = pin!(request.into_future());
    let mut attempt = Attempt { size, ..Default::default() };
    loop {
        tokio::select! {
            // The progress first, to see where one attempt ends and the next
            // one starts.
            biased;
            Some(now) = progress.next() => {
                let (done, total) = attempt.count(now);
                // The SDK also counts what the server says when it refuses.
                if size.is_some() || total != Some(done) {
                    report(done, total);
                }
            }
            result = &mut request => {
                if result.is_ok() {
                    let (done, total) = attempt.count(progress.get());
                    report(total.unwrap_or(done), total);
                }
                return result;
            }
        }
    }
}

/// Name a file has while it is written, different in each call.
fn partial(to: &Path) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(format!(".{:016x}.part", rand::random::<u64>()));
    name.into()
}

/// Downloads, decrypts and writes a file. It appears under its final name only
/// once complete, and a failure leaves nothing behind.
pub async fn download(
    client: &Client,
    source: MediaSource,
    format: MediaFormat,
    to: &Path,
    report: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    store(receive(client, source, format, report).await?, to).await
}

/// The same for a small file, whatever was said of its size: it stops as soon
/// as there are more than `largest` bytes, or the server announces them.
pub async fn download_small(client: &Client, source: MediaSource, to: &Path, largest: u64) -> Result<()> {
    let too_large = Notify::new();
    let watch = |done: u64, total: Option<u64>| {
        if done.max(total.unwrap_or(0)) > largest {
            too_large.notify_one();
        }
    };
    let data = tokio::select! {
        biased;
        () = too_large.notified() => None,
        data = receive(client, source, MediaFormat::File, watch) => Some(data?),
    };
    // The end of it may come before anybody looks at how far it is.
    let data = data.filter(|data| data.len() as u64 <= largest).context("the file is larger than it was said to be")?;
    store(data, to).await
}

async fn receive(
    client: &Client,
    source: MediaSource,
    format: MediaFormat,
    report: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>> {
    let request = MediaRequestParameters { source, format };
    let media = client.media();
    // Without the SDK's cache: the file on disk already is one.
    let mut content = media.get_media_content(&request, false);
    let progress = content.subscribe_to_recv_progress();
    let data = tokio::time::timeout(DOWNLOAD_LIMIT, watched(content, progress, None, report));
    data.await.context(say::DOWNLOAD_SLOW)?.context(say::NOT_DOWNLOADED)
}

async fn store(data: Vec<u8>, to: &Path) -> Result<()> {
    let to = to.to_path_buf();
    // On a thread of its own it ends even if nobody waits any more, and leaves
    // no half-written file.
    Ok(tokio::task::spawn_blocking(move || save(&data, &to)).await??)
}

fn save(data: &[u8], to: &Path) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = partial(to);
    let written = std::fs::write(&partial, data).and_then(|()| std::fs::rename(&partial, to));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Whether a download failed because the server does not have the file.
pub fn is_gone(error: &anyhow::Error) -> bool {
    let error = error.downcast_ref::<matrix_sdk::Error>().and_then(|error| error.as_client_api_error());
    error.is_some_and(|error| match error.error_kind() {
        Some(ErrorKind::NotFound) => true,
        // The server does not know the request, which says nothing about the
        // file.
        Some(ErrorKind::Unrecognized) => false,
        _ => error.status_code.as_u16() == 404,
    })
}

/// Whether a download that failed may succeed later: the server did not say
/// that the file is not there, or not for this account.
pub fn may_come(error: &anyhow::Error) -> bool {
    !error.downcast_ref::<matrix_sdk::Error>().is_some_and(absent)
}

/// A local file ready for `Room::send_attachment`.
#[derive(Debug)]
pub struct Upload {
    pub file_name: String,
    pub mime: Mime,
    pub data: Vec<u8>,
    pub info: AttachmentInfo,
}

/// Whether a file fits what a chat takes, before it is read.
pub fn fits(features: Option<&RoomFeatures>, limit: Option<u64>, media: &OutgoingMedia, size: u64) -> Result<()> {
    let kind = features.map(|features| entry(features, media));
    let Some(kind) = kind.map(|kind| kind.ok_or_else(|| not_sent(fail::KIND_NOT_ALLOWED, None))).transpose()? else {
        return match limit.filter(|limit| size > *limit) {
            Some(limit) => Err(not_sent(fail::TOO_LARGE, Some(limit.to_string()))),
            None => Ok(()),
        };
    };
    let largest = Some(kind.max_size).filter(|size| *size > 0).into_iter().chain(limit).min();
    if let Some(limit) = largest.filter(|limit| size > *limit) {
        return Err(not_sent(fail::TOO_LARGE, Some(limit.to_string())));
    }
    let longest = kind.max_duration.map(|seconds| u64::from(seconds) * 1000);
    if let Some(limit) = longest.filter(|limit| media.duration_ms.is_some_and(|length| length > *limit)) {
        return Err(not_sent(fail::BAD_MEDIA, Some(format!("longer than {} s", limit / 1000))));
    }
    Ok(())
}

/// What a network says of files like this one.
fn entry<'a>(features: &'a RoomFeatures, media: &OutgoingMedia) -> Option<&'a FileFeatures> {
    // One that does not tell a GIF from other videos takes it as one of them.
    let gif = features.file.get(caps::GIF).filter(|_| is_gif(media));
    gif.or_else(|| features.file.get(kind_name(media.kind)))
}

/// Whether a file is a short film that goes on and on without sound.
pub fn is_gif(media: &OutgoingMedia) -> bool {
    media.gif && media.kind == MediaKind::Video
}

/// Whether the network behind a chat takes files of a type as what they are
/// sent as.
pub fn accepted(features: Option<&RoomFeatures>, media: &OutgoingMedia, mime: &Mime) -> Result<()> {
    let kind = media.kind;
    let Some(kinds) = features.map(|features| entry(features, media)) else { return Ok(()) };
    let Some(file) = kinds else { return Err(not_sent(fail::KIND_NOT_ALLOWED, None)) };
    let mut level = file.mime_level(mime.as_ref());
    if kind == MediaKind::Voice {
        level = level.max(file.recording_level());
    }
    match level {
        1.. => Ok(()),
        ..=-2 => Err(not_sent(fail::BAD_MEDIA, Some(mime.to_string()))),
        _ => Err(not_sent(fail::KIND_NOT_ALLOWED, None)),
    }
}

/// How a bridge names a kind of file.
pub fn kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => caps::IMAGE,
        MediaKind::Video => caps::VIDEO,
        MediaKind::Audio => caps::AUDIO,
        MediaKind::Voice => caps::VOICE,
        MediaKind::Sticker => caps::STICKER,
        MediaKind::File => caps::FILE,
    }
}

/// `network` is the one the chat is bridged to.
pub async fn prepare(media: &OutgoingMedia, network: Option<&str>) -> Result<Upload> {
    let path = Path::new(&media.path);
    let data = tokio::fs::read(path).await.map_err(|_| not_sent(fail::FILE_MISSING, None))?;
    if data.is_empty() {
        return Err(not_sent(fail::BAD_MEDIA, Some(say::EMPTY_FILE.into())));
    }
    let mut file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    if media.kind == MediaKind::Voice && !file_name.ends_with(".ogg") {
        file_name = "voice.ogg".to_string();
    }
    let shown = if media.kind == MediaKind::Sticker { sticker_mime(&data) } else { None };
    let mime = shown.unwrap_or_else(|| outgoing_mime(media, network));
    let info = attachment_info(media, network, &mime, &data);
    if media.kind == MediaKind::Sticker && !matches!(&info, AttachmentInfo::Image(image) if image.width.is_some()) {
        return Err(not_sent(fail::BAD_MEDIA, Some(say::BAD_STICKER.into())));
    }
    Ok(Upload { file_name, mime, data, info })
}

/// The SDK chooses the message type from the MIME type, so it has to agree with
/// the kind the user picked.
fn outgoing_mime(media: &OutgoingMedia, network: Option<&str>) -> Mime {
    let given = media.mime.as_deref().and_then(|m| m.parse::<Mime>().ok());
    let mime = given.or_else(|| mime_guess::from_path(&media.path).first());
    let fits = |kind: mime::Name| mime.clone().filter(|m| m.type_() == kind);
    let or = |fallback: &str| fallback.parse().unwrap_or(mime::APPLICATION_OCTET_STREAM);
    match media.kind {
        MediaKind::Image => fits(mime::IMAGE).unwrap_or(mime::IMAGE_JPEG),
        MediaKind::Sticker => fits(mime::IMAGE).unwrap_or_else(webp),
        MediaKind::Video => fits(mime::VIDEO).unwrap_or_else(|| or("video/mp4")),
        MediaKind::Audio => fits(mime::AUDIO).unwrap_or_else(|| or("audio/mpeg")),
        // Voice notes arrive here as Ogg with Opus. WhatsApp wants the codec
        // named; the other networks and Matrix clients leave it out.
        MediaKind::Voice if network == Some("whatsapp") => or("audio/ogg; codecs=opus"),
        MediaKind::Voice => or("audio/ogg"),
        // With its own type, a picture, a video or a sound would not leave as
        // the file the user asked for.
        MediaKind::File => mime
            .filter(|mime| ![mime::IMAGE, mime::VIDEO, mime::AUDIO].contains(&mime.type_()))
            .unwrap_or(mime::APPLICATION_OCTET_STREAM),
    }
}

fn attachment_info(media: &OutgoingMedia, network: Option<&str>, mime: &Mime, data: &[u8]) -> AttachmentInfo {
    let size = UInt::try_from(data.len()).ok();
    let duration = media.duration_ms.map(Duration::from_millis);
    if media.kind == MediaKind::Voice {
        let mut duration = duration.unwrap_or_default();
        if matches!(network, Some("whatsapp" | "telegram")) {
            duration = duration.max(SHORTEST_BRIDGED);
        }
        let waveform = Some(waveform(&media.waveform));
        return AttachmentInfo::Voice(BaseAudioInfo { duration: Some(duration), size, waveform });
    }
    if mime.type_() == mime::IMAGE || media.kind == MediaKind::Sticker {
        let (width, height) = dimensions(data).unzip();
        return AttachmentInfo::Image(BaseImageInfo {
            width: width.and_then(UInt::new),
            height: height.and_then(UInt::new),
            size,
            is_animated: if is_webm(data) { Some(true) } else { is_webp(data).then(|| is_animated_webp(data)) },
            ..Default::default()
        });
    }
    if mime.type_() == mime::VIDEO {
        return AttachmentInfo::Video(BaseVideoInfo { duration, size, ..Default::default() });
    }
    if mime.type_() == mime::AUDIO {
        return AttachmentInfo::Audio(BaseAudioInfo { duration, size, waveform: None });
    }
    AttachmentInfo::File(BaseFileInfo { size })
}

/// Type of a sticker by its content, which the bridges go by. The service has
/// it in the format of the network of the chat, whatever it was given as.
fn sticker_mime(data: &[u8]) -> Option<Mime> {
    use imagesize::ImageType::{Gif, Jpeg, Png, Webp};
    match imagesize::image_type(data) {
        Ok(Webp) => Some(webp()),
        Ok(Png) => Some(mime::IMAGE_PNG),
        Ok(Jpeg) => Some(mime::IMAGE_JPEG),
        Ok(Gif) => Some(mime::IMAGE_GIF),
        _ if is_webm(data) => "video/webm".parse().ok(),
        _ => None,
    }
}

/// Type of a picture by its content.
pub fn picture_mime(data: &[u8]) -> Option<Mime> {
    sticker_mime(data).filter(|mime| mime.type_() == mime::IMAGE)
}

/// Width and height in pixels. Reads the header only.
fn dimensions(data: &[u8]) -> Option<(u64, u64)> {
    if is_webm(data) {
        return webm_size(data);
    }
    imagesize::blob_size(data).ok().map(|size| (size.width as u64, size.height as u64))
}

fn webp() -> Mime {
    "image/webp".parse().unwrap_or(mime::IMAGE_STAR)
}

fn is_webp(data: &[u8]) -> bool {
    data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")
}

/// The extended header has a flag for animations.
fn is_animated_webp(data: &[u8]) -> bool {
    data.get(12..16) == Some(b"VP8X") && data.get(20).is_some_and(|flags| flags & 0x02 != 0)
}

fn is_webm(data: &[u8]) -> bool {
    let header = data.get(..64).unwrap_or(data);
    header.starts_with(b"\x1a\x45\xdf\xa3") && header.windows(4).any(|name| name == b"webm")
}

/// Size of the picture as the first track describes it.
fn webm_size(data: &[u8]) -> Option<(u64, u64)> {
    // The segment has the tracks, and each has a part about its picture.
    let picture = [0x1853_8067, 0x1654_ae6b, 0xae, 0xe0].into_iter().try_fold(data, element)?;
    let side = |id| element(picture, id).map(|value| value.iter().fold(0, |sum, byte| sum << 8 | u64::from(*byte)));
    Some((side(0xb0)?, side(0xba)?))
}

/// What the first element with this id holds, among the ones in `data`.
fn element(mut data: &[u8], id: u64) -> Option<&[u8]> {
    loop {
        let (found, _, rest) = element_number(data)?;
        let (_, size, rest) = element_number(rest)?;
        let size = if size == u64::MAX { rest.len() } else { usize::try_from(size).ok()? };
        let (content, next) = rest.split_at_checked(size)?;
        if found == id {
            return Some(content);
        }
        data = next;
    }
}

/// A number whose first byte tells how many it takes: whole, as ids are given,
/// and without the bit that tells the length, as sizes are. A size that is not
/// known has all its bits set.
fn element_number(data: &[u8]) -> Option<(u64, u64, &[u8])> {
    let length = data.first()?.leading_zeros() as usize + 1;
    let (bytes, rest) = data.split_at_checked(length).filter(|_| length <= 8)?;
    let whole = bytes.iter().fold(0, |sum, byte| sum << 8 | u64::from(*byte));
    let limit = 1 << (7 * length);
    let value = whole & (limit - 1);
    Some((whole, if value == limit - 1 { u64::MAX } else { value }, rest))
}

/// Description of a sticker without one.
pub const UNDESCRIBED: &str = "Sticker";

/// Content of an `m.sticker` event. mautrix-whatsapp forwards the file as it is
/// when it is `image/webp` with equal width and height, and mautrix-telegram
/// does so with `image/webp` and `video/webm`; they convert others.
pub fn sticker_content(upload: &Upload, description: Option<&str>, source: MediaSource) -> StickerEventContent {
    let mut info = ImageInfo::new();
    info.mimetype = Some(upload.mime.to_string());
    if let AttachmentInfo::Image(image) = &upload.info {
        info.width = image.width;
        info.height = image.height;
        info.size = image.size;
        info.is_animated = image.is_animated;
    }
    let body = description.filter(|text| !text.trim().is_empty()).unwrap_or(UNDESCRIBED);
    StickerEventContent::with_source(body.to_string(), info, source.into())
}

/// 0–100 to the 0–1 the SDK expects, which it scales to Matrix's 0–1024.
fn waveform(samples: &[u8]) -> Vec<f32> {
    if samples.is_empty() {
        return FLAT_WAVEFORM.to_vec();
    }
    samples.iter().map(|v| f32::from((*v).min(100)) / 100.0).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn outgoing(kind: MediaKind, path: &str) -> OutgoingMedia {
        OutgoingMedia {
            kind,
            path: path.into(),
            mime: None,
            caption: None,
            duration_ms: Some(1500),
            waveform: vec![0, 50, 200],
            ..Default::default()
        }
    }

    #[test]
    fn names_from_the_network_cannot_leave_the_directory() {
        assert_eq!(file_stem("$ab/../c:x"), "_ab____c_x");
        assert_eq!(extension(Some("../../photo.JPG"), ""), "jpg");
        assert_eq!(extension(Some("x.a/b"), "image/png"), "png");
        assert_eq!(extension(None, "unknown/unknown"), "bin");
    }

    #[test]
    fn mime_agrees_with_the_kind() {
        let mime = |media: &OutgoingMedia| outgoing_mime(media, None).to_string();
        assert_eq!(mime(&outgoing(MediaKind::Image, "a.png")), "image/png");
        assert_eq!(mime(&outgoing(MediaKind::File, "a.unknown")), "application/octet-stream");
        // The type of a sound is passed on as it was given.
        let mut audio = outgoing(MediaKind::Audio, "a.ogg");
        audio.mime = Some("audio/ogg; codecs=opus".into());
        assert_eq!(mime(&audio), "audio/ogg; codecs=opus");
    }

    #[test]
    fn voice_mime_follows_the_bridge() {
        for given in [None, Some("audio/ogg; codecs=opus".to_string()), Some("audio/x-opus+ogg".to_string())] {
            let voice = OutgoingMedia { mime: given, ..outgoing(MediaKind::Voice, "a.bin") };
            assert_eq!(outgoing_mime(&voice, Some("whatsapp")).as_ref(), "audio/ogg; codecs=opus");
            for network in [Some("telegram"), Some("signal"), None] {
                assert_eq!(outgoing_mime(&voice, network).as_ref(), "audio/ogg", "{network:?}");
            }
        }
    }

    #[test]
    fn a_file_is_never_an_audio_event() {
        for (given, sent) in [
            ("audio/flac", "application/octet-stream"),
            ("image/png", "application/octet-stream"),
            ("video/mp4", "application/octet-stream"),
            ("application/pdf", "application/pdf"),
        ] {
            let file = OutgoingMedia { mime: Some(given.into()), ..outgoing(MediaKind::File, "a.bin") };
            let mime = outgoing_mime(&file, None);
            assert_eq!(mime.as_ref(), sent);
            assert!(matches!(attachment_info(&file, None, &mime, b"data"), AttachmentInfo::File(_)), "{given}");
        }
        // Nor when the type is only told by the name.
        assert_eq!(outgoing_mime(&outgoing(MediaKind::File, "a.mp3"), None), mime::APPLICATION_OCTET_STREAM);
    }

    fn voice_info(media: &OutgoingMedia, network: Option<&str>) -> BaseAudioInfo {
        match attachment_info(media, network, &outgoing_mime(media, network), b"data") {
            AttachmentInfo::Voice(info) => info,
            other => panic!("not a voice note: {other:?}"),
        }
    }

    #[test]
    fn voice_info_always_has_duration_and_waveform() {
        let mut voice = outgoing(MediaKind::Voice, "a.ogg");
        let info = voice_info(&voice, None);
        assert_eq!(info.duration, Some(Duration::from_millis(1500)));
        assert_eq!(info.waveform, Some(vec![0.0, 0.5, 1.0]));
        voice.duration_ms = None;
        voice.waveform.clear();
        let info = voice_info(&voice, None);
        assert!(info.duration.is_some() && info.waveform.is_some_and(|bars| !bars.is_empty()));
    }

    #[test]
    fn empty_waveform_becomes_flat() {
        assert_eq!(waveform(&[]), vec![0.1; 32]);
    }

    #[test]
    fn short_voice_note_counts_as_one_second_for_the_bridges() {
        let voice = |ms| OutgoingMedia { duration_ms: Some(ms), ..outgoing(MediaKind::Voice, "a.ogg") };
        let duration = |ms, network| voice_info(&voice(ms), network).duration.unwrap().as_millis();
        for network in [Some("whatsapp"), Some("telegram")] {
            assert_eq!(duration(700, network), 1000, "{network:?}");
            assert_eq!(duration(2300, network), 2300, "{network:?}");
        }
        assert_eq!(duration(700, None), 700);
        assert_eq!(duration(700, Some("signal")), 700);
    }

    #[tokio::test]
    async fn voice_notes_are_named_as_what_they_are() {
        let dir = tempfile::tempdir().unwrap();
        for (name, sent) in [("note.ogg", "note.ogg"), ("recording.tmp", "voice.ogg"), ("0a1b", "voice.ogg")] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"OggS").unwrap();
            let voice = outgoing(MediaKind::Voice, path.to_str().unwrap());
            assert_eq!(prepare(&voice, None).await.unwrap().file_name, sent);
        }
    }

    #[test]
    fn an_unknown_total_is_none() {
        let mut attempt = Attempt::default();
        assert_eq!(attempt.count(TransmissionProgress { current: 5, total: 0 }), (5, None));
        assert_eq!(attempt.count(TransmissionProgress { current: 9, total: 0 }), (9, None));
        let mut attempt = Attempt::default();
        assert_eq!(attempt.count(TransmissionProgress { current: 5, total: 10 }), (5, Some(10)));
    }

    #[test]
    fn a_repeated_request_counts_from_the_start() {
        let progress = |current, total| TransmissionProgress { current, total };
        // Uploads add the size of each attempt to the total.
        let mut upload = Attempt { size: Some(10), ..Default::default() };
        let seen = [(0, 10), (6, 10), (6, 20), (9, 20), (16, 20)].map(|(done, all)| upload.count(progress(done, all)));
        assert_eq!(seen.map(|(done, _)| done), [0, 6, 0, 3, 10]);
        assert!(seen.iter().all(|(_, total)| *total == Some(10)));
        // Downloads replace it: here an answer of 4 bytes says to try again.
        let mut download = Attempt::default();
        let seen = [(0, 4), (4, 4), (4, 50), (54, 50)].map(|(done, all)| download.count(progress(done, all)));
        assert_eq!(seen, [(0, Some(4)), (4, Some(4)), (0, Some(50)), (50, Some(50))]);
    }

    #[test]
    fn nothing_is_left_of_a_file_that_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        // A folder with something in it is in the way of the final name.
        let to = dir.path().join("a.jpg");
        std::fs::create_dir_all(to.join("full")).unwrap();
        assert!(save(b"data", &to).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let to = dir.path().join("b.jpg");
        save(b"data", &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"data");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert_ne!(partial(&to), partial(&to));
    }

    /// Extended header of a WebP file.
    pub fn webp_file(animated: bool, width: u32, height: u32) -> Vec<u8> {
        let mut data = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        data.extend([if animated { 0x02 } else { 0 }, 0, 0, 0]);
        data.extend(&(width - 1).to_le_bytes()[..3]);
        data.extend(&(height - 1).to_le_bytes()[..3]);
        data
    }

    async fn sticker(data: &[u8], source: MediaSource) -> serde_json::Value {
        let dir = tempfile::tempdir().unwrap();
        // The type has to come from the content, whatever the name.
        let path = dir.path().join("0a1b");
        std::fs::write(&path, data).unwrap();
        let mut media = outgoing(MediaKind::Sticker, path.to_str().unwrap());
        media.mime = Some("image/webp".into());
        serde_json::to_value(sticker_content(&prepare(&media, None).await.unwrap(), None, source)).unwrap()
    }

    #[tokio::test]
    async fn sticker_event() {
        let data = webp_file(true, 512, 512);
        assert_eq!(
            sticker(&data, MediaSource::Plain("mxc://x/s".into())).await,
            serde_json::json!({
                "body": "Sticker",
                "url": "mxc://x/s",
                "info": {"mimetype": "image/webp", "w": 512, "h": 512, "size": data.len(), "is_animated": true},
            })
        );
        let still = sticker(&webp_file(false, 300, 200), MediaSource::Plain("mxc://x/s".into())).await;
        assert_eq!((&still["info"]["w"], &still["info"]["h"]), (&300.into(), &200.into()));
        assert_eq!(still["info"]["is_animated"], false);
    }

    /// Header of a WebM file, with sizes of one byte and of eight.
    pub fn webm_file(width: u16, height: u16) -> Vec<u8> {
        let element = |id: &[u8], content: &[u8]| {
            let size = match content.len() {
                short @ 0..127 => vec![0x80 | short as u8],
                long => [&[1][..], &(long as u64).to_be_bytes()[1..]].concat(),
            };
            [id, &size, content].concat()
        };
        let picture = [element(b"\xb0", &width.to_be_bytes()), element(b"\xba", &height.to_be_bytes())].concat();
        let track = [element(b"\xd7", &[1]), element(b"\x83", &[1]), element(b"\xe0", &picture)].concat();
        let tracks = element(b"\x16\x54\xae\x6b", &element(b"\xae", &track));
        // What comes before the tracks is skipped, and the segment may leave
        // its size open.
        let before = element(b"\xec", &[0; 200]);
        let segment = [b"\x18\x53\x80\x67\x01\xff\xff\xff\xff\xff\xff\xff", &before[..], &tracks].concat();
        [element(b"\x1a\x45\xdf\xa3", &element(b"\x42\x82", b"webm")), segment].concat()
    }

    /// The type a sticker was given as does not count, and the size is there
    /// for the bridges, which do not all look for it.
    #[tokio::test]
    async fn stickers_are_described_by_their_content() {
        let plain = || MediaSource::Plain("mxc://x/s".into());
        let info = sticker(&webm_file(512, 288), plain()).await["info"].clone();
        assert_eq!((&info["mimetype"], &info["w"], &info["h"]), (&"video/webm".into(), &512.into(), &288.into()));
        assert_eq!(info["is_animated"], true);
        let gif = sticker(b"GIF89a\x03\x00\x02\x00\x00\x00\x00", plain()).await["info"].clone();
        assert_eq!((&gif["mimetype"], &gif["w"], &gif["h"]), (&"image/gif".into(), &3.into(), &2.into()));
    }

    #[test]
    fn damaged_videos_have_no_size() {
        let whole = webm_file(512, 288);
        assert_eq!(webm_size(&whole), Some((512, 288)));
        for end in 0..whole.len() {
            assert_eq!(webm_size(&whole[..end]), None, "{end}");
        }
        assert_eq!(webm_size(&[0; 100]), None);
        assert_eq!(webm_size(&[0xff; 100]), None);
    }

    #[tokio::test]
    async fn broken_sticker() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"not an image").unwrap();
        assert!(prepare(&outgoing(MediaKind::Sticker, file.path().to_str().unwrap()), None).await.is_err());
    }

    #[test]
    fn received_sticker_extensions() {
        assert_eq!(extension(None, "image/webp"), "webp");
        assert_eq!(extension(None, "image/png"), "png");
        assert_eq!(extension(None, "image/gif"), "gif");
    }

    #[test]
    fn image_dimensions() {
        // Header of a 3×2 GIF.
        let data = b"GIF89a\x03\x00\x02\x00\x00\x00\x00";
        let media = outgoing(MediaKind::Image, "a.gif");
        let info = attachment_info(&media, None, &outgoing_mime(&media, None), data);
        let AttachmentInfo::Image(info) = info else { panic!() };
        assert_eq!((info.width, info.height), (UInt::new(3), UInt::new(2)));
    }
}
