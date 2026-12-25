//! Applies converted events to the stored messages.
//!
//! A [`Batch`] collects the changes of one room update, so that an edit or a
//! reaction in the same update as its message reaches the daemon as one record.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use confluence_core::backend::{Host, SendFailed};
use confluence_core::model::{
    Content, Delivery, Media, MediaKind, Message, Reaction, ReplyPreview, TextEntity, Timestamp, fail,
};

use crate::links::{Call, Edit, Links, Marks, Sent};
use crate::mapping::{Mapped, Outcome, Report, author, short};
use crate::sync::now;
use crate::{calls, format, media, say};

/// Voice notes of the history older than this count as listened to. What came
/// during a shorter absence is read as history too.
const LISTENED_AFTER: Timestamp = 24 * 60 * 60 * 1000;
/// Added to the place of a message of the history that is newer than stored
/// ones of the same time. Those have a place of 0 or less.
const AFTER_STORED: i64 = 1 << 40;
/// What stands before the name of an emoji that is a picture. For Matrix the
/// name is the address of the picture.
pub const CUSTOM: &str = "emoji:";
/// What the address of a file starts with.
pub const ADDRESS: &str = "mxc://";
/// A message taken back this long before it would disappear is taken for one
/// that has: the clock of the bridge is another one.
const CLOSE: Timestamp = 60_000;

/// What the changes of a batch lack and the server has.
#[derive(Debug, Default, PartialEq)]
pub struct Wanted {
    /// Messages whose last edit was taken back, so that they read again as
    /// they were sent.
    pub originals: Vec<String>,
    /// Addresses of the pictures of reactions.
    pub pictures: Vec<String>,
    /// The same for the emoji in texts.
    pub emoji: Vec<String>,
    /// Calls that can be declined, and until when.
    pub rings: Vec<(String, Timestamp)>,
    /// Answers, each with the message it answers, of which nothing is known.
    pub quotes: Vec<(String, String)>,
}

pub struct Batch<'a> {
    host: &'a dyn Host,
    links: &'a Links,
    account: &'a str,
    chat: &'a str,
    /// The room of the events, which for older ones may be one that the room
    /// of the chat took the place of.
    room: &'a str,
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
    /// The network of the chat is known not to be connected.
    down: bool,
    /// The pinned messages of the chat.
    pinned: HashSet<String>,
    /// Messages that gave way to another try or are to leave nothing, so what
    /// was changed in them here is not to be stored.
    gone: HashSet<String>,
    /// What became of the messages sent from here: the id each had before, the
    /// one the server gave it, and why it failed if it did.
    outcomes: Vec<(String, String, Option<SendFailed>)>,
    /// Reactions of the account that did not reach the other network, whose
    /// copies are to be taken off the server.
    unwanted: Vec<String>,
    wanted: Wanted,
}

impl<'a> Batch<'a> {
    pub fn new(host: &'a dyn Host, links: &'a Links, account: &'a str, chat: &'a str, me: &'a str) -> Self {
        Self {
            host,
            links,
            account,
            chat,
            room: chat,
            me,
            marks: links.marks(chat),
            changed: Vec::new(),
            index: HashMap::new(),
            notify: HashSet::new(),
            added: HashSet::new(),
            hole: links.gap_start(chat),
            before_hole: 0,
            down: false,
            pinned: HashSet::new(),
            gone: HashSet::new(),
            outcomes: Vec::new(),
            unwanted: Vec::new(),
            wanted: Wanted::default(),
        }
    }

    /// Tells the room of the events, when it may be an older one of the chat.
    pub fn in_room(mut self, room: &'a str) -> Self {
        self.room = room;
        self
    }

    /// Tells whether the network of the chat is known not to be connected.
    pub fn network_down(mut self, down: bool) -> Self {
        self.down = down;
        self
    }

    /// Tells which messages of the chat are pinned.
    pub fn pinned(mut self, pinned: HashSet<String>) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn take_unwanted(&mut self) -> Vec<String> {
        std::mem::take(&mut self.unwanted)
    }

    pub fn take_wanted(&mut self) -> Wanted {
        std::mem::take(&mut self.wanted)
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
            Mapped::Message { mut message, edit, again, fallback, timer, ring } => {
                if let Some(target) = &message.reply_to {
                    let quoted = self.quoted(target, message.reply.take(), fallback);
                    message.reply = Some(quoted);
                }
                self.message(*message, edit, again, timer, ring, session, notify);
            }
            Mapped::Several(several) => several.into_iter().for_each(|one| self.apply(one, session, notify)),
            Mapped::Call(step) => {
                let mut call = self.links.call(self.chat, &step.call);
                call.take(&step);
                self.links.save_call(self.chat, &step.call, &call);
                self.show_call(&call);
            }
            Mapped::Viewed(target) => {
                if let Some(mut message) = self.get(&target)
                    && let Content::Media(media) = &mut message.content
                    && media.view_once
                    && (media.path.is_some() || media.thumbnail.is_some())
                {
                    // First the files: the daemon keeps a path for as long as
                    // there is something in it.
                    for path in [media.path.take(), media.thumbnail.take()].into_iter().flatten() {
                        self.delete_fetched(Path::new(&path));
                    }
                    self.put(message);
                }
            }
            Mapped::Edit(edit) => {
                if self.links.superseded(&edit.target).is_some() || !self.links.save_edit(self.chat, &edit) {
                    return;
                }
                if let Some(mut message) = self.get(&edit.target)
                    && message.content != Content::Deleted
                    && let Some(edit) = self.links.edit(self.chat, &message.id, author(&message.sender))
                {
                    set_edited(&mut message, edit);
                    self.emoji(&mut message);
                    self.put(message);
                }
            }
            Mapped::Reaction(mut row) => {
                row.target = self.links.latest(&row.target);
                self.links.add_reaction(self.chat, &row);
                self.refresh_reactions(&row.target);
                self.early(&row.id);
            }
            Mapped::Redaction { target, own, hidden } => {
                // What is taken back is the copy that failed, not the message.
                if self.links.superseded(&target).is_some() {
                    return;
                }
                self.redact(&target, hidden);
                if let Some(id) = own {
                    self.links.save_redaction(self.chat, &id, &target, now());
                    self.early(&id);
                }
            }
            Mapped::Status(report) => {
                // Kept first: a send may be storing its event at this moment,
                // and looks for what was said of it after that.
                self.links.keep_report(report.clone());
                if self.known(&report.target) || self.sent(&report).is_some() {
                    self.early(&report.target);
                }
            }
            Mapped::Ignored => {}
        }
    }

    /// Deletes a file that was downloaded for a message. What the user sent is
    /// in another folder, and theirs.
    fn delete_fetched(&self, path: &Path) {
        if path.parent() != Some(self.host.media_dir(self.account).as_path()) {
            return;
        }
        if let Err(e) = std::fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("[matrix] a file that could be opened once is still there: {e}");
        }
    }

    /// The message sent from here that a report speaks of.
    fn sent(&self, report: &Report) -> Option<Sent> {
        let named = || self.links.sent(report.token.as_deref()?).filter(|sent| !sent.failed);
        self.links.sent_by_event(&report.target).or_else(named).filter(|sent| sent.chat == self.chat)
    }

    /// Whether an event has come from the server, or what it did is stored.
    fn known(&self, id: &str) -> bool {
        self.get(id).is_some()
            || self.links.superseded(id).is_some()
            || self.links.reaction(id).is_some()
            || self.links.redacted_by(id).is_some()
    }

    /// Applies what a bridge had already said of an event. A message sent from
    /// here may be known by its id alone: the rest of it comes later, and has
    /// to be told too.
    pub fn early(&mut self, id: &str) {
        if let Some(report) = self.links.report(id, self.known(id)) {
            self.status(report);
        }
    }

    fn status(&mut self, report: Report) {
        let target = &report.target;
        if self.links.superseded(target).is_some() {
            return;
        }
        if !report.reached.is_empty() && (self.get(target).is_some() || self.sent(&report).is_some()) {
            self.links.save_reached(self.chat, target, &report.reached, now());
        }
        let failed = match &report.outcome {
            Some(Outcome::Failed { code, detail }) => Some((*code, detail)),
            // While the network is not connected nothing can have gone out.
            // While it is, another try might be a second message there.
            Some(Outcome::Unnamed { detail }) if self.down => Some((fail::BRIDGE_DOWN, detail)),
            Some(Outcome::Unnamed { detail }) => Some((fail::BRIDGE_REFUSED, detail)),
            _ => None,
        };
        let failed = failed.map(|(code, detail)| SendFailed { code, detail: detail.clone(), retry_at: None });
        if failed.is_some() {
            if let Some(row) = self.links.reaction(target) {
                if row.sender == self.me {
                    self.links.remove_reaction(target);
                    self.refresh_reactions(&row.target);
                    self.unwanted.push(row.id);
                }
                return;
            }
            // What was deleted is gone from the server, whatever the network
            // behind the bridge says.
            if let Some(deleted) = self.links.redacted_by(target) {
                if let Some(mut message) = self.get(&deleted) {
                    message.error = Some(say::DELETED_HERE.into());
                    self.put(message);
                }
                return;
            }
        }

        if let Some(mut message) = self.get(target).filter(|message| message.outgoing) {
            let before = message.clone();
            let raised = report.status.is_some_and(|status| raise(&mut message.status, status));
            let unexplained = failed.is_some() && message.status == Delivery::Failed && message.error.is_none();
            if raised || unexplained {
                message.error = failed.as_ref().and_then(|failed| failed.detail.clone());
            } else if report.outcome == Some(Outcome::Accepted) && message.status == Delivery::Failed {
                // The bridge tried again by itself.
                (message.status, message.error) = (Delivery::Sent, None);
            }
            message.expires = message.expires.or(report.expires);
            if let Some(length) = report.timer {
                self.time(&mut message, length);
            }
            // What reached somebody did not fail, whatever is said late.
            if failed.is_some() && message.status != Delivery::Failed {
                return;
            }
            if message != before {
                self.put(message);
            }
        }
        let Some(sent) = self.sent(&report) else { return };
        // Told already, and read again.
        if failed.is_some() && sent.failed || failed.is_none() && report.outcome != Some(Outcome::Accepted) {
            return;
        }
        self.links.mark_sent_failed(&sent.event_id, failed.is_some());
        if !self.links.answer_send(&sent.local_id, failed.as_ref()) {
            self.outcomes.push((sent.local_id, report.target, failed));
        }
    }

    /// Lets a message of the account take the place of the one that failed at
    /// its bridge. False when a later try has taken it already.
    pub fn supersede(&mut self, old: &str, new: &str, ts: Timestamp) -> bool {
        let last = self.links.latest(old);
        let later = last != new && self.get(&last).is_some_and(|message| last != old && message.ts > ts);
        let (gone, stays) = if later { (new, last.as_str()) } else { (old, new) };
        if let Some(gone) = self.links.save_superseded(self.chat, gone, stays) {
            for id in HashSet::from([gone.as_str(), old]) {
                self.host.alias_message(self.account, self.chat, id, stays);
                self.gone.insert(id.to_string());
            }
            // The other try has not failed, or not yet.
            if !later
                && let Some(mut message) = self.get(stays).filter(|message| message.status == Delivery::Failed)
            {
                (message.status, message.error) = (Delivery::Sent, None);
                self.put(message);
            }
        }
        !later
    }

    /// Has a message disappear some time after it is read, which it may be.
    fn time(&self, message: &mut Message, length: i64) {
        if message.expires.is_some() {
            return;
        }
        if message.outgoing && message.status == Delivery::Read {
            message.expires = now().checked_add(length);
        } else {
            self.links.save_timer(self.chat, &message.id, message.ts, length, message.outgoing);
        }
    }

    /// Brings the entry of a call up to what is known of it.
    fn show_call(&mut self, call: &Call) {
        if let Some(mut message) = call.entry.as_deref().and_then(|entry| self.get(entry))
            && matches!(message.content, Content::Call { .. })
        {
            call.show(&mut message);
            self.put(message);
        }
    }

    /// Notes that a call cannot be declined any more.
    pub fn ring_over(&mut self, id: &str) {
        let mut call = self.links.call(self.chat, id);
        call.until = 0;
        self.links.save_call(self.chat, id, &call);
        self.show_call(&call);
    }

    /// Puts the pictures into the emoji of a text, as far as they are here.
    fn emoji(&mut self, message: &mut Message) {
        for entity in message.entities.iter_mut().filter(|entity| entity.kind == "emoji") {
            let address = entity.emoji.as_deref().and_then(|emoji| emoji.strip_prefix(CUSTOM));
            let Some(address) = address.filter(|address| address.starts_with(ADDRESS)) else { continue };
            let path = reaction_picture(self.host, self.account, address);
            if path.exists() {
                entity.value = path.to_str().map(str::to_string);
            } else {
                self.links.add_emoji_use(self.chat, &message.id, address);
                self.wanted.emoji.push(address.to_string());
            }
        }
    }

    /// The same for a stored message, after some of them came.
    pub fn refresh_emoji(&mut self, target: &str) {
        if let Some(mut message) = self.get(target) {
            self.emoji(&mut message);
            self.put(message);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn message(
        &mut self,
        mut message: Message,
        edit: Option<Edit>,
        again: Option<String>,
        timer: Option<i64>,
        ring: Option<Box<calls::Ring>>,
        session: Option<&str>,
        notify: bool,
    ) {
        // A copy that failed and was sent again. Read again, it would come back.
        if self.links.superseded(&message.id).is_some() {
            return;
        }
        // What is left of an edit that was taken back.
        if message.content == Content::Deleted && self.links.edit_target(self.chat, &message.id).is_some() {
            return;
        }
        message.frozen = self.room != self.chat;
        message.pinned = self.pinned.contains(&message.id);
        if let Some(failed) = again.filter(|failed| self.get(failed).is_none_or(|failed| failed.outgoing))
            && !self.supersede(&failed, &message.id, message.ts)
        {
            return;
        }
        // The answer to the send may have been lost, or not have come yet.
        if let Some(local) = &message.replaces {
            let sent = self.links.sent(local);
            if sent.as_ref().is_none_or(|sent| sent.failed && sent.event_id != message.id) {
                let tries = sent.map_or(0, |sent| sent.tries + 1);
                self.links.save_sent(local, self.chat, &message.id, message.ts, tries);
            }
        }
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
            Some(session) => self.links.add_undecrypted(self.room, &message.id, session),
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
            if let Some(edit) = self.links.edit(self.chat, &message.id, author(&message.sender)) {
                set_edited(&mut message, edit);
            }
            message.reactions = self.reactions(&message.id);
        }

        if let Some(old) = &old {
            if old.content == Content::Deleted {
                return;
            }
            keep_local_files(&mut message.content, &old.content);
            if let (Some(new), Some(old)) = (&mut message.preview, &old.preview)
                && new.url == old.url
            {
                new.image = old.image.clone();
            }
            if message.reply == Some(ReplyPreview::default()) {
                message.reply = old.reply.clone().or(message.reply);
            }
            message.played = old.played;
            // The place the server gives it, else the one it has here.
            if message.order == 0 {
                message.order = old.order;
            }
            message.expires = message.expires.or(old.expires);
            // Read again, an event may come without what the push rules say.
            message.mention |= old.mention && message.content != Content::Deleted;
            if message.outgoing && raise(&mut message.status, old.status) {
                message.error = old.error.clone();
            }
        }
        if message.outgoing {
            // Its bridge had failed with it before it came.
            if old.is_none() && self.links.sent_by_event(&message.id).is_some_and(|sent| sent.failed) {
                raise(&mut message.status, Delivery::Failed);
            }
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

        if message.content != Content::Deleted {
            if let Some(length) = timer {
                self.time(&mut message, length);
            }
            self.emoji(&mut message);
        }
        if let Some(ring) = ring.filter(|_| matches!(message.content, Content::Call { .. })) {
            let mut call = self.links.call(self.chat, &ring.call);
            let rings = call.result.is_none() && ring.until > now();
            (call.entry, call.until) = (Some(message.id.clone()), if rings { ring.until } else { 0 });
            self.links.save_call(self.chat, &ring.call, &call);
            call.show(&mut message);
            if rings {
                self.wanted.rings.push((ring.call, ring.until));
            }
        }

        if old.is_none() {
            self.added.insert(message.id.clone());
        }
        let announced = match &message.content {
            Content::Text { .. } | Content::Media(_) => true,
            // Nobody can take it here, so it is news only while it may ring.
            Content::Call { result, .. } => result.is_none() && now() - message.ts < calls::NEWS,
            Content::Unsupported { .. } => session.is_none(),
            _ => false,
        };
        if notify && announced && !message.outgoing && (old.is_none() || was_undecrypted) {
            self.notify.insert(message.id.clone());
        }
        let id = message.id.clone();
        if let Some(target) = message.reply_to.as_ref().filter(|_| message.reply == Some(ReplyPreview::default())) {
            self.wanted.quotes.push((id.clone(), target.clone()));
        }
        self.put(message);
        self.early(&id);
    }

    /// What is shown of the message that another one answers: what the answer
    /// says of it, else what is stored, else what an older client says.
    fn quoted(&self, target: &str, said: Option<ReplyPreview>, fallback: Option<ReplyPreview>) -> ReplyPreview {
        let stored = self.get(target).map(|message| preview(&message));
        match (said, stored) {
            (Some(said), Some(stored)) if !stored.gone => ReplyPreview {
                sender_name: Some(said.sender_name).filter(|name| !name.is_empty()).unwrap_or(stored.sender_name),
                thumbnail: stored.thumbnail,
                ..said
            },
            (_, Some(stored)) => stored,
            (Some(said), None) => said,
            (None, None) => fallback.unwrap_or_default(),
        }
    }

    /// Shows an edit the account made here. It is recorded when the server
    /// sends it back, with the time the server gave it.
    pub fn show_edit(&mut self, target: &str, content: Content, entities: Vec<TextEntity>) {
        if let Some(mut message) = self.get(target)
            && message.content != Content::Deleted
        {
            rewrite(&mut message, content, Some(entities));
            message.edited = true;
            self.put(message);
        }
    }

    /// The reactions to a message as they are shown: one that is a picture has
    /// no character, and its address is nothing to read.
    fn reactions(&mut self, target: &str) -> Vec<Reaction> {
        let mut reactions = self.links.reactions(self.chat, target, self.me);
        for reaction in reactions.iter_mut().filter(|reaction| reaction.emoji.starts_with(ADDRESS)) {
            let path = reaction_picture(self.host, self.account, &reaction.emoji);
            if path.exists() {
                reaction.picture = path.to_str().map(str::to_string);
            } else {
                self.wanted.pictures.push(reaction.emoji.clone());
            }
            reaction.emoji.insert_str(0, CUSTOM);
        }
        reactions
    }

    pub fn refresh_reactions(&mut self, target: &str) {
        if let Some(mut message) = self.get(target)
            && message.content != Content::Deleted
        {
            message.reactions = self.reactions(target);
            self.put(message);
        }
    }

    /// `hidden`: nothing is to be left where the message was.
    fn redact(&mut self, target: &str, hidden: bool) {
        // Each line of an event with several is a message.
        for place in 1.. {
            let line = format!("{target}#{place}");
            if self.get(&line).is_none() {
                break;
            }
            self.redact(&line, hidden);
        }
        if let Some(mut message) = self.get(target) {
            // One whose time has come is gone there too, and not deleted.
            if hidden || message.expires.is_some_and(|at| at <= now() + CLOSE) {
                self.host.remove_message(self.account, self.chat, &message.id);
                self.gone.insert(message.id.clone());
            }
            message.content = Content::Deleted;
            message.reactions.clear();
            message.entities.clear();
            message.buttons.clear();
            message.preview = None;
            message.reply = None;
            message.edited = false;
            message.mention = false;
            self.links.clear_reactions(self.chat, target);
            self.links.clear_edits(self.chat, target);
            self.links.remove_undecrypted(target);
            self.links.forget_timer(target);
            self.notify.remove(target);
            self.put(message);
        } else if let Some(message) = self.links.remove_reaction(target) {
            self.refresh_reactions(&message);
        } else if let Some((message, sender)) = self.links.edit_target(self.chat, target) {
            self.unedit(&message, &sender, target);
        }
    }

    /// Takes an edit back: the message reads as the one before left it.
    fn unedit(&mut self, target: &str, sender: &str, edit: &str) {
        if !self.links.remove_edit(self.chat, edit) {
            return;
        }
        let message = self.get(target).filter(|message| author(&message.sender) == sender);
        let Some(mut message) = message.filter(|message| message.content != Content::Deleted) else { return };
        match self.links.edit(self.chat, target, sender) {
            Some(edit) => {
                set_edited(&mut message, edit);
                self.emoji(&mut message);
                self.put(message);
            }
            // What it said before any edit is only on the server.
            None => self.wanted.originals.push(target.to_string()),
        }
    }

    /// Hands the changes to the daemon and returns how many messages are new.
    pub fn finish(mut self, history: bool) -> usize {
        if history {
            self.place_history();
        }
        self.changed.retain(|message| !self.gone.contains(&message.id));
        self.added.retain(|id| !self.gone.contains(id));
        let added = self.added.len();
        if history {
            if !self.changed.is_empty() {
                self.host.upsert_messages(self.changed);
            }
        } else {
            for message in self.changed {
                let notify = self.notify.contains(&message.id);
                self.host.upsert_message(message, notify);
            }
        }
        for (local, id, failed) in self.outcomes {
            self.host.send_outcome(self.account, self.chat, &local, Some(&id), failed);
        }
        added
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
            // Beeper's server gives each message a place of its own.
            if message.order == 0 {
                message.order = if in_hole || ts == passed { place + AFTER_STORED } else { place };
            }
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
            start_timers(host, links, account, chat, ts, true);
        }
    }
}

/// Has the messages up to a time that disappear once they are read do so from
/// now on: those of others when the account reads them, and its `own` ones when
/// somebody else does.
pub fn start_timers(host: &dyn Host, links: &Links, account: &str, chat: &str, until: Timestamp, own: bool) {
    for (id, length) in links.take_timers(chat, until, own) {
        if let Some(mut message) = host.get_message(account, chat, &id)
            && message.content != Content::Deleted
            && message.expires.is_none()
        {
            message.expires = now().checked_add(length);
            host.upsert_message(message, false);
        }
    }
}

fn set_edited(message: &mut Message, edit: Edit) {
    rewrite(message, edit.content, edit.entities);
    message.edited = !edit.quiet;
}

/// Gives a message a new text. Without its formatting, as an earlier version
/// kept it, the old one stays on the words that do.
fn rewrite(message: &mut Message, mut content: Content, entities: Option<Vec<TextEntity>>) {
    keep_local_files(&mut content, &message.content);
    let carried = || format::carried(words(&message.content), &message.entities, words(&content));
    message.entities = entities.unwrap_or_else(carried);
    message.content = content;
    // What was known of an address goes with the address.
    message.preview.take_if(|preview| !words(&message.content).contains(&preview.url));
}

/// The text of a message that its formatting is about.
pub fn words(content: &Content) -> &str {
    match content {
        Content::Text { body } => body,
        Content::Media(media) => media.caption.as_deref().unwrap_or_default(),
        _ => "",
    }
}

/// A message as an answer to it shows it.
pub fn preview(message: &Message) -> ReplyPreview {
    let mut preview = ReplyPreview { sender_name: message.sender_name.clone(), ..Default::default() };
    match &message.content {
        Content::Deleted => preview.gone = true,
        Content::Media(media) => {
            preview.kind = Some(media.kind);
            preview.thumbnail = media.thumbnail.clone();
            preview.text = short(words(&message.content));
        }
        Content::Text { body } => preview.text = short(body),
        other => preview.text = other.preview(),
    }
    preview
}

/// Where the picture of a reaction is kept. The start of its name tells the
/// daemon that it is not a file of a message, which can be fetched again.
pub fn reaction_picture(host: &dyn Host, account: &str, address: &str) -> PathBuf {
    host.media_dir(account).join(format!("thumb-reaction-{}", media::file_stem(address.trim_start_matches(ADDRESS))))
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
    use std::sync::atomic::{AtomicBool, Ordering};

    use confluence_core::model::*;

    use super::*;
    use crate::links::{Gap, ReactionRow};
    use crate::mapping::Report;

    /// The local id of a message sent from here, the one of the server, and the
    /// code and the detail of the failure.
    pub type Ended = (String, Option<String>, Option<(&'static str, Option<String>)>);

    /// In-memory stand-in for the daemon.
    #[derive(Default)]
    pub struct FakeHost {
        pub messages: Mutex<HashMap<String, Message>>,
        pub notified: Mutex<Vec<String>>,
        pub secrets: Mutex<HashMap<String, String>>,
        pub chats: Mutex<HashMap<String, Chat>>,
        pub states: Mutex<Vec<AccountState>>,
        pub typists: Mutex<Vec<String>>,
        /// Who was said to be doing something, one list for each time.
        pub activities: Mutex<Vec<Vec<Activity>>>,
        pub headers: Mutex<Vec<Header>>,
        /// The chats whose page was said to have changed.
        pub pages: Mutex<Vec<String>>,
        pub stickers: Mutex<Vec<(Vec<u8>, StickerInfo)>>,
        pub unstarred: Mutex<Vec<String>>,
        /// The packs, as they were last told.
        pub packs: Mutex<HashMap<String, StickerPack>>,
        /// Ids of the packs that were told, of those that were dropped with a
        /// `-` before them and of the packs of the stickers with a `+`.
        pub filed: Mutex<Vec<String>>,
        /// `(message, done, total)` of the transfers.
        pub progress: Mutex<Vec<(String, u64, Option<u64>)>>,
        /// What was reported about the need for the recovery key.
        pub verification: Mutex<Vec<bool>>,
        pub settings: Mutex<Settings>,
        /// What was reported about the bridges of the account.
        pub bridges: Mutex<Vec<Vec<BridgeState>>>,
        /// What became of what was sent from here.
        pub outcomes: Mutex<Vec<Ended>>,
        /// `(alias, id)` of the messages with two ids.
        pub aliases: Mutex<Vec<(String, String)>>,
        /// Ids of the messages that were taken away.
        pub removed: Mutex<Vec<String>>,
        /// `(old, new)` of the chats that became another one.
        pub renames: Mutex<Vec<(String, String)>>,
        /// Whether the two above are kept, as `Host::keeps_identity` tells.
        pub identity: AtomicBool,
        pub dir: PathBuf,
    }

    impl FakeHost {
        fn resolved(&self, id: &str) -> String {
            let aliases = self.aliases.lock().unwrap();
            let mut id = id.to_string();
            while let Some((_, next)) = aliases.iter().rev().find(|(alias, _)| *alias == id) {
                id = next.clone();
            }
            id
        }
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
        fn upsert_message(&self, mut message: Message, notify: bool) {
            message.id = self.resolved(&message.id);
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
            self.messages.lock().unwrap().get(&self.resolved(id)).cloned()
        }
        fn send_outcome(&self, _: &str, _: &str, local: &str, id: Option<&str>, failed: Option<SendFailed>) {
            let failed = failed.map(|failed| (failed.code, failed.detail));
            self.outcomes.lock().unwrap().push((local.into(), id.map(str::to_string), failed));
        }
        fn alias_message(&self, _: &str, _: &str, alias: &str, id: &str) {
            let old = self.messages.lock().unwrap().remove(alias);
            self.aliases.lock().unwrap().push((alias.into(), id.into()));
            let id = self.resolved(id);
            if let Some(old) = old {
                self.messages.lock().unwrap().entry(id.clone()).or_insert(Message { id, ..old });
            }
        }
        fn remove_message(&self, _: &str, _: &str, id: &str) {
            self.messages.lock().unwrap().remove(id);
            self.removed.lock().unwrap().push(id.into());
        }
        fn keeps_identity(&self) -> bool {
            self.identity.load(Ordering::Relaxed)
        }
        fn rename_chat(&self, _: &str, old: &str, new: &str, prefix: Option<&str>) {
            assert!(prefix.is_none() && self.chats.lock().unwrap().contains_key(new));
            self.chats.lock().unwrap().remove(old);
            for message in self.messages.lock().unwrap().values_mut().filter(|message| message.chat == old) {
                message.chat = new.into();
            }
            self.renames.lock().unwrap().push((old.into(), new.into()));
        }
        fn typing(&self, _: &str, _: &str, users: Vec<String>) {
            *self.typists.lock().unwrap() = users;
        }
        fn activity(&self, _: &str, _: &str, users: Vec<Activity>) {
            self.activities.lock().unwrap().push(users);
        }
        fn header(&self, header: Header) {
            self.headers.lock().unwrap().push(header);
        }
        fn chat_info_changed(&self, _: &str, chat: &str) {
            self.pages.lock().unwrap().push(chat.into());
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
            self.filed.lock().unwrap().push(format!("+{}", info.pack_id.clone().unwrap_or_default()));
            self.stickers.lock().unwrap().push((std::fs::read(file).unwrap(), info));
        }
        fn sync_pack(&self, _: &str, pack: StickerPack) {
            self.filed.lock().unwrap().push(pack.id.clone());
            self.packs.lock().unwrap().insert(pack.id.clone(), pack);
        }
        fn drop_pack(&self, _: &str, pack: &str) {
            self.filed.lock().unwrap().push(format!("-{pack}"));
            self.packs.lock().unwrap().remove(pack);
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
            again: None,
            fallback: None,
            timer: None,
            ring: None,
        }
    }

    fn redaction(target: &str) -> Mapped {
        Mapped::Redaction { target: target.into(), own: None, hidden: false }
    }

    fn edit(ts: Timestamp, body: &str) -> Mapped {
        let (id, sender) = (format!("$edit{ts}"), "@ana:x".into());
        Mapped::Edit(Edit { id, target: "$1".into(), sender, ts, content: text(body), entities: None, quiet: false })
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
        run(&host, &links, false, vec![redaction("$r2")]);
        assert_eq!(stored(&host, "$1").reactions, vec![expect(1, false)]);
    }

    #[test]
    fn deleted_messages_stay_deleted() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let events = vec![message("$1", "@ana:x", 1, text("hi")), redaction("$1")];
        run(&host, &links, false, events);
        assert_eq!(stored(&host, "$1").content, Content::Deleted);
        assert!(host.notified.lock().unwrap().is_empty());
        run(&host, &links, false, vec![edit(9, "back"), message("$1", "@ana:x", 1, text("hi"))]);
        assert_eq!(stored(&host, "$1").content, Content::Deleted);
    }

    #[test]
    fn what_was_opened_once_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let (host, links) = (FakeHost { dir: dir.path().into(), ..Default::default() }, Links::in_memory());
        let folder = host.media_dir("a");
        std::fs::create_dir_all(folder.join("outgoing")).unwrap();
        let file = |name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, "x").unwrap();
            path.to_str().map(str::to_string)
        };
        let photo = |id: &str, view_once, path: &Option<String>, thumbnail: &Option<String>| {
            let (path, thumbnail) = (path.clone(), thumbnail.clone());
            let media = Media { kind: MediaKind::Image, view_once, path, thumbnail, ..Default::default() };
            message(id, "@ana:x", 1, Content::Media(media))
        };
        let (once, small) = (file("once.jpg"), file("once-preview"));
        let (own, plain, only) = (file("outgoing/own.jpg"), file("plain.jpg"), file("only-preview"));
        let photos = [
            photo("$once", true, &once, &small),
            photo("$own", true, &own, &None),
            photo("$plain", false, &plain, &None),
            photo("$only", true, &None, &only),
        ];
        run(&host, &links, false, photos.into());
        run(&host, &links, false, ["$once", "$own", "$plain", "$only"].map(|id| Mapped::Viewed(id.into())).into());
        let left = |path: &Option<String>| Path::new(path.as_ref().unwrap()).exists();
        assert!(!left(&once) && !left(&small) && !left(&only));
        // The user's own file is not one that was downloaded.
        assert!(left(&own) && left(&plain));
        let paths = |id: &str| match stored(&host, id).content {
            Content::Media(media) => (media.path, media.thumbnail),
            other => panic!("{other:?}"),
        };
        assert_eq!((paths("$once"), paths("$only")), ((None, None), (None, None)));
        assert_eq!(paths("$plain"), (plain, None));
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
            let Mapped::Message { mut message, edit, again, .. } = message("$1", "@ana:x", 1, text("hi")) else {
                panic!()
            };
            message.mention = mention;
            vec![Mapped::Message { message, edit, again, fallback: None, timer: None, ring: None }]
        };
        run(&host, &links, false, mentioning(true));
        run(&host, &links, true, mentioning(false));
        assert!(stored(&host, "$1").mention);
        run(&host, &links, false, vec![redaction("$1")]);
        assert!(!stored(&host, "$1").mention);
    }

    /// What the bridge says of the message `$1`, or of another event.
    fn says(target: &str, outcome: Outcome) -> Mapped {
        let status = (outcome != Outcome::Accepted).then_some(Delivery::Failed);
        Mapped::Status(Report { target: target.into(), status, outcome: Some(outcome), ..Default::default() })
    }

    fn refused(target: &str) -> Mapped {
        says(target, Outcome::Failed { code: fail::BRIDGE_REFUSED, detail: Some("no such number".into()) })
    }

    /// A message of the account that was sent instead of another.
    fn retry(id: &str, failed: &str, ts: Timestamp) -> Mapped {
        let Mapped::Message { message, edit, .. } = message(id, ME, ts, text("hi")) else { panic!() };
        Mapped::Message { message, edit, again: Some(failed.into()), fallback: None, timer: None, ring: None }
    }

    #[test]
    fn a_failure_of_an_own_send_reaches_the_queue() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        links.save_sent("local-1", "!r", "$1", 1, 0);
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi")), refused("$1")]);
        let detail = || Some("no such number".to_string());
        let ended = || ("local-1".into(), Some("$1".into()), Some((fail::BRIDGE_REFUSED, detail())));
        assert_eq!(*host.outcomes.lock().unwrap(), [ended()]);
        assert_eq!((stored(&host, "$1").status, stored(&host, "$1").error), (Delivery::Failed, detail()));
        assert!(links.sent("local-1").unwrap().failed);
        // Read again it is old news, and seen again the message keeps it.
        run(&host, &links, true, vec![message("$1", ME, 1, text("hi")), refused("$1")]);
        assert_eq!(host.outcomes.lock().unwrap().len(), 1);
        assert_eq!((stored(&host, "$1").status, stored(&host, "$1").error), (Delivery::Failed, detail()));
        // The bridge managed by itself after all.
        run(&host, &links, false, vec![says("$1", Outcome::Accepted)]);
        assert_eq!(host.outcomes.lock().unwrap()[1], ("local-1".into(), Some("$1".into()), None));
        assert_eq!((stored(&host, "$1").status, stored(&host, "$1").error), (Delivery::Sent, None));
        assert!(!links.sent("local-1").unwrap().failed);
    }

    #[test]
    fn a_failure_of_another_clients_send_only_marks_the_message() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi")), refused("$1")]);
        assert!(host.outcomes.lock().unwrap().is_empty());
        assert_eq!(stored(&host, "$1").status, Delivery::Failed);
        assert_eq!(stored(&host, "$1").error.as_deref(), Some("no such number"));
        // Nor is one of somebody else touched, whatever the bridge says.
        run(&host, &links, false, vec![message("$2", "@ana:x", 2, text("hi")), refused("$2")]);
        assert_eq!(stored(&host, "$2").status, Delivery::Sent);
    }

    #[test]
    fn an_unnamed_failure_is_final_while_the_network_is_connected() {
        for (down, code) in [(false, fail::BRIDGE_REFUSED), (true, fail::BRIDGE_DOWN)] {
            let (host, links) = (FakeHost::default(), Links::in_memory());
            links.save_sent("local-1", "!r", "$1", 1, 0);
            let mut batch = Batch::new(&host, &links, "a", "!r", ME).network_down(down);
            batch.apply(message("$1", ME, 1, text("hi")), None, false);
            batch.apply(says("$1", Outcome::Unnamed { detail: None }), None, false);
            batch.finish(false);
            assert_eq!(*host.outcomes.lock().unwrap(), [("local-1".into(), Some("$1".into()), Some((code, None)))]);
        }
    }

    /// The bridge can be faster than the answer of the server to the send.
    #[test]
    fn a_report_waits_for_the_event_it_speaks_of() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, vec![refused("$1")]);
        assert!(host.outcomes.lock().unwrap().is_empty());
        links.save_sent("local-1", "!r", "$1", 1, 0);
        let mut batch = Batch::new(&host, &links, "a", "!r", ME);
        batch.early("$1");
        batch.finish(false);
        assert_eq!(host.outcomes.lock().unwrap().len(), 1);
        // The message itself comes last, and is told what was said of it.
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi"))]);
        assert_eq!(links.sent("local-1").map(|sent| sent.failed), Some(true));
        let shown = stored(&host, "$1");
        assert_eq!((shown.status, shown.error.as_deref()), (Delivery::Failed, Some("no such number")));
        assert_eq!(links.report("$1", false), None);
        assert_eq!(host.outcomes.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_message_that_comes_long_after_its_failure_has_failed() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        links.save_sent("local-1", "!r", "$1", 1, 0);
        links.mark_sent_failed("$1", true);
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi")), message("$2", ME, 2, text("yes"))]);
        assert_eq!(["$1", "$2"].map(|id| stored(&host, id).status), [Delivery::Failed, Delivery::Sent]);
        // The bridge managed by itself after all, and it is read again.
        run(&host, &links, false, vec![says("$1", Outcome::Accepted), message("$1", ME, 1, text("hi"))]);
        assert_eq!(stored(&host, "$1").status, Delivery::Sent);
    }

    #[test]
    fn a_message_that_was_delivered_does_not_fail_later() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        links.save_sent("local-1", "!r", "$1", 1, 0);
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi"))]);
        apply_marks(&host, &links, "a", "!r", Marks { delivered: 1, read: 0 });
        run(&host, &links, false, vec![refused("$1")]);
        assert_eq!((stored(&host, "$1").status, stored(&host, "$1").error), (Delivery::Delivered, None));
        assert!(host.outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn a_timer_of_the_bridge_ends_the_message() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let report = Report { target: "$1".into(), expires: Some(5001), ..Default::default() };
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi")), Mapped::Status(report)]);
        run(&host, &links, true, vec![message("$1", ME, 1, text("hi"))]);
        assert_eq!(stored(&host, "$1").expires, Some(5001));
    }

    #[test]
    fn a_reaction_that_did_not_arrive_is_taken_back() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let events = vec![message("$1", "@ana:x", 1, text("hi")), reaction("$r1", ME), reaction("$r2", "@bob:x")];
        run(&host, &links, false, events);
        let mut batch = Batch::new(&host, &links, "a", "!r", ME);
        batch.apply(refused("$r1"), None, false);
        batch.apply(refused("$r2"), None, false);
        assert_eq!(batch.take_unwanted(), ["$r1"]);
        batch.finish(false);
        let left = Reaction { emoji: "👍".into(), count: 1, mine: false, ..Default::default() };
        assert_eq!(stored(&host, "$1").reactions, [left]);
        assert_eq!(stored(&host, "$1").status, Delivery::Sent);
    }

    #[test]
    fn a_deletion_that_did_not_arrive_is_told() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi"))]);
        let own = Mapped::Redaction { target: "$1".into(), own: Some("$x".into()), hidden: false };
        // Here the bridge was faster again.
        run(&host, &links, false, vec![refused("$x"), own]);
        assert_eq!(stored(&host, "$1").content, Content::Deleted);
        assert_eq!(stored(&host, "$1").error.as_deref(), Some(say::DELETED_HERE));
        assert!(host.outcomes.lock().unwrap().is_empty());
    }

    #[test]
    fn the_redaction_of_the_failed_copy_leaves_the_retried_message() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        run(&host, &links, false, vec![message("$1", ME, 1, text("hi")), refused("$1")]);
        run(&host, &links, false, vec![retry("$2", "$1", 5)]);
        assert_eq!(*host.aliases.lock().unwrap(), [("$1".to_string(), "$2".to_string())]);
        assert_eq!((stored(&host, "$2").content, stored(&host, "$2").status), (text("hi"), Delivery::Sent));
        // What still comes for the first one does not touch the second.
        let (id, target) = ("$e".into(), "$1".into());
        let late = Edit { id, target, sender: ME.into(), ts: 9, content: text("other"), entities: None, quiet: false };
        run(&host, &links, false, vec![redaction("$1"), refused("$1"), Mapped::Edit(late)]);
        let shown = stored(&host, "$2");
        assert_eq!((shown.content, shown.status, shown.error), (text("hi"), Delivery::Sent, None));
        // But a reaction to it is one to the message.
        let to_the_second = ReactionRow {
            id: "$r2".into(),
            target: "$2".into(),
            sender: "@bob:x".into(),
            key: "👍".into(),
        };
        run(&host, &links, false, vec![reaction("$r1", "@ana:x"), Mapped::Reaction(to_the_second)]);
        assert_eq!(stored(&host, "$2").reactions[0].count, 2);
        assert_eq!(host.messages.lock().unwrap().len(), 1);
    }

    #[test]
    fn history_read_again_does_not_bring_the_failed_copy_back() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        // The newest page first, as history is read.
        assert_eq!(run(&host, &links, true, vec![retry("$3", "$1", 9)]), 1);
        assert_eq!(run(&host, &links, true, vec![message("$1", ME, 1, text("hi")), retry("$2", "$1", 5)]), 0);
        assert_eq!(host.messages.lock().unwrap().keys().collect::<Vec<_>>(), ["$3"]);
        assert_eq!((links.latest("$1").as_str(), links.latest("$2").as_str()), ("$3", "$3"));
        // Nor does it write over the one that arrived.
        let old = message("$1", ME, 1, text("as it was"));
        assert_eq!(run(&host, &links, true, vec![old, refused("$1")]), 0);
        let shown = stored(&host, "$3");
        assert_eq!((shown.ts, shown.content, shown.status), (9, text("hi"), Delivery::Sent));
        // In one page as well.
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let page = vec![message("$1", ME, 1, text("hi")), retry("$2", "$1", 5), retry("$3", "$1", 9)];
        assert_eq!(run(&host, &links, true, page), 1);
        assert_eq!(host.messages.lock().unwrap().keys().collect::<Vec<_>>(), ["$3"]);
        assert_eq!(links.latest("$1"), "$3");
    }

    #[test]
    fn a_retry_key_of_somebody_else_is_ignored() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        // The mapping leaves the key out of what others send; one of the
        // account that names a message of somebody else does nothing either.
        run(&host, &links, false, vec![message("$1", "@ana:x", 1, text("hers")), retry("$2", "$1", 5)]);
        assert_eq!((stored(&host, "$1").content, stored(&host, "$2").content), (text("hers"), text("hi")));
        assert!(host.aliases.lock().unwrap().is_empty() && links.superseded("$1").is_none());
    }

    #[test]
    fn an_answer_that_was_lost_is_found_in_the_echo() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let echo = |id: &str, ts| {
            let Mapped::Message { mut message, edit, again, .. } = message(id, ME, ts, text("hi")) else { panic!() };
            message.replaces = Some("local-1".into());
            vec![Mapped::Message { message, edit, again, fallback: None, timer: None, ring: None }]
        };
        run(&host, &links, false, echo("$1", 1));
        assert_eq!(links.sent("local-1").map(|sent| (sent.event_id, sent.tries)), Some(("$1".into(), 0)));
        links.mark_sent_failed("$1", true);
        run(&host, &links, false, echo("$1", 1));
        assert!(links.sent("local-1").unwrap().failed);
        run(&host, &links, false, echo("$2", 5));
        let sent = links.sent("local-1").unwrap();
        assert_eq!((sent.event_id.as_str(), sent.tries, sent.failed), ("$2", 1, false));
    }

    #[test]
    fn messages_of_one_time_stand_as_the_server_has_them() {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        let placed = |id: &str, order| {
            let Mapped::Message { mut message, edit, again, .. } = message(id, "@ana:x", 5000, text(id)) else {
                panic!()
            };
            message.order = order;
            Mapped::Message { message, edit, again, fallback: None, timer: None, ring: None }
        };
        run(&host, &links, false, vec![placed("$3", 30)]);
        run(&host, &links, true, vec![placed("$1", 10), placed("$2", 20), placed("$3", 0)]);
        assert_eq!(["$1", "$2", "$3"].map(|id| stored(&host, id).order), [10, 20, 30]);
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
