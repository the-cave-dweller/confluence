//! Matrix rooms as chats: name, kind, counters, bridge and avatar.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use matrix_sdk::media::{MediaFormat, MediaThumbnailSettings};
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::{RoomAccountDataEventType, StateEventType};
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri, OwnedUserId, UInt, UserId};
use matrix_sdk::{Room, RoomDisplayName, RoomMemberships};
use serde_json::Value;
use confluence_core::model::{Chat, ChatKind};
use confluence_core::network;

use crate::backend::Session;
use crate::mapping::{self, Bridge, localpart};
use crate::media;
use crate::sync::now;

const AVATAR_SIZE: u32 = 128;
/// Up to here a room may be a bridged one-to-one chat: both people and the bot.
const FEW_MEMBERS: u64 = 3;

/// Set once the server has sent an unread count.
const COUNTS: &str = "server-counts";

/// Someone else in a room, as shown in its name.
struct Person {
    name: String,
    avatar: Option<OwnedMxcUri>,
}

impl Session {
    /// Bridge data of a room, read from the store once. On a Beeper account
    /// only the bridge's own bot is believed, and only in the event that all
    /// of Beeper's bridges send; until it comes, the members tell the network.
    pub async fn bridge(&self, room: &Room) -> Bridge {
        let id = room.room_id().as_str();
        if let Some(bridge) = self.bridges().get(id) {
            return bridge.clone();
        }
        let kinds: &[&str] = if self.beeper { &["m.bridge"] } else { &["m.bridge", "uk.half-shot.bridge"] };
        let mut found = None;
        for kind in kinds.iter().copied() {
            let events = match room.get_state_events(StateEventType::from(kind)).await {
                Ok(events) => events,
                Err(e) => {
                    log::warn!("[matrix] bridge state of {id}: {e}");
                    return Bridge::default();
                }
            };
            found = events.iter().find_map(|event| {
                use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState as State;
                let (sender, content) = match event {
                    State::Sync(raw) => (raw.get_field::<String>("sender"), raw.get_field::<Value>("content")),
                    State::Stripped(raw) => (raw.get_field::<String>("sender"), raw.get_field::<Value>("content")),
                };
                if self.beeper && !mapping::is_bridge_bot(&sender.ok()??) {
                    return None;
                }
                mapping::bridge(&content.ok()??)
            });
            if found.is_some() {
                break;
            }
        }
        let found = match found {
            Some(bridge) => bridge,
            None if self.beeper => {
                let mut others = self.other_ids(room).await;
                // In a group with a name the server names nobody.
                let stored = self.client.state_store().get_user_ids(room.room_id(), RoomMemberships::ACTIVE).await;
                let stored = stored.unwrap_or_default().into_iter();
                let more: Vec<_> = stored.filter(|id| *id != self.me && !others.contains(id)).collect();
                others.extend(more);
                mapping::bridge_of_members(others.iter().map(|user| user.as_str()))
            }
            None => Bridge::default(),
        };
        if let Some(network) = &found.network {
            self.note_network(network);
        }
        self.bridges().insert(id.to_string(), found.clone());
        found
    }

    /// Tells the log, once, of a network that has no name here.
    pub fn note_network(&self, network: &str) {
        if network::known(network).is_none() && self.first_attempt(&format!("network {network}")) {
            log::info!("[matrix] unknown bridged network: {}", network.escape_debug());
        }
    }

    pub fn forget_bridge(&self, room: &str) {
        self.bridges().remove(room);
    }

    /// Creates or updates the chat of a joined room when something changed.
    /// `newest` orders a new chat until its first message is stored, and
    /// `counted` replaces the unread count on servers that keep none.
    pub async fn refresh_chat(self: &Arc<Self>, room: &Room, newest: i64, counted: Option<u32>) -> Option<ChatKind> {
        if room.is_space() {
            return None;
        }
        let id = room.room_id().as_str();
        let stored = self.host.get_chat(&self.account, id);
        let bridge = self.bridge(room).await;
        let others = self.others(room, bridge.bot.as_deref()).await;
        let direct = match bridge.direct {
            Some(direct) => direct,
            None => {
                let bots = u64::from(bridge.bot.is_some());
                room.is_direct().await.unwrap_or(false)
                    || room.name().is_none() && room.active_members_count().saturating_sub(bots) == 2
            }
        };
        let kind = if direct { ChatKind::Direct } else { ChatKind::Group };

        let avatar =
            room.avatar_url().or_else(|| others.first().filter(|_| direct).and_then(|person| person.avatar.clone()));
        let avatar = avatar.and_then(|url| {
            let path = self.avatar_path(&url);
            if path.exists() {
                return path.to_str().map(str::to_string);
            }
            self.fetch_avatar(id.to_string(), url, path);
            stored.as_ref().and_then(|chat| chat.avatar.clone())
        });

        let muted = self.beeper_muted(room).await
            || self.notification_settings().await.get_user_defined_room_notification_mode(room.room_id()).await
                == Some(RoomNotificationMode::Mute);
        let unread = self
            .server_count(room.unread_notification_counts().notification_count)
            .or(counted)
            .or(stored.as_ref().map(|chat| chat.unread))
            .unwrap_or(0)
            .max(u32::from(room.is_marked_unread()));

        let chat = Chat {
            account: self.account.clone(),
            id: id.to_string(),
            name: self.chat_name(room, &others).await,
            avatar,
            kind,
            unread,
            muted,
            pinned: room.is_favourite(),
            archived: stored.as_ref().is_some_and(|chat| chat.archived),
            last_ts: stored.as_ref().map_or(newest, |chat| chat.last_ts),
            preview: stored.as_ref().map_or_else(String::new, |chat| chat.preview.clone()),
            network: bridge.network,
            // The daemon fills in the rest.
            ..stored.clone().unwrap_or_default()
        };
        if stored.as_ref() != Some(&chat) {
            self.host.upsert_chat(chat);
        }
        Some(kind)
    }

    /// The most relevant other members, the bridge bot included.
    async fn other_ids(&self, room: &Room) -> Vec<OwnedUserId> {
        let mut ids: Vec<OwnedUserId> = room.heroes().await.into_iter().map(|hero| hero.user_id).collect();
        if ids.is_empty() && room.active_members_count() <= FEW_MEMBERS {
            // The server leaves the heroes out of rooms that have a name.
            let members = room.members_no_sync(RoomMemberships::ACTIVE).await.unwrap_or_default();
            ids = members.iter().map(|member| member.user_id().to_owned()).collect();
        }
        ids.retain(|id| *id != self.me);
        ids
    }

    /// The same without the bridge bot, as they are shown.
    async fn others(&self, room: &Room, bot: Option<&str>) -> Vec<Person> {
        let mut ids = self.other_ids(room).await;
        ids.retain(|id| bot != Some(id.as_str()));
        let mut people = Vec::with_capacity(ids.len());
        for id in ids {
            let member = room.get_member_no_sync(&id).await.ok().flatten();
            let name =
                member.as_ref().and_then(|member| member.display_name()).unwrap_or_else(|| localpart(id.as_str()));
            people.push(Person {
                name: name.to_string(),
                avatar: member.as_ref().and_then(|member| member.avatar_url()).map(ToOwned::to_owned),
            });
        }
        people
    }

    async fn beeper_muted(&self, room: &Room) -> bool {
        match room.account_data(RoomAccountDataEventType::from("com.beeper.mute")).await {
            Ok(Some(raw)) => {
                raw.get_field::<Value>("content").ok().flatten().is_some_and(|c| mapping::beeper_muted(&c, now()))
            }
            _ => false,
        }
    }

    /// The server's unread count, or nothing while the server has not shown
    /// that it counts at all. Beeper serves bridged rooms with software of its
    /// own, and its clients can count by themselves.
    fn server_count(&self, count: u64) -> Option<u32> {
        if self.links.flag(COUNTS) {
            return Some(u32::try_from(count).unwrap_or(u32::MAX));
        }
        (count > 0).then(|| {
            self.links.set_flag(COUNTS);
            u32::try_from(count).unwrap_or(u32::MAX)
        })
    }

    async fn chat_name(&self, room: &Room, others: &[Person]) -> String {
        let name = match room.display_name().await {
            Ok(name) => name,
            Err(e) => {
                log::warn!("[matrix] name of {}: {e}", room.room_id());
                RoomDisplayName::Empty
            }
        };
        match name {
            RoomDisplayName::Named(name) | RoomDisplayName::Aliased(name) => name,
            // The computed name would include the bridge bot.
            RoomDisplayName::Calculated(name) => match joined_names(others) {
                Some(names) if room.active_members_count() <= FEW_MEMBERS => names,
                _ => name,
            },
            RoomDisplayName::EmptyWas(name) => name,
            RoomDisplayName::Empty => joined_names(others).unwrap_or_else(|| "Empty chat".to_string()),
        }
    }

    /// Display names from the local store; members are loaded lazily, so an
    /// unknown one falls back to the user id later.
    pub async fn names<'a>(&self, room: &Room, users: impl Iterator<Item = &'a str>) -> HashMap<String, String> {
        let users: HashSet<&str> = users.collect();
        let mut names = HashMap::with_capacity(users.len());
        for user in users {
            let Ok(id) = <&UserId>::try_from(user) else { continue };
            if let Ok(Some(member)) = room.get_member_no_sync(id).await
                && let Some(name) = member.display_name()
            {
                names.insert(user.to_string(), name.to_string());
            }
        }
        names
    }

    fn avatar_path(&self, url: &MxcUri) -> PathBuf {
        let name = format!("avatar-{}", media::file_stem(url.as_str().trim_start_matches("mxc://")));
        self.host.media_dir(&self.account).join(name)
    }

    fn fetch_avatar(self: &Arc<Self>, chat: String, url: OwnedMxcUri, path: PathBuf) {
        // One attempt per run: a missing file would be requested on every update.
        if !self.first_attempt(&format!("{chat} {url}")) {
            return;
        }
        let session = self.clone();
        self.spawn(async move {
            let Ok(_permit) = session.downloads.acquire().await else { return };
            if !path.exists() {
                let size = UInt::from(AVATAR_SIZE);
                let thumbnail = MediaFormat::Thumbnail(MediaThumbnailSettings::new(size, size));
                let source = || MediaSource::Plain(url.clone());
                let mut result = media::download(&session.client, source(), thumbnail, &path, |_, _| ()).await;
                if result.is_err() {
                    // Some servers cannot scale the images of bridged networks.
                    result = media::download(&session.client, source(), MediaFormat::File, &path, |_, _| ()).await;
                }
                if let Err(e) = result {
                    log::debug!("[matrix] avatar of {chat}: {e:#}");
                    return;
                }
            }
            let Some(mut stored) = session.host.get_chat(&session.account, &chat) else { return };
            stored.avatar = path.to_str().map(str::to_string);
            session.host.upsert_chat(stored);
        });
    }
}

fn joined_names(people: &[Person]) -> Option<String> {
    let names: Vec<&str> = people.iter().map(|person| person.name.as_str()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}
