//! What the bridges of a Beeper account do when they are asked: who can be
//! written to in a network, and chats and groups with them.
//!
//! The addresses hold the number of the account in that network and the answers
//! hold people: of either, only a status or a reason goes to the log.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::network;
use futures_util::future::join_all;
use matrix_sdk::Room;
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::{OwnedMxcUri, OwnedRoomId, OwnedUserId, RoomId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::backend::{Session, lock};
use crate::contacts::{detail, is_wanted};
use crate::mapping::{localpart, network_of_user};
use crate::people::{IDENTIFIERS, Person, SERVICE};
use crate::raw::{Failed, Method};
use crate::{mapping, raw, say};

/// Before the bridge, the account and the id of somebody who has no id of
/// Matrix yet.
pub const NET: &str = "net:";
/// How long a list of contacts is good for.
const LIST_KEPT: Duration = Duration::from_secs(10 * 60);
/// How long a bridge has for telling of somebody.
const LOOK_UP: Duration = Duration::from_secs(10);
/// The kind of group that a bridge makes, when it knows more than one.
const GROUP: &str = "group";

/// An account of another network that is connected through a bridge.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Login {
    pub bridge: String,
    /// Its id in that network.
    pub id: String,
    pub network: String,
}

/// What a bridge can be asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Abilities {
    contacts: bool,
    search: bool,
    number: bool,
    username: bool,
    /// It brings the sticker packs of its network.
    packs: bool,
    /// What it knows of the groups it makes, by their kind.
    groups: Map<String, Value>,
}

/// Somebody a bridge told of, and how to name them to it.
#[derive(Debug, Clone)]
pub struct Found {
    pub login: Login,
    pub identifier: String,
    pub person: Person,
    /// The room of the chat with them.
    pub chat: Option<String>,
    pub picture: Option<OwnedMxcUri>,
}

/// What is known of the bridges of an account.
#[derive(Default)]
pub struct Bridges {
    /// The connected accounts, once the server has told of them.
    pub logins: Option<Vec<Login>>,
    /// The networks with an account that is not connected now.
    away: HashSet<String>,
    abilities: HashMap<Login, Abilities>,
    contacts: HashMap<Login, (Instant, Vec<Found>)>,
    /// How to name to their bridges the people that these told of, by the id
    /// of the contact.
    names: HashMap<String, Vec<(Login, String)>>,
}

impl Bridges {
    /// A new connection may find other programs there.
    pub fn forget(&mut self) {
        *self = Self { names: std::mem::take(&mut self.names), ..Self::default() };
    }

    /// Takes what the server tells of them.
    pub fn read(&mut self, answer: &Value) {
        let (logins, away) = logins(answer);
        (self.logins, self.away) = (Some(logins), away);
    }

    fn remember(&mut self, found: &[Found]) {
        for one in found {
            let names = self.names.entry(one.person.id.clone()).or_default();
            if !names.iter().any(|(login, _)| *login == one.login) {
                names.push((one.login.clone(), one.identifier.clone()));
            }
        }
    }
}

/// A group that a bridge is asked for.
pub struct NewGroup<'a> {
    pub name: &'a str,
    pub about: Option<&'a str>,
    /// The time after which its messages disappear, in seconds.
    pub timer: Option<u32>,
    pub members: &'a [String],
}

impl Abilities {
    fn read(answer: &Value) -> Self {
        let looks_up = |what: &str| answer["resolve_identifier"][what].as_bool().unwrap_or_default();
        Self {
            contacts: looks_up("contact_list"),
            search: looks_up("search"),
            number: looks_up("lookup_phone"),
            username: looks_up("lookup_username"),
            packs: answer["image_pack_import"].as_bool().unwrap_or_default(),
            groups: answer["group_creation"].as_object().cloned().unwrap_or_default(),
        }
    }

    /// The kind of group that is made.
    fn group(&self) -> Option<&str> {
        let first = || self.groups.keys().next().map(String::as_str);
        self.groups.get_key_value(GROUP).map(|(kind, _)| kind.as_str()).or_else(first)
    }
}

/// A name as the answers have it: words, or an object with them.
fn words(name: &Value) -> Option<&str> {
    let words = name.as_str().or_else(|| name["text"].as_str()).or_else(|| name["name"].as_str());
    words.map(str::trim).filter(|words| !words.is_empty())
}

/// A sticker pack that an account has in another network.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub url: String,
    pub network: String,
    pub title: Option<String>,
    pub count: u32,
}

/// The packs of an answer of the bridge of a network. How it writes them is not
/// told anywhere: like the packs that it saves, or as a list of addresses.
fn offers(network: &str, answer: &Value) -> Vec<Offer> {
    let lists = ["packs", "image_packs"].into_iter().filter_map(|key| answer[key].as_array());
    let read = |entry: &Value| {
        let origin = [&entry["fi.mau.bridged_pack"], &entry["pack"]["fi.mau.bridged_pack"]];
        let text = |of: &Value, keys: &[&str]| keys.iter().find_map(|key| words(&of[*key])).map(str::to_string);
        let url = entry.as_str().map(str::to_string).or_else(|| text(entry, &["url", "pack_url"]));
        let url = url.or_else(|| origin.into_iter().find_map(|origin| text(origin, &["url"])))?;
        let names = ["title", "display_name", "name"];
        let title = text(entry, &names).or_else(|| text(&entry["pack"], &names));
        let images = entry["images"].as_object().map_or(0, |images| images.len() as u64);
        let count = ["count", "sticker_count"].iter().find_map(|key| entry[*key].as_u64()).unwrap_or(images);
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        Some(Offer { url, network: network.to_string(), title, count })
    };
    lists.flatten().filter_map(read).collect()
}

/// The network that an address of a sticker pack is of.
fn network_of_pack(url: &str) -> Option<&'static str> {
    let host = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    match host {
        "t.me" | "telegram.me" => Some("telegram"),
        "signal.art" => Some("signal"),
        "wa.me" | "whatsapp.com" | "api.whatsapp.com" | "www.whatsapp.com" => Some("whatsapp"),
        _ => None,
    }
}

/// Reads somebody in an answer of the bridge of `login`.
fn read(login: &Login, entry: &Value) -> Option<Found> {
    let text = |key: &str| entry[key].as_str().filter(|text| !text.is_empty());
    let identifier = text("id")?;
    let mxid = text("mxid").filter(|id| <&UserId>::try_from(*id).is_ok());
    let id = mxid.map_or_else(|| format!("{NET}{}:{}:{identifier}", login.bridge, login.id), str::to_string);
    let name = words(&entry["name"]);
    let content = json!({"displayname": name, IDENTIFIERS: entry["identifiers"], SERVICE: login.network});
    let mut person = Person::read(&id, &content);
    if name.is_none() {
        person.name = person.detail().unwrap_or_else(|| identifier.to_string());
    }
    Some(Found {
        login: login.clone(),
        identifier: identifier.to_string(),
        person,
        chat: text("dm_room_mxid").map(str::to_string),
        picture: text("avatar_url").filter(|url| url.starts_with("mxc://")).map(OwnedMxcUri::from),
    })
}

fn read_all(login: &Login, entries: &Value) -> Vec<Found> {
    entries.as_array().into_iter().flatten().filter_map(|entry| read(login, entry)).collect()
}

/// The digits of what looks like the number of a telephone, as a bridge wants
/// them.
fn number(query: &str) -> Option<String> {
    let digits: String = query.chars().filter(|c| !matches!(c, '+' | ' ' | '-' | '(' | ')' | '.')).collect();
    let is_number = digits.bytes().all(|digit| digit.is_ascii_digit()) && (7..=15).contains(&digits.len());
    is_number.then(|| format!("+{digits}"))
}

/// The error for the user of a request that a bridge did not grant.
fn refusal(error: Failed) -> anyhow::Error {
    log::info!("[matrix] a bridge refused a request: {error}");
    if error.answered() { Refused(say::REFUSED.into()).into() } else { error.refused().context(say::NOT_CHANGED) }
}

impl Session {
    /// The accounts of other networks that are connected.
    pub async fn logins(&self) -> Vec<Login> {
        if !self.beeper {
            return Vec::new();
        }
        let unknown = lock(&self.networks).logins.is_none();
        if unknown && let Err(e) = self.read_bridges().await {
            log::debug!("[matrix] the bridges of {} are not known: {e:#}", self.account);
        }
        // Keep the authoritative list intact. A mode change must take
        // effect immediately, including for cached contacts and pack lists.
        let mut logins = lock(&self.networks).logins.clone().unwrap_or_default();
        logins.retain(|login| self.host.uses_bridge(&login.network));
        logins
    }

    async fn ask_login(
        &self,
        login: &Login,
        method: Method,
        path: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        self.ask_login_about(login, method, path, None, body).await
    }

    /// The same with something more after the address.
    async fn ask_login_about(
        &self,
        login: &Login,
        method: Method,
        path: &[&str],
        about: Option<(&str, &str)>,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        if !self.host.uses_bridge(&login.network) {
            return Err(Failed::without_answer());
        }
        let mut whole =
            vec!["_matrix", "client", "unstable", "com.beeper.bridge", &login.bridge, "_matrix", "provision", "v3"];
        whole.extend_from_slice(path);
        let query = [("user_id", self.me.as_str()), ("login_id", login.id.as_str())];
        let query: Vec<_> = query.into_iter().chain(about).collect();
        raw::ask(&self.client, method, &whole, &query, body).await
    }

    /// Asks the bridge of a room for a file that its message does not have, or
    /// that can be opened once. Nothing for a message like any other.
    pub async fn held_file(&self, room: &Room, event: &Value) -> Result<Option<MediaSource>> {
        let content = &event["content"];
        let unresolved = content.get(mapping::UNRESOLVED).filter(|held| held.is_object());
        let (path, body) = match (unresolved, event["event_id"].as_str()) {
            (Some(held), _) => (vec!["resolve_media"], json!({mapping::UNRESOLVED: held})),
            (None, Some(id)) if mapping::is_view_once(content) => (vec!["view_limited_media", id], json!({})),
            _ => return Ok(None),
        };
        let network = self.bridge(room).await.network;
        let logins = self.logins().await.into_iter().filter(|login| Some(&login.network) == network.as_ref());
        for login in logins {
            match self.ask_login(&login, Method::POST, &path, Some(&body)).await {
                // It may only say that the file can be fetched now.
                Ok(answer) => match file_in(&answer).or_else(|| Some(mapping::sources(event)?.file)) {
                    Some(file) => return Ok(Some(file)),
                    None => log::info!("[matrix] a bridge has no file for a message"),
                },
                Err(e) if e.answered() => log::info!("[matrix] a bridge does not give a file: {e}"),
                Err(e) => return Err(e.refused().context(say::NOT_DOWNLOADED)),
            }
        }
        Err(Refused(say::OPEN_ON_PHONE.into()).into())
    }

    /// The accounts whose bridges bring sticker packs, of the network of an
    /// address if it tells it.
    async fn pack_logins(&self, url: &str) -> Vec<Login> {
        let network = network_of_pack(url);
        let mut found = Vec::new();
        for login in self.logins().await {
            if network.is_none_or(|network| login.network == network)
                && self.abilities(&login).await.is_some_and(|abilities| abilities.packs)
            {
                found.push(login);
            }
        }
        found
    }

    /// The sticker packs that the account has in its networks, and whether all
    /// those that are connected answered. One that did not answer or that is not
    /// connected still has the ones that are known of it.
    pub async fn offered_packs(&self, known: Vec<Offer>) -> (Vec<Offer>, bool) {
        let logins = self.logins().await;
        let mut silent = {
            let networks = lock(&self.networks);
            if networks.logins.is_none() {
                return (known, false);
            }
            networks.away.clone()
        };
        let answers = logins.iter().map(async |login| match self.abilities(login).await {
            Some(Abilities { packs: false, .. }) => Ok(Value::Null),
            Some(_) => self.ask_soon(login, Method::GET, &["image_pack", "list"], None).await,
            None => Err(Failed::without_answer()),
        });
        let answers = join_all(answers).await;
        let (mut found, mut complete) = (Vec::new(), true);
        for (login, answer) in logins.iter().zip(answers) {
            match answer {
                Ok(answer) => found.extend(offers(&login.network, &answer)),
                // It brings packs, and does not tell of any.
                Err(e) if e.absent() => {}
                Err(e) => {
                    log::debug!("[matrix] no sticker packs from the bridge {}: {e}", login.bridge);
                    silent.insert(login.network.clone());
                    complete = false;
                }
            }
        }
        found.extend(known.into_iter().filter(|offer| silent.contains(&offer.network) || !self.host.uses_bridge(&offer.network)));
        let mut seen = HashSet::new();
        found.retain(|offer| seen.insert(offer.url.clone()));
        (found, complete)
    }

    /// What is in a pack of another network, and the network. Nothing when no
    /// bridge knows it.
    pub async fn pack_preview(&self, url: &str) -> Result<Option<(String, Value)>> {
        for login in self.pack_logins(url).await {
            let about = Some(("pack_url", url));
            match self.ask_login_about(&login, Method::GET, &["image_pack", "import"], about, None).await {
                Ok(answer) => {
                    let places = [&answer, &answer["content"], &answer["image_pack"]];
                    if let Some(content) = places.into_iter().find(|place| place["images"].is_object()) {
                        return Ok(Some((login.network, content.clone())));
                    }
                }
                Err(e) if e.answered() => log::info!("[matrix] a bridge does not show a sticker pack: {e}"),
                Err(e) => return Err(e.refused().context(say::NOT_DOWNLOADED)),
            }
        }
        Ok(None)
    }

    /// Has a bridge bring a pack of its network into the account.
    pub async fn import_pack(&self, url: &str) -> Result<()> {
        for login in self.pack_logins(url).await {
            let about = Some(("pack_url", url));
            match self.ask_login_about(&login, Method::POST, &["image_pack", "import"], about, None).await {
                Ok(_) => return Ok(()),
                Err(e) if e.answered() => log::info!("[matrix] a bridge does not bring a sticker pack: {e}"),
                Err(e) => return Err(e.refused().context(say::PACK_UNCHANGED)),
            }
        }
        Err(Refused(say::NO_PACK.into()).into())
    }

    /// The same for something that somebody waits for while they write.
    async fn ask_soon(
        &self,
        login: &Login,
        method: Method,
        path: &[&str],
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let asked = tokio::time::timeout(LOOK_UP, self.ask_login(login, method, path, body)).await;
        asked.unwrap_or_else(|_| Err(Failed::without_answer()))
    }

    /// What a bridge can do for an account, asked once on each connection.
    async fn abilities(&self, login: &Login) -> Option<Abilities> {
        let known = lock(&self.networks).abilities.get(login).cloned();
        if known.is_some() {
            return known;
        }
        let abilities = match self.ask_soon(login, Method::GET, &["capabilities"], None).await {
            Ok(answer) => Abilities::read(&answer),
            Err(e) if e.absent() => Abilities::default(),
            Err(e) => {
                log::debug!("[matrix] what the bridge {} can do is not known: {e}", login.bridge);
                return None;
            }
        };
        lock(&self.networks).abilities.insert(login.clone(), abilities.clone());
        Some(abilities)
    }

    /// The contacts of an account of another network.
    async fn contact_list(&self, login: &Login) -> Vec<Found> {
        if let Some((at, list)) = lock(&self.networks).contacts.get(login)
            && at.elapsed() < LIST_KEPT
        {
            return list.clone();
        }
        let list = match self.ask_soon(login, Method::GET, &["contacts"], None).await {
            Ok(answer) => read_all(login, &answer["contacts"]),
            Err(e) => {
                log::debug!("[matrix] no contacts from the bridge {}: {e}", login.bridge);
                return Vec::new();
            }
        };
        lock(&self.networks).contacts.insert(login.clone(), (Instant::now(), list.clone()));
        list
    }

    async fn search(&self, login: &Login, query: &str) -> Vec<Found> {
        match self.ask_soon(login, Method::POST, &["search_users"], Some(&json!({"query": query}))).await {
            Ok(answer) => read_all(login, &answer["results"]),
            Err(e) => {
                log::debug!("[matrix] the bridge {} found nobody: {e}", login.bridge);
                Vec::new()
            }
        }
    }

    /// Asks the network who has a number or a name.
    async fn look_up(&self, login: &Login, identifier: &str) -> Option<Found> {
        match self.ask_soon(login, Method::GET, &["resolve_identifier", identifier], None).await {
            Ok(answer) => read(login, &answer),
            Err(e) => {
                log::debug!("[matrix] the bridge {} knows nobody by that name: {e}", login.bridge);
                None
            }
        }
    }

    /// The people of one account of a network for a query, or all its contacts
    /// without one.
    async fn people_of(&self, login: &Login, query: &str, wanted: &str) -> Vec<Found> {
        let Some(abilities) = self.abilities(login).await else { return Vec::new() };
        let listed = async {
            let list = if abilities.contacts { self.contact_list(login).await } else { Vec::new() };
            let is_one = |one: &Found| is_wanted(&one.person, &detail(&one.person, Some(&login.network)), wanted);
            list.into_iter().filter(is_one).collect::<Vec<_>>()
        };
        let searched = async {
            if abilities.search && !query.is_empty() { self.search(login, query).await } else { Vec::new() }
        };
        let name = query.strip_prefix('@').filter(|name| !name.is_empty() && !name.contains(':'));
        let identifier = number(query).filter(|_| abilities.number);
        let identifier = identifier.or_else(|| name.filter(|_| abilities.username).map(str::to_string));
        let asked = async {
            match identifier {
                Some(identifier) => self.look_up(login, &identifier).await,
                None => None,
            }
        };
        let (mut found, searched, asked) = tokio::join!(listed, searched, asked);
        found.extend(searched);
        found.extend(asked);
        found
    }

    /// The people of all the networks for a query. A network that does not
    /// answer in time is left out.
    pub async fn network_people(&self, query: &str, wanted: &str) -> Vec<Found> {
        let logins = self.logins().await;
        let asked = logins.iter().map(|login| self.people_of(login, query, wanted));
        let found: Vec<Found> = join_all(asked).await.into_iter().flatten().collect();
        lock(&self.networks).remember(&found);
        found
    }

    /// How somebody is named to the bridges that reach them.
    async fn names_for(&self, contact: &str) -> Vec<(Login, String)> {
        let logins = self.logins().await;
        if let Some(rest) = contact.strip_prefix(NET) {
            let name = |login: Login| {
                let name = rest.strip_prefix(&format!("{}:{}:", login.bridge, login.id))?.to_string();
                (!name.is_empty()).then_some((login, name))
            };
            return logins.into_iter().filter_map(name).collect();
        }
        let known = lock(&self.networks).names.get(contact).cloned().unwrap_or_default();
        let known: Vec<_> = known.into_iter().filter(|(login, _)| logins.contains(login)).collect();
        if !known.is_empty() {
            return known;
        }
        // Somebody from a chat. Their id is made of the one they have there,
        // but not all that is in that one can be in an id of Matrix.
        let Some((bridge, tail)) = localpart(contact).split_once('_') else { return Vec::new() };
        let network = network_of_user(contact);
        let name = match <&UserId>::try_from(contact) {
            Ok(user) => self.remote_id(user).await,
            Err(_) => None,
        };
        let name = name.unwrap_or_else(|| tail.to_string());
        let theirs = |login: &Login| login.bridge == bridge || network.as_ref() == Some(&login.network);
        logins.into_iter().filter(theirs).map(|login| (login, name.clone())).collect()
    }

    /// The id that a contact without one of Matrix gets from the bridge.
    pub async fn stand_in(&self, contact: &str) -> Option<OwnedUserId> {
        let (login, name) = self.names_for(contact).await.into_iter().next()?;
        let answer = self.ask_login(&login, Method::GET, &["resolve_identifier", &name], None).await;
        let answer = answer.inspect_err(|e| log::info!("[matrix] a bridge does not know a contact: {e}")).ok()?;
        UserId::parse(answer["mxid"].as_str()?).ok()
    }

    /// Asks a bridge for the chat with somebody. Returns its room.
    pub async fn bridged_chat(&self, contact: &str) -> Result<OwnedRoomId> {
        let name = self.names_for(contact).await.into_iter().next();
        let (login, name) = name.ok_or_else(|| Refused(say::REFUSED.into()))?;
        let answer = self.ask_login(&login, Method::POST, &["create_dm", &name], None).await.map_err(refusal)?;
        room_in(&answer, "dm_room_mxid")
    }

    /// Asks a bridge for a group. Returns its room and the names of those who
    /// could not be added.
    pub async fn bridged_group(&self, group: &NewGroup<'_>) -> Result<(OwnedRoomId, Vec<String>)> {
        let mut names = Vec::with_capacity(group.members.len());
        for member in group.members {
            names.push(self.names_for(member).await);
        }
        let of_all = |login: &Login| names.iter().all(|names| names.iter().any(|(other, _)| other == login));
        let login = names.first().and_then(|names| names.iter().map(|(login, _)| login).find(|login| of_all(login)));
        let Some(login) = login.cloned() else {
            // One whose network is not connected is another matter.
            let lost = names.iter().any(Vec::is_empty);
            return Err(Refused(if lost { say::CANNOT_ADD } else { say::MIXED_NETWORKS }.into()).into());
        };
        let abilities = self.abilities(&login).await.unwrap_or_default();
        let Some(kind) = abilities.group() else { return Err(Refused(say::REFUSED.into()).into()) };
        let participants: Vec<&str> = names
            .iter()
            .filter_map(|names| names.iter().find(|(other, _)| *other == login).map(|(_, name)| name.as_str()))
            .collect();
        let mut body = json!({"type": kind, "participants": participants, "name": {"name": group.name}});
        if let Some(about) = group.about {
            body["topic"] = json!({"topic": about});
        }
        if let Some(seconds) = group.timer.filter(|seconds| *seconds > 0) {
            let known = abilities.groups[kind].pointer("/disappear/settings/types/0").and_then(Value::as_str);
            let timer = u64::from(seconds) * 1000;
            body["disappear"] = json!({"type": known.unwrap_or("after_send"), "timer": timer});
        }
        let answer = self.ask_login(&login, Method::POST, &["create_group", kind], Some(&body)).await.map_err(refusal)?;
        let mut missing = Vec::new();
        for (user, failed) in answer["failed_participants"].as_object().into_iter().flatten() {
            let reason: String = failed["reason"].as_str().unwrap_or("?").chars().take(200).collect();
            log::info!("[matrix] somebody was not added to a new group: {}", reason.escape_debug());
            let place = participants.iter().position(|name| name == user);
            missing.push(match place.map(|place| &group.members[place]) {
                Some(contact) => self.name_of_contact(contact),
                None => user.clone(),
            });
        }
        Ok((room_in(&answer, "mxid")?, missing))
    }

    /// The name of a contact that a bridge told of, or that is in some chat.
    fn name_of_contact(&self, contact: &str) -> String {
        let networks = lock(&self.networks);
        let listed = networks.contacts.values().flat_map(|(_, list)| list);
        let listed = listed.filter(|one| one.person.id == contact).map(|one| one.person.name.clone()).next();
        listed.unwrap_or_else(|| Person::read(contact, &Value::Null).name)
    }
}

fn room_in(answer: &Value, key: &str) -> Result<OwnedRoomId> {
    let room = answer[key].as_str().and_then(|id| RoomId::parse(id).ok());
    room.ok_or_else(|| anyhow!("the bridge names no room")).context(say::NOT_CHANGED)
}

/// The file that an answer names, which looks like the content of a message.
fn file_in(answer: &Value) -> Option<MediaSource> {
    let places = [answer, &answer["content"], &answer["media"]];
    places.into_iter().find_map(|place| {
        if let Ok(file) = EncryptedFile::deserialize(&place["file"]) {
            return Some(MediaSource::Encrypted(Box::new(file)));
        }
        let address = ["url", "mxc"].iter().find_map(|key| place[key].as_str()).map(OwnedMxcUri::from);
        address.filter(|address| address.is_valid()).map(MediaSource::Plain)
    })
}

/// The connected accounts of an answer of `whoami`, and the networks of those
/// that are not connected now.
fn logins(answer: &Value) -> (Vec<Login>, HashSet<String>) {
    let (mut found, mut away) = (Vec::new(), HashSet::new());
    for (bridge, state) in answer.pointer("/user/bridges").and_then(Value::as_object).into_iter().flatten() {
        let event = state.pointer("/bridgeState/stateEvent").and_then(Value::as_str);
        if event == Some("DELETED") {
            continue;
        }
        let kind = state.pointer("/bridgeState/bridgeType").and_then(Value::as_str).filter(|kind| !kind.is_empty());
        let network = network::normalize(kind.unwrap_or(bridge));
        for (id, login) in state["remoteState"].as_object().into_iter().flatten() {
            if event == Some("RUNNING") && matches!(login["state_event"].as_str(), Some("CONNECTED" | "BACKFILLING")) {
                let id = login["remote_id"].as_str().filter(|id| !id.is_empty()).unwrap_or(id);
                found.push(Login { bridge: bridge.clone(), id: id.to_string(), network: network.clone() });
            } else {
                away.insert(network.clone());
            }
        }
    }
    (found, away)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whatsapp() -> Login {
        Login { bridge: "whatsapp".into(), id: "5215500000001".into(), network: "whatsapp".into() }
    }

    #[test]
    fn only_connected_accounts_are_asked() {
        let answer = serde_json::from_str(crate::beeper::tests::WHOAMI).unwrap();
        let discord = Login { bridge: "discordgo".into(), id: "1000".into(), network: "discord".into() };
        let (connected, away) = logins(&answer);
        assert_eq!(connected, [discord, whatsapp()]);
        assert_eq!(away, HashSet::from(["whatsapp", "telegram", "slack"].map(String::from)));
        assert_eq!(logins(&json!({"error": "no"})), (Vec::new(), HashSet::new()));
    }

    #[test]
    fn a_contact_is_read_in_both_forms() {
        let ana = "@whatsapp_34600000000:beeper.local";
        let known = json!({"id": "34600000000", "name": "Ana", "avatar_url": "mxc://x/a", "mxid": ana,
            "identifiers": ["tel:+34600000000"], "dm_room_mxid": "!ana:beeper.local"});
        let found = read(&whatsapp(), &known).unwrap();
        assert_eq!((found.person.id.as_str(), found.chat.as_deref()), (ana, Some("!ana:beeper.local")));
        assert_eq!((found.person.name.as_str(), found.person.detail().as_deref()), ("Ana", Some("+34600000000")));
        assert!(found.picture.is_some());

        let new = json!({"id": "34:7", "name": {"text": " Luis "}, "identifiers": ["whatsapp:luis"]});
        let found = read(&whatsapp(), &new).unwrap();
        assert_eq!(found.person.id, "net:whatsapp:5215500000001:34:7");
        assert_eq!((found.person.name.as_str(), found.person.detail().as_deref()), ("Luis", Some("@luis")));
        assert!(found.chat.is_none() && found.picture.is_none());

        let nameless = read(&whatsapp(), &json!({"id": "7", "identifiers": ["tel:+34700000000"]})).unwrap();
        assert_eq!(nameless.person.name, "+34700000000");
        assert_eq!(read(&whatsapp(), &json!({"id": "7"})).unwrap().person.name, "7");
        assert!(read(&whatsapp(), &json!({"name": "Nobody"})).is_none());
    }

    #[test]
    fn a_number_has_seven_digits_at_least() {
        assert_eq!(number("+34 600-000-000").as_deref(), Some("+34600000000"));
        assert_eq!(number("5551234").as_deref(), Some("+5551234"));
        for other in ["", "555123", "1234567890123456", "555 1234 x", "ana"] {
            assert_eq!(number(other), None, "{other}");
        }
    }

    #[test]
    fn the_kind_of_a_new_group() {
        let of = |kinds: Value| Abilities::read(&json!({"group_creation": kinds})).group().map(str::to_string);
        assert_eq!(of(json!({"channel": {}, "group": {}})).as_deref(), Some("group"));
        assert_eq!(of(json!({"space": {}})).as_deref(), Some("space"));
        assert_eq!(of(json!({})), None);
        let abilities = Abilities::read(&json!({"resolve_identifier": {"contact_list": true, "lookup_phone": true}}));
        assert!(abilities.contacts && abilities.number && !abilities.search && !abilities.username);
    }
}
