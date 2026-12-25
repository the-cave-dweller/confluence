//! Packs of the library that are kept on the account as packs of its own: in
//! the state of a room that is there for nothing else, enabled everywhere.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::model::{AccountState, MediaKind, OutgoingMedia, Sticker, StickerPack};
use matrix_sdk::Room;
use matrix_sdk::ruma::api::client::room::create_room::v3::{Request, RoomPreset};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::tag::{TagInfo, TagName};
use matrix_sdk::ruma::{OwnedMxcUri, RoomId, assign};
use serde_json::{Map, Value, json};

use crate::backend::{Session, lock};
use crate::packs::{COMBINED_COUNT, COMBINED_INDEX, COMBINED_KEY, NETWORK, ROOM_PACK, hash};
use crate::rooms::tidy;
use crate::{errors, media, say};

/// Data of the room that holds the packs, by which another device finds it.
const MARK: &str = "app.confluence.packs";
/// Name of that room.
const ROOM_NAME: &str = "Stickers";
/// Before the name of a pack, as the state key of its event.
const COPY: &str = "confluence-";
/// Bytes that a pack takes in one event. The server takes 65,536 with all that
/// goes around it.
const LARGEST_EVENT: usize = 60_000;
/// Letters that tell what a sticker stands for.
const LONGEST_BODY: usize = 200;
const LONGEST_NAME: usize = 40;

/// The name of a pack in its events, which is the same each time.
fn slug(id: &str) -> String {
    let id = id.to_lowercase().replace(':', "-");
    let plain = id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if plain && !id.is_empty() && id.len() <= LONGEST_NAME {
        return id;
    }
    let kept: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    let kept: String = kept.chars().take(LONGEST_NAME).collect();
    let mut whole = hash(id.as_bytes());
    whole.truncate(8);
    format!("{kept}-{whole}")
}

/// Whether an event is one of those of a pack.
fn is_piece(key: &str, pack: &str) -> bool {
    let rest = key.strip_prefix(pack);
    rest.is_some_and(|rest| {
        let number = rest.strip_prefix('-').unwrap_or_default();
        rest.is_empty() || !number.is_empty() && number.len() < 4 && number.bytes().all(|b| b.is_ascii_digit())
    })
}

/// What a sticker stands for, in few words: its emoji when it has any.
fn description(keywords: &[String]) -> Option<String> {
    let emoji: Vec<&str> =
        keywords.iter().map(|word| word.trim()).filter(|word| !word.chars().any(char::is_alphanumeric)).collect();
    let words = emoji.join(" ");
    let words = if words.trim().is_empty() { keywords.first()?.trim() } else { words.as_str() };
    let words: String = words.chars().take(LONGEST_BODY).collect();
    (!words.is_empty()).then_some(words)
}

/// The events of a pack: as many as it takes for all its images. Returns their
/// state keys and what is in each.
fn events_of(key: &str, about: &Value, images: Vec<(String, Value)>) -> Vec<(String, Value)> {
    let around = json!({"pack": about, "images": {}, COMBINED_KEY: key, COMBINED_INDEX: 999, COMBINED_COUNT: 999});
    // The names of the parts are a little longer.
    let around = around.to_string().len() + 32;
    let mut parts: Vec<Map<String, Value>> = Vec::new();
    let mut room = 0;
    for (code, image) in images {
        let size = json!(code).to_string().len() + image.to_string().len() + 2;
        if parts.is_empty() || size > room {
            parts.push(Map::new());
            room = LARGEST_EVENT.saturating_sub(around);
        }
        room = room.saturating_sub(size);
        if let Some(part) = parts.last_mut() {
            part.insert(code, image);
        }
    }
    let count = parts.len();
    let parts = parts.into_iter().enumerate().map(|(index, images)| {
        let mut content = json!({"pack": about, "images": images});
        if count == 1 {
            return (key.to_string(), content);
        }
        content[COMBINED_KEY] = json!(key);
        content[COMBINED_INDEX] = json!(index);
        content[COMBINED_COUNT] = json!(count);
        if index == 0 {
            return (key.to_string(), content);
        }
        // For the programs that show each part by itself.
        let name = about["display_name"].as_str().unwrap_or_default();
        content["pack"]["display_name"] = json!(format!("{name} (part {})", index + 1));
        (format!("{key}-{}", index + 1), content)
    });
    parts.collect()
}

impl Session {
    /// Whether a room is the one for the packs made here.
    pub async fn is_pack_room(&self, room: &Room) -> bool {
        self.room_data(room, MARK).await.is_some_and(|mark| mark.is_object())
    }

    /// The room for the packs, which is made for the first of them.
    async fn pack_room(self: &Arc<Self>) -> Result<Room> {
        for room in self.client.joined_rooms() {
            if self.is_pack_room(&room).await {
                return Ok(room);
            }
        }
        let refused = || Refused(say::NO_OWN_PACKS.into());
        if lock(&self.shelf).no_room {
            return Err(refused().into());
        }
        // It holds no messages, and what it holds is not encrypted anyway.
        let request = assign!(Request::new(), {
            name: Some(ROOM_NAME.to_string()),
            preset: Some(RoomPreset::PrivateChat),
        });
        let room = match self.client.create_room(request).await {
            Ok(room) => room,
            Err(e) if e.as_client_api_error().is_some_and(|e| e.status_code.as_u16() == 403) => {
                log::info!("[matrix] {} cannot make a room for its sticker packs: {e}", self.account);
                lock(&self.shelf).no_room = true;
                // Has the daemon ask again what the account can do.
                self.host.account_state(&self.account, AccountState::Online);
                return Err(refused().into());
            }
            Err(e) => return Err(errors::refused(e).context(say::PACK_UNCHANGED)),
        };
        if let Err(e) = self.write_room_data(&room, MARK, json!({})).await {
            // No device would find it again.
            if let Err(e) = room.leave().await {
                log::warn!("[matrix] a room that was made for sticker packs stays: {e}");
            }
            return Err(e);
        }
        // Other programs show it as a chat.
        if let Err(e) = room.set_tag(TagName::LowPriority, TagInfo::new()).await {
            log::info!("[matrix] the room of the sticker packs stays among the others: {e}");
        }
        if let Err(e) = self.set_muted(&room, Some(0)).await {
            log::info!("[matrix] the room of the sticker packs is not muted: {e:#}");
        }
        Ok(room)
    }

    /// The images of a copy, in order, and the address of each by its file.
    async fn copied_images(
        &self,
        slug: &str,
        stickers: &[Sticker],
    ) -> Result<(Vec<(String, Value)>, HashMap<String, String>)> {
        let mut images = Vec::new();
        let mut addresses = HashMap::new();
        for (sticker, number) in stickers.iter().zip(1..) {
            let file = OutgoingMedia { kind: MediaKind::Sticker, path: sticker.path.clone(), ..Default::default() };
            // One that is damaged does not keep the others back.
            let Ok(upload) = media::prepare(&file, None).await else {
                log::info!("[matrix] a sticker of a pack is not a valid image");
                continue;
            };
            let hash = hash(&upload.data);
            let mxc = match self.links.pack_images_with(&hash).into_iter().next() {
                Some(mxc) => mxc,
                None => {
                    let sent = self.client.media().upload(&upload.mime, upload.data.clone(), None).await;
                    let sent = sent.map_err(errors::refused).context("could not upload the sticker")?;
                    self.links.set_pack_image(sent.content_uri.as_str(), Some(&hash));
                    sent.content_uri.to_string()
                }
            };
            let source = MediaSource::Plain(OwnedMxcUri::from(mxc.as_str()));
            let content = serde_json::to_value(media::sticker_content(&upload, None, source))?;
            let mut image = json!({"url": mxc, "info": content["info"]});
            if let Some(body) = description(&sticker.keywords) {
                image["body"] = json!(body);
            }
            addresses.insert(sticker.path.clone(), mxc);
            images.push((format!("{slug}-{number}"), image));
        }
        Ok((images, addresses))
    }

    /// Keeps a pack of the library on the account, or brings the one that is
    /// there up to date. Returns its id.
    pub async fn mirror_pack(self: &Arc<Self>, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
        let _one = self.pack_copy.lock().await;
        let slug = slug(&pack.id);
        let key = format!("{COPY}{slug}");
        let room = self.pack_room().await?;
        let (images, addresses) = self.copied_images(&slug, stickers).await?;
        if images.is_empty() {
            return Err(Refused(say::BAD_STICKER.into()).into());
        }
        let usage = if pack.kind == "emoji" { "emoticon" } else { "sticker" };
        let icon = pack.icon.as_ref().and_then(|icon| addresses.get(icon)).cloned();
        let icon = icon.map_or_else(|| images[0].1["url"].clone(), Value::from);
        let about = json!({"display_name": tidy(&pack.title), "usage": [usage], "avatar_url": icon});
        let events = events_of(&key, &about, images);

        let id = format!("{}/{key}", room.room_id());
        let digest = hash(&serde_json::to_vec(&events)?);
        let written = self.links.mirrored(&pack.id).is_some_and(|(remote, hash)| remote == id && hash == digest);
        for (key, content) in &events {
            let stored = room.get_state_event(ROOM_PACK[0].into(), key).await?;
            let stored = stored.and_then(crate::packs::state_of).map(|(_, content)| content);
            // What was written may not have come back yet.
            if stored.as_ref() == Some(content) || stored.is_none() && written {
                continue;
            }
            let sent = room.send_state_event_raw(ROOM_PACK[0], key, content.clone()).await;
            sent.map_err(errors::refused).context(say::PACK_UNCHANGED)?;
        }
        let keys: Vec<String> = events.iter().map(|(key, _)| key.clone()).collect();
        // It was larger before.
        let there = self.pack_parts(&room).await?;
        let over = there.into_iter().filter(|part| is_piece(&part.key, &key) && !keys.contains(&part.key));
        let over: Vec<(String, String)> = over.map(|part| (part.kind, part.key)).collect();
        self.take_away(&room, &over).await?;
        if !written {
            // Known as a copy before it is one of the packs of the account, and
            // as a whole one only when nothing failed.
            self.links.save_mirrored(&pack.id, &id, "");
            if !self.is_enabled(&room, &keys).await? {
                self.enable_pack(&room, &keys, true).await?;
            }
            self.links.save_mirrored(&pack.id, &id, &digest);
        }
        self.packs_changed();
        Ok(id)
    }

    /// Takes away the copy of a pack. One that is gone already is no obstacle.
    pub async fn unmirror_pack(&self, remote: &str) -> Result<()> {
        let _one = self.pack_copy.lock().await;
        let remote = remote.strip_prefix(NETWORK).unwrap_or(remote);
        let unknown = || anyhow!(Refused(say::NO_PACK.into()));
        let (id, key) = remote.split_once('/').filter(|(_, key)| key.starts_with(COPY)).ok_or_else(unknown)?;
        let id = <&RoomId>::try_from(id).map_err(|_| unknown())?;
        if let Some(room) = self.client.get_room(id) {
            if !self.is_pack_room(&room).await {
                return Err(unknown());
            }
            let parts = self.pack_parts(&room).await?.into_iter().filter(|part| is_piece(&part.key, key));
            let parts: Vec<(String, String)> = parts.map(|part| (part.kind, part.key)).collect();
            self.take_away(&room, &parts).await?;
        }
        self.links.forget_mirrored(remote);
        self.packs_changed();
        Ok(())
    }

    async fn take_away(&self, room: &Room, parts: &[(String, String)]) -> Result<()> {
        if parts.is_empty() {
            return Ok(());
        }
        let keys: Vec<String> = parts.iter().map(|(_, key)| key.clone()).collect();
        self.enable_pack(room, &keys, false).await?;
        self.empty_pack(room, parts).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_has_the_same_name_each_time() {
        assert_eq!(slug("telegram:123"), "telegram-123");
        assert_eq!(slug("local:cats"), "local-cats");
        let odd = slug("local:Gatos de Ñoño");
        assert!(odd.starts_with("local-gatosdeoo-") && odd == slug("local:Gatos de Ñoño"), "{odd}");
        assert_ne!(odd, slug("local:Gatos de Ñoñó"));
        assert!(slug(&"a".repeat(500)).len() < 60);
        // One whose name goes on is another pack.
        for (key, piece) in [
            ("confluence-a", true),
            ("confluence-a-2", true),
            ("confluence-a-12", true),
            ("confluence-a-b", false),
            ("confluence-ab", false),
            ("confluence-a-", false),
            ("confluence-a-12345", false),
        ] {
            assert_eq!(is_piece(key, "confluence-a"), piece, "{key}");
        }
    }

    #[test]
    fn a_sticker_is_described_by_its_emoji() {
        let words = |words: &[&str]| description(&words.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(words(&["wave", "👋", "😂"]).as_deref(), Some("👋 😂"));
        assert_eq!(words(&["wave", "hello"]).as_deref(), Some("wave"));
        assert_eq!(words(&[]), None);
        assert_eq!(words(&["  "]), None);
    }

    #[test]
    fn a_small_pack_is_one_event() {
        let about = json!({"display_name": "Cats", "usage": ["sticker"]});
        let events = events_of("confluence-a", &about, vec![("a-1".into(), json!({"url": "mxc://x/1"}))]);
        let content = json!({"pack": about, "images": {"a-1": {"url": "mxc://x/1"}}});
        assert_eq!(events, [("confluence-a".to_string(), content)]);
    }
}
