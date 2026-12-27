//! Who the account can write to, and new chats and groups with them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use confluence_core::backend::Refused;
use confluence_core::model::{ChatSettings, Contact, Content, Membership, Message, ServiceLine};
use confluence_core::network;
use matrix_sdk::ruma::api::client::room::create_room::v3::{Request, RoomPreset};
use matrix_sdk::ruma::events::AnyInitialStateEvent;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedUserId, RoomId, UserId};
use matrix_sdk::{RoomState, ruma::api::error::ErrorKind};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::admin::{has_others, picture_file};
use crate::backend::Session;
use crate::info::{folded, matches};
use crate::mapping::{is_bridge_bot, is_stand_in, network_of_user};
use crate::people::Person;
use crate::provision::{NET, NewGroup};
use crate::sync::now;
use crate::{errors, say};

/// Contacts in one answer.
const MOST: usize = 500;
/// People asked of the directory of the server, and how long it has.
const FROM_DIRECTORY: u64 = 20;
const DIRECTORY: Duration = Duration::from_secs(10);
/// How long the sync has to bring a new chat.
const ARRIVAL: Duration = Duration::from_secs(20);
/// Before a chat, the id of the line that says who could not be added to it.
const MISSING: &str = "missing:";

/// A group somebody asks for.
pub struct Wanted<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub about: Option<&'a str>,
    pub picture: Option<&'a Path>,
    pub members: &'a [String],
    pub settings: &'a ChatSettings,
    /// The community it is made in.
    pub parent: Option<&'a str>,
}

/// What tells somebody from others with the same name, with the network they
/// are in when it is not Matrix.
pub fn detail(person: &Person, network: Option<&str>) -> String {
    match (network.map(network::display_name), person.detail()) {
        (Some(network), Some(detail)) => format!("{network} · {detail}"),
        (Some(network), None) => network,
        (None, _) => person.id.clone(),
    }
}

/// Whether a contact is one that is searched for.
pub fn is_wanted(person: &Person, detail: &str, wanted: &str) -> bool {
    matches(person, &person.name, wanted) || folded(detail).contains(wanted)
}

/// The people that were found, each once.
#[derive(Default)]
struct Book(HashMap<String, Contact>);

impl Book {
    /// Adds somebody, or what was not known yet of somebody who is there.
    fn add(&mut self, contact: Contact) {
        // The same chat under another id: a bridge that did not name the user.
        let chat = contact.chat.as_ref();
        if chat.is_some() && self.0.values().any(|other| other.chat.as_ref() == chat && other.id != contact.id) {
            return;
        }
        match self.0.get_mut(&contact.id) {
            Some(known) => {
                known.chat = known.chat.take().or(contact.chat);
                known.avatar = known.avatar.take().or(contact.avatar);
            }
            None => {
                self.0.insert(contact.id.clone(), contact);
            }
        }
    }

    fn sorted(self) -> Vec<Contact> {
        let mut contacts: Vec<Contact> = self.0.into_values().collect();
        contacts.sort_by_cached_key(|contact| (folded(&contact.name), contact.id.clone()));
        contacts.truncate(MOST);
        contacts
    }
}

fn state(kind: &str, content: Value) -> Result<Raw<AnyInitialStateEvent>> {
    Ok(Raw::new(&json!({"type": kind, "state_key": "", "content": content}))?.cast_unchecked())
}

impl Session {
    /// The people the account can write to, for a query or all that are known.
    pub async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        let query = query.unwrap_or_default().trim();
        let wanted = folded(query);
        let mut book = Book::default();
        for contact in self.known_people(&wanted).await {
            book.add(contact);
        }
        let (bridged, directory) = tokio::join!(self.network_people(query, &wanted), self.directory(query));
        for found in bridged {
            let picture = found.picture.map(|url| self.avatar_path(&url)).filter(|path| path.exists());
            book.add(Contact {
                account: self.account.clone(),
                name: found.person.name.clone(),
                detail: Some(detail(&found.person, Some(&found.login.network))),
                avatar: picture.and_then(|path| path.to_str().map(str::to_string)),
                chat: found.chat.filter(|chat| self.host.get_chat(&self.account, chat).is_some()),
                id: found.person.id,
                ..Default::default()
            });
        }
        for contact in directory {
            book.add(contact);
        }
        // An address needs nobody to vouch for it, whoever else was found.
        if let Ok(user) = UserId::parse(query)
            && !book.0.contains_key(user.as_str())
            && user != self.me
        {
            let person = Person::read(user.as_str(), &Value::Null);
            book.add(self.contact(person, None));
        }
        book.0.retain(|id, _| self.contact_allowed(id));
        Ok(book.sorted())
    }

    fn contact(&self, person: Person, chat: Option<String>) -> Contact {
        let network = network_of_user(&person.id).filter(|_| self.beeper);
        Contact {
            account: self.account.clone(),
            detail: Some(detail(&person, person.network.as_deref().or(network.as_deref()))),
            name: person.name,
            id: person.id,
            chat,
            ..Default::default()
        }
    }

    /// The other side of each direct chat.
    async fn known_people(&self, wanted: &str) -> Vec<Contact> {
        let mut found = Vec::new();
        for (user, chat) in self.direct_chats().await {
            let (Ok(room), Ok(id)) = (self.room(&chat), UserId::parse(&user)) else { continue };
            let person = self.person_here(&room, &id).await;
            if person.bridge_bot || self.beeper && is_bridge_bot(&user) || id == self.me {
                continue;
            }
            let network = self.bridge(&room).await.network;
            if network.as_ref().is_some_and(|name| !self.host.uses_bridge(name)) {
                continue;
            }
            let shown = detail(&person, network.as_deref());
            if is_wanted(&person, &shown, wanted) {
                let avatar = self.host.get_chat(&self.account, &chat).and_then(|chat| chat.avatar);
                found.push(Contact { detail: Some(shown), avatar, ..self.contact(person, Some(chat)) });
            }
        }
        found
    }

    /// The people that the server of the account finds.
    async fn directory(&self, query: &str) -> Vec<Contact> {
        if query.is_empty() {
            return Vec::new();
        }
        let answer = match tokio::time::timeout(DIRECTORY, self.client.search_users(query, FROM_DIRECTORY)).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) => {
                log::debug!("[matrix] the directory found nobody: {}", errors::refused(e.into()));
                return Vec::new();
            }
            Err(_) => return Vec::new(),
        };
        let others = answer.results.into_iter().filter(|user| {
            user.user_id != self.me && !(self.beeper && is_bridge_bot(user.user_id.as_str()))
        });
        let contact = |user: matrix_sdk::ruma::api::client::user_directory::search_users::v3::User| {
            let person = Person::read(user.user_id.as_str(), &json!({"displayname": user.display_name}));
            self.contact(person, None)
        };
        others.map(contact).collect()
    }

    /// The direct chat with somebody, a new one when there is none.
    pub async fn start_chat(&self, contact: &str) -> Result<String> {
        let contact = contact.trim();
        if !self.contact_allowed(contact) {
            return Err(Refused(say::NOT_HERE.into()).into());
        }
        let person = UserId::parse(contact).ok();
        if let Some(person) = &person
            && let Some(room) = self.direct_room(person).await
        {
            return Ok(self.chat_of(&room));
        }
        let person = match person {
            Some(person) if !self.in_network(contact) => person,
            _ => {
                let room = self.bridged_chat(contact).await?;
                return self.enter(&room).await;
            }
        };
        let room = self.client.create_dm(&person).await;
        let room = room.map_err(errors::refused).context(say::NOT_CHANGED)?;
        Ok(self.arrival(room.room_id()).await)
    }

    fn contact_allowed(&self, contact: &str) -> bool {
        if let Some((bridge, _)) = contact.strip_prefix(NET).and_then(|rest| rest.split_once(':')) {
            return self.host.uses_bridge(bridge);
        }
        !self.beeper || network_of_user(contact).is_none_or(|name| self.host.uses_bridge(&name))
    }

    /// Whether only a bridge reaches a contact.
    fn in_network(&self, contact: &str) -> bool {
        contact.starts_with(NET) || self.beeper && is_stand_in(contact)
    }

    /// Enters a room that a bridge made, unless its server did it already.
    /// Returns the id of its chat.
    async fn enter(&self, room: &RoomId) -> Result<String> {
        let inside = self.client.get_room(room).is_some_and(|room| room.state() == RoomState::Joined);
        if !inside {
            self.client.join_room_by_id(room).await.map_err(errors::refused).context(say::NOT_CHANGED)?;
        }
        Ok(self.arrival(room).await)
    }

    /// Waits for the sync to bring a chat. It exists on the server either way.
    async fn arrival(&self, room: &RoomId) -> String {
        let until = Instant::now() + ARRIVAL;
        let there = || {
            let chat = self.host.get_chat(&self.account, room.as_str());
            chat.is_some_and(|chat| chat.membership == Membership::Member)
        };
        while !there() {
            if Instant::now() > until {
                log::warn!("[matrix] {room} is new and has not come in a sync");
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        room.to_string()
    }

    /// Makes a group. Returns the id of its chat.
    pub async fn new_chat(self: &Arc<Self>, wanted: &Wanted<'_>) -> Result<String> {
        let refused = |why: &str| Err(Refused(why.into()).into());
        if wanted.kind != "group" || wanted.parent.is_some() || has_others(wanted.settings)
            || wanted.members.iter().any(|member| !self.contact_allowed(member)) {
            return refused(say::NOT_HERE);
        }
        let picture = match wanted.picture {
            Some(path) => Some(picture_file(path).await?),
            None => None,
        };
        let bridged = wanted.members.iter().filter(|member| self.in_network(member)).count();
        let chat = match bridged {
            0 => self.plain_group(wanted).await?,
            all if all == wanted.members.len() => self.network_group(wanted).await?,
            _ => return refused(say::MIXED_NETWORKS),
        };
        // The group is there. What does not work now can be changed later.
        if let Some((mime, data)) = picture
            && let Ok(room) = self.room(&chat)
            && let Err(e) = room.upload_avatar(&mime, data, None).await
        {
            log::warn!("[matrix] the new group {chat} has no picture: {e}");
        }
        Ok(chat)
    }

    async fn plain_group(&self, wanted: &Wanted<'_>) -> Result<String> {
        let settings = wanted.settings;
        if settings.disappearing.is_some_and(|seconds| seconds > 0) {
            return Err(Refused(say::NOT_HERE.into()).into());
        }
        let members = wanted.members.iter().map(UserId::parse);
        let members: Result<Vec<OwnedUserId>, _> = members.collect();
        let mut request = Request::new();
        request.invite = members.map_err(|_| Refused(say::CANNOT_ADD.into()))?;
        request.name = Some(wanted.name.trim().to_string()).filter(|name| !name.is_empty());
        request.topic = wanted.about.map(str::trim).filter(|about| !about.is_empty()).map(str::to_string);
        match settings.public_name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => {
                let alias = self.alias(name)?;
                // The server makes only the ones that are its own.
                if alias.server_name() != self.me.server_name() {
                    return Err(Refused(say::REFUSED.into()).into());
                }
                request.room_alias_name = Some(alias.alias().to_string());
                request.preset = Some(RoomPreset::PublicChat);
            }
            None => {
                request.preset = Some(RoomPreset::PrivateChat);
                request.initial_state.push(state("m.room.encryption", json!({"algorithm": "m.megolm.v1.aes-sha2"}))?);
            }
        }
        if settings.approval == Some(true) {
            request.initial_state.push(state("m.room.join_rules", json!({"join_rule": "knock"}))?);
        }
        if let Some(shown) = settings.history_for_new {
            let seen = if shown { "shared" } else { "invited" };
            request.initial_state.push(state("m.room.history_visibility", json!({"history_visibility": seen}))?);
        }
        let room = self.client.create_room(request).await.map_err(|error| {
            let taken = matches!(error.client_api_error_kind(), Some(ErrorKind::RoomInUse));
            if taken { Refused(say::NAME_TAKEN.into()).into() } else { errors::refused(error) }
        })?;
        let chat = self.arrival(room.room_id()).await;
        if let Err(e) = self.set_levels(&room, settings).await {
            log::warn!("[matrix] who may do what in the new group {chat} is not as it was asked: {e:#}");
        }
        Ok(chat)
    }

    async fn network_group(&self, wanted: &Wanted<'_>) -> Result<String> {
        let settings = wanted.settings;
        // The rest is decided in the other network.
        if *settings != (ChatSettings { disappearing: settings.disappearing, ..Default::default() }) {
            return Err(Refused(say::NOT_HERE.into()).into());
        }
        let group = NewGroup {
            name: wanted.name.trim(),
            about: wanted.about.map(str::trim).filter(|about| !about.is_empty()),
            timer: settings.disappearing,
            members: wanted.members,
        };
        let (room, missing) = self.bridged_group(&group).await?;
        let chat = self.enter(&room).await?;
        if !missing.is_empty() {
            self.say_missing(&chat, missing);
        }
        Ok(chat)
    }

    /// Writes in a new chat who could not be added to it.
    fn say_missing(&self, chat: &str, names: Vec<String>) {
        let line = ServiceLine {
            kind: "other".into(),
            targets: names,
            text: say::SOME_NOT_ADDED.into(),
            ..Default::default()
        };
        let message = Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: format!("{MISSING}{chat}"),
            sender: self.me.to_string(),
            ts: now(),
            outgoing: true,
            content: Content::Service(line),
            ..Default::default()
        };
        self.host.upsert_message(message, false);
    }

    /// The id of Matrix that a contact has, or gets from a bridge.
    pub async fn invitable(&self, contact: &str) -> Option<OwnedUserId> {
        if contact.starts_with(NET) { self.stand_in(contact).await } else { UserId::parse(contact).ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn somebody(id: &str, name: &str, chat: Option<&str>) -> Contact {
        Contact { id: id.into(), name: name.into(), chat: chat.map(str::to_string), ..Default::default() }
    }

    #[test]
    fn each_person_is_there_once() {
        let mut book = Book::default();
        book.add(somebody("@whatsapp_1:beeper.local", "zoe", Some("!zoe:x")));
        // The network tells of her with another id, and of him twice.
        book.add(somebody("net:whatsapp:7:1", "Zoe", Some("!zoe:x")));
        book.add(somebody("@whatsapp_2:beeper.local", "Émile", None));
        book.add(Contact { avatar: Some("/a".into()), ..somebody("@whatsapp_2:beeper.local", "E", Some("!e:x")) });
        book.add(somebody("@signal_2:beeper.local", "Bob", None));
        let all = book.sorted();
        let names: Vec<_> = all.iter().map(|one| (one.name.as_str(), one.chat.as_deref())).collect();
        assert_eq!(names, [("Bob", None), ("Émile", Some("!e:x")), ("zoe", Some("!zoe:x"))]);
        assert_eq!(all[1].avatar.as_deref(), Some("/a"));
    }

    #[test]
    fn the_network_is_in_the_detail() {
        let ana = Person { id: "@ana:x".into(), phone: Some("+34600".into()), ..Default::default() };
        assert_eq!(detail(&ana, Some("whatsapp")), "WhatsApp · +34600");
        assert_eq!(detail(&Person { phone: None, ..ana.clone() }, Some("signal")), "Signal");
        assert_eq!(detail(&ana, None), "@ana:x");
        assert!(is_wanted(&ana, "WhatsApp · +34600", "whats") && !is_wanted(&ana, "Signal", "whats"));
    }
}
