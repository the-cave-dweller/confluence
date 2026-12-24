//! One message, one bubble. A phone sends some messages in several pieces: a
//! photo and then its better copy, a photo and its film, the header of an
//! album and its pictures. This files each piece with the message it belongs
//! to and shows that message with all that came of it, whatever came first.

use std::path::Path;
use std::time::Duration;

use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::waproto::codec;

use crate::convert::{self, Action, Body, Link};
use crate::shared::{Shared, check, now_ms};
use crate::store::{ALBUM, Entry, STAND_IN, rank};
use crate::worker::Job;
use crate::{jid, media};

/// How long a better copy waits for the message it belongs to.
const ALONE_AFTER: Duration = Duration::from_secs(60);
/// How long after a picture its better copy comes, when only the marks of the
/// two tell that they are one.
const PAIR_WITHIN: Timestamp = 60_000;
/// Entry of `done`: what older versions stored twice is one message now.
const REPAIRED: &str = "copies folded 2";

/// What became of a message that names another one as its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// It is part of that one.
    Folded,
    /// That one is not here.
    Waits,
    /// It is a message of its own, and shown already.
    Apart,
    /// Somebody else wrote that one, so it cannot be a part of it.
    Strange,
}

impl Shared {
    /// The message this one is a part of, or the album it is in.
    pub fn whole_of(&self, chat: &str, id: &str, message: &wa::Message) -> Option<(String, Link)> {
        let found = convert::association(message)?;
        if found.link == Link::Album {
            return Some((found.parent, found.link));
        }
        // What names a part belongs to the message that part belongs to. One
        // that comes back to itself that way is a message like any other.
        let whole = check("reading a message", self.store.parent_of(chat, &found.parent));
        (!whole.is_empty() && whole != id).then_some((whole, found.link))
    }

    /// Files a part that arrives now.
    pub fn on_part(&self, entry: Entry, thumbnail: Option<Vec<u8>>) {
        self.file_part(&entry, thumbnail);
        match self.settle(&entry) {
            Fit::Strange => self.set_free(&entry.chat, &entry.id, true),
            Fit::Waits if matches!(entry.link, Some(Link::Copy(_))) => {
                let jobs = self.jobs.clone();
                self.runtime.spawn(async move {
                    tokio::time::sleep(ALONE_AFTER).await;
                    let _ = jobs.send(Job::Alone { chat: entry.chat, id: entry.id }).await;
                });
            }
            _ => {}
        }
    }

    /// Records a part under the message it names, without showing anything.
    pub fn file_part(&self, part: &Entry, thumbnail: Option<Vec<u8>>) {
        let Some(parent) = part.part_of() else { return };
        if !check("recording a part", self.store.add(std::slice::from_ref(part))).contains(&true) {
            return;
        }
        self.drop_line(&part.chat, &part.id);
        if self.is_deleted_ahead(part) {
            check("emptying a message", self.store.wipe(&part.chat, &part.id));
            return;
        }
        // The first preview of a picture stays, whichever copy brought it.
        if let Some(jpeg) = thumbnail {
            let path = self.preview_file(&part.chat, parent);
            if !path.exists()
                && let Err(e) = std::fs::write(&path, jpeg)
            {
                log::warn!("[whatsapp] saving a preview: {e}");
            }
        }
    }

    /// Takes away the line that waited for a message to be readable, now that
    /// it is and turns out to be none that is shown.
    fn drop_line(&self, chat: &str, id: &str) {
        check("dropping a line", self.store.drop_line(chat, id));
        if self.host.get_message(&self.account, chat, id).is_some() {
            self.host.remove_message(&self.account, chat, id);
        }
    }

    /// Brings the message a filed part belongs to up to date.
    pub fn settle(&self, part: &Entry) -> Fit {
        let chat = part.chat.as_str();
        let Some(stored) = check("reading a message", self.store.entry(chat, &part.id)) else { return Fit::Folded };
        // One an older version took for a message is shown as such.
        let shown = stored.parent.is_none() && !stored.gone;
        let Some(parent) = stored.part_of().or(part.part_of()).map(str::to_string) else { return Fit::Apart };
        if stored.gone {
            return Fit::Folded;
        }
        let Some(whole) = check("reading a message", self.store.entry(chat, &parent)) else {
            return if shown { Fit::Apart } else { Fit::Waits };
        };
        if !self.one_author(&whole, &stored) {
            return match stored.link {
                _ if shown => Fit::Apart,
                Some(Link::Copy(_)) => Fit::Strange,
                _ => Fit::Folded,
            };
        }
        if whole.gone {
            if !shown {
                check("emptying a message", self.store.wipe(chat, &part.id));
            }
            return Fit::Folded;
        }
        if shown {
            // Only a service that folds rows can take one of the two away and
            // keep what is known of it.
            if !self.host.keeps_identity() {
                return Fit::Apart;
            }
            self.join(&stored, &parent, part.link.unwrap_or(Link::Hidden));
        }
        check("moving what is known of a part", self.store.hand_over(chat, &part.id, &parent));
        self.refresh(chat, &parent);
        Fit::Folded
    }

    /// Makes one message of two that are both shown.
    fn join(&self, twice: &Entry, whole: &str, link: Link) {
        let chat = twice.chat.as_str();
        let file = self.host.get_message(&self.account, chat, &twice.id).and_then(|m| match m.content {
            Content::Media(m) => m.path,
            _ => None,
        });
        check("joining messages", self.store.set_link(chat, &twice.id, Some((whole, link))));
        self.host.alias_message(&self.account, chat, &twice.id, whole);
        if twice.unread {
            self.update_known_chat(chat, |c| c.unread = c.unread.saturating_sub(1));
        }
        self.forget_preview(chat, &twice.id);
        // The better file is here already.
        let better = check("reading a message", self.store.entry(chat, whole))
            .is_some_and(|w| self.chosen(&w).id == twice.id);
        if let Some(file) = file.filter(|_| better) {
            self.set_file(chat, whole, &twice.id, &file);
        }
    }

    /// Whether two stored messages were written by the same person.
    pub fn one_author(&self, a: &Entry, b: &Entry) -> bool {
        let person = |e: &Entry| jid::parse(&e.sender).map_or_else(|| e.sender.clone(), |j| self.canonical(&j));
        a.from_me == b.from_me && (a.from_me || person(a) == person(b))
    }

    /// The parts of a message that its author sent.
    fn parts_of(&self, whole: &Entry) -> Vec<Entry> {
        let mut parts = check("reading the parts of a message", self.store.parts(&whole.chat, &whole.id));
        parts.retain(|p| self.one_author(whole, p));
        parts
    }

    /// Which of the copies of a file is the one to show and to fetch: the HD
    /// one, then the original, then the message's own.
    pub fn chosen(&self, whole: &Entry) -> Entry {
        let parts = self.parts_of(whole);
        let copy = |q: MediaQuality| {
            parts.iter().find(|p| p.link == Some(Link::Copy(q)) && p.proto.as_deref().is_some_and(media::has_keys))
        };
        copy(MediaQuality::Hd).or_else(|| copy(MediaQuality::Original)).unwrap_or(whole).clone()
    }

    /// The film that belongs to a photo.
    pub fn film_of(&self, whole: &Entry) -> Option<Entry> {
        self.parts_of(whole).into_iter().find(|p| p.link == Some(Link::Motion))
    }

    /// What a stored message shows, without its preview.
    pub fn stored_body(&self, entry: &Entry) -> Option<Body> {
        let message = codec::message_decode(entry.proto.as_deref()?).ok()?;
        match convert::action(&message) {
            Action::Show(body) => Some(*body),
            _ => None,
        }
    }

    /// The file of a stored message, as it describes it.
    pub fn stored_file(&self, entry: &Entry) -> Option<Media> {
        match self.stored_body(entry)?.content {
            Content::Media(m) => Some(m),
            _ => None,
        }
    }

    /// Puts into a message what came beside it: a better copy of its picture,
    /// a film, the album it is in and what that album answers.
    pub fn dress(&self, entry: &Entry, m: &mut Message) {
        m.album = entry.album().map(str::to_string);
        if m.reply_to.is_none()
            && let Some(quote) = entry.album().and_then(|album| self.quote_of_album(entry, album))
        {
            m.reply_to = Some(quote);
        }
        let Content::Media(shown) = &mut m.content else { return };
        if !matches!(shown.kind, MediaKind::Image | MediaKind::Video) {
            return;
        }
        shown.motion = self.film_of(entry).is_some();
        if !shown.motion {
            shown.motion_path = None;
        }
        if shown.thumbnail.is_none() {
            let preview = self.preview_file(&entry.chat, &entry.id);
            shown.thumbnail = Some(preview).filter(|p| p.exists()).map(|p| p.to_string_lossy().into_owned());
        }
        let chosen = self.chosen(entry);
        let Some(file) = self.stored_file(&chosen) else { return };
        shown.quality = match chosen.link {
            Some(Link::Copy(q)) => q,
            _ => file.quality,
        };
        shown.mime = file.mime;
        shown.size = file.size;
        (shown.width, shown.height) = (file.width, file.height);
        shown.duration_ms = file.duration_ms;
    }

    /// What an album answers, for the first of its pictures.
    fn quote_of_album(&self, entry: &Entry, album: &str) -> Option<String> {
        let header = check("reading an album", self.store.entry(&entry.chat, album))?;
        if header.kind.as_deref() != Some(ALBUM) || !self.one_author(&header, entry) {
            return None;
        }
        let first = check("reading an album", self.store.first_of_album(&entry.chat, album));
        if first.as_ref() != Some(&entry.id) {
            return None;
        }
        let header = codec::message_decode(header.proto.as_deref()?).ok()?;
        let quoted = header.context_info()?.stanza_id.clone().filter(|id| !id.is_empty())?;
        Some(check("reading a message", self.store.parent_of(&entry.chat, &quoted)))
    }

    /// Files the header of an album, which is never shown.
    pub fn on_album(&self, mut header: Entry, message: &wa::Message) {
        header.kind = Some(ALBUM.into());
        header.proto = Some(convert::encode_kept(message.get_base_message()));
        header.unread = false;
        if check("recording an album", self.store.add(std::slice::from_ref(&header))).contains(&true) {
            self.drop_line(&header.chat, &header.id);
        }
        if let Some(first) = check("reading an album", self.store.first_of_album(&header.chat, &header.id)) {
            self.refresh(&header.chat, &first);
        }
    }

    /// The message as it is to be shown now, with what came of its parts.
    /// `None` when it is deleted or the service does not have it.
    pub fn merged(&self, chat: &str, id: &str) -> Option<Message> {
        let entry = check("reading a message", self.store.entry(chat, id)).filter(|e| !e.gone)?;
        let mut m = self.host.get_message(&self.account, chat, id)?;
        self.dress(&entry, &mut m);
        m.reactions = check("reading reactions", self.store.reactions(chat, id));
        if m.outgoing {
            let reached = check("reading receipts", self.store.delivery(chat, id, self.recipients(chat)).map(Some));
            // Only a receipt says more than what was known; none says nothing.
            if let Some(reached) = reached.filter(|r| *r != Delivery::Sent && rank(*r) > rank(m.status)) {
                m.status = reached;
            }
        }
        Some(m)
    }

    /// Shows a message again if something about it changed.
    pub fn refresh(&self, chat: &str, id: &str) {
        let Some(m) = self.merged(chat, id) else { return };
        if self.host.get_message(&self.account, chat, id).as_ref() != Some(&m) {
            self.host.upsert_message(m, false);
        }
    }

    /// Shows a better copy whose message has not come, under the id of that
    /// message: when it comes, it takes the place of this one.
    pub fn show_alone(&self, chat: &str, id: &str, live: bool) {
        let Some(copy) = check("reading a message", self.store.entry(chat, id)).filter(|e| !e.gone) else { return };
        let (Some(whole), Some(Link::Copy(_))) = (copy.part_of(), copy.link) else { return };
        if check("reading a message", self.store.has(chat, whole)) {
            return;
        }
        let whole = whole.to_string();
        let entry = Entry {
            order: self.order(chat, &whole),
            unread: live && !copy.from_me,
            secret: None,
            kind: Some(STAND_IN.into()),
            parent: None,
            link: None,
            have: None,
            id: whole.clone(),
            ..copy
        };
        check("recording a message", self.store.add(std::slice::from_ref(&entry)));
        check("moving what is known of a part", self.store.hand_over(chat, id, &whole));
        self.show_stored(&entry, live);
    }

    /// Shows a part as a message of its own: it is none of what it names.
    pub fn set_free(&self, chat: &str, id: &str, live: bool) {
        check("recording a message", self.store.set_link(chat, id, None));
        if let Some(entry) = check("reading a message", self.store.entry(chat, id)) {
            if live && !entry.from_me {
                check("recording a message", self.store.set_unread(chat, id, true));
            }
            self.show_stored(&entry, live);
        }
    }

    /// Shows what named a message as its own before it came, and is by
    /// somebody else than who wrote it. What nobody has read yet is news even
    /// when the message it named is not.
    pub fn free_strangers(&self, chat: &str, whole: &str, live: bool) {
        let parts = check("reading the parts of a message", self.store.parts(chat, whole));
        let mut copies = parts.iter().filter(|part| matches!(part.link, Some(Link::Copy(_)))).peekable();
        if copies.peek().is_none() {
            return;
        }
        let Some(whole) = check("reading a message", self.store.entry(chat, whole)) else { return };
        for part in copies.filter(|part| !self.one_author(&whole, part)) {
            self.set_free(chat, &part.id, live || part.unread);
        }
    }

    /// Shows a message out of what is kept of it.
    fn show_stored(&self, entry: &Entry, live: bool) {
        let Some(body) = self.stored_body(entry) else { return };
        let mut m = self.compose(entry, body, if entry.from_me { Delivery::Sent } else { Delivery::Read });
        self.dress(entry, &mut m);
        self.apply_waiting(entry, &mut m);
        let news = live && !entry.from_me && m.content != Content::Deleted;
        self.update_chat(&entry.chat, |c| c.unread += u32::from(news));
        self.host.upsert_message(m, news);
    }

    /// Shows the copies whose message did not come in time.
    pub fn show_lone_copies(&self) {
        let until = now_ms() - ALONE_AFTER.as_millis() as Timestamp;
        for (chat, id) in check("reading messages", self.store.lone_copies(until)) {
            self.show_alone(&chat, &id, true);
        }
    }

    /// Takes one copy or film away from a message, which is shown with what
    /// is left.
    pub fn drop_part(&self, chat: &str, id: &str) {
        let whole = check("reading a message", self.store.parent_of(chat, id));
        check("emptying a message", self.store.wipe(chat, id));
        self.lost_file(chat, &whole, id);
        self.refresh(chat, &whole);
    }

    /// The copy a file here was made of is no more, so neither is the file.
    fn lost_file(&self, chat: &str, whole: &str, copy: &str) {
        let entry = check("reading a message", self.store.entry(chat, whole));
        if entry.and_then(|e| e.have).as_deref() != Some(copy) {
            return;
        }
        check("recording a file", self.store.set_have(chat, whole, None));
        let Some(mut m) = self.host.get_message(&self.account, chat, whole) else { return };
        if let Content::Media(media) = &mut m.content
            && let Some(old) = media.path.take()
        {
            self.remove_own_file(&old);
            self.host.upsert_message(m, false);
        }
    }

    /// Records which file a message has now and of which copy it is, and
    /// removes the one it had before.
    pub fn set_file(&self, chat: &str, id: &str, copy: &str, path: &str) {
        check("recording a file", self.store.set_have(chat, id, Some(copy).filter(|c| *c != id)));
        // Read again: the message may have changed during the download.
        let Some(mut m) = self.host.get_message(&self.account, chat, id) else { return };
        let Content::Media(media) = &mut m.content else { return };
        let old = media.path.replace(path.to_string());
        self.host.upsert_message(m, false);
        if let Some(old) = old.filter(|old| old != path) {
            self.remove_own_file(&old);
        }
    }

    /// Removes a file, if it is one this program made and the sticker library
    /// does not need it.
    pub fn remove_own_file(&self, path: &str) {
        let kept = || check("reading a sticker", self.store.is_file_of_sticker(path));
        if Path::new(path).starts_with(self.media_dir()) && !kept() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Removes the files a message has here.
    pub fn remove_files(&self, m: &Message) {
        let Content::Media(media) = &m.content else { return };
        for path in [&media.path, &media.motion_path, &media.thumbnail].into_iter().flatten() {
            self.remove_own_file(path);
        }
    }

    // What was stored before parts were known

    /// Joins what older versions stored as two messages, once, and only for a
    /// service that can fold rows: for another one it is still to be done.
    pub fn repair(&self) {
        if !self.host.keeps_identity() || check("reading what was done", self.store.is_done(REPAIRED)) {
            return;
        }
        let mut joined = 0;
        for chat in check("reading chats", self.store.chats()) {
            let files = check("reading files", self.store.files(&chat));
            for file in &files {
                let Some(message) = file.proto.as_deref().and_then(|p| codec::message_decode(p).ok()) else { continue };
                let said = convert::association(&message).filter(|a| a.parent != file.id && a.link != Link::Album);
                let of = match said {
                    Some(a) => Some((a.parent, a.link)),
                    None => self.pair_for(file, &files).map(|id| (id, Link::Copy(MediaQuality::Hd))),
                };
                let Some((parent, link)) = of else { continue };
                let part = Entry { parent: Some(parent), link: Some(link), ..file.clone() };
                joined += usize::from(self.settle(&part) == Fit::Folded);
            }
        }
        check("saving what was done", self.store.set_done(REPAIRED));
        log::info!("[whatsapp] {joined} files stored twice are one message now");
    }

    /// The picture this one is the better copy of, going by the marks both
    /// have. Only when no other one could be it.
    pub fn pair_for(&self, copy: &Entry, among: &[Entry]) -> Option<String> {
        let read = |e: &Entry| codec::message_decode(e.proto.as_deref()?).ok();
        let wanted = convert::pair_of(convert::pairing(&read(copy)?)?)?;
        let mine = self.stored_file(copy)?;
        let mut fits = among.iter().filter(|e| {
            e.id != copy.id
                && (0..=PAIR_WITHIN).contains(&(copy.ts - e.ts))
                && self.one_author(e, copy)
                && read(e).and_then(|m| convert::pairing(&m)) == Some(wanted)
                && self.stored_file(e).is_some_and(|file| same_picture(&mine, &file))
                && !self.parts_of(e).iter().any(|p| matches!(p.link, Some(Link::Copy(_))))
        });
        let found = fits.next()?;
        fits.next().is_none().then(|| found.id.clone())
    }
}

/// Whether two files have the same shape and the same words under them.
fn same_picture(a: &Media, b: &Media) -> bool {
    let shape = |m: &Media| Some(f64::from(m.width?) / f64::from(m.height.filter(|h| *h > 0)?));
    let (Some(x), Some(y)) = (shape(a), shape(b)) else { return false };
    (x - y).abs() <= 0.02 * x.max(y) && a.caption.as_deref().unwrap_or("") == b.caption.as_deref().unwrap_or("")
}

#[cfg(test)]
pub mod tests {
    use confluence_core::backend::Host;
    use whatsapp_rust::types::message::EditAttribute;
    use whatsapp_rust::types::presence::ReceiptType;
    use whatsapp_rust::waproto::whatsapp::context_info::PairedMediaType as Mark;
    use whatsapp_rust::waproto::whatsapp::message as pb;
    use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type;
    use whatsapp_rust::waproto::whatsapp::message_association::AssociationType as Of;

    use super::*;
    use crate::shared::lock;
    use crate::tests::{
        ANA, Bench, GROUP, Scratch, bench, bench_in, conversation, envelope, protocol, receipt, stored, unreadable,
    };

    const LUIS: &str = "34600999888@s.whatsapp.net";
    const ME: &str = "34999@s.whatsapp.net";

    /// A photo with its keys, at `address` on the server.
    pub fn photo(width: u32, height: u32, address: &str) -> wa::Message {
        let mut i = pb::ImageMessage::default();
        (i.width, i.height) = (Some(width), Some(height));
        i.file_length = Some(u64::from(width));
        i.direct_path = Some(address.into());
        i.media_key = Some(vec![7; 32]);
        i.file_sha256 = Some(vec![8; 32]);
        i.file_enc_sha256 = Some(vec![9; 32]);
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(i);
        m
    }

    fn captioned(mut m: wa::Message, caption: &str) -> wa::Message {
        convert::set_caption(&mut m, Some(caption.into()));
        m
    }

    /// Says beside a message what it is of another one.
    pub fn of(parent: &str, kind: Of, mut m: wa::Message) -> wa::Message {
        let mut key = wa::MessageKey::default();
        key.id = Some(parent.into());
        let mut a = wa::MessageAssociation::default();
        a.association_type = Some(kind);
        a.parent_message_key = MessageField::some(key);
        let mut c = wa::MessageContextInfo::default();
        c.message_association = MessageField::some(a);
        m.message_context_info = MessageField::some(c);
        m
    }

    /// A message wrapped as the phones wrap a second copy.
    fn child(m: wa::Message) -> wa::Message {
        let mut inside = pb::FutureProofMessage::default();
        inside.message = MessageField::some(m);
        let mut m = wa::Message::default();
        m.associated_child_message = MessageField::some(inside);
        m
    }

    /// The HD copy of a photo.
    pub fn hd(parent: &str) -> wa::Message {
        of(parent, Of::HD_IMAGE_DUAL_UPLOAD, child(photo(4000, 3000, "/hd")))
    }

    fn small() -> wa::Message {
        captioned(photo(1600, 1200, "/sd"), "sea")
    }

    fn marked(mut m: wa::Message, mark: Mark) -> wa::Message {
        let mut c = wa::ContextInfo::default();
        c.paired_media_type = Some(mark);
        m.image_message.as_option_mut().unwrap().context_info = MessageField::some(c);
        m
    }

    fn file(m: &Message) -> &Media {
        match &m.content {
            Content::Media(m) => m,
            other => panic!("not a file: {other:?}"),
        }
    }

    /// The ids of what the service shows.
    fn shown(b: &Bench) -> Vec<String> {
        let mut ids: Vec<String> = lock(&b.host.messages).keys().map(|(_, id)| id.clone()).collect();
        ids.sort();
        ids
    }

    fn sides(m: &Message) -> (MediaQuality, Option<u32>, Option<u32>) {
        (file(m).quality, file(m).width, file(m).height)
    }

    const HD: (MediaQuality, Option<u32>, Option<u32>) = (MediaQuality::Hd, Some(4000), Some(3000));
    const SD: (MediaQuality, Option<u32>, Option<u32>) = (MediaQuality::Standard, Some(1600), Some(1200));

    /// What follows does not depend on the order: this is the message both ways.
    fn whole_photo() -> Message {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        b.receive("C", ANA, ANA, None, &hd("P"));
        b.message(ANA, "P")
    }

    #[tokio::test]
    async fn hd_copy_folds_into_parent() {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        assert_eq!(sides(&b.message(ANA, "P")), SD);
        b.receive("C", ANA, ANA, None, &hd("P"));
        assert_eq!(shown(&b), ["P"]);
        let m = b.message(ANA, "P");
        assert_eq!((sides(&m), file(&m).caption.as_deref(), file(&m).size), (HD, Some("sea"), Some(4000)));
        assert_eq!((b.chat(ANA).unread, b.shared.store.unread_count(ANA).unwrap()), (1, 1));
        assert_eq!(*lock(&b.host.notified), ["P"]);
        // The range of the chat's settings names messages the chat shows.
        let newest = b.shared.store.newest(ANA, 9).unwrap();
        assert_eq!(newest.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["P"]);
        // The original is better than what came first, and HD than both.
        b.receive("O", ANA, ANA, None, &of("P", Of::ORIGINAL_IMAGE_DUAL_UPLOAD, child(photo(8000, 6000, "/o"))));
        assert_eq!(sides(&b.message(ANA, "P")), HD);
        b.receive("P2", ANA, ANA, None, &small());
        b.receive("O2", ANA, ANA, None, &of("P2", Of::ORIGINAL_IMAGE_DUAL_UPLOAD, child(photo(8000, 6000, "/o"))));
        assert_eq!(sides(&b.message(ANA, "P2")), (MediaQuality::Original, Some(8000), Some(6000)));
    }

    #[tokio::test]
    async fn hd_copy_before_parent() {
        let b = bench();
        b.receive("C", ANA, ANA, None, &hd("P"));
        // It waits: nobody hears of half a photo.
        assert!(shown(&b).is_empty() && b.host.get_chat("", ANA).is_none());
        b.receive("P", ANA, ANA, None, &small());
        assert_eq!(b.message(ANA, "P"), whole_photo());
        assert_eq!((b.chat(ANA).unread, lock(&b.host.notified).len(), shown(&b).len()), (1, 1, 1));
    }

    #[tokio::test]
    async fn child_first_then_parent() {
        let b = bench();
        // Two of them, the film of the photo among them, and the photo last.
        b.receive("F", ANA, ANA, None, &of("P", Of::MOTION_PHOTO, photo(1, 1, "/film")));
        b.receive("C", ANA, ANA, None, &hd("P"));
        b.receive("P", ANA, ANA, None, &small());
        let m = b.message(ANA, "P");
        assert_eq!((sides(&m), file(&m).motion, shown(&b).len()), (HD, true, 1));
        assert_eq!(*lock(&b.host.told), ["P"]);
    }

    #[tokio::test]
    async fn hd_copy_repeated() {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        b.receive("C", ANA, ANA, None, &hd("P"));
        let told = lock(&b.host.told).len();
        for _ in 0..2 {
            b.receive("C", ANA, ANA, None, &hd("P"));
            b.receive("P", ANA, ANA, None, &small());
        }
        assert_eq!((lock(&b.host.told).len(), shown(&b).len(), b.chat(ANA).unread), (told, 1, 1));
    }

    #[tokio::test]
    async fn unwrapped_video_copy() {
        let film = |w, h| {
            let mut v = pb::VideoMessage::default();
            (v.width, v.height, v.seconds) = (Some(w), Some(h), Some(5));
            v.media_key = Some(vec![7; 32]);
            let mut m = wa::Message::default();
            m.video_message = MessageField::some(v);
            m
        };
        let b = bench();
        b.receive("P", ANA, ANA, None, &film(640, 360));
        // The same film for other players says nothing new, and is not shown.
        b.receive("X", ANA, ANA, None, &of("P", Of::HEVC_VIDEO_DUAL_UPLOAD, film(1920, 1080)));
        assert_eq!(sides(&b.message(ANA, "P")), (MediaQuality::Standard, Some(640), Some(360)));
        b.receive("C", ANA, ANA, None, &of("P", Of::HD_VIDEO_DUAL_UPLOAD, film(1280, 720)));
        assert_eq!(sides(&b.message(ANA, "P")), (MediaQuality::Hd, Some(1280), Some(720)));
        assert_eq!(shown(&b), ["P"]);
    }

    #[tokio::test]
    async fn copy_in_history() {
        let (first, second) = (1_700_000_100, 1_700_000_101);
        for order in [["P", "C"], ["C", "P"]] {
            let b = bench();
            let rows = order.map(|id| {
                let m = if id == "P" { small() } else { hd("P") };
                stored(id, false, if id == "P" { first } else { second }, Some(m))
            });
            b.shared.on_conversation(&conversation(ANA, rows.into()), false);
            assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], HD));
            assert_eq!(*lock(&b.host.batches), [["P"]]);
        }

        // One that does not name the other: the marks of both do.
        let better = || marked(photo(4000, 3000, "/hd"), Mark::HD_IMAGE_CHILD);
        let b = bench();
        let rows = vec![
            stored("C", false, second, Some(better())),
            stored("P", false, first, Some(marked(photo(1600, 1200, "/sd"), Mark::SD_IMAGE_PARENT))),
        ];
        b.shared.on_conversation(&conversation(ANA, rows), false);
        assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], HD));
        // Alone it is a photo like any other.
        let b = bench();
        b.shared.on_conversation(&conversation(ANA, vec![stored("C", false, second, Some(better()))]), false);
        assert_eq!((shown(&b), sides(&b.message(ANA, "C"))), (vec!["C".to_string()], HD));
        assert!(b.shared.store.entry(ANA, "C").unwrap().unwrap().parent.is_none());
    }

    #[tokio::test]
    async fn receipt_reaction_revoke_on_child() {
        let b = bench();
        b.receive("P", ANA, ME, None, &small());
        b.receive("C", ANA, ME, None, &hd("P"));
        b.shared.on_event(&receipt(ANA, ANA, false, &["C"], ReceiptType::Read));
        assert_eq!(b.message(ANA, "P").status, Delivery::Read);

        let mut key = wa::MessageKey::default();
        key.id = Some("C".into());
        let mut r = pb::ReactionMessage::default();
        r.key = MessageField::some(key);
        r.text = Some("👍".into());
        let mut like = wa::Message::default();
        like.reaction_message = MessageField::some(r);
        b.receive("R", ANA, ANA, None, &like);
        assert_eq!(b.message(ANA, "P").reactions.len(), 1);
        assert_eq!(shown(&b), ["P"]);
        // An answer to the copy answers the photo.
        let mut c = wa::ContextInfo::default();
        c.stanza_id = Some("C".into());
        b.receive("A", ANA, ANA, None, &wa::Message::text_with_context("nice", c));
        assert_eq!(b.message(ANA, "A").reply_to.as_deref(), Some("P"));

        // Somebody else cannot take the copy away; its author can.
        b.receive("D1", ANA, ANA, None, &protocol(Type::REVOKE, "C", None));
        assert_eq!(sides(&b.message(ANA, "P")), HD);
        b.receive("D2", ANA, ME, None, &protocol(Type::REVOKE, "C", None));
        assert_eq!((sides(&b.message(ANA, "P")), b.message(ANA, "P").reactions.len()), (SD, 1));
        assert!(b.shared.store.entry(ANA, "C").unwrap().unwrap().proto.is_none());

        // And of a deleted photo nothing stays, nor of any copy of it.
        b.receive("P2", ANA, ME, None, &small());
        b.receive("C2", ANA, ME, None, &hd("P2"));
        b.receive("D3", ANA, ME, None, &protocol(Type::REVOKE, "P2", None));
        assert_eq!(b.message(ANA, "P2").content, Content::Deleted);
        for id in ["P2", "C2"] {
            let left = b.shared.store.entry(ANA, id).unwrap().unwrap();
            assert!(left.gone && left.proto.is_none() && left.secret.is_none());
        }
        // Not even one that comes afterwards.
        b.receive("C3", ANA, ME, None, &hd("P2"));
        assert!(b.shared.store.entry(ANA, "C3").unwrap().unwrap().proto.is_none());
        assert_eq!(b.message(ANA, "P2").content, Content::Deleted);
    }

    #[tokio::test]
    async fn edit_carried_by_child() {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        b.receive("C", ANA, ANA, None, &hd("P"));
        let better = of("P", Of::HD_IMAGE_DUAL_UPLOAD, child(captioned(photo(4000, 3000, "/hd"), "the sea")));
        b.receive("E", ANA, ANA, None, &protocol(Type::MESSAGE_EDIT, "C", Some(better)));
        let m = b.message(ANA, "P");
        assert_eq!((file(&m).caption.as_deref(), m.edited, sides(&m)), (Some("the sea"), true, HD));
        // The file of the photo is still its own.
        let kept = b.shared.store.message(ANA, "P").unwrap().unwrap();
        let kept = kept.image_message.as_option().unwrap();
        assert_eq!((kept.direct_path.as_deref(), kept.caption.as_deref()), (Some("/sd"), Some("the sea")));
        assert_eq!(shown(&b), ["P"]);
    }

    #[tokio::test]
    async fn unknown_association_number() {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        // 25, which has no name yet, in the bytes of one that has.
        let mut bytes = codec::message_to_vec(&of("P", Of::MEDIA_ALBUM, photo(9, 9, "/x")));
        let at = bytes.windows(2).rposition(|w| w == [8, 1]).unwrap();
        bytes[at + 1] = 25;
        b.receive("U", ANA, ANA, None, &codec::message_decode(&bytes).unwrap());
        assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], SD));
        assert_eq!(b.chat(ANA).unread, 1);
    }

    #[tokio::test]
    async fn other_sender_is_not_folded() {
        let b = bench();
        b.receive("P", GROUP, ANA, None, &small());
        b.receive("C", GROUP, LUIS, None, &hd("P"));
        assert_eq!(sides(&b.message(GROUP, "P")), SD);
        // It is a photo of his, and shown as such.
        assert_eq!((b.message(GROUP, "C").sender.as_str(), shown(&b).len()), (LUIS, 2));
        assert_eq!(b.chat(GROUP).unread, 2);
        // The same when hers comes later.
        b.receive("C2", GROUP, LUIS, None, &hd("P2"));
        b.receive("P2", GROUP, ANA, None, &small());
        assert_eq!(sides(&b.message(GROUP, "P2")), SD);
        assert_eq!((b.message(GROUP, "C2").sender.as_str(), b.chat(GROUP).unread), (LUIS, 4));

        // And when it is the history that brings hers.
        b.receive("C3", GROUP, LUIS, None, &hd("P3"));
        let mut hers = stored("P3", false, SHARP - 60, Some(small()));
        hers.participant = Some(ANA.into());
        b.shared.on_conversation(&conversation(GROUP, vec![hers]), true);
        assert_eq!((sides(&b.message(GROUP, "P3")), sides(&b.message(GROUP, "C3"))), (SD, HD));
        // His came now and nobody has seen it; hers is no news.
        assert_eq!((b.message(GROUP, "C3").sender.as_str(), b.chat(GROUP).unread), (LUIS, 5));
        assert_eq!(lock(&b.host.notified).last().unwrap(), "C3");
    }

    #[tokio::test]
    async fn late_parent_replaces_the_orphan() {
        let b = bench();
        b.receive("C", ANA, ANA, None, &hd("P"));
        b.shared.show_alone(ANA, "C", true);
        let alone = b.message(ANA, "P");
        assert_eq!((sides(&alone), alone.sender.as_str(), shown(&b).len()), (HD, ANA, 1));
        assert_eq!((b.chat(ANA).unread, lock(&b.host.notified).clone()), (1, vec!["P".to_string()]));
        // Asking again changes nothing.
        b.shared.show_alone(ANA, "C", true);
        assert_eq!(lock(&b.host.told).len(), 1);
        b.shared.star(ANA, "P", true, 1_700_000_001_000);
        b.receive("P", ANA, ANA, None, &small());
        let m = b.message(ANA, "P");
        assert_eq!((file(&m).caption.as_deref(), sides(&m), m.starred), (Some("sea"), HD, true));
        assert_eq!((b.chat(ANA).unread, lock(&b.host.notified).len(), shown(&b).len()), (1, 1, 1));
        assert!(!b.shared.store.entry(ANA, "P").unwrap().unwrap().stands_in());

        // At the end of a chunk of history there is nothing to wait for.
        let b = bench();
        b.shared.on_conversation(&conversation(ANA, vec![stored("C", false, 1_700_000_101, Some(hd("P")))]), false);
        assert_eq!((shown(&b), lock(&b.host.notified).len()), (vec!["P".to_string()], 0));
        let earlier = conversation(ANA, vec![stored("P", false, 1_700_000_100, Some(small()))]);
        b.shared.on_conversation(&earlier, true);
        let m = b.message(ANA, "P");
        assert_eq!((m.ts, file(&m).caption.as_deref(), sides(&m)), (1_700_000_100_000, Some("sea"), HD));
        assert_eq!(shown(&b), ["P"]);
    }

    /// The photo itself, now or in the history.
    fn photo_comes(b: &Bench, in_history: bool) {
        if in_history {
            b.shared.on_conversation(&conversation(ANA, vec![stored("P", false, SHARP, Some(small()))]), true);
        } else {
            b.receive("P", ANA, ANA, None, &small());
        }
    }

    #[tokio::test]
    async fn a_deleted_copy_does_not_stand_in() {
        // By the id of the copy and by that of the photo it stood in for.
        for (target, in_history) in [("C", false), ("C", true), ("P", false), ("P", true)] {
            let b = bench();
            b.receive("C", ANA, ANA, None, &hd("P"));
            b.shared.show_alone(ANA, "C", true);
            b.receive("D", ANA, ANA, None, &protocol(Type::REVOKE, target, None));
            assert_eq!((shown(&b), b.message(ANA, "P").content), (vec!["P".to_string()], Content::Deleted));
            photo_comes(&b, in_history);
            assert_eq!((shown(&b), b.message(ANA, "P").content), (vec!["P".to_string()], Content::Deleted));
        }

        // Before it was shown at all; and only by who sent it.
        let b = bench();
        b.receive("C", ANA, ANA, None, &hd("P"));
        b.receive("D1", ANA, ME, None, &protocol(Type::REVOKE, "C", None));
        assert!(!b.shared.store.is_gone(ANA, "C").unwrap());
        b.receive("D2", ANA, ANA, None, &protocol(Type::REVOKE, "C", None));
        b.shared.show_alone(ANA, "C", true);
        b.shared.show_lone_copies();
        assert!(shown(&b).is_empty() && lock(&b.host.notified).is_empty());
        // The photo is another matter.
        photo_comes(&b, false);
        assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], SD));
    }

    #[tokio::test]
    async fn an_edit_of_a_copy_waits_for_the_photo() {
        // Naming the copy, which has a file of its own, or the photo; while
        // nothing is shown, or the copy stands in.
        for target in ["C", "P"] {
            for (alone, in_history) in [(false, false), (false, true), (true, false), (true, true)] {
                let b = bench();
                b.receive("C", ANA, ANA, None, &hd("P"));
                if alone {
                    b.shared.show_alone(ANA, "C", true);
                }
                let new = photo(4000, 3000, if target == "C" { "/hd" } else { "/sd" });
                b.receive("E", ANA, ANA, None, &protocol(Type::MESSAGE_EDIT, target, Some(captioned(new, "the sea"))));
                b.shared.show_alone(ANA, "C", true);
                let m = b.message(ANA, "P");
                assert_eq!((file(&m).caption.as_deref(), m.edited), (Some("the sea"), true));
                photo_comes(&b, in_history);
                let m = b.message(ANA, "P");
                assert_eq!((file(&m).caption.as_deref(), m.edited, sides(&m)), (Some("the sea"), true, HD));
                // The photo keeps its own file, with the new words.
                let kept = b.shared.store.message(ANA, "P").unwrap().unwrap();
                let kept = kept.image_message.as_option().unwrap();
                assert_eq!((kept.direct_path.as_deref(), kept.caption.as_deref()), (Some("/sd"), Some("the sea")));
                assert!(b.shared.store.waiting(ANA, "P").unwrap().is_empty());
                assert_eq!(shown(&b), ["P"]);
            }
        }
    }

    #[tokio::test]
    async fn a_copy_takes_the_place_of_the_line_that_waits() {
        let b = bench();
        b.shared.on_event(&unreadable("P", ANA, ANA));
        b.shared.on_event(&unreadable("C", ANA, ANA));
        assert_eq!(shown(&b), ["C", "P"]);
        b.receive("C", ANA, ANA, None, &hd("P"));
        b.shared.show_alone(ANA, "C", true);
        assert_eq!(sides(&b.message(ANA, "P")), HD);
        b.receive("P", ANA, ANA, None, &small());
        assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], HD));
    }

    #[tokio::test]
    async fn motion_child_marks_the_still() {
        let b = bench();
        b.receive("P", ANA, ANA, None, &small());
        assert!(!file(&b.message(ANA, "P")).motion);
        b.receive("F", ANA, ANA, None, &of("P", Of::MOTION_PHOTO, child(photo(1, 1, "/film"))));
        let m = b.message(ANA, "P");
        assert_eq!((file(&m).motion, sides(&m), shown(&b).len()), (true, SD, 1));
        // Without its film it is a photo again.
        b.receive("D", ANA, ANA, None, &protocol(Type::REVOKE, "F", None));
        assert!(!file(&b.message(ANA, "P")).motion);
    }

    /// The header of an album that answers `quoted`.
    fn header(quoted: Option<&str>) -> wa::Message {
        let mut a = pb::AlbumMessage::default();
        a.expected_image_count = Some(3);
        if let Some(id) = quoted {
            let mut c = wa::ContextInfo::default();
            c.stanza_id = Some(id.into());
            a.context_info = MessageField::some(c);
        }
        let mut m = wa::Message::default();
        m.album_message = MessageField::some(a);
        m
    }

    fn member(album: &str) -> wa::Message {
        of(album, Of::MEDIA_ALBUM, child(small()))
    }

    #[tokio::test]
    async fn album_members_share_album() {
        let b = bench();
        b.receive("H", ANA, ANA, None, &header(None));
        for id in ["M1", "M2", "M3"] {
            b.receive(id, ANA, ANA, None, &member("H"));
        }
        assert_eq!(shown(&b), ["M1", "M2", "M3"]);
        assert!(["M1", "M2", "M3"].iter().all(|id| b.message(ANA, id).album.as_deref() == Some("H")));
        assert_eq!((b.chat(ANA).unread, b.shared.store.unread_count(ANA).unwrap()), (3, 3));
        // One of them has a better copy, and is one picture of the album still.
        b.receive("C", ANA, ANA, None, &hd("M2"));
        let m = b.message(ANA, "M2");
        assert_eq!((m.album.as_deref(), sides(&m), shown(&b).len()), (Some("H"), HD, 3));
        // They belong together also when what names them never came.
        b.receive("N1", ANA, ANA, None, &member("H2"));
        assert_eq!(b.message(ANA, "N1").album.as_deref(), Some("H2"));
    }

    #[tokio::test]
    async fn the_header_is_never_a_row() {
        let b = bench();
        b.receive("H", ANA, ANA, None, &header(None));
        assert!(shown(&b).is_empty() && b.host.get_chat("", ANA).is_none());
        assert_eq!(b.shared.store.entry(ANA, "H").unwrap().unwrap().kind.as_deref(), Some(ALBUM));
        assert!(b.shared.store.newest(ANA, 9).unwrap().is_empty() && b.shared.store.oldest(ANA).unwrap().is_none());
        // Nor in the history; and taking it back takes nothing away.
        let rows = vec![
            stored("M1", false, 1_700_000_101, Some(member("H"))),
            stored("H", false, 1_700_000_100, Some(header(None))),
        ];
        b.shared.on_conversation(&conversation(ANA, rows), false);
        assert_eq!((shown(&b), b.message(ANA, "M1").album.as_deref()), (vec!["M1".to_string()], Some("H")));
        b.receive("D", ANA, ANA, None, &protocol(Type::REVOKE, "H", None));
        assert_ne!(b.message(ANA, "M1").content, Content::Deleted);
        // One that could not be read at first leaves no line that waits.
        for in_history in [false, true] {
            let b = bench();
            b.shared.on_event(&unreadable("H", ANA, ANA));
            assert_eq!(shown(&b), ["H"]);
            if in_history {
                let row = stored("H", false, SHARP, Some(header(None)));
                b.shared.on_conversation(&conversation(ANA, vec![row]), true);
            } else {
                b.receive("H", ANA, ANA, None, &header(None));
            }
            assert!(shown(&b).is_empty());
        }
    }

    #[tokio::test]
    async fn an_album_reply_shows_its_quote() {
        // Whichever of them comes first.
        for late in [false, true] {
            let b = bench();
            b.receive("Q", ANA, ME, None, &wa::Message::text("photos?"));
            if !late {
                b.receive("H", ANA, ANA, None, &header(Some("Q")));
            }
            b.receive("M1", ANA, ANA, None, &member("H"));
            b.receive("M2", ANA, ANA, None, &member("H"));
            if late {
                b.receive("H", ANA, ANA, None, &header(Some("Q")));
            }
            let quotes = ["M1", "M2"].map(|id| b.message(ANA, id).reply_to);
            assert_eq!(quotes, [Some("Q".to_string()), None]);
        }
    }

    // What older versions stored twice

    /// Puts a photo of Ana into both stores as one that nobody has joined.
    fn photo_apart(b: &Bench, id: &str, ts: u64, message: wa::Message) {
        let row = stored(id, false, ts, Some(message));
        b.shared.on_conversation(&conversation(ANA, vec![row]), true);
    }

    const SHARP: u64 = 1_700_000_000;

    fn first_of_pair() -> wa::Message {
        marked(photo(1600, 1200, "/sd"), Mark::SD_IMAGE_PARENT)
    }

    fn second_of_pair() -> wa::Message {
        marked(photo(4000, 3000, "/hd"), Mark::HD_IMAGE_CHILD)
    }

    /// A photo stored twice. The copy goes in first, or it would be joined.
    fn doubled() -> Bench {
        let b = bench();
        photo_apart(&b, "C", SHARP + 5, second_of_pair());
        photo_apart(&b, "P", SHARP, first_of_pair());
        assert_eq!(shown(&b), ["C", "P"]);
        b
    }

    #[tokio::test]
    async fn stored_doubles_are_folded_once() {
        let b = doubled();
        b.shared.repair();
        assert_eq!((shown(&b), sides(&b.message(ANA, "P"))), (vec!["P".to_string()], HD));
        assert_eq!(*lock(&b.host.aliases), [("C".to_string(), "P".to_string())]);
        // The service took the row away by itself.
        assert!(lock(&b.host.removed).is_empty());
        assert_eq!(b.shared.store.parent_of(ANA, "C").unwrap(), "P");
    }

    #[tokio::test]
    async fn the_surviving_row_keeps_its_star() {
        let b = doubled();
        let mut starred = b.message(ANA, "C");
        starred.starred = true;
        b.host.upsert_message(starred, false);
        b.shared.repair();
        assert!(b.message(ANA, "P").starred);
        assert_eq!(sides(&b.message(ANA, "P")), HD);
    }

    #[tokio::test]
    async fn two_real_photos_in_a_minute_stay_two() {
        let b = bench();
        photo_apart(&b, "A", SHARP, photo(1600, 1200, "/a"));
        photo_apart(&b, "B", SHARP + 5, photo(1600, 1200, "/b"));
        // One that says it is a copy, and too long after the other.
        photo_apart(&b, "C", SHARP + 200, second_of_pair());
        photo_apart(&b, "P", SHARP + 100, first_of_pair());
        // And one with other words under it.
        photo_apart(&b, "C2", SHARP + 105, marked(captioned(photo(4000, 3000, "/hd"), "me"), Mark::HD_IMAGE_CHILD));
        b.shared.repair();
        assert_eq!(shown(&b), ["A", "B", "C", "C2", "P"]);
        assert!(lock(&b.host.aliases).is_empty());
    }

    #[tokio::test]
    async fn two_candidates_are_left_alone() {
        let b = bench();
        photo_apart(&b, "C", SHARP + 9, second_of_pair());
        photo_apart(&b, "P1", SHARP, first_of_pair());
        photo_apart(&b, "P2", SHARP + 5, first_of_pair());
        b.shared.repair();
        assert_eq!(shown(&b), ["C", "P1", "P2"]);
    }

    #[tokio::test]
    async fn another_shape_is_another_photo() {
        let b = bench();
        photo_apart(&b, "C", SHARP + 5, marked(photo(3000, 4000, "/hd"), Mark::HD_IMAGE_CHILD));
        photo_apart(&b, "P", SHARP, first_of_pair());
        b.shared.repair();
        assert_eq!(shown(&b), ["C", "P"]);
    }

    #[tokio::test]
    async fn the_repair_does_not_run_twice() {
        let b = bench();
        b.shared.repair();
        assert!(b.shared.store.is_done(REPAIRED).unwrap());
        photo_apart(&b, "C", SHARP + 5, second_of_pair());
        photo_apart(&b, "P", SHARP, first_of_pair());
        b.shared.repair();
        assert_eq!(shown(&b), ["C", "P"]);
    }

    #[tokio::test]
    async fn no_repair_and_no_mark_without_identity() {
        let b = doubled();
        b.host.forgetful.store(true, std::sync::atomic::Ordering::Relaxed);
        b.shared.repair();
        assert_eq!(shown(&b), ["C", "P"]);
        assert!(!b.shared.store.is_done(REPAIRED).unwrap());
        // The phone telling it again joins nothing either.
        let again = conversation(ANA, vec![stored("C", false, SHARP + 5, Some(hd("P")))]);
        b.shared.on_conversation(&again, true);
        assert_eq!(shown(&b), ["C", "P"]);
        assert!(lock(&b.host.aliases).is_empty());
    }

    #[tokio::test]
    async fn the_repair_runs_when_the_service_can() {
        let b = doubled();
        b.host.forgetful.store(true, std::sync::atomic::Ordering::Relaxed);
        b.shared.catch_up();
        assert_eq!(shown(&b), ["C", "P"]);
        b.host.forgetful.store(false, std::sync::atomic::Ordering::Relaxed);
        b.shared.catch_up();
        assert_eq!(shown(&b), ["P"]);
        assert!(b.shared.store.is_done(REPAIRED).unwrap());
    }

    #[tokio::test]
    async fn a_double_told_again_is_joined() {
        // Rows of the first versions have no mark at all: only the phone
        // knows, and says so when it sends that part of the history again.
        let dir = Scratch::new("told-again");
        let b = bench_in(dir.path());
        photo_apart(&b, "P", SHARP, small());
        photo_apart(&b, "C", SHARP + 5, photo(4000, 3000, "/hd"));
        let better = dir.path().join("better.jpg");
        std::fs::write(&better, b"hd").unwrap();
        b.shared.set_file(ANA, "C", "C", &better.to_string_lossy());
        assert_eq!(shown(&b), ["C", "P"]);
        let again = vec![
            stored("C", false, SHARP + 5, Some(hd("P"))),
            stored("P", false, SHARP, Some(small())),
        ];
        b.shared.on_conversation(&conversation(ANA, again), true);
        let m = b.message(ANA, "P");
        assert_eq!((shown(&b), sides(&m)), (vec!["P".to_string()], HD));
        // Its file is not downloaded a second time.
        assert_eq!(file(&m).path.as_deref(), Some(&*better.to_string_lossy()));
        assert_eq!(b.shared.store.entry(ANA, "P").unwrap().unwrap().have.as_deref(), Some("C"));
    }

    #[tokio::test]
    async fn an_admin_takes_a_copy_away_only_in_a_group() {
        let b = bench();
        for chat in [ANA, GROUP] {
            b.receive("P", chat, ANA, None, &small());
            b.receive("C", chat, ANA, None, &hd("P"));
            let mut info = envelope("D", chat, if chat == ANA { ME } else { LUIS }, None);
            info.edit = EditAttribute::AdminRevoke;
            b.shared.on_message(&protocol(Type::REVOKE, "C", None), &info, None);
        }
        assert_eq!((sides(&b.message(ANA, "P")), sides(&b.message(GROUP, "P"))), (HD, SD));
    }
}
