//! Applies converted events to the stored messages.
//!
//! A [`Batch`] collects the changes of one room update, so that an edit or a
//! reaction in the same update as its message reaches the daemon as one record.

use std::collections::{HashMap, HashSet};

use confluence_core::backend::Host;
use confluence_core::model::{Content, Delivery, Media, MediaKind, Message, Timestamp};

use crate::links::{Edit, Links, Marks};
use crate::mapping::Mapped;
use crate::sync::now;

/// Voice notes of the history older than this count as listened to. What came
/// during a shorter absence is read as history too.
const LISTENED_AFTER: Timestamp = 24 * 60 * 60 * 1000;
/// Added to the place of a message of the history that is newer than stored
/// ones of the same time. Those have a place of 0 or less.
const AFTER_STORED: i64 = 1 << 40;

pub struct Batch<'a> {
    host: &'a dyn Host,
    links: &'a Links,
    account: &'a str,
    chat: &'a str,
    me: &'a str,
    marks: Marks,
    changed: Vec<Message>,
    index: HashMap<String, usize>,
    notify: HashSet<String>,
    /// Messages the daemon did not have.
    added: HashSet<String>,
    /// Time of the newest message stored before the chat's open hole.
    hole: Option<Timestamp>,
    /// How many of the `changed` ones come before a message stored before the
    /// hole, and so are not in it.
    before_hole: usize,
}

impl<'a> Batch<'a> {
    pub fn new(host: &'a dyn Host, links: &'a Links, account: &'a str, chat: &'a str, me: &'a str) -> Self {
        Self {
            host,
            links,
            account,
            chat,
            me,
            marks: links.marks(chat),
            changed: Vec::new(),
            index: HashMap::new(),
            notify: HashSet::new(),
            added: HashSet::new(),
            hole: links.gap_start(chat),
            before_hole: 0,
        }
    }

    fn get(&self, id: &str) -> Option<Message> {
        match self.index.get(id) {
            Some(i) => self.changed.get(*i).cloned(),
            None => self.host.get_message(self.account, self.chat, id),
        }
    }

    fn put(&mut self, message: Message) {
        match self.index.get(&message.id) {
            Some(i) => self.changed[*i] = message,
            None => {
                self.index.insert(message.id.clone(), self.changed.len());
                self.changed.push(message);
            }
        }
    }

    /// Applies one event. `session` is the key an undecryptable event waits for.
    /// `notify` asks for a notification if it turns out to be a new message.
    pub fn apply(&mut self, mapped: Mapped, session: Option<&str>, notify: bool) {
        match mapped {
            Mapped::Message { message, edit } => self.message(*message, edit, session, notify),
            Mapped::Edit(edit) => {
                if !self.links.save_edit(self.chat, &edit) {
                    return;
                }
                if let Some(mut message) = self.get(&edit.target)
                    && message.sender == edit.sender
                    && message.content != Content::Deleted
                {
                    set_edited(&mut message, edit.content);
                    self.put(message);
                }
            }
            Mapped::Reaction(row) => {
                self.links.add_reaction(self.chat, &row);
                self.refresh_reactions(&row.target);
            }
            Mapped::Redaction { target } => self.redact(&target),
            Mapped::Status { target, status } => {
                if let Some(mut message) = self.get(&target)
                    && message.outgoing
                    && raise(&mut message.status, status)
                {
                    self.put(message);
                }
            }
            Mapped::Ignored => {}
        }
    }

    fn message(&mut self, mut message: Message, edit: Option<Edit>, session: Option<&str>, notify: bool) {
        let old = self.get(&message.id);
        if let Some(old) = &old
            && self.hole.is_some_and(|since| old.ts <= since)
            && old.order <= 0
        {
            self.before_hole = self.changed.len();
        }
        let was_undecrypted = old.as_ref().is_some_and(|old| matches!(old.content, Content::Unsupported { .. }));
        match session {
            Some(_) if old.is_some() && !was_undecrypted => return,
            Some(session) => self.links.add_undecrypted(self.chat, &message.id, session),
            None if was_undecrypted => self.links.remove_undecrypted(&message.id),
            None => {}
        }

        if message.content == Content::Deleted {
            self.links.clear_reactions(self.chat, &message.id);
            self.links.clear_edits(self.chat, &message.id);
        } else {
            if let Some(edit) = edit {
                self.links.save_edit(self.chat, &edit);
            }
            if let Some(content) = self.links.edit(self.chat, &message.id, &message.sender) {
                set_edited(&mut message, content);
            }
            message.reactions = self.links.reactions(self.chat, &message.id, self.me);
        }

        if let Some(old) = &old {
            if old.content == Content::Deleted {
                return;
            }
            keep_local_files(&mut message.content, &old.content);
            message.played = old.played;
            message.order = old.order;
            // Read again, an event may come without what the push rules say.
            message.mention |= old.mention && message.content != Content::Deleted;
            if message.outgoing {
                raise(&mut message.status, old.status);
            }
        }
        if message.outgoing {
            if message.ts <= self.marks.delivered {
                raise(&mut message.status, Delivery::Delivered);
            }
            if message.ts <= self.marks.read {
                raise(&mut message.status, Delivery::Read);
            }
            if message.status != Delivery::Read {
                self.links.add_unread_own(self.chat, &message.id, message.ts);
            }
        }

        if old.is_none() {
            self.added.insert(message.id.clone());
        }
        let announced = matches!(message.content, Content::Text { .. } | Content::Media(_) | Content::Call { .. })
            || matches!(message.content, Content::Unsupported { .. }) && session.is_none();
        if notify && announced && !message.outgoing && (old.is_none() || was_undecrypted) {
            self.notify.insert(message.id.clone());
        }
        self.put(message);
    }

    /// Shows an edit the account made here. It is recorded when the server
    /// sends it back, with the time the server gave it.
    pub fn show_edit(&mut self, target: &str, content: Content) {
        if let Some(mut message) = self.get(target)
            && message.content != Content::Deleted
        {
            set_edited(&mut message, content);
            self.put(message);
        }
    }

    pub fn refresh_reactions(&mut self, target: &str) {
        if let Some(mut message) = self.get(target)
            && message.content != Content::Deleted
        {
            message.reactions = self.links.reactions(self.chat, target, self.me);
            self.put(message);
        }
    }

    fn redact(&mut self, target: &str) {
        if let Some(mut message) = self.get(target) {
            message.content = Content::Deleted;
            message.reactions.clear();
            message.edited = false;
            message.mention = false;
            self.links.clear_reactions(self.chat, target);
            self.links.clear_edits(self.chat, target);
            self.links.remove_undecrypted(target);
            self.notify.remove(target);
            self.put(message);
        } else if let Some(message) = self.links.remove_reaction(target) {
            self.refresh_reactions(&message);
        }
    }

    /// Hands the changes to the daemon and returns how many messages are new.
    pub fn finish(mut self, history: bool) -> usize {
        if history {
            self.place_history();
            if !self.changed.is_empty() {
                self.host.upsert_messages(self.changed);
            }
        } else {
            for message in self.changed {
                let notify = self.notify.contains(&message.id);
                self.host.upsert_message(message, notify);
            }
        }
        self.added.len()
    }

    /// Fills in what the history does not tell about the messages the daemon
    /// did not have.
    fn place_history(&mut self) {
        if self.added.is_empty() {
            return;
        }
        // Each batch is in the order of the room, but the newest batch comes
        // first. Bridged messages often share their time, also across batches.
        let mut places = self.links.places_before(self.chat, self.added.len())..;
        let listened = now() - LISTENED_AFTER;
        // Time of the newest stored message that comes before in the batch.
        let mut passed = None;
        for (i, message) in self.changed.iter_mut().enumerate() {
            if !self.added.contains(&message.id) {
                passed = passed.max(Some(message.ts));
                continue;
            }
            let place = places.next().unwrap_or_default();
            let ts = Some(message.ts);
            let in_hole = i >= self.before_hole && ts == self.hole;
            message.order = if in_hole || ts == passed { place + AFTER_STORED } else { place };
            // Matrix does not say what was listened to. A message that waits
            // for its key may turn out to be a voice note.
            let sound = match &message.content {
                Content::Media(media) => matches!(media.kind, MediaKind::Voice | MediaKind::Audio),
                Content::Unsupported { .. } => true,
                _ => false,
            };
            message.played = sound && !message.outgoing && message.ts < listened;
        }
    }
}

/// Records that others received or read the room up to a time, and updates the
/// account's own messages.
pub fn apply_marks(host: &dyn Host, links: &Links, account: &str, chat: &str, new: Marks) {
    let old = links.marks(chat);
    if new.read <= old.read && new.delivered <= old.delivered {
        return;
    }
    links.raise_marks(chat, new);
    for (ts, status) in [(new.read, Delivery::Read), (new.delivered, Delivery::Delivered)] {
        for id in links.unread_own_until(chat, ts) {
            if let Some(mut message) = host.get_message(account, chat, &id)
                && raise(&mut message.status, status)
            {
                host.upsert_message(message, false);
            }
        }
        if status == Delivery::Read {
            links.forget_unread_own_until(chat, ts);
        }
    }
}

fn set_edited(message: &mut Message, mut content: Content) {
    keep_local_files(&mut content, &message.content);
    message.content = content;
    message.edited = true;
}

/// A message seen again must not lose what was already downloaded for it.
fn keep_local_files(new: &mut Content, old: &Content) {
    let (Content::Media(new), Content::Media(old)) = (new, old) else { return };
    let same_size = |a: &Media, b: &Media| a.size.is_none() || b.size.is_none() || a.size == b.size;
    if new.kind == old.kind && same_size(new, old) {
        if new.path.is_none() {
            new.path = old.path.clone();
        }
        if new.thumbnail.is_none() {
            new.thumbnail = old.thumbnail.clone();
        }
    }
}

/// Moves a delivery status forward only; reports whether it changed.
fn raise(status: &mut Delivery, new: Delivery) -> bool {
    let rank = |status: Delivery| match status {
        Delivery::Pending => 0,
        Delivery::Sent => 1,
        // A bridge that failed may still deliver the message later.
        Delivery::Failed => 2,
        Delivery::Delivered => 3,
        Delivery::Read => 4,
    };
    let forward = rank(new) > rank(*status);
    if forward {
        *status = new;
    }
    forward
}

#[cfg(test)]
pub mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use confluence_core::model::*;

    use super::*;
    use crate::links::{Gap, ReactionRow};

    /// In-memory stand-in for the daemon.
    #[derive(Default)]
    pub struct FakeHost {
        pub messages: Mutex<HashMap<String, Message>>,
        pub notified: Mutex<Vec<String>>,
        pub secrets: Mutex<HashMap<String, String>>,
        pub chats: Mutex<HashMap<String, Chat>>,
        pub states: Mutex<Vec<AccountState>>,
        pub typists: Mutex<Vec<String>>,
        pub stickers: Mutex<Vec<(Vec<u8>, StickerInfo)>>,
        pub unstarred: Mutex<Vec<String>>,
        /// `(message, done, total)` of the transfers.
        pub progress: Mutex<Vec<(String, u64, Option<u64>)>>,
        /// What was reported about the need for the recovery key.
        pub verification: Mutex<Vec<bool>>,
        pub settings: Mutex<Settings>,
        /// What was reported about the bridges of the account.
        pub bridges: Mutex<Vec<Vec<BridgeState>>>,
        pub dir: PathBuf,
    }

    impl Host for FakeHost {
        fn account_state(&self, _: &str, state: AccountState) {
            self.states.lock().unwrap().push(state);
        }
        fn account_profile(&self, _: &str, _: &str, _: Option<&str>) {}
        fn account_needs_verification(&self, _: &str, needed: bool) {
            self.verification.lock().unwrap().push(needed);
        }
        fn upsert_chat(&self, chat: Chat) {
            self.chats.lock().unwrap().insert(chat.id.clone(), chat);
        }
        fn get_chat(&self, _: &str, id: &str) -> Option<Chat> {
            self.chats.lock().unwrap().get(id).cloned()
        }
        fn remove_chat(&self, _: &str, id: &str) {
            self.chats.lock().unwrap().remove(id);
        }
        fn upsert_message(&self, message: Message, notify: bool) {
            if notify {
                self.notified.lock().unwrap().push(message.id.clone());
            }
            // The daemon keeps the time of the newest message in the chat.
            if let Some(chat) = self.chats.lock().unwrap().get_mut(&message.chat) {
                chat.last_ts = chat.last_ts.max(message.ts);
            }
            self.messages.lock().unwrap().insert(message.id.clone(), message);
        }
        fn upsert_messages(&self, messages: Vec<Message>) {
            messages.into_iter().for_each(|m| self.upsert_message(m, false));
        }
        fn get_message(&self, _: &str, _: &str, id: &str) -> Option<Message> {
            self.messages.lock().unwrap().get(id).cloned()
        }
        fn remove_message(&self, _: &str, _: &str, _: &str) {}
        fn typing(&self, _: &str, _: &str, users: Vec<String>) {
            *self.typists.lock().unwrap() = users;
        }
        fn transfer_progress(&self, _: &str, _: &str, message: &str, done: u64, total: Option<u64>) {
            self.progress.lock().unwrap().push((message.into(), done, total));
        }
        fn settings(&self) -> Settings {
            self.settings.lock().unwrap().clone()
        }
        fn account_bridges(&self, _: &str, bridges: Vec<BridgeState>) {
            self.bridges.lock().unwrap().push(bridges);
        }
        fn call(&self, _: CallInfo) {}
        fn login_step(&self, _: u64, _: LoginStep) {}
        fn add_sticker(&self, _: &std::path::Path, _: bool, _: Timestamp) {}
        fn sync_sticker(&self, _: &str, file: &std::path::Path, info: StickerInfo) {
            self.stickers.lock().unwrap().push((std::fs::read(file).unwrap(), info));
        }
        fn unstar_sticker(&self, id: &str) {
            self.unstarred.lock().unwrap().push(id.into());
        }
        fn data_dir(&self, _: &str) -> PathBuf {
            self.dir.join("data")
        }
        fn media_dir(&self, _: &str) -> PathBuf {
            self.dir.join("media")
        }
        fn save_secret(&self, _: &str, key: &str, value: &str) {
            self.secrets.lock().unwrap().insert(key.into(), value.into());
        }
        fn load_secret(&self, _: &str, key: &str) -> Option<String> {
            self.secrets.lock().unwrap().get(key).cloned()
        }
    }

    const ME: &str = "@me:x";

    fn text(body: &str) -> Content {
        Content::Text { body: body.into() }
    }

    fn message(id: &str, sender: &str, ts: Timestamp, content: Content) -> Mapped {
        Mapped::Message {
            message: Box::new(Message {
                account: "a".into(),
                chat: "!r".into(),
                id: id.into(),
                sender: sender.into(),
                sender_name: sender.into(),
                outgoing: sender == ME,
                ts,
                content,
                reply_to: None,
                reactions: Vec::new(),
                status: Delivery::Sent,
                edited: false,
                played: false,
                error: None,
                mention: false,
                order: 0,
                replaces: None,
                ..Default::default()
            }),
            edit: None,
        }
    }

    fn edit(ts: Timestamp, body: &str) -> Mapped {
        Mapped::Edit(Edit { target: "$1".into(), sender: "@ana:x".into(), ts, content: text(body) })
    }

    fn reaction(id: &str, sender: &str) -> Mapped {
        Mapped::Reaction(ReactionRow { id: id.into(), target: "$1".into(), sender: sender.into(), key: "👍".into() })
    }

    fn run(host: &FakeHost, links: &Links, history: bool, events: Vec<Mapped>) -> usize {
        let mut batch = Batch::new(host, links, "a", "!r", ME);
        events.into_iter().for_each(|event| batch.apply(event, None, true));
        batch.finish(history)
    }

    fn stored(host: &FakeHost, id: &str) -> Message {
        host.get_message("a", "!r", id).expect("message is stored")
    }

    #[test]
    fn notifies_new_incoming_messages_once() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let events = || {
            vec![
                message("$1", "@ana:x", 1, text("hi")),
                message("$2", ME, 2, text("own")),
                message("$3", "@ana:x", 3, Content::Notice { body: "joined".into() }),
            ]
        };
        assert_eq!(run(&host, &links, false, events()), 3);
        assert_eq!(run(&host, &links, false, events()), 0);
        assert_eq!(*host.notified.lock().unwrap(), vec!["$1".to_string()]);
    }

    #[test]
    fn edits_apply_in_any_order() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        // The newest edit is found first when reading history backwards.
        run(&host, &links, true, vec![edit(30, "third")]);
        run(&host, &links, true, vec![message("$1", "@ana:x", 1, text("first")), edit(20, "second")]);
        assert_eq!(stored(&host, "$1").content, text("third"));
        assert!(stored(&host, "$1").edited);
        run(&host, &links, false, vec![edit(40, "fourth")]);
        assert_eq!(stored(&host, "$1").content, text("fourth"));
        assert!(host.notified.lock().unwrap().is_empty());
    }

    #[test]
    fn reactions_and_their_removal() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, true, vec![reaction("$r1", "@bob:x")]);
        run(&host, &links, true, vec![message("$1", "@ana:x", 1, text("hi")), reaction("$r2", ME)]);
        let expect = |count, mine| Reaction { emoji: "👍".into(), count, mine, ..Default::default() };
        assert_eq!(stored(&host, "$1").reactions, vec![expect(2, true)]);
        run(&host, &links, false, vec![Mapped::Redaction { target: "$r2".into() }]);
        assert_eq!(stored(&host, "$1").reactions, vec![expect(1, false)]);
    }

    #[test]
    fn deleted_messages_stay_deleted() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let events = vec![message("$1", "@ana:x", 1, text("hi")), Mapped::Redaction { target: "$1".into() }];
        run(&host, &links, false, events);
        assert_eq!(stored(&host, "$1").content, Content::Deleted);
        assert!(host.notified.lock().unwrap().is_empty());
        run(&host, &links, false, vec![edit(9, "back"), message("$1", "@ana:x", 1, text("hi"))]);
        assert_eq!(stored(&host, "$1").content, Content::Deleted);
    }

    #[test]
    fn late_keys_replace_the_placeholder() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let placeholder = || message("$1", "@ana:x", 1, Content::Unsupported { description: "encrypted".into() });
        let mut batch = Batch::new(&host, &links, "a", "!r", ME);
        batch.apply(placeholder(), Some("session"), true);
        batch.finish(false);
        assert!(host.notified.lock().unwrap().is_empty());
        assert_eq!(links.undecrypted_sessions(9), vec![("!r".to_string(), "session".to_string())]);

        run(&host, &links, false, vec![message("$1", "@ana:x", 1, text("hi"))]);
        assert_eq!(stored(&host, "$1").content, text("hi"));
        assert_eq!(*host.notified.lock().unwrap(), vec!["$1".to_string()]);
        assert!(links.undecrypted_sessions(9).is_empty());

        // A stale copy without its key does not hide the text again.
        let mut batch = Batch::new(&host, &links, "a", "!r", ME);
        batch.apply(placeholder(), Some("session"), false);
        batch.finish(true);
        assert_eq!(stored(&host, "$1").content, text("hi"));
    }

    #[test]
    fn receipts_update_own_messages() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, true, vec![message("$1", ME, 10, text("a")), message("$2", ME, 20, text("b"))]);
        apply_marks(&host, &links, "a", "!r", Marks { delivered: 20, read: 10 });
        assert_eq!(stored(&host, "$1").status, Delivery::Read);
        assert_eq!(stored(&host, "$2").status, Delivery::Delivered);
        // Seen again, and older history loaded after the receipt.
        run(&host, &links, true, vec![message("$2", ME, 20, text("b")), message("$0", ME, 5, text("z"))]);
        assert_eq!(stored(&host, "$2").status, Delivery::Delivered);
        assert_eq!(stored(&host, "$0").status, Delivery::Read);
    }

    #[test]
    fn a_mention_stays_until_the_message_is_deleted() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let mentioning = |mention| {
            let Mapped::Message { mut message, edit } = message("$1", "@ana:x", 1, text("hi")) else { panic!() };
            message.mention = mention;
            vec![Mapped::Message { message, edit }]
        };
        run(&host, &links, false, mentioning(true));
        run(&host, &links, true, mentioning(false));
        assert!(stored(&host, "$1").mention);
        run(&host, &links, false, vec![Mapped::Redaction { target: "$1".into() }]);
        assert!(!stored(&host, "$1").mention);
    }

    fn sound(kind: MediaKind) -> Content {
        Content::Media(Media { kind, mime: "audio/ogg".into(), ..Default::default() })
    }

    #[test]
    fn old_history_voice_notes_are_stored_as_played() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        const HOUR: Timestamp = 60 * 60 * 1000;
        let (old, recent) = (now() - 25 * HOUR, now() - HOUR);
        let history = vec![
            message("$old", "@ana:x", old, sound(MediaKind::Voice)),
            message("$song", "@ana:x", old, sound(MediaKind::Audio)),
            message("$own", ME, old, sound(MediaKind::Voice)),
            message("$picture", "@ana:x", old, sound(MediaKind::Image)),
            message("$recent", "@ana:x", recent, sound(MediaKind::Voice)),
        ];
        run(&host, &links, true, history);
        let played = |id: &str| stored(&host, id).played;
        assert_eq!(["$old", "$song"].map(played), [true, true]);
        assert_eq!(["$own", "$picture", "$recent"].map(played), [false, false, false]);

        // What arrived, even late, is new. It stays so when it is read again
        // as history, and what was listened to does not become new.
        run(&host, &links, false, vec![message("$late", "@ana:x", old, sound(MediaKind::Voice))]);
        let again = || ["$late", "$old"].map(|id| message(id, "@ana:x", old, sound(MediaKind::Voice)));
        run(&host, &links, true, again().into());
        assert_eq!(["$late", "$old"].map(played), [false, true]);
        run(&host, &links, false, again().into());
        assert_eq!(["$late", "$old"].map(played), [false, true]);
    }

    #[test]
    fn a_key_for_old_history_brings_no_new_voice_notes() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        for (id, ts) in [("$old", 1), ("$recent", now())] {
            let mut batch = Batch::new(&host, &links, "a", "!r", ME);
            let waiting = Content::Unsupported { description: "encrypted".into() };
            batch.apply(message(id, "@ana:x", ts, waiting), Some("session"), false);
            batch.finish(true);
            run(&host, &links, false, vec![message(id, "@ana:x", ts, sound(MediaKind::Voice))]);
        }
        assert_eq!(["$old", "$recent"].map(|id| stored(&host, id).played), [true, false]);
    }

    /// Bridges give messages times of whole seconds, and a page of history can
    /// end among the ones of the same second.
    #[test]
    fn pages_of_history_keep_the_order_within_a_time() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let page = |ids: &[&str]| ids.iter().map(|id| message(id, "@ana:x", 5000, text(id))).collect::<Vec<_>>();
        run(&host, &links, false, page(&["$6"]));
        run(&host, &links, true, page(&["$4", "$5"]));
        // A page may reach messages that are stored already.
        run(&host, &links, true, page(&["$2", "$3", "$4"]));
        run(&host, &links, true, page(&["$1"]));
        run(&host, &links, false, page(&["$3"]));
        let mut order: Vec<(i64, String)> =
            host.messages.lock().unwrap().values().map(|message| (message.order, message.id.clone())).collect();
        order.sort();
        assert_eq!(order.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(), ["$1", "$2", "$3", "$4", "$5", "$6"]);
        assert_eq!(stored(&host, "$6").order, 0);
    }

    /// What fills a hole, or what the service missed at the end of a chat, is
    /// newer than the stored messages of the same time.
    #[test]
    fn history_after_stored_messages_stays_after_them() {
        let page = |ids: &[&str]| ids.iter().map(|id| message(id, "@ana:x", 5000, text(id))).collect::<Vec<_>>();
        let shown = |host: &FakeHost| {
            let messages = host.messages.lock().unwrap();
            let mut shown: Vec<_> = messages.values().map(|message| (message.order, message.id.clone())).collect();
            // Those stored live have the same place; their names tell them apart.
            shown.sort();
            shown.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        };
        let gap = Gap { chat: "!r".into(), since: 5000, head: "$9".into(), opened: 1 };

        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, page(&["$3", "$4"]));
        links.open_gap(&gap);
        // The newest page of the hole first, with a reaction to a message from
        // before it. The last page also has what came before the stored ones.
        let mut newest = page(&["$7", "$8"]);
        let row = ReactionRow { id: "$r".into(), target: "$3".into(), sender: ME.into(), key: "👍".into() };
        newest.insert(1, Mapped::Reaction(row));
        run(&host, &links, true, newest);
        run(&host, &links, true, page(&["$2", "$3", "$4", "$5", "$6"]));
        assert_eq!(shown(&host), ["$2", "$3", "$4", "$5", "$6", "$7", "$8"]);
        links.close_gap(&gap);
        run(&host, &links, true, page(&["$0", "$1"]));
        assert_eq!(shown(&host), ["$0", "$1", "$2", "$3", "$4", "$5", "$6", "$7", "$8"]);

        // Without a hole, only the batch itself tells.
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, page(&["$2", "$3"]));
        run(&host, &links, true, page(&["$1", "$2", "$3", "$4", "$5"]));
        assert_eq!(shown(&host), ["$1", "$2", "$3", "$4", "$5"]);
    }

    #[test]
    fn downloaded_files_survive_updates() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let file = |path: Option<&str>| {
            Content::Media(Media {
                kind: MediaKind::Image,
                mime: "image/png".into(),
                file_name: None,
                size: Some(1),
                caption: None,
                duration_ms: None,
                width: None,
                height: None,
                waveform: Vec::new(),
                path: path.map(str::to_string),
                thumbnail: None,
                ..Default::default()
            })
        };
        run(&host, &links, true, vec![message("$1", "@ana:x", 1, file(Some("/tmp/a.png")))]);
        run(&host, &links, true, vec![message("$1", "@ana:x", 1, file(None))]);
        assert_eq!(stored(&host, "$1").content, file(Some("/tmp/a.png")));
    }
}
