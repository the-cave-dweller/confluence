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
    fn upsert_messages(&self, messages: Vec<Message>);
    fn get_message(&self, account: &str, chat: &str, id: &str) -> Option<Message>;
    fn remove_message(&self, account: &str, chat: &str, id: &str);

    /// Display names of the users typing in a chat; empty when nobody is.
    fn typing(&self, account: &str, chat: &str, users: Vec<String>);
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
    /// message with the path and returns it.
    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String>;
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
