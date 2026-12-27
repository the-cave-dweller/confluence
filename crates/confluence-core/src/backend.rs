//! Contract between the daemon and a protocol backend.
//!
//! A backend owns one account's network connection. It never talks to the UI:
//! it reports chats, messages and state through [`Host`], and the daemon stores
//! them, forwards them to clients and raises notifications.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, bail};
use async_trait::async_trait;

use crate::model::*;

/// Error a backend returns from `Backend::fetch_media` (wrapped in
/// `anyhow::Error`) when the network answered that the file does not exist
/// any more: the server says so, or, where a device holds the files, that
/// device says so. Not for "could not ask" (no connection, a time-out, a
/// device that is offline): those are ordinary errors. The hub tells it
/// apart with `error.downcast_ref::<MediaGone>()` and stores
/// `MediaState::Gone` without trying again; any other error is retried
/// when the transfer was automatic and ends as `Failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaGone;

impl std::fmt::Display for MediaGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The file is no longer on the server")
    }
}

impl std::error::Error for MediaGone {}

/// Error a backend returns (wrapped in `anyhow::Error`) when the network asked
/// to wait before the same thing is tried again. The hub waits that long
/// instead of counting tries. The text names the wait in whole units with the
/// right number ("1 second", "2 minutes").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter(pub std::time::Duration);

impl std::fmt::Display for RetryAfter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let seconds = self.0.as_secs().max(1);
        let (n, unit) = match seconds {
            0..=119 => (seconds, "second"),
            120..=7199 => (seconds / 60, "minute"),
            _ => (seconds / 3600, "hour"),
        };
        write!(f, "The network asks to wait {n} {unit}{}", if n == 1 { "" } else { "s" })
    }
}

impl std::error::Error for RetryAfter {}

/// Error a backend returns (wrapped in `anyhow::Error`) when the network
/// refused the thing itself, so that trying again cannot help: a sticker it
/// does not take, a file that is too large. The hub does not retry. The text
/// is the reason, in English.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// A send that failed, with its reason. Backends return it (inside `anyhow`)
/// from `send`; the hub reads it with `downcast_ref`. `RetryAfter` maps to
/// `fail::RATE`, `Refused` to `fail::NOT_ALLOWED`; any other error is
/// `fail::UNCONFIRMED` when the request had left and `fail::OFFLINE` when it
/// had not. The hub cannot see whether it had left: an untyped error is
/// `OFFLINE` while the account is not online when the call returns, else
/// `UNCONFIRMED`, so a backend types whatever it can tell apart. What must
/// never be tried again by itself (a wrong recipient, a refused kind) is
/// `NOT_ALLOWED`.
#[derive(Debug, Clone)]
pub struct SendFailed {
    /// Name from `model::fail`.
    pub code: &'static str,
    /// English detail from the network, for `Message::error`.
    pub detail: Option<String>,
    /// For `RATE` and `SLOW_MODE`: when to try again.
    pub retry_at: Option<Timestamp>,
}

impl std::fmt::Display for SendFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "send failed ({}): {detail}", self.code),
            None => write!(f, "send failed ({})", self.code),
        }
    }
}

impl std::error::Error for SendFailed {}

/// One page of members.
#[derive(Debug, Clone, Default)]
pub struct MemberPage {
    pub members: Vec<Member>,
    pub next: Option<String>,
    pub total: Option<u32>,
}

/// Where an address leads.
#[derive(Debug, Clone, Default)]
pub struct Opened {
    /// Id of a chat the backend has upserted; empty when the address is only
    /// about a pack.
    pub chat: String,
    pub message: Option<String>,
    pub pack: Option<String>,
    pub draft: Option<String>,
}

/// What a button answered.
#[derive(Debug, Clone, Default)]
pub struct Pressed {
    pub text: Option<String>,
    pub url: Option<String>,
    pub ask: Option<Ask>,
}

/// The fields of `Request::SaveContact`.
#[derive(Debug, Clone, Default)]
pub struct ContactEdit {
    pub user: Option<String>,
    pub phone: Option<String>,
    pub first: String,
    pub last: Option<String>,
    pub note: Option<String>,
    pub picture: Option<String>,
    pub share_my_phone: bool,
}

/// The fields of `Request::PostStory`. `local_id` is always filled by the hub.
#[derive(Debug, Clone)]
pub struct StoryPost {
    pub item: Outgoing,
    pub audience: String,
    pub users: Vec<String>,
    pub hours: Option<u32>,
    pub colour: Option<String>,
    pub protect: bool,
    pub local_id: String,
}

/// What `Reply::CallLinkPreview` tells.
#[derive(Debug, Clone, Default)]
pub struct CallLinkInfo {
    pub by: Option<String>,
    pub video: bool,
    pub waiting_room: bool,
    pub people: Vec<String>,
}

/// What the daemon offers a backend. Every method is cheap and non-blocking
/// enough to call from async code.
pub trait Host: Send + Sync + 'static {
    fn account_state(&self, account: &str, state: AccountState);
    /// Sets the address and name shown for the account.
    fn account_profile(&self, account: &str, label: &str, display_name: Option<&str>);
    /// Matrix: whether the session still needs the recovery key.
    fn account_needs_verification(&self, account: &str, needed: bool);

    /// Creates or replaces a chat. `last_ts` and `preview` are kept from the
    /// stored chat when the given ones are older or empty.
    fn upsert_chat(&self, chat: Chat);
    fn get_chat(&self, account: &str, chat: &str) -> Option<Chat>;
    fn remove_chat(&self, account: &str, chat: &str);

    /// Stores a message that arrived or changed just now. With `notify` the
    /// daemon raises a desktop notification unless the chat is on screen or
    /// muted; pass it only for new incoming messages, never for history,
    /// edits, receipts or the account's own messages.
    fn upsert_message(&self, message: Message, notify: bool);
    /// Stores a batch of history in one transaction, without notifications.
    /// The batch is oldest first. Messages of one `ts` keep the order of the
    /// batch unless they carry `Message::order`.
    fn upsert_messages(&self, messages: Vec<Message>);
    fn get_message(&self, account: &str, chat: &str, id: &str) -> Option<Message>;
    fn remove_message(&self, account: &str, chat: &str, id: &str);

    /// Display names of the users typing in a chat; empty when nobody is.
    fn typing(&self, account: &str, chat: &str, users: Vec<String>);

    /// Display names of the users recording a voice message in a chat;
    /// empty when nobody is. Backends that only know "typing" never call it.
    fn recording(&self, _account: &str, _chat: &str, _users: Vec<String>) {}

    /// Progress of a transfer the hub started on this backend. `message` is
    /// the id given to `fetch_media`, or `OutgoingMedia::local_id` for an
    /// upload. Call it as often as convenient (the hub thins the events) and
    /// from any thread. `total` is the whole size when known. Calls for a
    /// transfer the hub does not know are ignored.
    fn transfer_progress(&self, _account: &str, _chat: &str, _message: &str, _done: u64, _total: Option<u64>) {}

    /// Whether the download of this message that is running now was asked
    /// for by the user (`Request::FetchMedia`) rather than started by the
    /// automatic rules. A backend asks from inside `fetch_media` before it
    /// does something that costs more than a download, such as asking
    /// another device to upload the file again: that is done for the user,
    /// not for every expired file of a page of history. True when the hub
    /// knows no such transfer, and by default, so that a host without a
    /// queue behaves as before.
    fn transfer_is_manual(&self, _account: &str, _chat: &str, _message: &str) -> bool {
        true
    }

    /// A voice or audio message was played: by this account on another
    /// device (incoming), or by the other side (outgoing). Sets
    /// `Message::played` and re-sends the message; does nothing when it is
    /// unknown or already marked.
    fn message_played(&self, account: &str, chat: &str, message: &str) {
        let Some(mut stored) = self.get_message(account, chat, message) else {
            return;
        };
        if !stored.played {
            stored.played = true;
            self.upsert_message(stored, false);
        }
    }

    /// The settings as they are now. Cheap and never blocking: backends call
    /// it wherever they are about to do something a switch governs
    /// (`privacy.online`, `stickers.import`). The default is for hosts without
    /// settings (tests).
    fn settings(&self) -> Settings {
        Settings::default()
    }

    /// Whether contacts, packs and new conversations may use this bridge.
    /// Hosts without a route selector keep their previous behaviour.
    fn uses_bridge(&self, _network: &str) -> bool {
        true
    }

    /// The networks a Beeper account reaches and their state, replacing what
    /// was known. Shown as `Account::bridges`.
    fn account_bridges(&self, _account: &str, _bridges: Vec<BridgeState>) {}

    /// Reports a call's new state.
    fn call(&self, call: CallInfo);
    fn login_step(&self, flow: u64, step: LoginStep);

    /// Reports a sticker the account holds to the user's sticker library:
    /// the picture is copied in (WebP as it is, anything else converted),
    /// or the entry already there is updated, and the account's network is
    /// recorded as one of its origins. For stickers a backend learns of
    /// from the network: favourites, recents and packs.
    ///
    /// This is the call to use; the three older ones below remain for code
    /// written before it and carry no origin.
    fn sync_sticker(&self, _account: &str, file: &std::path::Path, info: StickerInfo) {
        match &info.pack {
            Some(pack) => self.add_pack_sticker(file, pack),
            None => self.add_sticker(file, info.favorite, info.used_ts),
        }
        self.tag_sticker(file, &info.keywords);
    }

    /// Adds a WebP file to the user's sticker library (it is copied; a file
    /// already there is only updated). For stickers a backend learns of from
    /// the network, such as favourites and recents synced from the phone.
    /// `favorite` only ever sets the flag; `used_ts` only moves forward.
    fn add_sticker(&self, file: &std::path::Path, favorite: bool, used_ts: Timestamp);
    /// Adds a WebP file to the library as part of a named pack, for packs
    /// the account already has on its network.
    fn add_pack_sticker(&self, _file: &std::path::Path, _pack: &str) {}
    /// Records the emojis or words a sticker of the library stands for (the
    /// emoji a Telegram sticker is tied to, a pack's emoji list, a Matrix
    /// shortcode), for search and categories. Call it after adding the
    /// sticker, with the same file; new entries are added to those known.
    fn tag_sticker(&self, _file: &std::path::Path, _keywords: &[String]) {}
    /// A favourite was removed on another device of the account. `id` is the
    /// SHA-256 of the sticker's file, in hexadecimal.
    fn unstar_sticker(&self, _id: &str) {}

    /// Persistent private directory of the account (session, crypto stores).
    fn data_dir(&self, account: &str) -> PathBuf;
    /// Directory for downloaded media and avatars of the account.
    fn media_dir(&self, account: &str) -> PathBuf;
    /// Small secrets such as session tokens, kept in the daemon's database.
    fn save_secret(&self, account: &str, key: &str, value: &str);
    fn load_secret(&self, account: &str, key: &str) -> Option<String>;

    /// True when this service keeps one identity for a message and for a
    /// chat: `alias_message` and `rename_chat` do their work. A backend
    /// that repairs something once and remembers that it did asks this
    /// first: while it is false it does nothing AND marks nothing, so
    /// that the repair is still there to be done later.
    fn keeps_identity(&self) -> bool {
        false
    }

    /// The chat `old` is from now on the chat `new` (already upserted). The
    /// hub moves messages, per-chat settings and the queue in one
    /// transaction, and tells the interfaces (`Event::ChatRenamed`).
    ///
    /// `message_prefix`: for a network whose message ids start again in the
    /// new chat. Every message moved over gets it in front of its id, and so
    /// does every reference between those messages (`reply_to`, `album`,
    /// `Chat::pinned`, reactions, the queue); they are set `frozen`, and the
    /// aliases of the old chat go, since an id without the prefix now means
    /// a message of the new chat. `None`: the ids stay as they are and
    /// nothing is frozen. Telegram passes `Some("g")`, the others `None`.
    fn rename_chat(&self, _account: &str, _old: &str, _new: &str, _message_prefix: Option<&str>) {}
    /// A second id under which the network may mention a stored message
    /// (the id before a rename, a bridge's remote id, an album part). The
    /// hub resolves it in every later upsert, removal and reply. When rows
    /// are stored under both ids it folds them into the one of `id` by
    /// itself: never call `remove_message` with the alias afterwards, which
    /// would remove the message that stays.
    fn alias_message(&self, _account: &str, _chat: &str, _alias: &str, _id: &str) {}
    /// The header line of a chat. Sent on only while the chat is focused.
    fn header(&self, _header: Header) {}
    /// Supersedes `typing` and `recording`: one list of who does what.
    fn activity(&self, _account: &str, _chat: &str, _users: Vec<Activity>) {}
    /// The information of a chat changed on the network.
    fn chat_info_changed(&self, _account: &str, _chat: &str) {}
    /// The whole list of folders of an account, each time it changes.
    fn folders(&self, _account: &str, _folders: Vec<Folder>) {}
    /// A pack the account has on its network, with its place and size.
    /// Called before the pack's stickers are reported; `on` is ignored (the
    /// hub keeps it).
    fn sync_pack(&self, _account: &str, _pack: StickerPack) {}
    /// The account no longer has this pack (removed on another device).
    fn drop_pack(&self, _account: &str, _pack: &str) {}
    /// The account must wait before sending anything (`None`: no longer).
    fn send_wait(&self, _account: &str, _until: Option<Timestamp>) {}
    /// The outcome of a send became known outside `Backend::send` (a late
    /// acknowledgement, a bridge's status event). `id`: the network id;
    /// `failed`: the reason it did not go.
    fn send_outcome(
        &self,
        _account: &str,
        _chat: &str,
        _local_id: &str,
        _id: Option<&str>,
        _failed: Option<SendFailed>,
    ) {
    }
    /// A verification began or moved on.
    fn verification(&self, _verification: Verification) {}
    /// A story came, changed or was seen: stored by `peer` and `id`, dropped
    /// by the hub at `expires` unless `kept`.
    fn story(&self, _story: Story) {}
    fn story_removed(&self, _account: &str, _peer: &str, _id: &str) {}
    /// Somebody's stories were muted, or not any more, on this or another
    /// device.
    fn stories_muted(&self, _account: &str, _peer: &str, _muted: bool) {}
    /// The rest of a transcript that was `pending`.
    fn reading(&self, _account: &str, _chat: &str, _reading: Reading) {}
}

pub type HostRef = Arc<dyn Host>;

#[async_trait]
pub trait Backend: Send + Sync + 'static {
    /// Resumes the stored session and starts syncing in the background.
    /// Returns once the work is under way; progress goes through
    /// `Host::account_state`. Must reconnect by itself after network loss.
    async fn connect(&self) -> Result<()>;
    async fn disconnect(&self);
    /// Ends the session on the server. The daemon deletes local data after.
    async fn logout(&self) -> Result<()>;

    /// Sends a text message and returns its protocol id. The daemon shows a
    /// pending message meanwhile and replaces it with the returned id.
    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String>;
    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String>;
    /// Adds a reaction; an empty `emoji` removes the account's own.
    async fn react(&self, _chat: &str, _message: &str, _emoji: &str) -> Result<()> {
        bail!("reactions are not supported here")
    }
    /// Sends read receipts for everything in the chat. The daemon has already
    /// zeroed the stored unread count.
    async fn mark_read(&self, chat: &str) -> Result<()>;
    async fn set_typing(&self, _chat: &str, _active: bool) -> Result<()> {
        Ok(())
    }
    /// Fetches history older than the oldest stored message and hands it to
    /// `Host::upsert_messages`. Returns whether more may exist.
    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool>;
    /// Downloads a message's media into `Host::media_dir`, updates the stored
    /// message with the path and returns it. A backend:
    ///
    /// * returns the absolute path of a complete file inside
    ///   `Host::media_dir`, after writing the message back with that path;
    /// * writes to a temporary name in the same folder, unique per call and
    ///   ending in `.part`, and renames at the end, so a file with the final
    ///   name is always whole and two calls never write to the same file;
    /// * removes its temporary file on every error it returns (a full disk
    ///   included). Only a call that is dropped at an await point (cancel) may
    ///   leave a `*.part` file behind; the service removes stale ones, and a
    ///   later call must succeed;
    /// * passes an I/O error of the write on in the error chain, so that the
    ///   hub can tell a full disk (`std::io::ErrorKind::StorageFull`);
    /// * returns `Err(MediaGone.into())` when the network says the file is
    ///   gone, and only then (see [`MediaGone`]);
    /// * asks `Host::transfer_is_manual` before any step that should happen
    ///   only at the user's request;
    /// * reports progress through `Host::transfer_progress` when it can, with
    ///   `total == None` when the size is not known (never `Some(0)`);
    /// * keeps any cache file of its own in the media folder under a name that
    ///   starts with `sticker-`, `pack-`, `thumb-` or `avatar-`, or ends in
    ///   `-preview`: the service never deletes those
    ///   (`StorageClass::Previews`).
    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String>;

    /// What the network supports; see `Features`. Must not block.
    fn features(&self) -> Features {
        Features::default()
    }

    /// Tells the network that the account listened to a voice message.
    /// Called by the hub only for incoming messages and only when the user
    /// allows it. The default does nothing, for networks without the notion.
    async fn mark_played(&self, _chat: &str, _message: &str) -> Result<()> {
        Ok(())
    }

    /// "Recording a voice message" on or off. The default reports it as
    /// typing, which is the closest thing every network has.
    async fn set_recording(&self, chat: &str, active: bool) -> Result<()> {
        self.set_typing(chat, active).await
    }

    /// Replaces the text of one of the account's own messages. On success
    /// the backend (or the network's echo) upserts the message with the new
    /// body and `edited == true`.
    async fn edit_text(&self, _chat: &str, _message: &str, _body: &str) -> Result<()> {
        bail!("This network cannot edit messages")
    }

    /// Deletes a message for everybody. On success the backend (or the
    /// network's echo) upserts it as `Content::Deleted` or removes it.
    async fn delete_message(&self, _chat: &str, _message: &str) -> Result<()> {
        bail!("This network cannot delete messages for everyone")
    }

    /// The chat was read here while the user does not send read receipts.
    /// Marks it read on the account, so that its other devices agree, without
    /// telling the senders, and drops any receipt of that chat still waiting
    /// to leave. The hub calls this instead of `mark_read` while
    /// `privacy.read_receipts` is off. The default does nothing, for networks
    /// that have no private form (Telegram).
    async fn mark_read_quietly(&self, _chat: &str) -> Result<()> {
        Ok(())
    }

    /// Writes a mute to the network; `until` as in `Request::SetChatMuted`. On
    /// success the backend upserts the chat with the new `muted` and
    /// `muted_until`. Called only with `Features::mute`.
    async fn set_muted(&self, _chat: &str, _until: Option<Timestamp>) -> Result<()> {
        bail!("This network cannot store a mute")
    }

    /// `Features::pin`. On success the backend upserts the chat.
    async fn set_pinned(&self, _chat: &str, _pinned: bool) -> Result<()> {
        bail!("This network cannot pin chats from here")
    }

    /// `Features::archive`. On success the backend upserts the chat.
    async fn set_archived(&self, _chat: &str, _archived: bool) -> Result<()> {
        bail!("This network cannot archive chats from here")
    }

    /// `Features::delete_chat`; see `Request::DeleteChat`. The backend takes
    /// the chat off the network; the hub removes it here after an `Ok`.
    async fn delete_chat(&self, _chat: &str) -> Result<()> {
        bail!("This network cannot delete chats from here")
    }

    /// `Features::contacts`; see `Request::ListContacts`.
    async fn contacts(&self, _query: Option<&str>) -> Result<Vec<Contact>> {
        Ok(Vec::new())
    }

    /// `Features::contacts`. Returns the id of the direct chat, after
    /// upserting it.
    async fn start_chat(&self, _contact: &str) -> Result<String> {
        bail!("This network cannot start a chat from here")
    }

    /// `Features::new_group`. Returns the id of the new chat, after upserting
    /// it.
    async fn create_group(&self, _name: &str, _members: &[String]) -> Result<String> {
        bail!("This network cannot create groups from here")
    }

    /// `Features::details`. `account` and `chat` of the answer are filled by
    /// the hub.
    async fn chat_details(&self, _chat: &str) -> Result<ChatDetails> {
        Ok(ChatDetails::default())
    }

    /// The settings changed. Called by the hub after every change that was
    /// stored, with the new values. A backend acts on what concerns it:
    /// WhatsApp sends "unavailable" at once when `privacy.online` went off
    /// while it shows as online; every backend runs its sticker `resume` when
    /// `stickers.import` went on. Must not block: start a task for anything
    /// that waits.
    fn settings_changed(&self, _settings: &Settings) {}

    /// Tells the account that a sticker was added to or removed from the
    /// favourites here, for protocols that keep favourites on the server.
    async fn sticker_favorite(&self, _file: &std::path::Path, _favorite: bool) -> Result<()> {
        Ok(())
    }
    /// Keeps a sticker of the library on the account, in whatever place the
    /// network offers for a user's own stickers (a pack of the user's where
    /// the network has them, else the favourites), so the user's other
    /// devices have it too. Called by the sticker sync, one sticker at a
    /// time. An error means this sticker could not be kept there.
    ///
    /// The daemon has to know which of the two places a network uses, to
    /// tell a copy from a favourite of the user's: a backend that keeps
    /// copies apart from the favourites is named in its
    /// `stickers::mirror_is_favorite`.
    async fn mirror_sticker(&self, file: &std::path::Path, _keywords: &[String]) -> Result<()> {
        self.sticker_favorite(file, true).await
    }
    /// Takes back what `mirror_sticker` did for this sticker.
    async fn unmirror_sticker(&self, file: &std::path::Path) -> Result<()> {
        self.sticker_favorite(file, false).await
    }
    /// Matrix: unlock encrypted history with the recovery key, a secret that is
    /// never formatted into a log line.
    async fn verify(&self, _recovery_key: &str) -> Result<()> {
        bail!("this account needs no verification")
    }
    /// Handles a call action. `CallAction::Start` returns the new call's id.
    async fn call(&self, _action: CallAction) -> Result<Option<String>> {
        bail!("calls are not supported here")
    }

    /// Account-wide capabilities (`Account::caps`). Asked after every state
    /// change of the account.
    fn caps(&self) -> Vec<String> {
        Vec::new()
    }

    fn limits(&self) -> AccountLimits {
        AccountLimits::default()
    }

    /// Sends one item and returns the network id of the message. The
    /// backend derives the network's send token from `options.local_id`
    /// and uses the same token every time it is called with the same
    /// `local_id`, so that a second try can never make a second message.
    /// "The network says it has that token already" is success. Errors
    /// carry `SendFailed`. The default serves the two kinds every backend
    /// had before this method existed.
    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        match item {
            Outgoing::Text { body, .. } => self.send_text(chat, body, options.reply_to.as_deref()).await,
            Outgoing::Media(media) => self.send_media(chat, media.clone()).await,
            _ => bail!("this kind of message is not supported here"),
        }
    }

    /// Uploads a file ahead of its turn and remembers it by `media.local_id`,
    /// for the `send` that follows. Sends nothing. A backend that leaves the
    /// default uploads inside `send`.
    async fn prepare(&self, _chat: &str, _media: &OutgoingMedia) -> Result<()> {
        Ok(())
    }

    /// One part of a message's media; for `Motion` the path also goes into
    /// `Media::motion_path`. The rules of `fetch_media` hold.
    async fn fetch_media_part(&self, chat: &str, message: &str, part: MediaPart) -> Result<String> {
        match part {
            MediaPart::Main => self.fetch_media(chat, message).await,
            _ => bail!("this part of the file is not supported here"),
        }
    }

    /// As `edit_text`, with the formatting of the new text. Also the caption
    /// of a photo, video or file.
    async fn edit_message(
        &self,
        chat: &str,
        message: &str,
        body: &str,
        _entities: Option<&[TextEntity]>,
    ) -> Result<()> {
        self.edit_text(chat, message, body).await
    }

    /// Fetches history around a message from the network and stores it
    /// (`Host::upsert_messages`). `Ok(false)`: the message cannot be
    /// reached.
    async fn load_around(&self, _chat: &str, _message: &str, _limit: u32) -> Result<bool> {
        bail!("history around a message is not supported here")
    }

    /// Fetches the history around an anchor that is not a message (`Time`,
    /// `FirstUnread`, `NextMention`, `NextReaction`), stores it, and returns
    /// the id of the message the window is built around. `Ok(None)`: the
    /// network has no such thing, or nothing is there; the hub answers from
    /// the store.
    async fn load_at(&self, _chat: &str, _anchor: &Anchor, _limit: u32) -> Result<Option<String>> {
        Ok(None)
    }

    /// As `load_at`, for the messages of one origin in the chat with oneself,
    /// any anchor. They are stored in that chat with `Message::origin` set.
    async fn load_origin(&self, _origin: &str, _anchor: &Anchor, _limit: u32) -> Result<Option<String>> {
        Ok(None)
    }

    async fn set_unread(&self, _chat: &str, _unread: bool) -> Result<()> {
        bail!("marking as unread is not supported here")
    }

    async fn clear_chat(&self, _chat: &str, _for_everyone: bool, _keep_starred: bool) -> Result<()> {
        bail!("clearing a chat is not supported here")
    }

    /// Leaves; with `delete` also takes the chat off the list.
    async fn leave_chat(&self, _chat: &str, _delete: bool) -> Result<()> {
        bail!("leaving a chat is not supported here")
    }

    /// `DeleteChat { for_everyone: true }`. `delete_chat` stays the form for
    /// this account only.
    async fn delete_chat_for_everyone(&self, _chat: &str) -> Result<()> {
        bail!("deleting a chat for everyone is not supported here")
    }

    async fn set_blocked(&self, _user: &str, _blocked: bool) -> Result<()> {
        bail!("blocking is not supported here")
    }

    async fn report(
        &self,
        _chat: &str,
        _messages: &[String],
        _option: Option<&str>,
        _text: Option<&str>,
    ) -> Result<ReportStep> {
        bail!("reporting is not supported here")
    }

    async fn set_draft(&self, _chat: &str, _text: Option<&str>) -> Result<()> {
        bail!("drafts are not supported here")
    }

    async fn chat_info(&self, _chat: &str) -> Result<ChatInfo> {
        bail!("chat information is not supported here")
    }

    async fn members(
        &self,
        _chat: &str,
        _query: Option<&str>,
        _filter: MemberFilter,
        _cursor: Option<&str>,
        _limit: u32,
    ) -> Result<MemberPage> {
        bail!("member lists are not supported here")
    }

    /// `Ok(None)`: the network has no such listing; the hub answers from
    /// the store.
    async fn shared(
        &self,
        _chat: &str,
        _kind: SharedKind,
        _cursor: Option<&str>,
        _limit: u32,
    ) -> Result<Option<Found>> {
        Ok(None)
    }

    async fn administer(&self, _chat: &str, _action: &AdminAction) -> Result<AdminResult> {
        bail!("administration is not supported here")
    }

    /// Returns the id of the new chat. `parent`: the community it is made in.
    #[allow(clippy::too_many_arguments)]
    async fn new_chat(
        &self,
        _kind: &str,
        _name: &str,
        _about: Option<&str>,
        _picture: Option<&std::path::Path>,
        _members: &[String],
        _settings: &ChatSettings,
        _parent: Option<&str>,
    ) -> Result<String> {
        bail!("creating chats is not supported here")
    }

    async fn invite_preview(&self, _link: &str) -> Result<ChatInfo> {
        bail!("invitations are not supported here")
    }

    /// Returns the id of the chat joined or asked for.
    async fn join_chat(&self, _link: &str, _accept: bool) -> Result<String> {
        bail!("joining is not supported here")
    }

    /// `for_everyone == false`: deletes for this account on the network. The
    /// default serves deletion for everybody through `delete_message`.
    async fn delete_messages(&self, chat: &str, messages: &[String], for_everyone: bool) -> Result<()> {
        if !for_everyone {
            bail!("deleting for oneself is not supported here");
        }
        for message in messages {
            self.delete_message(chat, message).await?;
        }
        Ok(())
    }

    /// A forward of the network's own, inside this account. Returns the
    /// new ids, in the order of `messages`. The hub copies instead when this
    /// is not supported.
    ///
    /// `local_ids`: one per message, in the same order, the ids of the
    /// pending rows. The send token of each comes from it, as in `send`, and
    /// a second try hands over the same ones: a backend whose request takes
    /// all messages at once passes one token for each, one that sends them
    /// one by one leaves out those it knows to have arrived
    /// (`Host::send_outcome`). `RetrySend` on one row calls this with that
    /// one message.
    async fn forward(
        &self,
        _chat: &str,
        _messages: &[String],
        _to: &str,
        _with_author: bool,
        _with_captions: bool,
        _local_ids: &[String],
    ) -> Result<Vec<String>> {
        bail!("forwarding is not supported here")
    }

    /// An empty `message` with `pinned == false`: unpin all of them. Never
    /// takes another pin off to make room.
    async fn pin_message(
        &self,
        _chat: &str,
        _message: &str,
        _pinned: bool,
        _duration: Option<u32>,
        _notify: bool,
        _only_me: bool,
    ) -> Result<()> {
        bail!("pinning messages is not supported here")
    }

    async fn star_messages(&self, _chat: &str, _messages: &[String], _starred: bool) -> Result<()> {
        bail!("starring is not supported here")
    }

    async fn message_info(&self, _chat: &str, _message: &str) -> Result<MessageInfo> {
        bail!("message information is not supported here")
    }

    /// `answer`: the ticks left on, when `Pressed::ask` asked.
    async fn press_button(
        &self,
        _chat: &str,
        _message: &str,
        _button: &str,
        _answer: Option<&[String]>,
    ) -> Result<Pressed> {
        bail!("buttons are not supported here")
    }

    async fn vote(&self, _chat: &str, _message: &str, _options: &[String]) -> Result<()> {
        bail!("polls are not supported here")
    }

    async fn close_poll(&self, _chat: &str, _message: &str) -> Result<()> {
        bail!("polls are not supported here")
    }

    async fn poll_voters(
        &self,
        _chat: &str,
        _message: &str,
        _option: &str,
        _cursor: Option<&str>,
    ) -> Result<MemberPage> {
        bail!("polls are not supported here")
    }

    async fn answer_event(&self, _chat: &str, _message: &str, _answer: &str) -> Result<()> {
        bail!("events are not supported here")
    }

    async fn mark_checklist(&self, _chat: &str, _message: &str, _item: &str, _done: bool) -> Result<()> {
        bail!("checklists are not supported here")
    }

    /// The chat on screen changed (`None`: none). The backend keeps the
    /// header line of that chat fresh (`Host::header`) and drops what it
    /// held for the previous one. Never fails.
    async fn watch(&self, _chat: Option<&str>) {}

    /// The network's own search. `chat == None`: the whole account.
    async fn search(
        &self,
        _chat: Option<&str>,
        _query: &str,
        _filter: &SearchFilter,
        _cursor: Option<&str>,
        _limit: u32,
    ) -> Result<Found> {
        bail!("searching the network is not supported here")
    }

    async fn account_page(&self, _page: AccountPageKind) -> Result<AccountPage> {
        bail!("this page is not supported here")
    }

    async fn account_action(&self, _action: &AccountAction) -> Result<()> {
        bail!("this is not supported here")
    }

    async fn set_chat_folder(&self, _chat: &str, _folder: &str, _member: bool) -> Result<()> {
        bail!("folders are not supported here")
    }

    /// Creates or changes a folder; returns its id.
    async fn edit_folder(&self, _folder: &Folder) -> Result<String> {
        bail!("folders are not supported here")
    }

    async fn delete_folder(&self, _folder: &str) -> Result<()> {
        bail!("folders are not supported here")
    }

    async fn order_folders(&self, _folders: &[String]) -> Result<()> {
        bail!("folders are not supported here")
    }

    /// Downloads the missing stickers of a pack of this account's network
    /// and reports each (`Host::sync_sticker`). `pack`: the part of
    /// `StickerPack::id` after the network.
    async fn fetch_pack(&self, _pack: &str) -> Result<()> {
        bail!("sticker packs are not supported here")
    }

    /// Installs or removes a pack that is native to this network.
    async fn install_pack(&self, _pack: &str, _installed: bool) -> Result<()> {
        bail!("sticker packs are not supported here")
    }

    /// Copies a pack of the library to this account as one pack of its own
    /// (`cap::PACKS_OWN`); `stickers` are in the pack's order. Returns the
    /// pack's id on the network, which `unmirror_pack` takes.
    async fn mirror_pack(&self, _pack: &StickerPack, _stickers: &[Sticker]) -> Result<String> {
        bail!("copying sticker packs is not supported here")
    }

    async fn unmirror_pack(&self, _remote: &str) -> Result<()> {
        bail!("copying sticker packs is not supported here")
    }

    async fn set_call_route(&self, _call: &str, _route: &str) -> Result<()> {
        bail!("call routes are not supported here")
    }

    // Each of the methods that follow is called only with the capability of
    // its request, so a default body is reached only by mistake.

    // Verification, recovery and networks inside an account.

    /// `action`, `target`: as `Request::Verification`. Returns the flow id.
    async fn verification(&self, _id: Option<&str>, _action: &str, _target: Option<&str>) -> Result<String> {
        bail!("verification is not supported here")
    }

    /// Returns (state, new key); see `Request::Recovery`. `password` and the
    /// key are secrets, never formatted into a log line.
    async fn recovery(&self, _action: &str, _password: Option<&str>) -> Result<(String, Option<String>)> {
        bail!("recovery is not supported here")
    }

    /// `LoginStart::Network`: called on the running backend of the account
    /// instead of a login factory.
    async fn login_network(&self, _ctx: LoginContext, _network: &str, _login: Option<&str>) -> Result<()> {
        bail!("connecting a network is not supported here")
    }

    async fn logout_network(&self, _network: &str, _login: &str) -> Result<()> {
        bail!("disconnecting a network is not supported here")
    }

    // Chats and contacts.

    /// Only for a network that keeps the lock itself (`cap::CHAT_LOCK` from
    /// the backend); the hub keeps it for the others and does not call this.
    async fn set_locked(&self, _chat: &str, _locked: bool) -> Result<()> {
        bail!("locking chats is not supported here")
    }

    /// `until`: as in `set_muted`.
    async fn mute_everyone(&self, _chat: &str, _until: Option<Timestamp>) -> Result<()> {
        bail!("muting mentions of everybody is not supported here")
    }

    /// `chats`: every pinned chat of that list, first one on top.
    async fn order_pinned(&self, _parent: Option<&str>, _archived: bool, _chats: &[String]) -> Result<()> {
        bail!("ordering pinned chats is not supported here")
    }

    /// Returns the id of the direct chat, after upserting it.
    async fn save_contact(&self, _contact: &ContactEdit) -> Result<String> {
        bail!("saving contacts is not supported here")
    }

    async fn remove_contact(&self, _user: &str) -> Result<()> {
        bail!("removing contacts is not supported here")
    }

    async fn close_stranger(&self, _chat: &str) -> Result<()> {
        Ok(())
    }

    async fn looks(&self) -> Result<Vec<Look>> {
        bail!("chat backgrounds are not supported here")
    }

    async fn set_look(&self, _chat: &str, _look: Option<&str>, _picture: Option<&std::path::Path>) -> Result<()> {
        bail!("chat backgrounds are not supported here")
    }

    async fn sounds(&self) -> Result<Vec<Sound>> {
        bail!("notification sounds are not supported here")
    }

    async fn add_sound(&self, _path: &std::path::Path) -> Result<()> {
        bail!("notification sounds are not supported here")
    }

    async fn set_chat_sound(&self, _chat: &str, _sound: Option<&str>) -> Result<()> {
        bail!("notification sounds are not supported here")
    }

    async fn boost(&self, _chat: &str) -> Result<()> {
        bail!("boosts are not supported here")
    }

    async fn statistics(&self, _chat: &str, _message: Option<&str>) -> Result<Statistics> {
        bail!("statistics are not supported here")
    }

    /// (day of the month, messages). `Ok(None)`: no such list; the hub counts
    /// in the store.
    async fn days(&self, _chat: &str, _month: &str) -> Result<Option<Vec<(u8, u32)>>> {
        Ok(None)
    }

    /// Files, newest first, and the next page.
    async fn pictures(&self, _user: &str, _cursor: Option<&str>) -> Result<(Vec<String>, Option<String>)> {
        bail!("older pictures are not supported here")
    }

    async fn saved_origins(&self, _cursor: Option<&str>) -> Result<(Vec<Chat>, Option<String>)> {
        bail!("origins are not supported here")
    }

    /// See `Request::ListLimitChats`.
    async fn limit_chats(&self, _limit: &str) -> Result<Vec<Chat>> {
        bail!("this list is not supported here")
    }

    /// Around an export of the whole account. `Ok(Some(t))` for `on`: the
    /// network makes this session wait until `t`; the hub asks again then.
    /// While it is on, history comes from the export's own session.
    async fn takeout(&self, _on: bool) -> Result<Option<Timestamp>> {
        Ok(None)
    }

    async fn import_chat(&self, _chat: &str, _path: &std::path::Path, _media: &[String]) -> Result<()> {
        bail!("importing history is not supported here")
    }

    // Addresses.

    /// Where an address of the network leads (`Request::OpenLink`). The default
    /// takes it to `start_chat`, for a backend that only knows people.
    async fn open_link(&self, link: &str) -> Result<Opened> {
        Ok(Opened { chat: self.start_chat(link).await?, ..Default::default() })
    }

    /// Made when it is asked for, and never put into `Message::link` by itself
    /// where making it costs a request.
    async fn message_link(&self, _chat: &str, _message: &str) -> Result<String> {
        bail!("message addresses are not supported here")
    }

    // Messages.

    async fn keep_message(&self, _chat: &str, _message: &str, _keep: bool) -> Result<()> {
        bail!("keeping messages is not supported here")
    }

    /// With `Reading::pending` the rest comes by `Host::reading`.
    async fn transcribe(&self, _chat: &str, _message: &str) -> Result<Reading> {
        bail!("transcripts are not supported here")
    }

    async fn translate(&self, _chat: &str, _messages: &[String], _to: &str) -> Result<Vec<Reading>> {
        bail!("translation is not supported here")
    }

    async fn edit_event(&self, _chat: &str, _message: &str, _event: &EventInfo) -> Result<()> {
        bail!("changing events is not supported here")
    }

    async fn event_guests(
        &self,
        _chat: &str,
        _message: &str,
        _answer: &str,
        _cursor: Option<&str>,
    ) -> Result<MemberPage> {
        bail!("events are not supported here")
    }

    async fn add_poll_option(&self, _chat: &str, _message: &str, _text: &str) -> Result<()> {
        bail!("adding options is not supported here")
    }

    async fn remove_poll_option(&self, _chat: &str, _message: &str, _option: &str) -> Result<()> {
        bail!("removing options is not supported here")
    }

    async fn add_checklist_items(&self, _chat: &str, _message: &str, _texts: &[String]) -> Result<()> {
        bail!("adding to checklists is not supported here")
    }

    /// Pictures already in `Host::media_dir`.
    async fn article(&self, _chat: &str, _message: &str) -> Result<Article> {
        bail!("reading pages is not supported here")
    }

    async fn effects(&self) -> Result<Vec<Effect>> {
        bail!("effects are not supported here")
    }

    /// Sends the first position and returns the id of the message. `local_id`:
    /// as in `send`.
    async fn live_start(&self, _chat: &str, _location: &Location, _seconds: u32, _local_id: &str) -> Result<String> {
        bail!("live location is not supported here")
    }

    async fn live_move(&self, _chat: &str, _message: &str, _location: &Location) -> Result<()> {
        bail!("live location is not supported here")
    }

    async fn live_stop(&self, _chat: &str, _message: &str) -> Result<()> {
        bail!("live location is not supported here")
    }

    // Bots and businesses.

    /// Returns (id of the answer, results, next page).
    async fn inline_query(
        &self,
        _chat: &str,
        _bot: &str,
        _query: &str,
        _cursor: Option<&str>,
    ) -> Result<(String, Vec<InlineResult>, Option<String>)> {
        bail!("inline bots are not supported here")
    }

    /// Returns the id of the message; `options.local_id` is always filled.
    async fn send_inline(&self, _chat: &str, _query: &str, _result: &str, _options: &SendOptions) -> Result<String> {
        bail!("inline bots are not supported here")
    }

    /// See `Request::ListBots`.
    async fn bots(&self) -> Result<Vec<Contact>> {
        bail!("this list is not supported here")
    }

    /// Items and the next page.
    async fn catalogue(&self, _chat: &str, _cursor: Option<&str>) -> Result<(Vec<Product>, Option<String>)> {
        bail!("catalogues are not supported here")
    }

    /// Lines and the sum.
    async fn order(&self, _chat: &str, _message: &str) -> Result<(Vec<Product>, Option<String>)> {
        bail!("orders are not supported here")
    }

    async fn quick_replies(&self) -> Result<Vec<QuickReply>> {
        bail!("quick replies are not supported here")
    }

    /// Returns the id of the first message. A reply without
    /// `QuickReply::more` never comes here: the hub sends its text.
    async fn send_quick_reply(&self, _chat: &str, _id: &str, _local_id: &str) -> Result<String> {
        bail!("quick replies are not supported here")
    }

    async fn save_quick_reply(&self, _reply: &QuickReply) -> Result<()> {
        bail!("quick replies are not supported here")
    }

    async fn delete_quick_reply(&self, _id: &str) -> Result<()> {
        bail!("quick replies are not supported here")
    }

    async fn agents(&self) -> Result<Vec<Agent>> {
        bail!("assigning chats is not supported here")
    }

    async fn assign_chat(&self, _chat: &str, _agent: Option<&str>) -> Result<()> {
        bail!("assigning chats is not supported here")
    }

    // Shared folders.

    /// Returns the address.
    async fn share_folder(&self, _folder: &str, _name: Option<&str>, _chats: &[String]) -> Result<String> {
        bail!("shared folders are not supported here")
    }

    async fn unshare_folder(&self, _folder: &str) -> Result<()> {
        bail!("shared folders are not supported here")
    }

    /// The folder and the chats it holds (`Contact::chat` for those I am in).
    async fn preview_folder(&self, _link: &str) -> Result<(Folder, Vec<Contact>)> {
        bail!("shared folders are not supported here")
    }

    async fn join_folder(&self, _link: &str, _chats: &[String]) -> Result<()> {
        bail!("shared folders are not supported here")
    }

    async fn leave_folder(&self, _folder: &str, _chats: &[String]) -> Result<()> {
        bail!("shared folders are not supported here")
    }

    // Stickers and GIFs. `fetch_pack` also takes `name:<short name>` in place
    // of an id, and serves `ViewPack`.

    /// Packs and the next page; `StickerPack::on` is ignored.
    async fn find_packs(&self, _query: &str, _cursor: Option<&str>) -> Result<(Vec<StickerPack>, Option<String>)> {
        bail!("searching packs is not supported here")
    }

    /// Reports what it finds (`Host::sync_sticker`) and returns the ids of
    /// the stickers in the library.
    async fn find_stickers(&self, _query: &str) -> Result<Vec<String>> {
        bail!("searching stickers is not supported here")
    }

    async fn attached_stickers(&self, _chat: &str, _message: &str) -> Result<Vec<StickerPack>> {
        bail!("stickers of a picture are not supported here")
    }

    /// The packs of the account in their new order, as the part of
    /// `StickerPack::id` after the network.
    async fn order_packs(&self, _packs: &[String]) -> Result<()> {
        bail!("ordering packs is not supported here")
    }

    async fn archive_pack(&self, _pack: &str, _archived: bool) -> Result<()> {
        bail!("putting packs away is not supported here")
    }

    /// `None`: all of them.
    async fn remove_recent_sticker(&self, _sticker: Option<&Sticker>) -> Result<()> {
        Ok(())
    }

    /// `Outgoing::Pack`: `cap::SEND_PACK`. Returns the id of the message.
    async fn send_pack(
        &self,
        _chat: &str,
        _pack: &StickerPack,
        _stickers: &[Sticker],
        _options: &SendOptions,
    ) -> Result<String> {
        bail!("sending packs is not supported here")
    }

    /// An empty `query`: the saved ones.
    async fn gifs(&self, _query: &str, _cursor: Option<&str>) -> Result<(Vec<Gif>, Option<String>)> {
        bail!("GIFs are not supported here")
    }

    async fn save_gif(&self, _chat: &str, _message: &str, _on: bool) -> Result<()> {
        bail!("saving GIFs is not supported here")
    }

    // Stories. New ones arrive by `Host::story`.

    /// `shelf`, `cursor`: as `Request::GetStories`; the ones of the day come
    /// from the store and are asked here only when `Host::story` gave no
    /// content for them.
    async fn stories(&self, _peer: &str, _shelf: &str, _cursor: Option<&str>) -> Result<(Vec<Story>, Option<String>)> {
        bail!("stories are not supported here")
    }

    /// `account` is filled by the hub.
    async fn story_rules(&self) -> Result<StoryRules> {
        bail!("posting stories is not supported here")
    }

    /// Called only while read receipts are allowed.
    async fn see_story(&self, _peer: &str, _id: &str) -> Result<()> {
        bail!("stories are not supported here")
    }

    async fn react_story(&self, _peer: &str, _id: &str, _emoji: &str) -> Result<()> {
        bail!("reactions to stories are not supported here")
    }

    async fn mute_stories(&self, _peer: &str, _muted: bool) -> Result<()> {
        bail!("muting stories is not supported here")
    }

    /// Returns the id of the story.
    async fn post_story(&self, _post: &StoryPost) -> Result<String> {
        bail!("posting stories is not supported here")
    }

    async fn edit_story(
        &self,
        _id: &str,
        _caption: Option<&str>,
        _audience: Option<&str>,
        _users: &[String],
    ) -> Result<()> {
        bail!("changing stories is not supported here")
    }

    async fn delete_story(&self, _id: &str) -> Result<()> {
        bail!("deleting stories is not supported here")
    }

    async fn keep_story(&self, _id: &str, _keep: bool) -> Result<()> {
        bail!("keeping stories is not supported here")
    }

    async fn story_views(&self, _id: &str, _cursor: Option<&str>) -> Result<MemberPage> {
        bail!("viewers are not supported here")
    }

    // Call links.

    async fn create_call_link(&self, _video: bool) -> Result<String> {
        bail!("call links are not supported here")
    }

    async fn preview_call_link(&self, _link: &str) -> Result<CallLinkInfo> {
        bail!("call links are not supported here")
    }

    // `Request::SetProxy` has no method: the hub keeps the address with
    // `Host::save_secret(account, "proxy", ..)` and starts the backend again,
    // which reads it in `connect`.
}

pub type BackendRef = Arc<dyn Backend>;

/// Handed to a login flow: where to report steps and how to read user input.
pub struct LoginContext {
    pub host: HostRef,
    /// Identifier the new account will get.
    pub account: String,
    pub flow: u64,
    /// Text typed by the user after a `LoginStep::NeedInput`. Closed when the
    /// user cancels.
    pub input: async_channel::Receiver<String>,
}

impl LoginContext {
    pub fn step(&self, step: LoginStep) {
        self.host.login_step(self.flow, step);
    }

    pub fn working(&self, message: &str) {
        self.step(LoginStep::Working { message: message.to_string() });
    }

    /// Asks the user for text and waits for it.
    pub async fn ask(&self, prompt: &str) -> Result<String> {
        self.step(LoginStep::NeedInput { prompt: prompt.to_string() });
        match self.input.recv().await {
            Ok(text) => Ok(text),
            Err(_) => bail!("cancelled"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use anyhow::{Context, Error};

    use super::*;

    #[test]
    fn a_wait_is_named_in_whole_units() {
        let text = |seconds| RetryAfter(Duration::from_secs(seconds)).to_string();
        for (seconds, wait) in [
            (0, "1 second"),
            (1, "1 second"),
            (119, "119 seconds"),
            (120, "2 minutes"),
            (7199, "119 minutes"),
            (7200, "2 hours"),
        ] {
            assert_eq!(text(seconds), format!("The network asks to wait {wait}"));
        }
    }

    #[test]
    fn what_a_backend_reports_is_told_apart_under_its_context() {
        let gone: Error = Err::<(), _>(MediaGone).context("downloading").unwrap_err();
        assert!(gone.downcast_ref::<MediaGone>().is_some() && gone.downcast_ref::<Refused>().is_none());
        let refused: Error = Err::<(), _>(Refused("The file is too large".into())).context("sending").unwrap_err();
        assert_eq!(refused.downcast_ref::<Refused>().unwrap().to_string(), "The file is too large");
        let wait: Error = RetryAfter(Duration::from_secs(5)).into();
        assert_eq!(wait.downcast_ref::<RetryAfter>().unwrap().0, Duration::from_secs(5));
    }

    #[test]
    fn send_failed_downcasts_through_anyhow() {
        let failed = SendFailed { code: fail::SLOW_MODE, detail: Some("wait a minute".into()), retry_at: Some(60_000) };
        let error = anyhow::Error::from(failed).context("sending to the group");
        let found = error.downcast_ref::<SendFailed>().unwrap();
        assert_eq!((found.code, found.retry_at), (fail::SLOW_MODE, Some(60_000)));
        assert!(format!("{error:#}").contains("wait a minute"));
        assert!(error.downcast_ref::<RetryAfter>().is_none());

        let bare = SendFailed { code: fail::OFFLINE, detail: None, retry_at: None };
        assert_eq!(bare.to_string(), "send failed (offline)");
    }

    /// A host that offers only what every host must.
    struct Bare;

    impl Host for Bare {
        fn account_state(&self, _: &str, _: AccountState) {}
        fn account_profile(&self, _: &str, _: &str, _: Option<&str>) {}
        fn account_needs_verification(&self, _: &str, _: bool) {}
        fn upsert_chat(&self, _: Chat) {}
        fn get_chat(&self, _: &str, _: &str) -> Option<Chat> {
            None
        }
        fn remove_chat(&self, _: &str, _: &str) {}
        fn upsert_message(&self, _: Message, _: bool) {}
        fn upsert_messages(&self, _: Vec<Message>) {}
        fn get_message(&self, _: &str, _: &str, _: &str) -> Option<Message> {
            None
        }
        fn remove_message(&self, _: &str, _: &str, _: &str) {}
        fn typing(&self, _: &str, _: &str, _: Vec<String>) {}
        fn call(&self, _: CallInfo) {}
        fn login_step(&self, _: u64, _: LoginStep) {}
        fn add_sticker(&self, _: &std::path::Path, _: bool, _: Timestamp) {}
        fn data_dir(&self, _: &str) -> PathBuf {
            PathBuf::new()
        }
        fn media_dir(&self, _: &str) -> PathBuf {
            PathBuf::new()
        }
        fn save_secret(&self, _: &str, _: &str, _: &str) {}
        fn load_secret(&self, _: &str, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn a_host_keeps_no_identity_by_default() {
        // What is said of it is lost, so a backend must not take it as kept.
        Bare.alias_message("a", "c", "m0", "m");
        Bare.rename_chat("a", "c0", "c", None);
        assert!(!Bare.keeps_identity());
    }
}
