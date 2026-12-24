//! History sent by the phone: the first sync after linking, and older messages
//! asked for later.

use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::LazyHistorySync;
use whatsapp_rust::waproto::whatsapp::conversation::EndOfHistoryTransferType as End;

use crate::convert::{self, Action, Body};
use crate::jid;
use crate::shared::{Shared, check, now_ms};
use crate::store::{Entry, ME};

/// What a chunk contained.
#[derive(Default)]
pub struct Filed {
    messages: usize,
    more: Option<bool>,
}

/// A converted message waiting to be handed to the daemon.
struct Line {
    body: Body,
    status: Delivery,
    edited: bool,
    /// Service lines belong to nobody, whoever caused them.
    service: bool,
}

/// Something that changes a message elsewhere in the chunk.
enum Change {
    Edit { sender: String, from_me: bool, target: String, body: Box<Body> },
    Revoke { sender: String, from_me: bool, target: String },
}

impl Shared {
    pub fn on_history(&self, history: &LazyHistorySync) {
        let request = history.peer_data_request_session_id();
        let mut stream = history.stream();
        let mut filed = Filed::default();
        let mut chats = 0;
        let complete = loop {
            match stream.next_conversation() {
                Ok(Some(conversation)) => {
                    let part = self.on_conversation(&conversation, request.is_some());
                    chats += 1;
                    filed.messages += part.messages;
                    filed.more = part.more.or(filed.more);
                }
                Ok(None) => break true,
                Err(e) => {
                    log::warn!("[whatsapp] unreadable history chunk: {e}");
                    break false;
                }
            }
        };
        if complete {
            match stream.remainder() {
                Ok(rest) => self.on_history_extras(&rest),
                Err(e) => log::warn!("[whatsapp] unreadable history chunk: {e}"),
            }
        }
        log::info!("[whatsapp] history: {chats} chats, {} new messages", filed.messages);
        if let Some(request) = request {
            // Without a word from the phone, an empty answer means the end.
            self.answer_history(request, filed.more.unwrap_or(filed.messages > 0));
        }
    }

    fn on_history_extras(&self, rest: &wa::HistorySync) {
        for m in &rest.phone_number_to_lid_mappings {
            let pair = (m.pn_jid.as_deref().and_then(jid::parse), m.lid_jid.as_deref().and_then(jid::parse));
            if let (Some(pn), Some(lid)) = pair {
                self.learn_pair(&pn, &lid);
            }
        }
        self.on_sticker_lists(rest);
        for p in &rest.pushnames {
            if let Some(j) = p.id.as_deref().and_then(jid::parse) {
                self.learn_names(&self.canonical(&j), None, p.pushname.as_deref());
            }
        }
    }

    pub fn on_conversation(&self, c: &wa::Conversation, on_demand: bool) -> Filed {
        let Some(wire) = jid::parse(&c.id).filter(jid::is_chat) else { return Filed::default() };
        for other in [&c.pn_jid, &c.lid_jid].into_iter().flatten() {
            if let Some(j) = jid::parse(other) {
                self.learn_pair(&wire, &j);
            }
        }
        let chat = self.canonical(&wire);
        let name = c.name.as_deref().or(c.display_name.as_deref());
        if jid::kind(&chat) == ChatKind::Direct {
            self.learn_names(&chat, name, None);
        } else {
            let size = Some(c.participant.len() as u32).filter(|n| *n > 0);
            check("saving a group", self.store.set_group(&chat, name, size));
            self.refresh_name(&chat);
        }
        if let Some(seconds) = c.ephemeral_expiration {
            check("saving a timer", self.store.set_timer(&chat, seconds));
        }
        let more = c.end_of_history_transfer_type.and_then(|end| match end {
            End::COMPLETE_BUT_MORE_MESSAGES_REMAIN_ON_PRIMARY
            | End::COMPLETE_ON_DEMAND_SYNC_BUT_MORE_MSG_REMAIN_ON_PRIMARY => Some(true),
            End::COMPLETE_AND_NO_MORE_MESSAGE_REMAIN_ON_PRIMARY
            | End::COMPLETE_ON_DEMAND_SYNC_WITH_MORE_MSG_ON_PRIMARY_BUT_NO_ACCESS => Some(false),
            _ => None,
        });

        let unread = if on_demand { 0 } else { c.unread_count.unwrap_or(0) };
        let (messages, changes) = self.convert_history(&wire, &chat, c, unread);
        let count = messages.len();
        if count > 0 || self.host.get_chat(&self.account, &chat).is_some() {
            let last_ts = c.last_msg_timestamp.or(c.conversation_timestamp).unwrap_or(0) as i64 * 1000;
            self.update_chat(&chat, |to| {
                if !on_demand {
                    to.unread = to.unread.max(unread).max(u32::from(c.marked_as_unread == Some(true)));
                    to.pinned = c.pinned.unwrap_or(0) > 0;
                    to.archived = c.archived == Some(true);
                    to.muted = c.mute_end_time.is_some_and(|end| is_muted(end, now_ms()));
                    to.last_ts = to.last_ts.max(last_ts);
                }
            });
        }
        if count > 0 {
            self.host.upsert_messages(messages);
        }
        // Changes look their target up in the archive. Oldest first, so the
        // last edit is the one that stays.
        for change in changes.into_iter().rev() {
            match change {
                Change::Edit { sender, from_me, target, body } => self.edit(&chat, &sender, from_me, &target, *body),
                // The phone only keeps the deletions it accepted itself, and
                // its copy does not say which of them an admin made.
                Change::Revoke { sender, from_me, target } => self.revoke(&chat, &sender, from_me, &target, true),
            }
        }
        Filed { messages: count, more }
    }

    /// Converts and records a conversation's messages; returns the new ones.
    fn convert_history(&self, wire: &Jid, chat: &str, c: &wa::Conversation, unread: u32) -> (Vec<Message>, Vec<Change>) {
        let mut entries = Vec::new();
        let mut lines = Vec::new();
        let mut changes = Vec::new();
        let mut incoming = 0;
        // Newest first, so the first `unread` incoming ones are the unread ones.
        let mut infos: Vec<&wa::WebMessageInfo> = c.messages.iter().filter_map(|m| m.message.as_option()).collect();
        infos.sort_by_key(|w| std::cmp::Reverse(w.message_timestamp.unwrap_or(0)));
        for w in infos {
            let Some(key) = w.key.as_option() else { continue };
            let Some(id) = key.id.clone().filter(|id| !id.is_empty()) else { continue };
            let from_me = key.from_me == Some(true);
            let sender = self.history_sender(wire, w, key);
            let sender_id = jid::parse(&sender).map_or_else(|| sender.clone(), |j| self.canonical(&j));
            if !from_me && jid::kind(chat) != ChatKind::Channel {
                self.learn_names(&sender_id, None, w.push_name.as_deref());
            }
            for r in &w.reactions {
                let Some(rk) = r.key.as_option() else { continue };
                let who = if rk.from_me == Some(true) {
                    ME.to_string()
                } else {
                    let person = rk.participant.as_deref().and_then(jid::parse);
                    person.map_or_else(|| chat.to_string(), |j| self.canonical(&j))
                };
                let emoji = r.text.as_deref().unwrap_or_default();
                check("saving a reaction", self.store.react(chat, &id, &who, emoji));
            }
            let mut entry = Entry {
                chat: chat.to_string(),
                id,
                wire_chat: jid::bare(wire),
                sender,
                from_me,
                ts: w.message_timestamp.unwrap_or(0) as i64 * 1000,
                ..Entry::default()
            };
            if let Some(stub) = w.message_stub_type {
                let who = if from_me { "You".to_string() } else { self.person(&sender_id) };
                let params: Vec<String> = w.message_stub_parameters.iter().map(|p| self.stub_param(p)).collect();
                if let Some(content) = convert::stub_notice(stub, &who, &params) {
                    entries.push(entry);
                    lines.push(Line { body: content.into(), status: Delivery::Read, edited: false, service: true });
                    continue;
                }
            }
            let Some(message) = w.message.as_option() else { continue };
            let (body, edited) = match convert::action(message) {
                Action::Show(body) => (body, false),
                // The phone keeps an edited message as its last edit, under
                // the original id.
                Action::Edit { target, body } if target == entry.id => (body, true),
                Action::Edit { target, body } => {
                    changes.push(Change::Edit { sender: sender_id, from_me, target, body });
                    continue;
                }
                Action::Revoke { target } => {
                    changes.push(Change::Revoke { sender: sender_id, from_me, target });
                    continue;
                }
                Action::React { target, emoji } => {
                    let who = if from_me { ME } else { &sender_id };
                    check("saving a reaction", self.store.react(chat, &target, who, &emoji));
                    continue;
                }
                Action::Timer { .. } | Action::Ignore => continue,
            };
            if !from_me {
                incoming += 1;
                entry.unread = incoming <= unread;
            }
            entry.proto = body.proto.clone();
            let status = if from_me { convert::status(w.status) } else { Delivery::Read };
            entries.push(entry);
            lines.push(Line { body: *body, status, edited, service: false });
        }

        let fresh = self.store.add(&entries).unwrap_or_else(|e| {
            log::error!("[whatsapp] recording history: {e:#}");
            vec![true; entries.len()]
        });
        let messages = entries
            .iter()
            .zip(lines)
            .zip(fresh)
            // A live copy is at least as good as the phone's.
            .filter(|((e, _), fresh)| *fresh || self.host.get_message(&self.account, chat, &e.id).is_none())
            .map(|((entry, line), _)| {
                let mut m = self.compose(entry, line.body, line.status);
                m.edited = line.edited;
                m.outgoing &= !line.service;
                m
            })
            .collect();
        (messages, changes)
    }

    fn history_sender(&self, chat: &Jid, w: &wa::WebMessageInfo, key: &wa::MessageKey) -> String {
        if key.from_me == Some(true) {
            return self.me().pn.unwrap_or_default();
        }
        let person = [&w.participant, &key.participant].into_iter().flatten().find_map(|p| jid::parse(p));
        jid::bare(person.as_ref().unwrap_or(chat))
    }

    /// Service lines name people by address, some wrapped in JSON.
    fn stub_param(&self, param: &str) -> String {
        let address =
            param.split('"').find(|s| s.ends_with("@s.whatsapp.net") || s.ends_with("@lid")).unwrap_or(param);
        match jid::parse(address) {
            Some(j) if j.is_pn() || j.is_lid() => self.person(&self.canonical(&j)),
            _ => param.to_string(),
        }
    }
}

/// The end of a mute comes in seconds or milliseconds depending on the phone;
/// all ones means "always".
fn is_muted(end: u64, now: Timestamp) -> bool {
    // Anything past this is not a date in seconds.
    let end = if end < 100_000_000_000 { end * 1000 } else { end };
    end > now as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_end_units() {
        let now = 1_700_000_000_000;
        assert!(!is_muted(0, now));
        assert!(!is_muted(1_600_000_000, now));
        assert!(is_muted(1_800_000_000, now));
        assert!(is_muted(1_800_000_000_000, now));
        assert!(is_muted(u64::MAX, now));
    }
}
