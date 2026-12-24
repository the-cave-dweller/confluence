//! History sent by the phone: the first sync after linking, and older messages
//! asked for later.

use std::cmp::Reverse;
use std::collections::HashSet;

use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::LazyHistorySync;
use whatsapp_rust::waproto::whatsapp::conversation::EndOfHistoryTransferType as End;
use whatsapp_rust::waproto::whatsapp::group_participant::Rank;

use crate::changes::By;
use crate::convert::{self, Action, Body, Link};
use crate::parts::Fit;
use crate::shared::{Shared, check, now_ms};
use crate::store::{ChatRow, Dated, Entry, HistoryEnd, ME, MemberRow, clean};
use crate::worker::take_over;
use crate::{jid, manage};

/// What a chunk contained.
#[derive(Default)]
pub struct Filed {
    messages: usize,
    pub more: Option<bool>,
}

/// A converted message waiting to be handed to the daemon.
struct Line {
    body: Body,
    status: Delivery,
    edited: bool,
    /// Service lines belong to nobody, whoever caused them.
    service: bool,
    /// Marked as the better copy of a picture that it does not name.
    copy: bool,
}

/// What somebody is in a group.
fn ranked(p: &wa::GroupParticipant) -> MemberRole {
    match p.rank {
        Some(Rank::SUPERADMIN) => MemberRole::Owner,
        Some(Rank::ADMIN) => MemberRole::Admin,
        _ => MemberRole::Member,
    }
}

/// What a conversation of the history comes down to.
#[derive(Default)]
struct Converted {
    messages: Vec<Message>,
    /// Filed parts of other messages, oldest first.
    parts: Vec<Entry>,
    /// Changes to other messages, newest first, each as it came.
    changes: Vec<(By, Action, wa::Message)>,
    /// Some of it was not taken: the chat was emptied since.
    cleared: bool,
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
        for c in &rest.inline_contacts {
            let addresses = [&c.pn_jid, &c.lid_jid].map(|address| address.as_deref().and_then(jid::parse));
            self.on_card(addresses, c.full_name.as_deref(), c.first_name.as_deref(), c.username.as_deref());
        }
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
        check("saving an address", self.store.saw_history_jid(&chat, &jid::bare(&wire)));
        let name = c.name.as_deref().or(c.display_name.as_deref());
        if jid::kind(&chat) == ChatKind::Direct {
            self.learn_names(&chat, name, None);
        } else {
            let size = Some(c.participant.len() as u32).filter(|n| *n > 0);
            check("saving a group", self.store.set_group(&chat, name, size));
            if check("reading a group", self.store.group_checked(&chat)).is_none() && size.is_some() {
                // What the network said is newer than this.
                let people: Vec<MemberRow> = c.participant.iter().filter_map(|p| self.member_then(p)).collect();
                check("saving the members", self.store.set_members(&chat, &people, true));
            }
            self.refresh_name(&chat);
        }
        if let Some(seconds) = c.ephemeral_expiration {
            check("saving a timer", self.store.set_timer(&chat, seconds));
        }
        let end = c.end_of_history_transfer_type.and_then(|end| match end {
            End::COMPLETE_BUT_MORE_MESSAGES_REMAIN_ON_PRIMARY
            | End::COMPLETE_ON_DEMAND_SYNC_BUT_MORE_MSG_REMAIN_ON_PRIMARY => Some(HistoryEnd::More),
            End::COMPLETE_AND_NO_MORE_MESSAGE_REMAIN_ON_PRIMARY => Some(HistoryEnd::Nothing),
            End::COMPLETE_ON_DEMAND_SYNC_WITH_MORE_MSG_ON_PRIMARY_BUT_NO_ACCESS => Some(HistoryEnd::NoAccess),
            _ => None,
        });
        if let Some(end) = end {
            check("saving a chat", self.store.set_history_end(&chat, end));
        }

        if let Some(setting) = c.acp2_setting.as_option() {
            self.on_limit(&chat, convert::Limit::of(setting), 0, false);
        }
        if !on_demand {
            self.on_state(&chat, c);
        }
        let unread = if on_demand { 0 } else { c.unread_count.unwrap_or(0) };
        let row = check("reading a chat", self.store.chat(&chat));
        let Converted { messages, parts, changes, cleared } = self.convert_history(&wire, &chat, c, unread, &row);
        let count = messages.len();
        let more = match end {
            // What is older than that was taken out here.
            _ if cleared => Some(false),
            // These were the last ones the phone gives away.
            Some(HistoryEnd::NoAccess) => Some(count > 0),
            Some(end) => Some(end == HistoryEnd::More),
            None => None,
        };
        let shown: Vec<String> = messages.iter().map(|m| m.id.clone()).collect();
        if count > 0 || self.host.get_chat(&self.account, &chat).is_some() {
            let last_ts = c.last_msg_timestamp.or(c.conversation_timestamp).unwrap_or(0) as i64 * 1000;
            self.update_chat(&chat, |to| {
                if !on_demand {
                    to.unread = to.unread.max(unread);
                    to.last_ts = to.last_ts.max(last_ts);
                }
            });
        }
        if count > 0 {
            self.host.upsert_messages(messages);
        }
        for part in parts {
            match self.settle(&part) {
                Fit::Strange => self.set_free(&chat, &part.id, false),
                Fit::Waits => self.show_alone(&chat, &part.id, false),
                Fit::Folded | Fit::Apart => {}
            }
        }
        for id in shown {
            self.free_strangers(&chat, &id, false);
        }
        // Changes look their target up in the archive. Oldest first, so the
        // last edit is the one that stays.
        for (by, change, message) in changes.into_iter().rev() {
            self.change(&chat, &by, change, &message);
        }
        Filed { messages: count, more }
    }

    /// Somebody of a group, as the phone had it in its list.
    fn member_then(&self, p: &wa::GroupParticipant) -> Option<MemberRow> {
        let address = jid::parse(&p.user_jid)?;
        Some(MemberRow {
            user: self.somebody(&address, None),
            lid: address.server.is_lid_family().then(|| jid::bare(&address)),
            role: ranked(p),
            tag: p.member_label.as_option().and_then(|l| clean(l.label.as_deref()?)),
            joined: None,
        })
    }

    /// What the phone's list of chats says of one. It does not say since when,
    /// so whatever does is newer; and what it leaves out it says nothing of.
    fn on_state(&self, chat: &str, c: &wa::Conversation) {
        if let Some(pinned) = c.pinned {
            self.pinned(chat, pinned > 0, i64::from(pinned) * 1000);
        }
        if let Some(archived) = c.archived {
            self.archived(chat, archived, 0);
        }
        if let Some(end) = c.mute_end_time {
            // All ones is for ever.
            let end = i64::try_from(end).unwrap_or(manage::ALWAYS);
            self.muted(chat, manage::mute_end(end, now_ms()), None, 0);
        }
        if let Some(unread) = c.marked_as_unread {
            self.marked_unread(chat, unread, 0);
        }
        if jid::kind(chat) != ChatKind::Group {
            return;
        }
        let me = c.participant.iter().find(|p| jid::parse(&p.user_jid).is_some_and(|j| self.is_me(&jid::bare(&j))));
        let over = c.terminated == Some(true) || c.suspended == Some(true);
        let parent = c.parent_group_id.as_deref().and_then(jid::parse).map(|j| jid::bare(&j));
        check("saving a group", self.store.change_group(chat, |group| {
            if c.read_only == Some(true) {
                group.standing.get_or_insert(Membership::Left);
            } else if let Some(me) = me
                && group.standing.is_none()
            {
                group.standing = Some(Membership::Member);
                group.role = Some(ranked(me));
            }
            if over {
                group.ended = Some(true);
            }
            group.parent = parent.clone().or(group.parent.take());
            group.community = c.is_parent_group.or(group.community);
            group.announcements = c.is_default_subgroup.or(group.announcements);
        }));
    }

    /// Converts and records a conversation's messages; returns the new ones.
    /// What `row` says was taken out of the chat stays out.
    fn convert_history(
        &self,
        wire: &Jid,
        chat: &str,
        c: &wa::Conversation,
        unread: u32,
        row: &ChatRow,
    ) -> Converted {
        let taken_out = |ts: Timestamp, starred: bool| {
            let until = if starred { row.starred_cleared_ts } else { row.cleared_ts };
            until.is_some_and(|until| ts / 1000 <= until / 1000)
        };
        let mut entries = Vec::new();
        let mut lines: Vec<Line> = Vec::new();
        let mut parts = Vec::new();
        let mut changes = Vec::new();
        let mut reacted = HashSet::new();
        let mut last_line = None;
        let mut dropped = false;
        let mut incoming = 0;
        // Newest first, so the first `unread` incoming ones are the unread ones.
        let (mut infos, numbered) = in_order(&c.messages);
        infos.reverse();
        for (order, ts, w) in infos {
            let Some(key) = w.key.as_option() else { continue };
            let Some(id) = key.id.clone().filter(|id| !id.is_empty()) else { continue };
            if taken_out(ts, w.starred == Some(true)) {
                dropped = true;
                continue;
            }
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
                check("saving a reaction", self.store.react(chat, &id, &who, emoji, r.sender_timestamp_ms));
            }
            let mut entry = Entry {
                chat: chat.to_string(),
                id,
                wire_chat: jid::bare(wire),
                sender,
                from_me,
                ts,
                order,
                ..Entry::default()
            };
            if let Some(stub) = w.message_stub_type {
                let who = if from_me { "You".to_string() } else { self.person(&sender_id) };
                let params: Vec<String> = w.message_stub_parameters.iter().map(|p| self.stub_param(p)).collect();
                if let Some(content) = convert::stub_notice(stub, &who, &params) {
                    entry.kind = Some("notice".into());
                    last_line.get_or_insert(entry.ts);
                    entries.push(entry);
                    let (status, body) = (Delivery::Read, content.into());
                    lines.push(Line { body, status, edited: false, service: true, copy: false });
                    continue;
                }
            }
            let Some(message) = w.message.as_option() else { continue };
            if let Some(limit) = convert::limit(message) {
                self.on_limit(chat, limit, ts, false);
            }
            if convert::is_album(message) {
                self.on_album(entry, message);
                continue;
            }
            let (body, edited) = match convert::action(message) {
                Action::Show(body) => (body, false),
                // The phone keeps an edited message as its last edit, under
                // the original id.
                Action::Edit { target, body } if target == entry.id => (body, true),
                Action::React { target, emoji } => {
                    let target = check("reading a message", self.store.parent_of(chat, &target));
                    let who = if from_me { ME.to_string() } else { sender_id };
                    // Only the last one of each person counts.
                    if reacted.insert((target.clone(), who.clone())) {
                        check("saving a reaction", self.store.react(chat, &target, &who, &emoji, Some(ts)));
                    }
                    continue;
                }
                Action::Timer { .. } | Action::Label { .. } | Action::Ignore => continue,
                change => {
                    // The phone only keeps the deletions it accepted itself, and
                    // its copy does not say which of them an admin made.
                    let admin = matches!(change, Action::Revoke { .. });
                    changes.push((By { sender: sender_id, from_me, ts, admin }, change, message.clone()));
                    continue;
                }
            };
            entry.proto = body.proto.clone();
            entry.kind = Some(body.kind.into());
            entry.secret = convert::as_secret(w.message_secret.as_deref()).or_else(|| convert::secret(message));
            entry.edited_ts = edited.then_some(entry.ts);
            (entry.parent, entry.link) = self.whole_of(chat, &entry.id, message).unzip();
            if entry.part_of().is_some() {
                self.file_part(&entry, body.thumbnail);
                parts.push(entry);
                continue;
            }
            if !from_me {
                incoming += 1;
                entry.unread = incoming <= unread;
            }
            let status = if from_me { convert::status(w.status) } else { Delivery::Read };
            let copy = entry.parent.is_none() && convert::pairing(message).and_then(convert::pair_of).is_some();
            entries.push(entry);
            lines.push(Line { body: *body, status, edited, service: false, copy });
        }
        if let Some(ts) = last_line {
            check("saving a chat", self.store.saw_change(chat, Dated::ServiceLine, ts));
        }
        // The archive wants them oldest first.
        entries.reverse();
        lines.reverse();
        parts.reverse();
        self.pair_by_marks(chat, &mut entries, &mut lines, &mut parts);
        if !numbered {
            check("placing history", self.store.place_before(&mut entries));
        }

        let stood_in = check("reading messages", self.store.stand_ins(chat));
        let fresh = self.store.add(&entries).unwrap_or_else(|e| {
            log::error!("[whatsapp] recording history: {e:#}");
            vec![true; entries.len()]
        });
        let messages = entries
            .iter()
            .zip(lines)
            .zip(fresh)
            // A live copy is at least as good as the phone's.
            .filter(|((e, _), fresh)| *fresh || stood_in.contains_key(&e.id) || !self.is_filed(chat, &e.id))
            .map(|((entry, line), _)| {
                let mut m = self.compose(entry, line.body, line.status);
                m.edited = line.edited;
                m.outgoing &= !line.service;
                // The phone does not say what was listened to; without this
                // every old voice message would look like a new one.
                m.played = !m.outgoing && is_sound(&m.content);
                if !line.service {
                    self.dress(entry, &mut m);
                    if stood_in.get(&entry.id).is_some_and(|copy| self.one_author(copy, entry))
                        && let Some(before) = self.host.get_message(&self.account, chat, &entry.id)
                    {
                        take_over(&mut m, before);
                    }
                    self.apply_waiting(entry, &mut m);
                }
                m
            })
            .collect();
        Converted { messages, parts, changes, cleared: dropped }
    }

    /// Takes the better copies out that do not say of what, where the marks of
    /// two pictures leave no doubt.
    fn pair_by_marks(&self, chat: &str, entries: &mut Vec<Entry>, lines: &mut Vec<Line>, parts: &mut Vec<Entry>) {
        if !lines.iter().any(|line| line.copy) {
            return;
        }
        let mut among = check("reading files", self.store.files(chat));
        among.retain(|e| !entries.iter().any(|new| new.id == e.id));
        among.extend(entries.iter().filter(|e| e.kind.as_deref() == Some("media")).cloned());
        let mut at = 0;
        while at < entries.len() {
            let whole = if lines[at].copy { self.pair_for(&entries[at], &among) } else { None };
            let Some(whole) = whole else {
                at += 1;
                continue;
            };
            let link = Some(Link::Copy(MediaQuality::Hd));
            let part = Entry { parent: Some(whole), link, unread: false, ..entries.remove(at) };
            self.file_part(&part, lines.remove(at).body.thumbnail);
            parts.push(part);
        }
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

/// The messages of a conversation, oldest first, each with its place among
/// those of the same second and its time. Tells whether the places are the
/// phone's own numbers; otherwise they only hold inside this list.
fn in_order(messages: &[wa::HistorySyncMsg]) -> (Vec<(i64, Timestamp, &wa::WebMessageInfo)>, bool) {
    let time = |w: &wa::WebMessageInfo| w.message_timestamp.unwrap_or(0);
    let mut listed: Vec<_> = messages.iter().filter_map(|m| Some((m.message.as_option()?, m.msg_order_id))).collect();
    // The list usually comes newest first.
    let rising = matches!(&listed[..], [(first, _), .., (last, _)] if time(first) < time(last));
    if !rising {
        listed.reverse();
    }
    // Numbers and places in a list do not compare, so it is one or the other
    // for all of them, and numbers only when they tell the messages apart.
    let numbers: Option<Vec<i64>> = listed.iter().map(|(_, number)| i64::try_from((*number)?).ok()).collect();
    let numbers = numbers.filter(|all| all.iter().collect::<HashSet<_>>().len() == all.len());
    let numbered = numbers.is_some();
    let orders = numbers.unwrap_or_else(|| (1..=listed.len() as i64).collect());
    let mut placed: Vec<_> =
        orders.into_iter().zip(listed).map(|(order, (w, _))| (order, time(w) as i64 * 1000, w)).collect();
    if numbered {
        // The numbers say what came after what. A message whose time says
        // otherwise is one that waited on its way, and has that of the next.
        placed.sort_by_key(|(order, ..)| Reverse(*order));
        let mut next = Timestamp::MAX;
        for (_, ts, _) in &mut placed {
            *ts = next.min(*ts);
            next = if *ts > 0 { *ts } else { next };
        }
    }
    placed.sort_by_key(|(order, ts, _)| (*ts, *order));
    (placed, numbered)
}

fn is_sound(content: &Content) -> bool {
    matches!(content, Content::Media(m) if matches!(m.kind, MediaKind::Voice | MediaKind::Audio))
}
