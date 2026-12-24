//! Stickers: keeping the user's library in step with the favourites, recents
//! and packs of the account.
//!
//! Telegram numbers its stickers and the library knows them by the SHA-256 of
//! their file, so the side store keeps both. The library holds WebP files;
//! stickers in Telegram's own moving formats are converted.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use grammers_tl_types as tl;
use image::{AnimationDecoder, ImageFormat, RgbaImage, imageops};
use sha2::{Digest, Sha256};
use confluence_convert::Animated;
use confluence_core::model::*;
use tokio::sync::mpsc;

use crate::background::{PAUSE, persist, retry_after};
use crate::link::{Link, cause, flood_wait, is};
use crate::shared::{Shared, check, now_ms};
use crate::{media, mirror, words};
use crate::store::Pack;

/// Side of the square every sticker has to fit.
const SIDE: u32 = 512;
/// A download that takes longer is given up so that others get their turn.
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// No still sticker of Telegram comes close.
const MAX_SIZE: i64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Errand {
    Favorites,
    Recents,
    Packs,
    /// Tell the server about a star set here.
    Star(i64),
    /// Send the server the favourites it has never seen.
    Uploads,
    /// Convert the moving sticker of a message.
    Animate { chat: i64, id: i32 },
    /// There is something new to download.
    Downloads,
}

impl Errand {
    /// Whether it brings the stickers of the account into the library.
    pub fn imports(&self) -> bool {
        matches!(self, Errand::Favorites | Errand::Recents | Errand::Packs | Errand::Downloads)
    }
}

/// A sticker as the side store keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    pub doc: i64,
    pub access_hash: i64,
    /// Permit to use the document; expires after some hours.
    pub reference: Vec<u8>,
    pub dc: i32,
    pub size: i64,
    pub mime: String,
    pub set: Option<(i64, i64)>,
    pub favorite: bool,
    /// When it was last sent; zero when never.
    pub used_ts: Timestamp,
    pub pack: Option<String>,
    /// The emojis it stands for.
    pub keywords: Vec<String>,
    /// SHA-256 of the file in hexadecimal, and the file, once it is here.
    pub hash: Option<String>,
    pub path: Option<String>,
}

impl Record {
    /// Whether it belongs in the user's library.
    pub fn wanted(&self) -> bool {
        self.favorite || self.used_ts > 0 || self.pack.is_some()
    }

    pub fn input(&self) -> tl::enums::InputDocument {
        tl::types::InputDocument {
            id: self.doc,
            access_hash: self.access_hash,
            file_reference: self.reference.clone(),
        }
        .into()
    }

    fn info(&self) -> StickerInfo {
        StickerInfo {
            favorite: self.favorite,
            used_ts: self.used_ts,
            pack: self.pack.clone(),
            keywords: self.keywords.clone(),
            pack_id: None,
            position: 0,
        }
    }
}

// Files

pub fn file_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// How a sticker moves, for the formats that need converting.
fn moving(mime: &str) -> Option<Animated> {
    match mime {
        crate::convert::TGS => Some(Animated::Lottie),
        "video/webm" => Some(Animated::Webm),
        _ => None,
    }
}

fn suffix(kind: Option<Animated>) -> &'static str {
    match kind {
        None => "webp",
        Some(Animated::Lottie) => "tgs",
        Some(Animated::Webm) => "webm",
    }
}

/// The file of a sticker as Telegram has it, when it is here.
pub fn original(shared: &Shared, d: &tl::types::Document) -> Option<PathBuf> {
    Some(file(shared, d.id).with_extension(suffix(moving(&d.mime_type)))).filter(|p| p.exists())
}

/// Where the file of a sticker goes.
pub fn file(shared: &Shared, doc: i64) -> PathBuf {
    shared.media_dir().join(format!("sticker-{doc}.webp"))
}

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
    let still = |width, height| Some(WebpInfo { width, height, animated: false });
    match data.get(12..16)? {
        b"VP8X" => Some(WebpInfo { width: u24(4)? + 1, height: u24(7)? + 1, animated: chunk.first()? & 2 != 0 }),
        b"VP8L" if chunk.first() == Some(&0x2f) => {
            let bits = u32::from_le_bytes(chunk.get(1..5)?.try_into().ok()?);
            still((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
        }
        b"VP8 " if chunk.get(3..6)? == [0x9d, 0x01, 0x2a] => {
            // The two high bits of each side are a scaling hint.
            let side = |at: usize| Some(u32::from(u16::from_le_bytes([*chunk.get(at)?, *chunk.get(at + 1)?]) & 0x3fff));
            still(side(6)?, side(8)?)
        }
        _ => None,
    }
}

/// Makes a file fit to be sent as a sticker. WebP goes through untouched.
fn prepare(bytes: Vec<u8>) -> Result<(Vec<u8>, WebpInfo)> {
    if let Some(info) = webp_info(&bytes) {
        return Ok((bytes, info));
    }
    let picture = image::load_from_memory(&bytes).context(words::NOT_A_STICKER_PICTURE)?;
    let picture = picture.resize(SIDE, SIDE, imageops::FilterType::Lanczos3).to_rgba8();
    let mut square = RgbaImage::new(SIDE, SIDE);
    let margin = |side: u32| i64::from((SIDE - side) / 2);
    imageops::overlay(&mut square, &picture, margin(picture.width()), margin(picture.height()));
    let mut out = std::io::Cursor::new(Vec::new());
    square.write_to(&mut out, ImageFormat::WebP)?;
    Ok((out.into_inner(), WebpInfo { width: SIDE, height: SIDE, animated: false }))
}

// What Telegram says about them

/// A sticker the library can hold, as it is or converted.
pub fn from_document(d: &tl::types::Document) -> Option<Record> {
    let sticker = d.attributes.iter().find_map(|a| match a {
        tl::enums::DocumentAttribute::Sticker(s) => Some(s),
        _ => None,
    })?;
    if (d.mime_type != "image/webp" && moving(&d.mime_type).is_none()) || d.size > MAX_SIZE {
        return None;
    }
    Some(Record {
        doc: d.id,
        access_hash: d.access_hash,
        reference: d.file_reference.clone(),
        dc: d.dc_id,
        size: d.size,
        mime: d.mime_type.clone(),
        set: match &sticker.stickerset {
            tl::enums::InputStickerSet::Id(s) => Some((s.id, s.access_hash)),
            _ => None,
        },
        keywords: Some(sticker.alt.trim()).filter(|a| !a.is_empty()).map(str::to_string).into_iter().collect(),
        ..Record::default()
    })
}

fn records(documents: &[tl::enums::Document]) -> impl Iterator<Item = Record> {
    documents.iter().filter_map(|d| match d {
        tl::enums::Document::Document(d) => from_document(d),
        tl::enums::Document::Empty(_) => None,
    })
}

/// What it means that a favourite is no longer in the server's list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Another device removed it.
    Removed,
    /// Only a few fit, and a new one from here pushed it out. The user did not
    /// ask for that.
    PushedOut,
}

impl Shared {
    /// Records what was learned about a sticker and puts it in the library,
    /// right away when its file is here and after a download otherwise.
    pub fn note_sticker(&self, record: &Record) {
        if !self.imports_stickers() {
            // Only what it takes to show and to send it. That it is for the
            // library is news again when the user wants them there.
            let known = Record { favorite: false, used_ts: 0, pack: None, ..record.clone() };
            check("saving a sticker", self.store.note_sticker(&known));
            return;
        }
        // Old news, repeated by every sync, would bring back stickers the user
        // removed from the library.
        if !check("saving a sticker", self.store.note_sticker(record)) {
            return;
        }
        let known = check("reading a sticker", self.store.sticker(record.doc));
        let Some(known) = known.filter(|k| k.wanted() && !self.is_stray_copy(k)) else { return };
        match &known.path {
            Some(path) if Path::new(path).exists() => {
                self.host.sync_sticker(&self.account, Path::new(path), known.info());
            }
            _ => self.sticker_errand(Errand::Downloads),
        }
    }

    /// Whether a sticker is one of the account's own copies of a library
    /// file, in a moving format, without the file known for it here being the
    /// one it was made from. Downloaded and converted back it is another
    /// file, which the library would take for a new sticker and the sticker
    /// sync would copy to every network.
    fn is_stray_copy(&self, record: &Record) -> bool {
        let Some((set, _)) = record.set.filter(|_| moving(&record.mime).is_some()) else { return false };
        if !self.is_own_set(set) {
            return false;
        }
        let made_from = record.hash.as_deref().and_then(|hash| check("reading a sticker", self.store.mirrored(hash)));
        made_from.is_none_or(|(doc, _)| doc != record.doc)
    }

    fn is_own_set(&self, id: i64) -> bool {
        check("reading the own sticker packs", self.store.own_sets()).iter().any(|s| s.id == id)
    }

    /// Takes over the server's list of favourites.
    pub fn on_favorites(&self, documents: &[tl::enums::Document], missing: Missing) {
        let mut listed = HashSet::new();
        for record in records(documents) {
            listed.insert(record.doc);
            // A choice made here is on its way and is newer than the list.
            let favorite = !check("reading a sticker", self.store.star_unsent(record.doc));
            self.note_sticker(&Record { favorite, ..record });
        }
        for gone in check("reading the stickers", self.store.favorite_stickers()) {
            if listed.contains(&gone.doc) || check("reading a sticker", self.store.star_unsent(gone.doc)) {
                continue;
            }
            check("saving a sticker", self.store.star_sticker(gone.doc, false, false));
            let Some(hash) = gone.hash.filter(|_| missing == Missing::Removed) else { continue };
            // The same picture may be in several packs.
            if !check("reading a sticker", self.store.stickers_with(&hash)).iter().any(|s| s.favorite) {
                self.host.unstar_sticker(&hash);
            }
        }
    }

    pub fn on_recents(&self, documents: &[tl::enums::Document], dates: &[i32]) {
        for (document, date) in documents.iter().zip(dates) {
            for record in records(std::slice::from_ref(document)) {
                self.note_sticker(&Record { used_ts: i64::from(*date) * 1000, ..record });
            }
        }
    }

    pub fn on_packs(&self, sets: &[tl::enums::StickerSet]) {
        // The sets this account made from the library are told apart first:
        // what is in them came from here and is no pack to bring in.
        check("saving the own sticker packs", mirror::adopt(self, sets));
        for tl::enums::StickerSet::Set(s) in sets {
            if !s.archived && !s.masks && !s.emojis {
                let pack = Pack { id: s.id, access_hash: s.access_hash, title: s.title.clone(), version: s.hash };
                check("saving a sticker pack", self.store.note_pack(&pack));
            }
        }
    }

    pub fn on_pack(&self, set: &tl::types::messages::StickerSet) {
        let tl::enums::StickerSet::Set(info) = &set.set;
        check("saving the own sticker packs", mirror::adopt(self, std::slice::from_ref(&set.set)));
        if self.is_own_set(info.id) {
            // Copies of library files, put there by this device or by another
            // one: which file each one is, and its permit, are the news.
            check("saving the own sticker pack", mirror::learn(self, set));
            return;
        }
        let mut emojis: HashMap<i64, Vec<String>> = HashMap::new();
        for tl::enums::StickerPack::Pack(p) in &set.packs {
            for doc in &p.documents {
                emojis.entry(*doc).or_default().push(p.emoticon.clone());
            }
        }
        for mut record in records(&set.documents) {
            if check("reading a sticker", self.store.is_mirror(record.doc)) {
                // Put there from the library; only its permit is news.
                check("saving a sticker", self.store.note_sticker(&Record { keywords: Vec::new(), ..record }));
                continue;
            }
            record.keywords.extend(emojis.remove(&record.doc).unwrap_or_default());
            record.pack = Some(info.title.clone());
            self.note_sticker(&record);
        }
    }

    /// Stars or unstars a file of the library on the user's other devices, now
    /// or with the next connection.
    pub async fn star_sticker(&self, file: &Path, favorite: bool) -> Result<()> {
        let bytes = tokio::fs::read(file).await.with_context(|| file.display().to_string())?;
        let hash = file_hash(&bytes);
        let known = self.store.stickers_with(&hash)?;
        if favorite && known.is_empty() {
            self.store.owe_upload(&hash, Some(&file.to_string_lossy()))?;
            self.sticker_errand(Errand::Uploads);
            return Ok(());
        }
        self.store.owe_upload(&hash, None)?;
        let affected = known.into_iter().filter(|s| favorite || s.favorite);
        for sticker in affected.take(if favorite { 1 } else { usize::MAX }) {
            if sticker.favorite != favorite {
                self.store.star_sticker(sticker.doc, favorite, true)?;
            }
            self.sticker_errand(Errand::Star(sticker.doc));
        }
        Ok(())
    }
}

// Work in the background

/// Runs apart from everything else: a new account may bring hundreds of
/// downloads.
pub async fn run(shared: Arc<Shared>, mut todo: mpsc::UnboundedReceiver<Errand>) {
    loop {
        // Lists and stars go before the next download.
        let errand = match todo.try_recv() {
            Ok(errand) => errand,
            Err(_) => match next_download(&shared) {
                Some(doc) => {
                    if let Err(e) = persist(&shared, |link| fetch(&shared, link, doc)).await {
                        log::warn!("[telegram] fetching a sticker: {e:#}");
                    }
                    tokio::time::sleep(PAUSE).await;
                    continue;
                }
                None => match todo.recv().await {
                    Some(errand) => errand,
                    None => return,
                },
            },
        };
        // The user may have turned the import off since it was queued.
        if errand == Errand::Downloads || (errand.imports() && !shared.imports_stickers()) {
            continue;
        }
        let shared = &shared;
        let result = persist(shared, |link| {
            let errand = errand.clone();
            async move {
                match errand {
                    Errand::Favorites => read_favorites(shared, &link, Missing::Removed).await,
                    Errand::Recents => read_recents(shared, &link, false).await,
                    Errand::Packs => read_packs(shared, &link).await,
                    Errand::Star(doc) => send_star(shared, &link, doc).await,
                    Errand::Uploads => send_uploads(shared, &link).await,
                    Errand::Animate { chat, id } => media::animate(shared, &link, chat, id).await,
                    Errand::Downloads => Ok(()),
                }
            }
        })
        .await;
        if let Err(e) = result {
            log::warn!("[telegram] stickers, {errand:?}: {e:#}");
        }
        tokio::time::sleep(PAUSE).await;
    }
}

/// The next sticker of the account that is to come here.
fn next_download(shared: &Shared) -> Option<i64> {
    shared.imports_stickers().then(|| check("reading the stickers", shared.store.next_sticker())).flatten()
}

/// Queues all there is to do after connecting. With the import off that is
/// only what the user did here.
pub fn resume(shared: &Shared) {
    // Choices made here go first, or the lists would undo them.
    for doc in check("reading the stickers", shared.store.unsent_stars()) {
        shared.sticker_errand(Errand::Star(doc));
    }
    for errand in [Errand::Uploads, Errand::Favorites, Errand::Recents, Errand::Packs, Errand::Downloads] {
        shared.sticker_errand(errand);
    }
}

async fn read_favorites(shared: &Shared, link: &Link, missing: Missing) -> Result<()> {
    let hash = shared.store.number("faved_hash")?.unwrap_or(0);
    match link.call_now(&tl::functions::messages::GetFavedStickers { hash }).await? {
        tl::enums::messages::FavedStickers::NotModified => {}
        tl::enums::messages::FavedStickers::Stickers(s) => {
            shared.on_favorites(&s.stickers, missing);
            // Kept last, so that a list cut short is read again. So is one that
            // came when it was no longer wanted.
            if shared.imports_stickers() {
                shared.store.set_number("faved_hash", s.hash)?;
            }
        }
    }
    Ok(())
}

async fn read_recents(shared: &Shared, link: &Link, again: bool) -> Result<()> {
    let hash = if again { 0 } else { shared.store.number("recent_hash")?.unwrap_or(0) };
    match link.call_now(&tl::functions::messages::GetRecentStickers { attached: false, hash }).await? {
        tl::enums::messages::RecentStickers::NotModified => {}
        tl::enums::messages::RecentStickers::Stickers(s) => {
            shared.on_recents(&s.stickers, &s.dates);
            if shared.imports_stickers() {
                shared.store.set_number("recent_hash", s.hash)?;
            }
        }
    }
    Ok(())
}

async fn read_packs(shared: &Shared, link: &Link) -> Result<()> {
    let hash = shared.store.number("packs_hash")?.unwrap_or(0);
    match link.call(&tl::functions::messages::GetAllStickers { hash }).await? {
        tl::enums::messages::AllStickers::NotModified => {}
        tl::enums::messages::AllStickers::Stickers(s) => {
            {
                let _guard = shared.own_sets.lock().await;
                shared.on_packs(&s.sets);
            }
            shared.store.set_number("packs_hash", s.hash)?;
        }
    }
    for id in shared.store.unread_packs()? {
        let Some(pack) = shared.store.pack(id)? else { continue };
        match read_pack(shared, link, (pack.id, pack.access_hash)).await {
            // Deleted by its author since.
            Err(e) if is(&e, "STICKERSET_INVALID") => {}
            other => other?,
        }
        if !shared.imports_stickers() {
            return Ok(());
        }
        shared.store.pack_synced(id)?;
        tokio::time::sleep(PAUSE).await;
    }
    Ok(())
}

async fn read_pack(shared: &Shared, link: &Link, set: (i64, i64)) -> Result<()> {
    let _guard = shared.own_sets.lock().await;
    read_pack_unguarded(shared, link, set).await
}

async fn read_pack_unguarded(shared: &Shared, link: &Link, set: (i64, i64)) -> Result<()> {
    let stickerset = tl::types::InputStickerSetId { id: set.0, access_hash: set.1 }.into();
    match link.call_now(&tl::functions::messages::GetStickerSet { stickerset, hash: 0 }).await? {
        tl::enums::messages::StickerSet::NotModified => {}
        // Someone else's pack, read only for its permits, does not become one
        // of the user's. Nor does any while they stay out of the library, but
        // for those made from it.
        tl::enums::messages::StickerSet::Set(s) => match shared.store.pack(set.0)? {
            Some(_) if shared.imports_stickers() || shared.is_own_set(set.0) => shared.on_pack(&s),
            _ => records(&s.documents).for_each(|r| {
                if check("reading a sticker", shared.store.sticker(r.doc)).is_some() {
                    shared.note_sticker(&r);
                }
            }),
        },
    }
    Ok(())
}

/// Gets a new permit for a sticker from the list it came from. Does not wait
/// for the server, like the lists it reads: the background work does so by
/// itself, and so does the daemon for what it asked for.
pub async fn renew(shared: &Shared, link: &Link, old: &Record) -> Result<Record> {
    if let Some(set) = old.set {
        read_pack(shared, link, set).await?;
    } else if !shared.imports_stickers() {
        // Only the lists of the account have it, and they are not read.
        bail!(words::STICKER_UNAVAILABLE);
    } else if old.favorite {
        shared.store.set_number("faved_hash", 0)?;
        read_favorites(shared, link, Missing::Removed).await?;
    } else {
        read_recents(shared, link, true).await?;
    }
    let new = shared.store.sticker(old.doc)?.context(words::STICKER_GONE)?;
    if new.reference == old.reference {
        bail!(words::STICKER_UNAVAILABLE);
    }
    Ok(new)
}

/// Downloads a sticker the account told about and adds it to the library.
async fn fetch(shared: &Shared, link: Arc<Link>, doc: i64) -> Result<()> {
    let Some(record) = shared.store.sticker(doc)?.filter(Record::wanted) else { return Ok(()) };
    if shared.is_stray_copy(&record) {
        // Not one for the library, however often the lists name it.
        return shared.store.give_up_sticker(doc);
    }
    // Counted first, so that a file that breaks us is not tried forever.
    shared.store.sticker_tried(doc, true)?;
    let path = match get(shared, &link, record).await {
        Ok(path) => path,
        Err(e) => {
            if retry_after(&e).is_some() {
                shared.store.sticker_tried(doc, false)?;
            } else if is_unconvertible(&e) {
                shared.store.give_up_sticker(doc)?;
            }
            return Err(e);
        }
    };
    deliver(shared, doc, &path)
}

/// Adds a sticker whose file has just come to the library.
pub fn deliver(shared: &Shared, doc: i64, path: &Path) -> Result<()> {
    // Read again: more may be known by now.
    let known = shared.store.sticker(doc)?;
    let Some(record) = known.filter(|r| r.wanted() && !shared.is_stray_copy(r)) else { return Ok(()) };
    if !shared.imports_stickers() {
        // Turned off while it was on its way.
        return shared.store.hold_sticker(doc);
    }
    shared.host.sync_sticker(&shared.account, path, record.info());
    Ok(())
}

async fn get(shared: &Shared, link: &Link, record: Record) -> Result<PathBuf> {
    match obtain(shared, link, &record, &media::unheard).await {
        Err(e) if is(&e, "FILE_REFERENCE_*") => {
            let record = renew(shared, link, &record).await?;
            obtain(shared, link, &record, &media::unheard).await
        }
        done => done,
    }
}

/// A sticker in a format that could not be turned into WebP.
#[derive(Debug)]
struct Unconvertible;

impl std::fmt::Display for Unconvertible {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(words::ANIMATION_UNCONVERTIBLE)
    }
}

pub fn is_unconvertible(e: &anyhow::Error) -> bool {
    e.is::<Unconvertible>()
}

/// Gets the WebP file of a sticker: the one here, or else downloaded and, when
/// it is in a moving format, converted.
pub async fn obtain(shared: &Shared, link: &Link, record: &Record, told: media::Told<'_>) -> Result<PathBuf> {
    if let Some(path) = shared.store.sticker(record.doc)?.and_then(|s| s.path).filter(|p| Path::new(p).exists()) {
        return Ok(path.into());
    }
    let kind = moving(&record.mime);
    let path = file(shared, record.doc);
    let original = path.with_extension(suffix(kind));
    if !original.exists() {
        let location = tl::types::InputDocumentFileLocation {
            id: record.doc,
            access_hash: record.access_hash,
            file_reference: record.reference.clone(),
            thumb_size: String::new(),
        };
        tokio::time::timeout(FETCH_TIMEOUT, media::download(link, record.dc, location.into(), &original, told))
            .await
            .context(words::DOWNLOAD_TOO_SLOW)??;
    }
    finish(shared, record.doc, kind, &original, &path).await?;
    Ok(path)
}

/// Turns a downloaded sticker into the WebP at `path` and records it.
pub async fn finish(shared: &Shared, doc: i64, kind: Option<Animated>, original: &Path, path: &Path) -> Result<()> {
    if let Some(kind) = kind {
        let _one = shared.converting.lock().await;
        // Somebody else may have asked for the same one.
        if !path.exists() {
            let from = original.to_path_buf();
            let webp = tokio::task::spawn_blocking(move || confluence_convert::to_webp(&from, kind))
                .await?
                .map_err(|e| e.context(Unconvertible))?;
            let part = media::Aside::of(path);
            tokio::fs::write(part.path(), webp).await?;
            part.finish(path).await?;
        }
    }
    let bytes = tokio::fs::read(path).await?;
    if webp_info(&bytes).is_none() {
        let _ = tokio::fs::remove_file(path).await;
        bail!(words::STICKER_NOT_WEBP);
    }
    shared.store.set_sticker_file(doc, &file_hash(&bytes), &path.to_string_lossy())
}

/// Tells the server about a star set here.
async fn send_star(shared: &Shared, link: &Link, doc: i64) -> Result<()> {
    if !shared.store.star_unsent(doc)? {
        return Ok(());
    }
    let Some(record) = shared.store.sticker(doc)? else { return Ok(()) };
    let favorite = record.favorite;
    let send = async |r: &Record| -> Result<()> {
        link.call(&tl::functions::messages::FaveSticker { id: r.input(), unfave: !favorite }).await?;
        Ok(())
    };
    let mut result = send(&record).await;
    if result.as_ref().is_err_and(|e| is(e, "FILE_REFERENCE_*")) {
        let record = renew(shared, link, &record).await?;
        result = send(&record).await;
    }
    if let Err(e) = result {
        if cause(&e).is_some() && retry_after(&e).is_none() {
            // Refused; asking with every connection would not change that. The
            // star stays on this device only, so its absence from the server's
            // list must not remove it later.
            shared.store.star_sticker(doc, false, false)?;
        }
        return Err(e);
    }
    if favorite && shared.imports_stickers() {
        read_favorites(shared, link, Missing::PushedOut).await?;
    }
    // Still to be sent if the user changed their mind meanwhile.
    shared.store.star_sent(doc, favorite)
}

/// Uploads the favourites Telegram has never seen, without sending them to
/// anybody, and stars them.
async fn send_uploads(shared: &Shared, link: &Link) -> Result<()> {
    for (hash, path) in shared.store.owed_uploads()? {
        match document(shared, link, Path::new(&path), &hash).await {
            Ok(record) => {
                // Unless its star was taken back during the upload.
                if shared.store.owed_uploads()?.iter().any(|(h, _)| *h == hash) {
                    shared.store.star_sticker(record.doc, true, true)?;
                    shared.sticker_errand(Errand::Star(record.doc));
                }
            }
            Err(e) if retry_after(&e).is_some() => return Err(e),
            Err(e) => log::warn!("[telegram] a favourite stays on this device: {e:#}"),
        }
        shared.store.owe_upload(&hash, None)?;
    }
    Ok(())
}

/// Uploads a library file as a sticker without sending it to anybody, and
/// remembers which document it became.
pub async fn document(shared: &Shared, link: &Link, path: &Path, hash: &str) -> Result<Record> {
    let bytes = tokio::fs::read(path).await.with_context(|| path.display().to_string())?;
    let (media, _) = upload(shared, link, path, bytes, None).await?;
    let request =
        tl::functions::messages::UploadMedia { business_connection_id: None, peer: tl::enums::InputPeer::PeerSelf, media };
    let answer = link.call_now(&request).await?;
    let record = crate::convert::document_of(&answer)
        .and_then(from_document)
        .context(words::STICKER_NOT_TAKEN)?;
    let record = Record {
        hash: Some(hash.to_string()),
        path: Some(path.to_string_lossy().into_owned()),
        // The placeholder's emoji says nothing about it.
        keywords: Vec::new(),
        ..record
    };
    shared.store.note_sticker(&record)?;
    Ok(record)
}

/// Uploads a file in the format Telegram has for it, WebP for still stickers
/// and WebM for moving ones, and tells how many bytes that made.
async fn upload(
    shared: &Shared,
    link: &Link,
    path: &Path,
    bytes: Vec<u8>,
    bound: media::Bound<'_>,
) -> Result<(tl::enums::InputMedia, i64)> {
    let (bytes, info) = tokio::task::spawn_blocking(move || prepare(bytes)).await??;
    if !info.animated {
        return upload_as(shared, link, bytes, "image/webp", (info.width, info.height), bound).await;
    }
    let from = path.to_path_buf();
    let webm = {
        let _one = shared.converting.lock().await;
        tokio::task::spawn_blocking(move || confluence_convert::webp_to_webm(&from))
            .await?
            .map_err(|e| e.context(Unconvertible))?
    };
    upload_as(shared, link, webm, "video/webm", (SIDE, SIDE), bound).await
}

async fn upload_as(
    shared: &Shared,
    link: &Link,
    bytes: Vec<u8>,
    mime: &str,
    size: (u32, u32),
    bound: media::Bound<'_>,
) -> Result<(tl::enums::InputMedia, i64)> {
    let length = bytes.len() as i64;
    let name = if mime == "video/webm" { "sticker.webm" } else { "sticker.webp" };
    let file = media::upload(shared, link, bytes, name, bound).await?;
    let attributes = vec![
        tl::types::DocumentAttributeImageSize { w: size.0 as i32, h: size.1 as i32 }.into(),
        tl::types::DocumentAttributeSticker {
            mask: false,
            alt: String::new(),
            stickerset: tl::enums::InputStickerSet::Empty,
            mask_coords: None,
        }
        .into(),
        tl::types::DocumentAttributeFilename { file_name: name.into() }.into(),
    ];
    Ok((media::uploaded_document(file, mime, attributes, false).into(), length))
}

/// The first frame of an animated WebP, as a still one.
fn first_frame(bytes: &[u8]) -> Result<Vec<u8>> {
    let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes))?;
    let frame = decoder.into_frames().next().context(words::ANIMATION_EMPTY)??;
    let mut out = std::io::Cursor::new(Vec::new());
    frame.into_buffer().write_to(&mut out, ImageFormat::WebP)?;
    Ok(out.into_inner())
}

// Sending

/// A sticker about to be sent.
pub struct Outgoing {
    pub media: tl::enums::InputMedia,
    /// Its number, when Telegram has it already.
    pub doc: Option<i64>,
    /// SHA-256 of the library's file, unless only its first frame was sent.
    pub hash: Option<String>,
    /// Bytes of the document, as the message will have it.
    pub size: i64,
}

fn known_document(record: &Record) -> tl::enums::InputMedia {
    tl::types::InputMediaDocument {
        spoiler: false,
        id: record.input(),
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
        query: None,
    }
    .into()
}

/// Uses the document Telegram has for this file, or uploads it.
pub async fn outgoing(
    shared: &Shared,
    link: &Link,
    path: &str,
    reuse: bool,
    bound: media::Bound<'_>,
) -> Result<Outgoing> {
    let bytes = tokio::fs::read(path).await.with_context(|| path.to_string())?;
    let hash = file_hash(&bytes);
    if reuse && let Some(record) = shared.store.stickers_with(&hash)?.first() {
        let (doc, size) = (Some(record.doc), record.size);
        return Ok(Outgoing { media: known_document(record), doc, hash: Some(hash), size });
    }
    match upload(shared, link, Path::new(path), bytes.clone(), bound).await {
        Err(e) if is_unconvertible(&e) => {
            log::info!("[telegram] sending the first frame of a sticker: {e:#}");
            let still = tokio::task::spawn_blocking(move || first_frame(&bytes)).await??;
            let (media, size) = upload(shared, link, Path::new(path), still, bound).await?;
            Ok(Outgoing { media, doc: None, hash: None, size })
        }
        up => up.map(|(media, size)| Outgoing { media, doc: None, hash: Some(hash), size }),
    }
}

/// Same, after the server refused an old permit.
pub async fn outgoing_again(
    shared: &Shared,
    link: &Link,
    path: &str,
    doc: i64,
    bound: media::Bound<'_>,
) -> Result<Outgoing> {
    if let Some(record) = shared.store.sticker(doc)? {
        match renew(shared, link, &record).await {
            Ok(record) => {
                let media = known_document(&record);
                return Ok(Outgoing { media, doc: Some(doc), hash: record.hash, size: record.size });
            }
            // Uploading would run into the same pause.
            Err(e) if flood_wait(&e).is_some() => return Err(e),
            Err(e) => log::info!("[telegram] uploading a sticker again: {e:#}"),
        }
    }
    outgoing(shared, link, path, false, bound).await
}

/// Remembers the number a sticker got, so that it is uploaded only once.
pub fn sent(shared: &Shared, sticker: &Outgoing, media: Option<&tl::enums::MessageMedia>, path: &str) -> Result<()> {
    if let Some(record) = media.and_then(crate::convert::document_of).and_then(from_document) {
        let doc = record.doc;
        let new = sticker.hash.clone().filter(|_| sticker.doc.is_none());
        shared.store.note_sticker(&Record { path: new.is_some().then(|| path.to_string()), hash: new, ..record })?;
        // The daemon counts this use itself.
        shared.store.sticker_used(doc, now_ms())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sticker_doc;

    #[test]
    fn headers_tell_still_pictures_from_moving_ones() {
        let still = crate::tests::webp(20, 10);
        assert_eq!(webp_info(&still), Some(WebpInfo { width: 20, height: 10, animated: false }));
        let mut extended = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        extended.extend([0x02, 0, 0, 0, 0xff, 0x01, 0, 0xff, 0x01, 0]);
        assert_eq!(webp_info(&extended), Some(WebpInfo { width: 512, height: 512, animated: true }));
        assert_eq!(webp_info(b"\x1f\x8b\x08"), None);
        assert_eq!(webp_info(&still[..18]), None);
    }

    #[test]
    fn pictures_become_square_stickers() {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::new(40, 10).write_to(&mut png, ImageFormat::Png).unwrap();
        let (bytes, info) = prepare(png.into_inner()).unwrap();
        assert_eq!(webp_info(&bytes), Some(info));
        assert_eq!((info.width, info.height), (512, 512));
        assert_eq!(prepare(bytes.clone()).unwrap().0, bytes);
        assert!(prepare(b"text".to_vec()).is_err());
    }

    #[tokio::test]
    async fn stickers_on_their_way_up_are_followed_by_name() {
        let b = crate::tests::bench("sticker-up");
        let path = b.shared.media_dir().join("a.webp");
        let picture = crate::tests::webp(20, 10);
        std::fs::write(&path, &picture).unwrap();
        let path = path.to_str().unwrap();
        // A connection that is over: the file is read, and nothing leaves.
        let link = crate::link::tests::dead_link();
        assert!(outgoing(&b.shared, &link, path, true, None).await.is_err());
        assert!(b.host.transfers().is_empty());
        assert!(outgoing(&b.shared, &link, path, true, Some((5.into(), "local-7"))).await.is_err());
        // What goes up is the square made of it, and its size is what counts.
        let size = prepare(picture).unwrap().0.len() as u64;
        let whole = ("5".to_string(), "local-7".to_string(), size, Some(size));
        assert_eq!(b.host.transfers().last(), Some(&whole));
    }

    /// A picture of the library that Telegram has as this document.
    fn known(b: &crate::tests::Bench, doc: i64) -> String {
        let path = b.shared.media_dir().join("known.webp");
        let bytes = crate::tests::webp(doc as u32, 1);
        std::fs::write(&path, &bytes).unwrap();
        let hash = Some(file_hash(&bytes));
        let record = Record { hash, ..from_document(&sticker_doc(doc, "image/webp")).unwrap() };
        b.shared.store.note_sticker(&record).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn request(
        b: &crate::tests::Bench,
        file: &Outgoing,
        options: &SendOptions,
    ) -> tl::functions::messages::SendMedia {
        let token = b.shared.store.token("local-1", 0, "5", None, now_ms()).unwrap();
        let media = file.media.clone();
        crate::outgoing::media_request(&b.shared, &5.into(), media, "", &[], options, token.random_id).unwrap()
    }

    #[tokio::test]
    async fn sticker_request_reuses_the_known_document() {
        let b = crate::tests::bench("sticker-known");
        let path = known(&b, 4);
        // Nothing is asked of a connection that is over.
        let link = crate::link::tests::dead_link();
        let file = outgoing(&b.shared, &link, &path, true, None).await.unwrap();
        assert_eq!((file.doc, file.size), (Some(4), 1000));
        let request = request(&b, &file, &SendOptions::default());
        let tl::enums::InputMedia::Document(d) = &request.media else { panic!("{:?}", request.media) };
        let tl::enums::InputDocument::Document(d) = &d.id else { panic!() };
        assert_eq!((d.id, d.access_hash, d.file_reference.as_slice()), (4, 40, &[1][..]));
        assert_eq!(request.message, "");
        // Unless it was refused with that document.
        assert!(outgoing(&b.shared, &link, &path, false, None).await.is_err());
    }

    #[tokio::test]
    async fn sticker_token_is_stable() {
        let b = crate::tests::bench("sticker-token");
        let link = crate::link::tests::dead_link();
        let path = known(&b, 4);
        let file = outgoing(&b.shared, &link, &path, true, None).await.unwrap();
        let first = request(&b, &file, &SendOptions::default());
        b.shared.store.mark_left("local-1").unwrap();
        // With a new permit, and at any later try.
        let mut again = from_document(&sticker_doc(4, "image/webp")).unwrap();
        again.reference = vec![2];
        b.shared.store.note_sticker(&again).unwrap();
        let file = outgoing(&b.shared, &link, &path, true, None).await.unwrap();
        let second = request(&b, &file, &SendOptions::default());
        assert_ne!(first.media, second.media);
        assert_eq!(first.random_id, second.random_id);
    }

    #[tokio::test]
    async fn a_sticker_keeps_its_reply() {
        let b = crate::tests::bench("sticker-reply");
        let link = crate::link::tests::dead_link();
        let file = outgoing(&b.shared, &link, &known(&b, 4), true, None).await.unwrap();
        let options = SendOptions { reply_to: Some("10".into()), silent: true, ..SendOptions::default() };
        let request = request(&b, &file, &options);
        let Some(tl::enums::InputReplyTo::Message(to)) = &request.reply_to else { panic!() };
        assert_eq!((to.reply_to_msg_id, request.silent), (10, true));
    }

    #[test]
    fn animations_have_a_first_frame() {
        use image::codecs::gif::GifEncoder;
        let mut gif = Vec::new();
        GifEncoder::new(&mut gif).encode_frame(image::Frame::new(RgbaImage::new(8, 8))).unwrap();
        // Only WebP has frames to take here.
        assert!(first_frame(&gif).is_err());
        assert!(first_frame(b"RIFF").is_err());
    }

    #[test]
    fn stickers_of_every_format_are_for_the_library() {
        let r = from_document(&sticker_doc(4, "image/webp")).unwrap();
        assert_eq!((r.doc, r.set, r.keywords), (4, Some((77, 78)), vec!["😺".to_string()]));
        assert_eq!(from_document(&sticker_doc(4, crate::convert::TGS)).unwrap().mime, crate::convert::TGS);
        assert!(from_document(&sticker_doc(4, "video/webm")).is_some());
        assert!(from_document(&sticker_doc(4, "image/svg+xml")).is_none());
        let mut plain = sticker_doc(4, "image/webp");
        plain.attributes.retain(|a| !matches!(a, tl::enums::DocumentAttribute::Sticker(_)));
        assert!(from_document(&plain).is_none());
    }
}
