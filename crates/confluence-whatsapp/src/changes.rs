//! What one message does to another: edits, deletions, pins and the like. One
//! that comes before the message it is about waits in the side store.

use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::waproto::codec;

use crate::convert::{self, Action, Body, Link};
use crate::shared::{Shared, check, now_ms};
use crate::store::{Entry, ME, UNREADABLE, Waiting};
use crate::{jid, media, texts};

const MINUTE: Timestamp = 60_000;
const DAY: Timestamp = 24 * 60 * MINUTE;
/// How long after a message its author can change it, and delete it for
/// everybody: what the phones offer, and some more for the way.
const EDIT_FOR: Timestamp = 20 * MINUTE;
const DELETE_FOR: Timestamp = 3 * DAY;
/// Both of them in a channel.
const IN_CHANNELS: Timestamp = 30 * DAY;
/// How long a change waits for its message.
pub const WAIT_FOR: Timestamp = 30 * DAY;

/// `Waiting::kind` of a deletion: by whoever wrote the message, and by an admin.
const DELETION: &str = "delete";
const BY_ADMIN: &str = "delete by admin";
/// Of a star, which comes as a setting and not as a message.
const STAR: &str = "star";

/// Who changes a message, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct By {
    pub sender: String,
    pub from_me: bool,
    pub ts: Timestamp,
    /// The server says it was an admin of the group.
    pub admin: bool,
}

impl By {
    /// The account's own user, now.
    pub fn me(admin: bool) -> Self {
        By { sender: ME.into(), from_me: true, ts: now_ms(), admin }
    }
}

impl Shared {
    /// Does what a message asks to be done to another one, or keeps it until
    /// that one is here.
    pub fn change(&self, chat: &str, by: &By, change: Action, message: &wa::Message) {
        let (kind, target) = match &change {
            Action::Edit { target, .. } => ("edit", target),
            Action::Revoke { target } if by.admin => (BY_ADMIN, target),
            Action::Revoke { target } => (DELETION, target),
            Action::Pin { target, .. } => ("pin", target),
            Action::Keep { target, .. } => ("keep", target),
            Action::Vote { target } => ("vote", target),
            Action::Show(_) | Action::React { .. } | Action::Timer { .. } | Action::Label { .. } | Action::Ignore => {
                return;
            }
        };
        let target = target.clone();
        let (deletes, edits) = (matches!(change, Action::Revoke { .. }), matches!(change, Action::Edit { .. }));
        // What names a part is about the message it belongs to, and that one
        // may not be here yet.
        let whole = check("reading a message", self.store.parent_of(chat, &target));
        let there = check("reading a message", self.store.entry(chat, &whole));
        if there.is_some() || deletes {
            self.change_known(chat, &target, by, change);
        }
        let waits = match there {
            // New words for what stands in for a message are for that message
            // too, whenever it comes.
            Some(entry) => edits && entry.stands_in(),
            // Deleting a part that is here says nothing of its message.
            None => !deletes || whole == target,
        };
        if waits {
            // Only now: emptying the line that waits for a message drops the
            // changes that wait for it.
            let waiting = Waiting {
                target: whole,
                kind: kind.into(),
                sender: if by.from_me { ME.into() } else { by.sender.clone() },
                ts: by.ts,
                proto: codec::message_to_vec(message),
            };
            check("keeping a change", self.store.put_aside(chat, &waiting, now_ms()));
        }
    }

    /// Changes a message that is here.
    pub fn change_known(&self, chat: &str, target: &str, by: &By, change: Action) {
        let whole = check("reading a message", self.store.parent_of(chat, target));
        if whole != target && matches!(change, Action::Revoke { .. }) {
            return self.delete_part(chat, target, &whole, by);
        }
        let Some(mut m) = self.host.get_message(&self.account, chat, &whole) else { return };
        if self.alter(&mut m, by, change) {
            self.host.upsert_message(m, false);
        }
    }

    /// Deletes one copy or film of a message, which goes on without it. One
    /// that is not here, and that this copy stood in for, goes with it.
    fn delete_part(&self, chat: &str, id: &str, whole: &str, by: &By) {
        let part = check("reading a message", self.store.entry(chat, id)).filter(|part| !part.gone);
        if !part.is_some_and(|part| self.may_delete(&self.outline(&part), by)) {
            return;
        }
        self.drop_part(chat, id);
        let orphan = check("reading a message", self.store.entry(chat, whole)).is_some_and(|e| e.stands_in());
        let parts = check("reading the parts of a message", self.store.parts(chat, whole));
        if orphan
            && !parts.iter().any(|part| matches!(part.link, Some(Link::Copy(_))))
            && let Some(mut m) = self.host.get_message(&self.account, chat, whole)
            && self.alter_to_deleted(&mut m, by)
        {
            self.host.upsert_message(m, false);
        }
    }

    /// Makes a change to a message that is not told to the service here.
    /// Returns whether there was anything to change.
    fn alter(&self, m: &mut Message, by: &By, change: Action) -> bool {
        match change {
            Action::Edit { target, mut body } => {
                if target != m.id {
                    // It names a copy. The words are the message's as well, the
                    // file is not.
                    body.proto = None;
                }
                self.alter_words(m, by, *body)
            }
            Action::Revoke { .. } => self.alter_to_deleted(m, by),
            _ if m.content == Content::Deleted => false,
            Action::Pin { seconds, .. } => {
                let until = seconds.map(|s| by.ts + Timestamp::from(s) * 1000).filter(|until| *until > now_ms());
                check("saving a pin", self.store.pin(&m.chat, &m.id, &by.sender, by.ts, until));
                std::mem::replace(&mut m.pinned, until.is_some()) != until.is_some()
            }
            Action::Keep { kept, .. } => std::mem::replace(&mut m.kept, kept) != kept,
            // Votes are counted where polls are shown.
            _ => false,
        }
    }

    /// Whether whoever makes a change wrote the message.
    fn is_author(&self, m: &Message, by: &By) -> bool {
        if m.outgoing { by.from_me } else { !by.from_me && self.store.canonical(&m.sender) == by.sender }
    }

    fn in_time(&self, m: &Message, by: &By, limit: Timestamp, what: &str) -> bool {
        let limit = if jid::kind(&m.chat) == ChatKind::Channel { IN_CHANNELS } else { limit };
        let in_time = by.ts - m.ts <= limit;
        if !in_time {
            log::info!("[whatsapp] {what} that came too long after its message is ignored");
        }
        in_time
    }

    /// The library only checks a deletion against its own envelope: whether
    /// the sender wrote the message it names is known here alone.
    fn may_delete(&self, m: &Message, by: &By) -> bool {
        let by_admin = by.admin && jid::kind(&m.chat) != ChatKind::Direct;
        (by_admin || self.is_author(m, by)) && self.in_time(m, by, DELETE_FOR, "a deletion")
    }

    fn alter_words(&self, m: &mut Message, by: &By, body: Body) -> bool {
        let entry = check("reading a message", self.store.entry(&m.chat, &m.id));
        if m.content == Content::Deleted
            || !self.is_author(m, by)
            || entry.as_ref().and_then(|e| e.edited_ts).is_some_and(|last| last > by.ts)
            || !self.in_time(m, by, EDIT_FOR, "an edit")
        {
            return false;
        }
        // The edit of a caption may come without the keys of its file.
        let whole = !matches!(body.content, Content::Media(_)) || body.proto.as_deref().is_some_and(media::has_keys);
        let proto = match (&body.content, whole) {
            (_, true) => body.proto.clone(),
            (Content::Media(new), false) => {
                let stored = entry.as_ref().and_then(|e| codec::message_decode(e.proto.as_deref()?).ok());
                stored.map(|mut message| {
                    convert::set_caption(&mut message, new.caption.clone());
                    codec::message_to_vec(&message)
                })
            }
            _ => None,
        };
        check("saving an edit", self.store.edited(&m.chat, &m.id, proto.as_deref(), by.ts));
        m.mention = !m.outgoing && self.calls_me(&m.chat, &body);
        let mut content;
        (content, m.entities) = self.finish(&m.chat, &m.id, body);
        if let (Content::Media(new), Content::Media(old)) = (&mut content, &m.content) {
            // Editing a caption repeats the media, not the local copies.
            let thumbnail = new.thumbnail.take().or_else(|| old.thumbnail.clone());
            *new = if whole {
                let (path, motion_path) = (old.path.clone(), old.motion_path.clone());
                Media { path, motion_path, thumbnail, state: old.state, ..new.clone() }
            } else {
                Media { caption: new.caption.take(), thumbnail, ..old.clone() }
            };
        }
        m.content = content;
        m.edited = true;
        if let Some(entry) = check("reading a message", self.store.entry(&m.chat, &m.id)) {
            self.dress(&entry, m);
        }
        true
    }

    /// Leaves nothing of a message but that there was one.
    fn alter_to_deleted(&self, m: &mut Message, by: &By) -> bool {
        if m.content == Content::Deleted || !self.may_delete(m, by) {
            return false;
        }
        // The history does not always say who it was.
        if !self.is_author(m, by) && (by.from_me || by.sender != m.chat) {
            let me = || Some(self.me().name).filter(|name| !name.is_empty());
            m.deleted_by = if by.from_me { me() } else { Some(self.person(&by.sender)) };
            m.note = Some(texts::BY_ADMIN.into());
        }
        let line = check("reading a chat", self.store.unreadable(&m.chat)).into_iter().find(|line| line.id == m.id);
        check("emptying a message", self.store.wipe(&m.chat, &m.id));
        let who = if by.from_me { ME } else { &by.sender };
        check("emptying a message", self.store.set_gone_by(&m.chat, &m.id, who));
        if !check("reading a message", self.store.has(&m.chat, &m.id)) {
            // It is still one that nobody here could read.
            let line = line.unwrap_or_else(|| Entry {
                chat: m.chat.clone(),
                id: m.id.clone(),
                wire_chat: m.chat.clone(),
                sender: m.sender.clone(),
                from_me: m.outgoing,
                ts: m.ts,
                ..Entry::default()
            });
            check("keeping a line", self.store.put_line(&line));
        }
        self.forget_preview(&m.chat, &m.id);
        self.remove_files(m);
        m.content = Content::Deleted;
        m.entities.clear();
        m.reply = None;
        m.reactions.clear();
        m.mention = false;
        m.pinned = false;
        true
    }

    // Changes that waited

    /// Makes the changes that came before a message, which is stored and not
    /// shown yet.
    pub fn apply_waiting(&self, entry: &Entry, m: &mut Message) {
        for w in check("reading changes", self.store.waiting(&entry.chat, &entry.id)) {
            if w.kind == STAR {
                m.starred = w.proto == [1];
            } else if let Some((by, change)) = self.read(&w) {
                let stays = match change {
                    // For what counts them.
                    Action::Vote { .. } => true,
                    // For the message this one stands in for.
                    Action::Edit { .. } => entry.stands_in(),
                    _ => false,
                };
                self.alter(m, &by, change);
                if stays {
                    continue;
                }
            }
            check("dropping a change", self.store.waited(&entry.chat, &w));
        }
    }

    /// Whether somebody who may do it deleted a message before it came.
    pub fn is_deleted_ahead(&self, entry: &Entry) -> bool {
        let m = self.outline(entry);
        let waiting = check("reading changes", self.store.waiting(&entry.chat, &entry.id));
        let mut changes = waiting.iter().filter_map(|w| self.read(w));
        changes.any(|(by, change)| matches!(change, Action::Revoke { .. }) && self.may_delete(&m, &by))
    }

    /// What says who may change a message, of one that is not shown.
    fn outline(&self, entry: &Entry) -> Message {
        Message {
            chat: entry.chat.clone(),
            sender: jid::parse(&entry.sender).map_or_else(|| entry.sender.clone(), |j| self.canonical(&j)),
            outgoing: entry.from_me,
            ts: entry.ts,
            ..Message::default()
        }
    }

    /// What a kept change asks for. A line that waits asks for nothing.
    fn read(&self, w: &Waiting) -> Option<(By, Action)> {
        if w.kind == UNREADABLE {
            return None;
        }
        // Whose hidden address it came from may be known by now.
        let sender = self.store.canonical(&w.sender);
        let by = By { sender, from_me: w.sender == ME, ts: w.ts, admin: w.kind == BY_ADMIN };
        let message = codec::message_decode(&w.proto).ok()?;
        Some((by, convert::action(&message)))
    }

    /// A message got its star, or lost it, on any device.
    pub fn star(&self, chat: &str, target: &str, starred: bool, ts: Timestamp) {
        let whole = check("reading a message", self.store.parent_of(chat, target));
        if !check("reading a message", self.store.has(chat, &whole)) {
            let proto = vec![u8::from(starred)];
            let waiting = Waiting { target: whole, kind: STAR.into(), sender: ME.into(), ts, proto };
            check("keeping a change", self.store.put_aside(chat, &waiting, now_ms()));
            return;
        }
        if let Some(mut m) = self.host.get_message(&self.account, chat, &whole)
            && std::mem::replace(&mut m.starred, starred) != starred
        {
            self.host.upsert_message(m, false);
        }
    }

    /// Takes off the pins that are over.
    pub fn end_pins(&self) {
        for (chat, id) in check("reading pins", self.store.ended_pins(now_ms())) {
            check("saving a pin", self.store.pin(&chat, &id, "", 0, None));
            if let Some(mut m) = self.host.get_message(&self.account, &chat, &id)
                && std::mem::replace(&mut m.pinned, false)
            {
                self.host.upsert_message(m, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::types::message::EditAttribute;
    use whatsapp_rust::wacore::time::from_secs;
    use whatsapp_rust::waproto::whatsapp::message as pb;
    use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type;

    use super::*;
    use crate::shared::lock;
    use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, conversation, envelope, protocol, stored, unreadable};

    const LUIS: &str = "34600999888@s.whatsapp.net";
    const ME_PN: &str = "34999@s.whatsapp.net";
    /// When `envelope` says that its messages are from.
    const THEN: i64 = 1_700_000_000;

    fn edit(target: &str, text: &str) -> wa::Message {
        protocol(Type::MESSAGE_EDIT, target, Some(wa::Message::text(text)))
    }

    fn revoke(target: &str) -> wa::Message {
        protocol(Type::REVOKE, target, None)
    }

    /// Receives something of `sender`, `after` seconds later than the others.
    fn later(b: &Bench, id: &str, chat: &str, sender: &str, after: i64, message: &wa::Message) {
        let mut info = envelope(id, chat, sender, None);
        info.timestamp = from_secs(THEN + after).unwrap();
        b.shared.on_message(message, &info, None);
    }

    fn text(b: &Bench, chat: &str, id: &str) -> (String, bool) {
        let m = b.message(chat, id);
        (m.content.preview(), m.edited)
    }

    fn waiting(b: &Bench, chat: &str, id: &str) -> usize {
        b.shared.store.waiting(chat, id).unwrap().len()
    }

    #[tokio::test]
    async fn edit_before_target() {
        let b = bench();
        later(&b, "E", ANA, ANA, 30, &edit("M", "new"));
        // Somebody else cannot change her words, however early.
        later(&b, "X", ANA, ME_PN, 40, &edit("M", "mine"));
        assert!(lock(&b.host.messages).is_empty());
        b.receive("M", ANA, ANA, None, &wa::Message::text("old"));
        assert_eq!(text(&b, ANA, "M"), ("new".into(), true));
        assert_eq!((b.chat(ANA).unread, lock(&b.host.notified).clone()), (1, vec!["M".to_string()]));
        assert_eq!(waiting(&b, ANA, "M"), 0);
        // What an answer would quote is the new text too.
        let kept = b.shared.store.message(ANA, "M").unwrap().unwrap();
        assert_eq!(kept.text_content(), Some("new"));
    }

    #[tokio::test]
    async fn revoke_before_target() {
        let b = bench();
        later(&b, "D", ANA, ANA, 30, &revoke("M"));
        b.receive("M", ANA, ANA, None, &wa::Message::text("oops"));
        assert_eq!(b.message(ANA, "M").content, Content::Deleted);
        assert!(lock(&b.host.notified).is_empty());
        assert_eq!((b.chat(ANA).unread, b.shared.store.unread_count(ANA).unwrap()), (0, 0));
        assert!(b.shared.store.message(ANA, "M").unwrap().is_none());
        // It does not come back when the server repeats it.
        b.receive("M", ANA, ANA, None, &wa::Message::text("oops"));
        assert_eq!(b.message(ANA, "M").content, Content::Deleted);

        // By somebody who may not: nothing happens. By an admin: it does.
        for (id, by, gone) in [("G1", EditAttribute::Empty, false), ("G2", EditAttribute::AdminRevoke, true)] {
            let mut info = envelope("D", GROUP, LUIS, None);
            info.edit = by;
            b.shared.on_message(&revoke(id), &info, None);
            b.receive(id, GROUP, ANA, None, &wa::Message::text("hi"));
            assert_eq!(b.message(GROUP, id).content == Content::Deleted, gone, "{id}");
        }
    }

    #[tokio::test]
    async fn revoke_of_what_cannot_be_read_yet() {
        for in_history in [false, true] {
            let b = bench();
            b.shared.on_event(&unreadable("M", ANA, ANA));
            // Not everybody may take the line away.
            later(&b, "X", ANA, ME_PN, 20, &revoke("M"));
            assert_ne!(b.message(ANA, "M").content, Content::Deleted);
            later(&b, "D", ANA, ANA, 30, &revoke("M"));
            assert_eq!(b.message(ANA, "M").content, Content::Deleted);
            // Nor does the next try to read it bring it back, nor the message.
            b.shared.on_event(&unreadable("M", ANA, ANA));
            assert_eq!(b.message(ANA, "M").content, Content::Deleted);
            let secret = wa::Message::text("secret");
            if in_history {
                let row = stored("M", false, THEN as u64, Some(secret));
                b.shared.on_conversation(&conversation(ANA, vec![row]), true);
            } else {
                b.receive("M", ANA, ANA, None, &secret);
            }
            assert_eq!((b.message(ANA, "M").content, b.chat(ANA).unread), (Content::Deleted, 0));
            assert!(lock(&b.host.notified).is_empty());
            assert!(b.shared.store.message(ANA, "M").unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn a_change_waits_for_whose_it_is() {
        // The change comes from a hidden address, and whose it is becomes
        // known before the message comes.
        let b = bench();
        later(&b, "E", GROUP, ANA_LID, 30, &edit("M", "new"));
        later(&b, "D", GROUP, ANA_LID, 30, &revoke("N"));
        b.shared.learn_lid(ANA_LID, ANA);
        for id in ["M", "N"] {
            b.receive(id, GROUP, ANA, None, &wa::Message::text("old"));
        }
        assert_eq!(text(&b, GROUP, "M"), ("new".into(), true));
        assert_eq!(b.message(GROUP, "N").content, Content::Deleted);
        assert_eq!((waiting(&b, GROUP, "M"), waiting(&b, GROUP, "N")), (0, 0));
        assert_eq!(*lock(&b.host.notified), ["M"]);
    }

    #[tokio::test]
    async fn two_edits_before_target() {
        for order in [[(30, "second"), (20, "first")], [(20, "first"), (30, "second")]] {
            let b = bench();
            for (after, new) in order {
                later(&b, "E", ANA, ANA, after, &edit("M", new));
            }
            b.receive("M", ANA, ANA, None, &wa::Message::text("old"));
            assert_eq!(text(&b, ANA, "M"), ("second".into(), true));
            // Nor does an older one that comes last change it back.
            later(&b, "E3", ANA, ANA, 25, &edit("M", "between"));
            assert_eq!(text(&b, ANA, "M").0, "second");
        }
    }

    #[tokio::test]
    async fn history_edit_for_live_target() {
        let b = bench();
        // Page by page, the newest first: the change comes before its message.
        let change = stored("E", false, THEN as u64 + 60, Some(edit("M", "new")));
        b.shared.on_conversation(&conversation(ANA, vec![change.clone()]), true);
        let old = stored("M", false, THEN as u64, Some(wa::Message::text("old")));
        b.shared.on_conversation(&conversation(ANA, vec![old]), true);
        assert_eq!(text(&b, ANA, "M"), ("new".into(), true));

        // And one in the history of a message that came live.
        let b = bench();
        b.receive("M", ANA, ANA, None, &wa::Message::text("old"));
        b.shared.on_conversation(&conversation(ANA, vec![change]), false);
        assert_eq!(text(&b, ANA, "M"), ("new".into(), true));
        assert_eq!(b.chat(ANA).unread, 1);
    }

    #[tokio::test]
    async fn a_late_edit_is_ignored() {
        const HOUR: i64 = 3600;
        let b = bench();
        for id in ["M", "N"] {
            b.receive(id, ANA, ANA, None, &wa::Message::text("old"));
        }
        later(&b, "E1", ANA, ANA, 21 * 60, &edit("M", "too late"));
        assert_eq!(text(&b, ANA, "M"), ("old".into(), false));
        later(&b, "E2", ANA, ANA, 19 * 60, &edit("M", "in time"));
        assert_eq!(text(&b, ANA, "M"), ("in time".into(), true));
        later(&b, "D1", ANA, ANA, 73 * HOUR, &revoke("M"));
        assert_ne!(b.message(ANA, "M").content, Content::Deleted);
        later(&b, "D2", ANA, ANA, 71 * HOUR, &revoke("N"));
        assert_eq!(b.message(ANA, "N").content, Content::Deleted);
        // Early ones have the same time.
        later(&b, "E3", ANA, ANA, 21 * 60, &edit("P", "too late"));
        b.receive("P", ANA, ANA, None, &wa::Message::text("old"));
        assert_eq!((text(&b, ANA, "P"), waiting(&b, ANA, "P")), (("old".into(), false), 0));
        // A channel gives both of them a month.
        let channel = "120363111111111111@newsletter";
        b.receive("C", channel, channel, None, &wa::Message::text("old"));
        later(&b, "E4", channel, channel, 29 * 24 * HOUR, &edit("C", "new"));
        assert_eq!(text(&b, channel, "C"), ("new".into(), true));
    }

    fn key(id: &str) -> MessageField<wa::MessageKey> {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        MessageField::some(key)
    }

    fn pin(target: &str, on: bool, lasts: u32) -> wa::Message {
        use pb::pin_in_chat_message::Type as Pin;
        let mut p = pb::PinInChatMessage::default();
        p.key = key(target);
        p.r#type = Some(if on { Pin::PIN_FOR_ALL } else { Pin::UNPIN_FOR_ALL });
        let mut beside = wa::MessageContextInfo::default();
        beside.message_add_on_duration_in_secs = Some(lasts);
        let mut m = wa::Message::default();
        m.pin_in_chat_message = MessageField::some(p);
        m.message_context_info = MessageField::some(beside);
        m
    }

    #[tokio::test]
    async fn a_pin_waits_for_its_message() {
        let now = now_ms() / 1000 - THEN;
        let b = bench();
        later(&b, "P", GROUP, LUIS, now, &pin("M", true, 3600));
        assert!(lock(&b.host.messages).is_empty());
        b.receive("M", GROUP, ANA, None, &wa::Message::text("read this"));
        assert!(b.message(GROUP, "M").pinned);
        assert_eq!(waiting(&b, GROUP, "M"), 0);
        later(&b, "U", GROUP, LUIS, now + 1, &pin("M", false, 0));
        assert!(!b.message(GROUP, "M").pinned);

        // One that is over by the time its message comes pins nothing.
        later(&b, "P2", GROUP, LUIS, now - 7200, &pin("N", true, 3600));
        b.receive("N", GROUP, ANA, None, &wa::Message::text("old news"));
        assert!(!b.message(GROUP, "N").pinned);

        // And one that ends while nobody looks is off at the next connection.
        b.receive("O", GROUP, ANA, None, &wa::Message::text("for a moment"));
        later(&b, "P3", GROUP, LUIS, now, &pin("O", true, 3600));
        assert!(b.message(GROUP, "O").pinned);
        b.shared.store.pin(GROUP, "O", LUIS, now_ms() - 10, Some(now_ms() - 5)).unwrap();
        b.shared.end_pins();
        assert!(!b.message(GROUP, "O").pinned);
    }

    #[tokio::test]
    async fn stars_keeps_and_votes_wait_too() {
        let b = bench();
        b.shared.star(ANA, "M", true, 5);
        let mut k = pb::KeepInChatMessage::default();
        k.key = key("M");
        k.keep_type = Some(wa::KeepType::KEEP_FOR_ALL);
        let mut keep = wa::Message::default();
        keep.keep_in_chat_message = MessageField::some(k);
        later(&b, "K", ANA, ANA, 30, &keep);
        let mut v = pb::PollUpdateMessage::default();
        v.poll_creation_message_key = key("M");
        let mut vote = wa::Message::default();
        vote.poll_update_message = MessageField::some(v);
        later(&b, "V", ANA, ANA, 30, &vote);
        assert_eq!(waiting(&b, ANA, "M"), 3);
        b.receive("M", ANA, ANA, None, &wa::Message::text("hi"));
        let m = b.message(ANA, "M");
        assert_eq!((m.starred, m.kept), (true, true));
        // The vote stays for whoever counts it.
        assert_eq!(waiting(&b, ANA, "M"), 1);
        b.shared.star(ANA, "M", false, 6);
        assert!(!b.message(ANA, "M").starred);
    }

    #[tokio::test]
    async fn a_change_does_not_wait_for_ever() {
        let b = bench();
        later(&b, "E", ANA, ANA, 30, &edit("M", "new"));
        b.shared.store.stop_waiting(now_ms() - WAIT_FOR).unwrap();
        assert_eq!(waiting(&b, ANA, "M"), 1);
        b.shared.store.stop_waiting(now_ms() + 1).unwrap();
        assert_eq!(waiting(&b, ANA, "M"), 0);
        // Nor does it outlive its chat.
        later(&b, "E", ANA, ANA, 30, &edit("M", "new"));
        b.shared.store.delete_chat(ANA, THEN * 1000).unwrap();
        assert_eq!(waiting(&b, ANA, "M"), 0);
    }
}
