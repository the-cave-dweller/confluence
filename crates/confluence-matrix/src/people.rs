//! The people of the chats: what a bridge writes about those it stands in for,
//! how many there are in a room, who is online and who is writing.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use confluence_core::model::{Activity, ChatKind, Header, Presence, Timestamp};
use confluence_core::network;
use matrix_sdk::ruma::api::client::presence::get_presence;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{OwnedUserId, UserId};
use matrix_sdk::{Room, RoomMemberships, RoomState};
use serde_json::Value;

use crate::backend::{Session, lock};
use crate::errors;
use crate::mapping::{is_bridge_bot, is_stand_in, localpart};
use crate::rooms::tidy;
use crate::sync::now;

/// What a bridge writes beside the name of somebody.
pub const IDENTIFIERS: &str = "com.beeper.bridge.identifiers";
const REMOTE_ID: &str = "com.beeper.bridge.remote_id";
pub const SERVICE: &str = "com.beeper.bridge.service";
const NETWORK: &str = "com.beeper.bridge.network";
const BRIDGE_BOT: &str = "com.beeper.bridge.is_bridge_bot";
const NETWORK_BOT: &str = "com.beeper.bridge.is_network_bot";

/// How long the profile of somebody is believed.
const ASKED_AGAIN: Timestamp = 7 * 24 * 60 * 60 * 1000;
/// How long the server has for a profile.
const PROFILE: Duration = Duration::from_secs(10);
/// Time between two questions about who is online, while the chat is looked
/// at. The tests do not wait that long.
const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 60_000 });
/// Bridges whose user ids are made of a number.
const NUMBERED: &[&str] = &["whatsapp_", "signal_"];

/// Somebody in a chat.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub network: Option<String>,
    /// Their id in that network.
    pub remote_id: Option<String>,
    /// With the country, as `+5215500000000`.
    pub phone: Option<String>,
    /// As `@name`.
    pub username: Option<String>,
    pub email: Option<String>,
    /// Carries the messages of a bridge and is nobody.
    pub bridge_bot: bool,
    /// A program that talks in the other network.
    pub network_bot: bool,
}

/// Whether a member event or a profile has something of a bridge.
fn is_told(content: &Value) -> bool {
    [IDENTIFIERS, REMOTE_ID, SERVICE, NETWORK, BRIDGE_BOT, NETWORK_BOT].iter().any(|key| content.get(key).is_some())
}

/// The digits of a number that somebody can be called at, or nothing.
fn digits(number: &str, least: usize) -> Option<&str> {
    (number.bytes().all(|b| b.is_ascii_digit()) && (least..=15).contains(&number.len())).then_some(number)
}

impl Person {
    /// Reads a member event, or a profile, of somebody a bridge may stand in
    /// for.
    pub fn read(user: &str, content: &Value) -> Self {
        let text = |key: &str| content.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty());
        let flag = |key: &str| content.get(key).and_then(Value::as_bool).unwrap_or_default();
        let identifiers = content.get(IDENTIFIERS).and_then(Value::as_array).into_iter().flatten();
        let identifiers: Vec<(&str, &str)> =
            identifiers.filter_map(|id| id.as_str()?.split_once(':')).filter(|(_, id)| !id.trim().is_empty()).collect();
        let network = text(NETWORK).or_else(|| text(SERVICE)).map(network::normalize);
        let phone = identifiers.iter().filter(|(kind, _)| *kind == "tel").find_map(|(_, number)| {
            let number: String = number.chars().filter(|c| !matches!(c, '+' | ' ' | '-' | '(' | ')' | '.')).collect();
            digits(&number, 1).map(|digits| format!("+{digits}"))
        });
        let same = |kind: &str| {
            let kind = network::normalize(kind);
            network.as_ref().map_or_else(|| network::known(&kind).is_some(), |network| *network == kind)
        };
        let username = identifiers.iter().find(|(kind, _)| !matches!(*kind, "tel" | "mailto") && same(kind));
        let guessed = || {
            let number = NUMBERED.iter().find_map(|bridge| localpart(user).strip_prefix(bridge))?;
            digits(number, 8).map(|digits| format!("+{digits}"))
        };
        Self {
            id: user.to_string(),
            name: text("displayname").map(tidy).filter(|name| !name.is_empty()).unwrap_or_else(|| shown_id(user)),
            network,
            remote_id: text(REMOTE_ID).map(str::to_string),
            // With something said about them, nothing is made out of the id.
            phone: if identifiers.is_empty() { guessed() } else { phone },
            username: username.map(|(_, name)| format!("@{}", name.trim().trim_start_matches('@'))),
            email: identifiers.iter().find(|(kind, _)| *kind == "mailto").map(|(_, address)| address.to_string()),
            bridge_bot: flag(BRIDGE_BOT),
            network_bot: flag(NETWORK_BOT),
        }
    }

    /// How the user would tell them from somebody else with the same name.
    pub fn detail(&self) -> Option<String> {
        self.phone.clone().or_else(|| self.username.clone()).or_else(|| self.email.clone())
    }
}

/// What stands in for the name of somebody who has none.
fn shown_id(user: &str) -> String {
    localpart(user).to_string()
}

/// How many of the members of a room are people. `stored` are the members that
/// are known here, which may be fewer, and `bots` the ones that others have
/// said to be no people.
fn people(members: u64, stored: &[OwnedUserId], bots: &HashSet<String>, beeper: bool) -> u32 {
    let is_bot = |user: &OwnedUserId| bots.contains(user.as_str()) || beeper && is_bridge_bot(user.as_str());
    let bots = stored.iter().filter(|user| is_bot(user)).count() as u64;
    u32::try_from(members.saturating_sub(bots)).unwrap_or(u32::MAX)
}

/// What an answer about somebody says, and whether it says anything: a server
/// that does not keep who is online calls everybody offline.
fn presence(answer: &get_presence::v3::Response, now: Timestamp) -> (Presence, bool) {
    let ago = answer.last_active_ago.map(|ago| Timestamp::try_from(ago.as_millis()).unwrap_or(Timestamp::MAX));
    let active = answer.currently_active.unwrap_or_default() || answer.presence == PresenceState::Online;
    let told = ago.is_some() || answer.presence != PresenceState::Offline;
    let last_seen = ago.map(|ago| now.saturating_sub(ago)).filter(|ts| *ts > 0);
    (Presence { online: Some(active), last_seen, about: None }, told)
}

impl Session {
    /// Whether what a room says of a person comes from a bridge. In a room
    /// without one anybody can write anything about themselves.
    fn stands_in(&self, user: &UserId, bridged: bool) -> bool {
        if self.beeper { is_stand_in(user.as_str()) } else { bridged }
    }

    /// What is known here of somebody in a room, and whether the server could
    /// say more.
    async fn known_person(&self, room: &Room, user: &UserId) -> (Person, bool) {
        let id = user.as_str();
        let bridge = self.bridge(room).await;
        let is_bot = bridge.bot.as_deref() == Some(id) || self.beeper && is_bridge_bot(id);
        let content = || async {
            let event = self.state_event(room, StateEventType::RoomMember, id).await;
            event.map(|event| event.content).unwrap_or_default()
        };
        if !self.stands_in(user, bridge.network.is_some()) {
            let content = content().await;
            let name = content["displayname"].as_str().map(tidy).filter(|name| !name.is_empty());
            let name = name.unwrap_or_else(|| shown_id(id));
            return (Person { id: id.into(), name, bridge_bot: is_bot, ..Default::default() }, false);
        }
        let known = lock(&self.people).get(id).cloned();
        if let Some(person) = known {
            return (person, false);
        }
        let content = content().await;
        let read = Person::read(id, &content);
        let finish = |person: Person| Person {
            // It is the name they have in this room that counts.
            name: if content["displayname"].is_string() { read.name.clone() } else { person.name.clone() },
            network: person.network.clone().or_else(|| bridge.network.clone()),
            bridge_bot: person.bridge_bot || is_bot,
            ..person
        };
        if is_told(&content) {
            let person = finish(read.clone());
            lock(&self.people).insert(id.to_string(), person.clone());
            return (person, false);
        }
        match self.links.person(id) {
            Some((person, seen)) => {
                let person = finish(person);
                let old = now() - seen > ASKED_AGAIN;
                if !old {
                    lock(&self.people).insert(id.to_string(), person.clone());
                }
                (person, old && !is_bot)
            }
            None => (finish(read.clone()), !is_bot),
        }
    }

    /// Somebody in a room, from what is stored here.
    pub async fn person_here(&self, room: &Room, user: &UserId) -> Person {
        self.known_person(room, user).await.0
    }

    /// Somebody in a room. Of the ones a bridge stands in for and says nothing
    /// about in the room, the server is asked for the profile: only for the
    /// chat that is looked at.
    pub async fn person(&self, room: &Room, user: &UserId) -> Person {
        let (known, unknown) = self.known_person(room, user).await;
        if !unknown {
            return known;
        }
        let account = self.client.account();
        let asked = tokio::time::timeout(PROFILE, account.fetch_user_profile_of(user)).await;
        let person = match asked {
            Ok(Ok(profile)) => {
                let profile = Value::Object(profile.into_iter().collect());
                let read = Person::read(user.as_str(), &profile);
                let network = read.network.or(known.network);
                Person { name: known.name, network, bridge_bot: known.bridge_bot, ..read }
            }
            // There is none, and asking again changes nothing.
            Ok(Err(e)) if errors::absent(&e) => known,
            Ok(Err(_)) | Err(_) => {
                log::debug!("[matrix] no answer about somebody in {}", room.room_id());
                return known;
            }
        };
        self.links.save_person(&person, now());
        lock(&self.people).insert(person.id.clone(), person.clone());
        person
    }

    /// Something that a bridge has told of somebody, here or before the last
    /// start.
    pub fn told_of<T>(&self, user: &str, what: impl Fn(&Person) -> Option<T>) -> Option<T> {
        let told = lock(&self.people).get(user).and_then(&what);
        told.or_else(|| what(&self.links.person(user)?.0))
    }

    /// The id that somebody a bridge stands in for has in their own network.
    pub async fn remote_id(&self, user: &UserId) -> Option<String> {
        let told = self.told_of(user.as_str(), |person| person.remote_id.clone());
        if told.is_some() {
            return told;
        }
        // Nobody has looked at them yet, but they are in some chat.
        for room in self.client.joined_rooms() {
            let event = self.state_event(&room, StateEventType::RoomMember, user.as_str()).await;
            let there = event.and_then(|event| Person::read(user.as_str(), &event.content).remote_id);
            if there.is_some() {
                return there;
            }
        }
        None
    }

    /// A member event came: what was read before may be old.
    pub fn forget_person(&self, user: &str) {
        lock(&self.people).remove(user);
    }

    /// Users of a room that are there for a bridge and not for themselves.
    pub async fn bots(&self, room: &Room) -> HashSet<String> {
        let bot = self.bridge(room).await.bot;
        let service = room.service_members().unwrap_or_default();
        service.into_iter().map(|user| user.to_string()).chain(bot).collect()
    }

    /// How many people are in a room, counting the account. Without `invited`,
    /// those who have come in.
    pub async fn people_count(&self, room: &Room, invited: bool) -> u32 {
        let (members, which) = match invited {
            true => (room.active_members_count(), RoomMemberships::ACTIVE),
            false => (room.joined_members_count(), RoomMemberships::JOIN),
        };
        let bots = self.bots(room).await;
        let stored = self.client.state_store().get_user_ids(room.room_id(), which).await;
        let mut stored = stored.unwrap_or_default();
        // The members come when they are asked for. Until then the bot, which
        // has to be there, counts as one that is.
        for bot in bots.iter().filter_map(|bot| UserId::parse(bot).ok()) {
            if !stored.contains(&bot) && matches!(room.get_member_no_sync(&bot).await, Ok(None)) {
                stored.push(bot);
            }
        }
        people(members, &stored, &bots, self.beeper)
    }

    /// The other side of a chat that the server of the account can tell about.
    async fn seen_person(&self, room: &Room) -> Option<OwnedUserId> {
        if self.bridge(room).await.network.is_some() || !self.is_direct(room) {
            return None;
        }
        self.other_person(room).await
    }

    /// Whether the server has shown that it knows who is online.
    pub fn tells_presence(&self) -> bool {
        *lock(&self.presence) == Some(true)
    }

    /// Whether somebody is online. Nothing when the server does not say.
    pub async fn presence_of(self: &Arc<Self>, user: &UserId) -> Option<Presence> {
        if *lock(&self.presence) == Some(false) {
            return None;
        }
        let answer = match self.client.fetch_presence(user).await {
            Ok(answer) => answer,
            Err(e) => {
                if errors::absent(&e) || errors::unrecognized(&e) {
                    log::debug!("[matrix] the server of {} does not tell who is online", self.account);
                    *lock(&self.presence) = Some(false);
                }
                return None;
            }
        };
        let (presence, told) = presence(&answer, now());
        if told && lock(&self.presence).replace(true) != Some(true) {
            // From now on the chats with somebody say so.
            let session = self.clone();
            self.spawn(async move {
                for room in session.client.joined_rooms() {
                    session.refresh_chat(&room, 0, None).await;
                }
            });
        }
        self.tells_presence().then_some(presence)
    }

    /// Notes which chat is looked at, and tells what stands under its name for
    /// as long as it is.
    pub fn watch(self: &Arc<Self>, chat: Option<&str>) {
        let chat = chat.map(str::to_string);
        let before = std::mem::replace(&mut *lock(&self.watched), chat.clone());
        if before != chat {
            self.attend_again();
        }
    }

    /// The same for the chat that was being looked at when the connection
    /// ended.
    pub fn attend_again(self: &Arc<Self>) {
        let chat = lock(&self.watched).clone();
        let attending = chat.map(|chat| self.spawn(self.clone().attend(chat)));
        if let Some(before) = std::mem::replace(&mut *lock(&self.attending), attending) {
            before.abort();
        }
    }

    async fn attend(self: Arc<Self>, chat: String) {
        let Ok(room) = self.room(&chat) else { return };
        if room.state() != RoomState::Joined {
            return;
        }
        let known = self.show_header(&room).await;
        self.show_pins(&room);
        self.fetch_pins(&room);
        self.fetch_text_emoji(&chat);
        let load = async {
            // The server gives the members of a room when they are asked for.
            self.load_members(&room).await;
            if known.is_some() && known != Some(self.people_count(&room, false).await) {
                self.show_header(&room).await;
            }
        };
        let ask = async {
            let Some(person) = self.seen_person(&room).await else { return };
            while *lock(&self.presence) != Some(false) {
                if let Some(presence) = self.presence_of(&person).await {
                    self.host.header(Header { presence: Some(presence), ..self.header(&chat) });
                }
                tokio::time::sleep(LOOK_AGAIN).await;
            }
        };
        tokio::join!(load, ask);
    }

    fn header(&self, chat: &str) -> Header {
        Header { account: self.account.clone(), chat: chat.to_string(), ..Default::default() }
    }

    /// Tells what stands under the name of a chat: how many people are in a
    /// group, and of anything else only that there is nothing more to say.
    /// Returns the number.
    pub async fn show_header(&self, room: &Room) -> Option<u32> {
        let chat = room.room_id().as_str();
        let stored = self.host.get_chat(&self.account, chat)?;
        let members = match stored.kind {
            ChatKind::Direct => None,
            _ => Some(self.people_count(room, false).await),
        };
        self.host.header(Header { members, ..self.header(chat) });
        members
    }

    /// Tells who is writing in a chat. A bridge has its bot write now and then,
    /// which is not somebody.
    pub async fn show_writing(&self, room: &Room, users: &[&str]) {
        let bots = self.bots(room).await;
        let shown = users.iter().filter(|user| **user != self.me);
        let shown: Vec<&str> =
            shown.filter(|user| !bots.contains(**user) && !(self.beeper && is_bridge_bot(user))).copied().collect();
        let names = self.names(room, shown.iter().copied()).await;
        let writing = |user: &&str| Activity {
            user: user.to_string(),
            name: names.get(*user).map(|name| tidy(name)).unwrap_or_else(|| shown_id(user)),
            kind: "typing".into(),
        };
        let writing: Vec<Activity> = shown.iter().map(writing).collect();
        let chat = room.room_id().as_str();
        // Older parts of the program only know the names.
        self.host.typing(&self.account, chat, writing.iter().map(|person| person.name.clone()).collect());
        self.host.activity(&self.account, chat, writing);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ANA: &str = "@whatsapp_5215500000000:beeper.local";

    #[test]
    fn identifiers_give_phone_and_username() {
        let content = json!({"displayname": " Ana\n", IDENTIFIERS: ["mailto:ana@example.org", "tel:+52 1 55-0000-0000",
            "tel:+1", "telegram:@ana"], REMOTE_ID: "77", NETWORK: "telegram"});
        let ana = Person::read("@telegram_77:beeper.local", &content);
        assert_eq!((ana.name.as_str(), ana.remote_id.as_deref()), ("Ana", Some("77")));
        assert_eq!((ana.phone.as_deref(), ana.username.as_deref()), (Some("+5215500000000"), Some("@ana")));
        assert_eq!((ana.email.as_deref(), ana.network.as_deref()), (Some("ana@example.org"), Some("telegram")));
        assert_eq!(ana.detail().as_deref(), Some("+5215500000000"));
        // Written in the other way, by a build of the bridge with another name.
        let content = json!({IDENTIFIERS: ["instagram:ana", "facebook:not.her"], SERVICE: "instagramgo"});
        let ana = Person::read("@instagram_1:beeper.local", &content);
        assert_eq!((ana.username.as_deref(), ana.phone, ana.name.as_str()), (Some("@ana"), None, "instagram_1"));
    }

    #[test]
    fn a_ghost_without_identifiers_uses_its_digits() {
        let phone = |user: &str, content: Value| Person::read(user, &content).phone;
        assert_eq!(phone(ANA, json!({})).as_deref(), Some("+5215500000000"));
        assert_eq!(phone("@signal_5215500000000:beeper.local", json!({})).as_deref(), Some("+5215500000000"));
        // What the bridge says goes before what the id looks like.
        assert_eq!(phone(ANA, json!({IDENTIFIERS: ["whatsapp:@ana"]})), None);
        assert_eq!(phone(ANA, json!({IDENTIFIERS: ["tel:+34600000000"]})).as_deref(), Some("+34600000000"));
    }

    #[test]
    fn letters_are_not_a_number() {
        let users = [
            "@whatsapp_lid-5215500000000:beeper.local",
            "@signal_0a1b2c3d-0000:beeper.local",
            "@whatsapp_1234567:beeper.local",
            "@whatsapp_1234567890123456:beeper.local",
            "@telegram_5215500000000:beeper.local",
            "@5215500000000:test",
        ];
        for user in users {
            assert_eq!(Person::read(user, &json!({})).phone, None, "{user}");
        }
        assert_eq!(Person::read(ANA, &json!({IDENTIFIERS: ["tel:", "tel:call me", 7]})).phone, None);
    }

    #[test]
    fn bots_are_not_counted() {
        let users = |ids: &[&str]| ids.iter().map(|id| UserId::parse(id).unwrap()).collect::<Vec<_>>();
        let bots: HashSet<String> = ["@helper:x".to_string()].into();
        let stored = users(&["@me:x", ANA, "@whatsappbot:beeper.local", "@helper:x"]);
        assert_eq!(people(6, &stored, &bots, true), 4);
        // On another server that name says nothing by itself.
        assert_eq!(people(6, &stored, &bots, false), 5);
        assert_eq!(people(1, &stored, &bots, true), 0);
    }

    #[test]
    fn somebody_offline_was_seen_some_time_ago() {
        let answer = |content: Value| {
            let mut answer = get_presence::v3::Response::new(content["presence"].as_str().unwrap().into());
            answer.last_active_ago = content["last_active_ago"].as_u64().map(Duration::from_millis);
            answer.currently_active = content["currently_active"].as_bool();
            answer
        };
        let read = |content: Value| {
            let (presence, told) = presence(&answer(content), 10_000);
            (presence.online, presence.last_seen, told)
        };
        assert_eq!(read(json!({"presence": "offline"})), (Some(false), None, false));
        assert_eq!(read(json!({"presence": "offline", "last_active_ago": 4000})), (Some(false), Some(6000), true));
        assert_eq!(read(json!({"presence": "online"})), (Some(true), None, true));
        assert_eq!(read(json!({"presence": "unavailable", "currently_active": true})), (Some(true), None, true));
        // Longer ago than there was time.
        assert_eq!(read(json!({"presence": "offline", "last_active_ago": u64::MAX})), (Some(false), None, true));
    }
}
