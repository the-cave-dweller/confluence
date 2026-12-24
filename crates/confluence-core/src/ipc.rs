//! Wire protocol between the daemon and its clients.
//!
//! One JSON object per line over a Unix stream socket. A client sends
//! `Frame::Req`; the daemon answers each with one `Frame::Res` carrying the
//! same id, and pushes `Frame::Ev` to every connected client as things change.

use serde::{Deserialize, Serialize};

use crate::model::*;

pub const PROTOCOL_VERSION: u32 = 1;

/// Names the service lists in `Reply::Hello.features`. An interface sends a
/// request of a group only when the group's name is in the list; a service
/// that does not know a request answers `Reply::Error`.
///
/// There is no list of all of them here: the service keeps its own, of what it
/// really implements.
pub mod feature {
    /// `ListTransfers`, `CancelTransfer`, `Event::Transfer`, `Media::state`,
    /// and downloads decided by the service.
    pub const TRANSFERS: &str = "transfers";
    /// `GetSettings`, `SetSettings`, `NetworkHint`, `Event::Settings`.
    pub const SETTINGS: &str = "settings";
    /// `StorageUsage`, `ClearStorage`, `DropMedia`, `SetChatKeepMedia`,
    /// `Event::MediaRemoved`.
    pub const STORAGE: &str = "storage";
    /// `MarkPlayed`, `Message::played`.
    pub const PLAYED: &str = "played";
    /// Voice messages are checked and converted by the service, and audio
    /// files sent to WhatsApp get a format and a MIME type it takes.
    pub const VOICE_GUARD: &str = "voice_guard";
    /// `Resend`, `OutgoingMedia::reply_to`, `SendSticker::reply_to`.
    pub const RESEND: &str = "resend";
    /// `EditMessage`, `DeleteMessage`.
    pub const EDIT: &str = "edit";
    /// `Forward`.
    pub const FORWARD: &str = "forward";
    /// `SearchMessages`, `ListMedia`.
    pub const SEARCH: &str = "search";
    /// `Typing::voice`, `Event::Recording`.
    pub const RECORDING: &str = "recording";
    /// `SetChatMuted`, `Chat::muted_until`, `Chat::muted_here`.
    pub const MUTE: &str = "mute";
    /// The settings groups `notifications` (all six keys), `service`,
    /// `stickers`, `accounts`, and `privacy.online`, are honoured. Also
    /// `ReconnectAccount`.
    pub const SWITCHES: &str = "switches";
    /// `SetChatPinned`, `SetChatArchived`, `DeleteChat`.
    pub const CHATS: &str = "chats";
    /// `ListContacts`, `StartChat`, `CreateGroup`.
    pub const CONTACTS: &str = "contacts";
    /// `ChatDetails`.
    pub const DETAILS: &str = "details";
    /// `LinkPreview`, `privacy.link_previews`.
    pub const LINK_PREVIEWS: &str = "link_previews";
    /// `Message::replaces`.
    pub const REPLACES: &str = "replaces";
}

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
    Typing {
        account: String,
        chat: String,
        active: bool,
        /// The user is recording a voice message rather than typing.
        #[serde(default)]
        voice: bool,
    },
    /// Asks for a message's file because the user wants it now: it goes to
    /// the front of the download queue and ignores the automatic rules and
    /// a stored `MediaState` of `Failed`, `Gone` or `Declined`.
    /// Answers when the download ends: `Reply::Ok` (the message was re-sent
    /// in `Event::Messages` with its `path`), or `Reply::Error` (failed,
    /// gone, cancelled, account not connected). A second request for a
    /// message that is already queued joins the same download. When the
    /// message has a `path` whose file is missing, the path is cleared and
    /// the file fetched again. Progress comes in `Event::Transfer`.
    ///
    /// When the file is already here, the answer is `Reply::Ok` at once and
    /// the service marks the file as used now (sets its modification time),
    /// so that the automatic deletion counts its age from the last use.
    /// Interfaces send the request for that purpose too, whenever they
    /// start playing a file or show it in a viewer.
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
    SendSticker {
        account: String,
        chat: String,
        sticker: String,
        /// Message the sticker answers.
        #[serde(default)]
        reply_to: Option<String>,
    },
    /// Returns `Reply::Transfers`: every transfer that is waiting or running.
    /// Interfaces ask after every connection to the service (the first and
    /// each reconnection, replacing what they knew); changes follow in
    /// `Event::Transfer`.
    ListTransfers,
    /// Stops a download or an upload. Unknown transfers are not an error.
    /// A cancelled download leaves `Media::state == Declined`, so that the
    /// service does not start it again by itself. An upload can be
    /// cancelled only on an account with `Features::upload_progress` and
    /// while its last report had `done < total`; otherwise the answer is
    /// `Reply::Error` ("Too late to cancel") and nothing changes: once the
    /// bytes have left, the message may already be delivered. A cancelled
    /// upload leaves its pending message as `Delivery::Failed` with `error`
    /// "Cancelled".
    CancelTransfer { account: String, chat: String, message: String },
    /// Marks a voice or audio message as listened to: sets
    /// `Message::played`, re-sends the message, marks its file as used now
    /// (like `FetchMedia` does), and tells the network when
    /// `Settings::privacy.played` allows. Idempotent.
    MarkPlayed { account: String, chat: String, message: String },
    /// Returns `Reply::Settings`.
    GetSettings,
    /// Changes some settings. `changes` is a JSON object shaped like
    /// `Settings` that holds only the keys to set, for example
    /// `{"storage": {"images_days": 7}}`; keys that are absent keep their
    /// values, keys the service does not know are ignored. The service
    /// merges it into the settings it has (objects key by key, any other
    /// value replaces), normalises the result, stores it, applies it at once
    /// (a cleaning pass starts when the storage part changed), sends
    /// `Event::Settings` to every interface and returns `Reply::Settings`
    /// with what it kept.
    ///
    /// A value of `null` takes the key away: an entry of a map
    /// (`{"notifications": {"accounts": {"whatsapp-1": null}}}`) is removed,
    /// any other key goes back to its default. This is the only way an entry
    /// leaves a map, since a merge alone cannot delete.
    ///
    /// `Reply::Error`, with nothing changed and no event, when `changes` is
    /// not an object, when a key has a value of the wrong type, or when the
    /// settings file cannot be written.
    ///
    /// The whole object is never sent, so that two interfaces, or an
    /// interface that knows fewer keys than the service, cannot overwrite
    /// what they did not mean to touch.
    SetSettings { changes: serde_json::Value },
    /// An interface's own reading of "is this connection metered". Used
    /// only while the service cannot ask NetworkManager.
    NetworkHint { metered: bool },
    /// Returns `Reply::Storage` with `freed == 0`. May take a second on a full
    /// cache: it walks the folders. The answer also carries
    /// `StorageUsage::chats`.
    StorageUsage,
    /// Deletes downloaded files now and returns `Reply::Storage` with the
    /// new figures. `classes`: which clearable classes (others are
    /// ignored). `older_than_days`: only files last used at least that
    /// many days ago, 0 = all. `account`: only that account's files. Kept
    /// in any case: files of messages that are pending or failed, files
    /// with a protected name (`StorageClass::Previews`), the `*.part` files
    /// of an account that has a download running, and files of the
    /// outgoing folder that no message points at yet and that are younger
    /// than 10 minutes (a recording or a conversion in progress).
    /// Conversations marked `keep_media` are NOT spared: this is the user's
    /// explicit order. The messages lose their `path` and become
    /// `MediaState::Remote`.
    ClearStorage {
        classes: Vec<StorageClass>,
        #[serde(default)]
        older_than_days: u32,
        #[serde(default)]
        account: Option<String>,
    },
    /// Deletes one message's downloaded file from this device and re-sends
    /// the message without `path` and with `MediaState::Declined`, so that
    /// the service does not fetch it again by itself. The message stays.
    /// Refused for a file outside the service's media folders.
    DropMedia { account: String, chat: String, message: String },
    /// Sets `Chat::keep_media`; the chat is re-sent in `Event::Chat`.
    SetChatKeepMedia { account: String, chat: String, keep: bool },
    /// Sends a failed message again and returns `Reply::Sent` with the pending
    /// message. With `as_file == false` it is the SAME row, put back to
    /// pending under the same `local-…` id, so that the backend sends it with
    /// the same token and a message that did arrive the first time cannot
    /// arrive twice. With `as_file == true` the failed row is removed and a
    /// new pending one is made, because what is sent is then another message:
    /// a media message as a plain file (`MediaKind::File`, or `Audio` for a
    /// voice message), for when it could not leave as what it was. Either way
    /// the message goes through the same checks as any send, so an `Audio` for
    /// WhatsApp still gets a type WhatsApp takes.
    Resend {
        account: String,
        chat: String,
        message: String,
        #[serde(default)]
        as_file: bool,
    },
    /// Replaces the text of one of the account's own messages
    /// (`Features::edit`).
    EditMessage { account: String, chat: String, message: String, body: String },
    /// `for_everyone == false`: removes the message from this device only
    /// (also the way to discard a failed message; the file of a failed message
    /// is deleted with it when it lies in the service's outgoing folder and no
    /// other message points at it; the same goes for the recording of any own
    /// voice message deleted here, on every network). `true`: asks the network
    /// to delete it for all (`Features::delete`); the message then becomes
    /// `Content::Deleted` or disappears, as the network reports.
    DeleteMessage {
        account: String,
        chat: String,
        message: String,
        #[serde(default)]
        for_everyone: bool,
    },
    /// Sends a copy of a message to another conversation, of the same or
    /// another account. Media is fetched first when it is not here. Returns
    /// `Reply::Sent` with the pending copy.
    Forward { account: String, chat: String, message: String, to_account: String, to_chat: String },
    /// Returns `Reply::Messages`, newest first (by `ts`, then by `id`):
    /// messages whose text or caption contains `query` (case-insensitive),
    /// in one chat or, with `chat == None`, in the whole account. `more`
    /// tells whether another page exists. The next page is asked with
    /// `before` and `before_id` set to the `ts` and `id` of the last message
    /// received: several messages can share one timestamp, and `before`
    /// alone (everything with a smaller `ts`) would skip the rest of them.
    SearchMessages {
        account: String,
        #[serde(default)]
        chat: Option<String>,
        query: String,
        #[serde(default)]
        before: Option<Timestamp>,
        /// With `before`: also return the messages of that very timestamp
        /// whose id sorts before this one.
        #[serde(default)]
        before_id: Option<String>,
        limit: u32,
    },
    /// Returns `Reply::Messages`, newest first (by `ts`, then by `id`): the
    /// media messages of a chat whose kind is in `kinds` (empty = every
    /// kind), from the store. Used by the viewers to page and by the
    /// shared-media page. Paged like `SearchMessages`.
    ListMedia {
        account: String,
        chat: String,
        #[serde(default)]
        kinds: Vec<MediaKind>,
        #[serde(default)]
        before: Option<Timestamp>,
        #[serde(default)]
        before_id: Option<String>,
        limit: u32,
    },
    /// Mutes or unmutes a chat. `until`: `None` unmutes; `Some(0)` mutes
    /// without an end; `Some(t)` with `t > 0` mutes until that time
    /// (milliseconds, as every `Timestamp`). With `Features::mute` the hub
    /// calls `Backend::set_muted` and the chat changes when the network
    /// confirms (the backend upserts it); a network that refuses is a
    /// `Reply::Error`. Without it the hub stores the mute itself
    /// (`Chat::muted_here`). Either way the chat is re-sent in `Event::Chat`
    /// and its notification, if one is shown, is withdrawn.
    SetChatMuted {
        account: String,
        chat: String,
        #[serde(default)]
        until: Option<Timestamp>,
    },
    /// `Features::pin`. The chat is re-sent when the network confirms.
    SetChatPinned { account: String, chat: String, pinned: bool },
    /// `Features::archive`.
    SetChatArchived { account: String, chat: String, archived: bool },
    /// `Features::delete_chat`. Takes the conversation off the account's list
    /// on the network, for this account only and never for the other side
    /// (Matrix: leave and forget the room; WhatsApp: delete the chat;
    /// Telegram: delete the dialog for oneself), then removes it and its
    /// stored messages here (`Event::ChatRemoved`). Its downloaded files go
    /// with it. Interfaces ask before sending it.
    DeleteChat { account: String, chat: String },
    /// Returns `Reply::Contacts`: the contacts of an account whose name or
    /// `detail` contains `query` (all of them, capped at 500, when it is
    /// `None` or empty), by name. When `query` looks like an address the
    /// network can resolve (a phone number, an @username, a Matrix id) and
    /// nothing matches, the answer holds one contact made from it
    /// (`Features::contacts`).
    ListContacts {
        account: String,
        #[serde(default)]
        query: Option<String>,
    },
    /// Opens the direct chat with a contact, creating it when there is none,
    /// and returns `Reply::Chat`. `contact` is a `Contact::id`
    /// (`Features::contacts`).
    StartChat { account: String, contact: String },
    /// Creates a group and returns `Reply::Chat`. `members` are `Contact::id`s
    /// (`Features::new_group`).
    CreateGroup { account: String, name: String, members: Vec<String> },
    /// Returns `Reply::ChatDetails` (`Features::details`). Asked when a
    /// conversation opens and when its details page opens; there is no event,
    /// the interface asks again.
    ChatDetails { account: String, chat: String },
    /// Returns `Reply::LinkPreview`. `preview` is `None` while
    /// `privacy.link_previews` is off, for an address that is not `http` or
    /// `https`, and for a page that gives nothing. The service keeps what it
    /// fetched for seven days, so asking again costs nothing. It never fetches
    /// by itself.
    LinkPreview { url: String },
    /// Drops the account's connection and restores it, as a restart of the
    /// service would for that account alone. Answers `Reply::Ok` as soon as
    /// the reconnection has started; the state follows in `Event::Account`.
    /// `Reply::Error` with `The account is paused` while
    /// `accounts.connect.<id>` is off, and with the usual text for an unknown
    /// account. An account that needs to be linked again stays so. Listed
    /// under `feature::SWITCHES`.
    ReconnectAccount { account: String },
    /// Stops the daemon.
    Quit,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Error { message: String },
    Hello {
        version: u32,
        daemon: String,
        /// Optional parts of the protocol this service implements: names
        /// from `ipc::feature`. Empty from a service older than this list.
        #[serde(default)]
        features: Vec<String>,
    },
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
    Transfers { transfers: Vec<Transfer> },
    Settings {
        settings: Settings,
        #[serde(default)]
        status: ServiceStatus,
    },
    /// `freed`: bytes deleted by the request that this answers.
    Storage {
        usage: StorageUsage,
        #[serde(default)]
        freed: u64,
    },
    Chat { chat: Chat },
    Contacts { contacts: Vec<Contact> },
    ChatDetails { details: ChatDetails },
    LinkPreview {
        #[serde(default)]
        preview: Option<LinkPreview>,
    },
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
    /// A transfer started, advanced or ended. While running, at most four
    /// a second per transfer.
    Transfer { transfer: Transfer },
    /// The settings changed (from any interface, or because an account was
    /// removed), or the status did (metered connection, converter found).
    Settings {
        settings: Settings,
        #[serde(default)]
        status: ServiceStatus,
    },
    /// Downloaded files were deleted in bulk (cleaning, "clear now"). The
    /// messages were updated in the store but are NOT re-sent one by one:
    /// an interface checks the messages it shows and treats a `path` whose
    /// file is missing as not downloaded. A file that is in use, a track
    /// loaded in the player or a page open in a viewer, keeps its form
    /// until it is unloaded or closed.
    MediaRemoved { freed: u64, files: u32 },
    /// Display names of the users recording a voice message in a chat;
    /// empty when nobody is. Independent of `Event::Typing`.
    Recording { account: String, chat: String, users: Vec<String> },
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// The name an object goes by on the wire, after it went there and came
    /// back unchanged inside its frame.
    fn sent(frame: Frame, tag: &str) -> String {
        let line = serde_json::to_string(&frame).unwrap();
        let back: Frame = serde_json::from_str(&line).unwrap();
        let (first, second) = (serde_json::from_str::<Value>(&line).unwrap(), serde_json::to_value(&back).unwrap());
        assert_eq!(first, second);
        first["body"][tag].as_str().unwrap().to_string()
    }

    #[test]
    fn new_requests_cross_the_wire() {
        let (a, c, m) = (|| "demo-1".to_string(), || "ana".to_string(), || "m1".to_string());
        let changes = json!({
            "storage": { "images_days": 7 },
            "notifications": { "accounts": { "whatsapp-1": null } },
        });
        let requests = [
            ("typing", Request::Typing { account: a(), chat: c(), active: true, voice: true }),
            ("send_sticker", Request::SendSticker { account: a(), chat: c(), sticker: "s".into(), reply_to: Some(m()) }),
            ("list_transfers", Request::ListTransfers),
            ("cancel_transfer", Request::CancelTransfer { account: a(), chat: c(), message: m() }),
            ("mark_played", Request::MarkPlayed { account: a(), chat: c(), message: m() }),
            ("get_settings", Request::GetSettings),
            ("set_settings", Request::SetSettings { changes }),
            ("network_hint", Request::NetworkHint { metered: true }),
            ("storage_usage", Request::StorageUsage),
            (
                "clear_storage",
                Request::ClearStorage {
                    classes: vec![StorageClass::Images, StorageClass::Voice],
                    older_than_days: 30,
                    account: Some(a()),
                },
            ),
            ("drop_media", Request::DropMedia { account: a(), chat: c(), message: m() }),
            ("set_chat_keep_media", Request::SetChatKeepMedia { account: a(), chat: c(), keep: true }),
            ("resend", Request::Resend { account: a(), chat: c(), message: m(), as_file: true }),
            ("edit_message", Request::EditMessage { account: a(), chat: c(), message: m(), body: "b".into() }),
            ("delete_message", Request::DeleteMessage { account: a(), chat: c(), message: m(), for_everyone: true }),
            (
                "forward",
                Request::Forward { account: a(), chat: c(), message: m(), to_account: "matrix-1".into(), to_chat: "!r".into() },
            ),
            (
                "search_messages",
                Request::SearchMessages {
                    account: a(),
                    chat: None,
                    query: "wine".into(),
                    before: Some(1000),
                    before_id: Some(m()),
                    limit: 50,
                },
            ),
            (
                "list_media",
                Request::ListMedia {
                    account: a(),
                    chat: c(),
                    kinds: vec![MediaKind::Image, MediaKind::Video],
                    before: None,
                    before_id: None,
                    limit: 50,
                },
            ),
            ("set_chat_muted", Request::SetChatMuted { account: a(), chat: c(), until: Some(0) }),
            ("set_chat_pinned", Request::SetChatPinned { account: a(), chat: c(), pinned: true }),
            ("set_chat_archived", Request::SetChatArchived { account: a(), chat: c(), archived: true }),
            ("delete_chat", Request::DeleteChat { account: a(), chat: c() }),
            ("list_contacts", Request::ListContacts { account: a(), query: Some("an".into()) }),
            ("start_chat", Request::StartChat { account: a(), contact: "luis".into() }),
            ("create_group", Request::CreateGroup { account: a(), name: "g".into(), members: vec!["luis".into()] }),
            ("chat_details", Request::ChatDetails { account: a(), chat: c() }),
            ("link_preview", Request::LinkPreview { url: "https://example.org/".into() }),
            ("reconnect_account", Request::ReconnectAccount { account: a() }),
        ];
        for (name, body) in requests {
            assert_eq!(sent(Frame::Req { id: 7, body }, "method"), name);
        }
    }

    #[test]
    fn new_replies_cross_the_wire() {
        let transfer = Transfer {
            account: "demo-1".into(),
            chat: "ana".into(),
            message: "m1".into(),
            upload: false,
            state: TransferState::Running,
            done: 10,
            total: Some(20),
            error: None,
        };
        let item = StorageItem { class: StorageClass::Images, bytes: 10, files: 1, clearable: true };
        let usage = StorageUsage {
            items: vec![item],
            free: Some(1 << 40),
            chats: vec![ChatStorage { account: "demo-1".into(), chat: "ana".into(), bytes: 10, files: 1 }],
        };
        let details = ChatDetails { members: vec![Member::default()], online: Some(true), ..ChatDetails::default() };
        let hello = Reply::Hello {
            version: PROTOCOL_VERSION,
            daemon: "0.2.0".into(),
            features: vec![feature::TRANSFERS.into(), feature::SWITCHES.into()],
        };
        let replies = [
            ("hello", hello),
            ("transfers", Reply::Transfers { transfers: vec![transfer] }),
            ("settings", Reply::Settings { settings: Settings::default(), status: ServiceStatus::default() }),
            ("storage", Reply::Storage { usage, freed: 5 }),
            ("chat", Reply::Chat { chat: Chat { muted: true, muted_until: Some(5), ..Chat::default() } }),
            ("contacts", Reply::Contacts { contacts: vec![Contact::default()] }),
            ("chat_details", Reply::ChatDetails { details }),
            ("link_preview", Reply::LinkPreview { preview: Some(LinkPreview::default()) }),
        ];
        for (name, body) in replies {
            assert_eq!(sent(Frame::Res { id: 7, body }, "reply"), name);
        }
    }

    #[test]
    fn new_events_cross_the_wire() {
        let transfer = Transfer {
            account: "demo-1".into(),
            chat: "ana".into(),
            message: "local-1-1".into(),
            upload: true,
            state: TransferState::Failed,
            done: 0,
            total: None,
            error: Some("Cancelled".into()),
        };
        let events = [
            ("transfer", Event::Transfer { transfer }),
            ("settings", Event::Settings { settings: Settings::default(), status: ServiceStatus::default() }),
            ("media_removed", Event::MediaRemoved { freed: 10, files: 1 }),
            ("recording", Event::Recording { account: "demo-1".into(), chat: "ana".into(), users: vec!["Ana".into()] }),
        ];
        for (name, body) in events {
            assert_eq!(sent(Frame::Ev { body }, "event"), name);
        }
    }

    #[test]
    fn what_older_programs_send_is_still_understood() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        assert!(matches!(
            request(json!({ "method": "typing", "account": "a", "chat": "c", "active": true })),
            Request::Typing { active: true, voice: false, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "send_sticker", "account": "a", "chat": "c", "sticker": "s" })),
            Request::SendSticker { reply_to: None, .. }
        ));
        let media = json!({ "kind": "voice", "path": "/v.ogg", "mime": null, "caption": null, "duration_ms": 1, "waveform": [] });
        let Request::SendMedia { media, .. } =
            request(json!({ "method": "send_media", "account": "a", "chat": "c", "media": media }))
        else {
            panic!()
        };
        assert_eq!((media.reply_to, media.local_id), (None, None));

        // The answer of service 0.1.0.
        let hello = json!({ "reply": "hello", "version": 1, "daemon": "0.1.0" });
        assert!(matches!(
            serde_json::from_value(hello).unwrap(),
            Reply::Hello { version: PROTOCOL_VERSION, features, .. } if features.is_empty()
        ));
    }

    #[test]
    fn the_optional_parts_of_a_request_can_be_left_out() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        assert!(matches!(
            request(json!({ "method": "clear_storage", "classes": ["images"] })),
            Request::ClearStorage { older_than_days: 0, account: None, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "resend", "account": "a", "chat": "c", "message": "m" })),
            Request::Resend { as_file: false, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "delete_message", "account": "a", "chat": "c", "message": "m" })),
            Request::DeleteMessage { for_everyone: false, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "search_messages", "account": "a", "query": "q", "limit": 5 })),
            Request::SearchMessages { chat: None, before: None, before_id: None, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "list_media", "account": "a", "chat": "c", "limit": 5 })),
            Request::ListMedia { kinds, before: None, before_id: None, .. } if kinds.is_empty()
        ));
        assert!(matches!(
            request(json!({ "method": "set_chat_muted", "account": "a", "chat": "c" })),
            Request::SetChatMuted { until: None, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "list_contacts", "account": "a" })),
            Request::ListContacts { query: None, .. }
        ));
    }
}
