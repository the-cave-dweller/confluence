//! Turns the client's events into chats and messages, strictly in order.
//!
//! Runs on its own thread because everything it does (SQLite, unpacking
//! history) blocks. Anything that needs the network goes to `background`.

use std::sync::Arc;

use confluence_core::model::*;
use tokio::sync::oneshot;
use whatsapp_rust::prelude::{MessageInfo, *};
use whatsapp_rust::types::message::EditAttribute;
use whatsapp_rust::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
use whatsapp_rust::wacore_binary::JidExt;

use crate::background::Errand;
use crate::convert::{self, Action, Body};
use crate::{jid, media};
use crate::shared::{Shared, check};
use crate::stickers;
use crate::store::{Dated, Entry, ME, rank};

pub enum Job {
    Event(Arc<Event>),
    /// Messages the server waits to have acknowledged; answered once stored.
    Batch(Vec<InboundMessage>, oneshot::Sender<()>),
    /// Addresses learned by a lookup, as (lid, phone number).
    Learned(Vec<(String, String)>),
    Stop,
}

pub fn start(shared: Arc<Shared>, jobs: async_channel::Receiver<Job>) -> std::io::Result<()> {
    std::thread::Builder::new().name("whatsapp-events".into()).spawn(move || {
        while let Ok(job) = jobs.recv_blocking() {
            match job {
                Job::Event(event) => shared.on_event(&event),
                Job::Batch(messages, done) => {
                    for m in &messages {
                        shared.on_message(&m.message, &m.info, m.ephemeral_expiration);
                    }
                    let _ = done.send(());
                }
                Job::Learned(pairs) => {
                    for (lid, pn) in pairs {
                        shared.learn_lid(&lid, &pn);
                    }
                }
                Job::Stop => break,
            }
        }
    })?;
    Ok(())
}

impl Shared {
    pub fn on_event(self: &Arc<Self>, event: &Event) {
        self.settings.saw(self, event);
        match event {
            // Batches already handled through the durability hook are repeated here.
            Event::Messages(batch) if !batch.hook_committed => {
                for m in batch.messages.iter() {
                    self.on_message(&m.message, &m.info, m.ephemeral_expiration);
                }
            }
            Event::UndecryptableMessage(u) => self.on_undecryptable(u),
            Event::Receipt(r) => self.on_receipt(r),
            Event::ChatPresence(p) => {
                if !p.source.is_from_me {
                    self.doing(&self.canonical(&p.source.chat), &self.canonical(&p.source.sender), p.state);
                }
            }
            Event::HistorySync(history) => self.on_history(history),
            Event::GroupUpdate(g) => self.on_group_update(g),
            Event::ContactUpdate(c) => {
                for other in [&c.action.lid_jid, &c.action.pn_jid].into_iter().flatten() {
                    if let Some(j) = jid::parse(other) {
                        self.learn_pair(&c.jid, &j);
                    }
                }
                let name = c.action.full_name.as_deref().or(c.action.first_name.as_deref());
                self.learn_names(&self.canonical(&c.jid), name, None);
            }
            Event::ContactNumberChanged(c) => {
                if let Some(lid) = &c.new_lid {
                    self.learn_pair(lid, &c.new_jid);
                }
            }
            Event::PictureUpdate(p) => {
                let _ = self.errands.send(Errand::Avatar { id: self.canonical(&p.jid), changed: true });
            }
            Event::PinUpdate(u) => {
                let pinned = u.action.pinned == Some(true);
                let chat = self.settled(&u.jid, Some((Dated::Pin, u.timestamp.as_millis())));
                self.update_known_chat(&chat, |c| c.pinned = pinned);
            }
            Event::MuteUpdate(u) => {
                let muted = u.action.muted == Some(true);
                let chat = self.settled(&u.jid, Some((Dated::Mute, u.timestamp.as_millis())));
                self.update_known_chat(&chat, |c| c.muted = muted);
            }
            Event::ArchiveUpdate(u) => {
                let archived = u.action.archived == Some(true);
                let chat = self.settled(&u.jid, Some((Dated::Archive, u.timestamp.as_millis())));
                self.update_known_chat(&chat, |c| c.archived = archived);
            }
            Event::MarkChatAsReadUpdate(u) => {
                let chat = self.settled(&u.jid, None);
                if u.action.read == Some(true) {
                    // A replayed old action must not hide messages newer than it.
                    let until = u.action_timestamp.unwrap_or(u.timestamp).as_millis();
                    self.read_elsewhere(&chat, until);
                } else if !u.from_full_sync {
                    // A replayed mark may be older than reading the chat here.
                    self.update_known_chat(&chat, |c| c.unread = c.unread.max(1));
                }
            }
            Event::DeleteChatUpdate(u) if !u.from_full_sync => {
                let chat = self.canonical(&u.jid);
                for id in check("reading a chat", self.store.ids(&chat)) {
                    self.forget_preview(&chat, &id);
                }
                check("deleting a chat", self.store.delete_chat(&chat));
                self.host.remove_chat(&self.account, &chat);
            }
            Event::ClearChatUpdate(u) if !u.from_full_sync => {
                let chat = self.settled(&u.jid, None);
                for id in check("reading a chat", self.store.ids(&chat)) {
                    self.forget_preview(&chat, &id);
                    self.host.remove_message(&self.account, &chat, &id);
                }
                check("clearing a chat", self.store.clear_chat(&chat));
            }
            Event::DeleteMessageForMeUpdate(u) => {
                let chat = self.settled(&u.chat_jid, None);
                self.forget_preview(&chat, &u.message_id);
                check("deleting a message", self.store.delete_message(&chat, &u.message_id));
                self.host.remove_message(&self.account, &chat, &u.message_id);
            }
            Event::FavoriteStickerUpdate(u) => self.on_favorite_sticker(u),
            Event::RemoveRecentStickerUpdate(u) => self.on_recent_sticker_removed(u),
            _ => {}
        }
    }

    /// The chat a change of the settings is about. The address it came with is
    /// the one the phone knows the chat by, and answers must repeat it.
    fn settled(&self, address: &Jid, when: Option<(Dated, Timestamp)>) -> String {
        let chat = self.canonical(address);
        check("saving an address", self.store.saw_sync_jid(&chat, &jid::bare(address)));
        if let Some((what, ts)) = when {
            check("saving a chat", self.store.saw_change(&chat, what, ts));
        }
        chat
    }

    /// Learns names and addresses that come with any message and returns the
    /// chat it belongs to, or `None` when it is not shown.
    fn place(&self, info: &MessageInfo) -> Option<String> {
        let s = &info.source;
        if let Some(alt) = &s.sender_alt {
            self.learn_pair(&s.sender, alt);
        }
        if let Some(alt) = &s.recipient_alt {
            self.learn_pair(s.recipient.as_ref().unwrap_or(&s.chat), alt);
        }
        if s.chat.is_status_broadcast() || info.is_status_stanza {
            return None;
        }
        // A broadcast list reaches its recipients as an ordinary message.
        let chat = if s.chat.is_broadcast_list() && !s.is_from_me { &s.sender } else { &s.chat };
        if !jid::is_chat(chat) {
            return None;
        }
        if !s.is_from_me && !s.chat.is_newsletter() {
            self.learn_names(&self.canonical(&s.sender), None, Some(&info.push_name));
        }
        Some(self.canonical(chat))
    }

    pub fn on_message(self: &Arc<Self>, message: &wa::Message, info: &MessageInfo, timer: Option<u32>) {
        let Some(chat) = self.place(info) else { return };
        let from_me = info.source.is_from_me;
        let sender = self.canonical(&info.source.sender);
        match convert::action(message) {
            Action::Show(body) => {
                if jid::kind(&chat) == ChatKind::Direct || timer.is_some() {
                    check("saving a timer", self.store.set_timer(&chat, timer.unwrap_or(0)));
                }
                if !from_me {
                    self.doing(&chat, &sender, ChatActivity::Idle);
                }
                self.show(&chat, info, *body, convert::secret(message));
                if from_me && let Some(sticker) = stickers::from_message(message, info.timestamp.as_millis()) {
                    // Sent from another device, so it is one the user likes.
                    self.note_sticker(sticker);
                }
                if from_me || check("reading a name", self.store.names(&sender)).contact.is_some() {
                    // Strangers do not get to fill the user's library.
                    self.note_pack(message);
                }
            }
            Action::Edit { target, body } => {
                self.edit(&chat, &sender, from_me, &target, *body, info.timestamp.as_millis());
            }
            Action::Revoke { target } => {
                // The server stamps what a group admin deletes; nothing in
                // the message itself can be trusted to say so.
                let by_admin = info.edit == EditAttribute::AdminRevoke;
                self.revoke(&chat, &sender, from_me, &target, by_admin);
            }
            Action::React { target, emoji } => {
                self.reaction(&chat, &target, if from_me { ME } else { &sender }, &emoji);
            }
            Action::Timer { seconds } => check("saving a timer", self.store.set_timer(&chat, seconds)),
            Action::Ignore => {}
        }
    }

    fn show(&self, chat: &str, info: &MessageInfo, body: Body, secret: Option<[u8; 32]>) {
        let from_me = info.source.is_from_me;
        let entry = Entry {
            chat: chat.to_string(),
            id: info.id.to_string(),
            wire_chat: jid::bare(&info.source.chat),
            sender: jid::bare(&info.source.sender),
            from_me,
            ts: info.timestamp.as_millis(),
            unread: !from_me,
            proto: body.proto.clone(),
            order: self.order(chat, &info.id),
            secret,
            kind: Some(body.kind.into()),
            server_id: info.newsletter_server_id.and_then(|n| i64::try_from(n).ok()),
            ..Entry::default()
        };
        let fresh = match self.store.add(std::slice::from_ref(&entry)) {
            Ok(f) => f.first() == Some(&true),
            Err(e) => {
                log::error!("[whatsapp] recording a message: {e:#}");
                true
            }
        };
        if !fresh && self.is_filed(chat, &entry.id) {
            // The server repeats messages whose acknowledgement it missed.
            return;
        }
        let message = self.compose(&entry, body, if from_me { Delivery::Sent } else { Delivery::Read });
        self.update_chat(chat, |c| {
            if from_me {
                // Answering from the phone means the chat was read there.
                c.unread = 0;
            } else if fresh {
                c.unread += 1;
            }
        });
        if from_me {
            check("marking a chat read", self.store.mark_read(chat, entry.ts, false));
        }
        self.host.upsert_message(message, fresh && !from_me);
    }

    /// Whether a message that is recorded has nothing more to do: it is shown,
    /// or it was deleted and must not come back.
    pub fn is_filed(&self, chat: &str, id: &str) -> bool {
        self.host.get_message(&self.account, chat, id).is_some()
            || check("reading a message", self.store.is_gone(chat, id))
    }

    /// Whether one of these addresses, as the text spells them, is the
    /// account's own.
    fn names_me(&self, mentions: &[String]) -> bool {
        mentions.iter().filter_map(|m| jid::parse(m)).any(|j| self.is_me(&jid::bare(&j)))
    }

    /// Builds the daemon's message out of a converted body.
    pub fn compose(&self, entry: &Entry, body: Body, status: Delivery) -> Message {
        let (sender, sender_name) = if entry.from_me {
            let me = self.me();
            (me.pn.unwrap_or_default(), me.name)
        } else {
            let sender = jid::parse(&entry.sender).map_or_else(|| entry.sender.clone(), |j| self.canonical(&j));
            // Channel posts carry the channel as their sender.
            let name = if sender == entry.chat { self.chat_name(&sender) } else { self.person(&sender) };
            (sender, name)
        };
        Message {
            account: self.account.clone(),
            chat: entry.chat.clone(),
            id: entry.id.clone(),
            sender,
            sender_name,
            outgoing: entry.from_me,
            ts: entry.ts,
            reply_to: body.reply_to.clone(),
            mention: !entry.from_me && self.names_me(&body.mentions),
            content: self.finish(&entry.chat, &entry.id, body),
            reactions: check("reading reactions", self.store.reactions(&entry.chat, &entry.id)),
            status,
            edited: false,
            played: false,
            error: None,
            order: entry.order,
            replaces: None,
            ..Default::default()
        }
    }

    /// Names the people mentioned and saves the inline preview.
    fn finish(&self, chat: &str, id: &str, body: Body) -> Content {
        let name = |jid: &str| self.person_at(jid);
        match body.content {
            Content::Text { body: text } => {
                Content::Text { body: convert::name_mentions(&text, &body.mentions, name) }
            }
            Content::Media(mut m) => {
                m.caption = m.caption.map(|c| convert::name_mentions(&c, &body.mentions, name));
                if let Some(jpeg) = body.thumbnail {
                    let path = self.preview_file(chat, id);
                    match std::fs::write(&path, jpeg) {
                        Ok(()) => m.thumbnail = Some(path.to_string_lossy().into_owned()),
                        Err(e) => log::warn!("[whatsapp] saving a preview: {e}"),
                    }
                }
                Content::Media(m)
            }
            other => other,
        }
    }

    /// Whether `sender` wrote the stored message.
    fn is_author(&self, stored: &Message, sender: &str, from_me: bool) -> bool {
        if stored.outgoing { from_me } else { !from_me && self.store.canonical(&stored.sender) == sender }
    }

    pub fn edit(&self, chat: &str, sender: &str, from_me: bool, target: &str, body: Body, ts: Timestamp) {
        let Some(mut m) = self.host.get_message(&self.account, chat, target) else { return };
        if !self.is_author(&m, sender, from_me) || m.content == Content::Deleted {
            return;
        }
        // The edit of a caption may come without the keys of its file.
        let whole = !matches!(body.content, Content::Media(_)) || body.proto.as_deref().is_some_and(media::has_keys);
        let proto = body.proto.as_deref().filter(|_| whole);
        check("saving an edit", self.store.edited(chat, target, proto, ts));
        m.mention = !m.outgoing && self.names_me(&body.mentions);
        let mut content = self.finish(chat, target, body);
        if let (Content::Media(new), Content::Media(old)) = (&mut content, &m.content) {
            // Editing a caption repeats the media, not the local copies.
            new.path = old.path.clone();
            new.thumbnail = new.thumbnail.take().or_else(|| old.thumbnail.clone());
        }
        m.content = content;
        m.edited = true;
        self.host.upsert_message(m, false);
    }

    /// Deletes a message for its author, or for an admin where there are any.
    /// The library only checks a revoke against its own envelope: whether the
    /// sender wrote the message it names is known here alone.
    pub fn revoke(&self, chat: &str, sender: &str, from_me: bool, target: &str, by_admin: bool) {
        let Some(mut m) = self.host.get_message(&self.account, chat, target) else { return };
        let by_admin = by_admin && jid::kind(chat) != ChatKind::Direct;
        if !by_admin && !self.is_author(&m, sender, from_me) {
            return;
        }
        check("emptying a message", self.store.wipe(chat, target));
        self.forget_preview(chat, target);
        if let Content::Media(media) = &m.content {
            let ours = self.media_dir();
            for path in [&media.path, &media.thumbnail].into_iter().flatten() {
                if std::path::Path::new(path).starts_with(&ours) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        m.content = Content::Deleted;
        m.reactions.clear();
        m.mention = false;
        self.host.upsert_message(m, false);
    }

    pub fn reaction(&self, chat: &str, target: &str, sender: &str, emoji: &str) {
        check("saving a reaction", self.store.react(chat, target, sender, emoji));
        if let Some(mut m) = self.host.get_message(&self.account, chat, target) {
            m.reactions = check("reading reactions", self.store.reactions(chat, target));
            self.host.upsert_message(m, false);
        }
    }

    fn on_undecryptable(&self, u: &whatsapp_rust::types::events::UndecryptableMessage) {
        use whatsapp_rust::types::events::DecryptFailMode;
        if u.decrypt_fail_mode == DecryptFailMode::Hide {
            return;
        }
        let Some(chat) = self.place(&u.info) else { return };
        if check("reading a message", self.store.has(&chat, &u.info.id)) {
            return;
        }
        // Not recorded in the side store, so the real message still counts as
        // new when the sender's phone repeats it.
        let what = if u.is_unavailable { "Message only available on your phone" } else { "Waiting for this message" };
        let entry = Entry {
            chat: chat.clone(),
            id: u.info.id.to_string(),
            sender: jid::bare(&u.info.source.sender),
            from_me: u.info.source.is_from_me,
            ts: u.info.timestamp.as_millis(),
            order: self.order(&chat, &u.info.id),
            ..Entry::default()
        };
        self.update_chat(&chat, |_| {});
        let body = Body::from(Content::Unsupported { description: what.into() });
        self.host.upsert_message(self.compose(&entry, body, Delivery::Sent), false);
    }

    fn on_receipt(&self, r: &whatsapp_rust::types::events::Receipt) {
        let chat = self.canonical(&r.source.chat);
        let level = match r.r#type {
            ReceiptType::Delivered => Delivery::Delivered,
            ReceiptType::Read | ReceiptType::Played => Delivery::Read,
            ReceiptType::ReadSelf | ReceiptType::PlayedSelf => {
                // The receipt names the messages; everything before them is read too.
                let newest = r
                    .message_ids
                    .iter()
                    .filter_map(|id| check("reading a message", self.store.entry(&chat, id)))
                    .map(|e| e.ts)
                    .max();
                if let Some(until) = newest {
                    self.read_elsewhere(&chat, until);
                }
                if r.r#type == ReceiptType::PlayedSelf {
                    for id in &r.message_ids {
                        self.host.message_played(&self.account, &chat, id);
                    }
                }
                return;
            }
            _ => return,
        };
        if r.source.is_from_me {
            return;
        }
        let user = self.canonical(&r.source.sender);
        let recipients = self.recipients(&chat);
        for id in &r.message_ids {
            let reached = match self.store.receipt(&chat, id, &user, level, recipients) {
                Ok(reached) => reached,
                Err(e) => {
                    log::error!("[whatsapp] saving a receipt: {e:#}");
                    continue;
                }
            };
            let Some(mut m) = self.host.get_message(&self.account, &chat, id).filter(|m| m.outgoing) else { continue };
            if rank(reached) > rank(m.status) {
                m.status = reached;
                self.host.upsert_message(m, false);
            }
            if r.r#type == ReceiptType::Played {
                self.host.message_played(&self.account, &chat, id);
            }
        }
    }

    fn read_elsewhere(&self, chat: &str, until: Timestamp) {
        check("marking a chat read", self.store.mark_read(chat, until, false));
        let left = check("counting unread messages", self.store.unread_count(chat));
        self.update_known_chat(chat, |c| c.unread = c.unread.min(left));
    }

    // Groups

    fn on_group_update(&self, g: &whatsapp_rust::types::events::GroupUpdate) {
        let chat = self.canonical(&g.group_jid);
        if let (Some(a), Some(b)) = (&g.participant, &g.participant_pn) {
            self.learn_pair(a, b);
        }
        let who = match &g.participant {
            Some(p) => self.person(&self.canonical(p)),
            None => "Someone".into(),
        };
        let people = |list: &[GroupParticipantInfo]| -> String {
            let names: Vec<String> = list
                .iter()
                .map(|p| {
                    for other in [&p.phone_number, &p.lid].into_iter().flatten() {
                        self.learn_pair(&p.jid, other);
                    }
                    self.person(&self.canonical(&p.jid))
                })
                .collect();
            names.join(", ")
        };
        let body = match &*g.action {
            GroupNotificationAction::Add { participants, .. } => {
                check("resizing a group", self.store.resize_group(&chat, participants.len() as i64));
                convert::joined(&who, &people(participants))
            }
            GroupNotificationAction::Remove { participants, .. } => {
                check("resizing a group", self.store.resize_group(&chat, -(participants.len() as i64)));
                let gone = people(participants);
                if gone == who { format!("{who} left") } else { format!("{who} removed {gone}") }
            }
            GroupNotificationAction::Promote { participants, .. } => {
                format!("{} is now an admin", people(participants))
            }
            GroupNotificationAction::Demote { participants, .. } => {
                format!("{} is no longer an admin", people(participants))
            }
            GroupNotificationAction::Subject { subject, .. } => {
                check("renaming a group", self.store.set_group(&chat, Some(subject), None));
                self.refresh_name(&chat);
                format!("{who} renamed the group to “{subject}”")
            }
            GroupNotificationAction::Description { .. } => format!("{who} changed the group description"),
            GroupNotificationAction::Announce => "Only admins can send messages now".into(),
            GroupNotificationAction::NotAnnounce => "Everyone can send messages now".into(),
            GroupNotificationAction::Ephemeral { expiration, .. } => {
                check("saving a timer", self.store.set_timer(&chat, *expiration));
                let state = if *expiration == 0 { "off" } else { "on" };
                format!("{who} turned {state} disappearing messages")
            }
            GroupNotificationAction::Create { .. } => {
                let _ = self.errands.send(Errand::Group(chat.clone()));
                format!("{who} created the group")
            }
            GroupNotificationAction::Delete { .. } => format!("{who} deleted the group"),
            _ => return,
        };
        let id = match &g.notification_id {
            Some(id) => format!("notice-{id}-{}", g.action_index),
            None => format!("notice-{}-{}", g.timestamp.as_millis(), g.action_index),
        };
        self.update_chat(&chat, |_| {});
        check("saving a chat", self.store.saw_change(&chat, Dated::ServiceLine, g.timestamp.as_millis()));
        self.notice(&chat, &id, g.timestamp.as_millis(), false, Content::Notice { body });
    }

    /// Adds a service line or a call log entry to a chat.
    pub fn notice(&self, chat: &str, id: &str, ts: Timestamp, outgoing: bool, content: Content) {
        self.host.upsert_message(
            Message {
                account: self.account.clone(),
                chat: chat.to_string(),
                id: id.to_string(),
                sender: chat.to_string(),
                sender_name: String::new(),
                outgoing,
                ts,
                content,
                reply_to: None,
                reactions: Vec::new(),
                status: Delivery::Read,
                edited: false,
                played: false,
                error: None,
                mention: false,
                order: self.order(chat, id),
                replaces: None,
                ..Default::default()
            },
            false,
        );
    }
}
