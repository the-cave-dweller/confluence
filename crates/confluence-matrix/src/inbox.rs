//! Where a chat stands in the list of the account: archived, at the top, muted,
//! marked unread. Written where the other programs of the account look for it,
//! and read from there.
//!
//! Beeper has places of its own for most of it, and its server gives every
//! event a number, by which its programs tell what is newer than what.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use matrix_sdk::Room;
use matrix_sdk::notification_settings::RoomNotificationMode;
use matrix_sdk::ruma::api::client::push::{delete_pushrule, set_pushrule};
use matrix_sdk::ruma::events::tag::{TagInfo, TagName};
use matrix_sdk::ruma::events::{GlobalAccountDataEventType, RoomAccountDataEventType};
use matrix_sdk::ruma::push::{NewPushRule, NewSimplePushRule, RuleKind};
use matrix_sdk::ruma::serde::Raw;
use serde_json::{Value, json};
use confluence_core::backend::Refused;
use confluence_core::model::Timestamp;

use crate::backend::Session;
use crate::links::Order;
use crate::rooms::pin_places;
use crate::sync::now;
use crate::{errors, mapping, raw, say};

/// Room data that says up to where a chat is archived.
pub const DONE: &str = "com.beeper.inbox.done";
/// Room data with the end of a mute.
pub const MUTE: &str = "com.beeper.mute";
/// Room data with the mark set by hand.
pub const MARK: &str = "m.marked_unread";
pub const TAGS: &str = "m.tag";
/// Data of the account with the order of the chats at the top.
pub const TOP_ORDER: &str = "com.beeper.favourites_order";
/// Data of the account that says whether archiving a chat reads it.
const READ_ON_ARCHIVE: &str = "com.beeper.mark_read_when_archive";
pub const PUSH_RULES: &str = "m.push_rules";
/// Place of a chat of which no event is known: before every event. A guess too
/// far ahead would keep the chat archived whatever comes.
const NO_ORDER: i64 = -9_007_199_254_740_991;
/// How long what was written here is believed without it coming back.
const ECHO: Duration = Duration::from_secs(60);
/// Distance to the first of the chats at the top, for one put before it, and
/// the least that may be left between two.
const STEP: f64 = 0.05;
const NARROWEST: f64 = 0.000_001;

/// What the server was told and has not sent back yet. Until it does, the
/// store of the library still has what was there before.
pub struct Written {
    /// Nothing for the data of the account.
    chat: Option<String>,
    kind: String,
    content: Value,
    at: Instant,
}

/// The tags of a room that say where its chat goes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tags {
    /// At the top, with its number if it has one.
    pub favourite: Option<Option<f64>>,
    pub low_priority: bool,
}

/// The mark set by hand: whether it is on, and when it was last changed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Mark {
    unread: bool,
    ts: Option<Timestamp>,
}

/// Whether a chat of Beeper is archived. `done` is what was written when it
/// was, and `last` has the newest message that makes a chat news again. Such a
/// message brings the chat back by itself, without anybody writing anything.
fn is_archived(done: &Value, pinned: bool, mark: Mark, last: &Order, now: Timestamp) -> bool {
    if pinned {
        return false;
    }
    if let Some(at) = done.get("at_order").and_then(Value::as_i64) {
        return last.counted.is_none_or(|counted| at >= counted);
    }
    let Some(at) = done.get("updated_ts").and_then(Value::as_i64) else { return false };
    let newer = |than: Option<Timestamp>| than.is_none_or(|than| at >= than);
    at <= now && !mark.unread && newer(last.counted_ts) && newer(mark.ts)
}

/// The numbers to write for chats to stand in the order given, each with the
/// index of its chat. Those that already do among themselves keep theirs.
fn renumbered(orders: &[Option<f64>]) -> Vec<(usize, f64)> {
    between(orders).unwrap_or_else(|| {
        let share = 1.0 / (orders.len() + 1) as f64;
        (0..orders.len()).map(|i| (i, (i + 1) as f64 * share)).collect()
    })
}

/// The same with the numbers between those that stay, or nothing when one is
/// missing or there is no room left between two.
fn between(orders: &[Option<f64>]) -> Option<Vec<(usize, f64)>> {
    let orders: Vec<f64> = orders.iter().copied().collect::<Option<_>>()?;
    let kept = longest_rise(&orders);
    let mut changed = Vec::new();
    let mut before = 0.0;
    for (i, order) in orders.iter().enumerate() {
        let next = kept.iter().find(|kept| **kept >= i).map_or(1.0, |kept| orders[*kept]);
        if kept.contains(&i) {
            // The first may well be at the very start.
            if i > 0 && order - before < NARROWEST {
                return None;
            }
            before = *order;
            continue;
        }
        let middle = (before + next) / 2.0;
        if middle - before < NARROWEST || next - middle < NARROWEST {
            return None;
        }
        changed.push((i, middle));
        before = middle;
    }
    Some(changed)
}

/// Indices of the longest run of numbers that grow, not all beside each other.
fn longest_rise(numbers: &[f64]) -> Vec<usize> {
    // For each number, the longest run that ends in it.
    let mut runs: Vec<Vec<usize>> = Vec::with_capacity(numbers.len());
    for (i, number) in numbers.iter().enumerate() {
        let before = runs.iter().filter(|run| run.last().is_some_and(|last| numbers[*last] < *number));
        let mut run = before.max_by_key(|run| run.len()).cloned().unwrap_or_default();
        run.push(i);
        runs.push(run);
    }
    // Of two as long, the one that ends first: less is left to move after it.
    runs.into_iter().rev().max_by_key(Vec::len).unwrap_or_default()
}

/// The order of the chats at the top with one added or taken out, or nothing
/// when that changes nothing or the data is not to be touched.
fn with_pin(content: &Value, room: &str, pinned: bool) -> Option<Value> {
    let mut lists = editable(content)?;
    let mut changed = false;
    if pinned {
        let list = lists.entry("Inbox").or_insert_with(|| json!([])).as_array_mut()?;
        if !list.iter().any(|id| id == room) {
            list.insert(0, room.into());
            changed = true;
        }
    } else {
        for list in lists.values_mut().filter_map(Value::as_array_mut) {
            let before = list.len();
            list.retain(|id| id != room);
            changed |= list.len() != before;
        }
    }
    changed.then_some(Value::Object(lists))
}

/// The same with the chats in a new order. Rooms that are in the list and are
/// not known here stay in it, after them.
fn with_order(content: &Value, chats: &[String]) -> Option<Value> {
    let mut lists = editable(content)?;
    let known = |id: &&Value| id.as_str().is_some_and(|id| chats.iter().any(|chat| chat == id));
    let others: Vec<Value> = match lists.get("Inbox") {
        Some(list) => list.as_array()?.iter().filter(|id| !known(id)).cloned().collect(),
        None => Vec::new(),
    };
    let list = chats.iter().map(|chat| Value::from(chat.as_str())).chain(others).collect();
    lists.insert("Inbox".into(), list);
    Some(Value::Object(lists))
}

/// Shared data as it may be changed and written back: never when it is
/// encrypted, which here it cannot be read.
fn editable(content: &Value) -> Option<serde_json::Map<String, Value>> {
    match content {
        Value::Null => Some(serde_json::Map::new()),
        Value::Object(content) if !content.contains_key("encrypted") => Some(content.clone()),
        _ => None,
    }
}

impl Session {
    fn written(&self, chat: Option<&str>, kind: &str) -> Option<Value> {
        let written = self.unconfirmed();
        let found = written.iter().find(|w| w.chat.as_deref() == chat && w.kind == kind && w.at.elapsed() < ECHO);
        found.map(|w| w.content.clone())
    }

    fn wrote(&self, chat: Option<&str>, kind: &str, content: Value) {
        self.heard(chat, kind);
        let (chat, kind) = (chat.map(str::to_string), kind.to_string());
        self.unconfirmed().push(Written { chat, kind, content, at: Instant::now() });
    }

    /// The server told what data of a room or of the account is now.
    pub fn heard(&self, chat: Option<&str>, kind: &str) {
        self.unconfirmed().retain(|w| w.at.elapsed() < ECHO && !(w.chat.as_deref() == chat && w.kind == kind));
        if kind == TAGS || kind == TOP_ORDER {
            self.forget_pin_places();
        }
    }

    /// The push rules came: they have the ones written here.
    pub fn heard_rules(&self) {
        self.unconfirmed().retain(|w| w.kind != PUSH_RULES);
    }

    /// Whether the rule that silences a room was written or deleted just now.
    pub fn written_rule(&self, chat: &str) -> Option<bool> {
        self.written(Some(chat), PUSH_RULES)?.as_bool()
    }

    pub async fn room_data(&self, room: &Room, kind: &str) -> Option<Value> {
        if let Some(content) = self.written(Some(room.room_id().as_str()), kind) {
            return Some(content);
        }
        let raw = room.account_data(RoomAccountDataEventType::from(kind)).await;
        raw.ok().flatten()?.get_field("content").ok().flatten()
    }

    pub async fn write_room_data(&self, room: &Room, kind: &str, content: Value) -> Result<()> {
        let raw = Raw::new(&content)?.cast_unchecked();
        let written = room.set_account_data_raw(RoomAccountDataEventType::from(kind), raw).await;
        written.map_err(errors::refused).context(say::NOT_CHANGED)?;
        self.wrote(Some(room.room_id().as_str()), kind, content);
        Ok(())
    }

    /// Data of the account as the last sync left it.
    async fn data(&self, kind: &str) -> Option<Value> {
        if let Some(content) = self.written(None, kind) {
            return Some(content);
        }
        let raw = self.client.account().account_data_raw(GlobalAccountDataEventType::from(kind)).await;
        raw.ok().flatten()?.deserialize_as_unchecked().ok()
    }

    /// The same as the server has it now, which is what a change starts from.
    async fn fetch_data(&self, kind: &str) -> Result<Value> {
        let raw = self.client.account().fetch_account_data(GlobalAccountDataEventType::from(kind)).await;
        match raw.map_err(errors::refused).context(say::NOT_CHANGED)? {
            Some(raw) => Ok(raw.deserialize_as_unchecked()?),
            None => Ok(Value::Null),
        }
    }

    async fn write_data(&self, kind: &str, content: Value) -> Result<()> {
        let raw = Raw::new(&content)?.cast_unchecked();
        let written = self.client.account().set_account_data_raw(GlobalAccountDataEventType::from(kind), raw).await;
        written.map_err(errors::refused).context(say::NOT_CHANGED)?;
        self.wrote(None, kind, content);
        Ok(())
    }

    pub async fn tags(&self, room: &Room) -> Tags {
        if let Some(tags) = self.written(Some(room.room_id().as_str()), TAGS) {
            let order = |tag: &Value| tag.get("order").and_then(Value::as_f64);
            return Tags {
                favourite: tags.get("m.favourite").map(order),
                low_priority: tags.get("m.lowpriority").is_some(),
            };
        }
        let mut found = Tags { favourite: None, low_priority: room.is_low_priority() };
        if room.is_favourite() {
            let tags = room.tags().await.ok().flatten().unwrap_or_default();
            found.favourite = Some(tags.get(&TagName::Favorite).and_then(|tag| tag.order));
        }
        found
    }

    /// Puts one of the two tags that say where a chat goes, or takes it off.
    /// The other one goes with it: a chat is not in both places.
    async fn write_tag(&self, room: &Room, tag: TagName, info: Option<TagInfo>) -> Result<()> {
        let mut tags = self.tags(room).await;
        let done = |result: matrix_sdk::Result<()>| result.map_err(errors::refused).context(say::NOT_CHANGED);
        let wrote = |tags: Tags| {
            let mut content = json!({});
            if let Some(order) = tags.favourite {
                content["m.favourite"] = order.map_or_else(|| json!({}), |order| json!({"order": order}));
            }
            if tags.low_priority {
                content["m.lowpriority"] = json!({});
            }
            self.wrote(Some(room.room_id().as_str()), TAGS, content);
        };
        let favourite = tag == TagName::Favorite;
        match info {
            Some(info) => {
                let order = info.order;
                done(room.set_tag(tag, info).await.map(drop))?;
                let (other, had) = if favourite {
                    tags.favourite = Some(order);
                    (TagName::LowPriority, tags.low_priority)
                } else {
                    tags.low_priority = true;
                    (TagName::Favorite, tags.favourite.is_some())
                };
                wrote(tags);
                if had {
                    done(room.remove_tag(other).await.map(drop))?;
                    if favourite { tags.low_priority = false } else { tags.favourite = None }
                    wrote(tags);
                }
            }
            None => {
                done(room.remove_tag(tag).await.map(drop))?;
                if favourite { tags.favourite = None } else { tags.low_priority = false }
                wrote(tags);
            }
        }
        Ok(())
    }

    /// The places of the chats at the top, worked out once until one changes.
    pub async fn pin_places(&self) -> std::collections::HashMap<String, u32> {
        if let Some(places) = self.kept_pin_places() {
            return places;
        }
        let mut pinned = Vec::new();
        for room in self.client.joined_rooms() {
            // One that was replaced has no place of its own.
            if let Some(order) = self.tags(&room).await.favourite
                && self.links.replaced(room.room_id().as_str()).is_none()
            {
                pinned.push((room.room_id().to_string(), order));
            }
        }
        let listed = if self.beeper { self.data(TOP_ORDER).await.unwrap_or_default() } else { Value::Null };
        let listed = listed["Inbox"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let places = pin_places(pinned, &listed.map(str::to_string).collect::<Vec<_>>());
        self.keep_pin_places(places.clone());
        places
    }

    /// The mark set by hand, and when it was last changed where that is told.
    pub async fn unread_mark(&self, room: &Room) -> (bool, Option<Timestamp>) {
        let content = self.room_data(room, MARK).await.unwrap_or_default();
        let unread = content["unread"].as_bool().unwrap_or_else(|| room.is_marked_unread());
        (unread, content["ts"].as_i64())
    }

    pub async fn is_archived(&self, room: &Room, pinned: bool, unread: bool, marked: Option<Timestamp>) -> bool {
        let Some(done) = self.room_data(room, DONE).await else { return false };
        let last = self.order(room).await;
        is_archived(&done, pinned, Mark { unread, ts: marked }, &last, now())
    }

    /// Notes how far the events of a chat go in the order of the server.
    pub fn note_order(&self, chat: &str, events: &[Value]) {
        if !self.beeper {
            return;
        }
        let mut order = Order::default();
        for event in events.iter().filter(|event| mapping::makes_a_message(event)) {
            let Some(place) = mapping::server_order(event) else { continue };
            if Some(place) > order.shown {
                (order.shown, order.shown_event) = (Some(place), event["event_id"].as_str().map(str::to_string));
            }
            if mapping::counts(event, self.me.as_str()) && Some(place) > order.counted {
                (order.counted, order.counted_ts) = (Some(place), event["origin_server_ts"].as_i64());
            }
        }
        if order.shown.is_some() {
            self.links.raise_order(chat, order);
        }
    }

    /// How far a chat goes. What was stored before this was noted is looked
    /// at once.
    async fn order(&self, room: &Room) -> Order {
        let chat = room.room_id().as_str();
        let order = self.links.order(chat);
        if order != Order::default() || !self.first_attempt(&format!("order {chat}")) {
            return order;
        }
        match self.newest_stored(room).await {
            Ok(events) => self.note_order(chat, &events.iter().map(crate::sync::json).collect::<Vec<_>>()),
            Err(e) => log::debug!("[matrix] newest events of {chat}: {e:#}"),
        }
        self.links.order(chat)
    }

    /// Writes to the address where Beeper keeps the state of its inbox. False
    /// when the server has none for this room, and the data of the room is the
    /// place to write.
    async fn write_inbox(&self, room: &Room, state: &Value) -> Result<bool> {
        let (me, room) = (self.me.as_str(), room.room_id().as_str());
        let path = [
            "_matrix", "client", "unstable", "com.beeper.inbox", "user", me, "rooms", room, "inbox_state",
        ];
        let done = match raw::put(&self.client, &path, state).await {
            Ok(_) => true,
            Err(e) if e.absent() => false,
            Err(e) => return Err(e.refused()).context(say::NOT_CHANGED),
        };
        if self.inbox_answers(done) {
            let place = if done { "its own address" } else { "the data of the room" };
            log::info!("[matrix] {}: the inbox is written to {place}", self.account);
        }
        Ok(done)
    }

    pub async fn set_archived(self: &Arc<Self>, room: &Room, archived: bool) -> Result<()> {
        if !self.beeper {
            self.write_tag(room, TagName::LowPriority, archived.then(TagInfo::new)).await?;
        } else if archived {
            self.archive(room).await?;
        } else {
            self.write_room_data(room, DONE, json!({})).await?;
        }
        self.refresh_chat(room, 0, None).await;
        Ok(())
    }

    async fn archive(self: &Arc<Self>, room: &Room) -> Result<()> {
        // Beeper goes on showing one that is at the top.
        if self.tags(room).await.favourite.is_some() {
            self.set_pinned(room, false).await?;
        }
        let order = self.order(room).await;
        let done = json!({"at_order": order.shown.unwrap_or(NO_ORDER)});
        let mut state = json!({"done": done, "marked_unread": false});
        let reads = self.data(READ_ON_ARCHIVE).await.is_some_and(|data| data["enabled"] == true);
        if let Some(event) = order.shown_event.filter(|_| reads) {
            state["read_markers"] = json!({"m.fully_read": event});
            if self.host.settings().privacy.read_receipts {
                state["read_markers"]["m.read"] = event.into();
                state["read_markers"]["org.matrix.msc2285.hidden"] = false.into();
            }
        }
        if self.write_inbox(room, &state).await? {
            let chat = Some(room.room_id().as_str());
            self.wrote(chat, DONE, done);
            self.wrote(chat, MARK, json!({"unread": false, "ts": now()}));
            return Ok(());
        }
        let not_archived = |e: anyhow::Error| match e.downcast_ref::<Refused>() {
            Some(_) => Refused(say::NOT_ARCHIVED.into()).into(),
            None => e,
        };
        self.write_room_data(room, DONE, done).await.map_err(not_archived)?;
        if self.unread_mark(room).await.0 {
            self.write_room_data(room, MARK, json!({"unread": false, "ts": now()})).await?;
        }
        Ok(())
    }

    pub async fn set_pinned(self: &Arc<Self>, room: &Room, pinned: bool) -> Result<()> {
        let _editing = self.pin_edit.lock().await;
        let mut info = TagInfo::new();
        info.order = Some(if self.beeper { 1.0 } else { self.first_place().await });
        self.write_tag(room, TagName::Favorite, pinned.then_some(info)).await?;
        if self.beeper {
            // The tag is what pins; without its place the chat goes last.
            let placed = async {
                match with_pin(&self.fetch_data(TOP_ORDER).await?, room.room_id().as_str(), pinned) {
                    Some(content) => self.write_data(TOP_ORDER, content).await,
                    None => Ok(()),
                }
            };
            if let Err(e) = placed.await {
                log::warn!("[matrix] the order of the pinned chats of {}: {e:#}", self.account);
            }
        }
        self.refresh_chat(room, 0, None).await;
        self.refresh_pinned().await;
        Ok(())
    }

    /// Number for a chat that goes before the others at the top.
    async fn first_place(&self) -> f64 {
        let mut first = None;
        for room in self.client.joined_rooms() {
            if let Some(Some(order)) = self.tags(&room).await.favourite {
                first = Some(first.map_or(order, |first: f64| first.min(order)));
            }
        }
        first.map_or(0.5, |first| (first - STEP).max(0.0))
    }

    /// Puts the chats at the top in an order, given first one first.
    pub async fn order_pinned(self: &Arc<Self>, chats: &[String]) -> Result<()> {
        let _editing = self.pin_edit.lock().await;
        if self.beeper {
            let content = with_order(&self.fetch_data(TOP_ORDER).await?, chats);
            let content = content.ok_or_else(|| anyhow!(Refused(say::REFUSED.into())))?;
            self.write_data(TOP_ORDER, content).await?;
        } else {
            let mut rooms = Vec::with_capacity(chats.len());
            for chat in chats {
                let room = self.room(chat)?;
                let order = self.tags(&room).await.favourite.flatten();
                rooms.push((room, order));
            }
            let orders: Vec<Option<f64>> = rooms.iter().map(|(_, order)| *order).collect();
            for (i, order) in renumbered(&orders) {
                let mut info = TagInfo::new();
                info.order = Some(order);
                self.write_tag(&rooms[i].0, TagName::Favorite, Some(info)).await?;
            }
        }
        self.refresh_pinned().await;
        Ok(())
    }

    /// `until` as `Backend::set_muted` has it.
    pub async fn set_muted(self: &Arc<Self>, room: &Room, until: Option<Timestamp>) -> Result<()> {
        let id = room.room_id();
        let ends = until.filter(|until| *until > 0);
        let settings = self.notification_settings().await;
        match until {
            // Beeper's server looks at a rule of this kind, and its programs at
            // the data.
            Some(_) if self.beeper => {
                let rule = NewPushRule::Room(NewSimplePushRule::new(id.to_owned(), Vec::new()));
                let sent = self.client.send(set_pushrule::v3::Request::new(rule)).await;
                sent.map_err(|e| errors::refused(e.into())).context(say::NOT_CHANGED)?;
            }
            Some(_) => {
                let set = settings.set_room_notification_mode(id, RoomNotificationMode::Mute).await;
                set.context(say::NOT_CHANGED)?;
            }
            None => {
                let mode = settings.get_user_defined_room_notification_mode(id).await;
                if !self.beeper || mode == Some(RoomNotificationMode::Mute) {
                    settings.delete_user_defined_room_rules(id).await.context(say::NOT_CHANGED)?;
                }
                if self.beeper {
                    let rule = delete_pushrule::v3::Request::new(RuleKind::Room, id.to_string());
                    match self.client.send(rule).await {
                        Err(e) if !raw::not_found(&e) => {
                            return Err(errors::refused(e.into())).context(say::NOT_CHANGED);
                        }
                        _ => {}
                    }
                }
            }
        }
        if self.beeper {
            self.wrote(Some(id.as_str()), PUSH_RULES, until.is_some().into());
            let end = if until.is_some() { ends.unwrap_or(-1) } else { 0 };
            self.write_room_data(room, MUTE, json!({"muted_until": end})).await?;
        }
        self.refresh_chat(room, 0, None).await;
        if let Some(mut chat) = self.host.get_chat(&self.account, id.as_str())
            && chat.muted
            && chat.muted_until != ends
        {
            chat.muted_until = ends;
            self.host.upsert_chat(chat);
        }
        self.mute_ends(ends);
        Ok(())
    }

    /// Lifts the mutes whose time has passed: a push rule has no end, and goes
    /// on silencing the chat on the other devices of the account.
    pub async fn end_mutes(self: Arc<Self>) {
        for room in self.client.joined_rooms() {
            let id = room.room_id().as_str();
            let chat = self.host.get_chat(&self.account, id).filter(|chat| !chat.muted_here);
            let end = if self.beeper {
                self.room_data(&room, MUTE).await.and_then(|data| data["muted_until"].as_i64())
            } else {
                chat.as_ref().filter(|chat| chat.muted).and_then(|chat| chat.muted_until)
            };
            let Some(end) = end.filter(|end| *end > 0 && chat.is_some()) else { continue };
            if end > now() {
                self.mute_ends(Some(end));
            } else if self.silenced(&room, false).await
                && let Err(e) = self.set_muted(&room, None).await
            {
                log::warn!("[matrix] the mute of {id} has ended and stays: {e:#}");
            }
        }
    }

    pub async fn set_unread(self: &Arc<Self>, room: &Room, unread: bool) -> Result<()> {
        self.mark_unread(room, unread).await?;
        self.refresh_chat(room, 0, None).await;
        Ok(())
    }

    /// The mark was taken off along with something else that was sent.
    pub async fn mark_cleared(self: &Arc<Self>, room: &Room) {
        self.wrote(Some(room.room_id().as_str()), MARK, json!({"unread": false}));
        self.refresh_chat(room, 0, None).await;
    }

    async fn mark_unread(&self, room: &Room, unread: bool) -> Result<()> {
        if !self.beeper {
            return self.write_room_data(room, MARK, json!({"unread": unread})).await;
        }
        // Beeper compares the time with the one of an archived chat.
        let mark = json!({"unread": unread, "ts": now()});
        if self.write_inbox(room, &json!({"marked_unread": unread})).await? {
            self.wrote(Some(room.room_id().as_str()), MARK, mark);
            return Ok(());
        }
        self.write_room_data(room, MARK, mark).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Timestamp = 1000;

    /// The newest message of somebody else has the place 7 and the time 500.
    fn last() -> Order {
        Order { shown: Some(9), shown_event: Some("$9".into()), counted: Some(7), counted_ts: Some(500) }
    }

    fn archived(done: Value) -> bool {
        is_archived(&done, false, Mark::default(), &last(), NOW)
    }

    #[test]
    fn at_order_equal_to_the_last_is_archived() {
        assert!(archived(json!({"at_order": 7})));
        assert!(archived(json!({"at_order": 8})));
        // With nothing that counts, whatever the place.
        assert!(is_archived(&json!({"at_order": NO_ORDER}), false, Mark::default(), &Order::default(), NOW));
    }

    #[test]
    fn a_newer_message_brings_it_back() {
        assert!(!archived(json!({"at_order": 6})));
        assert!(archived(json!({"updated_ts": 500})));
        assert!(!archived(json!({"updated_ts": 499})));
    }

    #[test]
    fn an_own_message_does_not() {
        // The chat goes up to 9, with a message of the account.
        let event = |id: &str, sender: &str, order: i64| {
            json!({"type": "m.room.message", "event_id": id, "sender": sender, "content": {"msgtype": "m.text"},
                "unsigned": {"com.beeper.hs.order": order}})
        };
        assert!(mapping::counts(&event("$1", "@ana:x", 7), "@me:x"));
        assert!(!mapping::counts(&event("$2", "@me:x", 9), "@me:x"));
        assert!(archived(json!({"at_order": 7})) && last().shown > Some(7));
    }

    #[test]
    fn a_pinned_chat_is_never_archived() {
        for done in [json!({"at_order": 9}), json!({"updated_ts": 900})] {
            assert!(is_archived(&done, false, Mark::default(), &last(), NOW));
            assert!(!is_archived(&done, true, Mark::default(), &last(), NOW));
        }
    }

    #[test]
    fn updated_ts_in_the_future_does_not_count() {
        assert!(archived(json!({"updated_ts": NOW})));
        assert!(!archived(json!({"updated_ts": NOW + 1})));
    }

    #[test]
    fn a_mark_newer_than_the_archive_brings_the_chat_back() {
        let marked = |done: Value, unread, ts| is_archived(&done, false, Mark { unread, ts: Some(ts) }, &last(), NOW);
        assert!(!marked(json!({"updated_ts": 600}), true, 550));
        assert!(!marked(json!({"updated_ts": 600}), false, 601));
        assert!(marked(json!({"updated_ts": 600}), false, 600));
        // By its place it stays: Beeper marks archived chats too.
        assert!(marked(json!({"at_order": 7}), true, 601));
    }

    #[test]
    fn an_empty_object_is_not_archived() {
        for done in [json!({}), json!(null), json!({"at_order": null}), json!({"encrypted": {}})] {
            assert!(!archived(done));
        }
    }

    #[test]
    fn one_moved_chat_changes_one_number() {
        let orders = |list: &[f64]| list.iter().copied().map(Some).collect::<Vec<_>>();
        assert_eq!(renumbered(&orders(&[0.1, 0.2, 0.3])), []);
        // The last one went to the front, the first one to the end, and one
        // from the end between two.
        assert_eq!(renumbered(&orders(&[0.75, 0.25, 0.5])), [(0, 0.125)]);
        assert_eq!(renumbered(&orders(&[0.5, 0.75, 0.25])), [(2, 0.875)]);
        assert_eq!(renumbered(&orders(&[0.25, 0.75, 0.5, 0.625])), [(1, 0.375)]);
        assert_eq!(renumbered(&[]), []);
    }

    #[test]
    fn numbers_without_room_between_them_are_spread() {
        let spread = vec![(0, 0.25), (1, 0.5), (2, 0.75)];
        assert_eq!(renumbered(&[Some(0.1), None, Some(0.3)]), spread);
        // Nothing fits between these two, nor before the very first place.
        assert_eq!(renumbered(&[Some(0.5), Some(0.9), Some(0.500_000_1), Some(0.6)]).len(), 4);
        assert_eq!(renumbered(&[Some(0.9), Some(0.0), Some(0.5)]), spread);
        // Those with the same one are put after the first.
        assert_eq!(renumbered(&[Some(0.5), Some(0.5)]), [(1, 0.75)]);
    }

    #[test]
    fn the_order_list_keeps_what_is_not_known() {
        let content = json!({"Inbox": ["!a", "!far", "!b"], "Work": ["!b", "!c"], "version": 2});
        let pinned = json!({"Inbox": ["!d", "!a", "!far", "!b"], "Work": ["!b", "!c"], "version": 2});
        assert_eq!(with_pin(&content, "!d", true), Some(pinned));
        let unpinned = json!({"Inbox": ["!a", "!far"], "Work": ["!c"], "version": 2});
        assert_eq!(with_pin(&content, "!b", false), Some(unpinned));
        assert_eq!(with_pin(&content, "!a", true), None);
        assert_eq!(with_pin(&content, "!z", false), None);
        assert_eq!(with_pin(&Value::Null, "!a", true), Some(json!({"Inbox": ["!a"]})));

        let order = ["!b", "!a"].map(str::to_string);
        let moved = json!({"Inbox": ["!b", "!a", "!far"], "Work": ["!b", "!c"], "version": 2});
        assert_eq!(with_order(&content, &order), Some(moved));
        // One that cannot be read here must not be replaced.
        for closed in [json!({"encrypted": {"ciphertext": "x"}}), json!({"Inbox": {"encrypted": {}}})] {
            assert_eq!((with_pin(&closed, "!a", true), with_order(&closed, &order)), (None, None));
        }
    }
}
