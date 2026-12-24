//! Files: naming, downloading, and describing the ones to send.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use matrix_sdk::Client;
use matrix_sdk::attachment::{AttachmentInfo, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::UInt;
use matrix_sdk::ruma::events::room::{ImageInfo, MediaSource};
use matrix_sdk::ruma::events::sticker::StickerEventContent;
use mime::Mime;
use confluence_core::model::{MediaKind, OutgoingMedia};

/// The SDK downloads without a time limit, which would leave a request hanging
/// when the phone changes networks.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(15 * 60);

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

/// Downloads, decrypts and writes a file. It appears under its final name only
/// once complete.
pub async fn download(client: &Client, source: MediaSource, format: MediaFormat, to: &Path) -> Result<()> {
    let request = MediaRequestParameters { source, format };
    let media = client.media();
    // Without the SDK's cache: the file on disk already is one.
    let data = tokio::time::timeout(DOWNLOAD_LIMIT, media.get_media_content(&request, false).into_future())
        .await
        .context("the download took too long")?
        .context("could not download the file")?;
    if let Some(dir) = to.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut partial = to.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    tokio::fs::write(&partial, &data).await?;
    tokio::fs::rename(&partial, to).await?;
    Ok(())
}

/// A local file ready for `Room::send_attachment`.
#[derive(Debug)]
pub struct Upload {
    pub file_name: String,
    pub mime: Mime,
    pub data: Vec<u8>,
    pub info: AttachmentInfo,
}

pub async fn prepare(media: &OutgoingMedia) -> Result<Upload> {
    let path = Path::new(&media.path);
    let data = tokio::fs::read(path).await.with_context(|| format!("could not read {}", media.path))?;
    if data.is_empty() {
        bail!("the file is empty");
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let mime = if media.kind == MediaKind::Sticker && is_webp(&data) { webp() } else { outgoing_mime(media) };
    let info = attachment_info(media, &mime, &data);
    if media.kind == MediaKind::Sticker && !matches!(&info, AttachmentInfo::Image(image) if image.width.is_some()) {
        bail!("the sticker is not a valid image");
    }
    Ok(Upload { file_name, mime, data, info })
}

/// The SDK chooses the message type from the MIME type, so it has to agree with
/// the kind the user picked.
fn outgoing_mime(media: &OutgoingMedia) -> Mime {
    let given = media.mime.as_deref().and_then(|m| m.parse::<Mime>().ok());
    let mime = given.or_else(|| mime_guess::from_path(&media.path).first());
    let fits = |kind: mime::Name| mime.clone().filter(|m| m.type_() == kind);
    let or = |fallback: &str| fallback.parse().unwrap_or(mime::APPLICATION_OCTET_STREAM);
    match media.kind {
        MediaKind::Image => fits(mime::IMAGE).unwrap_or(mime::IMAGE_JPEG),
        MediaKind::Sticker => fits(mime::IMAGE).unwrap_or_else(webp),
        MediaKind::Video => fits(mime::VIDEO).unwrap_or_else(|| or("video/mp4")),
        MediaKind::Audio => fits(mime::AUDIO).unwrap_or_else(|| or("audio/mpeg")),
        MediaKind::Voice => fits(mime::AUDIO).unwrap_or_else(|| or("audio/ogg")),
        MediaKind::File => mime.unwrap_or(mime::APPLICATION_OCTET_STREAM),
    }
}

fn attachment_info(media: &OutgoingMedia, mime: &Mime, data: &[u8]) -> AttachmentInfo {
    let size = UInt::try_from(data.len()).ok();
    let duration = media.duration_ms.map(Duration::from_millis);
    if media.kind == MediaKind::Voice {
        return AttachmentInfo::Voice(BaseAudioInfo { duration, size, waveform: Some(waveform(&media.waveform)) });
    }
    if mime.type_() == mime::IMAGE {
        // Reads the header only.
        let dimensions = imagesize::blob_size(data).ok();
        let side =
            |value: fn(imagesize::ImageSize) -> usize| dimensions.map(value).and_then(|v| UInt::try_from(v).ok());
        return AttachmentInfo::Image(BaseImageInfo {
            width: side(|d| d.width),
            height: side(|d| d.height),
            size,
            is_animated: is_webp(data).then(|| is_animated_webp(data)),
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

/// Description of a sticker without one.
pub const UNDESCRIBED: &str = "Sticker";

/// Content of an `m.sticker` event. mautrix-whatsapp forwards the file as it is
/// when it is `image/webp` with equal width and height; it converts others.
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
        assert_eq!(outgoing_mime(&outgoing(MediaKind::Image, "a.png")), mime::IMAGE_PNG);
        assert_eq!(outgoing_mime(&outgoing(MediaKind::Voice, "a.bin")).as_ref(), "audio/ogg");
        assert_eq!(outgoing_mime(&outgoing(MediaKind::File, "a.unknown")), mime::APPLICATION_OCTET_STREAM);
        let mut voice = outgoing(MediaKind::Voice, "a.ogg");
        voice.mime = Some("audio/ogg; codecs=opus".into());
        assert_eq!(outgoing_mime(&voice).as_ref(), "audio/ogg; codecs=opus");
    }

    #[test]
    fn voice_info() {
        let media = outgoing(MediaKind::Voice, "a.ogg");
        let info = attachment_info(&media, &outgoing_mime(&media), b"data");
        let AttachmentInfo::Voice(info) = info else { panic!("not a voice note: {info:?}") };
        assert_eq!(info.duration, Some(Duration::from_millis(1500)));
        assert_eq!(info.waveform, Some(vec![0.0, 0.5, 1.0]));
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
        let media = outgoing(MediaKind::Sticker, path.to_str().unwrap());
        serde_json::to_value(sticker_content(&prepare(&media).await.unwrap(), None, source)).unwrap()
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

    #[tokio::test]
    async fn broken_sticker() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"not an image").unwrap();
        assert!(prepare(&outgoing(MediaKind::Sticker, file.path().to_str().unwrap())).await.is_err());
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
        let AttachmentInfo::Image(info) = attachment_info(&media, &outgoing_mime(&media), data) else { panic!() };
        assert_eq!((info.width, info.height), (UInt::new(3), UInt::new(2)));
    }
}
