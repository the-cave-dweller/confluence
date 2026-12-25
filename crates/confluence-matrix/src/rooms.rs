//! Matrix rooms as chats: name, kind, what they allow, counters, bridge and
//! avatar.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::media::{MediaFormat, MediaThumbnailSettings};
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::events::tag::TagName;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::room::JoinRule;
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri, OwnedUserId, UInt, UserId};
use matrix_sdk::{Room, RoomDisplayName, RoomMemberships, RoomState};
use serde::de::DeserializeOwned;
use serde_json::Value;
use confluence_core::model::{Chat, ChatKind, Closed, Membership, Mirror, Timestamp, shape};
use confluence_core::network;

use crate::backend::Session;
use crate::caps::{self, Facts, Own, StateItem};
use crate::inbox::MUTE;
use crate::mapping::{self, Bridge, localpart};
use crate::media;
use crate::sync::now;

const AVATAR_SIZE: u32 = 128;
/// Characters of a name that are shown. Matrix sets no limit, and anybody can
/// give a room or themselves any name.
const LONGEST_NAME: usize = 200;
/// State of the room where a Beeper account keeps notes for itself.
const NOTES: &str = "com.beeper.rooms.note_to_self";
/// Rooms in which Beeper's programs keep data instead of messages.
const HIDDEN: &[&str] = &[
    "!transcriptions:beeper.local",
    "!bookmarks:beeper.local",
    "!blasts:beeper.local",
    "!removed-messages:beeper.local",
    "!reminders:beeper.local",
];
/// Up to here a room may be a bridged one-to-one chat: both people and the bot.
const FEW_MEMBERS: u64 = 3;

/// Set once the server has sent an unread count.
const COUNTS: &str = "server-counts";

/// Unread messages, and those of them that mention the account.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counted {
    pub unread: u32,
    pub mentions: u32,
}

impl Counted {
    /// These, after the ones a chat had.
    pub fn after(self, chat: Option<&Chat>) -> Self {
        let (unread, mentions) = chat.map_or((0, 0), |chat| (chat.unread, chat.mentions));
        Self { unread: unread + self.unread, mentions: mentions + self.mentions }
    }
}

/// A name as it can be shown: on one line and not without end.
pub fn tidy(name: &str) -> String {
    let words = name.split(|letter: char| letter.is_control() || letter.is_whitespace());
    let name = words.filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    name.chars().take(LONGEST_NAME).collect()
}

/// Reads a state event as the server sent it.
fn state_item(event: &RawAnySyncOrStrippedState) -> Option<StateItem> {
    fn field<T: DeserializeOwned>(event: &RawAnySyncOrStrippedState, name: &str) -> Option<T> {
        match event {
            RawAnySyncOrStrippedState::Sync(raw) => raw.get_field(name),
            RawAnySyncOrStrippedState::Stripped(raw) => raw.get_field(name),
        }
        .ok()
        .flatten()
    }
    Some(StateItem {
        key: field(event, "state_key").unwrap_or_default(),
        sender: field(event, "sender")?,
        ts: field(event, "origin_server_ts").unwrap_or_default(),
        content: field(event, "content").unwrap_or_default(),
    })
}

/// Someone else in a room, as shown in its name.
struct Other {
    id: OwnedUserId,
    name: String,
    avatar: Option<OwnedMxcUri>,
}

impl Session {
    /// Whether a room is the one where the server tells the account something.
    async fn is_notices(&self, room: &Room) -> bool {
        let tags = room.tags().await.ok().flatten();
        !self.beeper && tags.is_some_and(|tags| tags.contains_key(&TagName::ServerNotice))
    }

    /// The state events of one type, or nothing when the store fails.
    async fn state(&self, room: &Room, kind: &str) -> Option<Vec<StateItem>> {
        let events = room.get_state_events(StateEventType::from(kind)).await;
        let events = events.inspect_err(|e| log::warn!("[matrix] {kind} of {}: {e}", room.room_id())).ok()?;
        Some(events.iter().filter_map(state_item).collect())
    }

    /// One state event, when it is stored here.
    pub async fn state_event(&self, room: &Room, kind: StateEventType, key: &str) -> Option<StateItem> {
        state_item(&room.get_state_event(kind, key).await.ok()??)
    }

    /// Bridge data of a room and what else is read of its state, once. On a
    /// Beeper account only the bridge's own bot is believed, and only in the
    /// event that all of Beeper's bridges send; until it comes, the members
    /// tell the network.
    pub async fn bridge(&self, room: &Room) -> Bridge {
        let id = room.room_id().as_str();
        if let Some(bridge) = self.bridges().get(id) {
            return bridge.clone();
        }
        let kinds: &[&str] = if self.beeper { &["m.bridge"] } else { &["m.bridge", "uk.half-shot.bridge"] };
        let mut found = None;
        for kind in kinds.iter().copied() {
            let Some(events) = self.state(room, kind).await else { return Bridge::default() };
            let mut told = events.into_iter().filter(|event| !self.beeper || mapping::is_bridge_bot(&event.sender));
            found = told.find_map(|event| Some((mapping::bridge(&event.content)?, event.key)));
            if found.is_some() {
                break;
            }
        }
        let (mut found, key) = match found {
            Some((bridge, key)) => (bridge, Some(key)),
            None if self.beeper => {
                let mut others = self.other_ids(room).await;
                // In a group with a name the server names nobody.
                let stored = self.client.state_store().get_user_ids(room.room_id(), RoomMemberships::ACTIVE).await;
                let stored = stored.unwrap_or_default().into_iter();
                let more: Vec<_> = stored.filter(|id| *id != self.me && !others.contains(id)).collect();
                others.extend(more);
                (mapping::bridge_of_members(others.iter().map(|user| user.as_str())), None)
            }
            None => (Bridge::default(), None),
        };
        if let Some(network) = &found.network {
            self.note_network(network);
            let events = self.state(room, caps::ROOM_FEATURES).await.unwrap_or_default();
            let said = caps::declared(&events, key.as_deref(), self.beeper);
            if let Some(said) = &said {
                log::debug!("[matrix] a room of {} says: {said:?}", network.escape_debug());
            }
            found.features = said.or_else(|| caps::fallback(network)).map(Arc::new);
        }
        let timers = self.state(room, caps::TIMER).await.unwrap_or_default();
        found.timer = timers.iter().find(|event| event.key.is_empty()).and_then(|event| timer(&event.content));
        if self.beeper {
            let notes = self.state(room, NOTES).await.unwrap_or_default();
            found.notes = notes.iter().any(|event| event.content.is_object());
        }
        self.bridges().insert(id.to_string(), found.clone());
        found
    }

    /// Whether a room holds something else than a conversation: a space, a
    /// label, a merged chat, a room of a program for its own data.
    pub async fn hidden(&self, room: &Room) -> bool {
        room.is_space()
            || room.create_content().is_some_and(|create| create.room_type.is_some())
            || self.beeper && HIDDEN.contains(&room.room_id().as_str())
            || matches!(self.bridge(room).await.kind.as_deref(), Some("space" | "personal_filtering_space"))
            || self.is_pack_room(room).await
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
    /// `counted` replaces the counts of servers that keep none.
    pub async fn refresh_chat(
        self: &Arc<Self>,
        room: &Room,
        newest: Timestamp,
        counted: Option<Counted>,
    ) -> Option<ChatKind> {
        let id = room.room_id().as_str();
        // A chat that is kept without its room is not brought up to date.
        if room.state() != RoomState::Joined || self.links.replaced(id).is_some() {
            return None;
        }
        let stored = self.host.get_chat(&self.account, id);
        if self.hidden(room).await {
            if stored.is_some() {
                self.host.remove_chat(&self.account, id);
            }
            return None;
        }
        let bridge = self.bridge(room).await;
        let others = self.others(room, bridge.bot.as_deref()).await;
        let direct = match bridge.direct {
            Some(direct) => direct,
            None => {
                room.is_direct().await.unwrap_or(false)
                    || room.name().is_none()
                        && room.active_members_count() > 1
                        && self.people_count(room, true).await <= 2
            }
        };
        let levels = room.power_levels().await.ok();
        // Until the server tells them, nothing is taken away.
        let mut own = levels.as_ref().map_or_else(Own::default, |levels| Own::of(levels, &self.me));
        // The server itself writes there, and reads nothing.
        let notices = self.is_notices(room).await;
        own.send_message &= !notices;
        let read_only = levels.is_some_and(|levels| levels.events_default > levels.users_default);
        let bridged = bridge.network.is_some();
        let kind = if direct {
            ChatKind::Direct
        } else if bridge.kind.as_deref().is_some_and(is_channel) || !bridged && read_only {
            ChatKind::Channel
        } else {
            ChatKind::Group
        };

        let only_me = room.joined_members_count() == 1 && room.active_members_count() == 1;
        let alone = !bridged && others.is_empty() && only_me;
        let shape = if bridge.notes || alone || bridge.own && direct {
            shape::SAVED
        } else if bridge.service || notices {
            shape::SERVICE
        } else {
            match others.first().filter(|_| direct) {
                Some(other) if self.person_here(room, &other.id).await.network_bot => shape::BOT,
                _ => "",
            }
        };
        let other = others.first().filter(|_| direct && matches!(shape, "" | shape::BOT));
        let blocked = match other {
            Some(other) => bridge.blocked || self.client.is_user_ignored(&other.id).await,
            None => false,
        };
        let facts = Facts {
            beeper: self.beeper,
            bridged,
            direct,
            encrypted: room.encryption_state().is_encrypted(),
            person: direct && shape.is_empty(),
            knock_room: matches!(room.join_rule(), Some(JoinRule::Knock | JoinRule::KnockRestricted(_))),
            plain_presence: self.tells_presence(),
            features: bridge.features.as_deref(),
            upload_limit: self.upload_limit(),
            own,
            ..Default::default()
        };
        let (caps, limits) = caps::offered(&facts);
        let network_down = bridge.network.as_deref().is_some_and(|network| self.network_down(network));
        let read = if notices { ChatKind::Channel } else { kind };
        let closed = closed(&bridge, &facts, blocked, room.is_tombstoned(), read, network_down);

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

        let tags = self.tags(room).await;
        let pinned = tags.favourite.is_some();
        let (marked_unread, mark) = self.unread_mark(room).await;
        let archived =
            if self.beeper { self.is_archived(room, pinned, marked_unread, mark).await } else { tags.low_priority };
        let (muted, muted_until) = self.mute(room, bridged, stored.as_ref()).await;
        self.mute_ends(muted_until);
        let counts = self.counts(room, counted, stored.as_ref());

        let chat = Chat {
            account: self.account.clone(),
            id: id.to_string(),
            name: self.chat_name(room, &others).await,
            avatar,
            kind,
            unread: counts.unread,
            mentions: counts.mentions,
            marked_unread,
            muted,
            muted_until,
            pinned,
            pin_order: if pinned { self.pin_places().await.get(id).copied() } else { None },
            archived,
            last_ts: stored.as_ref().map_or(newest, |chat| chat.last_ts),
            preview: stored.as_ref().map_or_else(String::new, |chat| chat.preview.clone()),
            mirror: mirror(&bridge),
            disappearing: bridge.timer,
            network: bridge.network,
            caps: Some(caps),
            limits: Some(limits),
            shape: shape.to_string(),
            membership: Membership::Member,
            closed,
            blocked,
            verified: false,
            pinned_message: self.pins(room).last().map(ToString::to_string),
            // The daemon fills in the rest.
            ..stored.clone().unwrap_or_default()
        };
        if stored.as_ref() != Some(&chat) {
            self.host.upsert_chat(chat);
        }
        Some(kind)
    }

    /// Looks again at the chats at the top of the list: when one comes, goes
    /// or moves, so do the places of the others.
    pub async fn refresh_pinned(self: &Arc<Self>) {
        for room in self.client.joined_rooms() {
            if self.tags(&room).await.favourite.is_some() {
                self.refresh_chat(&room, 0, None).await;
            }
        }
    }

    /// The most relevant other members, the bridge bot included.
    pub async fn other_ids(&self, room: &Room) -> Vec<OwnedUserId> {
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
    async fn others(&self, room: &Room, bot: Option<&str>) -> Vec<Other> {
        let mut ids = self.other_ids(room).await;
        ids.retain(|id| bot != Some(id.as_str()));
        let mut people = Vec::with_capacity(ids.len());
        for id in ids {
            let member = room.get_member_no_sync(&id).await.ok().flatten();
            let name =
                member.as_ref().and_then(|member| member.display_name()).unwrap_or_else(|| localpart(id.as_str()));
            people.push(Other {
                name: name.to_string(),
                avatar: member.as_ref().and_then(|member| member.avatar_url()).map(ToOwned::to_owned),
                id,
            });
        }
        people
    }

    /// Whether a room is muted, and until when if that ends.
    async fn mute(&self, room: &Room, bridged: bool, stored: Option<&Chat>) -> (bool, Option<Timestamp>) {
        let data = if self.beeper { self.room_data(room, MUTE).await } else { None };
        let (muted, until) = mapping::mute(data.as_ref(), self.silenced(room, bridged).await, now());
        // A push rule has no end, so the one asked for here is kept beside it.
        let kept = stored.filter(|chat| chat.muted && !self.beeper).and_then(|chat| chat.muted_until);
        (muted, until.or(kept.filter(|_| muted)))
    }

    /// Whether a push rule silences a room.
    pub async fn silenced(&self, room: &Room, bridged: bool) -> bool {
        if let Some(rule) = self.written_rule(room.room_id().as_str()) {
            return rule;
        }
        let settings = self.notification_settings().await;
        match settings.get_user_defined_room_notification_mode(room.room_id()).await {
            Some(RoomNotificationMode::Mute) => true,
            // How bridges and Beeper mute a room. Elsewhere it stands for
            // hearing of mentions only.
            Some(RoomNotificationMode::MentionsAndKeywordsOnly) => self.beeper || bridged,
            _ => false,
        }
    }

    /// The unread messages of a room: as the server counts them, or while it
    /// has not shown that it counts at all, as they were counted here. Beeper
    /// serves bridged rooms with software of its own, and its clients can count
    /// by themselves. What mentions the account is counted at both ends: the
    /// server cannot read encrypted messages, and the library looks at the ones
    /// of a sync after this.
    fn counts(&self, room: &Room, counted: Option<Counted>, stored: Option<&Chat>) -> Counted {
        let server = room.unread_notification_counts();
        if server.notification_count > 0 && !self.links.flag(COUNTS) {
            self.links.set_flag(COUNTS);
        }
        let known = stored.map(|chat| Counted { unread: chat.unread, mentions: chat.mentions });
        let here = counted.or(known).unwrap_or_default();
        let number = |count: u64| u32::try_from(count).unwrap_or(u32::MAX);
        let unread = if self.links.flag(COUNTS) { number(server.notification_count) } else { here.unread };
        let mentions = number(server.highlight_count.max(room.num_unread_mentions())).max(here.mentions);
        Counted { unread, mentions: mentions.min(unread) }
    }

    /// The name of a room that is not a chat like the others yet.
    pub async fn name_of(&self, room: &Room) -> String {
        let bot = self.bridge(room).await.bot;
        self.chat_name(room, &self.others(room, bot.as_deref()).await).await
    }

    async fn chat_name(&self, room: &Room, others: &[Other]) -> String {
        tidy(&self.whole_name(room, others).await)
    }

    async fn whole_name(&self, room: &Room, others: &[Other]) -> String {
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

    pub fn avatar_path(&self, url: &MxcUri) -> PathBuf {
        let name = format!("avatar-{}", media::file_stem(url.as_str().trim_start_matches("mxc://")));
        self.host.media_dir(&self.account).join(name)
    }

    /// Downloads a picture in the size of a list, unless it is there.
    pub async fn fetch_small(&self, url: &MxcUri, path: &Path) -> Result<()> {
        let _permit = self.downloads.acquire().await?;
        if path.exists() {
            return Ok(());
        }
        let size = UInt::from(AVATAR_SIZE);
        let thumbnail = MediaFormat::Thumbnail(MediaThumbnailSettings::new(size, size));
        let source = || MediaSource::Plain(url.to_owned());
        if media::download(&self.client, source(), thumbnail, path, |_, _| ()).await.is_ok() {
            return Ok(());
        }
        // Some servers cannot scale the images of bridged networks.
        media::download(&self.client, source(), MediaFormat::File, path, |_, _| ()).await
    }

    fn fetch_avatar(self: &Arc<Self>, chat: String, url: OwnedMxcUri, path: PathBuf) {
        // One attempt per connection: a missing file would be requested on every
        // update.
        if !self.first_attempt(&format!("{chat} {url}")) {
            return;
        }
        let session = self.clone();
        self.spawn(async move {
            if let Err(e) = session.fetch_small(&url, &path).await {
                log::debug!("[matrix] avatar of {chat}: {e:#}");
                return;
            }
            let Some(mut stored) = session.host.get_chat(&session.account, &chat) else { return };
            stored.avatar = path.to_str().map(str::to_string);
            session.host.upsert_chat(stored);
        });
    }
}

/// Seconds of `com.beeper.disappearing_timer`, when it is on.
fn timer(content: &Value) -> Option<u32> {
    let ms = content.get("timer").and_then(Value::as_u64)?;
    u32::try_from(ms / 1000).ok().filter(|seconds| *seconds > 0)
}

/// Whether the name a bridge has for a kind of chat is that of one that only
/// some write in.
fn is_channel(kind: &str) -> bool {
    kind.contains("channel") || kind.contains("broadcast")
}

fn mirror(bridge: &Bridge) -> Option<Mirror> {
    Some(Mirror { network: bridge.network.clone()?, remote: bridge.remote.clone()? })
}

/// Why nothing can be written in a chat, the reason that counts most first.
fn closed(
    bridge: &Bridge,
    facts: &Facts,
    blocked: bool,
    tombstoned: bool,
    kind: ChatKind,
    network_down: bool,
) -> Option<Closed> {
    let because = |reason: &str, remedy: Option<&str>| {
        Some(Closed { reason: reason.into(), until: None, remedy: remedy.map(str::to_string) })
    };
    if blocked {
        let kept = facts.features.is_some_and(|features| features.no_unblock);
        because("blocked", (!kept).then_some("unblock"))
    } else if bridge.request && bridge.accepts_with_button() {
        because("request", Some("accept"))
    } else if tombstoned {
        because("not_member", Some("join"))
    } else if !facts.own.send_message {
        because(if kind == ChatKind::Channel { "channel" } else { "admins_only" }, None)
    } else if network_down {
        because("bridge", None)
    } else {
        None
    }
}

/// Places of the pinned rooms, given with the numbers of their tags, lowest
/// first. `listed` are the ones whose order is kept in a list, which go before
/// the others.
pub fn pin_places(mut pinned: Vec<(String, Option<f64>)>, listed: &[String]) -> HashMap<String, u32> {
    let place = |room: &str| listed.iter().position(|id| id == room).unwrap_or(usize::MAX);
    let number = |order: Option<f64>| order.unwrap_or(f64::INFINITY);
    pinned.sort_by(|(a, x), (b, y)| {
        let listed = place(a).cmp(&place(b));
        listed.then(number(*x).partial_cmp(&number(*y)).unwrap_or(Ordering::Equal)).then_with(|| a.cmp(b))
    });
    pinned.into_iter().zip(0..).map(|((room, _), place)| (room, place)).collect()
}

fn joined_names(people: &[Other]) -> Option<String> {
    let names: Vec<&str> = people.iter().map(|person| person.name.as_str()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[test]
    fn names_fit_on_a_line() {
        assert_eq!(tidy(" Ana\n\n García\u{7} "), "Ana García");
        assert_eq!(tidy(&"ñ".repeat(5000)), "ñ".repeat(200));
        assert_eq!(tidy("\u{0}"), "");
    }

    #[test]
    fn pin_order_follows_the_tag_order() {
        let pinned = || {
            let rooms = [("!c", None), ("!b", Some(0.5)), ("!a", None), ("!d", Some(0.1)), ("!e", Some(0.5))];
            rooms.map(|(room, order)| (room.to_string(), order)).to_vec()
        };
        let shown = |listed: &[&str]| {
            let listed: Vec<String> = listed.iter().map(ToString::to_string).collect();
            let mut places: Vec<_> = pin_places(pinned(), &listed).into_iter().collect();
            places.sort_by_key(|(_, place)| *place);
            assert!(places.iter().map(|(_, place)| *place).eq(0..5));
            places.into_iter().map(|(room, _)| room).collect::<Vec<_>>()
        };
        // Those without a number last, by their id.
        assert_eq!(shown(&[]), ["!d", "!b", "!e", "!a", "!c"]);
        // The list of a Beeper account goes first, whatever else it names.
        assert_eq!(shown(&["!a", "!z", "!b"]), ["!a", "!b", "!d", "!e", "!c"]);
    }

    #[test]
    fn a_timer_is_read_in_seconds() {
        assert_eq!(timer(&json!({"type": "after_send", "timer": 604_800_000u64})), Some(604_800));
        for off in [json!({}), json!({"timer": 0}), json!({"timer": -5}), json!({"timer": null}), json!(null)] {
            assert_eq!(timer(&off), None);
        }
    }

    #[test]
    fn the_reason_that_counts_most_closes_a_chat() {
        let features = |value: Value| Some(Arc::new(caps::RoomFeatures::deserialize(value).unwrap()));
        let why = |bridge: &Bridge, blocked, tombstoned, writes, down| {
            let own = Own { send_message: writes, ..Default::default() };
            let facts = Facts { own, features: bridge.features.as_deref(), ..Default::default() };
            let closed = closed(bridge, &facts, blocked, tombstoned, ChatKind::Group, down);
            closed.map(|closed| (closed.reason, closed.remedy))
        };
        let reason = |reason: &str, remedy: Option<&str>| Some((reason.to_string(), remedy.map(str::to_string)));
        let plain = Bridge::default();
        assert_eq!(why(&plain, false, false, true, false), None);
        assert_eq!(why(&plain, true, true, false, true), reason("blocked", Some("unblock")));
        assert_eq!(why(&plain, false, true, false, true), reason("not_member", Some("join")));
        assert_eq!(why(&plain, false, false, false, true), reason("admins_only", None));
        assert_eq!(why(&plain, false, false, true, true), reason("bridge", None));
        let for_ever = Bridge { features: features(json!({"no_unblock": true})), ..Default::default() };
        assert_eq!(why(&for_ever, true, false, true, false), reason("blocked", None));

        let request = |said: Value| Bridge { request: true, features: features(said), ..Default::default() };
        assert_eq!(why(&request(json!({})), false, true, false, true), reason("request", Some("accept")));
        let button = json!({"message_request": {"accept_with_button": 1}});
        assert_eq!(why(&request(button), false, false, true, false), reason("request", Some("accept")));
        // An answer accepts it, so the chat is open to write one.
        let answer = json!({"message_request": {"accept_with_message": 1}});
        assert_eq!(why(&request(answer), false, false, true, false), None);
    }
}
