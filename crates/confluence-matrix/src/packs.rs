//! Sticker packs of the account (MSC2545), brought into the shared library.
//!
//! Three places are read:
//! - the user's own pack, in account data. It has two names: Beeper reads only
//!   the newer one and older programs only the other, so what is written here
//!   goes into both;
//! - the room packs the user enabled everywhere, listed in account data;
//! - packs imported through a bridge. mautrix bridges, Beeper's included, save
//!   those in the private space they keep for each login.
//!
//! Favourites made here are added to the user's own pack, and so are the
//! copies the sticker sync keeps on the account, under a name of their own.
//!
//! Besides, the packs of stickers that somebody sent and those the account has
//! in a bridged network are known, without anything in them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::media::MediaFormat;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::{GlobalAccountDataEventType, StateEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{MxcUri, OwnedMxcUri, OwnedRoomId, RoomId};
use matrix_sdk::{Room, RoomState};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use confluence_core::backend::Refused;
use confluence_core::model::{MediaKind, OutgoingMedia, Protocol, StickerInfo, StickerPack};
use confluence_core::network;

use crate::backend::{Session, lock};
use crate::links::{Favorite, FavoriteState};
use crate::provision::Offer;
use crate::{errors, media, say};

/// Names of the user's pack, the newer one first.
const OWN_PACK: [&str; 2] = ["m.image_pack", "im.ponies.user_emotes"];
/// Stable and older names of the same events, the stable one first.
const PACK_ROOMS: [&str; 2] = ["m.image_pack.rooms", "im.ponies.emote_rooms"];
pub const ROOM_PACK: [&str; 2] = ["m.room.image_pack", "im.ponies.room_emotes"];
/// The parts of a pack that did not fit in one event.
pub const COMBINED_KEY: &str = "fi.mau.combined_pack_key";
pub const COMBINED_INDEX: &str = "fi.mau.combined_pack_index";
pub const COMBINED_COUNT: &str = "fi.mau.combined_pack_count";
/// Where the pack and the sticker of a bridge were in their network.
const BRIDGED_PACK: &str = "fi.mau.bridged_pack";
const BRIDGED_STICKER: &str = "fi.mau.bridged_sticker";
/// The packs that the stickers of a message are of, by their address.
pub const SOURCES: &str = "com.beeper.msc4459.image_source_packs";
/// Before the id of a pack of this network, for the daemon.
pub const NETWORK: &str = "matrix:";
/// Id of the user's pack.
const OWN: &str = "user";
/// Before the address of a pack in its own network, as its id here, and before
/// the name that it has there.
const URL: &str = "url:";
const NAME: &str = "name:";
/// Name of the user's pack when it has none.
const UNNAMED: &str = "Matrix";
/// Names of the entries made here, followed by the start of the file's hash:
/// the favourites, and the copies the sticker sync keeps.
const PREFIX: &str = "sticker-";
const MIRROR: &str = "mirror-";
/// The library takes no larger files.
const LARGEST: u64 = 5 * 1024 * 1024;
/// The entries made here under the older name have been added to the newer one.
const CARRIED: &str = "packs-carried";
/// The names of the entries that were changed under the newer name and could
/// not be under the older one, which still has to be given them.
const BEHIND: &str = "packs-behind";
/// What the networks have for the account, as they last told.
const OFFERED: &str = "packs-offered";
/// Times the server may refuse a file before it is given up.
const TRIES: u32 = 5;
/// Times it may fail to provide one, which can pass.
const PASSING_TRIES: u32 = 20;
/// Wait after a round that left files for later. It doubles up to the longest.
const RETRY: Duration = Duration::from_secs(60);
const LONGEST_RETRY: Duration = Duration::from_secs(60 * 60);
/// How long what the networks have for the account is good for.
const OFFERS_KEPT: Duration = Duration::from_secs(60 * 60);
/// No address of a pack is longer.
const LONGEST_URL: usize = 1000;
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
    OWN_PACK.contains(&kind) || PACK_ROOMS.contains(&kind)
}

pub fn is_room_pack(kind: &str) -> bool {
    ROOM_PACK.contains(&kind)
}

/// What is known of the packs while the program runs.
#[derive(Default)]
pub struct Shelf {
    /// The packs there are, for as long as nothing of them changes.
    known: Option<Arc<Vec<Pack>>>,
    /// How often something did.
    changes: u64,
    /// Addresses of the pictures of the packs, and the packs that have none and
    /// are shown by one of their images, as long as none is here for that.
    icons: HashSet<String>,
    faceless: HashSet<String>,
    /// The packs as the daemon was last told of them.
    told: HashMap<String, StickerPack>,
    /// When to ask the networks again what they have for the account.
    ask_at: Option<Instant>,
    /// Packs of other networks that somebody looked at, by their address.
    looked_at: HashMap<String, Pack>,
    /// The server does not let the account make a room for packs of its own.
    pub no_room: bool,
}

impl Shelf {
    /// What is asked once per connection is asked again.
    pub fn connected_again(&mut self) {
        self.no_room = false;
        self.ask_at = None;
    }
}

/// Where a bridge found a pack.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origin {
    pub network: String,
    pub url: String,
}

/// A sticker pack of the account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pack {
    /// Without the name of this network.
    pub id: String,
    pub title: String,
    pub room: Option<OwnedRoomId>,
    /// Type and state key of the events that it is in, in order.
    pub parts: Vec<(String, String)>,
    pub bridged: Option<Origin>,
    /// Made by the user.
    pub owned: bool,
    /// The pack of the library that this one was made of, here.
    pub copy: Option<String>,
    /// Its images are for texts, and none is a sticker.
    pub emoji: bool,
    animated: bool,
    icon: Option<String>,
    /// What is in it, with what the library cannot hold.
    count: u32,
    pub images: Vec<PackImage>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackImage {
    pub mxc: String,
    pack: String,
    pack_id: String,
    position: u32,
    /// State key of its event and its name there.
    pub key: String,
    pub code: String,
    /// Added to the user's pack as a favourite by this program, here or on
    /// another device: whether it was seen under both names of that pack.
    favorite: Option<FavoriteState>,
    /// A bridge brought it from another network.
    bridged: bool,
    /// Shortcode, description and emoji.
    keywords: Vec<String>,
}

impl PackImage {
    /// What the library learns from this image, to tell when there is news.
    fn facts(&self) -> Vec<String> {
        let words = self.keywords.iter().map(|word| format!("word:{word}"));
        // The user's own pack has no order: each new entry would move others.
        let own = self.pack_id == OWN;
        let place = if own { format!("id:{OWN}") } else { format!("{}{}", self.spot(), self.position) };
        [format!("pack:{}", self.pack), place].into_iter().chain(words).collect()
    }

    /// What the position in its pack comes after, in what the library learns.
    /// With its address: a pack may have the same picture twice.
    fn spot(&self) -> String {
        format!("id:{} {} ", self.pack_id, self.mxc)
    }
}

/// An event with a pack or a part of one.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub kind: String,
    pub key: String,
    pub content: Value,
}

/// Whether an image is offered for a use. Clients of the older format also
/// restrict single images, which then counts more than the pack's setting.
fn is_for(image: &Value, pack: &Value, wanted: &str) -> bool {
    let usage = |of: &Value| of["usage"].as_array().filter(|list| !list.is_empty()).cloned();
    usage(image).or_else(|| usage(pack)).is_none_or(|list| list.iter().any(|item| item == wanted))
}

/// Where an image is, if the server can be asked for it.
fn address(image: &Value) -> Option<&str> {
    image["url"].as_str().filter(|url| <&MxcUri>::from(*url).is_valid())
}

fn images_for<'a>(content: &'a Value, wanted: &'a str) -> impl Iterator<Item = (&'a String, &'a str, &'a Value)> {
    let images = content["images"].as_object().into_iter().flatten();
    images
        .filter(move |(_, image)| is_for(image, &content["pack"], wanted))
        .filter_map(|(code, image)| Some((code, address(image)?, image)))
}

fn stickers(content: &Value) -> impl Iterator<Item = (&String, &str, &Value)> {
    images_for(content, "sticker")
}

/// A piece of a name, for an order in which 2 goes before 10.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Piece {
    /// How many digits, which counts more than what they are.
    Number(usize, String),
    Words(String),
}

fn pieces(mut name: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    while let Some(first) = name.chars().next() {
        let number = first.is_ascii_digit();
        let end = name.find(|c: char| c.is_ascii_digit() != number).unwrap_or(name.len());
        let (piece, rest) = name.split_at(end);
        let digits = piece.trim_start_matches('0');
        pieces.push(if number { Piece::Number(digits.len(), digits.into()) } else { Piece::Words(piece.into()) });
        name = rest;
    }
    pieces
}

/// Where an image goes in its pack: the order of the entries is lost, so by
/// what its network calls it, or else by its name.
fn place(code: &str, image: &Value) -> Vec<Piece> {
    match &image["info"][BRIDGED_STICKER]["id"] {
        Value::String(id) if !id.is_empty() => pieces(id),
        Value::Number(id) => pieces(&id.to_string()),
        _ => pieces(code),
    }
}

/// A name without the number that bridges give to the parts of a large pack,
/// "Name (part 2)", and that number.
fn part_name(name: &str) -> (&str, Option<u32>) {
    let part = name.rsplit_once(" (part ");
    let part = part.and_then(|(name, rest)| Some((name, rest.strip_suffix(')')?.parse().ok()?)));
    part.map_or((name, None), |(name, number)| (name, Some(number)))
}

fn filled<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The name that a pack has in the address of its network.
pub fn short_name(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://t.me/").or_else(|| url.strip_prefix("https://telegram.me/"))?;
    let name = rest.strip_prefix("addstickers/").or_else(|| rest.strip_prefix("addemoji/"))?;
    let name = name.split(['?', '#', '/']).next().unwrap_or_default();
    (!name.is_empty()).then_some(name)
}

/// Puts the parts of the same pack together: those with a key by it, and those
/// without by their name, as some bridges only number them. Each pack comes
/// with what tells it from the others of its room.
fn grouped(parts: Vec<Part>) -> Vec<(String, Vec<Part>)> {
    let key = |part: &Part| part.content[COMBINED_KEY].as_str().filter(|key| !key.is_empty()).map(str::to_string);
    let index = |part: &Part| part.content[COMBINED_INDEX].as_u64().unwrap_or(0);
    let name = |part: &Part| {
        let (name, number) = part_name(part.content["pack"]["display_name"].as_str().unwrap_or_default().trim());
        (name.to_string(), number)
    };
    // The names of which there are parts with a number, each only once.
    let mut numbers: HashMap<String, Vec<u32>> = HashMap::new();
    for part in parts.iter().filter(|part| key(part).is_none()) {
        let (name, number) = name(part);
        numbers.entry(name).or_default().push(number.unwrap_or(1));
    }
    numbers.retain(|name, numbers| {
        let distinct: HashSet<&u32> = numbers.iter().collect();
        !name.is_empty() && numbers.len() > 1 && distinct.len() == numbers.len()
    });
    let mut packs: Vec<(String, bool, Vec<Part>)> = Vec::new();
    for part in parts {
        let named = Some(name(&part).0).filter(|name| numbers.contains_key(name));
        let (id, by_name) = match (key(&part), named) {
            (Some(key), _) => (key, false),
            (None, Some(name)) => (name, true),
            (None, None) => {
                packs.push((part.key.clone(), false, vec![part]));
                continue;
            }
        };
        let joins = |(other, named, parts): &&mut (String, bool, Vec<Part>)| {
            *other == id && *named == by_name && (by_name || key(&parts[0]).is_some())
        };
        match packs.iter_mut().find(joins) {
            Some((_, _, parts)) => parts.push(part),
            None => packs.push((id, by_name, vec![part])),
        }
    }
    let joined = packs.into_iter().map(|(id, by_name, mut parts)| {
        if by_name {
            parts.sort_by_key(|part| name(part).1.unwrap_or(1));
            (parts[0].key.clone(), parts)
        } else {
            parts.sort_by_key(index);
            (id, parts)
        }
    });
    joined.collect()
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

impl Pack {
    /// Reads a pack out of its parts, with the images that the library can hold
    /// as far as they tell.
    fn read(id: &str, fallback: &str, parts: &[Part], own: bool) -> Self {
        let head = |key: &str| parts.iter().find_map(|part| filled(&part.content["pack"], key));
        let title = head("display_name").unwrap_or(fallback);
        let parted = parts.len() > 1 || parts.iter().any(|part| part.content.get(COMBINED_KEY).is_some());
        let title = if parted { part_name(title).0 } else { title };
        let origin = parts.iter().find_map(|part| {
            let origin = &part.content["pack"][BRIDGED_PACK];
            let text = |key: &str| filled(origin, key).unwrap_or_default().to_string();
            origin.is_object().then(|| Origin { network: text("network"), url: text("url") })
        });
        let any = |usage: &str| parts.iter().any(|part| images_for(&part.content, usage).next().is_some());
        let emoji = !any("sticker") && any("emoticon");
        let mut all = Vec::new();
        for part in parts {
            let images = images_for(&part.content, if emoji { "emoticon" } else { "sticker" });
            let mut images: Vec<_> = images.collect();
            images.sort_by_cached_key(|(code, _, image)| place(code, image));
            all.extend(images.into_iter().map(|image| (&part.key, image)));
        }
        let moves = |info: &Value| {
            let mime = info["mimetype"].as_str().unwrap_or_default();
            let marks = ["is_animated", "org.matrix.msc4230.is_animated"];
            let moving = ["image/gif", "application/x-tgsticker"].contains(&mime) || mime.starts_with("video/");
            moving || marks.iter().any(|mark| info[mark] == true)
        };
        let images = all.iter().zip(0..).filter(|((_, (_, _, image)), _)| {
            image["info"]["mimetype"].as_str().is_none_or(|mime| mime.starts_with("image/"))
                && image["info"]["size"].as_u64().is_none_or(|size| size <= LARGEST)
        });
        let images = images.map(|((key, (code, url, image)), position)| PackImage {
            mxc: url.to_string(),
            pack: title.to_string(),
            pack_id: id.to_string(),
            position,
            key: key.to_string(),
            code: code.to_string(),
            favorite: (own && code.starts_with(PREFIX)).then_some(FavoriteState::Half),
            bridged: image["info"][BRIDGED_STICKER].is_object(),
            keywords: keywords(code, image),
        });
        let addresses: HashSet<&str> = all.iter().map(|(_, (_, url, _))| *url).collect();
        Self {
            id: id.to_string(),
            title: title.to_string(),
            room: None,
            parts: parts.iter().map(|part| (part.kind.clone(), part.key.clone())).collect(),
            bridged: origin,
            owned: own,
            copy: None,
            emoji,
            animated: all.iter().any(|(_, (_, _, image))| moves(&image["info"])),
            icon: head("avatar_url").filter(|url| <&MxcUri>::from(*url).is_valid()).map(str::to_string),
            count: u32::try_from(addresses.len()).unwrap_or(u32::MAX),
            images: merged(images.collect()),
        }
    }

    /// One of which only the address in its network is known.
    fn loose(origin: Origin, title: Option<String>, count: u32) -> Self {
        let network = || network::display_name(&origin.network);
        let title = title.or_else(|| short_name(&origin.url).map(str::to_string)).unwrap_or_else(network);
        Self { id: format!("{URL}{}", origin.url), title, bridged: Some(origin), count, ..Default::default() }
    }

    pub fn keys(&self) -> Vec<String> {
        self.parts.iter().map(|(_, key)| key.clone()).collect()
    }

    fn url(&self) -> Option<&str> {
        self.bridged.as_ref().map(|origin| origin.url.as_str()).filter(|url| !url.is_empty())
    }

    fn short_name(&self) -> Option<&str> {
        self.url().and_then(short_name)
    }

    fn folder(&self) -> &'static str {
        match self {
            Self { emoji: true, .. } => "emoji",
            Self { owned: true, .. } => "mine",
            Self { room: Some(_), .. } => "installed",
            _ => "loose",
        }
    }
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
        first.favorite = first.favorite.or(image.favorite);
        for word in image.keywords {
            if !first.keywords.contains(&word) {
                first.keywords.push(word);
            }
        }
    }
    merged
}

pub fn hash(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The entries made here that are under one name of the user's pack and not
/// under the other.
fn lacking(from: &Value, to: &Value) -> Vec<(String, Value)> {
    let images = from["images"].as_object().into_iter().flatten();
    let lacks = |code: &String| to["images"].get(code).is_none();
    images.filter(|(code, _)| ours(code) && lacks(code)).map(|(code, image)| (code.clone(), image.clone())).collect()
}

/// The names of the entries that are not the same in both.
fn changed_entries(before: &Value, after: &Value) -> BTreeSet<String> {
    let images = |of: &Value| of["images"].as_object().cloned().unwrap_or_default();
    let (before, after) = (images(before), images(after));
    let names = before.keys().chain(after.keys());
    names.filter(|name| before.get(*name) != after.get(*name)).cloned().collect()
}

/// Gives the older name of the user's pack what the newer one has under these
/// names, or takes away what it does not have. Every other entry stays: those
/// that another program or an older version added there are only there.
fn catch_up(new: &Value, old: &mut Value, names: &BTreeSet<String>) -> Result<bool> {
    let mut changed = false;
    for name in names {
        match new["images"].get(name) {
            entry if entry == old["images"].get(name) => continue,
            Some(entry) => insert(old, name.clone(), entry.clone())?,
            None => _ = old["images"].as_object_mut().and_then(|images| images.remove(name)),
        }
        changed = true;
    }
    Ok(changed)
}

/// The pack that a request names, by its id, its address or its short name.
fn named<'a>(packs: &'a [Pack], wanted: &str) -> Option<&'a Pack> {
    match (wanted.strip_prefix(NAME), wanted.strip_prefix(URL)) {
        (Some(name), _) => packs.iter().find(|pack| pack.short_name() == Some(name)),
        (_, Some(url)) => packs.iter().find(|pack| pack.url() == Some(url)),
        _ => packs.iter().find(|pack| pack.id == wanted),
    }
}

/// The user's pack out of what there is under its names. Where both have an
/// entry, the one of the newer name counts.
fn joined([new, old]: [Value; 2]) -> Value {
    let mut all = old;
    if !all.is_object() {
        return new;
    }
    if new["pack"].as_object().is_some_and(|pack| !pack.is_empty()) {
        all["pack"] = new["pack"].clone();
    }
    for (code, image) in new["images"].as_object().into_iter().flatten() {
        // One that is damaged has nothing to be joined with.
        if insert(&mut all, code.clone(), image.clone()).is_err() {
            return new;
        }
    }
    all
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
    /// What is filed on the account does not ask, nor a pack that is opened.
    fn imports(&self) -> bool {
        self.host.settings().stickers.import
    }

    /// Fails only when it is worth trying again. `tried` has the files the
    /// server could not provide, and when.
    async fn import_packs(&self, tried: &mut HashMap<String, Instant>) -> Result<()> {
        let (mut packs, images, settled) = {
            let _editing = self.pack_edit.lock().await;
            let settled = self.settle_own_pack().await;
            if !self.imports() {
                return settled;
            }
            // Until then, one that is under only one name was not taken out.
            if settled.is_ok() {
                self.compare_favorites().await?;
            }
            self.forget_packs();
            let packs = self.known_packs().await?;
            let images = self.wanted_images(&packs);
            (packs, images, settled)
        };
        self.tell_packs(&packs);
        if self.ask_for_offers().await {
            packs = self.known_packs().await?;
            self.tell_packs(&packs);
        }
        let brought = self.bring(images, tried).await;
        self.fetch_icons(&packs).await;
        self.tell_packs(&packs);
        if !brought? {
            bail!("the server could not provide every sticker");
        }
        settled
    }

    /// The files of the packs that the library lacks, or that it does not know
    /// something of, each with the packs that have it.
    fn wanted_images(&self, packs: &[Pack]) -> Vec<Vec<PackImage>> {
        let favorites: HashMap<String, FavoriteState> =
            self.links.favorites().into_iter().map(|row| (row.mxc, row.state)).collect();
        let mut files: Vec<Vec<PackImage>> = Vec::new();
        let mut places: HashMap<&str, usize> = HashMap::new();
        // Of the rest, somebody has to ask for them.
        let brought = |pack: &&Pack| pack.copy.is_none() && !pack.emoji && (pack.room.is_some() || pack.owned);
        for image in packs.iter().filter(brought).flat_map(|pack| &pack.images) {
            let wanted = match favorites.get(&image.mxc) {
                // The stored pack is about to lose it.
                Some(FavoriteState::Removed) => false,
                None if image.favorite.is_some() => !self.links.pack_image_unusable(&image.mxc),
                _ => !self.links.pack_image_known(&image.mxc, &image.facts()),
            };
            if wanted {
                let place = *places.entry(&image.mxc).or_insert(files.len());
                match files.get_mut(place) {
                    Some(file) => file.push(image.clone()),
                    None => files.push(vec![image.clone()]),
                }
            }
        }
        files
    }

    /// Brings files into the library, one after the other. False when some were
    /// left for a later round.
    async fn bring(&self, files: Vec<Vec<PackImage>>, tried: &mut HashMap<String, Instant>) -> Result<bool> {
        // A file that fails must not keep the ones after it out of the library.
        let mut complete = true;
        for images in files {
            // Turned off meanwhile.
            if !self.imports() {
                return Ok(true);
            }
            let Some(mxc) = images.first().map(|image| image.mxc.clone()) else { continue };
            if tried.get(&mxc).is_some_and(|at| at.elapsed() < SPACING) {
                complete = false;
            } else if !self.import(&images, false).await? {
                tried.insert(mxc, Instant::now());
                complete = false;
            }
        }
        Ok(complete)
    }

    /// Brings a file into the library, for the packs that have it. `asked` is
    /// for somebody who waits for a pack: then what was told before is told
    /// again. False when it was left for a later round; fails when the
    /// connection did, which ends the round.
    async fn import(&self, images: &[PackImage], asked: bool) -> Result<bool> {
        let Some(PackImage { mxc, .. }) = images.first() else { return Ok(true) };
        // The same file may be wanted for a pack that somebody opened.
        let _one = self.pack_file.lock().await;
        let path = self.host.media_dir(&self.account).join(format!("pack-{}", media::file_stem(mxc)));
        if !path.exists() {
            let source = MediaSource::Plain(OwnedMxcUri::from(mxc.as_str()));
            if let Err(e) = media::download(&self.client, source, MediaFormat::File, &path, |_, _| ()).await {
                let (tries, settled) = match failure(&e) {
                    Failure::Refused => (TRIES, true),
                    Failure::Unavailable => (PASSING_TRIES, false),
                    Failure::Connection => return Err(e),
                };
                log::info!("[matrix] a sticker of a pack is not available: {e:#}");
                self.links.pack_image_failed(mxc, tries);
                return Ok(settled);
            }
        }
        let data = tokio::fs::read(&path).await?;
        let hash = hash(&data);
        let usable = data.len() as u64 <= LARGEST && has_library_format(&data);
        if !usable {
            log::info!("[matrix] a sticker of a pack has a format the library does not take");
        }
        for image in images.iter().filter(|_| usable) {
            let facts = image.facts();
            // One that went to another network and came back with its bridge:
            // the library has it, and the pack it was copied from.
            let returned = image.bridged && self.links.pack_images_with(&hash).iter().any(|other| other != mxc);
            let told = image.favorite.is_none() && (returned || self.links.pack_facts_known(&hash, &facts));
            if asked || !told {
                let (host, account, file) = (self.host.clone(), self.account.clone(), path.clone());
                let info = StickerInfo {
                    favorite: image.favorite.is_some(),
                    used_ts: 0,
                    pack: Some(image.pack.clone()),
                    keywords: image.keywords.clone(),
                    pack_id: Some(format!("{NETWORK}{}", image.pack_id)),
                    position: image.position,
                };
                // The daemon may have to convert the picture.
                tokio::task::spawn_blocking(move || host.sync_sticker(&account, &file, info)).await?;
            }
            // It may come back to where it was before.
            self.links.forget_pack_facts(&hash, &image.spot());
            self.links.add_pack_facts(&hash, &facts);
            if let Some(state) = image.favorite
                && !self.links.favorites().iter().any(|row| row.mxc == image.mxc)
            {
                self.links.set_favorite(&image.mxc, &hash, state);
            }
        }
        if !usable && images.iter().any(|image| image.favorite.is_some()) {
            self.links.forget_favorite(mxc);
        }
        self.links.set_pack_image(mxc, usable.then_some(hash.as_str()));
        let shows = {
            let mut shelf = lock(&self.shelf);
            let faceless = images.iter().filter(|image| usable && shelf.faceless.remove(&image.pack_id)).count();
            usable && (faceless > 0 || shelf.icons.contains(mxc))
        };
        if shows {
            let _ = tokio::fs::copy(&path, self.avatar_path(<&MxcUri>::from(mxc.as_str()))).await;
        }
        // The library has its own copy.
        let _ = tokio::fs::remove_file(&path).await;
        Ok(true)
    }

    /// The image of a pack that is here to show it.
    fn face<'a>(&self, pack: &'a Pack) -> Option<&'a str> {
        let mut images = pack.images.iter().map(|image| image.mxc.as_str());
        images.find(|mxc| self.avatar_path(<&MxcUri>::from(*mxc)).exists())
    }

    /// What shows a pack: its own picture, or else one of its images.
    fn icon_address<'a>(&self, pack: &'a Pack, held: &HashSet<String>) -> Option<&'a str> {
        let mut images = pack.images.iter().map(|image| image.mxc.as_str());
        let first = || images.find(|mxc| pack.emoji || held.contains(*mxc));
        pack.icon.as_deref().or_else(|| self.face(pack)).or_else(first)
    }

    async fn fetch_icons(&self, packs: &[Pack]) {
        let held = self.links.held_pack_images();
        let shown = packs.iter().filter(|pack| pack.copy.is_none());
        for mxc in shown.filter_map(|pack| self.icon_address(pack, &held)) {
            let address = <&MxcUri>::from(mxc);
            let path = self.avatar_path(address);
            // One attempt per connection, as for any small picture.
            if !path.exists()
                && self.first_attempt(&format!("icon {mxc}"))
                && let Err(e) = self.fetch_small(address, &path).await
            {
                log::debug!("[matrix] picture of a sticker pack: {e:#}");
            }
        }
    }

    /// Tells the daemon of the packs there are, and of those that are gone.
    fn tell_packs(&self, packs: &[Pack]) {
        let held = self.links.held_pack_images();
        let shown: Vec<&Pack> = packs.iter().filter(|pack| pack.copy.is_none()).collect();
        for (pack, position) in shown.iter().zip(0..) {
            self.tell_pack(pack, Some(position), &held);
        }
        for id in self.links.known_packs() {
            if !shown.iter().any(|pack| pack.id == id) {
                self.host.drop_pack(&self.account, &format!("{NETWORK}{id}"));
                self.links.forget_pack(&id);
                lock(&self.shelf).told.remove(&id);
            }
        }
    }

    /// Tells the daemon of a pack when anything of it changed since the program
    /// started. One without a place is only looked at, and not kept.
    fn tell_pack(&self, pack: &Pack, place: Option<u32>, held: &HashSet<String>) {
        let position = place.unwrap_or_default();
        let have = pack.images.iter().filter(|image| held.contains(&image.mxc)).count();
        let icon = self.icon_address(pack, held).map(|mxc| self.avatar_path(<&MxcUri>::from(mxc)));
        let now = StickerPack {
            id: format!("{NETWORK}{}", pack.id),
            title: pack.title.clone(),
            original_title: None,
            short_name: pack.short_name().map(str::to_string),
            origin: Some(Protocol::Matrix),
            folder: pack.folder().into(),
            position,
            count: pack.count,
            have: u32::try_from(have).unwrap_or(u32::MAX),
            icon: icon.filter(|path| path.exists()).and_then(|path| path.to_str().map(str::to_string)),
            animated: pack.animated,
            kind: if pack.emoji { "emoji" } else { "stickers" }.into(),
            owned: pack.owned,
            archived: false,
            on: Vec::new(),
        };
        if lock(&self.shelf).told.insert(pack.id.clone(), now.clone()).as_ref() == Some(&now) {
            return;
        }
        if place.is_some() {
            self.links.save_pack(&pack.id, position, &json!(now).to_string());
        }
        self.host.sync_pack(&self.account, now);
    }

    /// Brings what is under the two names of the user's pack together: once
    /// what was only made under the older one, and whenever a change did not
    /// reach that one.
    async fn settle_own_pack(&self) -> Result<()> {
        if !self.links.flag(CARRIED) {
            let [mut new, mut old] = self.stored_own_pack().await?;
            if !lacking(&old, &new).is_empty() {
                [new, old] = self.fetch_own_pack().await?;
                let entries = lacking(&old, &new);
                let count = entries.len();
                let whole = entries.into_iter().try_for_each(|(code, entry)| insert(&mut new, code, entry));
                match whole {
                    Ok(()) if count > 0 => {
                        self.save_account_data(OWN_PACK[0], &new).await?;
                        log::info!("[matrix] {count} stickers of {} are now under the newer name too", self.account);
                    }
                    Ok(()) => {}
                    Err(e) => log::warn!("[matrix] stickers of {} stay under the older name: {e:#}", self.account),
                }
            }
            // Those that were only followed under the older name so far, such as
            // one that another program gave a name of its own.
            let [new, old] = [listed(&new), listed(&old)];
            for Favorite { mxc, hash, state } in self.links.favorites() {
                if state == FavoriteState::Seen && !(new.contains(&mxc) && old.contains(&mxc)) {
                    self.links.set_favorite(&mxc, &hash, FavoriteState::Half);
                }
            }
            self.links.set_flag(CARRIED);
        }
        let behind = self.behind();
        if !behind.is_empty() {
            let [new, mut old] = self.fetch_own_pack().await?;
            if catch_up(&new, &mut old, &behind)? {
                self.save_account_data(OWN_PACK[1], &old).await?;
            }
            self.links.take_note(BEHIND);
        }
        Ok(())
    }

    /// The names of the entries that did not reach the older name of the pack.
    fn behind(&self) -> BTreeSet<String> {
        let names = self.links.note(BEHIND);
        names.and_then(|names| serde_json::from_str(&names).ok()).unwrap_or_default()
    }

    /// Finds the favourites that another client took out of the user's pack. It
    /// may know only one of the names, so one that was under both and is no
    /// longer under one of them is gone.
    async fn compare_favorites(&self) -> Result<()> {
        let stored = self.stored_own_pack().await?.map(|content| listed(&content));
        let mut gone: Vec<Favorite> = Vec::new();
        for favorite in self.links.favorites() {
            let there = (stored[0].contains(&favorite.mxc), stored[1].contains(&favorite.mxc));
            match (favorite.state, there) {
                (FavoriteState::Added | FavoriteState::Half, (true, true)) => {
                    self.links.set_favorite(&favorite.mxc, &favorite.hash, FavoriteState::Seen);
                }
                (FavoriteState::Half, (false, false)) => gone.push(favorite),
                (FavoriteState::Seen, (false, _) | (_, false)) => gone.push(favorite),
                (FavoriteState::Removed, (false, false)) => self.links.forget_favorite(&favorite.mxc),
                _ => {}
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        // The stored copy may be older than a change just made here.
        let current = self.fetch_own_pack().await?;
        let [new, old] = current.each_ref().map(listed);
        gone.retain(|favorite| match (new.contains(&favorite.mxc), old.contains(&favorite.mxc)) {
            (true, true) => false,
            (false, false) => true,
            _ => favorite.state == FavoriteState::Seen,
        });
        // Under the other name it would come back as a favourite.
        let left = |content: &mut Value| {
            let mut changed = false;
            for Favorite { mxc, hash, .. } in &gone {
                changed |= remove(content, &shortcode(Kept::Favorite, hash), std::slice::from_ref(mxc));
            }
            Ok(changed)
        };
        self.edit_own_pack(current, left).await?;
        for favorite in &gone {
            self.host.unstar_sticker(&favorite.hash);
            if stored.iter().any(|there| there.contains(&favorite.mxc)) {
                self.links.set_favorite(&favorite.mxc, &favorite.hash, FavoriteState::Removed);
            } else {
                self.links.forget_favorite(&favorite.mxc);
            }
        }
        Ok(())
    }

    // The packs there are

    /// Has the packs read again: something of them changed.
    pub fn packs_changed(&self) {
        self.forget_packs();
        self.pack_wake.notify_one();
    }

    fn forget_packs(&self) {
        let mut shelf = lock(&self.shelf);
        shelf.known = None;
        shelf.changes += 1;
    }

    /// The packs of the account, in the order they are shown in.
    pub async fn known_packs(&self) -> Result<Arc<Vec<Pack>>> {
        let changes = {
            let shelf = lock(&self.shelf);
            if let Some(packs) = &shelf.known {
                return Ok(packs.clone());
            }
            shelf.changes
        };
        let packs = Arc::new(self.read_packs().await?);
        let mut shelf = lock(&self.shelf);
        if shelf.changes == changes {
            shelf.icons = packs.iter().filter_map(|pack| pack.icon.clone()).collect();
            let faceless = packs.iter().filter(|pack| pack.icon.is_none() && self.face(pack).is_none());
            shelf.faceless = faceless.map(|pack| pack.id.clone()).collect();
            shelf.known = Some(packs.clone());
        }
        Ok(packs)
    }

    async fn read_packs(&self) -> Result<Vec<Pack>> {
        let stored = self.stored_own_pack().await?;
        let [new, old] = stored.each_ref().map(listed);
        let content = joined(stored);
        let part = Part { kind: String::new(), key: String::new(), content };
        let mut own = Pack::read(OWN, UNNAMED, &[part], true);
        for image in own.images.iter_mut().filter(|image| new.contains(&image.mxc) && old.contains(&image.mxc)) {
            image.favorite = image.favorite.and(Some(FavoriteState::Seen));
        }
        let mut packs = Vec::new();
        if own.count > 0 {
            packs.push(own);
        }

        let mut enabled = Vec::new();
        for kind in PACK_ROOMS {
            enabled.extend(enabled_packs(&self.stored_data(kind).await?.unwrap_or(Value::Null)));
        }
        let copies = self.links.mirrored_packs();
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for (id, _) in enabled.iter().filter(|(id, _)| seen.insert(id.as_str())) {
            let Some(room) = <&RoomId>::try_from(id.as_str()).ok().and_then(|id| self.client.get_room(id)) else {
                continue;
            };
            let mine = self.is_pack_room(&room).await;
            for mut pack in self.packs_in(&room).await? {
                let place = |key: &String| enabled.iter().position(|(room, one)| room == id && one == key);
                let Some(place) = pack.parts.iter().filter_map(|(_, key)| place(key)).min() else { continue };
                (pack.owned, pack.copy) = (mine, copies.get(&pack.id).cloned());
                found.push((place, pack));
            }
        }
        found.sort_by_key(|(place, _)| *place);
        packs.extend(found.into_iter().map(|(_, pack)| pack));

        let mut bridged = Vec::new();
        for room in self.client.joined_rooms() {
            // The user and the bridge's bot. In a shared space, the packs are
            // somebody else's.
            if room.is_space() && room.state() == RoomState::Joined && room.active_members_count() <= 2 {
                bridged.extend(self.packs_in(&room).await?.into_iter().filter(|pack| pack.bridged.is_some()));
            }
        }
        bridged.retain(|pack| !packs.iter().any(|known: &Pack| known.id == pack.id));
        bridged.sort_by_key(|pack| pack.title.to_lowercase());
        packs.extend(bridged);

        let looked_at = lock(&self.shelf).looked_at.clone();
        let offered = self.offered().into_iter().map(|Offer { url, network, title, count }| {
            Pack::loose(Origin { network, url }, title, count)
        });
        let received = self.links.received_packs().into_iter();
        let received = received.map(|(url, network)| Pack::loose(Origin { network, url }, None, 0));
        for pack in offered.chain(received) {
            if !packs.iter().any(|known| known.url() == pack.url()) {
                let looked_at = pack.url().and_then(|url| looked_at.get(url)).cloned();
                packs.push(looked_at.unwrap_or(pack));
            }
        }
        Ok(packs)
    }

    /// The events of a room with packs. Of two with the same key, the one with
    /// the stable name counts.
    pub async fn pack_parts(&self, room: &Room) -> Result<Vec<Part>> {
        let store = self.client.state_store();
        let mut parts: Vec<Part> = Vec::new();
        for kind in ROOM_PACK {
            for event in store.get_state_events(room.room_id(), StateEventType::from(kind)).await? {
                let Some((key, content)) = state_of(event) else { continue };
                let full = content["images"].as_object().is_some_and(|images| !images.is_empty());
                if full && !parts.iter().any(|part| part.key == key) {
                    parts.push(Part { kind: kind.to_string(), key, content });
                }
            }
        }
        // The store gives them in any order.
        parts.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(parts)
    }

    async fn packs_in(&self, room: &Room) -> Result<Vec<Pack>> {
        let parts = self.pack_parts(room).await?;
        if parts.is_empty() {
            return Ok(Vec::new());
        }
        let id = room.room_id();
        let name = room.display_name().await.map_or_else(|_| UNNAMED.to_string(), |name| name.to_string());
        let packs = grouped(parts).into_iter().map(|(key, parts)| Pack {
            room: Some(id.to_owned()),
            ..Pack::read(&format!("{id}/{key}"), &name, &parts, false)
        });
        Ok(packs.collect())
    }

    // For a chat

    /// The pack that a sticker of a message is of, as the daemon knows it.
    pub async fn pack_of(&self, content: &Value) -> Option<String> {
        let name = |pack: &Pack| pack.copy.clone().unwrap_or_else(|| format!("{NETWORK}{}", pack.id));
        let address = content["url"].as_str().or_else(|| content["file"]["url"].as_str());
        let packs = self.known_packs().await.ok();
        let known = || packs.iter().flat_map(|packs| packs.iter());
        let source = address.map(|address| &content[SOURCES][address]);
        let source = source.and_then(|source| Some((source["room_id"].as_str()?, source["state_key"].as_str()?)));
        let is_source = |pack: &&Pack| {
            source.is_some_and(|(room, key)| {
                pack.room.as_ref().is_some_and(|id| id == room) && pack.parts.iter().any(|(_, one)| one == key)
            })
        };
        let has = |pack: &&Pack| pack.images.iter().any(|image| address == Some(image.mxc.as_str()));
        if let Some(pack) = known().find(is_source).or_else(|| known().find(has)) {
            return Some(name(pack));
        }
        // It is in a room of the account without being enabled.
        if let Some((room, key)) = source
            && let Some(room) = <&RoomId>::try_from(room).ok().and_then(|room| self.client.get_room(room))
            && let Ok(packs) = self.packs_in(&room).await
            && let Some(pack) = packs.iter().find(|pack| pack.parts.iter().any(|(_, one)| one == key))
        {
            return Some(name(pack));
        }
        pack_url(content).map(|url| format!("{NETWORK}{URL}{url}"))
    }

    /// Notes the pack of a sticker that somebody sent, to offer it.
    pub fn note_received_pack(&self, content: &Value, network: Option<&str>, ts: i64) {
        let Some(url) = pack_url(content) else { return };
        let told = filled(&content["info"][BRIDGED_STICKER], "network").or(network).unwrap_or_default();
        if self.links.save_received_pack(url, told, ts) {
            self.packs_changed();
        }
    }

    /// Which pack a file that is sent comes from.
    pub async fn pack_source(&self, data: &[u8]) -> Option<Value> {
        let known = self.links.pack_images_with(&hash(data));
        if known.is_empty() {
            return None;
        }
        let packs = self.known_packs().await.ok()?;
        packs.iter().find_map(|pack| {
            let room = pack.room.as_ref()?;
            let image = pack.images.iter().find(|image| known.contains(&image.mxc))?;
            Some(json!({"room_id": room, "state_key": image.key, "shortcode": image.code}))
        })
    }

    // Opening and switching

    /// Brings the stickers of a pack that somebody opens.
    pub async fn fetch_pack(&self, wanted: &str) -> Result<()> {
        let pack = self.find_pack(wanted).await?;
        if pack.room.is_none()
            && pack.id != OWN
            && let Some(url) = pack.url()
        {
            // What is in it is not told again until then.
            lock(&self.shelf).looked_at.insert(url.to_string(), pack.clone());
            self.forget_packs();
        }
        let packs = self.known_packs().await?;
        let place = packs.iter().filter(|pack| pack.copy.is_none()).position(|one| one.id == pack.id);
        let place = place.and_then(|place| u32::try_from(place).ok());
        self.tell_pack(&pack, place, &self.links.held_pack_images());
        // One that was just taken out of the favourites would be one again.
        let removed = |row: &Favorite| row.state == FavoriteState::Removed;
        let removed: Vec<String> = self.links.favorites().into_iter().filter(removed).map(|row| row.mxc).collect();
        for image in pack.images.iter().filter(|image| image.favorite.is_none() || !removed.contains(&image.mxc)) {
            let brought = self.import(std::slice::from_ref(image), true).await;
            brought.context(say::NOT_DOWNLOADED)?;
        }
        self.fetch_icons(std::slice::from_ref(&pack)).await;
        self.tell_pack(&pack, place, &self.links.held_pack_images());
        Ok(())
    }

    /// What the networks have for the account, as far as they told.
    fn offered(&self) -> Vec<Offer> {
        let told = self.links.note(OFFERED);
        told.and_then(|told| serde_json::from_str(&told).ok()).unwrap_or_default()
    }

    /// Learns once in a while which packs the account has in its networks.
    /// Whether that is news.
    async fn ask_for_offers(&self) -> bool {
        let early = lock(&self.shelf).ask_at.is_some_and(|at| Instant::now() < at);
        if !self.beeper || early {
            return false;
        }
        let before = self.offered();
        let (offers, complete) = self.offered_packs(before.clone()).await;
        lock(&self.shelf).ask_at = Some(Instant::now() + if complete { OFFERS_KEPT } else { SPACING });
        if offers == before {
            return false;
        }
        self.links.set_note(OFFERED, &json!(offers).to_string());
        self.forget_packs();
        true
    }

    /// The packs there are. When the wanted one is not among them, the networks
    /// may have it.
    async fn packs_with(&self, wanted: &str) -> Result<Arc<Vec<Pack>>> {
        let packs = self.known_packs().await?;
        if named(&packs, wanted).is_some() || !self.ask_for_offers().await {
            return Ok(packs);
        }
        self.pack_wake.notify_one();
        self.known_packs().await
    }

    async fn find_pack(&self, wanted: &str) -> Result<Pack> {
        let wanted = wanted.strip_prefix(NETWORK).unwrap_or(wanted);
        let packs = self.packs_with(wanted).await?;
        let known = named(&packs, wanted);
        if let Some(pack) = known.filter(|pack| pack.room.is_some() || pack.id == OWN) {
            return Ok(pack.clone());
        }
        let unknown = || Refused(say::NO_PACK.into());
        if let Some(url) = known.and_then(Pack::url).or_else(|| wanted.strip_prefix(URL)) {
            let (network, content) = self.pack_preview(url).await?.ok_or_else(unknown)?;
            let origin = Origin { network, url: url.to_string() };
            let title = known.map(|pack| pack.title.clone());
            let empty = Pack::loose(origin.clone(), title, 0);
            let part = Part { kind: String::new(), key: String::new(), content };
            return Ok(Pack { bridged: Some(origin), ..Pack::read(&empty.id, &empty.title, &[part], false) });
        }
        // One of a room, which need not be enabled.
        let room = wanted.split_once('/').and_then(|(room, _)| <&RoomId>::try_from(room).ok());
        let Some(room) = room.and_then(|room| self.client.get_room(room)) else { return Err(unknown().into()) };
        let pack = self.packs_in(&room).await?.into_iter().find(|pack| pack.id == wanted);
        Ok(pack.ok_or_else(unknown)?)
    }

    /// Switches a pack on for every chat, or off. One of another network comes
    /// in through its bridge.
    pub async fn install_pack(&self, wanted: &str, installed: bool) -> Result<()> {
        let id = wanted.strip_prefix(NETWORK).unwrap_or(wanted);
        let packs = self.packs_with(id).await?;
        let known = || named(&packs, id).and_then(Pack::url);
        let url = id.strip_prefix(URL).or_else(|| id.strip_prefix(NAME).and_then(|_| known()));
        let here = |pack: &&Pack| pack.room.is_some() && (pack.id == id || url.is_some() && pack.url() == url);
        let pack = match (packs.iter().find(here), url) {
            (Some(pack), _) => pack.clone(),
            (None, Some(url)) if installed => {
                self.import_pack(url).await?;
                self.packs_changed();
                return Ok(());
            }
            (None, Some(url)) => {
                self.links.forget_received_pack(url);
                self.packs_changed();
                return Ok(());
            }
            (None, None) => self.find_pack(id).await?,
        };
        let Some(room) = pack.room.as_ref().and_then(|room| self.client.get_room(room)) else {
            return Err(Refused(say::NOT_HERE.into()).into());
        };
        self.enable_pack(&room, &pack.keys(), installed).await?;
        if !installed && pack.bridged.is_some() {
            self.empty_pack(&room, &pack.parts).await?;
        }
        self.packs_changed();
        Ok(())
    }

    /// Adds the events of a pack to those enabled everywhere, or takes them out.
    pub async fn enable_pack(&self, room: &Room, keys: &[String], enabled: bool) -> Result<()> {
        let id = room.room_id();
        for key in keys {
            let set = self.client.account().set_image_pack_enabled_globally(id, key, enabled).await;
            set.map_err(errors::refused).context(say::PACK_UNCHANGED)?;
        }
        // Whoever uses the older list has it, and nobody is given a new one.
        let Some(mut content) = self.fetch_account_data(PACK_ROOMS[1]).await? else { return Ok(()) };
        let before = content.clone();
        let Some(rooms) = content.get_mut("rooms").and_then(Value::as_object_mut) else { return Ok(()) };
        for key in keys {
            if enabled {
                let packs = rooms.entry(id.as_str()).or_insert_with(|| json!({}));
                packs.as_object_mut().map(|packs| packs.entry(key.as_str()).or_insert_with(|| json!({})));
            } else if let Some(packs) = rooms.get_mut(id.as_str()).and_then(Value::as_object_mut) {
                packs.remove(key);
                if packs.is_empty() {
                    rooms.remove(id.as_str());
                }
            }
        }
        if content != before {
            self.save_account_data(PACK_ROOMS[1], &content).await?;
        }
        Ok(())
    }

    /// Whether events of a room are among those enabled everywhere.
    pub async fn is_enabled(&self, room: &Room, keys: &[String]) -> Result<bool> {
        let enabled = enabled_packs(&self.stored_data(PACK_ROOMS[0]).await?.unwrap_or(Value::Null));
        Ok(keys.iter().all(|key| enabled.iter().any(|(id, one)| id == room.room_id() && one == key)))
    }

    /// Leaves nothing in the events of a pack, which is how one is deleted.
    pub async fn empty_pack(&self, room: &Room, parts: &[(String, String)]) -> Result<()> {
        for (kind, key) in parts {
            let sent = room.send_state_event_raw(kind, key, json!({})).await;
            sent.map_err(errors::refused).context(say::PACK_UNCHANGED)?;
        }
        Ok(())
    }

    /// What an image is called in the user's pack.
    pub async fn emoji_code(&self, address: &str) -> Option<String> {
        let pack = joined(self.stored_own_pack().await.ok()?);
        let images = pack["images"].as_object()?;
        let (code, _) = images.iter().find(|(_, image)| image["url"] == address)?;
        (!ours(code)).then(|| code.clone())
    }

    async fn stored_data(&self, kind: &str) -> Result<Option<Value>> {
        let raw = self.client.account().account_data_raw(GlobalAccountDataEventType::from(kind)).await?;
        Ok(raw.and_then(|raw| raw.deserialize_as_unchecked().ok()))
    }

    /// The user's pack under each of its names, as the last sync left it.
    async fn stored_own_pack(&self) -> Result<[Value; 2]> {
        let [new, old] = OWN_PACK;
        Ok([self.stored_data(new).await?.unwrap_or_default(), self.stored_data(old).await?.unwrap_or_default()])
    }

    /// Data of the account as the server has it now. Fails rather than return
    /// nothing by mistake, which would then replace what there is.
    async fn fetch_account_data(&self, kind: &str) -> Result<Option<Value>> {
        let raw = self.client.account().fetch_account_data(GlobalAccountDataEventType::from(kind)).await;
        let raw = raw.map_err(errors::refused).context("could not read the sticker pack")?;
        raw.map(|raw| raw.deserialize_as_unchecked().context("the sticker pack of the account is damaged")).transpose()
    }

    async fn save_account_data(&self, kind: &str, content: &Value) -> Result<()> {
        let raw = Raw::new(content)?.cast_unchecked();
        let saved = self.client.account().set_account_data_raw(GlobalAccountDataEventType::from(kind), raw).await;
        saved.map_err(errors::refused).context("could not save the sticker pack")?;
        Ok(())
    }

    /// The same as `stored_own_pack`, from the server.
    async fn fetch_own_pack(&self) -> Result<[Value; 2]> {
        let [new, old] = OWN_PACK;
        let empty = || json!({});
        Ok([
            self.fetch_account_data(new).await?.unwrap_or_else(empty),
            self.fetch_account_data(old).await?.unwrap_or_else(empty),
        ])
    }

    /// Makes the same change under both names of the user's pack, starting from
    /// what the server has under each. When only the second cannot be written,
    /// the change is made: the next round brings it up to date.
    async fn edit_own_pack(&self, mut now: [Value; 2], change: impl Fn(&mut Value) -> Result<bool>) -> Result<()> {
        let before = now[1].clone();
        let mut changed = [false; 2];
        for (content, changed) in now.iter_mut().zip(&mut changed) {
            *changed = change(content)?;
        }
        let [new, old] = OWN_PACK;
        if changed[0] {
            self.save_account_data(new, &now[0]).await?;
        }
        if changed[1]
            && let Err(e) = self.save_account_data(old, &now[1]).await
        {
            if !changed[0] {
                return Err(e);
            }
            log::info!("[matrix] the older sticker pack of {} is behind: {e:#}", self.account);
            let mut behind = self.behind();
            behind.extend(changed_entries(&before, &now[1]));
            self.links.set_note(BEHIND, &json!(behind).to_string());
            self.pack_wake.notify_one();
        }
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
        let now = self.fetch_own_pack().await?;
        if !keep {
            let favorites = self.links.favorites().into_iter().filter(|row| row.hash == hash);
            let known: Vec<String> = match kind {
                Kept::Favorite => favorites.map(|row| row.mxc).collect(),
                // Only favourites are followed when another client renames them.
                Kept::Mirror => Vec::new(),
            };
            self.edit_own_pack(now, |content| Ok(remove(content, &code, &known))).await?;
            for mxc in known {
                self.links.set_favorite(&mxc, &hash, FavoriteState::Removed);
            }
            return Ok(());
        }

        let known = self.links.pack_images_with(&hash);
        // An entry kept for the other reason may go at any time, so it does
        // not stand for this one.
        let mut content = joined(now.clone());
        let present = stickers(&content)
            .any(|(name, url, _)| *name == code || !ours(name) && known.iter().any(|mxc| mxc == url));
        if present {
            // Another device may know only one of the names.
            if let Some(entry) = content["images"].get(&code).cloned() {
                let lacks = |content: &Value| content["images"].get(&code).is_none();
                let add = |content: &mut Value| match lacks(content) {
                    true => insert(content, code.clone(), entry.clone()).map(|()| true),
                    false => Ok(false),
                };
                self.edit_own_pack(now, add).await?;
            }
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
        self.edit_own_pack(now, |content| insert(content, code.clone(), entry.clone()).map(|()| true)).await?;
        insert(&mut content, code, entry)?;
        if kind == Kept::Favorite {
            self.links.set_favorite(mxc.as_str(), &hash, FavoriteState::Added);
        }
        // The library has it, so its own entry is no news.
        let part = Part { kind: String::new(), key: String::new(), content };
        let pack = Pack::read(OWN, UNNAMED, &[part], true);
        for image in pack.images.iter().filter(|image| mxc == image.mxc.as_str()) {
            self.links.add_pack_facts(&hash, &image.facts());
        }
        Ok(())
    }
}

/// State key and content of an event of a room.
pub fn state_of(event: RawAnySyncOrStrippedState) -> Option<(String, Value)> {
    let (key, content) = match event {
        RawAnySyncOrStrippedState::Sync(raw) => (raw.get_field("state_key"), raw.get_field("content")),
        RawAnySyncOrStrippedState::Stripped(raw) => (raw.get_field("state_key"), raw.get_field("content")),
    };
    Some((key.ok().flatten().unwrap_or_default(), content.ok().flatten()?))
}

/// The address in its own network of the pack of a sticker.
fn pack_url(content: &Value) -> Option<&str> {
    let url = filled(&content["info"][BRIDGED_STICKER], "pack_url")?;
    (url.len() <= LONGEST_URL && url.contains("://") && !url.contains(char::is_whitespace)).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(key: &str, content: &Value) -> Part {
        Part { kind: ROOM_PACK[0].into(), key: key.into(), content: content.clone() }
    }

    fn pack(content: &Value, own: bool) -> Pack {
        Pack::read("id", "Room", &[part("k", content)], own)
    }

    fn urls(content: &Value) -> Vec<String> {
        pack(content, true).images.into_iter().map(|image| image.mxc).collect()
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
        let name = |content: Value| pack(&content, false).images[0].pack.clone();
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
        let images = pack(&json!({"images": images}), false).images;
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].facts(), ["pack:Room", "id:id mxc://x/1 0", "word:a", "word:b"]);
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
            pack(content, own).images.iter().filter(|image| image.favorite.is_some()).count()
        };
        // Only the entry made for a favourite, and only in the user's own pack.
        assert_eq!((favorites(&content, true), favorites(&content, false)), (1, 0));
        // The file that is both counts as a favourite, the one only copied does not.
        let images = pack(&content, true).images;
        let starred = images.iter().filter(|image| image.favorite.is_some()).map(|image| image.mxc.as_str());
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

    #[test]
    fn numbers_are_ordered_as_numbers() {
        let images = json!({
            "b": {"url": "mxc://x/3"}, "a10": {"url": "mxc://x/2"}, "a9": {"url": "mxc://x/1"},
            "z": {"url": "mxc://x/0", "info": {"fi.mau.bridged_sticker": {"id": 7}}},
        });
        assert_eq!(urls(&json!({"images": images})), ["mxc://x/0", "mxc://x/1", "mxc://x/2", "mxc://x/3"]);
        let long = |id: &str| json!({"info": {"fi.mau.bridged_sticker": {"id": id}}});
        let place = |id: &str| place("x", &long(id));
        assert!(place("99999999999999999999") < place("100000000000000000000") && place("007") < place("8"));
        assert!(place("a") > place("8") && place("") == super::place("x", &Value::Null));
    }

    #[test]
    fn parts_find_each_other() {
        let content = |title: &str, combined: Option<(&str, u32)>| {
            let mut content = json!({"pack": {"display_name": title}, "images": {}});
            if let Some((key, index)) = combined {
                content[COMBINED_KEY] = json!(key);
                content[COMBINED_INDEX] = json!(index);
            }
            content
        };
        type Given<'a> = (&'a str, &'a str, Option<(&'a str, u32)>);
        let of = |parts: &[Given]| -> Vec<(String, Vec<String>)> {
            let parts = parts.iter().map(|(key, title, combined)| part(key, &content(title, *combined))).collect();
            let keys = |parts: Vec<Part>| parts.into_iter().map(|part| part.key).collect();
            grouped(parts).into_iter().map(|(id, parts)| (id, keys(parts))).collect()
        };
        let pack = |id: &str, keys: &[&str]| (id.to_string(), keys.iter().map(ToString::to_string).collect());
        // By the key, whatever they are called.
        let parts = [("a", "Cats (part 2)", Some(("k", 1))), ("b", "Cats", Some(("k", 0))), ("c", "Cats", None)];
        assert_eq!(of(&parts), [pack("k", &["b", "a"]), pack("c", &["c"])]);
        // By the title, each number once.
        let parts = [("a", "Cats (part 10)", None), ("b", "Cats (part 2)", None), ("c", "Cats", None)];
        assert_eq!(of(&parts), [pack("c", &["c", "b", "a"])]);
        let parts = [("a", "Cats (part 2)", None), ("b", "Cats (part 2)", None)];
        assert_eq!(of(&parts), [pack("a", &["a"]), pack("b", &["b"])]);
        // Those without any name have nothing in common.
        assert_eq!(of(&[("a", "", None), ("b", " (part 2)", None)]), [pack("a", &["a"]), pack("b", &["b"])]);
        // The id of one pack may be the key of another.
        let parts = [("k", "Dogs", None), ("a", "Cats", Some(("k", 0)))];
        assert_eq!(of(&parts), [pack("k", &["k"]), pack("k", &["a"])]);
    }

    #[test]
    fn names_in_the_address_of_a_pack() {
        assert_eq!(short_name("https://t.me/addstickers/Frogs"), Some("Frogs"));
        assert_eq!(short_name("https://t.me/addemoji/Frogs?x=1"), Some("Frogs"));
        assert_eq!(short_name("https://t.me/addstickers/"), None);
        assert_eq!(short_name("https://signal.art/addstickers/#pack_id=1"), None);
        let sticker = |url: &str| json!({"info": {"fi.mau.bridged_sticker": {"pack_url": url}}});
        assert_eq!(pack_url(&sticker("https://t.me/addstickers/Frogs")), Some("https://t.me/addstickers/Frogs"));
        assert_eq!(pack_url(&sticker("Frogs")), None);
        assert_eq!(pack_url(&sticker(&format!("https://{}", "x".repeat(2000)))), None);
    }

    #[test]
    fn a_damaged_pack_is_not_joined() {
        let whole = json!({"images": {"a": {"url": "mxc://x/1"}}});
        for odd in [json!(null), json!("x"), json!([1]), json!({"images": 3}), json!({"images": [1]})] {
            assert_eq!(urls(&joined([whole.clone(), odd.clone()])), ["mxc://x/1"], "{odd}");
            assert_eq!(urls(&joined([odd.clone(), whole.clone()])), ["mxc://x/1"], "{odd}");
        }
    }

    #[tokio::test]
    async fn failures_that_say_nothing_about_the_file() {
        let offline = anyhow::Error::from(std::io::Error::other("no route")).context("could not download the file");
        assert_eq!(failure(&offline), Failure::Connection);
        let late = tokio::time::timeout(Duration::ZERO, std::future::pending::<()>()).await.unwrap_err();
        assert_eq!(failure(&anyhow::Error::from(late).context("the download took too long")), Failure::Unavailable);
    }
}
