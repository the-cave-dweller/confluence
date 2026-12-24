//! Sticker packs of the account (MSC2545), brought into the shared library.
//!
//! Three places are read:
//! - the user's own pack, in account data;
//! - the room packs the user enabled everywhere, listed in account data;
//! - packs imported through a bridge. mautrix bridges, Beeper's included, save
//!   those in the private space they keep for each login.
//!
//! Favourites made here are added to the user's own pack, and so are the
//! copies the sticker sync keeps on the account, under a name of their own.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::media::MediaFormat;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::{GlobalAccountDataEventType, StateEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri, RoomId};
use matrix_sdk::{Room, RoomState};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use confluence_core::model::{MediaKind, OutgoingMedia, StickerInfo};

use crate::backend::Session;
use crate::links::{Favorite, FavoriteState};
use crate::{errors, media, say};

const USER_PACK: &str = "im.ponies.user_emotes";
/// Stable and older names of the same events, the stable one first.
const PACK_ROOMS: [&str; 2] = ["m.image_pack.rooms", "im.ponies.emote_rooms"];
const ROOM_PACK: [&str; 2] = ["m.room.image_pack", "im.ponies.room_emotes"];
/// Name of the user's pack when it has none.
const UNNAMED: &str = "Matrix";
/// Names of the entries made here, followed by the start of the file's hash:
/// the favourites, and the copies the sticker sync keeps.
const PREFIX: &str = "sticker-";
const MIRROR: &str = "mirror-";
/// The library takes no larger files.
const LARGEST: u64 = 5 * 1024 * 1024;
/// Times the server may refuse a file before it is given up.
const TRIES: u32 = 5;
/// Times it may fail to provide one, which can pass.
const PASSING_TRIES: u32 = 20;
/// Wait after a round that left files for later. It doubles up to the longest.
const RETRY: Duration = Duration::from_secs(60);
const LONGEST_RETRY: Duration = Duration::from_secs(60 * 60);
/// Least time between two tries of a file the server could not provide, so
/// that a connection that comes and goes does not use them up.
const SPACING: Duration = Duration::from_secs(10 * 60);

/// Why this program keeps an entry in the user's pack. Each reason has its own
/// entry, so that one can go while the other stays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kept {
    /// A favourite of the user.
    Favorite,
    /// A copy the sticker sync asked for, which is no favourite.
    Mirror,
}

impl Kept {
    fn prefix(self) -> &'static str {
        match self {
            Self::Favorite => PREFIX,
            Self::Mirror => MIRROR,
        }
    }
}

/// Whether an entry has a name given here.
fn ours(code: &str) -> bool {
    code.starts_with(PREFIX) || code.starts_with(MIRROR)
}

pub fn is_pack_data(kind: &str) -> bool {
    kind == USER_PACK || PACK_ROOMS.contains(&kind)
}

pub fn is_room_pack(kind: &str) -> bool {
    ROOM_PACK.contains(&kind)
}

#[derive(Debug, Clone, PartialEq)]
struct PackImage {
    mxc: String,
    pack: String,
    /// Added to the user's pack as a favourite by this program, here or on
    /// another device.
    favorite: bool,
    /// Shortcode, description and emoji.
    keywords: Vec<String>,
}

impl PackImage {
    /// What the library learns from this image, to tell when there is news.
    fn facts(&self) -> Vec<String> {
        let words = self.keywords.iter().map(|word| format!("word:{word}"));
        std::iter::once(format!("pack:{}", self.pack)).chain(words).collect()
    }
}

/// Whether an image is offered as a sticker. Clients of the older format also
/// restrict single images, which then counts more than the pack's setting.
fn is_sticker(image: &Value, pack: &Value) -> bool {
    let usage = |of: &Value| of["usage"].as_array().filter(|list| !list.is_empty()).cloned();
    usage(image).or_else(|| usage(pack)).is_none_or(|list| list.iter().any(|item| item == "sticker"))
}

/// Where an image is, if the server can be asked for it.
fn address(image: &Value) -> Option<&str> {
    image["url"].as_str().filter(|url| <&MxcUri>::from(*url).is_valid())
}

fn stickers(content: &Value) -> impl Iterator<Item = (&String, &str, &Value)> {
    let images = content["images"].as_object().into_iter().flatten();
    images
        .filter(|(_, image)| is_sticker(image, &content["pack"]))
        .filter_map(|(code, image)| Some((code, address(image)?, image)))
}

fn keywords(code: &str, image: &Value) -> Vec<String> {
    let mut words = Vec::new();
    // The names given here mean nothing to a reader.
    let ours = ours(code);
    if !ours {
        words.push(code);
    }
    match image["body"].as_str().map(str::trim) {
        Some(media::UNDESCRIBED) if ours => {}
        // Bridges describe a sticker with its list of emoji.
        Some(body) if !body.chars().any(char::is_alphanumeric) => words.extend(body.split_whitespace()),
        Some(body) => words.push(body),
        None => {}
    }
    words.extend(image["info"]["fi.mau.bridged_sticker"]["emoji"].as_str().map(str::trim));
    let mut seen = HashSet::new();
    words.into_iter().filter(|word| !word.is_empty() && seen.insert(*word)).map(str::to_string).collect()
}

/// The pack's stickers that the library can hold, as far as the pack tells.
fn pack_images(content: &Value, fallback: &str, own: bool) -> Vec<PackImage> {
    let name = content["pack"]["display_name"].as_str().map(str::trim).filter(|name| !name.is_empty());
    let mut name = name.unwrap_or(fallback);
    // Bridges split large packs, naming the pieces "Name (part 2)".
    if content.get("fi.mau.combined_pack_key").is_some() {
        name = name.rsplit_once(" (part ").map_or(name, |(name, _)| name);
    }
    stickers(content)
        .filter(|(_, _, image)| image["info"]["mimetype"].as_str().is_none_or(|mime| mime.starts_with("image/")))
        .filter(|(_, _, image)| image["info"]["size"].as_u64().is_none_or(|size| size <= LARGEST))
        .map(|(code, url, image)| PackImage {
            mxc: url.to_string(),
            pack: name.to_string(),
            favorite: own && code.starts_with(PREFIX),
            keywords: keywords(code, image),
        })
        .collect()
}

/// `(room, state key)` of the packs enabled everywhere.
fn enabled_packs(content: &Value) -> Vec<(String, String)> {
    let rooms = content["rooms"].as_object().into_iter().flatten();
    rooms
        .flat_map(|(room, keys)| {
            keys.as_object().into_iter().flatten().map(move |(key, _)| (room.clone(), key.clone()))
        })
        .collect()
}

/// Joins the entries with the same file. The first one names the pack.
fn merged(images: Vec<PackImage>) -> Vec<PackImage> {
    let mut merged: Vec<PackImage> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for image in images {
        let Some(first) = places.get(&image.mxc).and_then(|place| merged.get_mut(*place)) else {
            places.insert(image.mxc.clone(), merged.len());
            merged.push(image);
            continue;
        };
        first.favorite |= image.favorite;
        for word in image.keywords {
            if !first.keywords.contains(&word) {
                first.keywords.push(word);
            }
        }
    }
    merged
}

fn hash(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn shortcode(kind: Kept, hash: &str) -> String {
    format!("{}{}", kind.prefix(), hash.get(..16).unwrap_or(hash))
}

/// Addresses of the entries that are favourites or that other clients made,
/// which is everything but the copies of the sticker sync.
fn listed(content: &Value) -> HashSet<String> {
    stickers(content).filter(|(code, _, _)| !code.starts_with(MIRROR)).map(|(_, url, _)| url.to_string()).collect()
}

/// Adds an entry, leaving the rest of the event as it is.
fn insert(content: &mut Value, code: String, entry: Value) -> Result<()> {
    let content = content.as_object_mut().context("the sticker pack of the account is damaged")?;
    let images = content.entry("images").or_insert_with(|| Value::Object(Map::new()));
    images.as_object_mut().context("the sticker pack of the account is damaged")?.insert(code, entry);
    Ok(())
}

/// Removes the entries this program made for a sticker: the one with its name
/// and, in case another client renamed it, the ones with these addresses. An
/// entry kept for the other reason stays.
fn remove(content: &mut Value, code: &str, urls: &[String]) -> bool {
    let renamed: Vec<String> = stickers(content)
        .filter(|(name, url, _)| !ours(name) && urls.iter().any(|known| known == url))
        .map(|(code, _, _)| code.clone())
        .collect();
    let Some(images) = content.get_mut("images").and_then(Value::as_object_mut) else { return false };
    let before = images.len();
    images.retain(|name, _| name != code && !renamed.contains(name));
    images.len() != before
}

fn has_library_format(data: &[u8]) -> bool {
    use imagesize::ImageType::{Gif, Jpeg, Png, Webp};
    matches!(imagesize::image_type(data), Ok(Webp | Png | Jpeg | Gif))
}

/// What a failed download says about the file.
#[derive(Debug, PartialEq)]
enum Failure {
    /// The server answered that it will not give the file.
    Refused,
    /// The server could not get the file, or the download did not end. That
    /// may pass, or not.
    Unavailable,
    /// The connection failed, which says nothing about the file.
    Connection,
}

fn failure(error: &anyhow::Error) -> Failure {
    let status = error
        .downcast_ref::<matrix_sdk::Error>()
        .and_then(|error| error.as_client_api_error())
        .map(|error| error.status_code.as_u16());
    match status {
        // Too many requests: the next file would fare no better.
        Some(429) => Failure::Connection,
        Some(400..=499) => Failure::Refused,
        Some(_) => Failure::Unavailable,
        None if error.is::<tokio::time::error::Elapsed>() => Failure::Unavailable,
        None => Failure::Connection,
    }
}

impl Session {
    /// Works through the packs one file at a time, so that a large pack does
    /// not take the connection from the messages.
    pub async fn pack_loop(self: Arc<Self>) {
        loop {
            self.pack_wake.notified().await;
            let mut wait = RETRY;
            let mut tried = HashMap::new();
            while let Err(e) = self.import_packs(&mut tried).await {
                log::info!("[matrix] sticker packs of {} left for later: {e:#}", self.account);
                tokio::select! {
                    () = tokio::time::sleep(wait) => wait = (wait * 2).min(LONGEST_RETRY),
                    // The packs changed, or the connection is back.
                    () = self.pack_wake.notified() => wait = RETRY,
                }
            }
        }
    }

    /// Whether the user wants the stickers of the account in the library.
    /// What is filed on the account does not ask.
    fn imports(&self) -> bool {
        self.host.settings().stickers.import
    }

    /// Fails only when it is worth trying again. `tried` has the files the
    /// server could not provide, and when.
    async fn import_packs(&self, tried: &mut HashMap<String, Instant>) -> Result<()> {
        if !self.imports() {
            return Ok(());
        }
        let images = {
            let _editing = self.pack_edit.lock().await;
            let own = self.stored_data(USER_PACK).await?.unwrap_or(Value::Null);
            self.compare_favorites(&own).await?;
            let mut images = pack_images(&own, UNNAMED, true);
            images.extend(self.room_packs().await?);
            let mut images = merged(images);
            let favorites: HashMap<String, FavoriteState> =
                self.links.favorites().into_iter().map(|row| (row.mxc, row.state)).collect();
            images.retain(|image| match favorites.get(&image.mxc) {
                // The stored pack is about to lose it.
                Some(FavoriteState::Removed) => false,
                None if image.favorite => !self.links.pack_image_unusable(&image.mxc),
                _ => !self.links.pack_image_known(&image.mxc, &image.facts()),
            });
            images
        };
        // A file that fails must not keep the ones after it out of the library.
        let mut complete = true;
        for image in images {
            // Turned off meanwhile.
            if !self.imports() {
                return Ok(());
            }
            if tried.get(&image.mxc).is_some_and(|at| at.elapsed() < SPACING) {
                complete = false;
            } else if !self.import(&image).await? {
                tried.insert(image.mxc, Instant::now());
                complete = false;
            }
        }
        if !complete {
            bail!("the server could not provide every sticker");
        }
        Ok(())
    }

    /// Brings a file into the library. False when it was left for a later
    /// round; fails when the connection did, which ends the round.
    async fn import(&self, image: &PackImage) -> Result<bool> {
        let path = self.host.media_dir(&self.account).join(format!("pack-{}", media::file_stem(&image.mxc)));
        if !path.exists() {
            let source = MediaSource::Plain(OwnedMxcUri::from(image.mxc.as_str()));
            if let Err(e) = media::download(&self.client, source, MediaFormat::File, &path, |_, _| ()).await {
                let (tries, settled) = match failure(&e) {
                    Failure::Refused => (TRIES, true),
                    Failure::Unavailable => (PASSING_TRIES, false),
                    Failure::Connection => return Err(e),
                };
                log::info!("[matrix] a sticker of a pack is not available: {e:#}");
                self.links.pack_image_failed(&image.mxc, tries);
                return Ok(settled);
            }
        }
        let data = tokio::fs::read(&path).await?;
        let hash = hash(&data);
        let usable = data.len() as u64 <= LARGEST && has_library_format(&data);
        let facts = image.facts();
        if !usable {
            log::info!("[matrix] a sticker of a pack has a format the library does not take");
        } else if image.favorite || !self.links.pack_facts_known(&hash, &facts) {
            let (host, account, file) = (self.host.clone(), self.account.clone(), path.clone());
            let info = StickerInfo {
                favorite: image.favorite,
                used_ts: 0,
                pack: Some(image.pack.clone()),
                keywords: image.keywords.clone(),
                pack_id: None,
                position: 0,
            };
            // The daemon may have to convert the picture.
            tokio::task::spawn_blocking(move || host.sync_sticker(&account, &file, info)).await?;
            self.links.add_pack_facts(&hash, &facts);
        }
        if image.favorite {
            self.links.set_favorite(&image.mxc, &hash, FavoriteState::Seen);
        }
        self.links.set_pack_image(&image.mxc, usable.then_some(hash.as_str()));
        // The library has its own copy.
        let _ = tokio::fs::remove_file(&path).await;
        Ok(true)
    }

    /// Finds the favourites that another client took out of the user's pack.
    async fn compare_favorites(&self, own: &Value) -> Result<()> {
        let present = listed(own);
        let mut gone: Vec<Favorite> = Vec::new();
        for favorite in self.links.favorites() {
            match (favorite.state, present.contains(&favorite.mxc)) {
                (FavoriteState::Added, true) => {
                    self.links.set_favorite(&favorite.mxc, &favorite.hash, FavoriteState::Seen);
                }
                (FavoriteState::Seen, false) => gone.push(favorite),
                (FavoriteState::Removed, false) => self.links.forget_favorite(&favorite.mxc),
                _ => {}
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        // The stored copy may be older than a change just made here.
        let current = listed(&self.fetch_own_pack().await?);
        for favorite in gone.iter().filter(|favorite| !current.contains(&favorite.mxc)) {
            self.host.unstar_sticker(&favorite.hash);
            self.links.forget_favorite(&favorite.mxc);
        }
        Ok(())
    }

    /// What an image is called in the user's pack.
    pub async fn emoji_code(&self, address: &str) -> Option<String> {
        let pack = self.stored_data(USER_PACK).await.ok()??;
        let images = pack["images"].as_object()?;
        let (code, _) = images.iter().find(|(_, image)| image["url"] == address)?;
        (!ours(code)).then(|| code.clone())
    }

    async fn stored_data(&self, kind: &str) -> Result<Option<Value>> {
        let raw = self.client.account().account_data_raw(GlobalAccountDataEventType::from(kind)).await?;
        Ok(raw.and_then(|raw| raw.deserialize_as_unchecked().ok()))
    }

    async fn room_packs(&self) -> Result<Vec<PackImage>> {
        let mut enabled = Vec::new();
        for kind in PACK_ROOMS {
            enabled.extend(enabled_packs(&self.stored_data(kind).await?.unwrap_or(Value::Null)));
        }
        let mut seen = HashSet::new();
        enabled.retain(|pack| seen.insert(pack.clone()));

        let mut images = Vec::new();
        for (id, key) in enabled {
            let Some(room) = <&RoomId>::try_from(id.as_str()).ok().and_then(|id| self.client.get_room(id)) else {
                continue;
            };
            for kind in ROOM_PACK {
                let store = self.client.state_store();
                let event = store.get_state_event(room.room_id(), StateEventType::from(kind), &key).await?;
                let Some(content) = event.and_then(content) else { continue };
                images.extend(pack_images(&content, &self.pack_name(&room).await, false));
                if content["images"].as_object().is_some_and(|images| !images.is_empty()) {
                    break;
                }
            }
        }
        for room in self.client.joined_rooms() {
            if room.is_space() {
                images.extend(self.bridged_packs(&room).await?);
            }
        }
        Ok(images)
    }

    /// Packs the user imported through a bridge.
    async fn bridged_packs(&self, space: &Room) -> Result<Vec<PackImage>> {
        // The user and the bridge's bot. In a shared space, the packs are
        // somebody else's.
        if space.state() != RoomState::Joined || space.active_members_count() > 2 {
            return Ok(Vec::new());
        }
        let mut images = Vec::new();
        for kind in ROOM_PACK {
            let store = self.client.state_store();
            for event in store.get_state_events(space.room_id(), StateEventType::from(kind)).await? {
                let Some(content) = content(event) else { continue };
                if content["pack"]["fi.mau.bridged_pack"].is_object() {
                    images.extend(pack_images(&content, &self.pack_name(space).await, false));
                }
            }
        }
        Ok(images)
    }

    async fn pack_name(&self, room: &Room) -> String {
        room.display_name().await.map_or_else(|_| UNNAMED.to_string(), |name| name.to_string())
    }

    /// The user's pack as the server has it now. Fails rather than return an
    /// empty one by mistake, which would then replace the real one.
    async fn fetch_own_pack(&self) -> Result<Value> {
        let kind = GlobalAccountDataEventType::from(USER_PACK);
        let raw = self.client.account().fetch_account_data(kind).await;
        let raw = raw.map_err(errors::refused).context("could not read the sticker pack")?;
        match raw {
            Some(raw) => raw.deserialize_as_unchecked().context("the sticker pack of the account is damaged"),
            None => Ok(json!({})),
        }
    }

    async fn save_own_pack(&self, content: &Value) -> Result<()> {
        let kind = GlobalAccountDataEventType::from(USER_PACK);
        let raw = Raw::new(content)?.cast_unchecked();
        let saved = self.client.account().set_account_data_raw(kind, raw).await;
        saved.map_err(errors::refused).context("could not save the sticker pack")?;
        Ok(())
    }

    /// Adds a sticker to the user's pack for one reason, or takes back that it
    /// was added for it.
    pub async fn keep_sticker(&self, file: &Path, kind: Kept, keep: bool) -> Result<()> {
        let data = tokio::fs::read(file).await.context("could not read the sticker")?;
        let hash = hash(&data);
        let code = shortcode(kind, &hash);
        // Changes are read, edit and write, so one at a time.
        let _editing = self.pack_edit.lock().await;
        let mut content = self.fetch_own_pack().await?;
        if !keep {
            let favorites = self.links.favorites().into_iter().filter(|row| row.hash == hash);
            let known: Vec<String> = match kind {
                Kept::Favorite => favorites.map(|row| row.mxc).collect(),
                // Only favourites are followed when another client renames them.
                Kept::Mirror => Vec::new(),
            };
            if remove(&mut content, &code, &known) {
                self.save_own_pack(&content).await?;
            }
            for mxc in known {
                self.links.set_favorite(&mxc, &hash, FavoriteState::Removed);
            }
            return Ok(());
        }

        let known = self.links.pack_images_with(&hash);
        // An entry kept for the other reason may go at any time, so it does
        // not stand for this one.
        let present = stickers(&content)
            .any(|(name, url, _)| *name == code || !ours(name) && known.iter().any(|mxc| mxc == url));
        if present {
            return Ok(());
        }
        let path = file.to_str().context("the sticker has an unusable name")?.to_string();
        let sticker = OutgoingMedia { kind: MediaKind::Sticker, path, ..Default::default() };
        // It is not a message that fails here.
        let upload = media::prepare(&sticker, None).await.map_err(|_| anyhow!(say::BAD_STICKER))?;
        let mxc = match known.into_iter().next() {
            Some(mxc) => OwnedMxcUri::from(mxc),
            None => {
                let sent = self.client.media().upload(&upload.mime, upload.data.clone(), None).await;
                let mxc = sent.map_err(errors::refused).context("could not upload the sticker")?.content_uri;
                self.links.set_pack_image(mxc.as_str(), Some(&hash));
                mxc
            }
        };
        let mut entry = serde_json::to_value(media::sticker_content(&upload, None, MediaSource::Plain(mxc.clone())))?;
        let Some(fields) = entry.as_object_mut() else { bail!("could not describe the sticker") };
        fields.insert("usage".to_string(), json!(["sticker"]));
        insert(&mut content, code, entry)?;
        self.save_own_pack(&content).await?;
        if kind == Kept::Favorite {
            self.links.set_favorite(mxc.as_str(), &hash, FavoriteState::Added);
        }
        // The library has it, so its own entry is no news.
        for image in pack_images(&content, UNNAMED, true).iter().filter(|image| mxc == image.mxc.as_str()) {
            self.links.add_pack_facts(&hash, &image.facts());
        }
        Ok(())
    }
}

fn content(event: RawAnySyncOrStrippedState) -> Option<Value> {
    match event {
        RawAnySyncOrStrippedState::Sync(raw) => raw.get_field("content").ok().flatten(),
        RawAnySyncOrStrippedState::Stripped(raw) => raw.get_field("content").ok().flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(content: &Value) -> Vec<String> {
        pack_images(content, "Room", true).into_iter().map(|image| image.mxc).collect()
    }

    #[test]
    fn usage_decides() {
        let images = json!({
            "any": {"url": "mxc://x/any"},
            "emote": {"url": "mxc://x/emote", "usage": ["emoticon"]},
            "sticker": {"url": "mxc://x/sticker", "usage": ["sticker"]},
        });
        assert_eq!(urls(&json!({"images": images})), ["mxc://x/any", "mxc://x/sticker"]);
        assert_eq!(urls(&json!({"images": images, "pack": {"usage": []}})), ["mxc://x/any", "mxc://x/sticker"]);
        assert_eq!(urls(&json!({"images": images, "pack": {"usage": ["emoticon"]}})), ["mxc://x/sticker"]);
    }

    #[test]
    fn unusable_images_are_left_out() {
        let images = json!({
            "video": {"url": "mxc://x/1", "info": {"mimetype": "video/lottie+json"}},
            "huge": {"url": "mxc://x/2", "info": {"mimetype": "image/png", "size": 99999999}},
            "web": {"url": "https://x/3"},
            "no id": {"url": "mxc://x"},
            "odd id": {"url": "mxc://x/a|b"},
            "odd server": {"url": "mxc://x y/5"},
            "broken": 7,
            "good": {"url": "mxc://x/4", "info": {"mimetype": "image/png", "size": 10}},
        });
        assert_eq!(urls(&json!({"images": images})), ["mxc://x/4"]);
        assert!(urls(&json!({"images": []})).is_empty());
        assert!(urls(&Value::Null).is_empty());
    }

    #[test]
    fn pack_names() {
        let name = |content: Value| pack_images(&content, "Room", false)[0].pack.clone();
        let images = json!({"a": {"url": "mxc://x/a"}});
        assert_eq!(name(json!({"images": images})), "Room");
        assert_eq!(name(json!({"images": images, "pack": {"display_name": "Cats (part 2)"}})), "Cats (part 2)");
        let part = json!({"images": images, "pack": {"display_name": "Cats (part 2)"},
            "fi.mau.combined_pack_key": "k", "fi.mau.combined_pack_index": 1});
        assert_eq!(name(part), "Cats");
    }

    #[test]
    fn keywords_of_an_image() {
        let words = |code: &str, image: Value| keywords(code, &image);
        assert_eq!(words("wave", json!({})), ["wave"]);
        assert_eq!(words("wave", json!({"body": "A cat waves"})), ["wave", "A cat waves"]);
        let info = json!({"fi.mau.bridged_sticker": {"emoji": "😂"}});
        assert_eq!(words("f_1", json!({"body": "😂 ❤️", "info": info})), ["f_1", "😂", "❤️"]);
        assert!(words("sticker-0a", json!({"body": "Sticker"})).is_empty());
        assert!(words("mirror-0a", json!({"body": "Sticker"})).is_empty());
        assert_eq!(words("sticker-0a", json!({"body": "Frog"})), ["Frog"]);

        let images = json!({"a": {"url": "mxc://x/1"}, "b": {"url": "mxc://x/1"}, "c": {"url": "mxc://x/2"}});
        let images = merged(pack_images(&json!({"images": images}), "Room", false));
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].facts(), ["pack:Room", "word:a", "word:b"]);
    }

    #[test]
    fn edits_keep_the_rest() {
        let original = json!({"images": {"mine": {"url": "mxc://x/m", "extra": 1}}, "pack": {"a": "b"}, "other": [1]});
        let mut content = original.clone();
        insert(&mut content, "sticker-1".into(), json!({"url": "mxc://x/1"})).unwrap();
        assert_eq!(content["images"]["mine"], original["images"]["mine"]);
        assert!(!remove(&mut content, "sticker-2", &[]));
        assert!(remove(&mut content, "sticker-1", &[]));
        assert_eq!(content, original);

        insert(&mut content, "renamed".into(), json!({"url": "mxc://x/1"})).unwrap();
        assert!(remove(&mut content, "sticker-1", &["mxc://x/1".into()]));
        assert_eq!(content, original);
        assert!(insert(&mut json!({"images": 3}), "a".into(), json!({})).is_err());
    }

    #[test]
    fn copies_of_the_sticker_sync_are_no_favourites() {
        let hash = "0123456789abcdef0123";
        let (star, copy) = (shortcode(Kept::Favorite, hash), shortcode(Kept::Mirror, hash));
        assert_eq!((star.as_str(), copy.as_str()), ("sticker-0123456789abcdef", "mirror-0123456789abcdef"));
        let mut content = json!({"images": {
            &star: {"url": "mxc://x/1"}, &copy: {"url": "mxc://x/1"},
            "mirror-ffff": {"url": "mxc://x/2"}, "other": {"url": "mxc://x/3"},
        }});
        let favorites = |content: &Value, own: bool| -> usize {
            pack_images(content, "Room", own).iter().filter(|image| image.favorite).count()
        };
        // Only the entry made for a favourite, and only in the user's own pack.
        assert_eq!((favorites(&content, true), favorites(&content, false)), (1, 0));
        // The file that is both counts as a favourite, the one only copied does not.
        let merged = merged(pack_images(&content, "Room", true));
        let starred = merged.iter().filter(|image| image.favorite).map(|image| image.mxc.as_str());
        assert_eq!(starred.collect::<Vec<_>>(), ["mxc://x/1"]);
        assert_eq!(listed(&content), HashSet::from(["mxc://x/1".to_string(), "mxc://x/3".to_string()]));

        // Each entry goes for its own reason, whatever address they share.
        assert!(remove(&mut content, &star, &["mxc://x/1".into()]));
        assert_eq!(content["images"][&copy]["url"], "mxc://x/1");
        assert_eq!(listed(&content), HashSet::from(["mxc://x/3".to_string()]));
        assert!(!remove(&mut content, &star, &["mxc://x/1".into()]));
        assert!(remove(&mut content, &copy, &[]));
        assert_eq!(content["images"].as_object().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn failures_that_say_nothing_about_the_file() {
        let offline = anyhow::Error::from(std::io::Error::other("no route")).context("could not download the file");
        assert_eq!(failure(&offline), Failure::Connection);
        let late = tokio::time::timeout(Duration::ZERO, std::future::pending::<()>()).await.unwrap_err();
        assert_eq!(failure(&anyhow::Error::from(late).context("the download took too long")), Failure::Unavailable);
    }
}
