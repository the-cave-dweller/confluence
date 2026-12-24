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
use crate::changes::{By, WAIT_FOR};
use crate::convert::{self, Action, Body, Limit, Quote};
use crate::marks::Named;
use crate::outgoing::LONGEST;
use crate::shared::{Shared, check, now_ms};
use crate::store::{Dated, Entry, Flag, ME, rank};
use crate::{jid, manage, marks, outgoing, stickers, texts};

/// How the network says that only the phones of its members get what is
/// written in a group.
const ONLY_PHONES: &str = "limit_companion_sharing_enabled";
/// Characters shown of a message that is answered.
const QUOTED: usize = 200;
/// People and groups of one text that are named, at most. A group has no more
/// members.
const NAMED: usize = 1024;

pub enum Job {
    Event(Arc<Event>),
    /// Messages the server waits to have acknowledged; answered once stored.
    Batch(Vec<InboundMessage>, oneshot::Sender<()>),
    /// Addresses learned by a lookup, as (lid, phone number).
    Learned(Vec<(String, String)>),
    /// What decides what the chats allow may have changed in all of them: a
    /// new session, or another word of the server.
    Describe,
    /// The account is connected.
    Connected,
    /// The message this copy belongs to had its time to come.
    Alone { chat: String, id: String },
    Stop,
}

/// Keeps the small picture that came inside a message.
fn keep_preview(path: &std::path::Path, jpeg: &[u8]) -> Option<String> {
    if let Err(e) = std::fs::write(path, jpeg) {
        log::warn!("[whatsapp] saving a preview: {e}");
        return None;
    }
    Some(path.to_string_lossy().into_owned())
}

pub fn start(shared: Arc<Shared>, jobs: async_channel::Receiver<Job>) -> std::io::Result<()> {
    std::thread::Builder::new().name("whatsapp-events".into()).spawn(move || {
        while let Ok(job) = jobs.recv_blocking() {
            match job {
                Job::Event(event) => {
                    shared.meet_senders(&event);
                    shared.on_event(&event);
                }
                Job::Batch(messages, done) => {
                    for m in &messages {
                        shared.runtime.block_on(shared.ask_addresses(shared.strangers(&m.info)));
                        shared.on_message(&m.message, &m.info, m.ephemeral_expiration);
                    }
                    let _ = done.send(());
                }
                Job::Learned(pairs) => {
                    for (lid, pn) in pairs {
                        shared.learn_lid(&lid, &pn);
                    }
                }
                Job::Describe => {
                    shared.remember_chats();
                    shared.redescribe_all();
                }
                Job::Connected => shared.catch_up(),
                Job::Alone { chat, id } => shared.show_alone(&chat, &id, true),
                Job::Stop => break,
            }
        }
    })?;
    Ok(())
}

impl Shared {
    /// What is left from another time: done at every connection, and most of
    /// it only once.
    pub fn catch_up(&self) {
        check("dropping changes", self.store.stop_waiting(now_ms() - WAIT_FOR));
        check("dropping tokens", self.store.drop_tokens(now_ms() - outgoing::TOKEN_LASTS));
        self.tell_held_pairs();
        self.repair();
        self.show_lone_copies();
        self.end_pins();
    }

    /// Asks the library for the phone numbers of the people an event is from,
    /// while there is still no chat with the address they came under.
    fn meet_senders(&self, event: &Event) {
        let unknown = match event {
            Event::Messages(batch) if !batch.hook_committed => {
                batch.messages.iter().flat_map(|m| self.strangers(&m.info)).collect()
            }
            Event::UndecryptableMessage(u) => self.strangers(&u.info),
            _ => return,
        };
        self.runtime.block_on(self.ask_addresses(unknown));
    }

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
            Event::ServerAck(a) => self.late_answer(&a.id, a.error.as_deref()),
            Event::ReachoutTimelockUpdate(u) => self.saw_restriction(&u.state),
            Event::ChatPresence(p) => {
                if !p.source.is_from_me {
                    self.doing(&self.canonical(&p.source.chat), &self.canonical(&p.source.sender), p.state);
                }
            }
            Event::Presence(p) => self.on_presence(p),
            Event::HistorySync(history) => self.on_history(history),
            Event::GroupUpdate(g) => self.on_group_update(g),
            Event::ContactUpdate(c) => self.on_contact(c),
            Event::ContactRemoved(c) => self.not_in_contacts(&self.canonical(&c.jid)),
            Event::BusinessStatusUpdate(b) => self.on_business(b),
            Event::UserAboutUpdate(u) => {
                self.know(&self.canonical(&u.jid), |names| names.about = Some(u.status.clone()));
            }
            Event::ContactNumberChanged(c) => {
                let (old, new) = (self.canonical(&c.old_jid), self.canonical(&c.new_jid));
                self.change_number(&old, &new, c.timestamp.as_millis());
                if let Some(lid) = &c.new_lid {
                    self.learn_pair(lid, &c.new_jid);
                }
            }
            Event::PictureUpdate(p) => {
                let _ = self.errands.send(Errand::Avatar { id: self.canonical(&p.jid), changed: true });
            }
            Event::PinUpdate(u) => {
                self.on_pin(&self.settled(&u.jid), u);
            }
            Event::MuteUpdate(u) => {
                self.on_mute(&self.settled(&u.jid), u);
            }
            Event::ArchiveUpdate(u) => {
                self.on_archive(&self.settled(&u.jid), u);
            }
            Event::MarkChatAsReadUpdate(u) => {
                self.on_marked_read(&self.settled(&u.jid), u);
            }
            Event::DeleteChatUpdate(u) => self.on_delete(&self.settled(&u.jid), u),
            Event::ClearChatUpdate(u) => self.on_clear(&self.settled(&u.jid), u),
            Event::DeleteMessageForMeUpdate(u) => {
                self.removed(&self.settled(&u.chat_jid), &u.message_id);
            }
            Event::StarUpdate(u) => {
                let chat = self.settled(&u.chat_jid);
                self.star(&chat, &u.message_id, u.action.starred == Some(true), u.timestamp.as_millis());
            }
            Event::FavoriteStickerUpdate(u) => self.on_favorite_sticker(u),
            Event::RemoveRecentStickerUpdate(u) => self.on_recent_sticker_removed(u),
            _ => {}
        }
    }

    /// The chat a change of the settings is about. The address it came with is
    /// the one the phone knows the chat by, and answers must repeat it.
    fn settled(&self, address: &Jid) -> String {
        let chat = self.canonical(address);
        check("saving an address", self.store.saw_sync_jid(&chat, &jid::bare(address)));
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
            let sender = self.canonical(&s.sender);
            self.learn_names(&sender, None, Some(&info.push_name));
            self.learn_business(&sender, info.verified_name.as_deref(), None);
        }
        Some(self.canonical(chat))
    }

    pub fn on_message(self: &Arc<Self>, message: &wa::Message, info: &MessageInfo, timer: Option<u32>) {
        if info.source.is_from_me && info.source.chat.is_broadcast_list() {
            return self.on_own_list(message, info);
        }
        self.take_in(message, info, timer, false);
    }

    /// `to_list`: an own message that went to a broadcast list, in the chat of
    /// one of its people. It answers nothing there, and says nothing of how
    /// long the messages of that chat last.
    fn take_in(self: &Arc<Self>, message: &wa::Message, info: &MessageInfo, timer: Option<u32>, to_list: bool) {
        let Some(chat) = self.place(info) else { return };
        let from_me = info.source.is_from_me;
        if from_me && self.is_on_its_way(&info.id) {
            // Another device of the account has it, so the server does.
            return self.arrived(&info.id);
        }
        let sender = self.canonical(&info.source.sender);
        if !to_list && let Some(limit) = convert::limit(message) {
            self.on_limit(&chat, limit, info.timestamp.as_millis(), true);
        }
        if convert::is_album(message) {
            return self.on_album(self.entry_of(&chat, info), message);
        }
        match convert::action(message) {
            Action::Show(body) => {
                if !to_list && (jid::kind(&chat) == ChatKind::Direct || timer.is_some()) {
                    check("saving a timer", self.store.set_timer(&chat, timer.unwrap_or(0)));
                }
                if !from_me {
                    self.doing(&chat, &sender, ChatActivity::Idle);
                }
                let mut entry = self.entry_of(&chat, info);
                entry.proto = body.proto.clone();
                entry.kind = Some(body.kind.into());
                entry.secret = convert::secret(message);
                (entry.parent, entry.link) = self.whole_of(&chat, &info.id, message).unzip();
                if entry.part_of().is_some() {
                    return self.on_part(entry, body.thumbnail);
                }
                if let Some(label) = &body.label
                    && jid::kind(&chat) == ChatKind::Group
                {
                    self.tagged(&chat, &sender, Some(label.as_str()));
                }
                self.show(entry, *body, to_list);
                if from_me && let Some(sticker) = stickers::from_message(message, info.timestamp.as_millis()) {
                    // Sent from another device, so it is one the user likes.
                    self.note_sticker(sticker);
                }
                if from_me || check("reading a name", self.store.names(&sender)).contact.is_some() {
                    // Strangers do not get to fill the user's library.
                    self.note_pack(message);
                }
            }
            Action::React { target, emoji } => {
                let ts = info.timestamp.as_millis();
                self.reaction(&chat, &target, if from_me { ME } else { &sender }, &emoji, ts);
            }
            Action::Timer { seconds } if !to_list => check("saving a timer", self.store.set_timer(&chat, seconds)),
            Action::Label { text } if jid::kind(&chat) == ChatKind::Group => {
                self.tagged(&chat, &sender, Some(text.as_str()));
            }
            Action::Timer { .. } | Action::Label { .. } | Action::Ignore => {}
            change => {
                // The server stamps what a group admin deletes; nothing in
                // the message itself can be trusted to say so.
                let admin = info.edit == EditAttribute::AdminRevoke;
                self.change(&chat, &By { sender, from_me, ts: info.timestamp.as_millis(), admin }, change, message);
            }
        }
    }

    /// An own message to a broadcast list, sent from another device: each of
    /// the people it went to has it in the chat with them.
    fn on_own_list(self: &Arc<Self>, message: &wa::Message, info: &MessageInfo) {
        if info.bcl_participants.is_empty() {
            log::info!("[whatsapp] a message to a broadcast list does not say who got it, and is not shown");
        }
        for person in info.bcl_participants.iter().filter(|p| jid::is_chat(p)) {
            let mut copy = info.clone();
            copy.source.chat = person.to_non_ad();
            copy.source.recipient = None;
            copy.source.recipient_alt = None;
            copy.bcl_participants.clear();
            self.take_in(message, &copy, None, true);
        }
    }

    /// What the envelope of a message says about it, for the side store.
    fn entry_of(&self, chat: &str, info: &MessageInfo) -> Entry {
        Entry {
            chat: chat.to_string(),
            id: info.id.to_string(),
            wire_chat: jid::bare(&info.source.chat),
            sender: jid::bare(&info.source.sender),
            from_me: info.source.is_from_me,
            ts: info.timestamp.as_millis(),
            unread: !info.source.is_from_me,
            order: self.order(chat, &info.id),
            server_id: info.newsletter_server_id.and_then(|n| i64::try_from(n).ok()),
            ..Entry::default()
        }
    }

    fn show(&self, entry: Entry, body: Body, to_list: bool) {
        let (chat, from_me) = (entry.chat.as_str(), entry.from_me);
        let stood_in = check("reading a message", self.store.entry(chat, &entry.id)).filter(|e| e.stands_in());
        let fresh = match self.store.add(std::slice::from_ref(&entry)) {
            Ok(f) => f.first() == Some(&true),
            Err(e) => {
                log::error!("[whatsapp] recording a message: {e:#}");
                true
            }
        };
        if !fresh && stood_in.is_none() && self.is_filed(chat, &entry.id) {
            // The server repeats messages whose acknowledgement it missed.
            return;
        }
        let mut message = self.compose(&entry, body, if from_me { Delivery::Sent } else { Delivery::Read });
        self.dress(&entry, &mut message);
        if stood_in.is_some_and(|copy| self.one_author(&copy, &entry))
            && let Some(before) = self.host.get_message(&self.account, chat, &entry.id)
        {
            take_over(&mut message, before);
        }
        self.apply_waiting(&entry, &mut message);
        // One deleted before it came is news to nobody.
        let news = fresh && !from_me && message.content != Content::Deleted;
        if fresh && !news {
            check("recording a message", self.store.set_unread(chat, &entry.id, false));
        }
        // Answering from the phone means the chat was read there.
        let answers = from_me && !to_list;
        self.update_chat(chat, |c| {
            if answers {
                c.unread = 0;
            } else if news {
                c.unread += 1;
            }
        });
        if answers {
            check("marking a chat read", self.store.mark_read(chat, entry.ts, false));
        }
        self.host.upsert_message(message, news);
        self.free_strangers(chat, &entry.id, true);
    }

    /// Whether a message that is recorded has nothing more to do: it is shown,
    /// or it was deleted and must not come back.
    pub fn is_filed(&self, chat: &str, id: &str) -> bool {
        self.host.get_message(&self.account, chat, id).is_some()
            || check("reading a message", self.store.is_gone(chat, id))
    }

    /// Whether one of these addresses, as the text spells them, is the
    /// account's own.
    pub fn names_me(&self, mentions: &[String]) -> bool {
        mentions.iter().filter_map(|m| jid::parse(m)).any(|j| self.is_me(&jid::bare(&j)))
    }

    /// Whether a message is for me among the others of its chat: it mentions
    /// me, or everybody where that is not silenced.
    pub fn calls_me(&self, chat: &str, body: &Body) -> bool {
        self.names_me(&body.mentions) || (body.all && !self.hushes_everyone(chat))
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
        let (reply, elsewhere) = body.quote.as_ref().map(|q| self.quoted(entry, q)).unwrap_or_default();
        let whole = |id: &String| {
            // An answer to a copy is one to the message it belongs to.
            check("reading a message", self.store.parent_of(elsewhere.as_deref().unwrap_or(&entry.chat), id))
        };
        let sender_tag = body.label.clone().or_else(|| self.tag_of(&entry.chat, &sender));
        let (reply_to, no_forward) = (body.reply_to.as_ref().map(whole), body.no_forward);
        let mention = !entry.from_me && self.calls_me(&entry.chat, &body);
        let (content, entities) = self.finish(&entry.chat, &entry.id, body);
        Message {
            account: self.account.clone(),
            chat: entry.chat.clone(),
            id: entry.id.clone(),
            sender,
            sender_name,
            outgoing: entry.from_me,
            ts: entry.ts,
            reply_to,
            reply,
            mention,
            no_forward,
            content,
            entities,
            sender_tag: sender_tag.filter(|tag| !tag.is_empty()),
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

    /// What somebody is called in a group.
    fn tag_of(&self, chat: &str, person: &str) -> Option<String> {
        if jid::kind(chat) != ChatKind::Group {
            return None;
        }
        check("reading the members", self.store.member(chat, person))?.tag
    }

    /// The words of a text with the names of whom they mention, and what is
    /// formatted in them.
    fn worded(&self, text: &str, body: &Body) -> (String, Vec<TextEntity>) {
        // Nobody's phone sends one this long, and reading it holds up what
        // comes after it.
        if text.chars().count() > LONGEST {
            return (text.to_string(), Vec::new());
        }
        let user = |address: &str| address.split(['@', ':']).next().unwrap_or_default().to_string();
        let mut named = Vec::new();
        for address in body.mentions.iter().take(NAMED) {
            let value = jid::parse(address).map_or_else(|| address.clone(), |j| self.somebody(&j, None));
            named.push(Named { wrote: user(address), name: self.person(&value), value });
        }
        for (address, subject) in body.groups.iter().take(NAMED) {
            let value = jid::parse(address).map_or_else(|| address.clone(), |j| self.canonical(&j));
            let name = if subject.is_empty() { self.chat_name(&value) } else { subject.clone() };
            for wrote in [address.clone(), user(address)] {
                named.push(Named { wrote, name: name.clone(), value: value.clone() });
            }
        }
        let (text, entities) = marks::from_marks(text);
        marks::name_mentions(&text, entities, &named, body.all)
    }

    /// Reads the marks of a text, names the people it mentions and saves the
    /// inline preview.
    pub fn finish(&self, chat: &str, id: &str, mut body: Body) -> (Content, Vec<TextEntity>) {
        let content = std::mem::replace(&mut body.content, Content::Deleted);
        match content {
            // What stands for something else, like a place, has no marks.
            Content::Text { body: text } if body.kind == "text" => {
                let (text, entities) = self.worded(&text, &body);
                (Content::Text { body: text }, entities)
            }
            Content::Media(mut m) => {
                let (caption, entities) = m.caption.take().map(|c| self.worded(&c, &body)).unzip();
                m.caption = caption;
                if let Some(jpeg) = body.thumbnail {
                    m.thumbnail = keep_preview(&self.preview_file(chat, id), &jpeg).or(m.thumbnail);
                }
                (Content::Media(m), entities.unwrap_or_default())
            }
            other => (other, Vec::new()),
        }
    }

    /// What a message shows of the one it answers, and the chat that one is in
    /// when it is another.
    fn quoted(&self, entry: &Entry, quote: &Quote) -> (Option<ReplyPreview>, Option<String>) {
        let chat = quote.chat.as_deref().and_then(jid::parse).map(|j| self.canonical(&j));
        let chat = chat.filter(|chat| *chat != entry.chat);
        if quote.body.is_none() && chat.is_none() {
            return (None, None);
        }
        let mut reply = ReplyPreview { chat: chat.clone(), ..ReplyPreview::default() };
        let sender = quote.sender.as_deref().and_then(jid::parse).map(|j| self.canonical(&j));
        reply.sender_name = match sender {
            Some(me) if self.is_me(&me) => {
                Some(self.me().name).filter(|name| !name.is_empty()).unwrap_or_else(|| self.person(&me))
            }
            Some(id) if jid::kind(&id) == ChatKind::Direct => self.person(&id),
            Some(id) => self.chat_name(&id),
            None => String::new(),
        };
        if let Some(body) = &quote.body {
            let words = |text: &str| self.worded(text, body).0;
            match &body.content {
                Content::Text { body: text } if body.kind == "text" => reply.text = words(text),
                Content::Text { body: text } => reply.text = text.clone(),
                Content::Media(m) => {
                    reply.kind = Some(m.kind);
                    reply.text = m.caption.as_deref().map(words).unwrap_or_default();
                    let picture = body.thumbnail.as_deref();
                    reply.thumbnail = picture.and_then(|p| keep_preview(&self.quote_file(&entry.chat, &entry.id), p));
                }
                other => reply.text = other.preview(),
            }
        }
        if chat.as_deref().and_then(jid::parse).is_some_and(|j| j.is_status_broadcast()) {
            reply.text = match reply.text.as_str() {
                "" => texts::STATUS.to_string(),
                said => format!("{} · {said}", texts::STATUS),
            };
        }
        reply.text = reply.text.chars().take(QUOTED).collect();
        (Some(reply), chat)
    }

    pub fn reaction(&self, chat: &str, target: &str, sender: &str, emoji: &str, ts: Timestamp) {
        let target = &check("reading a message", self.store.parent_of(chat, target));
        check("saving a reaction", self.store.react(chat, target, sender, emoji, Some(ts)));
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
        let what = if check("reading a chat", self.store.chat(&chat)).phone_only {
            texts::ONLY_ON_PHONE
        } else if u.is_unavailable {
            "Message only available on your phone"
        } else {
            "Waiting for this message"
        };
        let entry = Entry {
            chat: chat.clone(),
            id: u.info.id.to_string(),
            wire_chat: jid::bare(&u.info.source.chat),
            sender: jid::bare(&u.info.source.sender),
            from_me: u.info.source.is_from_me,
            ts: u.info.timestamp.as_millis(),
            order: self.order(&chat, &u.info.id),
            ..Entry::default()
        };
        self.update_chat(&chat, |_| {});
        let content = if self.is_deleted_ahead(&entry) {
            // There is nothing to wait for.
            Content::Deleted
        } else {
            Content::Unsupported { description: what.into() }
        };
        check("keeping a line", self.store.put_line(&entry));
        self.host.upsert_message(self.compose(&entry, content.into(), Delivery::Sent), false);
    }

    fn on_receipt(self: &Arc<Self>, r: &whatsapp_rust::types::events::Receipt) {
        let chat = self.canonical(&r.source.chat);
        for id in &r.message_ids {
            if r.r#type != ReceiptType::ServerError {
                self.arrived(id);
            } else if !r.source.is_from_me {
                self.file_was_lost(id);
            }
        }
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
            let id = &check("reading a message", self.store.parent_of(&chat, id));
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

    pub fn read_elsewhere(&self, chat: &str, until: Timestamp) {
        check("marking a chat read", self.store.mark_read(chat, until, false));
        check("marking a chat read", self.store.seen(chat, until));
        let left = check("counting unread messages", self.store.unread_count(chat));
        self.update_known_chat(chat, |c| c.unread = c.unread.min(left));
    }

    // Groups

    /// A message or the network says whether a chat is left to the account's
    /// phone. Of two that say so the later one is right. `live`: it was not
    /// said long ago.
    pub fn on_limit(&self, chat: &str, limit: Limit, ts: Timestamp, live: bool) {
        // Whoever writes the message says since when, and nobody can say it of
        // a time to come: that would outlast every later word.
        let latest = if ts > 0 { ts } else { now_ms() };
        let since = limit.since.filter(|since| *since > 0).map_or(ts, |since| manage::in_ms(since).min(latest));
        let before = check("reading a chat", self.store.chat(chat)).phone_only;
        if !check("saving a chat", self.store.saw_change(chat, Dated::PhoneOnly, since)) || limit.on == before {
            return;
        }
        check("saving a chat", self.store.set_flag(chat, Flag::PhoneOnly, limit.on));
        self.redescribe(chat);
        if live {
            let text = if limit.on { texts::PHONE_ONLY } else { texts::OPEN_AGAIN };
            let line = ServiceLine { kind: "settings".into(), text: text.into(), ..ServiceLine::default() };
            self.update_chat(chat, |_| {});
            self.line(chat, &format!("notice-phone-{since}"), ts, Content::Service(line));
        }
    }

    fn on_group_update(&self, g: &whatsapp_rust::types::events::GroupUpdate) {
        let chat = self.canonical(&g.group_jid);
        if let (Some(a), Some(b)) = (&g.participant, &g.participant_pn) {
            self.learn_pair(a, b);
        }
        let outside = |chat: &str| {
            let standing = check("reading a group", self.store.group_row(chat)).standing;
            matches!(standing, Some(Membership::Left | Membership::Removed))
        };
        let was_outside = outside(&chat);
        let left = self.regroup(&chat, g);
        if matches!(&*g.action, GroupNotificationAction::Unknown { tag, .. } if tag == ONLY_PHONES) {
            self.on_limit(&chat, Limit { on: true, since: None }, g.timestamp.as_millis(), true);
        }
        self.redescribe(&chat);
        self.page_changed(&chat);
        let id = match &g.notification_id {
            Some(id) => format!("notice-{id}-{}", g.action_index),
            None => format!("notice-{}-{}", g.timestamp.as_millis(), g.action_index),
        };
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
            GroupNotificationAction::Add { participants, .. } => convert::joined(&who, &people(participants)),
            GroupNotificationAction::Remove { participants, .. } => {
                if left {
                    // One left from here has its line already.
                    if !was_outside {
                        self.say_left(&chat, &id, g.timestamp.as_millis());
                    }
                    return;
                }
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
                self.renamed_to(&chat, subject);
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
        self.update_chat(&chat, |_| {});
        self.line(&chat, &id, g.timestamp.as_millis(), Content::Notice { body });
    }

    /// Adds a line nobody wrote to a chat that is here.
    pub fn line(&self, chat: &str, id: &str, ts: Timestamp, content: Content) {
        self.notice(chat, id, ts, false, content);
    }

    /// Adds a service line or a call log entry to a chat.
    pub fn notice(&self, chat: &str, id: &str, ts: Timestamp, outgoing: bool, content: Content) {
        let entry = Entry {
            chat: chat.to_string(),
            id: id.to_string(),
            wire_chat: chat.to_string(),
            sender: chat.to_string(),
            from_me: outgoing,
            ts,
            order: self.order(chat, id),
            kind: Some("notice".into()),
            ..Entry::default()
        };
        // So that it goes with the rest when the chat is emptied, here and on
        // the other devices.
        check("recording a line", self.store.add(std::slice::from_ref(&entry)));
        check("saving a chat", self.store.saw_change(chat, Dated::ServiceLine, ts));
        self.host.upsert_message(
            Message {
                account: self.account.clone(),
                chat: chat.to_string(),
                id: id.to_string(),
                sender: chat.to_string(),
                sender_name: String::new(),
                outgoing,
                ts,
                no_forward: matches!(content, Content::Call { .. }),
                content,
                reply_to: None,
                reactions: Vec::new(),
                status: Delivery::Read,
                edited: false,
                played: false,
                error: None,
                mention: false,
                order: entry.order,
                replaces: None,
                ..Default::default()
            },
            false,
        );
    }
}

/// Gives a message what was known of it before: of the copy that stood in for
/// it, or of itself when it is sent again.
pub fn take_over(message: &mut Message, before: Message) {
    message.starred = before.starred;
    message.pinned = before.pinned;
    message.kept = before.kept;
    if let (Content::Media(new), Content::Media(old)) = (&mut message.content, before.content) {
        new.path = old.path;
        new.motion_path = old.motion_path.filter(|_| new.motion);
        new.state = old.state;
    }
}
