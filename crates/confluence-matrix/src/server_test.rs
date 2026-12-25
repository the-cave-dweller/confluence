//! Runs the backend against a scripted homeserver on the loopback interface.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use confluence_core::backend::{BackendRef, Host, LoginContext, MediaGone, Refused, RetryAfter, SendFailed};
use confluence_core::model::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::beeper;
use crate::media::tests::{webm_file, webp_file};
use crate::timeline::tests::FakeHost;

const ACCOUNT: &str = "matrix-1";
const ROOM: &str = "!room:test";

#[derive(Default)]
struct Script {
    /// `METHOD path body` of the requests that change something.
    log: Mutex<Vec<String>>,
    revoked: Mutex<bool>,
    /// Leaves out the unread counts.
    uncounted: bool,
    encrypted: bool,
    /// Global account data by type, as kept by the server.
    account_data: Mutex<HashMap<String, Value>>,
    /// Makes the waiting sync answer with the account data.
    changed: Mutex<bool>,
    /// Rooms added to the first sync.
    more_rooms: Vec<(&'static str, Value)>,
    /// Files by media id. The others get a placeholder.
    media: HashMap<&'static str, Vec<u8>>,
    downloads: Mutex<Vec<String>>,
    /// Addresses of those that nobody waited for until the end.
    broken_off: Mutex<Vec<String>>,
    /// Adds receipts of the account itself to the second sync.
    read_elsewhere: bool,
    /// Room updates for the waiting sync to deliver.
    updates: Mutex<Vec<Value>>,
    /// Messages of the hole before `$after:test`, served in pages.
    hole: usize,
    /// Puts history without end before the hole, instead of the messages of
    /// the second sync.
    endless: bool,
    /// Makes the requests for those pages fail.
    pages_down: Mutex<bool>,
    /// `from` of the requests for older events, failed ones included.
    pages: Mutex<Vec<String>>,
    /// Makes the requests about keys and secret storage fail.
    keys_down: Mutex<bool>,
    /// The account is one of Beeper.
    beeper: bool,
    /// Beeper's list of bridges. Without one, the request fails.
    whoami: Mutex<Value>,
    /// `Authorization` of the requests for that list.
    asked: Mutex<Vec<String>>,
    /// Answer to a mark of what was read, instead of taking it.
    unread: Mutex<Option<(u16, Value)>>,
    /// Data of the rooms by room and type, tags included.
    room_data: Mutex<BTreeMap<String, BTreeMap<String, Value>>>,
    /// Rooms whose data the waiting sync is to deliver.
    room_changes: Mutex<BTreeSet<String>>,
    /// Rooms the account left, for the first sync.
    left_rooms: Vec<(&'static str, Value)>,
    /// The server has Beeper's address for the inbox.
    inbox: bool,
    /// How many of the next events are taken without an answer.
    unanswered: Mutex<usize>,
    /// Answer to an event, instead of taking it.
    refusal: Mutex<Option<(u16, Value)>>,
    /// Ids for the next events. The others are all `$sent:test`.
    event_ids: Mutex<VecDeque<&'static str>>,
    /// Holds back the answers to the events, which are taken.
    held: Mutex<bool>,
    /// Holds back the answer about the largest file, whatever happens.
    limits_held: Mutex<bool>,
    /// What the bridge of the room of the first sync says that it takes.
    features: Option<Value>,
    /// Answers for the waiting sync with rooms of every kind, in order.
    rooms: Mutex<VecDeque<Value>>,
    /// Events by id, for whoever asks for a single one.
    events: Mutex<HashMap<&'static str, Value>>,
    /// What there is around an event, by its id.
    contexts: HashMap<&'static str, Value>,
    /// Pages of newer events by the token they are asked for with.
    newer: HashMap<&'static str, Value>,
    /// Answer to the question which event is the one of a date.
    dated: Option<(u16, Value)>,
    /// Answer to a report, instead of taking it.
    unreported: Option<(u16, Value)>,
    /// Answers for the requests with this method and with this in their
    /// address, before anything else and as often as they are asked. The last
    /// one that fits counts.
    replies: Mutex<Vec<(&'static str, &'static str, u16, Value)>>,
    /// Gives each file that is uploaded an address of its own.
    numbered: bool,
    uploads: AtomicU32,
    /// Requests by method and a part of their address whose answers break off
    /// in the middle.
    cut: Mutex<Vec<(&'static str, &'static str)>>,
}

/// The path of a request with its ids as they are written elsewhere.
fn plain(target: &str) -> String {
    [("%21", "!"), ("%23", "#"), ("%24", "$"), ("%2B", "+"), ("%2F", "/"), ("%3A", ":"), ("%40", "@"), ("%7E", "~")]
        .iter()
        .fold(target.to_string(), |target, (code, character)| target.replace(code, character))
}

fn message(id: &str, sender: &str, ts: i64, body: &str) -> Value {
    json!({"type": "m.room.message", "event_id": id, "sender": sender, "origin_server_ts": ts,
        "content": {"msgtype": "m.text", "body": body}})
}

fn state(kind: &str, key: &str, content: Value) -> Value {
    json!({"type": kind, "state_key": key, "event_id": format!("${}", kind.replace('.', "")),
        "sender": "@bot:test", "origin_server_ts": 1, "content": content})
}

/// A network where messages can be changed however old they are.
fn lasting() -> Value {
    json!({"edit": 2, "delete": 2, "reply": 2, "reaction": 2})
}

fn first_sync() -> Value {
    let member = |user: &str, name: &str| {
        let mut event = state("m.room.member", user, json!({"membership": "join", "displayname": name}));
        event["event_id"] = json!(format!("$member-{name}"));
        event
    };
    json!({"next_batch": "s1", "rooms": {"join": {ROOM: {
        "summary": {"m.heroes": ["@ana:test", "@bot:test"], "m.joined_member_count": 3, "m.invited_member_count": 0},
        "state": {"events": [
            state("m.room.create", "", json!({"creator": "@bot:test", "room_version": "10"})),
            state("m.bridge", "wa", json!({"bridgebot": "@bot:test", "protocol": {"id": "whatsapp"},
                "com.beeper.room_type": "dm"})),
            member("@ana:test", "Ana"), member("@me:test", "Me"), member("@bot:test", "Bot"),
        ]},
        "timeline": {"limited": true, "prev_batch": "p1", "events": [
            message("$old:test", "@ana:test", 1000, "old"),
            message("$mine:test", "@me:test", 2000, "mine"),
        ]},
        "unread_notifications": {"notification_count": 2, "highlight_count": 0},
    }}}})
}

fn second_sync() -> Value {
    json!({"next_batch": "s2", "rooms": {"join": {ROOM: {
        "timeline": {"limited": false, "events": [
            {"type": "m.sticker", "event_id": "$sticker:test", "sender": "@me:test", "origin_server_ts": 2999,
             "content": {"body": "v1.smile", "url": "mxc://test/s", "info": {"mimetype": "image/png", "w": 9, "h": 9}}},
            message("$new:test", "@ana:test", 3000, "new"),
            {"type": "m.reaction", "event_id": "$r:test", "sender": "@ana:test", "origin_server_ts": 3001,
             "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$mine:test", "key": "👍"}}},
        ]},
        "ephemeral": {"events": [
            {"type": "m.typing", "content": {"user_ids": ["@ana:test", "@me:test"]}},
            {"type": "m.receipt", "content": {"$new:test": {"m.read": {"@ana:test": {"ts": 3000}}}}},
        ]},
        "unread_notifications": {"notification_count": 3, "highlight_count": 0},
    }}}})
}

/// A limited sync: the server left out what came before its only event.
fn limited_sync() -> Value {
    json!({ROOM: {"timeline": {"limited": true, "prev_batch": "g0", "events": [
        message("$after:test", "@ana:test", 9000, "after"),
    ]}}})
}

const PAGE: usize = 50;

impl Script {
    /// A page of the hole, the newest first as the server gives them. The
    /// last one reaches into what the second sync brought. The tokens of the
    /// history without end start with `o`.
    fn page(&self, from: &str) -> Value {
        if let Some(age) = from.strip_prefix('o').and_then(|age| age.parse::<i64>().ok()) {
            let chunk = [message(&format!("$o{age}:test"), "@ana:test", 900 - age, "long ago")];
            return json!({"start": from, "end": format!("o{}", age + 1), "chunk": chunk});
        }
        let read = from.trim_start_matches('g').parse::<usize>().unwrap_or(0) * PAGE;
        let left = self.hole.saturating_sub(read);
        let mut chunk: Vec<Value> = (left.saturating_sub(PAGE)..left)
            .rev()
            .map(|i| message(&format!("$h{i}:test"), "@ana:test", 4000 + i as i64, "missed"))
            .collect();
        if left > PAGE {
            return json!({"start": from, "end": format!("g{}", read / PAGE + 1), "chunk": chunk});
        }
        if self.endless {
            return json!({"start": from, "end": "o0", "chunk": chunk});
        }
        let stored = second_sync()["rooms"]["join"][ROOM]["timeline"]["events"].take();
        chunk.extend(stored.as_array().unwrap().iter().rev().cloned());
        json!({"start": from, "end": "p1", "chunk": chunk})
    }

    fn sync(&self, mut response: Value) -> (u16, Value) {
        if self.uncounted {
            response["rooms"]["join"][ROOM].as_object_mut().unwrap().remove("unread_notifications");
        }
        if self.read_elsewhere && response["next_batch"] == "s2" {
            // The older event comes first in the content.
            response["rooms"]["join"][ROOM]["ephemeral"]["events"][1]["content"] = json!({
                "$mine:test": {"m.read.private": {"@me:test": {"ts": 5000}}},
                "$new:test": {"m.read": {"@ana:test": {"ts": 3000}, "@me:test": {"ts": 5001}}},
            });
        }
        if self.encrypted && response["next_batch"] == "s1" {
            let encryption = state("m.room.encryption", "", json!({"algorithm": "m.megolm.v1.aes-sha2"}));
            response["rooms"]["join"][ROOM]["state"]["events"].as_array_mut().unwrap().push(encryption);
        }
        if let Some(features) = self.features.clone().filter(|_| response["next_batch"] == "s1") {
            let said = state("com.beeper.room_features", "wa", features);
            response["rooms"]["join"][ROOM]["state"]["events"].as_array_mut().unwrap().push(said);
        }
        if response["next_batch"] == "s1" {
            for (id, room) in &self.more_rooms {
                response["rooms"]["join"][*id] = room.clone();
            }
            for (id, room) in &self.left_rooms {
                response["rooms"]["leave"][*id] = room.clone();
            }
            let with_data: Vec<String> = self.room_data.lock().unwrap().keys().cloned().collect();
            for id in with_data {
                response["rooms"]["join"][&id]["account_data"] = self.room_data_events(&id);
            }
            response["account_data"] = self.account_data_events();
        }
        (200, response)
    }

    fn account_data_events(&self) -> Value {
        let data = self.account_data.lock().unwrap();
        let events: Vec<Value> = data.iter().map(|(kind, content)| json!({"type": kind, "content": content})).collect();
        json!({"events": events})
    }

    fn room_data_events(&self, room: &str) -> Value {
        let data = self.room_data.lock().unwrap();
        let events: Vec<Value> =
            data[room].iter().map(|(kind, content)| json!({"type": kind, "content": content})).collect();
        json!({"events": events})
    }

    fn set_room_data(&self, room: &str, kind: &str, content: Value) {
        self.room_data.lock().unwrap().entry(room.into()).or_default().insert(kind.into(), content);
        self.room_changes.lock().unwrap().insert(room.into());
    }

    /// The data of a room changed by a request: a tag, or a whole object.
    fn change_room(&self, method: &str, path: &str, body: &str) {
        let (room, rest) = path.split_once("/rooms/").and_then(|(_, rest)| rest.split_once('/')).unwrap();
        let content = serde_json::from_str(body).unwrap_or_default();
        let Some(tag) = rest.strip_prefix("tags/") else {
            return self.set_room_data(room, rest.trim_start_matches("account_data/"), content);
        };
        let mut tags = self.room_data.lock().unwrap().get(room).and_then(|data| data.get("m.tag").cloned());
        let tags = tags.get_or_insert_with(|| json!({"tags": {}}));
        let all = tags["tags"].as_object_mut().unwrap();
        if method == "PUT" { all.insert(tag.into(), content) } else { all.remove(tag) };
        self.set_room_data(room, "m.tag", tags.take());
    }

    fn set_account_data(&self, kind: &str, content: Value) {
        self.account_data.lock().unwrap().insert(kind.to_string(), content);
        *self.changed.lock().unwrap() = true;
    }

    fn file(&self, target: &str) -> Option<Vec<u8>> {
        let id = target.split('?').next()?.split_once("/media/download/")?.1.rsplit('/').next()?;
        self.downloads.lock().unwrap().push(id.to_string());
        self.media.get(id).cloned()
    }

    async fn answer(&self, method: &str, target: &str, body: &str) -> (u16, Value) {
        let path = target.split('?').next().unwrap_or_default();
        let not_found = (404, json!({"errcode": "M_NOT_FOUND", "error": "not here"}));
        if *self.revoked.lock().unwrap() {
            return (401, json!({"errcode": "M_UNKNOWN_TOKEN", "error": "gone", "soft_logout": false}));
        }
        let replies = self.replies.lock().unwrap().clone();
        let asked = |(how, what, ..): &&(_, _, _, _)| *how == method && target.contains(what);
        if let Some((.., status, reply)) = replies.iter().rfind(asked) {
            self.log.lock().unwrap().push(format!("{method} {target} {body}"));
            return (*status, reply.clone());
        }
        match (method, path) {
            (_, "/_matrix/client/versions") => (200, json!({"versions": ["v1.11"]})),
            ("GET", "/_matrix/client/v3/login") => (200, json!({"flows": [{"type": "m.login.password"}]})),
            ("POST", "/_matrix/client/v3/login") => {
                let user = if self.beeper { "@me:beeper.com" } else { "@me:test" };
                (200, json!({"user_id": user, "device_id": "DEV", "access_token": "token"}))
            }
            ("GET", "/_matrix/client/v3/sync") if !target.contains("since=") => self.sync(first_sync()),
            ("GET", "/_matrix/client/v3/sync") if target.contains("since=s1") => self.sync(second_sync()),
            ("GET", "/_matrix/client/v3/sync") => {
                // The SDK skips a response whose token it already has.
                let since = target.split("since=s").nth(1).and_then(|s| s.split('&').next()?.parse::<u32>().ok());
                let since = since.unwrap_or(2);
                let next = format!("s{}", since + 1);
                // A sync that does not wait is answered at once.
                let rounds = if target.contains("timeout=0&") || target.ends_with("timeout=0") { 1 } else { 100 };
                for _ in 0..rounds {
                    if *self.revoked.lock().unwrap() {
                        return (401, json!({"errcode": "M_UNKNOWN_TOKEN", "error": "gone"}));
                    }
                    if std::mem::take(&mut *self.changed.lock().unwrap()) {
                        return (200, json!({"next_batch": next, "account_data": self.account_data_events()}));
                    }
                    let changed = std::mem::take(&mut *self.room_changes.lock().unwrap());
                    if !changed.is_empty() {
                        let rooms = changed.into_iter().map(|room| {
                            let events = self.room_data_events(&room);
                            (room, json!({"account_data": events}))
                        });
                        let rooms: serde_json::Map<String, Value> = rooms.collect();
                        return (200, json!({"next_batch": next, "rooms": {"join": rooms}}));
                    }
                    let rooms = self.rooms.lock().unwrap().pop_front();
                    if let Some(rooms) = rooms {
                        return (200, json!({"next_batch": next, "rooms": rooms}));
                    }
                    let update = self.updates.lock().unwrap().pop();
                    if let Some(rooms) = update {
                        return (200, json!({"next_batch": next, "rooms": {"join": rooms}}));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                (200, json!({"next_batch": format!("s{since}")}))
            }
            ("POST", "/_matrix/client/v3/keys/upload") => {
                (200, json!({"one_time_key_counts": {"signed_curve25519": 50}}))
            }
            (_, path) if *self.keys_down.lock().unwrap() && path.ends_with("/keys/query") => {
                (501, json!({"errcode": "M_UNRECOGNIZED", "error": "not now"}))
            }
            ("GET", path) if *self.keys_down.lock().unwrap() && path.ends_with("/m.secret_storage.default_key") => {
                (501, json!({"errcode": "M_UNRECOGNIZED", "error": "not now"}))
            }
            ("POST", "/_matrix/client/v3/keys/query") => (200, json!({"device_keys": {}})),
            ("GET", "/_matrix/client/v1/media/config") => (200, json!({"m.upload.size": 1000000})),
            ("GET", path) if path.ends_with("/members") => {
                let asked = self.more_rooms.iter().find(|(id, _)| path.contains(&format!("/rooms/{id}/")));
                let first = first_sync()["rooms"]["join"][ROOM].take();
                let (id, room) = asked.map_or((ROOM, &first), |(id, room)| (id, room));
                let mut events = room["state"]["events"].as_array().unwrap().clone();
                events.retain(|event| event["type"] == "m.room.member");
                events.iter_mut().for_each(|event| event["room_id"] = json!(id));
                (200, json!({"chunk": events}))
            }
            ("PUT" | "DELETE", path)
                if path.contains("/rooms/") && ["/tags/", "/account_data/"].iter().any(|kind| path.contains(kind)) =>
            {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                self.change_room(method, path, body);
                (200, json!({}))
            }
            ("PUT", path) if path.contains("/com.beeper.inbox/") => {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                if self.inbox { (200, json!({})) } else { (404, json!({"errcode": "M_UNRECOGNIZED", "error": "no"})) }
            }
            ("PUT", path) if path.contains("/pushrules/") => {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                (200, json!({}))
            }
            ("DELETE", path) if path.contains("/pushrules/") => {
                let mut log = self.log.lock().unwrap();
                let there = log.iter().any(|line| line.starts_with(&format!("PUT {path} ")));
                log.push(format!("{method} {path} {body}"));
                if there { (200, json!({})) } else { not_found }
            }
            (_, path) if path.contains("/account_data/") => {
                let kind = path.rsplit('/').next().unwrap_or_default();
                if method == "PUT" {
                    self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                    self.set_account_data(kind, serde_json::from_str(body).unwrap());
                    return (200, json!({}));
                }
                self.account_data.lock().unwrap().get(kind).map_or(not_found, |content| (200, content.clone()))
            }
            ("GET", path) if path.ends_with("/missing") => not_found,
            ("GET", path) if path.ends_with("/broken") => {
                (502, json!({"errcode": "M_UNKNOWN", "error": "the other server does not answer"}))
            }
            ("GET", path) if path.contains("/media/download/") => (200, json!("stands for the file")),
            ("POST", path) if path.contains("/join") => {
                self.log.lock().unwrap().push(format!("{method} {target} {body}"));
                (200, json!({"room_id": path.split('/').find(|part| part.starts_with('!'))}))
            }
            ("POST", path) if path.contains("/report") => {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                self.unreported.clone().unwrap_or((200, json!({})))
            }
            ("GET", path) if path.contains("/context/") => {
                self.log.lock().unwrap().push(format!("{method} {target} "));
                let id = path.rsplit('/').next().unwrap_or_default();
                self.contexts.get(id).map_or(not_found, |context| (200, context.clone()))
            }
            ("GET", path) if path.contains("/event/") => {
                let id = path.rsplit('/').next().unwrap_or_default();
                self.events.lock().unwrap().get(id).map_or(not_found, |event| (200, event.clone()))
            }
            ("GET", path) if path.ends_with("/timestamp_to_event") => {
                self.log.lock().unwrap().push(format!("{method} {target} "));
                self.dated.clone().unwrap_or(not_found)
            }
            ("GET", path) if path.ends_with("/messages") => {
                let from = target.split("from=").nth(1).and_then(|from| from.split('&').next()).unwrap_or_default();
                self.pages.lock().unwrap().push(from.to_string());
                if target.contains("dir=f") {
                    return self.newer.get(from).map_or(not_found, |page| (200, page.clone()));
                }
                if !from.starts_with(['g', 'o']) {
                    let chunk = [message("$older:test", "@ana:test", 500, "older")];
                    return (200, json!({"start": "p1", "chunk": chunk}));
                }
                if *self.pages_down.lock().unwrap() {
                    return (501, json!({"errcode": "M_UNRECOGNIZED", "error": "not now"}));
                }
                (200, self.page(from))
            }
            ("GET", "/whoami") => match self.whoami.lock().unwrap().clone() {
                Value::Null => (500, json!({"error": "not now"})),
                answer => (200, answer),
            },
            ("POST", path) if path.ends_with("/read_markers") && self.unread.lock().unwrap().is_some() => {
                self.unread.lock().unwrap().clone().unwrap_or(not_found)
            }
            ("PUT", path) if path.contains("/send/") && self.refusal.lock().unwrap().is_some() => {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                self.refusal.lock().unwrap().clone().unwrap_or(not_found)
            }
            ("POST" | "PUT", path) if path.contains("/rooms/") || path.contains("/upload") => {
                self.log.lock().unwrap().push(format!("{method} {path} {body}"));
                let id = if path.contains("/send/") { self.event_ids.lock().unwrap().pop_front() } else { None };
                let file = match self.numbered && path.contains("/upload") {
                    true => format!("mxc://test/file{}", self.uploads.fetch_add(1, Ordering::Relaxed)),
                    false => "mxc://test/file".to_string(),
                };
                (200, json!({"event_id": id.unwrap_or("$sent:test"), "content_uri": file}))
            }
            _ => {
                eprintln!("no answer for {method} {target}");
                not_found
            }
        }
    }

    async fn serve(self: Arc<Self>, mut stream: TcpStream) -> std::io::Result<()> {
        let mut data = Vec::new();
        let mut chunk = [0; 4096];
        let head = loop {
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            let read = stream.read(&mut chunk).await?;
            if read == 0 {
                return Ok(());
            }
            data.extend_from_slice(&chunk[..read]);
        };
        let header = String::from_utf8_lossy(&data[..head]).to_string();
        let field = |wanted: &str| {
            let mut fields = header.lines().filter_map(|line| line.split_once(':'));
            fields.find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.trim())
        };
        let length = field("content-length").and_then(|value| value.parse::<usize>().ok()).unwrap_or(0);
        while data.len() < head + length {
            let read = stream.read(&mut chunk).await?;
            data.extend_from_slice(&chunk[..read]);
        }
        let mut request = header.split(' ');
        let (method, target) = (request.next().unwrap_or_default(), plain(request.next().unwrap_or_default()));
        let target = target.as_str();
        let body = String::from_utf8_lossy(&data[head..head + length]).to_string();
        if target == "/whoami" {
            self.asked.lock().unwrap().push(field("authorization").unwrap_or_default().to_string());
        }
        if let Some(file) = self.file(target) {
            let head = format!("HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len());
            stream.write_all(head.as_bytes()).await?;
            let sent = stream.write_all(&file).await;
            if sent.is_err() {
                self.broken_off.lock().unwrap().push(target.to_string());
            }
            return sent;
        }
        let (status, reply) = self.answer(method, target, &body).await;
        for (path, held) in [("/send/", &self.held), ("/media/config", &self.limits_held)] {
            while target.contains(path) && *held.lock().unwrap() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        if target.contains("/send/") {
            let mut unanswered = self.unanswered.lock().unwrap();
            if *unanswered > 0 {
                *unanswered -= 1;
                return Ok(());
            }
        }
        let reply = reply.to_string();
        let cut = self.cut.lock().unwrap().iter().any(|(how, what)| *how == method && target.contains(what));
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            reply.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&reply.as_bytes()[..if cut { reply.len() / 2 } else { reply.len() }]).await
    }
}

async fn start_server(script: Script) -> (Arc<Script>, String) {
    let script = Arc::new(script);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let serving = script.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serving.clone().serve(stream));
        }
    });
    (script, url)
}

async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..400 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn stored(host: &FakeHost, id: &str) -> Option<Message> {
    host.messages.lock().unwrap().get(id).cloned()
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_session() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(FakeHost { dir: dir.path().to_path_buf(), ..Default::default() });
    let (script, url) = start_server(Script::default()).await;
    let (_input, receiver) = async_channel::unbounded();
    let ctx = LoginContext { host: host.clone(), account: ACCOUNT.into(), flow: 1, input: receiver };
    let start = LoginStart::MatrixPassword { homeserver: url, user: "me".into(), password: "secret".into() };
    let backend = crate::login(ctx, start).await.expect("login");
    backend.connect().await.unwrap();

    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    wait_for("the typing notice", || !host.typists.lock().unwrap().is_empty()).await;
    assert!(host.states.lock().unwrap().contains(&AccountState::Online));
    assert_eq!(*host.typists.lock().unwrap(), vec!["Ana".to_string()]);

    let chat = host.chats.lock().unwrap().get(ROOM).cloned().unwrap();
    assert_eq!(chat.name, "Ana");
    assert_eq!(chat.kind, ChatKind::Direct);
    assert_eq!(chat.network.as_deref(), Some("whatsapp"));
    assert_eq!(chat.unread, 3);

    assert_eq!(stored(&host, "$old:test").unwrap().sender_name, "Ana");
    // Only the message that arrived after the first sync is announced.
    assert_eq!(*host.notified.lock().unwrap(), vec!["$new:test".to_string()]);
    wait_for("the receipt", || stored(&host, "$mine:test").unwrap().status == Delivery::Read).await;
    assert_eq!(stored(&host, "$mine:test").unwrap().reactions.len(), 1);

    assert!(!backend.load_older(ROOM, 20).await.unwrap());
    assert_eq!(stored(&host, "$older:test").unwrap().content, Content::Text { body: "older".into() });

    assert_eq!(backend.send_text(ROOM, "hello", Some("$old:test")).await.unwrap(), "$sent:test");
    let voice = dir.path().join("note.ogg");
    std::fs::write(&voice, b"OggS").unwrap();
    let media = OutgoingMedia {
        kind: MediaKind::Voice,
        path: voice.to_str().unwrap().into(),
        mime: Some("audio/ogg; codecs=opus".into()),
        caption: None,
        duration_ms: Some(1200),
        waveform: vec![0, 100],
        ..Default::default()
    };
    backend.send_media(ROOM, media).await.unwrap();
    backend.mark_read(ROOM).await.unwrap();
    backend.set_typing(ROOM, true).await.unwrap();

    let log = script.log.lock().unwrap().clone();
    let sent: Vec<Value> = log
        .iter()
        .filter(|line| line.contains("/send/m.room.message/"))
        .map(|line| serde_json::from_str(line.splitn(3, ' ').nth(2).unwrap()).unwrap())
        .collect();
    assert_eq!(sent[0]["body"], "hello");
    assert_eq!(sent[0]["m.relates_to"]["m.in_reply_to"]["event_id"], "$old:test");
    assert_eq!(sent[1]["msgtype"], "m.audio");
    assert_eq!(sent[1]["org.matrix.msc3245.voice"], json!({}));
    assert_eq!(sent[1]["org.matrix.msc1767.audio"], json!({"duration": 1200, "waveform": [0, 1024]}));
    assert_eq!(sent[1]["info"]["mimetype"], "audio/ogg; codecs=opus");
    assert!(log.iter().any(|line| line.contains("/read_markers") && line.contains("m.fully_read")), "{log:?}");
    assert!(log.iter().any(|line| line.contains("/typing/")), "{log:?}");

    backend.disconnect().await;
    assert_eq!(host.states.lock().unwrap().last(), Some(&AccountState::Offline));
    drop(backend);

    // Resume from what the login stored, and lose the session.
    let restored = crate::restore(host.clone(), ACCOUNT).await.expect("restore");
    host.states.lock().unwrap().clear();
    restored.connect().await.unwrap();
    wait_for("the restored session", || host.states.lock().unwrap().contains(&AccountState::Online)).await;
    assert_eq!(host.notified.lock().unwrap().len(), 1);
    *script.revoked.lock().unwrap() = true;
    wait_for("the end of the session", || host.states.lock().unwrap().contains(&AccountState::NeedsLogin)).await;
    restored.logout().await.unwrap();
}

/// Receives a sticker, sends another and returns the requests and its data.
async fn exchange_stickers(encrypted: bool) -> (Vec<String>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(FakeHost { dir: dir.path().to_path_buf(), ..Default::default() });
    let (script, url) = start_server(Script { encrypted, ..Default::default() }).await;
    let (_input, receiver) = async_channel::unbounded();
    let ctx = LoginContext { host: host.clone(), account: ACCOUNT.into(), flow: 1, input: receiver };
    let start = LoginStart::MatrixPassword { homeserver: url, user: "me".into(), password: "secret".into() };
    let backend = crate::login(ctx, start).await.expect("login");
    backend.connect().await.unwrap();
    wait_for("the received sticker", || stored(&host, "$sticker:test").is_some()).await;

    let Content::Media(received) = stored(&host, "$sticker:test").unwrap().content else { panic!("no media") };
    assert_eq!((received.kind, received.mime.as_str()), (MediaKind::Sticker, "image/png"));
    let path = backend.fetch_media(ROOM, "$sticker:test").await.unwrap();
    assert!(path.ends_with(".png") && std::path::Path::new(&path).exists(), "{path}");

    let data = crate::media::tests::webp_file(false, 512, 512);
    let file = dir.path().join("abc.webp");
    std::fs::write(&file, &data).unwrap();
    let media = OutgoingMedia {
        kind: MediaKind::Sticker,
        path: file.to_str().unwrap().into(),
        mime: None,
        caption: None,
        duration_ms: None,
        waveform: vec![],
        ..Default::default()
    };
    assert_eq!(backend.send_media(ROOM, media).await.unwrap(), "$sent:test");
    backend.disconnect().await;
    let log = script.log.lock().unwrap().clone();
    (log, data)
}

#[tokio::test(flavor = "multi_thread")]
async fn stickers_are_sent_as_stickers() {
    let (log, data) = exchange_stickers(false).await;
    let sent = log.iter().find(|line| line.contains("/send/m.sticker/")).expect("a sticker event");
    let content: Value = serde_json::from_str(sent.splitn(3, ' ').nth(2).unwrap()).unwrap();
    assert_eq!(content["url"], "mxc://test/file");
    assert_eq!(content["info"]["mimetype"], "image/webp");
    let uploaded = String::from_utf8_lossy(&data);
    assert!(log.iter().any(|line| line.contains("/upload") && line.contains(&*uploaded)));
}

#[tokio::test(flavor = "multi_thread")]
async fn stickers_are_encrypted_in_encrypted_rooms() {
    let (log, _) = exchange_stickers(true).await;
    assert!(log.iter().any(|line| line.contains("/send/m.room.encrypted/")), "{log:?}");
    assert!(!log.iter().any(|line| line.contains("/send/m.sticker/")), "{log:?}");
    let upload = log.iter().find(|line| line.contains("/upload")).expect("an upload");
    assert!(!upload.contains("WEBP"), "the file was uploaded in the clear");
}

/// A room with nothing but image packs, given as `(type, key, content)`.
fn pack_room(space: bool, members: u32, packs: &[(&str, &str, Value)]) -> Value {
    let mut create = json!({"creator": "@bot:test", "room_version": "10"});
    if space {
        create["type"] = json!("m.space");
    }
    let mut events = vec![state("m.room.create", "", create), state("m.room.name", "", json!({"name": "Pack room"}))];
    events.extend(packs.iter().enumerate().map(|(i, (kind, key, content))| {
        let mut event = state(kind, key, content.clone());
        event["event_id"] = json!(format!("$pack{i}:test"));
        event
    }));
    json!({"state": {"events": events}, "summary": {"m.joined_member_count": members},
        "timeline": {"limited": false, "events": []}})
}

fn png(side: u8) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    data.extend([0, 0, 0, side, 0, 0, 0, side, 8, 6, 0, 0, 0]);
    data
}

struct Session {
    dir: tempfile::TempDir,
    host: Arc<FakeHost>,
    script: Arc<Script>,
    backend: BackendRef,
}

async fn start_session(script: Script) -> Session {
    start_session_with(script, Settings::default()).await
}

async fn start_session_with(script: Script, settings: Settings) -> Session {
    let dir = tempfile::tempdir().unwrap();
    let settings = Mutex::new(settings);
    let host = Arc::new(FakeHost { dir: dir.path().to_path_buf(), settings, ..Default::default() });
    let (script, url) = start_server(script).await;
    let (_input, receiver) = async_channel::unbounded();
    let ctx = LoginContext { host: host.clone(), account: ACCOUNT.into(), flow: 1, input: receiver };
    let start = LoginStart::MatrixPassword { homeserver: url, user: "me".into(), password: "secret".into() };
    let backend = crate::login(ctx, start).await.expect("login");
    backend.connect().await.unwrap();
    Session { dir, host, script, backend }
}

/// Stops the program and starts it again with what it stored.
async fn restart(host: &Arc<FakeHost>, backend: BackendRef) -> BackendRef {
    backend.disconnect().await;
    drop(backend);
    host.states.lock().unwrap().clear();
    let restored = crate::restore(host.clone(), ACCOUNT).await.expect("restore");
    restored.connect().await.unwrap();
    restored
}

fn links(host: &FakeHost) -> crate::links::Links {
    crate::links::Links::open(&host.data_dir(ACCOUNT).join("links.db")).unwrap()
}

fn hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn packs_are_imported_once() {
    let image = |id: &str| json!({"url": format!("mxc://test/{id}")});
    let bridged = json!({"display_name": "Frogs", "fi.mau.bridged_pack": {"network": "whatsapp", "url": "u"}});
    let own = json!({"images": {
        "one": image("own"), "same": image("copy"), "gone": image("missing"), "text": image("text"),
        "smile": {"url": "mxc://test/smile", "usage": ["emoticon"]},
    }});
    let script = Script {
        more_rooms: vec![
            (
                "!packs:test",
                pack_room(
                    false,
                    9,
                    &[
                        (
                            "im.ponies.room_emotes",
                            "cats",
                            json!({"images": {"a": image("cat")}, "pack": {"display_name": "Cats"}}),
                        ),
                        ("m.room.image_pack", "dogs", json!({"images": {"a": image("dog")}})),
                        ("im.ponies.room_emotes", "off", json!({"images": {"a": image("off")}})),
                    ],
                ),
            ),
            (
                "!space:test",
                pack_room(
                    true,
                    2,
                    &[
                        ("m.room.image_pack", "u", json!({"images": {"a": image("frog")}, "pack": bridged})),
                        ("m.room.image_pack", "v", json!({"images": {"a": image("plain")}})),
                    ],
                ),
            ),
            (
                "!shared:test",
                pack_room(
                    true,
                    50,
                    &[("m.room.image_pack", "u", json!({"images": {"a": image("other")}, "pack": bridged}))],
                ),
            ),
        ],
        media: HashMap::from([
            ("own", png(1)),
            ("copy", png(1)),
            ("text", b"no image".to_vec()),
            ("cat", png(2)),
            ("dog", png(3)),
            ("frog", crate::media::tests::webp_file(true, 512, 512)),
        ]),
        ..Default::default()
    };
    script.set_account_data("im.ponies.user_emotes", own);
    script.set_account_data(
        "im.ponies.emote_rooms",
        json!({"rooms": {"!packs:test": {"cats": {}}, "!no:test": {"": {}}}}),
    );
    script.set_account_data("m.image_pack.rooms", json!({"rooms": {"!packs:test": {"cats": {}, "dogs": {}}}}));
    *script.changed.lock().unwrap() = false;
    let Session { dir, host, script, backend } = start_session(script).await;

    let packs = || {
        let mut packs: Vec<_> = host.stickers.lock().unwrap().iter().map(|s| s.1.pack.clone().unwrap()).collect();
        packs.sort();
        packs
    };
    let keywords = |data: &[u8]| -> Vec<Vec<String>> {
        let stickers = host.stickers.lock().unwrap();
        stickers.iter().filter(|s| s.0 == data).map(|s| s.1.keywords.clone()).collect()
    };
    // The copy comes with a name of its own.
    wait_for("the packs", || packs().len() >= 5).await;
    assert_eq!(packs(), ["Cats", "Frogs", "Matrix", "Matrix", "Pack room"]);
    assert_eq!(keywords(&png(1)), [["one"], ["same"]]);
    assert_eq!(keywords(&png(2)), [["a"]]);
    wait_for("the end of the sync", || stored(&host, "$new:test").is_some()).await;

    // Another change to the pack, then another start: only what is new and the
    // file the server refused are asked for.
    let count = |id: &str| script.downloads.lock().unwrap().iter().filter(|d| *d == id).count();
    let mut own = script.account_data.lock().unwrap()["im.ponies.user_emotes"].clone();
    own["images"]["more"] = image("late");
    own["images"]["one"]["body"] = json!("Hello");
    script.set_account_data("im.ponies.user_emotes", own);
    wait_for("the new sticker", || count("late") == 1).await;
    wait_for("the new keyword", || keywords(&png(1)).len() == 3).await;
    assert_eq!(keywords(&png(1))[2], ["one", "Hello"]);
    backend.disconnect().await;
    drop(backend);
    let refusals = count("missing");
    let restored = crate::restore(host.clone(), ACCOUNT).await.expect("restore");
    restored.connect().await.unwrap();
    wait_for("another attempt", || count("missing") > refusals).await;
    restored.disconnect().await;
    assert_eq!(count("own"), 2);
    for id in ["copy", "cat", "dog", "frog", "text"] {
        assert_eq!(count(id), 1, "{id}");
    }
    for id in ["smile", "off", "plain", "other"] {
        assert_eq!(count(id), 0, "{id}");
    }
    assert_eq!(packs().len(), 6);
    let left = std::fs::read_dir(dir.path().join("media")).unwrap().flatten();
    assert_eq!(left.filter(|f| f.file_name().to_string_lossy().starts_with("pack-")).count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn favourites_go_to_the_own_pack() {
    let original = json!({"images": {"mine": {"url": "mxc://test/mine", "extra": {"a": 1}}},
        "pack": {"display_name": "Me", "attribution": "x"}, "org.example": [1, 2]});
    let script = Script { media: HashMap::from([("mine", png(1))]), ..Default::default() };
    script.set_account_data("im.ponies.user_emotes", original.clone());
    *script.changed.lock().unwrap() = false;
    let Session { dir, host, script, backend } = start_session(script).await;
    wait_for("the pack", || host.stickers.lock().unwrap().len() == 1).await;
    wait_for("the end of the sync", || stored(&host, "$new:test").is_some()).await;

    let data = crate::media::tests::webp_file(false, 512, 512);
    let file = dir.path().join("a.webp");
    std::fs::write(&file, &data).unwrap();
    let code = format!("sticker-{}", &hex(&data)[..16]);
    let pack = || script.account_data.lock().unwrap()["im.ponies.user_emotes"].clone();
    let requests = |what: &str| script.log.lock().unwrap().iter().filter(|line| line.contains(what)).count();

    backend.sticker_favorite(&file, true).await.unwrap();
    backend.sticker_favorite(&file, true).await.unwrap();
    let entry = pack()["images"][&code].clone();
    assert_eq!(entry["url"], "mxc://test/file");
    assert_eq!(entry["usage"], json!(["sticker"]));
    assert_eq!((&entry["info"]["w"], &entry["info"]["mimetype"]), (&json!(512), &json!("image/webp")));
    // Each change is written under both names of the pack.
    assert_eq!((requests("/media/"), requests("/account_data/")), (1, 2));

    backend.sticker_favorite(&file, false).await.unwrap();
    assert_eq!(pack(), original);
    backend.sticker_favorite(&file, false).await.unwrap();
    assert_eq!(requests("/account_data/"), 4);

    // The file is on the server already.
    backend.sticker_favorite(&file, true).await.unwrap();
    assert_eq!((requests("/media/"), requests("/account_data/")), (1, 6));
    // A sticker that another client put there is not touched.
    let mine = dir.path().join("mine.png");
    std::fs::write(&mine, png(1)).unwrap();
    backend.sticker_favorite(&mine, true).await.unwrap();
    backend.sticker_favorite(&mine, false).await.unwrap();
    assert_eq!(requests("/account_data/"), 6);

    // Another client removes the favourite, once this one has seen it.
    wait_for("the echo", || !*script.changed.lock().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    script.set_account_data("im.ponies.user_emotes", original);
    wait_for("the removal", || *host.unstarred.lock().unwrap() == [hex(&data)]).await;
    assert_eq!(host.stickers.lock().unwrap().len(), 1);
    backend.disconnect().await;
}

/// The same account in this program on two devices.
#[tokio::test(flavor = "multi_thread")]
async fn favourites_reach_other_devices() {
    let data = crate::media::tests::webp_file(false, 512, 512);
    let script = Script { media: HashMap::from([("star", data.clone())]), ..Default::default() };
    let code = format!("sticker-{}", &hex(&data)[..16]);
    script.set_account_data("im.ponies.user_emotes", json!({"images": {code: {"url": "mxc://test/star"}}}));
    let Session { dir: _dir, host, script, backend } = start_session(script).await;
    let (pack, pack_id) = (Some("Matrix".into()), Some("matrix:user".into()));
    let info = StickerInfo { favorite: true, pack, pack_id, ..Default::default() };
    wait_for("the favourite", || *host.stickers.lock().unwrap() == [(data.clone(), info.clone())]).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    script.set_account_data("im.ponies.user_emotes", json!({"images": {}}));
    wait_for("the removal", || *host.unstarred.lock().unwrap() == [hex(&data)]).await;
    assert_eq!(script.downloads.lock().unwrap().len(), 1);
    backend.disconnect().await;
}

/// The case of a server that sends no unread counts.
#[tokio::test(flavor = "multi_thread")]
async fn counts_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(FakeHost { dir: dir.path().to_path_buf(), ..Default::default() });
    let (_script, url) = start_server(Script { uncounted: true, ..Default::default() }).await;
    let (_input, receiver) = async_channel::unbounded();
    let ctx = LoginContext { host: host.clone(), account: ACCOUNT.into(), flow: 1, input: receiver };
    let start = LoginStart::MatrixPassword { homeserver: url, user: "me".into(), password: "secret".into() };
    let backend = crate::login(ctx, start).await.expect("login");
    backend.connect().await.unwrap();
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    assert_eq!(host.chats.lock().unwrap().get(ROOM).unwrap().unread, 1);
    assert_eq!(*host.notified.lock().unwrap(), vec!["$new:test".to_string()]);
    backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_needs_no_network() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(FakeHost { dir: dir.path().to_path_buf(), ..Default::default() });
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    assert!(crate::restore(host.clone(), ACCOUNT).await.is_err());
    // Nothing listens there.
    let session = r#"{"homeserver":"http://127.0.0.1:9/","user_id":"@me:test","device_id":"D","access_token":"t"}"#;
    host.secrets.lock().unwrap().insert("session".into(), session.into());
    host.secrets.lock().unwrap().insert("store-passphrase".into(), "p".into());
    let backend = crate::restore(host.clone(), ACCOUNT).await.expect("restore");
    backend.connect().await.unwrap();
    let failed = |state: &AccountState| matches!(state, AccountState::Error { .. });
    wait_for("the error state", || host.states.lock().unwrap().iter().any(failed)).await;
    backend.disconnect().await;
}

/// The account read the chat on another device, up to its newest message.
#[tokio::test(flavor = "multi_thread")]
async fn the_newest_own_receipt_counts() {
    let script = Script { uncounted: true, read_elsewhere: true, ..Default::default() };
    let Session { dir: _dir, host, script: _script, backend } = start_session(script).await;
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    wait_for("the receipts", || stored(&host, "$mine:test").unwrap().status == Delivery::Read).await;
    assert_eq!(host.chats.lock().unwrap().get(ROOM).unwrap().unread, 0);
    assert!(host.notified.lock().unwrap().is_empty());
    backend.disconnect().await;
}

/// A long absence: the sync leaves out more than a few pages, the server
/// fails in between and the program is restarted before the hole is filled.
#[tokio::test(flavor = "multi_thread")]
async fn holes_are_filled_to_the_end() {
    const HOLE: usize = 330;
    let script = Script { hole: HOLE, pages_down: Mutex::new(true), ..Default::default() };
    let Session { dir: _dir, host, script, backend } = start_session(script).await;
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    script.updates.lock().unwrap().push(limited_sync());
    wait_for("the message after the hole", || stored(&host, "$after:test").is_some()).await;
    let asked = || script.pages.lock().unwrap().len();
    wait_for("a second attempt", || asked() >= 2).await;
    let links = links(&host);
    let [gap] = &links.gaps()[..] else { panic!("no hole is recorded") };
    assert_eq!((gap.chat.as_str(), gap.since, gap.head.as_str()), (ROOM, 3000, "$after:test"));

    let before = asked();
    let restored = restart(&host, backend).await;
    wait_for("an attempt after the restart", || asked() > before).await;
    assert_eq!(links.gaps().len(), 1);
    *script.pages_down.lock().unwrap() = false;
    wait_for("the oldest message of the hole", || stored(&host, "$h0:test").is_some()).await;
    assert!((0..HOLE).all(|i| stored(&host, &format!("$h{i}:test")).is_some()));
    wait_for("the end of the hole", || links.gaps().is_empty()).await;
    restored.disconnect().await;

    // A page at a time, up to the messages stored before the hole and no further.
    let pages = script.pages.lock().unwrap().clone();
    let failed = pages.iter().take_while(|from| *from == "g0").count() - 1;
    assert!(failed >= 3, "{pages:?}");
    assert_eq!(pages[failed..], ["g0", "g1", "g2", "g3", "g4", "g5", "g6"]);
    // What the hole held is history.
    assert_eq!(*host.notified.lock().unwrap(), ["$new:test", "$after:test"]);
}

/// The page that reaches the stored messages was read by something else, as
/// a visit to the chat does: the history before them is not the hole.
#[tokio::test(flavor = "multi_thread")]
async fn a_hole_does_not_lead_into_older_history() {
    let script = Script { hole: 30, endless: true, ..Default::default() };
    let Session { dir: _dir, host, script, backend } = start_session(script).await;
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    script.updates.lock().unwrap().push(limited_sync());
    wait_for("the oldest message of the hole", || stored(&host, "$h0:test").is_some()).await;
    let links = links(&host);
    wait_for("the end of the hole", || links.gaps().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    backend.disconnect().await;
    assert_eq!(*script.pages.lock().unwrap(), ["g0", "o0"]);
}

/// The program ended after the SDK stored a sync response and before the
/// daemon had its events.
#[tokio::test(flavor = "multi_thread")]
async fn a_sync_cut_short_is_taken_up() {
    let script = Script { uncounted: true, ..Default::default() };
    let Session { dir: _dir, host, script: _script, backend } = start_session(script).await;
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    wait_for("the reaction", || stored(&host, "$mine:test").unwrap().reactions.len() == 1).await;
    let online = || host.states.lock().unwrap().contains(&AccountState::Online);
    let processed = || links(&host).note(crate::sync::PROCESSED);

    // A message the daemon lost some other way is not looked for at each start.
    host.messages.lock().unwrap().remove("$new:test");
    let restored = restart(&host, backend).await;
    wait_for("the second run", online).await;
    assert_eq!(processed().as_deref(), Some("s2"));
    assert!(stored(&host, "$new:test").is_none());
    restored.disconnect().await;

    // As a stop in the middle of the second response leaves things.
    host.messages.lock().unwrap().remove("$sticker:test");
    host.chats.lock().unwrap().get_mut(ROOM).unwrap().unread = 0;
    host.notified.lock().unwrap().clear();
    links(&host).set_note(crate::sync::PROCESSED, "s1");
    let restored = restart(&host, restored).await;
    wait_for("the third run", online).await;
    assert_eq!(stored(&host, "$new:test").unwrap().content, Content::Text { body: "new".into() });
    assert!(stored(&host, "$sticker:test").is_some());
    assert_eq!(stored(&host, "$mine:test").unwrap().reactions.len(), 1);
    assert_eq!(host.chats.lock().unwrap().get(ROOM).unwrap().unread, 1);
    // They are old by now.
    assert!(host.notified.lock().unwrap().is_empty());
    assert_eq!(processed().as_deref(), Some("s2"));
    assert!(links(&host).gaps().is_empty());
    restored.disconnect().await;
}

/// One file the server cannot provide does not keep the next ones out.
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_sticker_does_not_stop_the_rest() {
    let image = |id: &str| json!({"url": format!("mxc://test/{id}")});
    let own = json!({"images": {"a": image("broken"), "b": {"url": "mxc://test"}, "c": image("fine")}});
    let script = Script { media: HashMap::from([("fine", png(1))]), ..Default::default() };
    script.set_account_data("im.ponies.user_emotes", own);
    *script.changed.lock().unwrap() = false;
    let Session { dir: _dir, host, script, backend } = start_session(script).await;
    wait_for("the sticker after the failing one", || host.stickers.lock().unwrap().len() == 1).await;
    assert_eq!(host.stickers.lock().unwrap()[0].0, png(1));
    wait_for("the end of the sync", || stored(&host, "$new:test").is_some()).await;
    backend.disconnect().await;
    let downloads = script.downloads.lock().unwrap().clone();
    assert!(downloads.iter().any(|id| id == "broken"), "{downloads:?}");
    assert_eq!(downloads.iter().filter(|id| *id == "fine").count(), 1);
    // The address that names no file is not asked for.
    assert!(downloads.iter().all(|id| id == "broken" || id == "fine"), "{downloads:?}");
}

/// What the sticker sync keeps on the account is no favourite, and each of
/// the two goes without the other.
#[tokio::test(flavor = "multi_thread")]
async fn copies_are_kept_apart_from_favourites() {
    let other = format!("mirror-{}", &hex(&png(2))[..16]);
    let original = json!({"images": {"mine": {"url": "mxc://test/mine"}, &other: {"url": "mxc://test/copy"}}});
    let script = Script { media: HashMap::from([("mine", png(1)), ("copy", png(2))]), ..Default::default() };
    script.set_account_data("im.ponies.user_emotes", original.clone());
    *script.changed.lock().unwrap() = false;
    let Session { dir, host, script, backend } = start_session(script).await;
    // The copy another device made comes as a sticker of the account.
    wait_for("the pack", || host.stickers.lock().unwrap().len() == 2).await;
    let (pack, pack_id) = (Some("Matrix".into()), Some("matrix:user".into()));
    let copy = StickerInfo { favorite: false, pack, pack_id, position: 1, ..Default::default() };
    assert!(host.stickers.lock().unwrap().contains(&(png(2), copy)));
    assert!(host.stickers.lock().unwrap().iter().all(|sticker| !sticker.1.favorite));
    wait_for("the end of the sync", || stored(&host, "$new:test").is_some()).await;

    let data = crate::media::tests::webp_file(false, 512, 512);
    let file = dir.path().join("a.webp");
    std::fs::write(&file, &data).unwrap();
    let (star, mirror) = (format!("sticker-{}", &hex(&data)[..16]), format!("mirror-{}", &hex(&data)[..16]));
    let pack = || script.account_data.lock().unwrap()["im.ponies.user_emotes"].clone();
    let names = || -> Vec<String> { pack()["images"].as_object().unwrap().keys().cloned().collect() };
    let has = |name: &String| names().contains(name);
    let requests = |what: &str| script.log.lock().unwrap().iter().filter(|line| line.contains(what)).count();

    backend.mirror_sticker(&file, &[]).await.unwrap();
    backend.mirror_sticker(&file, &[]).await.unwrap();
    assert!(has(&mirror) && !has(&star), "{:?}", names());
    assert_eq!(pack()["images"][&mirror]["url"], "mxc://test/file");
    assert_eq!(pack()["images"][&mirror]["usage"], json!(["sticker"]));
    // One for the copy that is carried over to the newer name, and one for each
    // name from then on.
    assert_eq!((requests("/media/"), requests("/account_data/")), (1, 3));

    // The favourite is another entry for the same file.
    backend.sticker_favorite(&file, true).await.unwrap();
    assert!(has(&mirror) && has(&star), "{:?}", names());
    assert_eq!(pack()["images"][&star]["url"], "mxc://test/file");
    assert_eq!((requests("/media/"), requests("/account_data/")), (1, 5));
    backend.sticker_favorite(&file, false).await.unwrap();
    assert!(has(&mirror) && !has(&star), "{:?}", names());

    backend.sticker_favorite(&file, true).await.unwrap();
    backend.unmirror_sticker(&file).await.unwrap();
    backend.unmirror_sticker(&file).await.unwrap();
    assert!(!has(&mirror) && has(&star), "{:?}", names());
    assert_eq!((requests("/media/"), requests("/account_data/")), (1, 11));
    backend.sticker_favorite(&file, false).await.unwrap();
    assert_eq!(pack(), original);

    // None of it told the library to drop a favourite or brought a file back.
    wait_for("the echo", || !*script.changed.lock().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(host.unstarred.lock().unwrap().is_empty());
    assert_eq!(host.stickers.lock().unwrap().len(), 2);
    backend.disconnect().await;
}

/// A sync with nothing but these events in the room.
fn arrival(events: Value) -> Value {
    json!({ROOM: {"timeline": {"limited": false, "events": events}}})
}

fn picture(id: &str, file: &str) -> Value {
    json!({"type": "m.room.message", "event_id": id, "sender": "@ana:test", "origin_server_ts": 4000,
        "content": {"msgtype": "m.image", "body": "a.png", "url": format!("mxc://test/{file}"),
            "info": {"mimetype": "image/png"}}})
}

impl Session {
    /// Writes a file and sends it. Returns the content of the event.
    async fn send_file(&self, chat: &str, name: &str, data: &[u8], media: OutgoingMedia) -> Value {
        let path = self.dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        self.script.log.lock().unwrap().clear();
        let media = OutgoingMedia { path: path.to_str().unwrap().into(), ..media };
        assert_eq!(self.backend.send_media(chat, media).await.unwrap(), "$sent:test");
        let log = self.script.log.lock().unwrap().clone();
        let sent = log.iter().find(|line| line.contains("/send/")).expect("an event");
        serde_json::from_str(sent.splitn(3, ' ').nth(2).unwrap()).unwrap()
    }

    /// Progress reported for a message.
    fn progress(&self, message: &str) -> Vec<(u64, Option<u64>)> {
        let progress = self.host.progress.lock().unwrap();
        progress.iter().filter(|seen| seen.0 == message).map(|seen| (seen.1, seen.2)).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn voice_note_event_has_the_bridge_fields() {
    let script = Script { more_rooms: vec![("!plain:test", pack_room(false, 2, &[]))], ..Default::default() };
    let session = start_session(script).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    let voice = || OutgoingMedia { kind: MediaKind::Voice, duration_ms: Some(700), ..Default::default() };

    let sent = session.send_file(ROOM, "recording.tmp", b"OggS", voice()).await;
    assert_eq!(sent["msgtype"], "m.audio");
    assert_eq!(sent["org.matrix.msc3245.voice"], json!({}));
    assert_eq!(sent["info"]["mimetype"], "audio/ogg; codecs=opus");
    assert_eq!(sent["info"]["duration"], 1000);
    assert_eq!(sent["org.matrix.msc1767.audio"]["duration"], 1000);
    let bars = sent["org.matrix.msc1767.audio"]["waveform"].as_array().unwrap();
    assert!(bars.len() == 32 && bars.iter().all(Value::is_u64), "{bars:?}");
    assert_eq!(sent["body"], "voice.ogg");
    let log = session.script.log.lock().unwrap().clone();
    assert!(log.iter().any(|line| line.contains("/upload") && line.ends_with("OggS")), "{log:?}");

    // No bridge takes it further from here.
    let sent = session.send_file("!plain:test", "note.ogg", b"OggS", voice()).await;
    assert_eq!(sent["org.matrix.msc3245.voice"], json!({}));
    assert_eq!(sent["info"]["mimetype"], "audio/ogg");
    assert_eq!(sent["info"]["duration"], 700);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_media_is_reported_as_gone() {
    let session = start_session(Script::default()).await;
    let events = json!([picture("$gone:test", "missing"), picture("$later:test", "broken")]);
    session.script.updates.lock().unwrap().push(arrival(events));
    wait_for("the pictures", || stored(&session.host, "$later:test").is_some()).await;

    let error = session.backend.fetch_media(ROOM, "$gone:test").await.unwrap_err();
    assert!(error.downcast_ref::<MediaGone>().is_some(), "{error:?}");
    // The server may have the file and be unable to give it now.
    let error = session.backend.fetch_media(ROOM, "$later:test").await.unwrap_err();
    assert!(error.downcast_ref::<MediaGone>().is_none(), "{error:?}");
    // Nor has a message that the server does not know lost only its file.
    let photo = stored(&session.host, "$gone:test").unwrap();
    session.host.upsert_message(Message { id: "$lost:test".into(), ..photo }, false);
    let error = session.backend.fetch_media(ROOM, "$lost:test").await.unwrap_err();
    assert_eq!(error.to_string(), "could not find the message on the server");
    assert!(error.downcast_ref::<MediaGone>().is_none(), "{error:?}");
    // What the server answered instead is not a part of the file.
    for id in ["$gone:test", "$later:test"] {
        let seen = session.progress(id);
        assert!(seen.iter().all(|(done, total)| *total != Some(*done)), "{seen:?}");
    }
    session.backend.disconnect().await;
    let left = std::fs::read_dir(session.dir.path().join("media")).into_iter().flatten().flatten();
    let left: Vec<String> = left.map(|file| file.file_name().to_string_lossy().into()).collect();
    assert!(!left.iter().any(|name| name.ends_with(".part")), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn transfers_tell_their_progress() {
    let data = vec![7; 300_000];
    let session = start_session(Script { media: HashMap::from([("photo", data.clone())]), ..Default::default() }).await;
    session.script.updates.lock().unwrap().push(arrival(json!([picture("$photo:test", "photo")])));
    wait_for("the picture", || stored(&session.host, "$photo:test").is_some()).await;

    // Both at once, as when two requests meet: neither spoils the file.
    let (one, two) = tokio::join!(
        session.backend.fetch_media(ROOM, "$photo:test"),
        session.backend.fetch_media(ROOM, "$photo:test")
    );
    assert_eq!(one.as_ref().unwrap(), &two.unwrap());
    assert_eq!(std::fs::read(one.unwrap()).unwrap(), data);
    let size = data.len() as u64;
    let seen = session.progress("$photo:test");
    assert_eq!(seen.last(), Some(&(size, Some(size))));
    assert!(seen.iter().all(|(done, total)| total.is_none_or(|total| *done <= total)), "{seen:?}");

    // What is sent has no id of the network yet.
    let file = OutgoingMedia { kind: MediaKind::File, local_id: Some("local-1".into()), ..Default::default() };
    let sent = session.send_file(ROOM, "a.png", &data, file).await;
    assert_eq!((&sent["msgtype"], &sent["body"]), (&json!("m.file"), &json!("a.png")));
    let seen = session.progress("local-1");
    assert_eq!(seen.last(), Some(&(size, Some(size))));
    assert!(seen.is_sorted() && seen.iter().all(|(_, total)| *total == Some(size)), "{seen:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_is_carried_on_media() {
    let session = start_session(Script::default()).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    let answer = |kind| OutgoingMedia { kind, reply_to: Some("$old:test".into()), ..Default::default() };
    let sent = session.send_file(ROOM, "a.png", &png(9), answer(MediaKind::Image)).await;
    assert_eq!(sent["msgtype"], "m.image");
    assert_eq!(sent["m.relates_to"]["m.in_reply_to"]["event_id"], "$old:test");
    let data = crate::media::tests::webp_file(false, 512, 512);
    let sent = session.send_file(ROOM, "a.webp", &data, answer(MediaKind::Sticker)).await;
    assert_eq!(sent["m.relates_to"]["m.in_reply_to"]["event_id"], "$old:test");
    assert!(session.script.log.lock().unwrap().iter().any(|line| line.contains("/send/m.sticker/")));
    let plain = OutgoingMedia { kind: MediaKind::Image, ..Default::default() };
    let sent = session.send_file(ROOM, "a.png", &png(9), plain).await;
    assert!(sent.get("m.relates_to").is_none(), "{sent}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn own_messages_are_edited_and_deleted() {
    let session = start_session(Script { features: Some(lasting()), ..Default::default() }).await;
    let (host, script, backend) = (&session.host, &session.script, &session.backend);
    wait_for("the live message", || stored(host, "$new:test").is_some()).await;
    let features = backend.features();
    assert!(features.edit && features.delete && features.reply_media && features.upload_progress);
    assert!(features.download_progress && features.copies_apart && !features.played && !features.recording);

    assert!(backend.edit_text(ROOM, "$old:test", "not mine").await.is_err());
    assert!(backend.edit_text(ROOM, "$sticker:test", "no text").await.is_err());
    assert!(!script.log.lock().unwrap().iter().any(|line| line.contains("/send/")));
    backend.edit_text(ROOM, "$mine:test", "better").await.unwrap();
    let log = script.log.lock().unwrap().clone();
    let sent = log.iter().find(|line| line.contains("/send/m.room.message/")).expect("an edit");
    let sent: Value = serde_json::from_str(sent.splitn(3, ' ').nth(2).unwrap()).unwrap();
    assert_eq!(sent["m.new_content"]["body"], "better");
    assert_eq!(sent["m.relates_to"], json!({"rel_type": "m.replace", "event_id": "$mine:test"}));
    let text = |id: &str| stored(host, id).map(|message| (message.content, message.edited));
    let edited = |body: &str| Some((Content::Text { body: body.into() }, true));
    assert_eq!(text("$mine:test"), edited("better"));

    // The server's copy changes nothing, and a later edit made elsewhere holds
    // whatever the clock of this device says.
    let echo = |id: &str, ts: i64, body: &str| {
        let mut event = message(id, "@me:test", ts, &format!("* {body}"));
        event["content"]["m.new_content"] = json!({"msgtype": "m.text", "body": body});
        event["content"]["m.relates_to"] = json!({"rel_type": "m.replace", "event_id": "$mine:test"});
        event
    };
    script.updates.lock().unwrap().push(arrival(json!([echo("$sent:test", 5000, "better")])));
    wait_for("the echo", || links(host).edit(ROOM, "$mine:test", "@me:test").is_some()).await;
    assert_eq!(text("$mine:test"), edited("better"));
    script.updates.lock().unwrap().push(arrival(json!([echo("$other:test", 6000, "best")])));
    wait_for("the other edit", || text("$mine:test") == edited("best")).await;

    backend.delete_message(ROOM, "$mine:test").await.unwrap();
    let log = script.log.lock().unwrap().clone();
    assert!(log.iter().any(|line| line.contains("/redact/") && line.contains("mine:test")), "{log:?}");
    assert_eq!(text("$mine:test"), Some((Content::Deleted, false)));
    assert!(stored(host, "$mine:test").unwrap().reactions.is_empty());
    session.backend.disconnect().await;
}

/// Places, emotes and polls are shown as text, but an edit would turn them into
/// plain text for everybody.
#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_sent_as_text_is_edited() {
    let session = start_session(Script { features: Some(lasting()), ..Default::default() }).await;
    let (host, script, backend) = (&session.host, &session.script, &session.backend);
    let own = |id: &str, kind: &str, content: Value| {
        json!({"type": kind, "event_id": id, "sender": "@me:test", "origin_server_ts": 4000, "content": content})
    };
    let place = json!({"msgtype": "m.location", "body": "Home", "geo_uri": "geo:1,2"});
    let question = json!({"question": {"org.matrix.msc1767.text": "Tea?"}, "kind": "org.matrix.msc3381.poll.disclosed",
        "answers": [{"id": "1", "org.matrix.msc1767.text": "Yes"}]});
    script.updates.lock().unwrap().push(arrival(json!([
        own("$place:test", "m.room.message", place),
        own("$emote:test", "m.room.message", json!({"msgtype": "m.emote", "body": "waves"})),
        own("$poll:test", "org.matrix.msc3381.poll.start", json!({"org.matrix.msc3381.poll.start": question})),
        own("$notice:test", "m.room.message", json!({"msgtype": "m.notice", "body": "note"})),
    ])));
    wait_for("the messages", || stored(host, "$notice:test").is_some()).await;

    for id in ["$place:test", "$emote:test", "$poll:test"] {
        let before = stored(host, id).unwrap();
        assert!(matches!(before.content, Content::Text { .. }), "{before:?}");
        let error = backend.edit_text(ROOM, id, "other").await.unwrap_err();
        assert_eq!(format!("{error:#}"), "Only text messages can be edited", "{id}");
        assert_eq!(stored(host, id).unwrap(), before);
    }
    assert!(!script.log.lock().unwrap().iter().any(|line| line.contains("/send/")));

    backend.edit_text(ROOM, "$notice:test", "better").await.unwrap();
    let log = script.log.lock().unwrap().clone();
    let sent = log.iter().find(|line| line.contains("/send/m.room.message/")).expect("an edit");
    let sent: Value = serde_json::from_str(sent.splitn(3, ' ').nth(2).unwrap()).unwrap();
    assert_eq!(sent["m.new_content"], json!({"msgtype": "m.notice", "body": "better"}));
    session.backend.disconnect().await;
}

/// Without an answer about the keys when it starts, the SDK never says
/// whether the account has a recovery key.
#[tokio::test(flavor = "multi_thread")]
async fn the_need_for_the_key_is_found_out_later() {
    let script = Script { keys_down: Mutex::new(true), ..Default::default() };
    script.set_account_data("m.secret_storage.default_key", json!({"key": "abc"}));
    *script.changed.lock().unwrap() = false;
    let Session { dir: _dir, host, script, backend } = start_session(script).await;
    wait_for("the live message", || stored(&host, "$new:test").is_some()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(host.verification.lock().unwrap().is_empty());
    *script.keys_down.lock().unwrap() = false;
    wait_for("the report", || !host.verification.lock().unwrap().is_empty()).await;
    assert!(host.verification.lock().unwrap().iter().all(|needed| *needed));
    backend.disconnect().await;
}

/// A room of these people, given as `(id, name)`, and nothing else.
fn room_with(people: &[(&str, &str)], state_events: &[Value]) -> Value {
    let mut events = vec![state("m.room.create", "", json!({"creator": "@bot:test", "room_version": "10"}))];
    events.extend(people.iter().enumerate().map(|(i, (id, name))| {
        let mut event = state("m.room.member", id, json!({"membership": "join", "displayname": name}));
        event["event_id"] = json!(format!("$member{i}:test"));
        event
    }));
    events.extend_from_slice(state_events);
    let heroes: Vec<&str> = people.iter().map(|(id, _)| *id).collect();
    json!({"state": {"events": events}, "timeline": {"limited": false, "events": []},
        "summary": {"m.heroes": heroes, "m.joined_member_count": people.len() + 1, "m.invited_member_count": 0}})
}

fn bridge_event(kind: &str, sender: &str, network: &str) -> Value {
    let mut event = state(kind, "", json!({"bridgebot": sender, "protocol": {"id": network}}));
    event["sender"] = json!(sender);
    event
}

impl Session {
    fn chat(&self, id: &str) -> Option<Chat> {
        self.host.chats.lock().unwrap().get(id).cloned()
    }

    fn network(&self, id: &str) -> Option<String> {
        self.chat(id).expect("the chat").network
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_beeper_only_the_bridge_tells_the_network() {
    let rooms = || {
        let room = |event: Value| room_with(&[("@ana:beeper.com", "Ana")], &[event]);
        vec![
            ("!cloud:test", room(bridge_event("m.bridge", "@instagramgobot:beeper.local", "instagramgo"))),
            ("!device:test", room(bridge_event("m.bridge", "@_bridgebot:local-signal.localhost", "signal"))),
            ("!pigeon:test", room(bridge_event("m.bridge", "@pigeonbot:beeper.local", "Carrier-Pigeon"))),
            ("!forged:test", room(bridge_event("m.bridge", "@ana:beeper.com", "whatsapp"))),
            ("!old:test", room(bridge_event("uk.half-shot.bridge", "@telegrambot:beeper.local", "telegram"))),
        ]
    };
    let networks = |session: &Session| {
        ["!cloud:test", "!device:test", "!pigeon:test", "!forged:test", "!old:test", ROOM].map(|id| session.network(id))
    };
    let session = start_session(Script { beeper: true, more_rooms: rooms(), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    let expected = [Some("instagram"), Some("signal"), Some("carrier-pigeon"), None, None, None];
    assert_eq!(networks(&session), expected.map(|id| id.map(str::to_string)));
    session.backend.disconnect().await;

    // Any other server has bridges of its own.
    let session = start_session(Script { more_rooms: rooms(), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    let expected = ["instagram", "signal", "carrier-pigeon", "whatsapp", "telegram", "whatsapp"];
    assert_eq!(networks(&session), expected.map(|id| Some(id.to_string())));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_that_has_not_spoken_is_told_by_its_users() {
    const CHAT: &str = "!chat:test";
    const BOT: &str = "@whatsappbot:beeper.local";
    // The server leaves the heroes out of a room with a name.
    let people = [("@ana:beeper.com", "Ana"), ("@bob:beeper.com", "Bob"), ("@eva:beeper.com", "Eva"), (BOT, "Bot")];
    let mut group = room_with(&people, &[state("m.room.name", "", json!({"name": "Trip"}))]);
    group["summary"].as_object_mut().unwrap().remove("m.heroes");
    let rooms = || {
        vec![
            (CHAT, room_with(&[("@whatsapp_5215500000000:beeper.local", "Ana"), (BOT, "WhatsApp bridge bot")], &[])),
            ("!bot:test", room_with(&[(BOT, "WhatsApp bridge bot")], &[])),
            ("!pigeon:test", room_with(&[("@pigeon_1:beeper.local", "Coo")], &[])),
            ("!group:test", group.clone()),
        ]
    };
    let session = start_session(Script { beeper: true, more_rooms: rooms(), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    let shown = |id: &str| session.chat(id).map(|chat| (chat.name, chat.kind, chat.network)).unwrap();
    let whatsapp = || Some("whatsapp".to_string());
    assert_eq!(shown(CHAT), ("Ana".into(), ChatKind::Direct, whatsapp()));
    assert_eq!(shown("!bot:test"), ("WhatsApp bridge bot".into(), ChatKind::Direct, whatsapp()));
    assert_eq!(shown("!pigeon:test"), ("Coo".into(), ChatKind::Direct, None));
    assert_eq!(shown("!group:test"), ("Trip".into(), ChatKind::Group, whatsapp()));

    // Its own word counts more, and changes when it does.
    for (i, network) in ["telegram", "signal"].into_iter().enumerate() {
        let mut event = bridge_event("m.bridge", BOT, network);
        event["event_id"] = json!(format!("$bridge{i}:test"));
        let update = match i {
            0 => json!({"state": {"events": [event]}, "timeline": {"limited": false, "events": []}}),
            _ => json!({"timeline": {"limited": false, "events": [event]}}),
        };
        session.script.updates.lock().unwrap().push(json!({CHAT: update}));
        wait_for(network, || session.network(CHAT).as_deref() == Some(network)).await;
    }
    session.backend.disconnect().await;

    // Such an id means nothing to other servers.
    let session = start_session(Script { more_rooms: rooms(), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    assert_eq!([CHAT, "!bot:test"].map(|id| session.network(id)), [None, None]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_networks_of_a_beeper_account_are_shown() {
    let answer = |text: &str| Mutex::new(serde_json::from_str(text).unwrap());
    let script = Script { beeper: true, whoami: answer(beeper::tests::WHOAMI), ..Default::default() };
    let session = start_session(script).await;
    let reported = || session.host.bridges.lock().unwrap().last().map(Vec::len);
    let change = |answer: Value| *session.script.whoami.lock().unwrap() = answer;
    wait_for("the bridges", || reported() == Some(7)).await;
    let first = session.host.bridges.lock().unwrap()[0].clone();
    assert_eq!((first[0].network.as_str(), first[0].connected), ("whatsapp", true));
    assert_eq!((first[1].network.as_str(), first[1].connected), ("telegram", false));
    assert!(session.script.asked.lock().unwrap().iter().all(|token| token == "Bearer token"));

    // Asked again from time to time. What is no list shows nothing.
    change(json!({"user": {"bridges": {}}, "userInfo": {}}));
    wait_for("the empty list", || reported() == Some(0)).await;
    for broken in [Value::Null, serde_json::from_str(beeper::tests::DAMAGED).unwrap()] {
        change(serde_json::from_str(beeper::tests::WHOAMI).unwrap());
        wait_for("the bridges again", || reported() == Some(7)).await;
        change(broken);
        wait_for("nothing to show", || reported() == Some(0)).await;
    }

    // Not without a connection.
    *session.script.revoked.lock().unwrap() = true;
    let ended = || session.host.states.lock().unwrap().contains(&AccountState::NeedsLogin);
    wait_for("the end of the session", ended).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = session.script.asked.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(session.script.asked.lock().unwrap().len(), asked);
    session.backend.disconnect().await;

    // Nobody else is asked about bridges.
    let session = start_session(Script { whoami: answer(beeper::tests::WHOAMI), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(session.script.asked.lock().unwrap().is_empty() && session.host.bridges.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_read_without_telling() {
    let session = start_session(Script::default()).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    session.backend.mark_read_quietly(ROOM).await.unwrap();
    let marks = || -> Vec<Value> {
        let log = session.script.log.lock().unwrap();
        let sent = log.iter().filter(|line| line.contains("/read_markers "));
        sent.map(|line| serde_json::from_str(line.splitn(3, ' ').nth(2).unwrap()).unwrap()).collect()
    };
    let newest = marks()[0]["m.fully_read"].clone();
    assert!(newest.is_string());
    assert_eq!(marks(), [json!({"m.fully_read": newest, "m.read.private": newest})]);
    session.backend.mark_read(ROOM).await.unwrap();
    assert_eq!(marks()[1], json!({"m.fully_read": newest, "m.read": newest}));

    // What the server refuses is told from what it wants later.
    let refuse = |status, code: &str| {
        let answer = json!({"errcode": code, "error": "no", "retry_after_ms": 5});
        *session.script.unread.lock().unwrap() = Some((status, answer));
    };
    refuse(403, "M_FORBIDDEN");
    let error = session.backend.mark_read_quietly(ROOM).await.unwrap_err();
    assert_eq!(format!("{error:#}"), "could not mark the chat as read: The network refused it");
    assert!(error.downcast_ref::<Refused>().is_some());
    refuse(429, "M_LIMIT_EXCEEDED");
    let error = session.backend.mark_read_quietly(ROOM).await.unwrap_err();
    assert_eq!(error.downcast_ref::<RetryAfter>(), Some(&RetryAfter(Duration::from_millis(5))));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_that_mention_the_user_say_so() {
    let script = Script::default();
    let rule = json!({"rule_id": "word", "default": false, "enabled": true, "pattern": "urgent",
        "actions": ["notify", {"set_tweak": "highlight"}]});
    script.set_account_data("m.push_rules", json!({"global": {"content": [rule]}}));
    *script.changed.lock().unwrap() = false;
    let session = start_session(script).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;

    let mut named = message("$named:test", "@ana:test", 4000, "look at this");
    named["content"]["m.mentions"] = json!({"user_ids": ["@me:test"]});
    let events = json!([
        named,
        message("$word:test", "@ana:test", 4001, "this is urgent"),
        message("$own:test", "@me:test", 4002, "this is urgent too"),
        message("$plain:test", "@ana:test", 4003, "this is not"),
    ]);
    session.script.updates.lock().unwrap().push(arrival(events));
    wait_for("the messages", || stored(&session.host, "$plain:test").is_some()).await;
    let mention = |id: &str| stored(&session.host, id).unwrap().mention;
    assert_eq!(["$named:test", "$word:test"].map(mention), [true, true]);
    assert_eq!(["$own:test", "$plain:test", "$new:test"].map(mention), [false, false, false]);
    session.backend.disconnect().await;
}

/// With the import off the account's packs are left alone, except for what is
/// filed on it from here.
#[tokio::test(flavor = "multi_thread")]
async fn the_stickers_of_the_account_can_stay_there() {
    let own = |id: &str| json!({"images": {"mine": {"url": format!("mxc://test/{id}")}}});
    let script = Script { media: HashMap::from([("mine", png(1)), ("other", png(2))]), ..Default::default() };
    script.set_account_data("im.ponies.user_emotes", own("mine"));
    *script.changed.lock().unwrap() = false;
    let mut settings = Settings::default();
    settings.stickers.import = false;
    let session = start_session_with(script, settings.clone()).await;
    let (host, script, backend) = (&session.host, &session.script, &session.backend);
    let brought = || host.stickers.lock().unwrap().len();
    let change = |settings: &Settings| {
        *host.settings.lock().unwrap() = settings.clone();
        backend.settings_changed(settings);
    };
    wait_for("the live message", || stored(host, "$new:test").is_some()).await;

    let file = session.dir.path().join("a.webp");
    std::fs::write(&file, webp_file(false, 512, 512)).unwrap();
    backend.sticker_favorite(&file, true).await.unwrap();
    backend.mirror_sticker(&file, &[]).await.unwrap();
    let pack = script.account_data.lock().unwrap()["im.ponies.user_emotes"].clone();
    assert_eq!(pack["images"].as_object().unwrap().len(), 3);
    // The server sends the pack back, and the settings change in other ways.
    settings.privacy.read_receipts = false;
    change(&settings);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(brought() == 0 && script.downloads.lock().unwrap().is_empty());

    settings.stickers.import = true;
    change(&settings);
    wait_for("the sticker", || brought() == 1).await;
    assert_eq!(host.stickers.lock().unwrap()[0].0, png(1));

    settings.stickers.import = false;
    change(&settings);
    script.set_account_data("im.ponies.user_emotes", own("other"));
    wait_for("the change", || !*script.changed.lock().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((brought(), script.downloads.lock().unwrap().len()), (1, 1));
    assert!(host.unstarred.lock().unwrap().is_empty());
    backend.disconnect().await;
}

/// The service has a sticker in the format of the chat's network already.
#[tokio::test(flavor = "multi_thread")]
async fn stickers_reach_a_bridge_as_they_are() {
    let telegram = room_with(&[("@ana:test", "Ana")], &[bridge_event("m.bridge", "@telegrambot:test", "telegram")]);
    let session = start_session(Script { more_rooms: vec![("!telegram:test", telegram)], ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    assert_eq!(session.network("!telegram:test").as_deref(), Some("telegram"));
    // Whatever type it is given as.
    let given = || OutgoingMedia { kind: MediaKind::Sticker, mime: Some("image/webp".into()), ..Default::default() };
    for (chat, data, mime) in
        [(ROOM, webp_file(true, 512, 512), "image/webp"), ("!telegram:test", webm_file(512, 512), "video/webm")]
    {
        let sent = session.send_file(chat, "0a1b", &data, given()).await;
        let info = json!({"mimetype": mime, "w": 512, "h": 512, "size": data.len(), "is_animated": true});
        assert_eq!(sent["info"], info, "{chat}");
        let log = session.script.log.lock().unwrap().clone();
        assert!(log.iter().any(|line| line.contains("/send/m.sticker/")), "{log:?}");
        assert!(log.iter().any(|line| line.contains("/upload") && line.contains(&*String::from_utf8_lossy(&data))));
    }
    session.backend.disconnect().await;
}

const CHAT: &str = "!chat:beeper.local";
const ANA: &str = "@whatsapp_5215500000000:beeper.local";
const BRIDGE: &str = "@whatsappbot:beeper.local";
const MINE: &str = "@me:beeper.com";

/// An event with its number on Beeper's server.
fn placed(mut event: Value, order: i64) -> Value {
    event["unsigned"]["com.beeper.hs.order"] = json!(order);
    event
}

/// A bridged one-to-one chat of a Beeper account.
fn beeper_room(state_events: &[Value], events: &[Value]) -> Value {
    let mut bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    bridge["content"]["com.beeper.room_type"] = json!("dm");
    let mut all = vec![bridge];
    all.extend_from_slice(state_events);
    let mut room = room_with(&[(ANA, "Ana"), (BRIDGE, "WhatsApp bridge bot")], &all);
    room["timeline"]["events"] = json!(events);
    room
}

/// Hers, with the number 7, and an answer of the account, with 9.
fn talk() -> Vec<Value> {
    vec![
        placed(message("$hers:test", ANA, 5000, "hello"), 7),
        placed(message("$mine2:test", MINE, 6000, "hi"), 9),
    ]
}

fn beeper_script(state_events: &[Value]) -> Script {
    Script { beeper: true, more_rooms: vec![(CHAT, beeper_room(state_events, &talk()))], ..Default::default() }
}

impl Script {
    fn reply(&self, method: &'static str, address: &'static str, status: u16, answer: Value) {
        self.replies.lock().unwrap().push((method, address, status, answer));
    }
}

impl Session {
    async fn ready(script: Script) -> Self {
        Self::ready_with(script, Settings::default()).await
    }

    async fn ready_with(script: Script, settings: Settings) -> Self {
        let session = start_session_with(script, settings).await;
        wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
        session.script.log.lock().unwrap().clear();
        session
    }

    /// Method, path and content of the requests to an address, in order.
    fn requests(&self, what: &str) -> Vec<(String, String, Value)> {
        let log = self.script.log.lock().unwrap();
        let requests = log.iter().map(|line| {
            let mut parts = line.splitn(3, ' ');
            let mut next = || parts.next().unwrap_or_default().to_string();
            (next(), next(), serde_json::from_str(&next()).unwrap_or_default())
        });
        requests.filter(|(_, path, _)| path.contains(what)).collect()
    }

    fn bodies(&self, what: &str) -> Vec<Value> {
        self.requests(what).into_iter().map(|(_, _, body)| body).collect()
    }

    /// Waits for the server to tell the program what it was told by it.
    async fn settled(&self) {
        let settled = || {
            let script = &self.script;
            script.room_changes.lock().unwrap().is_empty()
                && !*script.changed.lock().unwrap()
                && script.updates.lock().unwrap().is_empty()
        };
        wait_for("the server's own copy", settled).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }

    async fn text(&self, chat: &str, body: &str, local: &str) -> anyhow::Result<String> {
        let options = SendOptions { local_id: Some(local.into()), ..Default::default() };
        self.backend.send(chat, &Outgoing::Text { body: body.into(), entities: Vec::new() }, &options).await
    }

    fn update(&self, room: &str, events: Value) {
        let rooms = json!({room: {"timeline": {"limited": false, "events": events}}});
        self.script.updates.lock().unwrap().push(rooms);
    }

    fn has(&self, chat: &str, name: &str) -> bool {
        self.chat(chat).and_then(|chat| chat.caps).is_some_and(|caps| caps.iter().any(|cap| cap == name))
    }
}

fn failure(result: anyhow::Result<String>) -> SendFailed {
    result.unwrap_err().downcast::<SendFailed>().expect("a typed failure")
}

/// What the server gives the device that sent an event.
fn echo(id: &str, sender: &str, ts: i64, body: &str, token: &str) -> Value {
    let mut event = message(id, sender, ts, body);
    event["unsigned"]["transaction_id"] = json!(token);
    event
}

fn bridge_status(id: &str, target: &str, content: Value) -> Value {
    let mut event = json!({"type": "com.beeper.message_send_status", "event_id": id, "sender": "@bot:test",
        "origin_server_ts": 9000, "content": content});
    event["content"]["m.relates_to"] = json!({"rel_type": "m.reference", "event_id": target});
    event
}

fn redaction(id: &str, target: &str) -> Value {
    json!({"type": "m.room.redaction", "event_id": id, "sender": "@me:test", "origin_server_ts": 9500,
        "redacts": target, "content": {"redacts": target, "reason": "retried"}})
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_a_right_removes_the_option() {
    let levels = |id: &str, own: i64, needed: i64| {
        let content = json!({"users": {"@bot:test": 100, "@me:test": own}, "events_default": needed});
        let mut event = state("m.room.power_levels", "", content);
        event["event_id"] = json!(id);
        event
    };
    let people = [("@ana:test", "Ana"), ("@bob:test", "Bob"), ("@eva:test", "Eva")];
    let group = room_with(&people, &[levels("$levels1:test", 50, 0)]);
    let session = Session::ready(Script { more_rooms: vec![("!group:test", group)], ..Default::default() }).await;
    let chat = || session.chat("!group:test").unwrap();
    assert!(["send.text", "send.photo", "msg.react", "chat.archive"].iter().all(|name| session.has(&chat().id, name)));
    assert_eq!((chat().kind, chat().closed), (ChatKind::Group, None));
    // What this program cannot do yet is not offered, whatever the room says.
    assert!(!session.has(&chat().id, "send.poll"));
    assert!(["admin.name", "admin.add", "admin.ban", "msg.pin"].iter().all(|name| session.has(&chat().id, name)));
    assert!(["chat.leave", "chat.delete", "chat.report"].iter().all(|name| session.has(&chat().id, name)));

    session.update("!group:test", json!([levels("$levels2:test", 0, 50)]));
    wait_for("the change", || chat().closed.is_some()).await;
    assert_eq!(chat().closed.map(|closed| (closed.reason, closed.remedy)), Some(("channel".into(), None)));
    assert!(!session.has(&chat().id, "send.text") && session.has(&chat().id, "chat.archive"));
    assert!(!session.has(&chat().id, "admin.name") && session.has(&chat().id, "info.page"));
    // The largest file is the server's.
    wait_for("the limit", || chat().limits.is_some_and(|limits| limits.file == Some(1_000_000))).await;
    assert_eq!(session.backend.limits().file, Some(1_000_000));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resend_uses_the_same_transaction_id() {
    let session = Session::ready(Script { unanswered: Mutex::new(1), ..Default::default() }).await;
    assert_eq!(failure(session.text(ROOM, "hello", "local-1").await).code, fail::UNCONFIRMED);
    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$sent:test");
    let paths: Vec<String> = session.requests("/send/").into_iter().map(|(_, path, _)| path).collect();
    // Only the program asked twice: the library does not try by itself.
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths.iter().all(|path| path.ends_with("/send/m.room.message/local-1")), "{paths:?}");
    let before = session.host.messages.lock().unwrap().len();
    session.update(ROOM, json!([echo("$sent:test", "@me:test", 9000, "hello", "local-1")]));
    wait_for("the message", || stored(&session.host, "$sent:test").is_some()).await;
    assert_eq!(session.host.messages.lock().unwrap().len(), before + 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_local_id_is_not_sent_twice() {
    let session = Session::ready(Script::default()).await;
    for _ in 0..2 {
        assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$sent:test");
    }
    assert_eq!(session.requests("/send/").len(), 1);
    // Nor after a start, or when only the server's copy told of the first one.
    let Session { dir, host, script, backend } = session;
    let backend = restart(&host, backend).await;
    let session = Session { dir, host, script, backend };
    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$sent:test");
    session.update(ROOM, json!([echo("$lost:test", "@me:test", 9000, "again", "local-2")]));
    wait_for("the message", || stored(&session.host, "$lost:test").is_some()).await;
    assert_eq!(session.text(ROOM, "again", "local-2").await.unwrap(), "$lost:test");
    assert_eq!(session.requests("/send/").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_echo_replaces_the_pending_row() {
    let session = Session::ready(Script::default()).await;
    let other = echo("$other:test", "@ana:test", 9001, "hers", "local-1");
    session.update(ROOM, json!([echo("$sent:test", "@me:test", 9000, "hello", "local-1"), other]));
    wait_for("the messages", || stored(&session.host, "$other:test").is_some()).await;
    assert_eq!(stored(&session.host, "$sent:test").unwrap().replaces.as_deref(), Some("local-1"));
    assert_eq!(stored(&session.host, "$other:test").unwrap().replaces, None);
    session.backend.disconnect().await;
}

/// A bridged room of a plain server whose bridge says what it takes.
fn careful_room() -> Value {
    let features = json!({"max_text_length": 5, "file": {
        "m.image": {"mime_types": {"image/png": 2, "image/bmp": -2}, "max_size": 100},
        "m.video": {"mime_types": {"video/*": 2}, "max_duration": 10},
    }});
    let mut said = state("com.beeper.room_features", "", features);
    said["sender"] = json!("@bot:test");
    room_with(&[("@ana:test", "Ana"), ("@bot:test", "Bot")], &[bridge_event("m.bridge", "@bot:test", "whatsapp"), said])
}

#[tokio::test(flavor = "multi_thread")]
async fn too_long_text_is_refused_before_sending() {
    let script = Script { more_rooms: vec![("!careful:test", careful_room())], ..Default::default() };
    let session = Session::ready(script).await;
    let failed = failure(session.text("!careful:test", "ñandúes", "local-1").await);
    assert_eq!((failed.code, failed.detail.as_deref()), (fail::TOO_LONG, Some("5")));
    assert!(session.requests("/send/").is_empty());
    // Characters count, not bytes.
    session.text("!careful:test", "ñandú", "local-2").await.unwrap();
    assert_eq!(session.chat("!careful:test").unwrap().limits.and_then(|limits| limits.text), Some(5));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_over_the_bridge_limit_is_refused() {
    let script = Script { more_rooms: vec![("!careful:test", careful_room())], ..Default::default() };
    let session = Session::ready(script).await;
    let path = session.dir.path().join("a.png");
    let send = async |chat: &str, kind, data: &[u8], mime: &str, length| {
        std::fs::write(&path, data).unwrap();
        let path = path.to_str().unwrap().to_string();
        let media = OutgoingMedia { kind, path, mime: Some(mime.into()), duration_ms: length, ..Default::default() };
        let failed = session.backend.send(chat, &Outgoing::Media(media), &SendOptions::default()).await;
        let failed = failure(failed);
        (failed.code, failed.detail)
    };
    let (image, careful) = (MediaKind::Image, "!careful:test");
    let limit = (fail::TOO_LARGE, Some("100".to_string()));
    assert_eq!(send(careful, image, &[7; 101], "image/png", None).await, limit);
    assert_eq!(send(careful, image, &[7; 9], "image/bmp", None).await, (fail::BAD_MEDIA, Some("image/bmp".into())));
    assert_eq!(send(careful, MediaKind::File, &[7; 9], "a/b", None).await.0, fail::KIND_NOT_ALLOWED);
    assert_eq!(send(careful, MediaKind::Video, &[7; 9], "video/mp4", Some(10_001)).await.0, fail::BAD_MEDIA);
    // Everywhere, the limit of the server.
    wait_for("the limit", || session.backend.limits().file.is_some()).await;
    let limit = (fail::TOO_LARGE, Some("1000000".to_string()));
    assert_eq!(send(ROOM, MediaKind::File, &vec![7; 1_000_001], "a/b", None).await, limit);
    assert_eq!(send(ROOM, MediaKind::File, &[], "a/b", None).await.0, fail::BAD_MEDIA);
    assert!(session.requests("/send/").is_empty() && session.requests("/upload").is_empty());

    let media = OutgoingMedia { path: "/nowhere/a.png".into(), ..Default::default() };
    let gone = session.backend.send(ROOM, &Outgoing::Media(media), &SendOptions::default()).await;
    assert_eq!(failure(gone).code, fail::FILE_MISSING);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_cannot_be_says_why() {
    let left = json!({"timeline": {"limited": false, "events": []}, "state": {"events": [
        state("m.room.create", "", json!({"creator": "@bot:test", "room_version": "10"})),
        state("m.room.member", "@me:test", json!({"membership": "leave"})),
    ]}});
    let session = Session::ready(Script { left_rooms: vec![("!left:test", left)], ..Default::default() }).await;
    let code = async |chat: &str| failure(session.text(chat, "hello", "local-1").await).code;
    assert_eq!(code("!left:test").await, fail::NOT_MEMBER);
    assert_eq!(code("!nowhere:test").await, fail::CHAT_GONE);
    let poll = Outgoing::Dice { emoji: "🎲".into() };
    let poll = session.backend.send(ROOM, &poll, &SendOptions::default()).await;
    assert_eq!(failure(poll).code, fail::KIND_NOT_ALLOWED);
    assert!(session.requests("/send/").is_empty());

    let refuse = |status, code: &str| {
        let answer = json!({"errcode": code, "error": "not today", "retry_after_ms": 60_000});
        *session.script.refusal.lock().unwrap() = Some((status, answer));
    };
    refuse(403, "M_FORBIDDEN");
    let failed = failure(session.text(ROOM, "hello", "local-1").await);
    assert_eq!((failed.code, failed.detail.as_deref()), (fail::NOT_ALLOWED, Some("not today")));
    refuse(429, "M_LIMIT_EXCEEDED");
    let failed = failure(session.text(ROOM, "hello", "local-1").await);
    let wait = failed.retry_at.unwrap() - crate::sync::now();
    assert!(failed.code == fail::RATE && (50_000..=60_000).contains(&wait), "{failed:?}");
    refuse(502, "M_UNKNOWN");
    assert_eq!(code(ROOM).await, fail::UNCONFIRMED);
    // One request for each: the daemon is the one that tries again.
    assert_eq!(session.requests("/send/").len(), 3);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_a_bridge_failure_is_a_new_event() {
    let script = Script { event_ids: Mutex::new(["$one:test", "$two:test"].into()), ..Default::default() };
    let session = Session::ready(script).await;
    let host = &session.host;
    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$one:test");
    let no = json!({"status": "FAIL_RETRIABLE", "reason": "m.foreign_network_error", "message": "no such number"});
    let sent = echo("$one:test", "@me:test", 8000, "hello", "local-1");
    session.update(ROOM, json!([sent, bridge_status("$no:test", "$one:test", no)]));
    wait_for("the failure", || !host.outcomes.lock().unwrap().is_empty()).await;
    let why = Some((fail::BRIDGE_REFUSED, Some("no such number".to_string())));
    assert_eq!(*host.outcomes.lock().unwrap(), [("local-1".into(), Some("$one:test".into()), why)]);
    assert_eq!(stored(host, "$one:test").unwrap().status, Delivery::Failed);

    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$two:test");
    assert_eq!(*host.aliases.lock().unwrap(), [("$one:test".to_string(), "$two:test".to_string())]);
    let sends = session.requests("/send/");
    assert!(sends[0].1.ends_with("/local-1") && sends[0].2.get("com.beeper.message_send_retry").is_none());
    assert!(sends[1].1.ends_with("/local-1~1"), "{sends:?}");
    let mark = json!({"original_event_id": "$one:test", "retry_count": 1});
    assert_eq!((&sends[1].2["com.beeper.message_send_retry"], &sends[1].2["body"]), (&mark, &json!("hello")));
    wait_for("the redaction", || !session.requests("/redact/$one:test/").is_empty()).await;
    assert_eq!(session.bodies("/redact/"), [json!({"reason": "retried"})]);
    assert_eq!(links(host).superseded("$one:test").as_deref(), Some("$two:test"));
    assert_eq!(links(host).sent("local-1").map(|sent| (sent.tries, sent.failed)), Some((1, false)));

    // What the server says of both leaves one message, as it was sent.
    let second = echo("$two:test", "@me:test", 8100, "hello", "local-1~1");
    session.update(ROOM, json!([second, redaction("$gone:test", "$one:test"),
        message("$last:test", "@ana:test", 9600, "got it")]));
    wait_for("the answer", || stored(host, "$last:test").is_some()).await;
    assert!(stored(host, "$one:test").is_none());
    let shown = stored(host, "$two:test").unwrap();
    assert_eq!(shown.content, Content::Text { body: "hello".into() });
    assert_eq!((shown.status, shown.error, shown.replaces.as_deref()), (Delivery::Sent, None, Some("local-1")));
    assert_eq!(host.outcomes.lock().unwrap().len(), 1);
    // It went through, so it is not sent once more.
    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$two:test");
    assert_eq!(session.requests("/send/").len(), 2);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_file_is_not_uploaded_again() {
    let script = Script { event_ids: Mutex::new(["$one:test", "$two:test"].into()), ..Default::default() };
    let session = Session::ready(script).await;
    let path = session.dir.path().join("a.png");
    std::fs::write(&path, png(9)).unwrap();
    let (path_text, caption) = (path.to_str().unwrap().to_string(), Some("look".to_string()));
    let picture = Outgoing::Media(OutgoingMedia { path: path_text, caption, ..Default::default() });
    let options = SendOptions { local_id: Some("local-1".into()), ..Default::default() };
    let send = || session.backend.send(ROOM, &picture, &options);
    assert_eq!(send().await.unwrap(), "$one:test");
    let mut sent = echo("$one:test", "@me:test", 8000, "", "local-1");
    sent["content"] = session.bodies("/send/").remove(0);
    let no = json!({"status": "FAIL_RETRIABLE", "reason": "m.bridge_unavailable"});
    session.update(ROOM, json!([sent.clone(), bridge_status("$no:test", "$one:test", no)]));
    wait_for("the failure", || !session.host.outcomes.lock().unwrap().is_empty()).await;
    assert_eq!(session.host.outcomes.lock().unwrap()[0].2, Some((fail::BRIDGE_DOWN, None)));

    // Not even the file is needed.
    std::fs::remove_file(&path).unwrap();
    assert_eq!(send().await.unwrap(), "$two:test");
    assert_eq!(session.requests("/upload").len(), 1);
    let sends = session.requests("/send/");
    assert!(sends[1].1.ends_with("/send/m.room.message/local-1~1"), "{sends:?}");
    sent["content"]["com.beeper.message_send_retry"] = json!({"original_event_id": "$one:test", "retry_count": 1});
    assert_eq!(sends[1].2, sent["content"]);
    session.backend.disconnect().await;
}

/// The bridge may answer before the server does.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_can_come_before_the_answer() {
    let session = Session::ready(Script::default()).await;
    let no = json!({"status": "FAIL_PERMANENT", "reason": "m.no_permission"});
    session.update(ROOM, json!([bridge_status("$no:test", "$sent:test", no)]));
    session.settled().await;
    // It is the answer of the send, and not news that comes later.
    assert_eq!(failure(session.text(ROOM, "hello", "local-1").await).code, fail::NOT_ALLOWED);
    assert!(session.host.outcomes.lock().unwrap().is_empty());
    session.update(ROOM, json!([echo("$sent:test", "@me:test", 9000, "hello", "local-1")]));
    wait_for("the message", || stored(&session.host, "$sent:test").is_some()).await;
    assert_eq!(stored(&session.host, "$sent:test").unwrap().status, Delivery::Failed);
    session.backend.disconnect().await;
}

/// The message comes back and its bridge fails with it, all before the server
/// has answered the send.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_failed_before_the_answer_can_be_sent_again() {
    let script = Script { event_ids: Mutex::new(["$one:test", "$two:test"].into()), ..Default::default() };
    let session = Session::ready(script).await;
    *session.script.held.lock().unwrap() = true;
    let no = json!({"status": "FAIL_RETRIABLE", "reason": "m.foreign_network_error", "message": "no such number"});
    let meanwhile = async {
        wait_for("the request", || !session.requests("/send/").is_empty()).await;
        let echo = echo("$one:test", "@me:test", 8000, "hello", "local-1");
        session.update(ROOM, json!([echo, bridge_status("$no:test", "$one:test", no)]));
        let failed = || stored(&session.host, "$one:test").is_some_and(|message| message.status == Delivery::Failed);
        wait_for("the failure", failed).await;
        *session.script.held.lock().unwrap() = false;
    };
    let (sent, ()) = tokio::join!(session.text(ROOM, "hello", "local-1"), meanwhile);
    let failed = failure(sent);
    assert_eq!((failed.code, failed.detail.as_deref()), (fail::BRIDGE_REFUSED, Some("no such number")));
    assert!(session.host.outcomes.lock().unwrap().is_empty());
    assert!(links(&session.host).sent("local-1").unwrap().failed);

    assert_eq!(session.text(ROOM, "hello", "local-1").await.unwrap(), "$two:test");
    let tokens: Vec<String> = session.requests("/send/").into_iter().map(|(_, path, _)| path).collect();
    assert_eq!(tokens.len(), 2);
    assert!(tokens[0].ends_with("/local-1") && tokens[1].ends_with("/local-1~1"), "{tokens:?}");
    session.backend.disconnect().await;
}

/// The size of the largest file may be known only after the session has ended.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_session_does_not_come_back_online() {
    let session = start_session(Script { limits_held: Mutex::new(true), ..Default::default() }).await;
    wait_for("the live message", || stored(&session.host, "$new:test").is_some()).await;
    *session.script.revoked.lock().unwrap() = true;
    let last = || session.host.states.lock().unwrap().last().cloned();
    wait_for("the end of the session", || last() == Some(AccountState::NeedsLogin)).await;
    let limit = || session.chat(ROOM).and_then(|chat| chat.limits).and_then(|limits| limits.file);
    let before = limit();
    *session.script.limits_held.lock().unwrap() = false;
    // It is still taken in, for the chats.
    wait_for("the largest file", || limit() != before).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(last(), Some(AccountState::NeedsLogin));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reaction_the_network_refused_is_taken_back() {
    let session = Session::ready(Script::default()).await;
    session.backend.react(ROOM, "$new:test", "👍").await.unwrap();
    assert_eq!(stored(&session.host, "$new:test").unwrap().reactions.len(), 1);
    let no = json!({"status": "FAIL_PERMANENT", "reason": "com.beeper.unsupported_event"});
    session.update(ROOM, json!([bridge_status("$no:test", "$sent:test", no)]));
    wait_for("the end of the reaction", || stored(&session.host, "$new:test").unwrap().reactions.is_empty()).await;
    wait_for("the redaction", || session.requests("/redact/$sent:test/").len() == 1).await;
    session.backend.disconnect().await;
}

/// Three plain rooms besides the first one.
const ROOMS: [&str; 3] = ["!a:test", "!b:test", "!c:test"];

fn plain_script() -> Script {
    let more_rooms = ROOMS.map(|id| (id, room_with(&[("@ana:test", "Ana")], &[]))).to_vec();
    Script { more_rooms, ..Default::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_made_elsewhere_arrives() {
    let session = Session::ready(plain_script()).await;
    let place = |id: &str| session.chat(id).map(|chat| (chat.pinned, chat.pin_order)).unwrap();
    assert_eq!(place("!a:test"), (false, None));
    let tag = |order: f64| json!({"tags": {"m.favourite": {"order": order}}});
    session.script.set_room_data("!a:test", "m.tag", tag(0.5));
    wait_for("the pin", || place("!a:test") == (true, Some(0))).await;
    // One before it moves it, although nothing came for it.
    session.script.set_room_data("!b:test", "m.tag", tag(0.2));
    wait_for("the other pin", || place("!b:test") == (true, Some(0)) && place("!a:test") == (true, Some(1))).await;
    session.script.set_room_data("!b:test", "m.tag", json!({"tags": {}}));
    wait_for("the end of it", || place("!b:test") == (false, None) && place("!a:test") == (true, Some(0))).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn marked_unread_is_its_own_field() {
    let session = Session::ready(plain_script()).await;
    let shown = || session.chat("!a:test").map(|chat| (chat.marked_unread, chat.unread)).unwrap();
    session.script.set_room_data("!a:test", "m.marked_unread", json!({"unread": true}));
    wait_for("the mark", || shown() == (true, 0)).await;
    session.script.set_room_data("!a:test", "m.marked_unread", json!({"unread": false}));
    wait_for("the end of it", || shown() == (false, 0)).await;
    session.backend.disconnect().await;
}

/// The chat of a bridge that says this of its other side.
async fn with_channel(channel: Value, more: &[Value]) -> Chat {
    let mut room = beeper_room(more, &talk());
    room["state"]["events"][3]["content"]["channel"] = channel;
    let session = Session::ready(Script { beeper: true, more_rooms: vec![(CHAT, room)], ..Default::default() }).await;
    session.backend.disconnect().await;
    session.chat(CHAT).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_request_closes_the_composer() {
    let channel = json!({"id": "5215500000000@s.whatsapp.net", "com.beeper.message_request": true});
    let chat = with_channel(channel, &[]).await;
    let closed = chat.closed.map(|closed| (closed.reason, closed.remedy));
    assert_eq!(closed, Some(("request".into(), Some("accept".into()))));
    let mirror = Mirror { network: "whatsapp".into(), remote: "5215500000000@s.whatsapp.net".into() };
    assert_eq!((chat.mirror, chat.blocked), (Some(mirror), false));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chat_with_oneself_in_a_bridged_network_is_the_saved_one() {
    let channel = |login: &str| json!({"id": "5215500000000@s.whatsapp.net", "fi.mau.receiver": login});
    assert_eq!(with_channel(channel("5215500000000"), &[]).await.shape, shape::SAVED);
    assert_eq!(with_channel(channel("5215500000001"), &[]).await.shape, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_ghost_is_shown_as_blocked() {
    let chat = with_channel(json!({"id": "1", "com.beeper.user_blocked": true}), &[]).await;
    assert_eq!((chat.blocked, chat.closed.map(|closed| closed.reason)), (true, Some("blocked".into())));
}

#[tokio::test(flavor = "multi_thread")]
async fn somebody_blocked_on_another_device_is_shown_so() {
    let session = Session::ready(plain_script()).await;
    let blocked = || session.chat("!a:test").map(|chat| (chat.blocked, chat.closed.is_some())).unwrap();
    assert_eq!(blocked(), (false, false));
    session.script.set_account_data("m.ignored_user_list", json!({"ignored_users": {"@ana:test": {}}}));
    wait_for("the block", || blocked() == (true, true)).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_disappearing_timer_is_read() {
    let timer = json!({"type": "after_send", "timer": 604_800_000u64});
    let mut event = state("com.beeper.disappearing_timer", "", timer);
    event["sender"] = json!(BRIDGE);
    assert_eq!(with_channel(json!({"id": "1"}), &[event]).await.disappearing, Some(604_800));
}

/// Labels, merged chats and what Beeper's programs keep in rooms are no chats.
#[tokio::test(flavor = "multi_thread")]
async fn rooms_that_are_no_chats_stay_out_of_the_list() {
    let typed = |kind: &str| {
        let mut room = room_with(&[("@ana:beeper.com", "Ana")], &[]);
        room["state"]["events"][0]["content"]["type"] = json!(kind);
        room
    };
    let more_rooms = vec![
        ("!label:beeper.local", typed("com.beeper.label")),
        ("!union:beeper.local", typed("com.beeper.union")),
        ("!bookmarks:beeper.local", room_with(&[], &[])),
        ("!notes:beeper.local", room_with(&[], &[state("com.beeper.rooms.note_to_self", "", json!({}))])),
        (CHAT, beeper_room(&[], &talk())),
    ];
    let session = Session::ready(Script { beeper: true, more_rooms, ..Default::default() }).await;
    let mut chats: Vec<String> = session.host.chats.lock().unwrap().keys().cloned().collect();
    chats.sort();
    assert_eq!(chats, [CHAT, "!notes:beeper.local", ROOM]);
    assert_eq!(session.chat("!notes:beeper.local").unwrap().shape, shape::SAVED);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_writes_the_order_of_the_last_event() {
    let session = Session::ready(Script { inbox: true, ..beeper_script(&[]) }).await;
    let archived = || session.chat(CHAT).unwrap().archived;
    assert!(!archived());
    session.backend.set_archived(CHAT, true).await.unwrap();
    let [(method, path, body)] = &session.requests("inbox")[..] else { panic!("not one request") };
    let place = format!("/_matrix/client/unstable/com.beeper.inbox/user/{MINE}/rooms/{CHAT}/inbox_state");
    assert_eq!((method.as_str(), path), ("PUT", &place));
    assert_eq!(*body, json!({"done": {"at_order": 9}, "marked_unread": false}));
    assert!(archived() && session.requests("/tags/").is_empty() && session.requests("/read_markers").is_empty());

    // The next message brings it back, and nobody writes anything.
    session.script.set_room_data(CHAT, "com.beeper.inbox.done", json!({"at_order": 9}));
    session.settled().await;
    assert!(archived());
    session.update(CHAT, json!([placed(message("$more:test", ANA, 7000, "and?"), 12)]));
    wait_for("the chat", || !archived()).await;
    assert_eq!(session.requests("/").len(), 1);

    // An account that has it so reads what it archives.
    session.script.set_account_data("com.beeper.mark_read_when_archive", json!({"enabled": true}));
    session.settled().await;
    session.backend.set_archived(CHAT, true).await.unwrap();
    let markers = json!({"m.fully_read": "$more:test", "m.read": "$more:test", "org.matrix.msc2285.hidden": false});
    assert_eq!(session.bodies("inbox")[1]["read_markers"], markers);
    session.host.settings.lock().unwrap().privacy.read_receipts = false;
    session.backend.set_archived(CHAT, true).await.unwrap();
    assert_eq!(session.bodies("inbox")[2]["read_markers"], json!({"m.fully_read": "$more:test"}));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchive_writes_an_empty_object() {
    let script = Script { inbox: true, ..beeper_script(&[]) };
    script.set_room_data(CHAT, "com.beeper.inbox.done", json!({"at_order": 9}));
    script.room_changes.lock().unwrap().clear();
    let session = Session::ready(script).await;
    assert!(session.chat(CHAT).unwrap().archived);
    session.backend.set_archived(CHAT, false).await.unwrap();
    assert!(!session.chat(CHAT).unwrap().archived);
    let [(method, path, body)] = &session.requests("/")[..] else { panic!("not one request") };
    assert!(method == "PUT" && path.ends_with(&format!("/rooms/{CHAT}/account_data/com.beeper.inbox.done")), "{path}");
    assert_eq!(*body, json!({}));
    session.settled().await;
    assert!(!session.chat(CHAT).unwrap().archived);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_falls_back_to_account_data() {
    let session = Session::ready(beeper_script(&[])).await;
    session.backend.set_archived(CHAT, true).await.unwrap();
    assert_eq!(session.requests("inbox_state").len(), 1);
    assert_eq!(session.bodies("/account_data/com.beeper.inbox.done"), [json!({"at_order": 9})]);
    assert!(session.chat(CHAT).unwrap().archived);
    session.settled().await;
    assert!(session.chat(CHAT).unwrap().archived);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archived_elsewhere_arrives() {
    let session = Session::ready(beeper_script(&[])).await;
    let archived = || session.chat(CHAT).unwrap().archived;
    for (done, expected) in [
        (json!({"at_order": 7}), true),
        (json!({}), false),
        (json!({"updated_ts": 6000}), true),
        // Before her last message.
        (json!({"updated_ts": 4000}), false),
    ] {
        session.script.set_room_data(CHAT, "com.beeper.inbox.done", done.clone());
        wait_for(&done.to_string(), || archived() == expected).await;
    }
    // The low-priority tag is another section there.
    session.script.set_room_data(CHAT, "m.tag", json!({"tags": {"m.lowpriority": {}}}));
    session.settled().await;
    assert!(!archived() && session.requests("/").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_server_archives_with_a_tag() {
    let session = Session::ready(plain_script()).await;
    let shown = || session.chat("!a:test").map(|chat| (chat.archived, chat.pinned)).unwrap();
    session.backend.set_archived("!a:test", true).await.unwrap();
    let [(method, path, _)] = &session.requests("/")[..] else { panic!("not one request") };
    assert!(method == "PUT" && path.ends_with("/rooms/!a:test/tags/m.lowpriority"), "{path}");
    assert_eq!(shown(), (true, false));
    session.settled().await;
    // At the top it is not archived any more.
    session.backend.set_pinned("!a:test", true).await.unwrap();
    assert_eq!(shown(), (false, true));
    session.settled().await;
    assert_eq!(shown(), (false, true));
    session.backend.set_archived("!a:test", true).await.unwrap();
    session.backend.set_archived("!a:test", false).await.unwrap();
    assert_eq!(shown(), (false, false));
    session.settled().await;
    assert_eq!(shown(), (false, false));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pin_updates_the_order_list_and_keeps_other_keys() {
    const ORDER: &str = "com.beeper.favourites_order";
    let script = beeper_script(&[]);
    script.set_account_data(ORDER, json!({"Inbox": ["!far:x"], "Work": [CHAT], "extra": {"a": 1}}));
    *script.changed.lock().unwrap() = false;
    let session = Session::ready(script).await;
    session.backend.set_pinned(CHAT, true).await.unwrap();
    assert_eq!(session.bodies("/tags/m.favourite"), [json!({"order": 1.0})]);
    let list = || session.script.account_data.lock().unwrap()[ORDER].clone();
    assert_eq!(list(), json!({"Inbox": [CHAT, "!far:x"], "Work": [CHAT], "extra": {"a": 1}}));
    let shown = || session.chat(CHAT).map(|chat| (chat.pinned, chat.pin_order)).unwrap();
    assert_eq!(shown(), (true, Some(0)));
    session.settled().await;
    assert_eq!(shown(), (true, Some(0)));
    // It was not in front of everything: archiving it takes it down first.
    session.backend.set_archived(CHAT, true).await.unwrap();
    assert_eq!(list(), json!({"Inbox": ["!far:x"], "Work": [], "extra": {"a": 1}}));
    assert_eq!((shown(), session.chat(CHAT).unwrap().archived), ((false, None), true));

    // An encrypted list is not touched, and the chat is pinned all the same.
    session.settled().await;
    let locked = json!({"encrypted": {"key": "x"}});
    session.script.set_account_data(ORDER, locked.clone());
    session.settled().await;
    session.backend.set_pinned(CHAT, true).await.unwrap();
    assert_eq!((list(), shown()), (locked, (true, Some(0))));
    assert!(session.backend.order_pinned(None, false, &[CHAT.into()]).await.is_err());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_order_list_keeps_rooms_it_does_not_know() {
    const ORDER: &str = "com.beeper.favourites_order";
    let mut script = beeper_script(&[]);
    script.more_rooms.push(("!other:beeper.local", beeper_room(&[], &[])));
    script.set_account_data(ORDER, json!({"Inbox": [CHAT, "!far:x", "!other:beeper.local"], "Work": ["!w:x"]}));
    *script.changed.lock().unwrap() = false;
    for room in [CHAT, "!other:beeper.local"] {
        script.set_room_data(room, "m.tag", json!({"tags": {"m.favourite": {"order": 1.0}}}));
    }
    script.room_changes.lock().unwrap().clear();
    let session = Session::ready(script).await;
    let places = || [CHAT, "!other:beeper.local"].map(|id| session.chat(id).unwrap().pin_order);
    assert_eq!(places(), [Some(0), Some(1)]);
    let order = ["!other:beeper.local".to_string(), CHAT.to_string()];
    // Of folders and of the archive there is no order here.
    session.backend.order_pinned(Some("folder"), false, &order).await.unwrap();
    session.backend.order_pinned(None, true, &order).await.unwrap();
    assert!(session.requests("/").is_empty());
    session.backend.order_pinned(None, false, &order).await.unwrap();
    let list = json!({"Inbox": ["!other:beeper.local", CHAT, "!far:x"], "Work": ["!w:x"]});
    assert_eq!(session.bodies("/"), [list]);
    assert_eq!(places(), [Some(1), Some(0)]);
    session.settled().await;
    assert_eq!(places(), [Some(1), Some(0)]);
    session.backend.disconnect().await;
}

/// Plain rooms at the top, with these numbers.
async fn pinned_rooms(orders: [Option<f64>; 3]) -> Session {
    let script = plain_script();
    for (room, order) in ROOMS.into_iter().zip(orders) {
        let tag = order.map_or_else(|| json!({}), |order| json!({"order": order}));
        script.set_room_data(room, "m.tag", json!({"tags": {"m.favourite": tag, "u.mine": {}}}));
    }
    script.room_changes.lock().unwrap().clear();
    Session::ready(script).await
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_one_pin_writes_one_tag() {
    let session = pinned_rooms([Some(0.2), Some(0.4), Some(0.6)]).await;
    let places = || ROOMS.map(|id| session.chat(id).unwrap().pin_order.unwrap());
    assert_eq!(places(), [0, 1, 2]);
    let order = ["!c:test", "!a:test", "!b:test"].map(str::to_string);
    session.backend.order_pinned(None, false, &order).await.unwrap();
    let [(method, path, body)] = &session.requests("/")[..] else { panic!("not one request") };
    assert!(method == "PUT" && path.ends_with("/rooms/!c:test/tags/m.favourite"), "{path}");
    assert_eq!(*body, json!({"order": 0.1}));
    assert_eq!(places(), [1, 2, 0]);
    session.settled().await;
    assert_eq!(places(), [1, 2, 0]);
    // A new one goes before the others.
    session.backend.set_pinned(ROOM, true).await.unwrap();
    assert_eq!(session.bodies("/rooms/!room:test/tags/m.favourite"), [json!({"order": 0.05})]);
    assert_eq!((session.chat(ROOM).unwrap().pin_order, places()), (Some(0), [2, 3, 1]));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pins_without_numbers_are_spread() {
    let session = pinned_rooms([None, None, Some(0.5)]).await;
    let order = ["!b:test", "!c:test", "!a:test"].map(str::to_string);
    session.backend.order_pinned(None, false, &order).await.unwrap();
    let written = session.requests("/tags/").into_iter().map(|(_, path, body)| (path, body));
    let written: Vec<(String, Value)> = written.collect();
    let tag = |room: &str| format!("/_matrix/client/v3/user/@me:test/rooms/{room}/tags/m.favourite");
    let number = |order: f64| json!({"order": order});
    let expected = [(tag("!b:test"), number(0.25)), (tag("!c:test"), number(0.5)), (tag("!a:test"), number(0.75))];
    assert_eq!(written, expected);
    assert_eq!(ROOMS.map(|id| session.chat(id).unwrap().pin_order.unwrap()), [2, 0, 1]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mute_writes_both_places() {
    let session = Session::ready(beeper_script(&[])).await;
    let muted = || session.chat(CHAT).map(|chat| (chat.muted, chat.muted_until)).unwrap();
    session.backend.set_muted(CHAT, Some(0)).await.unwrap();
    let rule = format!("/_matrix/client/v3/pushrules/global/room/{CHAT}");
    let [(method, path, body), (_, place, data)] = &session.requests("/")[..] else { panic!("not two requests") };
    assert_eq!((method.as_str(), path, &body["actions"]), ("PUT", &rule, &json!([])));
    assert!(place.ends_with(&format!("/rooms/{CHAT}/account_data/com.beeper.mute")), "{place}");
    assert_eq!(*data, json!({"muted_until": -1}));
    assert_eq!(muted(), (true, None));
    session.settled().await;
    assert_eq!(muted(), (true, None));

    session.backend.set_muted(CHAT, None).await.unwrap();
    assert_eq!(muted(), (false, None));
    let [_, _, (method, path, _), (_, _, data)] = &session.requests("/")[..] else { panic!("not two more") };
    assert_eq!((method.as_str(), path, data), ("DELETE", &rule, &json!({"muted_until": 0})));
    session.settled().await;
    assert_eq!(muted(), (false, None));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unmute_accepts_a_missing_rule() {
    let script = beeper_script(&[]);
    script.set_room_data(CHAT, "com.beeper.mute", json!({"muted_until": -1}));
    script.room_changes.lock().unwrap().clear();
    let session = Session::ready(script).await;
    assert!(session.chat(CHAT).unwrap().muted);
    // The server answers that there is no such rule.
    session.backend.set_muted(CHAT, None).await.unwrap();
    assert_eq!(session.requests("/pushrules/").len(), 1);
    assert_eq!(session.bodies("/com.beeper.mute"), [json!({"muted_until": 0})]);
    assert!(!session.chat(CHAT).unwrap().muted);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timed_mute_keeps_its_end() {
    let muted = |session: &Session, chat: &str| session.chat(chat).map(|chat| (chat.muted, chat.muted_until)).unwrap();
    // A plain server has no place for the end: it is kept here.
    let session = Session::ready(Script::default()).await;
    let end = crate::sync::now() + 3_600_000;
    session.backend.set_muted(ROOM, Some(end)).await.unwrap();
    assert_eq!(muted(&session, ROOM), (true, Some(end)));
    session.update(ROOM, json!([message("$more:test", "@ana:test", 9000, "and?")]));
    session.settled().await;
    assert_eq!(muted(&session, ROOM), (true, Some(end)));
    // When the time comes the rule is taken away, or it would go on.
    session.backend.set_muted(ROOM, Some(crate::sync::now() + 500)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let rules = || session.requests("/pushrules/").into_iter().filter(|(method, ..)| method == "DELETE").count();
    let before = rules();
    session.update(ROOM, json!([message("$more2:test", "@ana:test", 9001, "well?")]));
    wait_for("the end of the mute", || muted(&session, ROOM) == (false, None)).await;
    assert!(rules() > before);
    session.backend.disconnect().await;

    let session = Session::ready(beeper_script(&[])).await;
    session.backend.set_muted(CHAT, Some(end)).await.unwrap();
    assert_eq!(session.bodies("/com.beeper.mute"), [json!({"muted_until": end})]);
    session.settled().await;
    assert_eq!(muted(&session, CHAT), (true, Some(end)));
    // One set on another device is ended here as well.
    let end = crate::sync::now() + 1500;
    session.script.set_room_data(CHAT, "com.beeper.mute", json!({"muted_until": end}));
    wait_for("the other end", || muted(&session, CHAT) == (true, Some(end))).await;
    tokio::time::sleep(Duration::from_millis(1600)).await;
    session.update(CHAT, json!([placed(message("$more:test", ANA, 9000, "and?"), 30)]));
    let lifted = || session.requests("/pushrules/").iter().any(|(method, ..)| method == "DELETE");
    wait_for("the end of the mute", || lifted() && muted(&session, CHAT) == (false, None)).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mute_in_either_place_counts() {
    let mut script = beeper_script(&[]);
    script.more_rooms.push(("!data:beeper.local", beeper_room(&[], &[])));
    script.more_rooms.push(("!none:beeper.local", beeper_room(&[], &[])));
    let rule = json!({"rule_id": CHAT, "default": false, "enabled": true, "actions": []});
    script.set_account_data("m.push_rules", json!({"global": {"room": [rule]}}));
    *script.changed.lock().unwrap() = false;
    script.set_room_data("!data:beeper.local", "com.beeper.mute", json!({"muted_until": -1}));
    script.room_changes.lock().unwrap().clear();
    let session = Session::ready(script).await;
    let muted = |id: &str| session.chat(id).unwrap().muted;
    assert_eq!([CHAT, "!data:beeper.local", "!none:beeper.local"].map(muted), [true, true, false]);
    // Lifted on another device.
    session.script.set_account_data("m.push_rules", json!({"global": {"room": []}}));
    session.script.set_room_data("!data:beeper.local", "com.beeper.mute", json!({"muted_until": 0}));
    wait_for("the end of both", || !muted(CHAT) && !muted("!data:beeper.local")).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unread_mark_has_a_time() {
    let session = Session::ready(Script { inbox: true, ..beeper_script(&[]) }).await;
    let marked = |session: &Session| session.chat(CHAT).map(|chat| (chat.marked_unread, chat.unread)).unwrap();
    session.backend.set_unread(CHAT, true).await.unwrap();
    assert_eq!(session.bodies("/"), [json!({"marked_unread": true})]);
    assert_eq!(marked(&session), (true, 0));
    session.backend.disconnect().await;

    let session = Session::ready(beeper_script(&[])).await;
    let before = crate::sync::now();
    session.backend.set_unread(CHAT, true).await.unwrap();
    let written = session.bodies("/account_data/m.marked_unread").remove(0);
    assert!(written["unread"] == true && written["ts"].as_i64().unwrap() >= before, "{written}");
    session.settled().await;
    assert_eq!(marked(&session), (true, 0));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_receipt_names_the_last_shown_message() {
    // A bridge does not know its own reports, and passes no receipt on for them.
    let session = Session::ready(Script::default()).await;
    let mut reaction = json!({"type": "m.reaction", "event_id": "$r2:test", "sender": "@ana:test"});
    reaction["origin_server_ts"] = json!(9002);
    reaction["content"] = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$last:test", "key": "👍"}});
    session.update(ROOM, json!([
        message("$last:test", "@ana:test", 9000, "well?"),
        bridge_status("$yes:test", "$mine:test", json!({"status": "SUCCESS"})),
        reaction,
    ]));
    wait_for("the reaction", || stored(&session.host, "$last:test").is_some_and(|m| !m.reactions.is_empty())).await;
    session.backend.mark_read(ROOM).await.unwrap();
    assert_eq!(session.bodies("/read_markers"), [json!({"m.fully_read": "$last:test", "m.read": "$last:test"})]);
    session.backend.disconnect().await;

    // Beeper's server says which one is the last.
    let session = Session::ready(beeper_script(&[])).await;
    session.update(CHAT, json!([
        placed(message("$last:test", ANA, 7000, "well?"), 20),
        placed(message("$late:test", ANA, 8000, "first"), 15),
    ]));
    wait_for("the messages", || stored(&session.host, "$late:test").is_some()).await;
    session.backend.mark_read(CHAT).await.unwrap();
    assert_eq!(session.bodies("/read_markers"), [json!({"m.fully_read": "$last:test", "m.read": "$last:test"})]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_clears_the_mark() {
    for (inbox, script) in [(false, Script::default()), (true, beeper_script(&[])), (false, beeper_script(&[]))] {
        let beeper = script.beeper;
        let chat = if beeper { CHAT } else { ROOM };
        script.set_room_data(chat, "m.marked_unread", json!({"unread": true}));
        script.room_changes.lock().unwrap().clear();
        let session = Session::ready(Script { inbox, ..script }).await;
        let marked = || session.chat(chat).unwrap().marked_unread;
        assert!(marked());
        session.backend.mark_read(chat).await.unwrap();
        assert!(!marked(), "{chat}");
        assert_eq!(session.requests("/read_markers").len(), 1);
        let (address, data) = (session.bodies("inbox_state"), session.bodies("/account_data/m.marked_unread"));
        if beeper {
            assert_eq!(address, [json!({"marked_unread": false})]);
        }
        if !inbox {
            assert!(data.iter().all(|data| data["unread"] == false) && !data.is_empty(), "{data:?}");
        }
        assert!(beeper || data.len() == 1, "{data:?}");
        // Read again there is nothing to clear.
        session.settled().await;
        let before = session.requests("unread").len() + session.requests("inbox_state").len();
        session.backend.mark_read(chat).await.unwrap();
        assert_eq!(session.requests("unread").len() + session.requests("inbox_state").len(), before);
        session.backend.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn receipts_are_compared_by_server_order() {
    let session = Session::ready(beeper_script(&[])).await;
    let mut rooms = json!({CHAT: {"timeline": {"limited": false, "events": [
        // It came late, with the time it has on the other network.
        placed(message("$late:test", ANA, 9000, "one"), 15),
        placed(message("$last:test", ANA, 8000, "two"), 20),
    ]}}});
    rooms[CHAT]["ephemeral"]["events"] =
        json!([{"type": "m.receipt", "content": {"$last:test": {"m.read": {MINE: {"ts": 9999}}}}}]);
    session.script.updates.lock().unwrap().push(rooms);
    wait_for("the messages", || stored(&session.host, "$last:test").is_some()).await;
    assert_eq!(session.chat(CHAT).unwrap().unread, 0);
    let notified = session.host.notified.lock().unwrap().clone();
    assert!(!notified.iter().any(|id| id == "$late:test" || id == "$last:test"), "{notified:?}");
    // They stand as the server has them.
    let order = |id: &str| stored(&session.host, id).unwrap().order;
    assert_eq!((order("$late:test"), order("$last:test")), (15, 20));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_that_is_signed_out_closes_its_chats() {
    let bridge = |state: &str| json!({"bridgeState": {"stateEvent": "RUNNING", "bridgeType": "whatsapp"},
        "remoteState": {"1": {"state_event": state}}});
    let whoami = |bridges: Value| json!({"user": {"bridges": bridges}, "userInfo": {}});
    let script = beeper_script(&[]);
    *script.whoami.lock().unwrap() = whoami(json!({"one": bridge("BAD_CREDENTIALS"), "two": bridge("CONNECTED")}));
    let session = Session::ready(script).await;
    let closed = || session.chat(CHAT).unwrap().closed.map(|closed| closed.reason);
    let told = || session.host.bridges.lock().unwrap().last().map(Vec::len);
    // One of the two ways there works.
    wait_for("the networks", || told() == Some(2)).await;
    assert_eq!(closed(), None);
    *session.script.whoami.lock().unwrap() = whoami(json!({"one": bridge("BAD_CREDENTIALS")}));
    wait_for("the end of the connection", || closed().as_deref() == Some("bridge")).await;

    // What fails without a reason meanwhile never went out.
    session.text(CHAT, "hello", "local-1").await.unwrap();
    let mut no = bridge_status("$no:test", "$sent:test", json!({"status": "FAIL_RETRIABLE"}));
    no["sender"] = json!(BRIDGE);
    session.update(CHAT, json!([no]));
    wait_for("the failure", || !session.host.outcomes.lock().unwrap().is_empty()).await;
    assert_eq!(session.host.outcomes.lock().unwrap()[0].2, Some((fail::BRIDGE_DOWN, None)));

    // Without an answer nothing changes.
    *session.script.whoami.lock().unwrap() = Value::Null;
    wait_for("nothing to show", || told() == Some(0)).await;
    assert_eq!(closed().as_deref(), Some("bridge"));
    *session.script.whoami.lock().unwrap() = whoami(json!({"one": bridge("CONNECTED")}));
    wait_for("the connection", || closed().is_none()).await;
    session.backend.disconnect().await;
}

mod admin;
mod around;
mod changes;
mod contacts;
mod entering;
mod kinds;
mod packs;
mod pages;
mod people;
mod pins;
mod replaced;
