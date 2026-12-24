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
    /// Matrix: unlock encrypted history with the recovery key.
    async fn verify(&self, _recovery_key: &str) -> Result<()> {
        bail!("this account needs no verification")
    }
    /// Handles a call action. `CallAction::Start` returns the new call's id.
    async fn call(&self, _action: CallAction) -> Result<Option<String>> {
        bail!("calls are not supported here")
    }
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
}
