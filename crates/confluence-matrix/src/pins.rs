//! The messages at the top of a chat, and what became of one: who has it, who
//! has read it and who reacted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use confluence_core::backend::Refused;
use confluence_core::model::{Message, MessageInfo, Receipt, Timestamp, cap};
use matrix_sdk::Room;
use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
use matrix_sdk::ruma::{EventId, OwnedEventId, UserId};
use serde_json::{Value, json};

use crate::backend::{Session, event_id};
use crate::links::ReadUpTo;
use crate::mapping::{author, is_bridge_bot, localpart};
use crate::rooms::tidy;
use crate::sync::now;
use crate::timeline::{ADDRESS, CUSTOM};
use crate::{errors, raw, say};

pub const PINNED: &str = "m.room.pinned_events";
/// Note with the messages of a chat that were last shown as pinned.
pub const PINS: &str = "pins:";
/// Pinned messages that are fetched when they are not stored.
const FETCHED: usize = 20;
/// How long it is kept whom a message reached.
pub const REACHED_KEPT: Timestamp = 30 * 24 * 60 * 60 * 1000;

/// The receipts that one content has for the chat as a whole and not for a
/// thread: the event, who read up to it and when.
fn readers(content: &Value) -> Vec<(&str, &str, Option<Timestamp>)> {
    let mut found = Vec::new();
    for (event, receipts) in content.as_object().into_iter().flatten() {
        for (user, receipt) in receipts["m.read"].as_object().into_iter().flatten() {
            if receipt["thread_id"].as_str().is_none_or(|thread| thread == "main") {
                found.push((event.as_str(), user.as_str(), receipt["ts"].as_i64()));
            }
        }
    }
    found
}

/// The list of a room's pinned messages after a change, or nothing when it
/// stays the same. Without a message all of them go.
fn changed_pins(before: &[String], message: Option<&str>, pinned: bool) -> Option<Vec<String>> {
    let mut pins = before.to_vec();
    match message {
        None => pins.clear(),
        Some(message) if pinned => {
            if !pins.iter().any(|pin| pin == message) {
                pins.push(message.to_string());
            }
        }
        Some(message) => pins.retain(|pin| pin != message),
    }
    (pins != before).then_some(pins)
}

impl Session {
    /// The pinned messages of a room, the newest last.
    pub fn pins(&self, room: &Room) -> Vec<OwnedEventId> {
        room.pinned_event_ids().unwrap_or_default()
    }

    /// Marks the messages that are pinned now, and takes the mark off the ones
    /// that were.
    fn mark_pins(&self, chat: &str, pins: &[String]) {
        let note = format!("{PINS}{chat}");
        let before = self.links.note(&note);
        let before: Vec<String> = before.and_then(|ids| serde_json::from_str(&ids).ok()).unwrap_or_default();
        let marked = |id: &String, pinned: bool| {
            let message = self.host.get_message(&self.account, chat, id)?;
            (message.pinned != pinned).then_some(Message { pinned, ..message })
        };
        let gone = before.iter().filter(|id| !pins.contains(id)).filter_map(|id| marked(id, false));
        let changed: Vec<Message> = gone.chain(pins.iter().filter_map(|id| marked(id, true))).collect();
        if !changed.is_empty() {
            self.host.upsert_messages(changed);
        }
        if before != pins {
            self.links.set_note(&note, &json!(pins).to_string());
        }
    }

    /// The room tells which messages are pinned.
    pub fn show_pins(&self, room: &Room) {
        let pins: Vec<String> = self.pins(room).iter().map(ToString::to_string).collect();
        self.mark_pins(room.room_id().as_str(), &pins);
    }

    /// Fetches the pinned messages of a chat that are not stored, the newest
    /// first.
    pub fn fetch_pins(self: &Arc<Self>, room: &Room) {
        let chat = room.room_id().as_str();
        let missing = |id: &OwnedEventId| {
            let known = self.host.get_message(&self.account, chat, id.as_str()).is_some();
            !known && self.first_attempt(&format!("{PINS}{id}"))
        };
        let missing: Vec<OwnedEventId> = self.pins(room).into_iter().rev().take(FETCHED).filter(missing).collect();
        if missing.is_empty() {
            return;
        }
        let (session, room) = (self.clone(), room.clone());
        self.spawn(async move {
            for id in missing {
                match room.load_or_fetch_event(&id, None).await {
                    Ok(event) => session.store_window(&room, &[event], &[]).await,
                    Err(e) => {
                        log::debug!("[matrix] pinned message {id}: {e}");
                        if !errors::absent(&e) {
                            session.try_later(&format!("{PINS}{id}"));
                        }
                    }
                }
            }
        });
    }

    /// Pins a message for everybody, or no longer. An empty id takes all of
    /// them down.
    pub async fn pin_message(&self, chat: &str, message: &str, pinned: bool, only_me: bool) -> Result<()> {
        // Matrix has no pins but those of the room.
        if only_me {
            return Err(Refused(say::NOT_HERE.into()).into());
        }
        self.check(chat, cap::MSG_PIN)?;
        let message = match message {
            "" if pinned => bail!("no message to pin"),
            "" => None,
            message => Some(event_id(message)?.to_string()),
        };
        // The others would look for it in a room that does not have it.
        let old = |id: &String| self.host.get_message(&self.account, chat, id).is_some_and(|message| message.frozen);
        if pinned && message.as_ref().is_some_and(old) {
            return Err(Refused(say::NOT_HERE.into()).into());
        }
        let room = self.room(chat)?;
        let known = json!({"pinned": self.pins(&room)});
        let mut pins = Vec::new();
        let changed = self.rewrite(&room, PINNED, known, |content| {
            let before = content["pinned"].as_array().into_iter().flatten().filter_map(Value::as_str);
            pins = before.map(str::to_string).collect();
            pins = changed_pins(&pins, message.as_deref(), pinned)?;
            Some(json!({"pinned": pins}))
        });
        if changed.await? {
            self.mark_pins(chat, &pins);
        }
        Ok(())
    }

    /// Keeps who has read a chat up to where. `times` are the ones of the
    /// events that are at hand.
    pub async fn note_readers(&self, room: &Room, content: &Value, times: &HashMap<&EventId, Timestamp>) {
        let bots = self.bots(room).await;
        let mut read = Vec::new();
        for (event, user, ts) in readers(content) {
            if user == self.me || bots.contains(user) || self.beeper && is_bridge_bot(user) {
                continue;
            }
            let Ok(id) = <&EventId>::try_from(event) else { continue };
            let at = match times.get(id) {
                Some(at) => Some(*at),
                None => self.event_time(room, id).await,
            };
            // Nothing can be said of an event that is not here.
            let Some(at) = at else { continue };
            read.push(ReadUpTo { user: user.into(), event: event.into(), ts: ts.unwrap_or(at), at });
        }
        self.links.save_readers(room.room_id().as_str(), &read);
    }

    /// Some people as the details of a message show them.
    async fn receipts_of(self: &Arc<Self>, room: &Room, people: Vec<(String, Option<Timestamp>)>) -> Vec<Receipt> {
        let names = self.names(room, people.iter().map(|(user, _)| user.as_str())).await;
        let mut pictures = Vec::with_capacity(people.len());
        for (user, _) in &people {
            let member = match <&UserId>::try_from(user.as_str()) {
                Ok(id) => room.get_member_no_sync(id).await.ok().flatten(),
                Err(_) => None,
            };
            pictures.push(member.and_then(|member| member.avatar_url().map(ToOwned::to_owned)));
        }
        let pictures = self.small_pictures(room.room_id().as_str(), pictures);
        let receipt = |((user, ts), avatar): ((String, Option<Timestamp>), Option<String>)| Receipt {
            name: names.get(&user).map(|name| tidy(name)).unwrap_or_else(|| localpart(&user).to_string()),
            user,
            avatar,
            ts,
            emoji: None,
        };
        people.into_iter().zip(pictures).map(receipt).collect()
    }

    /// Who has a message, who has read it and who reacted.
    pub async fn message_info(self: &Arc<Self>, chat: &str, message: &str) -> Result<MessageInfo> {
        let room = self.room(chat)?;
        let stored = self.host.get_message(&self.account, chat, message).context(say::NOT_FOUND)?;
        let id = stored.id.as_str();
        let reactions = self.links.reactions_to(chat, id);
        let mut times = Vec::with_capacity(reactions.len());
        for (event, _, _) in &reactions {
            times.push(match EventId::parse(event) {
                Ok(event) => self.event_time(&room, &event).await,
                Err(_) => None,
            });
        }
        let people = reactions.iter().zip(times).map(|((_, user, _), ts)| (user.clone(), ts)).collect();
        let mut reacted = self.receipts_of(&room, people).await;
        for (receipt, (.., key)) in reacted.iter_mut().zip(reactions) {
            receipt.emoji = Some(if key.starts_with(ADDRESS) { format!("{CUSTOM}{key}") } else { key });
        }
        let edits = self.links.edits_of(chat, id, author(&stored.sender));
        let mut info = MessageInfo {
            account: self.account.clone(),
            chat: chat.to_string(),
            message: message.to_string(),
            sent: Some(stored.ts),
            reactions: reacted,
            edited: edits.iter().filter(|edit| !edit.quiet).map(|edit| edit.ts).max(),
            ..Default::default()
        };
        // Whether others have what somebody else wrote is not told.
        if !stored.outgoing {
            return Ok(info);
        }

        let bots = self.bots(&room).await;
        let is_somebody = |user: &str| user != self.me && !bots.contains(user) && !(self.beeper && is_bridge_bot(user));
        // A receipt covers all that came before it.
        let mut read: HashMap<String, Timestamp> = self.links.readers(chat, stored.ts).into_iter().collect();
        if let Ok(event) = EventId::parse(id) {
            // One from before this program kept them.
            for thread in [ReceiptThread::Unthreaded, ReceiptThread::Main] {
                let told = room.load_event_receipts(ReceiptType::Read, &thread, &event).await.unwrap_or_default();
                for (user, receipt) in told {
                    let ts = receipt.ts.map_or(stored.ts, |ts| ts.get().into());
                    read.entry(user.to_string()).or_insert(ts);
                }
            }
        }
        let mut read: Vec<(String, Option<Timestamp>)> =
            read.into_iter().filter(|(user, _)| is_somebody(user)).map(|(user, ts)| (user, Some(ts))).collect();
        read.sort_by(|(user, ts), (other, later)| (ts, user).cmp(&(later, other)));

        let mut delivered = None;
        if self.bridge(&room).await.network.is_some() {
            let reached = self.links.reached(chat, id);
            // Some networks never tell it, and after a while it is not kept.
            let told = !reached.is_empty() || stored.ts > now() - REACHED_KEPT && self.links.tells_reached(chat);
            delivered = told.then(|| reached.into_iter().filter(|user| is_somebody(user)).collect::<Vec<_>>());
        }
        if !self.is_direct(&room) {
            let have: HashSet<&String> =
                read.iter().map(|(user, _)| user).chain(delivered.iter().flatten()).collect();
            let others = self.people_count(&room, false).await.saturating_sub(1);
            info.remaining = Some(others.saturating_sub(have.len() as u32));
        }
        info.read = Some(self.receipts_of(&room, read).await);
        if let Some(delivered) = delivered {
            let delivered = delivered.into_iter().map(|user| (user, None)).collect();
            info.delivered = Some(self.receipts_of(&room, delivered).await);
        }
        Ok(info)
    }

    /// Changes a state event of a room that is written whole, from what it is
    /// now. That comes from the server: what is `known` here may be older than
    /// what was written last. `change` returns nothing when all is as it
    /// should be. Returns whether something was written.
    pub async fn rewrite(
        &self,
        room: &Room,
        kind: &str,
        known: Value,
        change: impl FnOnce(&Value) -> Option<Value>,
    ) -> Result<bool> {
        let id = room.room_id().as_str();
        let one = crate::backend::lock(&self.rewriting).entry(id.to_string()).or_default().clone();
        let _one = one.lock().await;
        let path = ["_matrix", "client", "v3", "rooms", id, "state", kind];
        let now = match raw::ask(&self.client, raw::Method::GET, &path, &[], None).await {
            Ok(content) => content,
            Err(e) if e.absent() => known,
            Err(e) => return Err(e.refused().context(say::NOT_CHANGED)),
        };
        let Some(content) = change(&now) else { return Ok(false) };
        let sent = room.send_state_event_raw(kind, "", content).await;
        sent.map_err(errors::refused).context(say::NOT_CHANGED)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_goes_to_the_end_and_once() {
        let pins = |ids: &[&str]| ids.iter().map(ToString::to_string).collect::<Vec<_>>();
        let before = pins(&["$a", "$b"]);
        assert_eq!(changed_pins(&before, Some("$c"), true), Some(pins(&["$a", "$b", "$c"])));
        assert_eq!(changed_pins(&before, Some("$a"), true), None);
        assert_eq!(changed_pins(&before, Some("$a"), false), Some(pins(&["$b"])));
        assert_eq!(changed_pins(&before, None, false), Some(Vec::new()));
        assert_eq!(changed_pins(&[], None, false), None);
    }

    #[test]
    fn a_receipt_in_a_thread_is_not_of_the_chat() {
        let content = json!({"$a": {
            "m.read": {"@ana:x": {"ts": 7}, "@eva:x": {"ts": 8, "thread_id": "$t"}, "@luis:x": {"thread_id": "main"}},
            "m.read.private": {"@me:x": {"ts": 9}},
        }});
        assert_eq!(readers(&content), [("$a", "@ana:x", Some(7)), ("$a", "@luis:x", None)]);
    }
}
