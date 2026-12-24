//! Wire protocol between the daemon and its clients.
//!
//! One JSON object per line over a Unix stream socket. A client sends
//! `Frame::Req`; the daemon answers each with one `Frame::Res` carrying the
//! same id, and pushes `Frame::Ev` to every connected client as things change.

use serde::{Deserialize, Serialize};

use crate::model::*;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Req { id: u64, body: Request },
    Res { id: u64, body: Reply },
    Ev { body: Event },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    /// Returns `Reply::Hello`.
    Hello,
    /// Returns `Reply::Accounts`.
    ListAccounts,
    /// Signs out and deletes the account's local data.
    RemoveAccount { account: String },
    /// Returns `Reply::Flow`; progress follows in `Event::Login`.
    Login { start: LoginStart },
    LoginInput { flow: u64, text: String },
    LoginCancel { flow: u64 },
    /// Matrix: unlock encrypted history with the recovery key.
    Verify { account: String, recovery_key: String },
    /// Returns `Reply::Chats`; all accounts when `account` is `None`.
    ListChats { account: Option<String> },
    /// Returns `Reply::Messages` with up to `limit` messages older than
    /// `before`, newest last. Messages that share a time always come in
    /// the same page, which can make it longer than `limit`: asking again
    /// with the time of the oldest message received misses nothing.
    GetMessages { account: String, chat: String, before: Option<Timestamp>, limit: u32 },
    /// Asks the network for history older than what is stored. New messages
    /// arrive as `Event::Messages`.
    LoadOlder { account: String, chat: String },
    /// Returns `Reply::Sent` with the pending message.
    SendText { account: String, chat: String, body: String, reply_to: Option<String> },
    SendMedia { account: String, chat: String, media: OutgoingMedia },
    React { account: String, chat: String, message: String, emoji: String },
    MarkRead { account: String, chat: String },
    Typing { account: String, chat: String, active: bool },
    /// Downloads a message's media; the message is re-sent in `Event::Messages`.
    FetchMedia { account: String, chat: String, message: String },
    /// Tells the daemon which chat is on screen, so it does not notify for it.
    Focus { chat: Option<(String, String)> },
    /// Returns `Reply::Call` for `CallAction::Start`.
    Call { account: String, action: CallAction },
    /// Returns `Reply::Calls`.
    ListCalls,
    /// Returns `Reply::Stickers`: the whole library.
    ListStickers,
    /// Adds a received sticker to the library as a favourite, downloading it
    /// first when needed.
    ///
    /// `network` names where it is kept: the sticker is filed under that
    /// network and its accounts are told, so it also shows on the user's
    /// other devices there. Without it, the network of the message is used.
    SaveSticker {
        account: String,
        chat: String,
        message: String,
        #[serde(default)]
        network: Option<Protocol>,
    },
    /// Adds stickers from a file: an image, a `.wastickers` or `.zip` pack, or
    /// a folder of images. Returns `Reply::Imported`.
    ImportStickers { path: String },
    /// Files a sticker of the library under a network as well: it becomes
    /// a favourite and that network's accounts are told.
    ///
    /// With `favorite` it also becomes a favourite, here and there; without
    /// it, it is only kept on the network as the sticker sync would.
    FileSticker {
        sticker: String,
        network: Protocol,
        #[serde(default)]
        favorite: bool,
    },
    /// Takes a sticker out of a network: its accounts are told to drop it
    /// where they can, and it is not put back there. It stays in the
    /// library.
    UnfileSticker { sticker: String, network: Protocol },
    /// Whether a Telegram login can start without API credentials from the
    /// user, because the daemon has a pair built in or remembered. Answered
    /// with `Reply::Flag`.
    TelegramApi,
    /// Writes the given stickers to a pack file (a `.zip` this program
    /// and others can import), with their packs, emojis and favourites.
    /// Returns `Reply::Imported` with how many were written.
    ExportStickers { stickers: Vec<String>, path: String },
    SetStickerFavorite { sticker: String, favorite: bool },
    RemoveSticker { sticker: String },
    /// Returns `Reply::StickerSync`.
    StickerSyncStatus,
    /// Turns the sticker sync on or off. Turning it on copies everything
    /// that is missing and keeps copying what appears later. Returns
    /// `Reply::StickerSync`.
    SetStickerSync { enabled: bool },
    /// Turns the sticker sync off and removes the copies it made from the
    /// networks. Returns `Reply::StickerSync`.
    UndoStickerSync,
    /// Sends a sticker of the library. Returns `Reply::Sent`.
    SendSticker { account: String, chat: String, sticker: String },
    /// Stops the daemon.
    Quit,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Error { message: String },
    Hello { version: u32, daemon: String },
    Accounts { accounts: Vec<Account> },
    Chats { chats: Vec<Chat> },
    /// `more` is false when the store holds nothing older.
    Messages { messages: Vec<Message>, more: bool },
    Flow { flow: u64 },
    Sent { message: Message },
    Call { call: String },
    Calls { calls: Vec<CallInfo> },
    Stickers { stickers: Vec<Sticker> },
    Imported { count: u32 },
    StickerSync { status: StickerSyncStatus },
    Flag { value: bool },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Account { account: Account },
    AccountRemoved { account: String },
    Chat { chat: Chat },
    ChatRemoved { account: String, chat: String },
    /// New or changed messages of one chat.
    Messages { account: String, chat: String, messages: Vec<Message> },
    MessageRemoved { account: String, chat: String, message: String },
    Typing { account: String, chat: String, users: Vec<String> },
    Login { flow: u64, step: LoginStep },
    Call { call: CallInfo },
    /// The sticker library changed; ask for it again.
    Stickers,
    /// The sticker sync advanced or changed state.
    StickerSync { status: StickerSyncStatus },
    /// A notification was clicked: bring this chat to the front.
    OpenChat { account: String, chat: String },
}
