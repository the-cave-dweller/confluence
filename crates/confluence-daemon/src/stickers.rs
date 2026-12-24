//! The user's sticker library: WebP files in one directory, shared by every
//! account, with favourites, recents and the pack each came from.
//!
//! Files are named after their SHA-256, so the same sticker saved twice, or
//! synced from two accounts, is one entry.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use confluence_core::model::{Protocol, Sticker, StickerInfo, Timestamp};
use confluence_core::paths;

use crate::hub::lock;
use crate::store::Store;

/// Side of the square a converted sticker is drawn on; what WhatsApp uses.
pub const SIDE: u32 = 512;
/// Largest file accepted, to keep a damaged or hostile archive from filling the disk.
const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Most stickers taken from one archive or folder.
const MAX_PER_IMPORT: usize = 500;

pub fn dir() -> PathBuf {
    paths::data_dir().join("stickers")
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

/// An animated WebP declares it in the flags of its `VP8X` header.
fn is_animated(bytes: &[u8]) -> bool {
    is_webp(bytes) && bytes.len() > 21 && &bytes[12..16] == b"VP8X" && bytes[20] & 0x02 != 0
}

fn is_image_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".webp", ".png", ".jpg", ".jpeg", ".gif"].iter().any(|ext| lower.ends_with(ext))
}

/// Turns any picture into a sticker: fitted into a transparent square and
/// stored as lossless WebP.
fn to_webp(bytes: &[u8]) -> Result<Vec<u8>> {
    let picture = image::load_from_memory(bytes).context("not a picture")?;
    let fitted = picture.resize(SIDE, SIDE, image::imageops::FilterType::Lanczos3).to_rgba8();
    let mut canvas = image::RgbaImage::new(SIDE, SIDE);
    let x = (SIDE - fitted.width()) / 2;
    let y = (SIDE - fitted.height()) / 2;
    image::imageops::overlay(&mut canvas, &fitted, x as i64, y as i64);
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(canvas.as_raw(), SIDE, SIDE, image::ExtendedColorType::Rgba8)
        .context("encoding the sticker")?;
    Ok(out)
}

/// The library id a file has, or would have once added.
fn id_of(bytes: &[u8]) -> Result<String> {
    let converted;
    let webp = if is_webp(bytes) {
        bytes
    } else {
        // Conversion always gives the same bytes for the same picture.
        converted = to_webp(bytes)?;
        &converted
    };
    Ok(Sha256::digest(webp).iter().map(|b| format!("{b:02x}")).collect())
}

/// Most keywords kept per sticker, and the longest one.
const MAX_KEYWORDS: usize = 24;
const MAX_KEYWORD_CHARS: usize = 40;

fn merge_keywords(known: &mut Vec<String>, new: &[String]) -> bool {
    let mut changed = false;
    for word in new {
        let word: String = word.trim().chars().take(MAX_KEYWORD_CHARS).collect();
        if word.is_empty() || known.len() >= MAX_KEYWORDS || known.iter().any(|k| k.eq_ignore_ascii_case(&word)) {
            continue;
        }
        known.push(word);
        changed = true;
    }
    changed
}

/// Applies what an account reports about a sticker: adds it or updates the
/// entry, and records the account's network as an origin. Returns the
/// entry and whether the library changed.
///
/// A sticker the user removed stays out when an account reports it again;
/// only the user asking for it (`asked`) brings it back.
pub fn sync(store: &Mutex<Store>, file: &Path, info: &StickerInfo, network: Protocol, asked: bool) -> Result<Option<(Sticker, bool)>> {
    let id = id_of(&std::fs::read(file).with_context(|| format!("reading {}", file.display()))?)?;
    let known = {
        let store = lock(store);
        if !asked && store.sticker_removed(&id)? {
            return Ok(None);
        }
        store.sticker(&id)?
    };
    // Where the sticker sync put it among the favourites, the account
    // calling it a favourite only echoes that copy.
    let echo = mirror_is_favorite(network) && known.is_some_and(|s| s.mirrored.contains(&network));
    let favorite = info.favorite && (asked || !echo);
    let (sticker, mut changed) = add_file(store, file, favorite, info.used_ts, info.pack.as_deref())?;
    let store = lock(store);
    // Read again: the entry may have changed since it was added.
    let mut sticker = store.sticker(&sticker.id)?.unwrap_or(sticker);
    let mut touched = merge_keywords(&mut sticker.keywords, &info.keywords);
    if asked && sticker.excluded.contains(&network) {
        sticker.excluded.retain(|n| *n != network);
        touched = true;
    }
    // Taken out of this network by the user: its account still having it
    // does not file it there again.
    if !sticker.networks.contains(&network) && !sticker.excluded.contains(&network) {
        sticker.networks.push(network);
        touched = true;
    }
    if touched {
        store.save_sticker(&sticker)?;
        changed = true;
    }
    Ok(Some((sticker, changed)))
}

/// The copies the sticker sync still has to make: each sticker paired
/// with each linked network that does not hold it, in library order.
pub fn missing(all: &[Sticker], linked: &[Protocol]) -> Vec<(Sticker, Protocol)> {
    let mut out = Vec::new();
    for sticker in all {
        for network in linked {
            if lacks(sticker, *network) {
                out.push((sticker.clone(), *network));
            }
        }
    }
    out
}

/// Whether the sticker sync should copy a sticker to a network.
pub fn lacks(sticker: &Sticker, network: Protocol) -> bool {
    !sticker.networks.contains(&network) && !sticker.excluded.contains(&network)
}

/// Whether a network keeps the copies of the sticker sync among the
/// account's favourites, for want of another place: there the copy and a
/// favourite of the user's are one and the same entry. Telegram has sticker
/// sets of the account for the copies, so its favourites are always the
/// user's.
pub fn mirror_is_favorite(network: Protocol) -> bool {
    network != Protocol::Telegram
}

/// Adds keywords to a sticker already in the library. Returns whether
/// anything changed.
pub fn tag(store: &Mutex<Store>, file: &Path, keywords: &[String]) -> Result<bool> {
    if keywords.is_empty() {
        return Ok(false);
    }
    let id = id_of(&std::fs::read(file).with_context(|| format!("reading {}", file.display()))?)?;
    let store = lock(store);
    let Some(mut sticker) = store.sticker(&id)? else { return Ok(false) };
    let changed = merge_keywords(&mut sticker.keywords, keywords);
    if changed {
        store.save_sticker(&sticker)?;
    }
    Ok(changed)
}

/// Adds one sticker from its bytes. Returns the library entry and whether
/// the library changed.
///
/// The database is locked only for the bookkeeping, never while a picture
/// is being converted.
pub fn add_bytes(store: &Mutex<Store>, bytes: &[u8], favorite: bool, used_ts: Timestamp, pack: Option<&str>) -> Result<(Sticker, bool)> {
    if bytes.len() as u64 > MAX_BYTES {
        bail!("the sticker is too large");
    }
    let converted;
    let webp = if is_webp(bytes) {
        bytes
    } else {
        converted = to_webp(bytes)?;
        &converted
    };
    let id: String = Sha256::digest(webp).iter().map(|b| format!("{b:02x}")).collect();
    let store = lock(store);
    if let Some(mut existing) = store.sticker(&id)? {
        let before = existing.clone();
        // Flags only ever grow here; removing a favourite is its own request.
        existing.favorite |= favorite;
        existing.last_used = existing.last_used.max(used_ts);
        if existing.pack.is_none() {
            existing.pack = pack.map(str::to_string);
        }
        let changed = existing != before;
        if changed {
            store.save_sticker(&existing)?;
        }
        return Ok((existing, changed));
    }
    let dir = dir();
    crate::private_dir(&dir);
    let path = dir.join(format!("{id}.webp"));
    std::fs::write(&path, webp).with_context(|| format!("writing {}", path.display()))?;
    let sticker = Sticker {
        id,
        path: path.to_string_lossy().into_owned(),
        favorite,
        last_used: used_ts,
        pack: pack.map(str::to_string),
        animated: is_animated(webp),
        keywords: Vec::new(),
        networks: Vec::new(),
        mirrored: Vec::new(),
        excluded: Vec::new(),
        accounts: Vec::new(),
        mirrored_accounts: Vec::new(),
        pack_id: None,
        position: 0,
    };
    store.save_sticker(&sticker)?;
    // Added on purpose again: it is no longer one the user removed.
    store.set_sticker_removed(&sticker.id, false)?;
    Ok((sticker, true))
}

pub fn add_file(store: &Mutex<Store>, file: &Path, favorite: bool, used_ts: Timestamp, pack: Option<&str>) -> Result<(Sticker, bool)> {
    let size = std::fs::metadata(file).with_context(|| format!("reading {}", file.display()))?.len();
    if size > MAX_BYTES {
        bail!("the sticker is too large");
    }
    add_bytes(store, &std::fs::read(file)?, favorite, used_ts, pack)
}

fn import_archive(store: &Mutex<Store>, file: &Path) -> Result<u32> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(file)?).context("not a sticker pack")?;
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // WhatsApp sticker packs carry their name in title.txt.
    let mut pack = stem;
    if let Ok(mut title) = archive.by_name("title.txt") {
        let mut text = String::new();
        if title.by_ref().take(256).read_to_string(&mut text).is_ok() && !text.trim().is_empty() {
            pack = text.trim().to_string();
        }
    }
    // Packs in WhatsApp's own layout describe each sticker: its emojis and,
    // in files with several packs, which pack it belongs to.
    struct Described {
        pack: Option<String>,
        emojis: Vec<String>,
        favorite: bool,
    }
    let mut described: std::collections::HashMap<String, Described> = std::collections::HashMap::new();
    if let Ok(mut contents) = archive.by_name("contents.json") {
        let mut text = String::new();
        if contents.by_ref().take(4 * 1024 * 1024).read_to_string(&mut text).is_ok()
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
        {
            // Either one pack, or a list of them under "sticker_packs".
            let packs = json.get("sticker_packs").and_then(|p| p.as_array()).cloned().unwrap_or_else(|| vec![json.clone()]);
            for one in &packs {
                let name = one.get("name").and_then(|n| n.as_str()).map(str::trim).filter(|n| !n.is_empty());
                for sticker in one.get("stickers").and_then(|s| s.as_array()).into_iter().flatten() {
                    let Some(file) = sticker.get("image_file").and_then(|f| f.as_str()) else { continue };
                    let emojis = sticker.get("emojis").and_then(|e| e.as_array());
                    described.insert(
                        file.to_string(),
                        Described {
                            pack: name.map(str::to_string),
                            emojis: emojis.into_iter().flatten().filter_map(|e| e.as_str().map(str::to_string)).collect(),
                            favorite: sticker.get("favorite").and_then(|f| f.as_bool()).unwrap_or(false),
                        },
                    );
                }
            }
        }
    }
    // In a .wastickers pack the PNG is the tray icon, not a sticker.
    let only_webp = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("wastickers"));
    let mut count = 0;
    for index in 0..archive.len().min(MAX_PER_IMPORT * 2) {
        // One entry that cannot be read (damaged, encrypted, packed in a way
        // this build does not know) must not cost the rest of the pack.
        let mut entry = match archive.by_index(index) {
            Ok(entry) => entry,
            Err(e) => {
                log::warn!("[stickers] skipping entry {index} of {}: {e}", file.display());
                continue;
            }
        };
        // A name that is not valid text cannot be one of the pictures wanted.
        let Ok(name) = entry.name().map(|n| n.into_owned()) else { continue };
        let wanted = if only_webp { name.to_lowercase().ends_with(".webp") } else { is_image_name(&name) };
        if !entry.is_file() || !wanted || entry.size() > MAX_BYTES {
            continue;
        }
        let mut bytes = Vec::new();
        // The declared size is not trusted: reading stops at the limit.
        if let Err(e) = entry.by_ref().take(MAX_BYTES + 1).read_to_end(&mut bytes) {
            log::warn!("[stickers] skipping {name}: {e}");
            continue;
        }
        // The list names files without their folder.
        let details = described.get(name.rsplit('/').next().unwrap_or(&name));
        let own_pack = details.and_then(|d| d.pack.as_deref()).unwrap_or(&pack);
        match add_bytes(store, &bytes, details.is_some_and(|d| d.favorite), 0, Some(own_pack)) {
            Ok((added, _)) => {
                count += 1;
                if let Some(details) = details {
                    let store = lock(store);
                    if let Ok(Some(mut entry)) = store.sticker(&added.id)
                        && merge_keywords(&mut entry.keywords, &details.emojis)
                        && let Err(e) = store.save_sticker(&entry)
                    {
                        log::warn!("[stickers] describing {name}: {e:#}");
                    }
                }
            }
            Err(e) => log::warn!("[stickers] skipping {name}: {e:#}"),
        }
        if count as usize >= MAX_PER_IMPORT {
            break;
        }
    }
    Ok(count)
}

/// Name under which stickers without a pack are exported.
const LOOSE_PACK: &str = "Confluence";

/// Writes stickers to a pack file: a ZIP with the pictures and a
/// `contents.json` in the layout WhatsApp sticker apps use (one entry per
/// pack, each sticker with its emojis), plus whether each is a favourite.
/// Returns how many were written.
pub fn export(stickers: &[Sticker], file: &Path) -> Result<u32> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(file).with_context(|| format!("creating {}", file.display()))?);
    // WebP is compressed already.
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut packs: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
    let mut count = 0;
    for sticker in stickers {
        let Ok(bytes) = std::fs::read(&sticker.path) else {
            log::warn!("[stickers] {} is missing, not exported", sticker.path);
            continue;
        };
        let name = format!("{}.webp", sticker.id);
        zip.start_file(&name, options)?;
        zip.write_all(&bytes)?;
        let pack = sticker.pack.clone().unwrap_or_else(|| LOOSE_PACK.to_string());
        let entry = serde_json::json!({ "image_file": name, "emojis": sticker.keywords, "favorite": sticker.favorite });
        match packs.iter_mut().find(|(known, _)| *known == pack) {
            Some((_, list)) => list.push(entry),
            None => packs.push((pack, vec![entry])),
        }
        count += 1;
    }
    let described: Vec<serde_json::Value> = packs
        .into_iter()
        .enumerate()
        .map(|(i, (name, list))| serde_json::json!({ "identifier": format!("confluence-{i}"), "name": name, "publisher": "Confluence", "stickers": list }))
        .collect();
    zip.start_file("contents.json", zip::write::SimpleFileOptions::default())?;
    zip.write_all(serde_json::to_string_pretty(&serde_json::json!({ "sticker_packs": described }))?.as_bytes())?;
    zip.finish()?;
    Ok(count)
}

/// Imports a picture, a `.wastickers`/`.zip` pack or a folder of pictures.
/// Returns how many stickers were added or refreshed.
pub fn import(store: &Mutex<Store>, path: &Path) -> Result<u32> {
    if path.is_dir() {
        let pack = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let mut files: Vec<PathBuf> = std::fs::read_dir(path)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_image_name(&p.to_string_lossy()))
            .collect();
        files.sort();
        let mut count = 0;
        for file in files.into_iter().take(MAX_PER_IMPORT) {
            match add_file(store, &file, false, 0, pack.as_deref()) {
                Ok(_) => count += 1,
                Err(e) => log::warn!("[stickers] skipping {}: {e:#}", file.display()),
            }
        }
        return Ok(count);
    }
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if extension == "wastickers" || extension == "zip" {
        return import_archive(store, path);
    }
    add_file(store, path, false, 0, None).map(|_| 1)
}

/// Takes a sticker out of the library and leaves its file, which the
/// accounts need to name the sticker, for `remove_file`.
pub fn forget(store: &Mutex<Store>, id: &str) -> Result<Option<Sticker>> {
    let store = lock(store);
    let Some(sticker) = store.sticker(id)? else { return Ok(None) };
    store.delete_sticker(id)?;
    store.set_sticker_removed(id, true)?;
    Ok(Some(sticker))
}

/// Deletes the file of a sticker that left the library, unless the sticker
/// has come back meanwhile.
pub fn remove_file(store: &Mutex<Store>, sticker: &Sticker) {
    // Held while deleting: adding the sticker again writes the same file.
    let store = lock(store);
    if !matches!(store.sticker(&sticker.id), Ok(None)) {
        return;
    }
    // Only files of the library itself are ever deleted.
    let path = PathBuf::from(&sticker.path);
    if path.starts_with(dir()) {
        let _ = std::fs::remove_file(&path);
    }
}

/// Removes a sticker and its file.
pub fn remove(store: &Mutex<Store>, id: &str) -> Result<Option<Sticker>> {
    let removed = forget(store, id)?;
    if let Some(sticker) = &removed {
        remove_file(store, sticker);
    }
    Ok(removed)
}

/// A drawn sticker for the demo account.
pub fn sample() -> Result<Vec<u8>> {
    face([255, 204, 51])
}

/// A face of that colour on a transparent square.
pub fn face(colour: [u8; 3]) -> Result<Vec<u8>> {
    let [red, green, blue] = colour;
    let mut canvas = image::RgbaImage::new(SIDE, SIDE);
    let center = SIDE as f32 / 2.0;
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 - center, y as f32 - center);
        let distance = (dx * dx + dy * dy).sqrt();
        let eye = |ex: f32| ((dx - ex).powi(2) + (dy + 60.0).powi(2)).sqrt() < 26.0;
        let smile = (150.0..170.0).contains(&distance) && dy > 60.0;
        *pixel = if distance > 236.0 {
            image::Rgba([0, 0, 0, 0])
        } else if distance > 224.0 || eye(-80.0) || eye(80.0) || smile {
            image::Rgba([60, 40, 10, 255])
        } else {
            image::Rgba([red, green, blue, 255])
        };
    }
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(canvas.as_raw(), SIDE, SIDE, image::ExtendedColorType::Rgba8)
        .context("encoding the sticker")?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// The tests below, and those of the hub, point the daemon's directories
    /// at a scratch one through the environment, so they run one at a time.
    pub(crate) static ENV: Mutex<()> = Mutex::new(());

    fn all(store: &Mutex<Store>) -> Vec<Sticker> {
        lock(store).stickers().unwrap()
    }

    pub(crate) fn png(color: [u8; 4], width: u32, height: u32) -> Vec<u8> {
        let picture = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// A directory of a test's own, gone with all it holds when the test
    /// lets go of it: `let _ = …` does so at once.
    pub(crate) struct Folder(PathBuf);

    impl std::ops::Deref for Folder {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn folder(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("confluence-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    /// Points the library, and the daemon's settings and cache, at a scratch
    /// directory for the test.
    pub(crate) fn scratch(name: &str) -> Folder {
        let dir = folder(name);
        // SAFETY: the tests that use these run in one process, one at a time,
        // and each sets the same variables to a directory of its own before
        // touching the library.
        unsafe {
            std::env::set_var("XDG_DATA_HOME", &*dir);
            std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
            std::env::set_var("XDG_CACHE_HOME", dir.join("cache"));
        }
        dir
    }

    #[test]
    fn detects_webp_and_animation() {
        let still = to_webp(&png([255, 0, 0, 255], 40, 20)).unwrap();
        assert!(is_webp(&still));
        assert!(!is_animated(&still));
        assert!(!is_webp(b"RIFF1234WAVEfmt "));
        let mut animated = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0".to_vec();
        animated.extend_from_slice(&[0; 8]);
        assert!(is_animated(&animated));
    }

    #[test]
    fn converts_to_a_square_and_deduplicates() {
        let _guard = lock(&ENV);
        let _dir = scratch("convert");
        let store = Mutex::new(Store::in_memory());
        let (first, added) = add_bytes(&store, &png([0, 255, 0, 255], 100, 50), false, 0, None).unwrap();
        assert!(added);
        let (w, h) = image::load_from_memory(&std::fs::read(&first.path).unwrap()).map(|i| (i.width(), i.height())).unwrap();
        assert_eq!((w, h), (SIDE, SIDE));
        assert!(!first.favorite);

        // The same picture again only updates the entry.
        let (again, changed) = add_bytes(&store, &png([0, 255, 0, 255], 100, 50), true, 77, Some("Pack")).unwrap();
        assert!(changed);
        assert_eq!(again.id, first.id);
        assert!(again.favorite);
        assert_eq!(again.last_used, 77);
        assert_eq!(again.pack.as_deref(), Some("Pack"));
        assert_eq!(all(&store).len(), 1);

        // A later sync must not take the favourite away or move time back.
        let (later, changed) = add_bytes(&store, &png([0, 255, 0, 255], 100, 50), false, 5, None).unwrap();
        assert!(!changed);
        assert!(later.favorite);
        assert_eq!(later.last_used, 77);

        assert!(remove(&store, &first.id).unwrap().is_some());
        assert!(!Path::new(&first.path).exists());
        assert!(all(&store).is_empty());
        assert!(add_bytes(&store, b"not a picture", false, 0, None).is_err());
    }

    #[test]
    fn a_removed_sticker_stays_out_of_later_syncs() {
        let _guard = lock(&ENV);
        let dir = scratch("sync");
        let store = Mutex::new(Store::in_memory());
        let file = dir.join("s.webp");
        std::fs::write(&file, to_webp(&png([5, 5, 5, 255], 32, 32)).unwrap()).unwrap();
        let info = StickerInfo { pack: Some("Set".into()), keywords: vec!["😂".into()], ..StickerInfo::default() };

        let (first, changed) = sync(&store, &file, &info, Protocol::Telegram, false).unwrap().unwrap();
        assert!(changed);
        assert_eq!(first.networks, [Protocol::Telegram]);
        assert_eq!(first.keywords, ["😂"]);
        // The same report again changes nothing; another network is an origin too.
        assert!(!sync(&store, &file, &info, Protocol::Telegram, false).unwrap().unwrap().1);
        let (both, _) = sync(&store, &file, &StickerInfo::default(), Protocol::Whatsapp, false).unwrap().unwrap();
        assert_eq!(both.networks, [Protocol::Telegram, Protocol::Whatsapp]);

        // Two networks linked: only the one without it is missing a copy.
        let pending = missing(&all(&store), &[Protocol::Telegram, Protocol::Matrix, Protocol::Whatsapp]);
        assert_eq!(pending.iter().map(|(_, n)| *n).collect::<Vec<_>>(), [Protocol::Matrix]);
        // A copy made by the sync is not a favourite when the account echoes it.
        {
            let guard = lock(&store);
            let mut copied = guard.sticker(&first.id).unwrap().unwrap();
            copied.networks.push(Protocol::Matrix);
            copied.mirrored.push(Protocol::Matrix);
            guard.save_sticker(&copied).unwrap();
        }
        let echo = StickerInfo { favorite: true, ..StickerInfo::default() };
        assert!(!sync(&store, &file, &echo, Protocol::Matrix, false).unwrap().unwrap().0.favorite);
        assert!(sync(&store, &file, &echo, Protocol::Telegram, false).unwrap().unwrap().0.favorite);
        // Telegram keeps the copies in a set of the account: a favourite
        // there is the user's doing, also for a sticker the sync copied.
        {
            let guard = lock(&store);
            let mut copied = guard.sticker(&first.id).unwrap().unwrap();
            copied.favorite = false;
            copied.mirrored.push(Protocol::Telegram);
            guard.save_sticker(&copied).unwrap();
        }
        assert!(sync(&store, &file, &echo, Protocol::Telegram, false).unwrap().unwrap().0.favorite);
        {
            let guard = lock(&store);
            let mut copied = guard.sticker(&first.id).unwrap().unwrap();
            copied.mirrored.retain(|n| *n != Protocol::Telegram);
            guard.save_sticker(&copied).unwrap();
        }

        // Taken out of a network, it is not filed there again by a sync.
        {
            let guard = lock(&store);
            let mut purged = guard.sticker(&first.id).unwrap().unwrap();
            purged.networks.retain(|n| *n != Protocol::Whatsapp);
            purged.excluded.push(Protocol::Whatsapp);
            guard.save_sticker(&purged).unwrap();
        }
        let again = sync(&store, &file, &StickerInfo::default(), Protocol::Whatsapp, false).unwrap().unwrap().0;
        assert!(!again.networks.contains(&Protocol::Whatsapp));
        assert!(missing(&all(&store), &[Protocol::Whatsapp]).is_empty());
        // Unless the user files it there again.
        let again = sync(&store, &file, &StickerInfo::default(), Protocol::Whatsapp, true).unwrap().unwrap().0;
        assert!(again.networks.contains(&Protocol::Whatsapp) && again.excluded.is_empty());

        remove(&store, &first.id).unwrap();
        assert!(sync(&store, &file, &info, Protocol::Telegram, false).unwrap().is_none());
        assert!(all(&store).is_empty());
        // The user saving it again brings it back, and syncs work again.
        assert!(sync(&store, &file, &info, Protocol::Telegram, true).unwrap().is_some());
        assert!(sync(&store, &file, &info, Protocol::Telegram, false).unwrap().is_some());
        assert_eq!(all(&store).len(), 1);
    }

    #[test]
    fn an_exported_file_imports_back_the_same() {
        let _guard = lock(&ENV);
        let dir = scratch("export");
        let store = Mutex::new(Store::in_memory());
        let (plain, _) = add_bytes(&store, &png([1, 1, 1, 255], 20, 20), true, 0, None).unwrap();
        let (packed, _) = add_bytes(&store, &png([2, 2, 2, 255], 20, 20), false, 0, Some("Cats")).unwrap();
        {
            let guard = lock(&store);
            let mut tagged = guard.sticker(&packed.id).unwrap().unwrap();
            tagged.keywords = vec!["😺".into(), "cat".into()];
            guard.save_sticker(&tagged).unwrap();
        }
        let file = dir.join("out.zip");
        assert_eq!(export(&all(&store), &file).unwrap(), 2);

        // Into an empty library, as on another device.
        for id in [&plain.id, &packed.id] {
            let guard = lock(&store);
            guard.delete_sticker(id).unwrap();
        }
        assert_eq!(import(&store, &file).unwrap(), 2);
        let back = all(&store);
        let cat = back.iter().find(|s| s.id == packed.id).unwrap();
        assert_eq!(cat.pack.as_deref(), Some("Cats"));
        assert_eq!(cat.keywords, ["😺", "cat"]);
        assert!(!cat.favorite);
        let loose = back.iter().find(|s| s.id == plain.id).unwrap();
        assert!(loose.favorite);
        assert_eq!(loose.pack.as_deref(), Some(LOOSE_PACK));
    }

    #[test]
    fn imports_a_whatsapp_pack() {
        let _guard = lock(&ENV);
        let dir = scratch("pack");
        let store = Mutex::new(Store::in_memory());
        let pack = dir.join("animals.wastickers");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("title.txt", options).unwrap();
        zip.write_all(b"Animals\n").unwrap();
        zip.start_file("tray.png", options).unwrap();
        zip.write_all(&png([1, 2, 3, 255], 96, 96)).unwrap();
        for (name, color) in [("1.webp", [9, 0, 0, 255]), ("2.webp", [0, 9, 0, 255])] {
            zip.start_file(name, options).unwrap();
            zip.write_all(&to_webp(&png(color, 64, 64)).unwrap()).unwrap();
        }
        zip.finish().unwrap();

        assert_eq!(import(&store, &pack).unwrap(), 2);
        let imported = all(&store);
        assert_eq!(imported.len(), 2);
        assert!(imported.iter().all(|s| s.pack.as_deref() == Some("Animals")));

        // The file stays for the accounts when asked, and goes once they
        // were told, unless the sticker is back by then.
        let gone = forget(&store, &imported[0].id).unwrap().unwrap();
        assert!(Path::new(&gone.path).exists() && all(&store).len() == 1);
        remove_file(&store, &gone);
        assert!(!Path::new(&gone.path).exists());
        let kept = forget(&store, &imported[1].id).unwrap().unwrap();
        assert_eq!(import(&store, &pack).unwrap(), 2);
        remove_file(&store, &kept);
        assert!(Path::new(&kept.path).exists() && all(&store).len() == 2);

        // A folder takes every picture in it, converting what is not WebP.
        let folder = dir.join("mine");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.png"), png([7, 7, 7, 255], 30, 30)).unwrap();
        std::fs::write(folder.join("notes.txt"), "x").unwrap();
        assert_eq!(import(&store, &folder).unwrap(), 1);
        assert_eq!(all(&store).len(), 3);
    }

    /// Where the header of an archive's entry starts in its central directory.
    fn directory_entry(zip: &[u8], name: &str) -> usize {
        let mut at = 0;
        loop {
            at += zip[at..].windows(4).position(|w| w == b"PK\x01\x02").expect("the entry is listed");
            if zip[at + 46..].starts_with(name.as_bytes()) {
                return at;
            }
            at += 4;
        }
    }

    #[test]
    fn an_unreadable_entry_does_not_stop_an_import() {
        let _guard = lock(&ENV);
        let dir = scratch("damaged");
        let store = Mutex::new(Store::in_memory());
        let pack = dir.join("pack.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let pictures: Vec<Vec<u8>> = (1..=4).map(|i| to_webp(&png([i, 0, 0, 255], 16, 16)).unwrap()).collect();
        for (i, picture) in pictures.iter().enumerate() {
            zip.start_file(format!("{}.webp", i + 1), options).unwrap();
            zip.write_all(picture).unwrap();
        }
        zip.start_file("readme.txt", options).unwrap();
        zip.write_all(b"hello").unwrap();
        zip.finish().unwrap();

        let mut bytes = std::fs::read(&pack).unwrap();
        // The second picture and the text say they are packed in a way no build knows.
        for name in ["2.webp", "readme.txt"] {
            let at = directory_entry(&bytes, name);
            bytes[at + 10..at + 12].copy_from_slice(&0x7777u16.to_le_bytes());
        }
        // The third picture no longer matches its checksum.
        let at = bytes.windows(pictures[2].len()).position(|w| w == pictures[2]).unwrap();
        *bytes[at..at + pictures[2].len()].last_mut().unwrap() ^= 0xff;
        std::fs::write(&pack, &bytes).unwrap();

        assert_eq!(import(&store, &pack).unwrap(), 2);
        assert_eq!(all(&store).len(), 2);
    }
}
