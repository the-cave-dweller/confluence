//! One message is one bubble, and one conversation one line of the list,
//! whatever a network does late: a message that is told of twice, under
//! another id, or in a chat that became another one is still the same.
//!
//! Every message that is told of goes through `Hub::admit`. Nothing here asks
//! a backend while the store is held.

use std::path::Path;

use super::*;
use crate::storage::is_download;
use crate::store::{Renamed, for_store};
use crate::transfers::rank;

/// How long the parts of an album are waited for before it notifies, and how
/// long after the last one another belongs to the same notification.
const ALBUM_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 400 });
const ALBUM: Duration = Duration::from_secs(2);
/// How long a backend that said that a chat goes on in another one has to say
/// what becomes of the ids of its messages. Without a word they stay.
const RENAME_PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 500 });
/// How much later than here a network may say that a message was sent which
/// looked as if it had not been.
const LATE: Timestamp = 15 * 60_000;
/// How often it is looked at what became too old, and when what was, in
/// milliseconds: the ids made here, and the rows that were second copies.
const LOOK: Duration = Duration::from_secs(3600);
const DAY: Timestamp = 86_400_000;
const MONTH: Timestamp = 30 * DAY;
/// The fact that says that the rows of earlier versions were looked through.
const REPAIRED: &str = crate::schema::REPAIRED;

/// Who tells of a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Origin {
    Backend,
    Hub,
}

/// What became of a message that was told of.
#[derive(Debug)]
pub(super) enum Admit {
    New(Message),
    Changed(Message),
    /// It has taken the place of `old`, which was made here.
    Renamed { message: Message, old: String, how: Settled },
    /// It says what is known.
    Same,
    Refused(&'static str),
}

/// What an account's network keeps itself of its messages.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Keeps {
    /// It says of a message that was sent from here which one that was.
    tokens: bool,
    stars: bool,
}

/// Which album: the account, the chat, who sent it, and its name there.
pub(super) type OfAlbum = (String, String, String, String);

/// The parts of an album that came lately.
pub(super) struct Gathering {
    parts: Vec<Message>,
    /// When the last one came, and the first that no notification tells of.
    last: Instant,
    untold: Option<Instant>,
    /// It has notified.
    raised: bool,
}

/// The caption of a picture or another file, when it has one.
fn caption_of(m: &Message) -> Option<&str> {
    match &m.content {
        Content::Media(media) => media.caption.as_deref().filter(|caption| !caption.trim().is_empty()),
        _ => None,
    }
}

/// Chat-list line for a message. When the last picture of an album says
/// nothing, it is what the first one says that does.
pub(super) fn line_of(store: &Store, message: &Message, kind: ChatKind) -> String {
    if let (Some(album), Content::Media(media)) = (&message.album, &message.content)
        && caption_of(message).is_none()
        && let Ok(parts) = store.album(&message.account, &message.chat, album)
        && let Some(caption) = parts.iter().find_map(caption_of)
    {
        let content = Content::Media(Media { caption: Some(caption.to_string()), ..media.clone() });
        return preview_of(&Message { content, ..message.clone() }, kind);
    }
    preview_of(message, kind)
}

/// Whether a message is one that its network, not this device, holds until it
/// is due.
fn is_scheduled(m: &Message) -> bool {
    m.send.as_ref().is_some_and(|send| send.phase == SendPhase::Scheduled)
}

/// A message of one's own that another one may take the place of.
fn gives_way(m: &Message) -> bool {
    is_unsent(m) || (m.outgoing && is_scheduled(m))
}

/// Whether a message that got as far as `from` cannot be back at `to`. One that
/// was sent may still be refused.
fn goes_back(from: Delivery, to: Delivery) -> bool {
    use Delivery::*;
    match from {
        Read => to != Read,
        Delivered => !matches!(to, Delivered | Read),
        Sent => to == Pending,
        Pending | Failed => false,
    }
}

/// The id that an account of a network itself has for the conversation that a
/// bridge to that network calls `remote`.
fn native_id(network: &str, remote: &str) -> String {
    let native = match network {
        // The kind of chat comes first there. Here groups are negative, and
        // channels begin below all of them.
        "telegram" => remote.split_once(':').and_then(|(kind, id)| {
            let id = id.parse::<i64>().ok().filter(|id| (1..1 << 52).contains(id))?;
            match kind {
                "user" => Some(id.to_string()),
                "chat" => Some((-id).to_string()),
                "channel" => Some((-1_000_000_000_000 - id).to_string()),
                _ => None,
            }
        }),
        // It may name one of the devices of a person.
        "whatsapp" => remote.split_once('@').and_then(|(user, server)| {
            let (user, _device) = user.split_once(':')?;
            Some(format!("{user}@{server}"))
        }),
        _ => None,
    };
    native.unwrap_or_else(|| remote.to_string())
}

/// What a message is once its network has told of it again: what only this
/// device knows of it stays, and so does what cannot be undone. `sought`: the
/// network is being asked for the better copy of its file. `unused`: files that
/// the message has no more.
fn merged(stored: &Message, told: Message, keeps: Keeps, sought: bool, unused: &mut Vec<String>) -> Message {
    // An old copy does not bring back what somebody took back.
    if stored.content == Content::Deleted && told.content != Content::Deleted {
        return stored.clone();
    }
    let mut m = told;
    if stored.frozen && !m.frozen && m.content != stored.content {
        let Message { reactions, status, played, starred, pinned, views, replies, .. } = m;
        m = Message { reactions, status, played, starred, pinned, views, replies, ..stored.clone() };
    }
    m.frozen |= stored.frozen;
    m.played |= stored.played;
    if !keeps.stars {
        m.starred = stored.starred;
    }
    if m.order == 0 {
        m.order = stored.order;
    }
    if goes_back(stored.status, m.status) {
        m.status = stored.status;
    }
    // How it is being sent is known here, until it is over.
    if !is_scheduled(&m) {
        let still = match m.status {
            Delivery::Pending => true,
            Delivery::Failed => !is_scheduled(stored),
            _ => false,
        };
        m.send = stored.send.clone().filter(|_| still);
    }
    m.error = if m.status == Delivery::Failed { m.error.or_else(|| stored.error.clone()) } else { None };
    if stored.reply.as_ref().is_some_and(|reply| reply.gone) && !m.reply.as_ref().is_some_and(|reply| reply.gone) {
        m.reply = stored.reply.clone();
    }
    let edited = m.edited;
    if let (Content::Media(new), Content::Media(old)) = (&mut m.content, &stored.content) {
        keep_file(&m.account, new, old, edited, sought, unused);
    }
    m
}

/// Whether a plain copy is one that came after the better one. It is not when
/// the network says that there is no better one any more: it took that one
/// away, looked for it in vain, or knows which file is here. Nor is another
/// picture, or word that there is none.
fn is_late(new: &Media, old: &Media, sought: bool) -> bool {
    let shape = |media: &Media| Some(f64::from(media.width?) / f64::from(media.height.filter(|height| *height > 0)?));
    let alike = match (shape(new), shape(old)) {
        (Some(new), Some(old)) => (new - old).abs() <= 0.02 * new.max(old),
        _ => true,
    };
    let is_copy = new.kind == old.kind && alike && new.state != MediaState::Gone;
    let took_away = old.path.is_none() && old.state == MediaState::Gone;
    let knows = new.path.is_some() && new.path == old.path;
    is_copy && !(took_away || knows || sought)
}

/// Puts into what is told of a file what there is of it here.
fn keep_file(account: &str, new: &mut Media, old: &Media, edited: bool, sought: bool, unused: &mut Vec<String>) {
    if rank(new.quality) == 0 && rank(old.quality) > 0 && is_late(new, old, sought) {
        // What is written under it may still be newer.
        let caption = if edited { new.caption.take() } else { old.caption.clone() };
        *new = Media { caption, ..old.clone() };
        return;
    }
    if rank(new.quality) != rank(old.quality) && new.state == old.state && new.state != MediaState::Declined {
        // What became of one copy says nothing of the other.
        new.state = MediaState::Remote;
    }
    if new.motion_path.is_none() && new.kind == old.kind {
        new.motion_path.clone_from(&old.motion_path);
    }
    let same = (new.kind, new.size, new.quality) == (old.kind, old.size, old.quality);
    match &old.path {
        Some(path) if new.path.as_ref() == Some(path) => {
            // The lesser copy is shown until the better one is here, but only
            // where the two can be told apart.
            if rank(new.quality) > rank(old.quality) && new.size.is_none() && is_download(account, path) {
                unused.extend(new.path.take());
            }
        }
        Some(path) if new.path.is_some() => unused.extend(Some(path.clone()).filter(|path| is_download(account, path))),
        None if new.path.is_some() => {}
        // A file that takes the place of another starts anew, unless what is
        // here is what the user sent.
        Some(path) if !same && is_download(account, path) => unused.push(path.clone()),
        Some(_) if !same && new.kind != old.kind => {}
        path => {
            new.path = path.clone().filter(|path| Path::new(path).is_file());
            if same {
                // Without its file a better copy was taken away, and the plain
                // one may come back.
                let is_gone = rank(old.quality) > 0 && path.as_ref().is_some_and(|path| new.path.is_none() && is_download(account, path));
                new.state = if is_gone { MediaState::Gone } else { old.state };
                if new.thumbnail.is_none() {
                    new.thumbnail.clone_from(&old.thumbnail);
                }
            }
        }
    }
}

/// What the message `kept` is once `gone`, a second copy of it, has given it
/// what only that one has.
fn folded(kept: &Message, gone: &Message) -> Message {
    let mut m = kept.clone();
    if m.content == Content::Deleted {
        return m;
    }
    m.starred |= gone.starred;
    m.played |= gone.played;
    for reaction in &gone.reactions {
        if !m.reactions.iter().any(|known| known.emoji == reaction.emoji) {
            m.reactions.push(reaction.clone());
        }
    }
    if !matches!(gone.status, Delivery::Pending | Delivery::Failed) && goes_back(gone.status, m.status) {
        m.status = gone.status;
    }
    if let (Content::Media(kept), Content::Media(gone)) = (&mut m.content, &gone.content)
        && kept.kind == gone.kind
        && kept.path.is_none()
        && gone.path.is_some()
        && rank(gone.quality) >= rank(kept.quality)
    {
        // The better copy brings what is said of it.
        if rank(gone.quality) > rank(kept.quality) {
            let Media { caption, thumbnail, motion_path, .. } = std::mem::take(kept);
            *kept = Media { caption, thumbnail: thumbnail.or_else(|| gone.thumbnail.clone()), motion_path, ..gone.clone() };
        }
        kept.path.clone_from(&gone.path);
        kept.state = MediaState::Remote;
    }
    m
}

/// Whether a message that seemed not to have been sent is one that its network
/// has. Nothing is guessed: both say the same and answer the same.
fn is_twin(ours: &Message, theirs: &Message) -> bool {
    let same = match (&ours.content, &theirs.content) {
        (Content::Text { body: a }, Content::Text { body: b }) => a.trim() == b.trim(),
        (Content::Media(a), Content::Media(b)) => {
            let size = a.size.is_some() && a.size == b.size;
            let name = a.file_name.is_some() && a.file_name == b.file_name;
            a.kind == b.kind && caption_of(ours) == caption_of(theirs) && (size || name)
        }
        _ => false,
    };
    same && ours.reply_to == theirs.reply_to
}

impl Hub {
    /// Whether a message is another one's, or what only its network can say.
    pub(super) fn keeps(&self, account: &str) -> Keeps {
        let accounts = lock(&self.accounts);
        let can = |name: &str| accounts.iter().any(|e| e.account.id == account && e.can.iter().any(|can| can == name));
        Keeps { tokens: can(cap::SEND_TOKEN), stars: can(cap::MSG_STAR) }
    }

    /// The id a message is stored under that somebody calls `id`.
    pub(super) fn name_of(&self, account: &str, chat: &str, id: &str) -> String {
        lock(&self.store).name_of(account, chat, id).unwrap_or_else(|_| id.to_string())
    }

    /// Stores a message that a network, or the hub, tells of, as far as it is
    /// news, and says what it is. This is the only way in for one that is not
    /// just changed here. `store` is in the middle of a transaction, and
    /// `unused` takes the files that no message has any more.
    pub(super) fn admit(&self, store: &Store, told: Message, from: Origin, keeps: Keeps, unused: &mut Vec<String>) -> Result<Admit> {
        let token = told.replaces.clone();
        let mut told = for_store(&told).into_owned();
        let (account, chat) = (told.account.clone(), told.chat.clone());
        if from == Origin::Backend && told.id.starts_with(LOCAL) {
            if lock(&self.warned).insert(account.clone()) {
                log::warn!("[hub] {account}: a message came with an id that is only given here; it is not stored");
            }
            return Ok(Admit::Refused("local id from a backend"));
        }
        told.id = store.name_of(&account, &chat, &told.id)?;
        if let Some(to) = &told.reply_to
            && told.reply.as_ref().is_none_or(|reply| reply.chat.is_none())
        {
            told.reply_to = Some(store.name_of(&account, &chat, to)?);
        }
        let stored = store.message(&account, &chat, &told.id)?;
        let (ours, how) = match token {
            Some(token) => {
                let token = store.name_of(&account, &chat, &token)?;
                // A network that says it every time says nothing new.
                if token != told.id && told.outgoing {
                    if stored.is_none() && store.is_hidden(&account, &chat, &token)? {
                        // It was taken off this device before it had its id.
                        store.rename_message(&account, &chat, &token, &told.id, now_ms())?;
                        return Ok(Admit::Refused("hidden"));
                    }
                    let named = store.message(&account, &chat, &token)?;
                    let ours = named.clone().filter(gives_way);
                    if ours.is_none() && stored.is_none() {
                        let level = if named.is_some() { log::Level::Info } else { log::Level::Debug };
                        log::log!(level, "[hub] {account}/{chat}: replaces names no pending row ({token}); ignored");
                    }
                    (ours, Settled::ByToken)
                } else {
                    (None, Settled::ByToken)
                }
            }
            None if stored.is_none() && from == Origin::Backend && !keeps.tokens => {
                (self.said_here(store, &told)?, Settled::ByContent(told.id.clone()))
            }
            None => (None, Settled::ByToken),
        };
        if let Some(ours) = ours {
            return self.take_place(store, ours, stored, told, keeps, how, unused);
        }
        if store.is_hidden(&account, &chat, &told.id)? {
            return Ok(Admit::Refused("hidden"));
        }
        let Some(stored) = stored else {
            let cleared = store.cleared_before(&account, &chat)?;
            if from == Origin::Backend && cleared > 0 && told.ts <= cleared {
                return Ok(Admit::Refused("cleared"));
            }
            if from == Origin::Backend && !is_scheduled(&told) {
                told.send = None;
            }
            if from == Origin::Hub && told.status == Delivery::Pending {
                // Whatever the clocks say, what is written now comes last.
                let newest = store.newest_message(&account, &chat)?.map_or(0, |m| m.ts);
                told.ts = told.ts.max(newest + 1);
            }
            store.save_message(&told)?;
            return Ok(Admit::New(told));
        };
        let sought = self.better_is_asked_for(&account, &chat, &stored.id);
        let message = merged(&stored, told, keeps, sought, unused);
        if message == stored {
            return Ok(Admit::Same);
        }
        store.save_message(&message)?;
        Ok(Admit::Changed(message))
    }

    /// Has what a network tells of take the place of `ours`, a message made
    /// here, where it is. `stored`: what is there already under the new id.
    #[allow(clippy::too_many_arguments)]
    fn take_place(
        &self,
        store: &Store,
        ours: Message,
        stored: Option<Message>,
        told: Message,
        keeps: Keeps,
        how: Settled,
        unused: &mut Vec<String>,
    ) -> Result<Admit> {
        let (old, scheduled) = (ours.id.clone(), is_scheduled(&told).then(|| told.send.clone()).flatten());
        store.rename_message(&told.account, &told.chat, &old, &told.id, now_ms())?;
        let mut message = match &stored {
            Some(stored) => merged(stored, told, keeps, false, unused),
            None => told,
        };
        message.starred |= ours.starred;
        message.error = message.error.take().filter(|_| message.status == Delivery::Failed);
        message.send = scheduled;
        if message.reply.is_none() && message.reply_to == ours.reply_to {
            message.reply = ours.reply;
        }
        // Its file is here, wherever it was sent from.
        if let (Content::Media(told), Content::Media(ours)) = (&mut message.content, ours.content)
            && told.kind == ours.kind
        {
            told.path = told.path.take().or(ours.path);
            told.thumbnail = told.thumbnail.take().or(ours.thumbnail);
            told.motion_path = told.motion_path.take().or(ours.motion_path);
        }
        store.save_message(&message)?;
        Ok(Admit::Renamed { message, old, how })
    }

    /// The message made here that `told`, which nobody named, is by what it
    /// says: one that was handed over, or that seemed to fail not long ago.
    /// Only for a network that has no way of saying which one it was.
    fn said_here(&self, store: &Store, told: &Message) -> Result<Option<Message>> {
        if !told.outgoing || told.id.starts_with(LOCAL) {
            return Ok(None);
        }
        // There seldom is any, and then nothing else has to be looked at.
        let unsent = store.unsent(&told.account, &told.chat)?;
        if unsent.is_empty() {
            return Ok(None);
        }
        let sends = lock(&self.sends);
        let on_its_way = |m: &&Message| m.status == Delivery::Pending && sends.leaving.get(&which(m)).is_some_and(|l| l.handed);
        let failed = |m: &&Message| {
            m.status == Delivery::Failed && sends.failed.get(&which(m)).is_some_and(|at| at.elapsed() < FAILED_ECHO)
        };
        let ours = unsent.iter().filter(|m| is_unsent(m));
        let ours = ours.clone().filter(on_its_way).chain(ours.filter(failed));
        let ours = ours.filter(|m| told.ts >= m.ts - CLOCKS && m.reply_to == told.reply_to).find(|m| says_the_same(m, told));
        if ours.is_some() {
            log::info!("[hub] {}/{}: matched an echo by content; the backend lost its token", told.account, told.chat);
        }
        Ok(ours.cloned())
    }

    /// The message that everybody is to be told of now that it is stored, if
    /// there is anything to tell: with `Message::replaces` when it has taken
    /// the place of another.
    pub(super) fn admitted(&self, admitted: Admit) -> Option<Message> {
        match admitted {
            Admit::New(message) | Admit::Changed(message) => Some(message),
            Admit::Renamed { message, old, how } => {
                let key = (message.account.clone(), old.clone());
                let mut sends = lock(&self.sends);
                sends.failed.remove(&key);
                if let Some(leaving) = sends.leaving.get_mut(&key) {
                    leaving.settled = Some(how);
                }
                Some(Message { replaces: Some(old), ..message })
            }
            Admit::Same => None,
            Admit::Refused(why) => {
                log::debug!("[hub] a message was not stored: {why}");
                None
            }
        }
    }

    /// Deletes files that a message had, unless another one still shows them.
    pub(super) fn drop_unused(&self, files: Vec<String>) {
        if files.is_empty() {
            return;
        }
        let hub = self.arc();
        self.transfers.spawn(async move {
            if let Err(e) = hub.delete_files(move |hub, roots| storage::drop_unshown(&hub.store, roots, &files)).await {
                log::error!("[hub] deleting a file that was replaced: {e:#}");
            }
        });
    }

    /// Takes a message off this device and tells everybody. `for_good`: it does
    /// not come back when its network tells of it again.
    pub(super) fn take_away(&self, account: &str, chat: &str, id: &str, for_good: bool) {
        self.drop_transfer(account, chat, id);
        let gone = lock(&self.store).together(|store| {
            store.delete_message(account, chat, id)?;
            if for_good { store.hide(account, chat, id, now_ms()) } else { Ok(()) }
        });
        if let Err(e) = gone {
            log::error!("[hub] deleting message: {e:#}");
        }
        self.emit(Event::MessageRemoved { account: account.into(), chat: chat.into(), message: id.into() });
        self.refresh_preview(account, chat);
    }

    /// A message that was taken off this device while it was on its way has its
    /// id now: under that one it does not come back either.
    pub(super) fn stays_away(&self, message: &Message, id: &str) {
        let (account, chat) = (&message.account, &message.chat);
        let came = lock(&self.store).together(|store| {
            if !store.is_hidden(account, chat, &message.id)? {
                return Ok(None);
            }
            let id = store.name_of(account, chat, id)?;
            let came = store.message(account, chat, &id)?.is_some();
            store.rename_message(account, chat, &message.id, &id, now_ms())?;
            Ok(came.then_some(id))
        });
        match came {
            // Told of meanwhile, without a word of which one it was.
            Ok(Some(id)) => self.take_away(account, chat, &id, true),
            Ok(None) => {}
            Err(e) => log::error!("[hub] remembering a message that was deleted: {e:#}"),
        }
    }

    /// Makes one message of two rows, `kept` and `gone`, or only gives `gone`
    /// the id of the other when that one is not here. Returns what `kept` is
    /// when that changed it.
    fn join(store: &Store, kept: &Message, gone: &Message, why: &str) -> Result<Option<Message>> {
        let whole = folded(kept, gone);
        // A text that somebody took back does not stay readable there.
        if ![&kept.content, &gone.content].contains(&&Content::Deleted) {
            store.keep_aside(gone, &kept.id, why, now_ms())?;
        }
        store.rename_message(&gone.account, &gone.chat, &gone.id, &kept.id, now_ms())?;
        if whole == *kept {
            return Ok(None);
        }
        store.save_message(&whole)?;
        Ok(Some(whole))
    }

    /// `alias` is another name of the message `id` from now on. What is stored
    /// under both is one message, and nobody is notified of it.
    pub(super) fn fold(&self, account: &str, chat: &str, alias: &str, id: &str) {
        let (found, kept, away) = {
            let store = lock(&self.store);
            let id = store.name_of(account, chat, id).unwrap_or_else(|_| id.to_string());
            let found = store.message(account, chat, alias).ok().flatten();
            if alias == id || (alias.starts_with(LOCAL) && found.is_none()) {
                log::debug!("[hub] {account}/{chat}: {alias} is no other name of {id}");
                return;
            }
            let kept = store.message(account, chat, &id).ok().flatten();
            let away = kept.is_none() && store.is_hidden(account, chat, &id).unwrap_or(false);
            (found, kept, away)
        };
        if let Some(ours) = found.as_ref().filter(|m| is_unsent(m)) {
            // It has arrived after all.
            let sent = || Message { status: Delivery::Sent, error: None, send: None, ..ours.clone() };
            let told = Message { id: id.into(), replaces: Some(alias.into()), ..kept.unwrap_or_else(sent) };
            self.upsert_one(account, false, Origin::Hub, |_| Some(told));
            return;
        }
        if found.is_some() && away {
            // What was taken off this device goes under each of its names.
            self.take_away(account, chat, alias, false);
        }
        let hidden = self.is_provisional(account);
        self.drop_transfer(account, chat, alias);
        let store = lock(&self.store);
        let outcome = store.together(|store| {
            // As they are now.
            let id = store.name_of(account, chat, id)?;
            let gone = store.message(account, chat, alias)?;
            let kept = store.message(account, chat, &id)?;
            let (Some(gone), Some(kept)) = (&gone, &kept) else {
                let renamed = store.rename_message(account, chat, alias, &id, now_ms())?;
                let moved = store.message(account, chat, &id)?.filter(|_| renamed == Renamed::Moved);
                return Ok((moved.map(|m| Message { replaces: Some(alias.into()), ..m }), renamed != Renamed::Missing));
            };
            Ok((Self::join(store, kept, gone, "alias")?, true))
        });
        let (changed, removed) = outcome.unwrap_or_else(|e| {
            log::error!("[hub] {account}/{chat}: giving a message another name: {e:#}");
            (None, false)
        });
        if !removed {
            return;
        }
        let line = Self::follow_newest(&store, account, chat);
        if hidden {
            return;
        }
        if let Some(message) = changed {
            self.emit(Event::Messages { account: account.into(), chat: chat.into(), messages: vec![message] });
        }
        self.emit(Event::MessageRemoved { account: account.into(), chat: chat.into(), message: alias.into() });
        if let Some(chat) = line {
            self.emit(Event::Chat { chat });
        }
    }

    /// Says that the chat `old`, which is stored, goes on in `new`. What its
    /// backend says next of it, `Host::rename_chat`, does that; when nothing
    /// comes the ids of its messages are the same in both.
    pub(super) fn rename_soon(&self, account: &str, old: &str, new: &str) {
        let pair = (account.to_string(), old.to_string(), new.to_string());
        if !lock(&self.renames).insert(pair.clone()) {
            return;
        }
        let hub = self.arc();
        self.transfers.spawn(async move {
            tokio::time::sleep(RENAME_PATIENCE).await;
            if lock(&hub.renames).contains(&pair) {
                hub.rename(&pair.0, &pair.1, &pair.2, None);
            }
        });
    }

    /// The chat `old` is `new` from now on, with its messages, what was set for
    /// it, what waits there to be sent, and whoever is looking at it.
    pub(super) fn rename(&self, account: &str, old: &str, new: &str, prefix: Option<&str>) {
        lock(&self.renames).remove(&(account.to_string(), old.to_string(), new.to_string()));
        if old == new {
            return;
        }
        // They come again when they are shown there.
        self.drop_downloads_of_chat(account, old);
        let hidden = self.is_provisional(account);
        let (chat, looks, draft) = {
            let store = lock(&self.store);
            let drafted = store.chat(account, new).ok().flatten().and_then(|c| c.draft);
            let moved = store.rename_chat(account, old, new, prefix).unwrap_or_else(|e| {
                log::error!("[hub] {account}: moving the chat {old} to {new}: {e:#}");
                None
            });
            let Some(moved) = moved else { return };
            log::info!("[hub] {account}: the chat {old} goes on in {new}");
            self.move_sends(account, old, new, prefix);
            self.move_uploads(account, old, new);
            let is_untold = lock(&self.drafts).remove(&(account.to_string(), old.to_string())).is_some();
            let draft = is_untold || (moved.draft.is_some() && moved.draft != drafted);
            let looks = {
                let mut focus = lock(&self.focus);
                let looks = focus.as_ref().is_some_and(|(a, c)| a == account && c == old);
                if looks {
                    *focus = Some((account.to_string(), new.to_string()));
                }
                looks
            };
            let chat = Self::follow_newest(&store, account, new).unwrap_or(moved);
            if !hidden {
                let of = || (account.to_string(), old.to_string());
                let ((account, old), chat) = (of(), chat.clone());
                self.emit(Event::ChatRenamed { account, old, chat: chat.clone() });
                // For whoever does not know that event.
                self.emit(Event::Chat { chat: Chat { replaces: Some(of().1), ..chat } });
                let (account, chat) = of();
                self.emit(Event::ChatRemoved { account, chat });
            }
            (chat, looks, draft)
        };
        self.withdraw(account, old);
        if draft && self.account(account).is_some_and(|about| rules::may(&about, &chat, cap::CHAT_DRAFT)) {
            self.draft_moved(account, new);
        }
        if looks && let Ok(backend) = self.backend(account) {
            let new = new.to_string();
            self.transfers.spawn(async move { backend.watch(Some(&new)).await });
        }
    }

    /// Has what waits to be sent to `old` leave for `new`, in its order and
    /// behind what waits there.
    fn move_sends(&self, account: &str, old: &str, new: &str, prefix: Option<&str>) {
        let line = |chat: &str| (account.to_string(), chat.to_string());
        let number = self.next_local.fetch_add(1, Ordering::Relaxed);
        let (gate, behind) = watch::channel(false);
        let mut lines = lock(&self.sending);
        let (last, ahead) = (lines.remove(&line(old)), lines.remove(&line(new)));
        for (_, leaving) in lock(&self.sends).leaving.iter_mut().filter(|((of, _), leaving)| of == account && leaving.chat == old) {
            leaving.chat = new.to_string();
            if !leaving.handed {
                leaving.behind.extend(ahead.is_some().then(|| behind.clone()));
            } else if let Some(prefix) = prefix {
                leaving.prefix = Some(format!("{prefix}{}", leaving.prefix.take().unwrap_or_default()));
            }
        }
        if last.is_none() && ahead.is_none() {
            return;
        }
        // What is written there from now on comes after both.
        let (done, finished) = oneshot::channel::<()>();
        lines.insert(line(new), (number, finished));
        let (hub, line) = (self.arc(), line(new));
        self.transfers.spawn(async move {
            if let Some((_, ahead)) = ahead {
                let _ = ahead.await;
            }
            let _ = gate.send(true);
            if let Some((_, last)) = last {
                let _ = last.await;
            }
            drop(done);
            let mut lines = lock(&hub.sending);
            if lines.get(&line).is_some_and(|(last, _)| *last == number) {
                lines.remove(&line);
            }
        });
    }

    /// Waits until those are through that were ahead of a message in the chat
    /// it was moved to.
    pub(super) async fn after_those_ahead(&self, message: &Which) {
        loop {
            let ahead = lock(&self.sends).leaving.get_mut(message).and_then(|leaving| leaving.behind.pop());
            let Some(mut ahead) = ahead else { return };
            let _ = ahead.wait_for(|through| *through).await;
        }
    }

    /// Notes that a network is about to be given a message. Returns the chat it
    /// goes to and what it answers. Nothing, when it was taken back.
    pub(super) fn hand(&self, message: &Which) -> Option<(String, Option<String>)> {
        let store = lock(&self.store);
        let chat = lock(&self.sends).hand(message)?;
        let of = |id: &str| store.message(&message.0, &chat, id).ok().flatten();
        // The network cannot be told of an answer to what it does not have, or
        // has in a chat that is over.
        let answers = |to: &String| !to.starts_with(LOCAL) && !of(to).is_some_and(|m| m.frozen);
        let reply_to = of(&message.1).and_then(|m| m.reply_to).filter(answers);
        Some((chat, reply_to))
    }

    /// Whether the conversation of a chat, which comes over a bridge, is here
    /// through an account of its own network too: that one tells of it.
    pub(super) fn is_mirrored(&self, chat: &Chat) -> bool {
        let Some(mirror) = &chat.mirror else { return false };
        let native: Vec<String> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.id != chat.account && e.account.state == AccountState::Online)
            .filter(|e| e.account.protocol.as_str() == mirror.network)
            .map(|e| e.account.id.clone())
            .collect();
        let id = native_id(&mirror.network, &mirror.remote);
        let store = lock(&self.store);
        native.iter().any(|account| matches!(store.chat(account, &id), Ok(Some(_))))
    }

    /// Withdraws the notification of a chat, and the one that is being got
    /// ready.
    pub(crate) fn withdraw(&self, account: &str, chat: &str) {
        lock(&self.albums).retain(|(of, into, _, _), _| of != account || into != chat);
        self.note(Note::Clear { account: account.to_string(), chat: chat.to_string() });
    }

    /// Keeps a part of an album that notifies until the others are here.
    pub(super) fn gather(&self, part: &Message) {
        let of = (part.account.clone(), part.chat.clone(), part.sender.clone(), part.album.clone().unwrap_or_default());
        let now = Instant::now();
        let mut albums = lock(&self.albums);
        let is_first = !albums.contains_key(&of);
        let gathering = albums.entry(of.clone()).or_insert(Gathering { parts: Vec::new(), last: now, untold: None, raised: false });
        gathering.parts.push(part.clone());
        gathering.last = now;
        gathering.untold.get_or_insert(now);
        if is_first {
            self.transfers.spawn(self.arc().tell_of_album(of));
        }
    }

    async fn tell_of_album(self: Arc<Hub>, of: OfAlbum) {
        loop {
            let (due, parts) = {
                let mut albums = lock(&self.albums);
                let Some(gathering) = albums.get_mut(&of) else { return };
                let due = match gathering.untold {
                    Some(since) => (gathering.last + ALBUM_PAUSE).min(since + ALBUM),
                    None => gathering.last + ALBUM,
                };
                if due > Instant::now() {
                    (due, None)
                } else if gathering.untold.take().is_some() {
                    (due, Some((gathering.parts.clone(), gathering.raised)))
                } else {
                    albums.remove(&of);
                    return;
                }
            };
            let Some((parts, raised)) = parts else {
                // Another part may come before that.
                tokio::time::sleep_until(due.min(Instant::now() + ALBUM_PAUSE).into()).await;
                continue;
            };
            if self.raise_album(&parts, !raised)
                && let Some(gathering) = lock(&self.albums).get_mut(&of)
            {
                gathering.raised = true;
            }
        }
    }

    /// Notifies once of the parts of an album that are here.
    fn raise_album(&self, parts: &[Message], first: bool) -> bool {
        // Some may be gone by now.
        let parts: Vec<Message> = parts
            .iter()
            .filter_map(|part| self.get_message(&part.account, &part.chat, &part.id))
            .filter(|part| part.content != Content::Deleted)
            .collect();
        let Some(chat) = parts.first().and_then(|part| self.get_chat(&part.account, &part.chat)) else { return false };
        let text = match parts.iter().find(|part| caption_of(part).is_some()) {
            Some(part) => part.content.preview(),
            None if parts.len() > 1 => format!("{} (+{})", parts[0].content.preview(), parts.len() - 1),
            None => parts[0].content.preview(),
        };
        // Any of them may be what makes it notify: the one that mentions me.
        parts.iter().any(|part| self.raise(part, &chat, text.clone(), first))
    }

    /// Puts right what earlier versions stored twice, once.
    pub(super) fn repair_once(&self) {
        let done = lock(&self.store).meta(REPAIRED);
        match done {
            Ok(Some(_)) => {}
            Ok(None) => {
                let folded = self.repair();
                log::info!("[hub] repair: {folded} rows were second copies");
            }
            Err(e) => log::error!("[hub] reading what was put right: {e:#}"),
        }
    }

    /// Folds the messages that seemed not to have been sent and are there as
    /// the network has them too, and those that are stored under another name
    /// of one that is stored. Returns how many.
    pub(super) fn repair(&self) -> usize {
        let store = lock(&self.store);
        let work = |store: &Store| -> Result<usize> {
            let (mut count, mut taken) = (0, HashSet::new());
            let mut chats = HashSet::new();
            let mut fold = |ours: &Message, kept: &Message, why: &str| -> Result<()> {
                Self::join(store, kept, ours, why)?;
                log::info!("[hub] repair: {}/{}: {} folded into {} ({why})", ours.account, ours.chat, ours.id, kept.id);
                chats.insert((ours.account.clone(), ours.chat.clone()));
                count += 1;
                Ok(())
            };
            for ours in store.all_unsent()?.iter().filter(|m| is_unsent(m)) {
                let near = store.between(&ours.account, &ours.chat, ours.ts, ours.ts.saturating_add(LATE))?;
                let of = |m: &Message| (m.account.clone(), m.chat.clone(), m.id.clone());
                let twin = near.iter().find(|m| m.outgoing && !m.id.starts_with(LOCAL) && !taken.contains(&of(m)) && is_twin(ours, m));
                if let Some(twin) = twin {
                    fold(ours, twin, "delivered")?;
                    taken.insert(of(twin));
                }
            }
            for (second, id) in store.stored_twice()? {
                if let Some(kept) = store.message(&second.account, &second.chat, &id)? {
                    fold(&second, &kept, "alias")?;
                }
            }
            for (account, chat) in &chats {
                Self::follow_newest(store, account, chat);
            }
            store.set_meta(REPAIRED, &now_ms().to_string())?;
            Ok(count)
        };
        store.together(work).unwrap_or_else(|e| {
            log::error!("[hub] repair: {e:#}");
            0
        })
    }

    /// Forgets what nobody asks for any more: once at the start, and then every
    /// day. The clock of a timer stands still while the device sleeps.
    pub(super) async fn keep_house(self: Arc<Self>) {
        let mut last = 0;
        loop {
            let now = now_ms();
            if (now - last).abs() >= DAY {
                self.forget_old(now);
                last = now;
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    fn forget_old(&self, now: Timestamp) {
        let store = lock(&self.store);
        let work = || -> Result<()> {
            store.drop_local_aliases(now - DAY)?;
            store.drop_repaired(now - MONTH)?;
            store.drop_old_copy(now)
        };
        if let Err(e) = work() {
            log::error!("[hub] forgetting what is old: {e:#}");
        }
    }
}

// See the tests of the hub about the lock.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::super::tests::{
        Fake, all_sent, echo, hub, hub_and_notes, kept, link, message, row, set_state, text, told, told_chats,
        told_messages, until, waiting_hub,
    };
    use super::*;
    use crate::stickers::tests::{ENV, Folder};

    fn chat(id: &str) -> Chat {
        Chat { account: "demo-1".into(), id: id.into(), name: "Ana".into(), ..Default::default() }
    }

    fn list(caps: &[&str]) -> Vec<String> {
        caps.iter().map(|name| name.to_string()).collect()
    }

    /// A hub with an account of which only that is known.
    fn with(name: &str, caps: &[&str]) -> (Arc<Hub>, Arc<Fake>, Folder) {
        let (hub, dir) = hub(name);
        let fake = Arc::new(Fake::that_waits());
        *lock(&fake.caps) = list(caps);
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        (hub, fake, dir)
    }

    fn there(hub: &Hub, id: &str) -> Message {
        row(hub, "c", id).unwrap_or_else(|| panic!("no {id}"))
    }

    fn photo(quality: MediaQuality, size: u64, caption: Option<&str>) -> Media {
        let caption = caption.map(str::to_string);
        Media { kind: MediaKind::Image, quality, size: Some(size), caption, ..Default::default() }
    }

    /// The picture of a stored message.
    fn picture(hub: &Hub, id: &str) -> Media {
        match there(hub, id).content {
            Content::Media(media) => media,
            other => panic!("{other:?}"),
        }
    }

    /// A downloaded file.
    fn download(hub: &Hub, name: &str) -> String {
        let folder = hub.media_dir("demo-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), b"picture").unwrap();
        folder.join(name).to_string_lossy().into_owned()
    }

    /// The bodies of the notifications so far, those that make no sound in
    /// brackets, and the chats whose notification was withdrawn.
    fn raised(notes: &mut mpsc::UnboundedReceiver<Note>) -> Vec<String> {
        let all = std::iter::from_fn(|| notes.try_recv().ok());
        all.filter_map(|note| match note {
            Note::Message { body, sound: true, .. } => Some(body),
            Note::Message { body, .. } => Some(format!("[{body}]")),
            Note::Clear { chat, .. } => Some(format!("no {chat}")),
            _ => None,
        })
        .collect()
    }

    fn copies(hub: &Hub) -> Vec<(String, String, String)> {
        lock(&hub.store).kept_aside("demo-1").unwrap()
    }

    #[tokio::test]
    async fn next_send_is_not_erased_by_a_silent_upsert() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("slow-mode", &[]);
        let limits = |slow_mode, next_send| Some(ChatLimits { slow_mode, next_send, ..Default::default() });
        let next = || hub.get_chat("demo-1", "c").unwrap().limits.unwrap().next_send;
        let soon = now_ms() + 60_000;
        hub.upsert_chat(Chat { limits: limits(Some(60), Some(soon)), ..chat("c") });
        hub.upsert_chat(Chat { limits: limits(Some(60), None), name: "Anna".into(), ..chat("c") });
        assert_eq!(next(), Some(soon));
        // What the network says is what holds.
        hub.upsert_chat(Chat { limits: limits(Some(60), Some(soon + 1)), ..chat("c") });
        assert_eq!(next(), Some(soon + 1));
        hub.upsert_chat(Chat { limits: limits(None, None), ..chat("c") });
        assert_eq!(next(), None);
        // One that is over is not kept.
        hub.upsert_chat(Chat { limits: limits(Some(60), Some(5)), ..chat("c") });
        hub.upsert_chat(Chat { limits: limits(Some(60), None), ..chat("c") });
        assert_eq!(next(), None);
    }

    #[tokio::test]
    async fn a_chat_keeps_what_is_only_known_here() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("own-of-chat", &[]);
        let ours = Chat { transcribe: true, scheduled: 2, locked: true, mentions: 3, unread: 4, ..chat("c") };
        lock(&hub.store).save_chat(&ours).unwrap();
        let now = || hub.get_chat("demo-1", "c").unwrap();
        hub.upsert_chat(Chat { unread: 4, ..chat("c") });
        assert_eq!(now(), ours);
        // Nobody is mentioned in what was read.
        hub.upsert_chat(chat("c"));
        assert_eq!((now().unread, now().mentions, now().locked), (0, 0, true));
        // A network that keeps the lock itself says whether there is one.
        hub.upsert_chat(Chat { caps: Some(list(&[cap::CHAT_LOCK])), ..chat("c") });
        assert!(!now().locked);
    }

    #[tokio::test]
    async fn joining_again_shows_the_history() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("joined-again", &[]);
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        hub.empty("demo-1", "c", 1000, false).unwrap();
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        assert!(kept(&hub, "c").is_empty());
        hub.upsert_chat(Chat { membership: Membership::Left, ..chat("c") });
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        assert!(kept(&hub, "c").is_empty());
        hub.upsert_chat(chat("c"));
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        assert_eq!(kept(&hub, "c"), ["m1"]);
    }

    #[tokio::test]
    async fn a_history_sync_alone_does_not() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("history-again", &[]);
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        hub.empty("demo-1", "c", 1000, false).unwrap();
        hub.upsert_chat(Chat { name: "Another".into(), unread: 1, ..chat("c") });
        hub.upsert_messages(vec![message("m0", 500, text("before")), message("m1", 1000, text("hello"))]);
        assert!(kept(&hub, "c").is_empty());
        hub.upsert_messages(vec![message("m1", 1000, text("hello")), message("m2", 1001, text("news"))]);
        assert_eq!(kept(&hub, "c"), ["m2"]);
    }

    #[tokio::test]
    async fn equal_upsert_is_silent() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("equal");
        link(&hub, "demo-1", Protocol::Demo, None);
        let first = Message { actions: list(&["reply"]), edit_until: Some(5), ..message("m1", 1000, text("hello")) };
        hub.upsert_message(first.clone(), true);
        assert_eq!(raised(&mut notes), ["hello"]);
        let mut events = hub.subscribe();
        hub.upsert_message(first.clone(), true);
        hub.upsert_messages(vec![first.clone(), Message { actions: Vec::new(), ..first.clone() }]);
        // Nor does a network that says every time which one it was.
        hub.upsert_message(Message { outgoing: true, replaces: Some("m2".into()), ..message("m2", 2000, text("mine")) }, false);
        told_messages(&mut events);
        hub.upsert_message(Message { outgoing: true, replaces: Some("m2".into()), ..message("m2", 2000, text("mine")) }, false);
        assert!(events.try_recv().is_err() && raised(&mut notes).is_empty());
    }

    #[tokio::test]
    async fn pending_row_never_sorts_above_last_message() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("clocks");
        // The clock of the network is ahead of this one.
        let ahead = now_ms() + 90_000;
        hub.upsert_message(Message { chat: "ana".into(), ..message("m1", ahead, text("hello")) }, false);
        let sent = hub.send("demo-1", "ana", text("hi"), None).unwrap();
        assert_eq!((sent.ts, kept(&hub, "ana")), (ahead + 1, vec!["m1".to_string(), sent.id.clone()]));
        assert_eq!(row(&hub, "ana", &sent.id).unwrap(), sent);
        assert_eq!(hub.get_chat("demo-1", "ana").unwrap().preview, "hi");
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        fake.answer(&sent.id, Ok("m2".into()));
        all_sent(&hub).await;
        assert_eq!(kept(&hub, "ana"), ["m1", "m2"]);
    }

    #[tokio::test]
    async fn a_backend_cannot_write_a_local_id() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("local-id", &[]);
        let mut events = hub.subscribe();
        hub.upsert_message(message("local-5-1", 1000, text("hello")), true);
        hub.upsert_messages(vec![message("local-5-2", 1000, text("hello")), message("m1", 1000, text("hi"))]);
        assert_eq!((kept(&hub, "c"), told_messages(&mut events)), (vec!["m1".to_string()], vec!["m1".to_string()]));
        assert!(lock(&hub.warned).contains("demo-1"));
    }

    #[tokio::test]
    async fn a_hidden_message_does_not_come_back() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("hidden");
        hub.upsert_messages(vec![message("m1", 1000, text("one")), message("m2", 2000, text("two"))]);
        hub.delete_message("demo-1", "c", "m2", false).await.unwrap();
        let mut events = hub.subscribe();
        hub.upsert_message(message("m2", 2000, text("two")), true);
        hub.upsert_messages(vec![message("m2", 2000, text("two")), message("m1", 1000, text("one"))]);
        assert!(events.try_recv().is_err() && kept(&hub, "c") == ["m1"]);

        // One that was already on its way, whenever its network tells of it.
        for told_first in [true, false] {
            let id = format!("mine-{told_first}");
            let sent = hub.send("demo-1", "ana", text("sorry"), None).unwrap();
            until("the text", || fake.sending() == [sent.id.clone()]).await;
            hub.delete_message("demo-1", "ana", &sent.id, false).await.unwrap();
            let told = || hub.upsert_message(echo("ana", &id, text("sorry"), told_first.then_some(&sent)), false);
            if told_first {
                told();
            }
            fake.answer(&sent.id, Ok(id.clone()));
            all_sent(&hub).await;
            told();
            assert!(kept(&hub, "ana").is_empty(), "{told_first}");
        }
        // Nor one that nobody said which it was, before it had its id.
        let sent = hub.send("demo-1", "ana", text("again"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        hub.delete_message("demo-1", "ana", &sent.id, false).await.unwrap();
        hub.upsert_message(echo("ana", "nameless", text("again"), None), false);
        assert_eq!(kept(&hub, "ana"), ["nameless"]);
        fake.answer(&sent.id, Ok("nameless".into()));
        all_sent(&hub).await;
        assert!(kept(&hub, "ana").is_empty());

        // One that failed never was anywhere else.
        let sent = hub.send("demo-1", "ana", text("no"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        fake.answer(&sent.id, Err(anyhow!("no")));
        all_sent(&hub).await;
        hub.delete_message("demo-1", "ana", &sent.id, false).await.unwrap();
        assert!(!lock(&hub.store).is_hidden("demo-1", "ana", &sent.id).unwrap());
    }

    #[tokio::test]
    async fn a_cleared_chat_keeps_only_newer_messages() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("cleared", &[]);
        hub.upsert_messages(vec![message("m1", 1000, text("one")), message("m2", 2000, text("two"))]);
        hub.empty("demo-1", "c", 2000, false).unwrap();
        let mut events = hub.subscribe();
        hub.upsert_messages((1..4).map(|n| message(&format!("m{n}"), n * 1000, text("again"))).collect());
        assert_eq!((kept(&hub, "c"), told_messages(&mut events)), (vec!["m3".to_string()], vec!["m3".to_string()]));
    }

    #[tokio::test]
    async fn a_frozen_row_keeps_its_content_and_takes_reactions() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("frozen", &[]);
        hub.upsert_message(Message { frozen: true, ..message("m1", 1000, text("as it was")) }, false);
        let reactions = vec![Reaction { emoji: "+".into(), count: 1, ..Default::default() }];
        let later = Message { reactions: reactions.clone(), views: Some(7), pinned: true, edited: true, ..message("m1", 3000, text("other")) };
        hub.upsert_message(later, false);
        let m = there(&hub, "m1");
        assert_eq!((m.content, m.ts, m.edited, m.frozen), (text("as it was"), 1000, false, true));
        assert_eq!((m.reactions, m.views, m.pinned), (reactions, Some(7), true));
        // Only one that is as final says something else.
        hub.upsert_message(Message { frozen: true, ..message("m1", 1000, text("carried over")) }, false);
        assert_eq!(there(&hub, "m1").content, text("carried over"));
    }

    #[tokio::test]
    async fn a_late_standard_copy_does_not_replace_hd() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("late-copy", &[]);
        let path = download(&hub, "hd.jpg");
        let hd = Media { path: Some(path.clone()), ..photo(MediaQuality::Hd, 9000, Some("the sea")) };
        hub.upsert_message(message("m1", 1000, Content::Media(hd.clone())), false);
        let mut events = hub.subscribe();
        let plain = || Content::Media(photo(MediaQuality::Standard, 500, Some("a lake")));
        hub.upsert_message(message("m1", 1000, plain()), false);
        assert!(events.try_recv().is_err() && picture(&hub, "m1") == hd);
        // What somebody wrote under it anew is taken.
        hub.upsert_message(Message { edited: true, ..message("m1", 1000, plain()) }, false);
        assert_eq!(picture(&hub, "m1"), Media { caption: Some("a lake".into()), ..hd });
        assert!(std::path::Path::new(&path).is_file());
    }

    #[tokio::test]
    async fn a_better_copy_that_is_taken_away_leaves_the_plain_one() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("taken-away", &[]);
        let path = download(&hub, "hd.jpg");
        let hd = |path: Option<&String>| Media { path: path.cloned(), ..photo(MediaQuality::Hd, 7, Some("the sea")) };
        let tell = |media: Media| hub.upsert_message(message("m1", 1000, Content::Media(media)), false);
        tell(hd(Some(&path)));
        let mut events = hub.subscribe();
        // Told of again without its path, it is still here.
        tell(hd(None));
        assert!(events.try_recv().is_err() && picture(&hub, "m1").path.as_ref() == Some(&path));
        // Who sent it takes it back: its file goes, and then the message is
        // told of as it was before.
        std::fs::remove_file(&path).unwrap();
        tell(hd(None));
        assert_eq!((told_messages(&mut events), picture(&hub, "m1").path), (vec!["m1".to_string()], None));
        let plain = |path: Option<&String>| Media { path: path.cloned(), ..photo(MediaQuality::Standard, 5, Some("the sea")) };
        tell(Media { state: picture(&hub, "m1").state, ..plain(None) });
        assert_eq!((told_messages(&mut events), picture(&hub, "m1")), (vec!["m1".to_string()], plain(None)));

        // While the plain file is still the one here, it says so.
        let small = download(&hub, "plain.jpg");
        tell(plain(Some(&small)));
        tell(hd(Some(&small)));
        assert_eq!((picture(&hub, "m1").quality, picture(&hub, "m1").path.as_ref()), (MediaQuality::Hd, Some(&small)));
        tell(plain(Some(&small)));
        assert_eq!(picture(&hub, "m1"), plain(Some(&small)));

        // One that is only late does not: nobody took anything away.
        tell(hd(None));
        assert_eq!(picture(&hub, "m1").path, None);
        tell(plain(None));
        assert_eq!(picture(&hub, "m1"), hd(None));
    }

    #[tokio::test]
    async fn another_picture_is_no_late_copy() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("another-picture", &[]);
        let sides = |media: Media, width, height| Media { width: Some(width), height: Some(height), ..media };
        let hd = sides(photo(MediaQuality::Hd, 9000, None), 4000, 3000);
        let tell = |media: &Media| hub.upsert_message(Message { edited: true, ..message("m1", 1000, Content::Media(media.clone())) }, false);
        let small = sides(photo(MediaQuality::Standard, 500, None), 1000, 751);
        tell(&hd);
        tell(&small);
        assert_eq!(picture(&hub, "m1"), hd);
        let gone = Media { state: MediaState::Gone, ..photo(MediaQuality::Standard, 1, None) };
        for other in [sides(small.clone(), 600, 800), Media { kind: MediaKind::Video, ..small.clone() }, gone] {
            tell(&hd);
            tell(&other);
            assert_eq!(picture(&hub, "m1"), other);
        }
    }

    #[tokio::test]
    async fn hd_replaces_standard_and_drops_its_file() {
        let _guard = lock(&ENV);
        let (hub, _fake, dir) = with("better-copy", &[]);
        let (path, shared) = (download(&hub, "plain.jpg"), download(&hub, "shared.jpg"));
        let own = dir.join("own.jpg");
        std::fs::write(&own, b"mine").unwrap();
        let own = own.to_string_lossy().into_owned();
        let plain = |path: &str| Content::Media(Media { path: Some(path.into()), ..photo(MediaQuality::Standard, 500, None) });
        hub.upsert_message(message("m1", 1000, plain(&path)), false);
        hub.upsert_message(message("m2", 2000, plain(&shared)), false);
        hub.upsert_message(message("m3", 3000, plain(&shared)), false);
        hub.upsert_message(Message { outgoing: true, ..message("m4", 4000, plain(&own)) }, false);
        let mut events = hub.subscribe();
        for id in ["m1", "m2", "m4"] {
            let there = there(&hub, id);
            hub.upsert_message(Message { content: Content::Media(photo(MediaQuality::Hd, 9000, None)), ..there }, true);
        }
        assert_eq!(told_messages(&mut events), ["m1", "m2", "m4"]);
        assert_eq!((picture(&hub, "m1").path, picture(&hub, "m1").quality), (None, MediaQuality::Hd));
        until("the file to go", || !std::path::Path::new(&path).exists()).await;
        // Not one that another message shows, and never one of the user.
        assert!(std::path::Path::new(&shared).is_file() && std::path::Path::new(&own).is_file());
        assert_eq!((picture(&hub, "m2").path, picture(&hub, "m3").path), (None, Some(shared)));
        assert_eq!(picture(&hub, "m4").path, Some(own));
    }

    #[tokio::test]
    async fn a_deleted_message_stays_deleted() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("deleted", &[]);
        hub.upsert_message(message("m1", 1000, text("oh no")), false);
        hub.upsert_message(message("m1", 1000, Content::Deleted), false);
        let mut events = hub.subscribe();
        hub.upsert_messages(vec![message("m1", 1000, text("oh no"))]);
        hub.upsert_message(message("m1", 1000, text("oh no")), true);
        assert!(events.try_recv().is_err() && there(&hub, "m1").content == Content::Deleted);
    }

    #[tokio::test]
    async fn a_scheduled_row_becomes_the_delivered_message() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("scheduled", &[cap::SEND_TOKEN]);
        let due = SendState { phase: SendPhase::Scheduled, at: Some(5000), ..Default::default() };
        let waiting = Message { outgoing: true, status: Delivery::Pending, send: Some(due.clone()), ..message("s7", 5000, text("later")) };
        hub.upsert_message(waiting.clone(), false);
        assert_eq!(there(&hub, "s7").send, Some(due.clone()));
        // It may be due at another time.
        let moved = SendState { at: Some(6000), ..due };
        hub.upsert_message(Message { send: Some(moved.clone()), ts: 6000, ..waiting }, false);
        assert_eq!(there(&hub, "s7").send, Some(moved));
        let mut events = hub.subscribe();
        hub.upsert_message(Message { outgoing: true, replaces: Some("s7".into()), ..message("m1", 6001, text("later")) }, false);
        assert_eq!(told_messages(&mut events), ["m1 for s7", "no s7"]);
        assert_eq!((kept(&hub, "c"), there(&hub, "m1").send), (vec!["m1".to_string()], None));
    }

    #[tokio::test]
    async fn status_never_goes_back() {
        use Delivery::*;
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("status", &[]);
        let mine = |status| Message { outgoing: true, status, ..message("m1", 1000, text("hello")) };
        for (told, then) in [
            (Pending, Pending),
            (Sent, Sent),
            (Pending, Sent),
            (Failed, Failed),
            (Sent, Sent),
            (Delivered, Delivered),
            (Sent, Delivered),
            (Failed, Delivered),
            (Read, Read),
            (Delivered, Read),
            (Pending, Read),
        ] {
            hub.upsert_message(Message { error: (told == Failed).then(|| "why".into()), ..mine(told) }, false);
            let there = there(&hub, "m1");
            assert_eq!((there.status, there.error.is_some()), (then, then == Failed), "{told:?}");
        }
    }

    #[tokio::test]
    async fn a_changed_message_does_not_notify_again() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("changed");
        link(&hub, "demo-1", Protocol::Demo, None);
        hub.upsert_message(message("m1", 1000, text("helo")), true);
        hub.upsert_message(Message { edited: true, ..message("m1", 1000, text("hello")) }, true);
        assert_eq!(raised(&mut notes), ["helo"]);
        assert_eq!(there(&hub, "m1").content, text("hello"));
    }

    #[tokio::test]
    async fn the_star_survives_a_backend_upsert() {
        let _guard = lock(&ENV);
        for stars in [false, true] {
            let caps: &[&str] = if stars { &[cap::MSG_STAR] } else { &[] };
            let (hub, _fake, _dir) = with(&format!("star-{stars}"), caps);
            hub.upsert_message(message("m1", 1000, text("hello")), false);
            hub.amend_message("demo-1", "c", "m1", |m| (m.starred, m.played) = (true, true));
            hub.upsert_message(message("m1", 1000, text("hello!")), false);
            // A network that keeps them itself says which there are.
            assert_eq!((there(&hub, "m1").starred, there(&hub, "m1").played), (!stars, true));
        }
    }

    #[tokio::test]
    async fn an_equal_text_from_the_phone_stays_a_message() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("two-of-one-text", &[cap::SEND_TOKEN]);
        let sent = hub.send("demo-1", "c", text("ok"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        hub.upsert_message(echo("c", "phone", text("ok"), None), false);
        assert!(row(&hub, "c", &sent.id).is_some());
        fake.answer(&sent.id, Ok("mine".into()));
        all_sent(&hub).await;
        let mut kept = kept(&hub, "c");
        kept.sort();
        assert_eq!(kept, ["mine", "phone"]);
    }

    #[tokio::test]
    async fn a_deleted_quote_stays_empty_after_a_backend_upsert() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("gone-quote", &[]);
        let quotes = |text: &str, gone| Some(ReplyPreview { sender_name: "Ana".into(), text: text.into(), gone, ..Default::default() });
        let answer = |reply| Message { reply_to: Some("q".into()), reply, ..message("m1", 1000, text("yes")) };
        hub.upsert_message(answer(quotes("the secret", false)), false);
        hub.upsert_message(answer(quotes("", true)), false);
        hub.upsert_message(Message { edited: true, ..answer(quotes("the secret", false)) }, false);
        assert_eq!(there(&hub, "m1").reply, quotes("", true));
        assert!(there(&hub, "m1").edited);
    }

    #[tokio::test]
    async fn alias_redirects_upsert() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("alias", &[]);
        hub.upsert_message(message("m1", 1000, text("hello")), false);
        hub.alias_message("demo-1", "c", "other", "m1");
        hub.upsert_message(message("other", 1000, text("hello!")), true);
        hub.upsert_message(Message { reply_to: Some("other".into()), ..message("m2", 2000, text("yes")) }, false);
        assert_eq!(kept(&hub, "c"), ["m1", "m2"]);
        assert_eq!(there(&hub, "m1").content, text("hello!"));
        assert_eq!(there(&hub, "m2").reply_to.as_deref(), Some("m1"));
        assert_eq!(hub.get_message("demo-1", "c", "other").unwrap().id, "m1");
        // A picture in a chat of its own has ids of its own.
        let elsewhere = Some(ReplyPreview { chat: Some("ana".into()), ..Default::default() });
        hub.upsert_message(Message { reply_to: Some("other".into()), reply: elsewhere, ..message("m3", 3000, text("no")) }, false);
        assert_eq!(there(&hub, "m3").reply_to.as_deref(), Some("other"));
        // Whatever the interface calls it, the network is given its id.
        hub.delete_message("demo-1", "c", "other", false).await.unwrap();
        assert_eq!(kept(&hub, "c"), ["m2", "m3"]);
        hub.upsert_message(message("other", 1000, text("hello!")), true);
        assert_eq!(kept(&hub, "c"), ["m2", "m3"]);
    }

    #[tokio::test]
    async fn alias_of_a_stored_row_renames_it_in_place() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("alias-one");
        link(&hub, "demo-1", Protocol::Demo, None);
        hub.upsert_messages(vec![message("hd", 1000, text("one")), message("m2", 1000, text("two"))]);
        let mut events = hub.subscribe();
        hub.alias_message("demo-1", "c", "hd", "m1");
        assert_eq!(told_messages(&mut events), ["m1 for hd", "no hd"]);
        // Where it was among those of its time.
        assert_eq!(kept(&hub, "c"), ["m1", "m2"]);
        assert!(there(&hub, "m1").replaces.is_none() && raised(&mut notes).is_empty());
        hub.alias_message("demo-1", "c", "hd", "m1");
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn alias_of_two_stored_rows_folds_them() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("alias-two");
        link(&hub, "demo-1", Protocol::Demo, None);
        let path = download(&hub, "hd.jpg");
        let plain = photo(MediaQuality::Standard, 500, Some("the sea"));
        let better = Media { path: Some(path.clone()), width: Some(4000), ..photo(MediaQuality::Hd, 9000, None) };
        let up = vec![Reaction { emoji: "+".into(), count: 1, ..Default::default() }];
        hub.upsert_message(message("m1", 1000, Content::Media(plain)), false);
        hub.upsert_message(message("m0", 1500, text("so blue")), false);
        let second = Message { reactions: up.clone(), ..message("hd", 2000, Content::Media(better)) };
        hub.upsert_message(second, false);
        hub.amend_message("demo-1", "c", "hd", |m| m.starred = true);
        let mut events = hub.subscribe();
        hub.alias_message("demo-1", "c", "hd", "m1");
        let events: Vec<Event> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        assert!(matches!(&events[0], Event::Messages { messages, .. } if messages[0].id == "m1" && messages[0].replaces.is_none()));
        assert!(matches!(&events[1], Event::MessageRemoved { message, .. } if message == "hd"));
        // The one that went was the last.
        assert!(matches!(&events[2], Event::Chat { chat } if chat.preview == "so blue" && chat.last_ts == 1500));
        assert_eq!((events.len(), kept(&hub, "c")), (3, vec!["m1".to_string(), "m0".to_string()]));
        let m = there(&hub, "m1");
        assert_eq!((m.starred, m.reactions), (true, up));
        let whole = picture(&hub, "m1");
        assert_eq!((whole.path, whole.quality, whole.size, whole.width), (Some(path), MediaQuality::Hd, Some(9000), Some(4000)));
        assert_eq!(whole.caption.as_deref(), Some("the sea"));
        assert_eq!(copies(&hub), [("hd".to_string(), "m1".to_string(), "alias".to_string())]);
        assert!(raised(&mut notes).is_empty());
        hub.upsert_message(message("hd", 2000, Content::Media(photo(MediaQuality::Hd, 9000, None))), true);
        assert_eq!((kept(&hub, "c").len(), raised(&mut notes).len()), (2, 0));
    }

    #[tokio::test]
    async fn alias_for_nothing_stored_only_redirects_later_upserts() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("alias-none", &[]);
        let mut events = hub.subscribe();
        hub.alias_message("demo-1", "c", "hd", "m1");
        hub.alias_message("demo-1", "c", "m1", "m1");
        // Nobody else can say what an id of this device means.
        hub.alias_message("demo-1", "c", "local-1-1", "m1");
        assert!(events.try_recv().is_err());
        assert_eq!(lock(&hub.store).alias("demo-1", "c", "local-1-1").unwrap(), None);
        hub.upsert_message(message("hd", 1000, text("hello")), false);
        assert_eq!((told_messages(&mut events), kept(&hub, "c")), (vec!["m1".to_string()], vec!["m1".to_string()]));
    }

    #[tokio::test]
    async fn removing_the_alias_keeps_the_message() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("alias-removed", &[]);
        hub.upsert_messages(vec![message("m1", 1000, text("one")), message("hd", 2000, text("one"))]);
        hub.alias_message("demo-1", "c", "hd", "m1");
        let mut events = hub.subscribe();
        hub.remove_message("demo-1", "c", "hd");
        assert!(events.try_recv().is_err() && kept(&hub, "c") == ["m1"]);
        hub.remove_message("demo-1", "c", "m1");
        assert_eq!((told_messages(&mut events), kept(&hub, "c").len()), (vec!["no m1".to_string()], 0));
    }

    #[tokio::test]
    async fn an_alias_of_what_was_taken_away_takes_the_other_away() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("alias-hidden");
        hub.upsert_messages(vec![message("m1", 1000, text("one")), message("hd", 2000, text("one"))]);
        hub.delete_message("demo-1", "c", "m1", false).await.unwrap();
        hub.alias_message("demo-1", "c", "hd", "m1");
        hub.upsert_message(message("hd", 2000, text("one")), false);
        assert!(kept(&hub, "c").is_empty());
        // And of one that was being sent it says that it arrived.
        let sent = hub.send("demo-1", "ana", text("hello"), None).unwrap();
        until("the text", || fake.sending() == [sent.id.clone()]).await;
        let mut events = hub.subscribe();
        hub.alias_message("demo-1", "ana", &sent.id, "m9");
        assert_eq!(told_messages(&mut events), [format!("m9 for {}", sent.id), format!("no {}", sent.id)]);
        assert_eq!(row(&hub, "ana", "m9").unwrap().status, Delivery::Sent);
        fake.answer(&sent.id, Ok("m9".into()));
        all_sent(&hub).await;
        assert_eq!((kept(&hub, "ana"), told_messages(&mut events).len()), (vec!["m9".to_string()], 0));
    }

    /// The events about chats, in their order.
    fn told_of_chats(events: &mut broadcast::Receiver<Event>) -> Vec<String> {
        told(events, |e| match e {
            Event::ChatRenamed { old, chat, .. } => Some(format!("{old} is {}", chat.id)),
            Event::Chat { chat } => Some(format!("{}{}", chat.id, chat.replaces.map(|old| format!(" for {old}")).unwrap_or_default())),
            Event::ChatRemoved { chat, .. } => Some(format!("no {chat}")),
            _ => None,
        })
    }

    #[tokio::test]
    async fn rename_chat_merges_and_keeps_existing_rows() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("rename-merge", &[]);
        hub.upsert_chat(Chat { unread: 2, ..chat("old") });
        hub.upsert_chat(Chat { unread: 1, name: "New".into(), ..chat("new") });
        let of = |chat: &str, id: &str, ts, body: &str| Message { chat: chat.into(), ..message(id, ts, text(body)) };
        hub.upsert_messages(vec![of("old", "m1", 1000, "one"), of("old", "m2", 2000, "of old"), of("new", "m2", 2000, "of new")]);
        hub.rename_chat("demo-1", "old", "new", None);
        assert!(hub.get_chat("demo-1", "old").is_none() && kept(&hub, "old").is_empty());
        let now = hub.get_chat("demo-1", "new").unwrap();
        assert_eq!((now.name.as_str(), now.unread, now.preview.as_str(), now.last_ts), ("New", 3, "of new", 2000));
        assert_eq!(kept(&hub, "new"), ["m1", "m2"]);
        assert_eq!(row(&hub, "new", "m2").unwrap().content, text("of new"));
        // Said again it changes nothing.
        let mut events = hub.subscribe();
        hub.rename_chat("demo-1", "old", "new", None);
        hub.rename_chat("demo-1", "new", "new", None);
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn rename_chat_emits_replaces_then_removal() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("rename-events");
        let fake = Arc::new(Fake::that_waits());
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        hub.upsert_message(Message { chat: "old".into(), ..message("57", 1000, text("one")) }, false);
        hub.set_focus(Some(("demo-1".into(), "old".into())));
        raised(&mut notes);
        let mut events = hub.subscribe();
        // Its backend says it in two ways, one right behind the other.
        hub.upsert_chat(Chat { replaces: Some("old".into()), ..chat("new") });
        assert!(events.try_recv().is_err());
        hub.rename_chat("demo-1", "old", "new", Some("g"));
        assert_eq!(told_of_chats(&mut events), ["old is new", "new for old", "no old"]);
        assert_eq!(kept(&hub, "new"), ["g57"]);
        assert!(row(&hub, "new", "g57").unwrap().frozen && hub.get_chat("demo-1", "new").unwrap().replaces.is_none());
        assert_eq!(raised(&mut notes), ["no old"]);
        assert_eq!(*lock(&hub.focus), Some(("demo-1".to_string(), "new".to_string())));
        until("the network to hear of it", || fake.asked() == ["watch new"]).await;
        tokio::time::sleep(RENAME_PATIENCE * 2).await;
        assert!(told_of_chats(&mut events).is_empty());

        // Or in one of them only.
        hub.upsert_chat(Chat { name: "Newer".into(), replaces: Some("new".into()), ..chat("newer") });
        until("the chat to go on", || hub.get_chat("demo-1", "new").is_none()).await;
        assert_eq!(told_of_chats(&mut events), ["new is newer", "newer for new", "no new"]);
        assert_eq!((kept(&hub, "newer"), hub.get_chat("demo-1", "newer").unwrap().name.as_str()), (vec!["g57".to_string()], "Newer"));
    }

    #[tokio::test]
    async fn rename_chat_moves_the_unsent_queue() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = waiting_hub("rename-queue");
        let send = |chat: &str, body: &str| hub.send("demo-1", chat, text(body), None).unwrap().id;
        let (one, two, three) = (send("old", "one"), send("old", "two"), send("old", "three"));
        let ahead = send("new", "ahead");
        until("both chats", || fake.sending().len() == 2).await;
        hub.rename_chat("demo-1", "old", "new", Some("g"));
        assert_eq!(kept(&hub, "new").len(), 4);
        let last = send("new", "last");
        // Its network had taken it for the chat that is no more.
        fake.answer(&one, Ok("57".into()));
        until("the first one", || row(&hub, "new", "g57").is_some()).await;
        assert!(row(&hub, "new", "g57").unwrap().frozen && row(&hub, "new", &one).is_none());
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Those that wait leave behind what the other chat had, in order.
        assert_eq!(fake.sending(), std::slice::from_ref(&ahead));
        fake.answer(&ahead, Ok("1".into()));
        for (n, id) in [&two, &three, &last].into_iter().enumerate() {
            until("the next one", || fake.sending() == std::slice::from_ref(id)).await;
            fake.answer(id, Ok(format!("{}", n + 2)));
        }
        all_sent(&hub).await;
        assert_eq!(*lock(&fake.chats), ["old", "new", "new", "new", "new"]);
        let mut kept = kept(&hub, "new");
        kept.sort();
        assert_eq!(kept, ["1", "2", "3", "4", "g57"]);
        assert!(!row(&hub, "new", "3").unwrap().frozen);
    }

    #[tokio::test]
    async fn rename_chat_keeps_mute_draft_and_tombstones() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("rename-keeps", &[cap::CHAT_DRAFT]);
        let of = |id: &str, ts| Message { chat: "old".into(), ..message(id, ts, text(id)) };
        hub.upsert_messages(vec![of("m1", 1000), of("m2", 2000), of("m3", 3000)]);
        hub.empty("demo-1", "old", 1000, false).unwrap();
        hub.delete_message("demo-1", "old", "m2", false).await.unwrap();
        hub.mute("demo-1", "old", Some(0)).await.unwrap();
        hub.amend_chat("demo-1", "old", |c| c.keep_media = true).unwrap();
        hub.set_draft("demo-1", "old", Some("half a thou".into())).unwrap();
        hub.rename_chat("demo-1", "old", "new", None);
        let now = hub.get_chat("demo-1", "new").unwrap();
        assert!(now.muted && now.muted_here && now.keep_media);
        assert_eq!(now.draft.as_deref(), Some("half a thou"));
        hub.upsert_messages(vec![of("m1", 1000), of("m2", 2000)].into_iter().map(|m| Message { chat: "new".into(), ..m }).collect());
        assert_eq!(kept(&hub, "new"), ["m3"]);
        // The other devices hear of the draft where it is now.
        until("the draft", || fake.asked().iter().any(|asked| asked == "draft new Some(\"half a thou\")")).await;
        assert!(!fake.asked().iter().any(|asked| asked.starts_with("draft old")));
    }

    #[tokio::test]
    async fn rename_to_an_unknown_old_chat_is_a_plain_upsert() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("rename-unknown", &[]);
        let mut events = hub.subscribe();
        hub.upsert_chat(Chat { replaces: Some("never".into()), ..chat("new") });
        hub.rename_chat("demo-1", "never", "new", Some("g"));
        assert_eq!(told_of_chats(&mut events), ["new"]);
        assert!(hub.get_chat("demo-1", "new").unwrap().replaces.is_none());
        // Whoever says it every time says nothing new.
        hub.upsert_chat(Chat { replaces: Some("never".into()), ..chat("new") });
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn the_hub_keeps_identity() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("identity");
        assert!(hub.keeps_identity());
        assert!(FEATURES.contains(&feature::IDENTITY));
    }

    #[tokio::test]
    async fn mirror_notifies_once() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("mirror");
        for (id, protocol) in [("demo-1", Protocol::Demo), ("wa", Protocol::Whatsapp)] {
            link(&hub, id, protocol, None);
        }
        let mirror = Some(Mirror { network: "whatsapp".into(), remote: "34600@s".into() });
        hub.upsert_chat(Chat { mirror, ..chat("c") });
        let tell = |n: i64| hub.upsert_message(message(&format!("m{n}"), n, text("hello")), true);
        // The other account does not have that conversation.
        tell(1);
        assert_eq!(raised(&mut notes), ["hello"]);
        hub.upsert_chat(Chat { account: "wa".into(), ..chat("34600@s") });
        tell(2);
        assert!(raised(&mut notes).is_empty());
        let native = Message { account: "wa".into(), chat: "34600@s".into(), ..message("w1", 2, text("hi")) };
        hub.upsert_message(native, true);
        assert_eq!(raised(&mut notes), ["hi"]);
        // Without its connection the bridge is the only one that tells.
        set_state(&hub, "wa", AccountState::Offline);
        tell(3);
        assert_eq!(raised(&mut notes), ["hello"]);
    }

    #[tokio::test]
    async fn a_mirror_is_known_by_what_the_bridge_calls_it() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("mirror-names");
        for (id, protocol) in [("demo-1", Protocol::Demo), ("wa", Protocol::Whatsapp), ("tg", Protocol::Telegram)] {
            link(&hub, id, protocol, None);
        }
        for (n, (network, remote, native)) in [
            ("telegram", "5", "5"),
            ("telegram", "user:6", "6"),
            ("telegram", "chat:7", "-7"),
            ("telegram", "channel:9", "-1000000000009"),
            ("whatsapp", "34600111222@s.whatsapp.net", "34600111222@s.whatsapp.net"),
            ("whatsapp", "34600111333:7@s.whatsapp.net", "34600111333@s.whatsapp.net"),
            ("whatsapp", "1203630@g.us", "1203630@g.us"),
        ]
        .into_iter()
        .enumerate()
        {
            let of = format!("room-{n}");
            let mirror = Some(Mirror { network: network.into(), remote: remote.into() });
            hub.upsert_chat(Chat { mirror, ..chat(&of) });
            let tell = |id: &str| hub.upsert_message(Message { chat: of.clone(), ..message(id, 1, text("hello")) }, true);
            tell("m1");
            assert_eq!(raised(&mut notes), ["hello"], "{remote}");
            hub.upsert_chat(Chat { account: if network == "telegram" { "tg" } else { "wa" }.into(), ..chat(native) });
            tell("m2");
            assert!(raised(&mut notes).is_empty(), "{remote}");
        }
        // What is none of these is left as it is.
        for odd in ["channel:", "channel:-9", "channel:9223372036854775807", "bot:9", "user:x", ""] {
            assert_eq!(native_id("telegram", odd), odd);
        }
        assert_eq!((native_id("whatsapp", "x"), native_id("signal", "user:5")), ("x".to_string(), "user:5".to_string()));
    }

    /// A picture of an album, or another file of it.
    fn part(id: &str, ts: Timestamp, caption: Option<&str>) -> Message {
        let content = Content::Media(photo(MediaQuality::Standard, 500, caption));
        Message { album: Some("a1".into()), ..message(id, ts, content) }
    }

    #[tokio::test]
    async fn an_album_notifies_once() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("album-notes");
        link(&hub, "demo-1", Protocol::Demo, None);
        let whole = || !lock(&hub.albums).is_empty();
        let tag = Content::Media(photo(MediaQuality::Standard, 500, None)).preview();
        for (n, caption) in [None, Some("the sea"), None, None].into_iter().enumerate() {
            hub.upsert_message(part(&format!("m{n}"), n as i64 + 1, caption), true);
        }
        assert!(raised(&mut notes).is_empty());
        tokio::time::sleep(ALBUM_PAUSE * 4).await;
        assert_eq!(raised(&mut notes), [format!("{tag} the sea")]);
        // One that is late puts the same notification right, without a sound.
        hub.upsert_message(part("m5", 9, None), true);
        tokio::time::sleep(ALBUM_PAUSE * 4).await;
        assert_eq!(raised(&mut notes), [format!("[{tag} the sea]")]);
        hub.withdraw("demo-1", "c");
        assert!(!whole());
        raised(&mut notes);

        // Without a word it says how many there are, but not once it was read.
        let bare = |id: &str| Message { album: Some("a2".into()), ..part(id, 20, None) };
        for id in ["n1", "n2", "n3"] {
            hub.upsert_message(bare(id), true);
        }
        tokio::time::sleep(ALBUM_PAUSE * 4).await;
        assert_eq!(raised(&mut notes), [format!("{tag} (+2)")]);
        hub.upsert_message(Message { album: Some("a3".into()), ..part("o1", 30, None) }, true);
        hub.withdraw("demo-1", "c");
        tokio::time::sleep(ALBUM_PAUSE * 4).await;
        assert_eq!(raised(&mut notes), ["no c"]);
    }

    #[tokio::test]
    async fn the_preview_of_an_album_is_its_caption() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("album-line", &[]);
        let line = || hub.get_chat("demo-1", "c").unwrap().preview;
        let tag = Content::Media(photo(MediaQuality::Standard, 500, None)).preview();
        hub.upsert_message(part("m1", 1, None), false);
        assert_eq!(line(), tag);
        hub.upsert_messages(vec![part("m2", 2, Some("the sea")), part("m3", 3, None)]);
        assert_eq!(line(), format!("{tag} the sea"));
        // What is written under an earlier one shows as well.
        hub.upsert_message(Message { edited: true, ..part("m2", 2, Some("the lake")) }, false);
        assert_eq!(line(), format!("{tag} the lake"));
        hub.upsert_message(message("m4", 4, text("so blue")), false);
        assert_eq!(line(), "so blue");
    }

    #[tokio::test]
    async fn an_upsert_of_one_part_leaves_the_others() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("album-part", &[]);
        hub.upsert_messages((1..5).map(|n| part(&format!("m{n}"), n, None)).collect());
        let before = there(&hub, "m1");
        let mut events = hub.subscribe();
        let better = Content::Media(photo(MediaQuality::Hd, 9000, None));
        hub.upsert_message(Message { content: better, ..part("m3", 3, None) }, false);
        assert_eq!(told_messages(&mut events), ["m3"]);
        assert_eq!((kept(&hub, "c").len(), there(&hub, "m1")), (4, before));
        assert_eq!(there(&hub, "m3").album.as_deref(), Some("a1"));
        // It may say late that it belongs to one.
        hub.upsert_message(message("m9", 9, Content::Media(photo(MediaQuality::Standard, 500, None))), false);
        hub.upsert_message(part("m9", 9, None), false);
        assert_eq!(lock(&hub.store).album("demo-1", "c", "a1").unwrap().len(), 5);
    }

    fn failed(id: &str, ts: Timestamp, body: &str) -> Message {
        let error = Some("no route".to_string());
        Message { outgoing: true, status: Delivery::Failed, error, ..message(id, ts, text(body)) }
    }

    fn mine(id: &str, ts: Timestamp, body: &str) -> Message {
        Message { outgoing: true, status: Delivery::Read, ..message(id, ts, text(body)) }
    }

    /// Stores rows as an earlier version left them.
    fn left(hub: &Hub, messages: &[Message]) {
        lock(&hub.store).save_messages(messages).unwrap();
        lock(&hub.store).save_chat(&chat("c")).unwrap();
    }

    #[tokio::test]
    async fn repair_folds_a_failed_row_into_its_delivered_twin() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair", &[]);
        let song = |size, name: &str| {
            Content::Media(Media { kind: MediaKind::File, size: Some(size), file_name: Some(name.into()), ..Default::default() })
        };
        let file = |m: Message, content| Message { content, ..m };
        left(
            &hub,
            &[
                Message { starred: true, ..failed("local-1", 1000, "hello ") },
                mine("m1", 3000, "hello"),
                // Two that seemed to fail, and only one that arrived.
                failed("local-2", 10_000, "ok"),
                failed("local-3", 11_000, "ok"),
                mine("m2", 12_000, "ok"),
                file(failed("local-4", 20_000, ""), song(700, "a.pdf")),
                file(mine("m3", 21_000, ""), song(700, "Another name.pdf")),
                Message { status: Delivery::Pending, ..failed("local-5", 30_000, "waiting") },
                mine("m4", 30_000, "waiting"),
            ],
        );
        assert_eq!(hub.repair(), 4);
        assert_eq!(kept(&hub, "c"), ["m1", "local-3", "m2", "m3", "m4"]);
        assert_eq!((there(&hub, "m1").starred, there(&hub, "m1").status), (true, Delivery::Read));
        assert_eq!(hub.get_message("demo-1", "c", "local-1").unwrap().id, "m1");
        assert_eq!(hub.get_chat("demo-1", "c").unwrap().preview, "waiting");
    }

    #[tokio::test]
    async fn repair_leaves_two_real_messages_alone() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair-real", &[]);
        left(&hub, &[mine("m1", 1000, "ok"), mine("m2", 1500, "ok"), message("m3", 2000, text("ok")), message("m4", 2001, text("ok"))]);
        assert_eq!((hub.repair(), kept(&hub, "c").len()), (0, 4));
    }

    #[tokio::test]
    async fn repair_leaves_a_failed_row_without_a_twin() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair-alone", &[]);
        let answers = |m: Message| Message { reply_to: Some("q".into()), ..m };
        let picture = |m: Message, caption: &str| Message { content: Content::Media(photo(MediaQuality::Standard, 5, Some(caption))), ..m };
        let rows = [
            failed("local-1", 1000, "one"),
            // Another text, an earlier one, one that is too late, an answer to
            // something, one of somebody else, another caption.
            mine("m1", 1001, "One"),
            mine("m2", 999, "one"),
            mine("m3", 1001 + LATE, "one"),
            answers(mine("m4", 1001, "one")),
            message("m5", 1001, text("one")),
            picture(failed("local-2", 2000, ""), "a"),
            picture(mine("m6", 2001, ""), "b"),
        ];
        left(&hub, &rows);
        assert_eq!((hub.repair(), kept(&hub, "c").len()), (0, rows.len()));
        assert_eq!(there(&hub, "local-1"), rows[0]);
    }

    #[tokio::test]
    async fn repair_runs_once() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair-once", &[]);
        left(&hub, &[failed("local-1", 1000, "hello"), mine("m1", 3000, "hello")]);
        assert_eq!(lock(&hub.store).meta(REPAIRED).unwrap(), None);
        hub.repair_once();
        assert_eq!(kept(&hub, "c"), ["m1"]);
        assert!(lock(&hub.store).meta(REPAIRED).unwrap().is_some());
        left(&hub, &[failed("local-2", 5000, "again"), mine("m2", 6000, "again")]);
        hub.repair_once();
        assert_eq!(kept(&hub, "c"), ["m1", "local-2", "m2"]);
        assert_eq!(copies(&hub).len(), 1);
    }

    #[tokio::test]
    async fn repaired_rows_are_kept_aside() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair-copies", &[]);
        left(&hub, &[failed("local-1", 1000, "hello"), mine("m1", 3000, "hello"), message("x", 4000, text("a")), message("m9", 4000, text("a"))]);
        // What another name leads to, though the row is still there.
        lock(&hub.store).set_alias("demo-1", "c", "x", "m9", 1).unwrap();
        assert_eq!((hub.repair(), kept(&hub, "c")), (2, vec!["m1".to_string(), "m9".to_string()]));
        let of = |id: &str, kept: &str, why: &str| (id.to_string(), kept.to_string(), why.to_string());
        assert_eq!(copies(&hub), [of("local-1", "m1", "delivered"), of("x", "m9", "alias")]);
    }

    #[tokio::test]
    async fn a_backend_alias_folds_an_old_duplicate_photo() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("repair-photo", &[]);
        let plain = message("m1", 1000, Content::Media(photo(MediaQuality::Standard, 500, None)));
        left(&hub, &[plain, message("hd", 1200, Content::Media(photo(MediaQuality::Hd, 9000, None)))]);
        // Nothing here proves that the two are one.
        assert_eq!((hub.repair(), kept(&hub, "c").len()), (0, 2));
        let mut events = hub.subscribe();
        hub.alias_message("demo-1", "c", "hd", "m1");
        assert_eq!(told_messages(&mut events), ["no hd"]);
        assert_eq!((kept(&hub, "c"), copies(&hub).len()), (vec!["m1".to_string()], 1));
        hub.alias_message("demo-1", "c", "hd", "m1");
        assert!(told_messages(&mut events).is_empty() && told_chats(&mut events).is_empty());
    }

    #[tokio::test]
    async fn what_is_old_is_forgotten() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("housekeeping", &[]);
        let now = now_ms();
        {
            let store = lock(&hub.store);
            for (alias, ts) in [("local-1", now - 2 * DAY), ("local-2", now), ("hd", now - 2 * DAY)] {
                store.set_alias("demo-1", "c", alias, "m1", ts).unwrap();
            }
            store.keep_aside(&message("x", 1, text("a")), "m1", "alias", now - MONTH - 1).unwrap();
            store.keep_aside(&message("y", 1, text("a")), "m1", "alias", now).unwrap();
        }
        let house = tokio::spawn(hub.clone().keep_house());
        until("the old names to go", || lock(&hub.store).alias("demo-1", "c", "local-1").unwrap().is_none()).await;
        house.abort();
        let known = |alias: &str| lock(&hub.store).alias("demo-1", "c", alias).unwrap().is_some();
        assert!(known("local-2") && known("hd"));
        assert_eq!(copies(&hub), [("y".to_string(), "m1".to_string(), "alias".to_string())]);
    }

    #[tokio::test]
    async fn removing_an_account_leaves_no_row_in_any_table() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("no-row", &[]);
        link(&hub, "demo-2", Protocol::Demo, None);
        for account in ["demo-1", "demo-2"] {
            let of = |m: Message| Message { account: account.into(), ..m };
            hub.upsert_messages(vec![of(message("m1", 1000, text("a"))), of(message("hd", 1000, text("a"))), of(message("m2", 1000, text("b")))]);
            hub.alias_message(account, "c", "hd", "m1");
            hub.delete_message(account, "c", "m2", false).await.unwrap();
            hub.empty(account, "c", 500, false).unwrap();
            hub.save_secret(account, "key", "value");
            let known = lock(&hub.accounts).iter().find(|e| e.account.id == account).unwrap().account.clone();
            lock(&hub.store).save_account(&known).unwrap();
        }
        let filled = |account: &str| lock(&hub.store).tables_with(account).unwrap();
        let before = filled("demo-1");
        let expected = ["accounts", "aliases", "chat_local", "chats", "hidden", "messages", "repaired", "secrets"];
        assert_eq!(before, expected);
        hub.remove_account("demo-1").await.unwrap();
        assert_eq!((filled("demo-1").len(), filled("demo-2")), (0, before));
    }
}
