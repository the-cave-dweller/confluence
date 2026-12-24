//! Stickers: the files themselves, and keeping the user's library in step with
//! the favourites and recents of the phone.
//!
//! A sticker is known by the SHA-256 of its file. The side store remembers the
//! media keys of every sticker that may have to be downloaded or, once starred
//! here, described to the other devices.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::{ImageFormat, RgbaImage, imageops};
use sha2::{Digest, Sha256};
use confluence_core::model::{StickerInfo, Timestamp};
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::{FavoriteStickerUpdate, RemoveRecentStickerUpdate};
use whatsapp_rust::waproto::codec;
use whatsapp_rust::{AppStateResyncMode, WAPatchName, schemas, webp};

use crate::background::Errand;
use crate::{appstate, background, media};
use crate::shared::{Shared, check, now_ms};
use crate::store::FAVORITES_REPLAYED;

/// Side of the square every sticker has to fit.
const SIDE: u32 = 512;
/// A download that takes longer is given up so that others get their turn.
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest pack accepted, packed or not.
const MAX_PACK: u64 = 64 * 1024 * 1024;
/// WhatsApp's packs hold 60 stickers and an icon.
const MAX_PACK_FILES: usize = 200;
/// Type of the zipped Lottie animations sold as stickers.
pub const LOTTIE: &str = "application/was";

// Files

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebpInfo {
    pub width: u32,
    pub height: u32,
    pub animated: bool,
}

/// Reads the header of a WebP file; `None` when it is something else.
pub fn webp_info(data: &[u8]) -> Option<WebpInfo> {
    if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WEBP" {
        return None;
    }
    let chunk = data.get(20..)?;
    let u24 = |at: usize| Some(u32::from_le_bytes([*chunk.get(at)?, *chunk.get(at + 1)?, *chunk.get(at + 2)?, 0]));
    let (width, height) = match data.get(12..16)? {
        b"VP8X" => (u24(4)? + 1, u24(7)? + 1),
        b"VP8L" if chunk.first() == Some(&0x2f) => {
            let bits = u32::from_le_bytes(chunk.get(1..5)?.try_into().ok()?);
            ((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
        }
        b"VP8 " if chunk.get(3..6)? == [0x9d, 0x01, 0x2a] => {
            // The two high bits of each side are a scaling hint.
            let side = |at: usize| Some(u32::from(u16::from_le_bytes([*chunk.get(at)?, *chunk.get(at + 1)?]) & 0x3fff));
            (side(6)?, side(8)?)
        }
        _ => return None,
    };
    Some(WebpInfo { width, height, animated: webp::is_animated(data) })
}

/// Emojis and description that sticker makers write into the file itself, as
/// JSON behind an EXIF header.
fn file_keywords(data: &[u8]) -> Vec<String> {
    let mut at = 12;
    let exif = loop {
        let Some(header) = data.get(at..at + 8) else { return Vec::new() };
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let body = &data[at + 8..];
        if &header[..4] == b"EXIF" {
            break &body[..size.min(body.len())];
        }
        if size >= body.len() {
            return Vec::new();
        }
        at += 8 + size + size % 2;
    };
    let (Some(from), Some(to)) = (exif.iter().position(|b| *b == b'{'), exif.iter().rposition(|b| *b == b'}')) else {
        return Vec::new();
    };
    let json: serde_json::Value = exif.get(from..=to).and_then(|j| serde_json::from_slice(j).ok()).unwrap_or_default();
    let emojis = json["emojis"].as_array().into_iter().flatten().filter_map(|e| e.as_str());
    keywords(emojis, json["accessibility-text"].as_str())
}

/// Makes a file fit to be sent as a sticker. WebP goes through untouched.
pub fn prepare(bytes: Vec<u8>) -> Result<(Vec<u8>, WebpInfo)> {
    if let Some(info) = webp_info(&bytes) {
        return Ok((bytes, info));
    }
    let picture = image::load_from_memory(&bytes).context("not a picture that can become a sticker")?;
    let picture = picture.resize(SIDE, SIDE, imageops::FilterType::Lanczos3).to_rgba8();
    let mut square = RgbaImage::new(SIDE, SIDE);
    let margin = |side: u32| i64::from((SIDE - side) / 2);
    imageops::overlay(&mut square, &picture, margin(picture.width()), margin(picture.height()));
    let mut out = std::io::Cursor::new(Vec::new());
    square.write_to(&mut out, ImageFormat::WebP)?;
    Ok((out.into_inner(), WebpInfo { width: SIDE, height: SIDE, animated: false }))
}

/// WhatsApp's name for a sticker: the base64 SHA-256 of its file.
pub fn file_hash(bytes: &[u8]) -> String {
    BASE64.encode(Sha256::digest(bytes))
}

// What the phone says about them

/// Cleans up what a sticker is said to stand for: one line each, no repeats.
fn keywords<'a>(emojis: impl Iterator<Item = &'a str>, label: Option<&'a str>) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in emojis.chain(label) {
        let word = word.split_whitespace().collect::<Vec<_>>().join(" ");
        if !word.is_empty() && !words.contains(&word) {
            words.push(word);
        }
    }
    words
}

/// A sticker as the side store keeps it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Record {
    pub hash: String,
    /// Encoded message with the media keys; empty until a file from elsewhere
    /// is uploaded.
    pub proto: Vec<u8>,
    pub favorite: bool,
    /// When it was last sent; zero when never.
    pub used_ts: Timestamp,
    /// Local copy, once there is one.
    pub path: Option<String>,
    /// Emojis and descriptions it came with.
    pub keywords: Vec<String>,
    /// Put among the favourites of the account by the sticker sync. WhatsApp
    /// has one list for them and for what the user likes: only this tells
    /// them apart.
    pub copy: bool,
}

impl Record {
    /// Whether the other devices show it among their favourites.
    pub fn starred(&self) -> bool {
        self.favorite || self.copy
    }

    /// Whether it belongs in the user's library.
    pub fn wanted(&self) -> bool {
        self.favorite || self.used_ts > 0
    }
}

/// Phones have sent these times both in seconds and in milliseconds.
fn millis(ts: Option<i64>) -> Timestamp {
    match ts.unwrap_or(0) {
        t if t <= 0 => 0,
        t if t < 100_000_000_000 => t * 1000,
        t => t,
    }
}

/// Whether a description has all a download needs, and is something the
/// library can hold: Lottie animations are not pictures.
fn usable(s: &wa::message::StickerMessage) -> bool {
    let set = |b: Option<&[u8]>| b.is_some_and(|b| !b.is_empty());
    s.is_lottie != Some(true)
        && s.mimetype.as_deref() != Some(LOTTIE)
        && s.direct_path.as_deref().is_some_and(|p| !p.is_empty())
        && set(s.media_key.as_deref())
        && set(s.file_enc_sha256.as_deref())
        && s.file_sha256.as_deref().is_some_and(|h| h.len() == 32)
}

fn encode(mut s: wa::message::StickerMessage) -> Vec<u8> {
    // Always false here, but only some sources spell it out.
    s.is_lottie = None;
    let mut m = wa::Message::default();
    m.sticker_message = MessageField::some(s);
    crate::convert::encode_kept(&m)
}

/// A sticker message of a chat.
pub fn from_message(message: &wa::Message, used_ts: Timestamp) -> Option<Record> {
    let s = message.get_base_message().sticker_message.as_option().filter(|s| usable(s))?;
    let hash = BASE64.encode(s.file_sha256.as_deref()?);
    let emojis = s.emojis.as_deref().unwrap_or_default().split([',', ' ']);
    let keywords = keywords(emojis, s.accessibility_label.as_deref());
    Some(Record { hash, proto: encode(s.clone()), used_ts, keywords, ..Record::default() })
}

/// An entry of the lists that come with the history.
pub fn from_metadata(m: &wa::StickerMetadata, favorite: bool) -> Option<Record> {
    let mut s = wa::message::StickerMessage::default();
    s.url = m.url.clone();
    s.direct_path = m.direct_path.clone();
    s.file_sha256 = m.file_sha256.clone();
    s.file_enc_sha256 = m.file_enc_sha256.clone();
    s.media_key = m.media_key.clone();
    s.mimetype = m.mimetype.clone();
    s.file_length = m.file_length;
    s.width = m.width;
    s.height = m.height;
    s.is_lottie = m.is_lottie;
    s.is_avatar = m.is_avatar_sticker;
    if !usable(&s) {
        return None;
    }
    let hash = BASE64.encode(s.file_sha256.as_deref()?);
    Some(Record { hash, proto: encode(s), favorite, used_ts: millis(m.last_sticker_sent_ts), ..Record::default() })
}

/// A newly starred sticker. The file's hash travels in the index only.
pub fn from_action(hash: &str, a: &wa::sync_action_value::StickerAction) -> Option<Record> {
    let mut s = wa::message::StickerMessage::default();
    s.url = a.url.clone();
    s.direct_path = a.direct_path.clone();
    s.file_sha256 = Some(BASE64.decode(hash).ok()?.into());
    s.file_enc_sha256 = a.file_enc_sha256.clone();
    s.media_key = a.media_key.clone();
    s.mimetype = a.mimetype.clone();
    s.file_length = a.file_length;
    s.width = a.width;
    s.height = a.height;
    s.is_lottie = a.is_lottie;
    s.is_avatar = a.is_avatar_sticker;
    usable(&s).then(|| Record { hash: hash.to_string(), proto: encode(s), favorite: true, ..Record::default() })
}

/// The reverse: how a sticker is starred or unstarred for the other devices.
pub fn to_action(record: &Record, now: Timestamp) -> Result<wa::SyncActionValue> {
    let m = decode(&record.proto)?;
    let s = m.sticker_message.as_option().context("not a sticker")?;
    let mut a = wa::sync_action_value::StickerAction::default();
    a.url = s.url.clone();
    a.direct_path = s.direct_path.clone();
    a.file_enc_sha256 = s.file_enc_sha256.clone();
    a.media_key = s.media_key.clone();
    a.mimetype = s.mimetype.clone().or_else(|| Some("image/webp".into()));
    a.file_length = s.file_length;
    a.width = s.width;
    a.height = s.height;
    a.is_lottie = Some(false);
    a.is_avatar_sticker = s.is_avatar;
    a.is_favorite = Some(record.starred());
    let mut value = wa::SyncActionValue::default();
    value.sticker_action = MessageField::some(a);
    value.timestamp = Some(now);
    Ok(value)
}

fn encode_message(m: &wa::Message) -> Result<Vec<u8>> {
    Ok(encode(m.sticker_message.as_option().context("not a sticker")?.clone()))
}

fn decode(proto: &[u8]) -> Result<wa::Message> {
    codec::message_decode(proto).map_err(|e| anyhow::anyhow!("stored sticker: {e}"))
}

impl Shared {
    /// Whether the stickers of the account come to the library by themselves.
    pub fn imports_stickers(&self) -> bool {
        self.host.settings().stickers.import
    }

    /// Records what was learned about a sticker and puts it in the library,
    /// right away when its file is here and after a download otherwise.
    pub fn note_sticker(&self, record: Record) {
        let hash = record.hash.clone();
        // Old news, repeated by every full sync, would bring back stickers
        // the user removed from the library.
        if !check("saving a sticker", self.store.note_sticker(&record)) {
            return;
        }
        let Some(known) = check("reading a sticker", self.store.sticker(&hash)).filter(Record::wanted) else { return };
        if !self.imports_stickers() {
            // Kept in mind for when the user wants them here.
            check("saving a sticker", self.store.hold_sticker(&hash));
            return;
        }
        match &known.path {
            Some(path) if Path::new(path).exists() => {
                self.report_sticker(Path::new(path), &known);
            }
            _ => {
                let _ = self.errands.send(Errand::Sticker(hash));
            }
        }
    }

    /// Hands a sticker to the library, with what its file says about it too.
    fn report_sticker(&self, file: &Path, record: &Record) {
        let mut words = record.keywords.clone();
        for word in std::fs::read(file).map(|bytes| file_keywords(&bytes)).unwrap_or_default() {
            if !words.contains(&word) {
                words.push(word);
            }
        }
        let info = StickerInfo {
            favorite: record.favorite,
            used_ts: record.used_ts,
            pack: None,
            keywords: words,
            pack_id: None,
            position: 0,
        };
        self.host.sync_sticker(&self.account, file, info);
    }

    pub fn on_sticker_lists(&self, rest: &wa::HistorySync) {
        let favorites = rest.favorite_stickers.iter().map(|m| (m, true));
        let recents = rest.recent_stickers.iter().map(|m| (m, false));
        for record in favorites.chain(recents).filter_map(|(m, favorite)| from_metadata(m, favorite)) {
            self.note_sticker(record);
        }
    }

    pub fn on_favorite_sticker(&self, u: &FavoriteStickerUpdate) {
        if check("reading a sticker", self.store.sticker_unsent(&u.filehash)) {
            // A choice made here is on its way and is newer than this one.
            return;
        }
        if u.action.is_favorite != Some(true) {
            let known = check("reading a sticker", self.store.sticker(&u.filehash)).unwrap_or_default();
            check("saving a sticker", self.store.unstarred(&u.filehash));
            // A full sync repeats old removals, which say nothing about a
            // sticker starred here only. A copy going away says nothing about
            // what the user likes.
            if self.imports_stickers() && (known.favorite || !(known.copy || u.from_full_sync)) {
                match hex(&u.filehash) {
                    Ok(id) => self.host.unstar_sticker(&id),
                    Err(e) => log::warn!("[whatsapp] unreadable sticker name: {e:#}"),
                }
            }
        } else if let Some(record) = from_action(&u.filehash, &u.action) {
            self.note_sticker(record);
        }
    }

    /// Queues the stickers of a pack someone shared.
    pub fn note_pack(&self, message: &wa::Message) {
        let base = message.get_base_message();
        let Some(pack) = base.sticker_pack_message.as_option() else { return };
        let Some(hash) = pack.file_sha256.as_deref().filter(|h| h.len() == 32).map(|h| BASE64.encode(h)) else {
            return;
        };
        if pack.file_length.unwrap_or(0) > MAX_PACK {
            log::warn!("[whatsapp] a sticker pack is too large");
            return;
        }
        let news = check("saving a sticker pack", self.store.note_pack(&hash, &crate::convert::encode_kept(base)));
        if news && self.imports_stickers() {
            let _ = self.errands.send(Errand::Pack(hash));
        }
    }

    /// The phone took a sticker off the recents. The library of the service
    /// keeps its last use: nothing tells it of this yet.
    pub fn on_recent_sticker_removed(&self, u: &RemoveRecentStickerUpdate) {
        let until = u.action.last_sticker_sent_ts.map_or(Timestamp::MAX, |ts| millis(Some(ts)));
        check("saving a sticker", self.store.forget_sticker_use(&u.filehash, until));
    }

    /// Stars or unstars a file of the library on the user's other devices, now
    /// or with the next connection.
    pub async fn star_sticker(&self, file: &Path, favorite: bool) -> Result<()> {
        let bytes = tokio::fs::read(file).await.with_context(|| file.display().to_string())?;
        let hash = file_hash(&bytes);
        if !self.store.star_sticker(&hash, favorite, true)? {
            if !favorite {
                // WhatsApp never had it.
                return Ok(());
            }
            self.store.star_unknown_sticker(&hash, &file.to_string_lossy(), false)?;
        }
        let _ = self.errands.send(Errand::Star(hash));
        Ok(())
    }

    /// Puts a copy of a file of the library on the account for the sticker
    /// sync, or takes it away again. A favourite of the user's stays one.
    pub async fn copy_sticker(&self, file: &Path, copy: bool) -> Result<()> {
        let bytes = tokio::fs::read(file).await.with_context(|| file.display().to_string())?;
        let hash = file_hash(&bytes);
        if !self.store.copy_sticker(&hash, copy)? {
            if !copy {
                // WhatsApp never had it.
                return Ok(());
            }
            self.store.star_unknown_sticker(&hash, &file.to_string_lossy(), true)?;
        }
        if self.store.sticker_unsent(&hash)? {
            let _ = self.errands.send(Errand::Star(hash));
        }
        Ok(())
    }

    /// Takes a sticker off the recents of the account, on every device of it.
    pub async fn remove_recent_sticker(&self, hash: &str, used_ts: Timestamp) -> Result<()> {
        let known = self.store.sticker(hash)?.map_or(0, |s| s.used_ts);
        let until = known.max(used_ts);
        let value = no_longer_recent(until, now_ms());
        let send = |client: Arc<Client>| async move {
            client.send_app_state_action(&schemas::REMOVE_RECENT_STICKER, &[hash], &value).await
        };
        appstate::write(self, schemas::REMOVE_RECENT_STICKER.collection, send, |()| {
            check("saving a sticker", self.store.forget_sticker_use(hash, until));
        })
        .await
    }

    /// The same for all of them, slowly: a list of them is long.
    pub async fn remove_recent_stickers(&self) -> Result<()> {
        for (n, hash) in self.store.recent_stickers()?.iter().enumerate() {
            if n > 0 {
                tokio::time::sleep(background::PAUSE).await;
            }
            self.remove_recent_sticker(hash, 0).await?;
        }
        Ok(())
    }
}

/// How the other devices hear that a sticker used until then is no longer
/// among the recents.
fn no_longer_recent(until: Timestamp, now: Timestamp) -> wa::SyncActionValue {
    let mut a = wa::sync_action_value::RemoveRecentStickerAction::default();
    a.last_sticker_sent_ts = Some(until);
    let mut value = wa::SyncActionValue::default();
    value.remove_recent_sticker_action = MessageField::some(a);
    value.timestamp = Some(now);
    value
}

/// Tells the server about a star set here.
pub async fn send_star(shared: &Shared, client: &Client, hash: &str) -> Result<()> {
    if !shared.store.sticker_unsent(hash)? {
        return Ok(());
    }
    let Some(mut record) = shared.store.sticker(hash)? else { return Ok(()) };
    if record.proto.is_empty() {
        if !record.starred() {
            // Unstarred again before WhatsApp got to know it.
            return shared.store.star_sent(hash, false);
        }
        let file = record.path.take().unwrap_or_default();
        let bytes = tokio::fs::read(&file).await.unwrap_or_default();
        if webp_info(&bytes).is_none() || file_hash(&bytes) != hash {
            log::warn!("[whatsapp] a favourite sticker is gone or not WebP, it stays on this device");
            return shared.store.star_sent(hash, true);
        }
        record.proto = encode_message(&media::sticker(client, bytes).await?)?;
        // Kept, so that a failure below does not upload it again.
        shared.store.set_sticker_proto(hash, &record.proto)?;
        let now = shared.store.sticker(hash)?.unwrap_or_default();
        (record.favorite, record.copy) = (now.favorite, now.copy);
    }
    let value = to_action(&record, now_ms())?;
    let send = |client: Arc<Client>| async move {
        client.send_app_state_action(&schemas::FAVORITE_STICKER, &[hash], &value).await
    };
    appstate::write_raw(shared, schemas::FAVORITE_STICKER.collection, send, |()| {
        // Still to be sent if the user changed their mind meanwhile.
        check("saving a sticker", shared.store.star_sent(hash, record.starred()));
    })
    .await
}

/// Downloads a sticker the phone told about and adds it to the library.
pub async fn fetch(shared: &Shared, client: &Client, hash: &str) -> Result<()> {
    let Some(record) = shared.store.sticker(hash)?.filter(Record::wanted) else { return Ok(()) };
    let path = match record.path.map(PathBuf::from).filter(|p| p.exists()) {
        Some(path) => path,
        None => {
            // Counted first, so that a file that breaks us is not tried forever.
            shared.store.sticker_tried(hash)?;
            let path = shared.media_dir().join(format!("sticker-{}.webp", hex(hash)?));
            let message = decode(&record.proto)?;
            tokio::time::timeout(FETCH_TIMEOUT, media::download(client, &message, &path, Box::new(|_| {})))
                .await
                .context("the download took too long")??;
            if webp_info(&tokio::fs::read(&path).await?).is_none() {
                let _ = tokio::fs::remove_file(&path).await;
                bail!("a sticker is not a WebP file");
            }
            shared.store.set_sticker_path(hash, &path.to_string_lossy())?;
            path
        }
    };
    if !shared.imports_stickers() {
        // Turned off meanwhile.
        return shared.store.hold_sticker(hash);
    }
    // Read again: it may have been starred or removed during the download.
    if let Some(now) = shared.store.sticker(hash)?.filter(Record::wanted) {
        shared.report_sticker(&path, &now);
    }
    Ok(())
}

/// Downloads a pack and hands its stickers to the library.
pub async fn fetch_pack(shared: &Shared, client: &Client, hash: &str) -> Result<()> {
    let Some(proto) = shared.store.pack(hash)? else { return Ok(()) };
    shared.store.pack_tried(hash)?;
    let message = decode(&proto)?;
    let pack = message.sticker_pack_message.as_option().context("not a sticker pack")?;
    let archive = shared.media_dir().join(format!("pack-{}.zip", hex(hash)?));
    tokio::time::timeout(FETCH_TIMEOUT, media::download(client, &message, &archive, Box::new(|_| {})))
        .await
        .context("the download took too long")??;
    let file = archive.clone();
    let tray = pack.tray_icon_file_name.clone().unwrap_or_default();
    let words = pack_keywords(pack);
    let stickers = tokio::task::spawn_blocking(move || {
        let stickers = std::fs::File::open(&file).map_err(Into::into).and_then(|f| unpack(f, &tray, &words));
        let _ = std::fs::remove_file(&file);
        stickers
    })
    .await??;
    if !shared.imports_stickers() {
        return Ok(());
    }
    shared.keep_pack(pack.name.as_deref().unwrap_or_default(), &stickers)?;
    shared.store.pack_done(hash)
}

/// What each file of a pack stands for.
fn pack_keywords(pack: &wa::message::StickerPackMessage) -> HashMap<String, Vec<String>> {
    let entry = |s: &wa::message::sticker_pack_message::Sticker| {
        let words = keywords(s.emojis.iter().map(|e| &**e), s.accessibility_label.as_deref());
        Some((s.file_name.clone()?, words))
    };
    pack.stickers.iter().filter_map(entry).collect()
}

/// A sticker of a pack and what it stands for.
type Packed = (Vec<u8>, Vec<String>);

/// The WebP files of a pack, without its icon. Animations we cannot draw are
/// left out.
fn unpack(archive: impl Read + Seek, tray: &str, words: &HashMap<String, Vec<String>>) -> Result<Vec<Packed>> {
    let mut archive = zip::ZipArchive::new(archive).context("not a sticker pack")?;
    let mut stickers = Vec::new();
    // The sizes an archive declares cannot be trusted.
    let mut left = MAX_PACK;
    for i in 0..archive.len().min(MAX_PACK_FILES) {
        let entry = archive.by_index(i)?;
        let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
        if name == tray {
            continue;
        }
        let mut bytes = Vec::new();
        entry.take(left + 1).read_to_end(&mut bytes)?;
        left = left.checked_sub(bytes.len() as u64).context("the sticker pack is too large")?;
        if webp_info(&bytes).is_some() {
            let words = words.get(&name).filter(|w| !w.is_empty()).cloned().unwrap_or_else(|| file_keywords(&bytes));
            stickers.push((bytes, words));
        }
    }
    Ok(stickers)
}

impl Shared {
    fn keep_pack(&self, name: &str, stickers: &[Packed]) -> Result<()> {
        let name = Some(name.trim()).filter(|n| !n.is_empty()).unwrap_or("WhatsApp");
        for (bytes, words) in stickers {
            // The library makes its own copy.
            let file = self.media_dir().join(format!("pack-{}.webp", hex(&file_hash(bytes))?));
            std::fs::write(&file, bytes)?;
            let info = StickerInfo { pack: Some(name.to_string()), keywords: words.clone(), ..StickerInfo::default() };
            self.host.sync_sticker(&self.account, &file, info);
            let _ = std::fs::remove_file(&file);
        }
        Ok(())
    }
}

/// Has the server repeat the favourites, once, for accounts whose first sync
/// happened before stickers were kept.
pub async fn replay_favorites(shared: &Shared, client: &Client) -> Result<()> {
    if shared.store.is_done(FAVORITES_REPLAYED)? {
        return Ok(());
    }
    // Not under a timeout: cutting it short would leave a half applied state.
    let report = client.resync_app_state([WAPatchName::RegularLow], AppStateResyncMode::Snapshot).await?;
    if !report.retryable.is_empty() || !report.skipped.is_empty() {
        bail!("the favourite stickers did not come, asking again with the next connection");
    }
    // A refusal is final, so it counts as done too.
    shared.store.set_done(FAVORITES_REPLAYED)
}

/// Hashes contain slashes in base64.
fn hex(hash: &str) -> Result<String> {
    Ok(BASE64.decode(hash)?.iter().map(|b| format!("{b:02x}")).collect())
}

/// The reverse.
pub fn from_hex(id: &str) -> Result<String> {
    let byte = |at: usize| id.get(at..at + 2).and_then(|b| u8::from_str_radix(b, 16).ok());
    let bytes: Option<Vec<u8>> = (0..id.len()).step_by(2).map(byte).collect();
    Ok(BASE64.encode(bytes.filter(|b| b.len() == 32).context("not a sticker")?))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn metadata(fill: u8) -> wa::StickerMetadata {
        let mut m = wa::StickerMetadata::default();
        m.direct_path = Some("/v/sticker".into());
        m.file_sha256 = Some(vec![fill; 32].into());
        m.file_enc_sha256 = Some(vec![2; 32].into());
        m.media_key = Some(vec![3; 32].into());
        m.mimetype = Some("image/webp".into());
        m.width = Some(512);
        m.height = Some(500);
        m.last_sticker_sent_ts = Some(1_700_000_000);
        m
    }

    fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = name.to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out.resize(out.len() + body.len() % 2, 0);
        out
    }

    fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        body.extend(chunks.concat());
        chunk(b"RIFF", &body)
    }

    #[test]
    fn headers_of_the_three_kinds_of_webp() {
        let info = |width, height, animated| Some(WebpInfo { width, height, animated });
        // Sides are stored minus one: 512 x 300.
        let extended = |flags| chunk(b"VP8X", &[flags, 0, 0, 0, 0xff, 1, 0, 0x2b, 1, 0]);
        assert_eq!(webp_info(&webp(&[extended(0)])), info(512, 300, false));
        assert_eq!(webp_info(&webp(&[extended(2), chunk(b"ANIM", &[0; 6])])), info(512, 300, true));
        // Some encoders forget the flag.
        assert_eq!(webp_info(&webp(&[extended(0), chunk(b"ANIM", &[0; 6])])), info(512, 300, true));
        let lossy = chunk(b"VP8 ", &[0, 0, 0, 0x9d, 1, 0x2a, 0, 2, 0x2c, 0x41]);
        assert_eq!(webp_info(&webp(&[lossy])), info(512, 300, false));
        let mut lossless = std::io::Cursor::new(Vec::new());
        RgbaImage::new(33, 7).write_to(&mut lossless, ImageFormat::WebP).unwrap();
        assert_eq!(webp_info(lossless.get_ref()), info(33, 7, false));
        assert_eq!(webp_info(b"RIFF\0\0\0\0WEBPVP8X"), None);
        assert_eq!(webp_info(b"\x89PNG"), None);
    }

    #[test]
    fn webp_is_sent_untouched_and_pictures_become_squares() {
        let original = webp(&[chunk(b"VP8X", &[2, 0, 0, 0, 9, 0, 0, 9, 0, 0])]);
        let (bytes, info) = prepare(original.clone()).unwrap();
        assert_eq!((bytes, info.width, info.animated), (original, 10, true));

        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(100, 50, image::Rgba([255, 0, 0, 255])).write_to(&mut png, ImageFormat::Png).unwrap();
        let (bytes, info) = prepare(png.into_inner()).unwrap();
        assert_eq!(webp_info(&bytes), Some(info));
        let picture = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(picture.dimensions(), (512, 512));
        assert_eq!((picture.get_pixel(256, 0)[3], picture.get_pixel(256, 256)[3]), (0, 255));
        assert!(prepare(b"text".to_vec()).is_err());
    }

    #[test]
    fn packs_unpack_without_their_icon() {
        use whatsapp_rust::sticker_pack::{StickerInput, create_sticker_pack_zip};
        let square = |fill| {
            let mut out = std::io::Cursor::new(Vec::new());
            RgbaImage::from_pixel(4, 4, image::Rgba([fill; 4])).write_to(&mut out, ImageFormat::WebP).unwrap();
            out.into_inner()
        };
        let (a, b, icon) = (square(10), square(200), square(90));
        let laugh = StickerInput::new(&a).with_emojis(vec!["😂".into()]).with_accessibility_label("a cat".into());
        let inputs = [laugh, StickerInput::new(b"not webp"), StickerInput::new(&b)];
        let made = create_sticker_pack_zip("P1", &inputs, &icon).unwrap();
        let mut pack = wa::message::StickerPackMessage::default();
        pack.stickers = made.stickers;
        let words = pack_keywords(&pack);
        let got = unpack(std::io::Cursor::new(made.zip_bytes), &made.tray_icon_file_name, &words).unwrap();
        assert_eq!(got, [(a, vec!["😂".to_string(), "a cat".into()]), (b, vec![])]);
        assert!(unpack(std::io::Cursor::new(b"garbage".to_vec()), "", &words).is_err());
    }

    #[test]
    fn keywords_come_from_the_file_and_the_message() {
        let mut exif = b"II*\0\x08\0\0\0\x01\0AW\x07\0".to_vec();
        exif.extend(r#"{"sticker-pack-name":"Cats","emojis":["😂","😂","🐱"],"accessibility-text":"a  cat"}"#.bytes());
        let picture = chunk(b"VP8X", &[0; 10]);
        assert_eq!(file_keywords(&webp(&[picture.clone(), chunk(b"EXIF", &exif)])), ["😂", "🐱", "a cat"]);
        assert!(file_keywords(&webp(&[picture.clone(), chunk(b"EXIF", b"}{")])).is_empty());
        assert!(file_keywords(&webp(&[picture])).is_empty());
        assert!(file_keywords(b"RIFF").is_empty());

        let mut m = decode(&from_metadata(&metadata(1), false).unwrap().proto).unwrap();
        let s = m.sticker_message.as_option_mut().unwrap();
        s.emojis = Some("😂,🐱".into());
        s.accessibility_label = Some("a cat".into());
        assert_eq!(from_message(&m, 0).unwrap().keywords, ["😂", "🐱", "a cat"]);
    }

    #[test]
    fn hashes_are_spelled_like_whatsapp_does() {
        assert_eq!(file_hash(b""), "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
        assert!(hex(&file_hash(b"")).unwrap().starts_with("e3b0c442"));
        assert_eq!(from_hex(&hex(&file_hash(b"")).unwrap()).unwrap(), file_hash(b""));
        assert!(from_hex("e3b0c442").is_err() && from_hex(&"x".repeat(64)).is_err() && from_hex("eñ").is_err());
    }

    #[test]
    fn phone_lists_convert() {
        let r = from_metadata(&metadata(1), false).unwrap();
        assert_eq!((r.hash.as_str(), r.used_ts), (BASE64.encode([1; 32]).as_str(), 1_700_000_000_000));
        let m = decode(&r.proto).unwrap();
        let s = m.sticker_message.as_option().unwrap();
        assert_eq!((s.direct_path.as_deref(), s.height), (Some("/v/sticker"), Some(500)));
        // The same sticker in a chat is the same record.
        assert_eq!(from_message(&m, 0).unwrap().hash, r.hash);

        let mut lottie = metadata(1);
        lottie.is_lottie = Some(true);
        assert!(from_metadata(&lottie, true).is_none());
        let mut keyless = metadata(1);
        keyless.media_key = None;
        assert!(from_metadata(&keyless, true).is_none());
        assert_eq!((millis(None), millis(Some(-5)), millis(Some(1_700_000_000_123))), (0, 0, 1_700_000_000_123));
    }

    #[test]
    fn stars_go_out_and_come_back() {
        let sent = from_metadata(&metadata(7), true).unwrap();
        let value = to_action(&sent, 5).unwrap();
        assert_eq!(value.timestamp, Some(5));
        let action = value.sticker_action.as_option().unwrap();
        assert_eq!(action.is_favorite, Some(true));
        let back = from_action(&sent.hash, action).unwrap();
        assert_eq!((back.hash, back.proto, back.favorite, back.used_ts), (sent.hash, sent.proto, true, 0));
        assert!(from_action("not base64!", action).is_none());

        // A copy of the sticker sync has its star on the phone as well.
        let copy = Record { favorite: false, copy: true, ..from_metadata(&metadata(7), false).unwrap() };
        assert_eq!(to_action(&copy, 5).unwrap().sticker_action.as_option().unwrap().is_favorite, Some(true));
        let gone = Record { copy: false, ..copy };
        assert_eq!(to_action(&gone, 5).unwrap().sticker_action.as_option().unwrap().is_favorite, Some(false));
    }

    #[test]
    fn a_removed_recent_names_its_last_use() {
        let value = no_longer_recent(1_700_000_000_123, 5);
        assert_eq!(value.timestamp, Some(5));
        let action = value.remove_recent_sticker_action.as_option().unwrap();
        // In milliseconds, as the phone writes it.
        assert_eq!(action.last_sticker_sent_ts, Some(1_700_000_000_123));
    }
}
