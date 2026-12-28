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
    /// Exclusive WhatsApp routes in accounts.whatsapp and accounts.whatsapp_service.
    pub const WHATSAPP_MODE: &str = "whatsapp_mode";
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
    /// `Account::caps`, `Chat::caps`, `Chat::limits`, `Message::actions`.
    pub const CAPS: &str = "caps";
    /// `SetChatUnread`, `ClearChat`, `LeaveChat`, `SetBlocked`, `Report`,
    /// `SetDraft`, `DeleteChat::for_everyone`, and the chat fields
    /// `marked_unread`, `membership`, `closed`, `blocked`.
    pub const CHAT_ACTIONS: &str = "chat_actions";
    /// `ChatInfo`, `ListMembers`, `ListShared`, `Administer`, `JoinChat`,
    /// `InvitePreview`, `NewChat`.
    pub const INFO: &str = "info";
    /// `DeleteMessages`, `ForwardMessages`, `PinMessage`, `ListPinned`,
    /// `StarMessage`, `ListStarred`, `MessageInfo`, `PressButton`.
    pub const ACTIONS: &str = "actions";
    /// `GetMessagesAround`.
    pub const AROUND: &str = "around";
    /// `Send`, `RetrySend`, `Message::send`, the durable outgoing queue.
    pub const OUTBOX: &str = "outbox";
    /// Hand the complete attachment selection to the service in one request.
    pub const SEND_FILES: &str = "send_files";
    /// The new `Content` variants, `VotePoll`, `ClosePoll`, `PollVoters`,
    /// `AnswerEvent`, `MarkChecklist`, and the message fields `entities`,
    /// `reply`, `forwarded`, `preview`, `buttons`.
    pub const KINDS: &str = "kinds";
    /// `Media::quality`, `Media::motion`, `Message::album`,
    /// `Message::frozen`, `Chat::replaces`, `Chat::mirror`,
    /// `FetchMedia::part`.
    pub const IDENTITY: &str = "identity";
    /// `Event::Header`, `Event::Activity`.
    pub const PRESENCE: &str = "presence";
    /// `Search`.
    pub const FIND: &str = "find";
    /// `AccountPage`, `AccountAction`.
    pub const ACCOUNT_PAGES: &str = "account_pages";
    /// `ListFolders`, `SetChatFolder`, `EditFolder`, `DeleteFolder`,
    /// `OrderFolders`, `Event::Folders`, `Chat::folders`.
    pub const FOLDERS: &str = "folders";
    /// `ListStickerPacks`, `FetchPack`, `SetPackNetwork`, `SetPackFolder`,
    /// `EditStickerFolder`, `Sticker::pack_id`, `stickers.grouping`.
    pub const PACKS: &str = "packs";
    /// Local pack names, `SetPackAlias`, `StickerPack::original_title`.
    pub const PACK_ALIASES: &str = "pack_aliases";
    /// The additions to `CallInfo`, `CallSettings` and `CallAction`, and
    /// `SetCallRoute`.
    pub const CALL_DETAIL: &str = "call_detail";
    // A request belongs to exactly one of these names.
    /// `TestCallSound`.
    pub const CALL_SOUND_TEST: &str = "call_sound_test";
    /// `ListCallLog`.
    pub const CALL_LOG: &str = "call_log";
    /// `CreateCallLink`, `PreviewCallLink`, `CallAction::Join`.
    pub const CALL_LINKS: &str = "call_links";
    /// `Verification`, `Recovery`, `Event::Verification`.
    pub const VERIFICATION: &str = "verification";
    /// `LoginStart::Network`, `LogoutNetwork`, `BridgeState::login`.
    pub const NETWORKS: &str = "networks";
    /// `SetLocked`, `SetPasscode`, `Unlock`, `Lock`, the settings `lock.*`,
    /// `ServiceStatus::passcode`, `locked`.
    pub const LOCK: &str = "lock";
    /// `NewChat` of kind "community", `NewChat::parent`,
    /// `AdminAction::Children`.
    pub const COMMUNITIES: &str = "communities";
    /// `ListStories`, `GetStories`, `SeeStory`, `ReactStory`, `MuteStories`,
    /// `PostStory`, `EditStory`, `DeleteStory`, `KeepStory`, `StoryViews`,
    /// `Event::Stories`, `SendOptions::story`, the setting `stories.notify`.
    pub const STORIES: &str = "stories";
    /// `OrderPinned`.
    pub const CHAT_ORDER: &str = "chat_order";
    /// `ManageChats`.
    pub const MANAGE_CHATS: &str = "manage_chats";
    /// `Anchor::NextMention`, `Anchor::NextReaction`.
    pub const MENTIONS: &str = "mentions";
    /// `ListScheduled`, `Chat::scheduled`, `ListEffects`, and the options
    /// `send_as`, `when_online`, `effect`, `preview_size`, `preview_above`,
    /// `reply_chat` of `SendOptions`, `PinMessage::only_me`.
    pub const SEND_CHOICES: &str = "send_choices";
    /// `Transcribe`, `Translate`, `SetChatTranscribe`, `Event::Reading`.
    pub const READINGS: &str = "readings";
    /// `KeepMessage`, `Message::kept`.
    pub const KEEP: &str = "keep";
    /// `SaveContact`, `RemoveContact`, `CloseStranger`, `Chat::stranger`.
    pub const CONTACTS_EDIT: &str = "contacts_edit";
    /// `ListGifs`, `SaveGif`, `Outgoing::Gif`.
    pub const GIFS: &str = "gifs";
    /// `ViewPack`, `FindPacks`, `FindStickers`, `AttachedStickers`,
    /// `EditPack`, `OrderPacks`, `ArchivePack`, `MakeSticker`,
    /// `RemoveRecentSticker`, `Outgoing::Pack`.
    pub const PACK_TOOLS: &str = "pack_tools";
    /// `OpenLink`, `MessageLink`, `ReadCode`, the fields `message`, `pack`
    /// and `draft` of `Reply::Chat`.
    pub const LINKS: &str = "links";
    /// `InlineQuery`, `SendInline`, `ListBots`, `Chat::commands`,
    /// `PressButton::answer`, `Reply::Pressed::ask`.
    pub const INLINE: &str = "inline";
    /// `EditEvent`, `EventGuests`, `AddPollOption`, `RemovePollOption`,
    /// `AddChecklistItems`, `OpenArticle`.
    pub const KIND_TOOLS: &str = "kind_tools";
    /// `StartLive`, `StopLive`.
    pub const LIVE_LOCATION: &str = "live_location";
    /// `Statistics`, `Boost`, `ChatInfo::boosts`.
    pub const STATISTICS: &str = "statistics";
    /// `ShareFolder`, `PreviewFolder`, `JoinFolder`, `LeaveFolder`.
    pub const SHARED_FOLDERS: &str = "shared_folders";
    /// `ListSaved`, `GetMessagesAround::origin`, `SearchFilter::tag`,
    /// `SearchScope::Posts`.
    pub const SAVED: &str = "saved";
    /// `Days`, `ListPictures`, `ListMemberChanges`, `MemberFilter::Past`.
    pub const BROWSE: &str = "browse";
    /// `ListLooks`, `SetLook`, `ListSounds`, `AddSound`, `SetChatSound`,
    /// `SetChatMuted::everyone`.
    pub const LOOKS: &str = "looks";
    /// `Catalogue`, `Order`, `QuickReplies`, `SendQuickReply`,
    /// `SaveQuickReply`, `DeleteQuickReply`, `ListAgents`, `AssignChat`,
    /// `AccountPageKind::Business`.
    pub const BUSINESS: &str = "business";
    /// `AccountAction::LoadHistory`.
    pub const HISTORY: &str = "history";
    /// `ExportChat`, `CancelExport`, `ImportChat`, `Event::Export`.
    pub const EXPORT: &str = "export";
    /// `SetProxy`, `ListLimitChats` and the account actions that came later:
    /// `RenameSession`, `ChangeSession`, `ApproveLogin`, `Password`,
    /// `ExportKeys`, `ImportKeys`, `ChangePhone`, `TwoStepEmail`,
    /// `RecoverPassword`, `ResetPassword`, `Names`.
    pub const ACCOUNT_TOOLS: &str = "account_tools";
}

/// The text of `Reply::Error` when an action needs the account's password:
/// the interface asks for it and sends the same action again with
/// `password` filled. Compared whole, never shown as it is.
pub const PASSWORD_NEEDED: &str = "Your password is needed";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Req { id: u64, body: Request },
    Res { id: u64, body: Reply },
    Ev { body: Event },
}

/// A local file as seen by the picker, before applying any send options.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChosenFile {
    pub path: String,
    pub kind: MediaKind,
    pub mime: Option<String>,
}

/// User intent only. The service owns permissions, ordering, captions and
/// grouping. The selection keeps its id across a lost response.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileSelection {
    pub local_id: String,
    pub files: Vec<ChosenFile>,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub as_files: bool,
    #[serde(default)]
    pub as_voice: bool,
    pub reply_to: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    /// Returns `Reply::Hello`.
    Hello {
        /// Names of `ipc::feature` this interface understands. Without
        /// `feature::KINDS` the hub sends the new variants of `Content` as
        /// `Unsupported`.
        #[serde(default)]
        understands: Vec<String>,
    },
    /// Returns `Reply::Accounts`.
    ListAccounts,
    /// Signs out and deletes the account's local data.
    RemoveAccount { account: String },
    /// Returns `Reply::Flow`; progress follows in `Event::Login`.
    Login { start: LoginStart },
    /// `text` may be a password: never formatted into a log line.
    LoginInput { flow: u64, text: String },
    LoginCancel { flow: u64 },
    /// Matrix: unlock encrypted history with the recovery key, which is a
    /// secret, never formatted into a log line.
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
    /// All files are accepted into the local queue together or none are.
    /// Returns Reply::Sent with the first message. Network delivery follows.
    SendFiles { account: String, chat: String, selection: FileSelection },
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
    ///
    /// `part`: the film of a motion photo (`Media::motion`) is fetched apart.
    FetchMedia {
        account: String,
        chat: String,
        message: String,
        #[serde(default)]
        part: MediaPart,
    },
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
    /// message. With `as_file == false` it is `RetrySend`: the SAME row, put
    /// back to pending under the same `local-…` id, so that the backend sends
    /// it with the same token and a message that did arrive the first time
    /// cannot arrive twice. With `as_file == true` the failed row is removed and
    /// a new pending one is made, because what is sent is then another message:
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
    EditMessage {
        account: String,
        chat: String,
        message: String,
        body: String,
        /// Formatting of `body`. `None`: from an interface that does not
        /// know about it; the hub then keeps the formatting of the part of
        /// the text that did not change.
        #[serde(default)]
        entities: Option<Vec<TextEntity>>,
    },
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
        /// Only mentions of everybody (`cap::CHAT_MUTE_EVERYONE`); the mute
        /// of the chat itself stays as it is.
        #[serde(default)]
        everyone: bool,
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
    DeleteChat {
        account: String,
        chat: String,
        /// `cap::CHAT_DELETE_ALL`: also for the other side of a direct
        /// chat, or destroys the group or channel for all its members.
        #[serde(default)]
        for_everyone: bool,
    },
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

    // -- chat management --
    /// Marks a chat unread or read by hand. With `cap::CHAT_UNREAD` the
    /// network is told; else the hub keeps it. `unread == false` does not
    /// send read receipts: `MarkRead` does that.
    SetChatUnread { account: String, chat: String, unread: bool },
    /// Empties the history and keeps the chat (`cap::CHAT_CLEAR`). The
    /// stored messages and their files go too. `keep_starred`: starred
    /// messages stay, where the network can do that.
    ClearChat {
        account: String,
        chat: String,
        #[serde(default)]
        for_everyone: bool,
        #[serde(default)]
        keep_starred: bool,
    },
    /// Leaves a group, channel or room (`cap::CHAT_LEAVE`). `delete == false`:
    /// the chat stays listed with `Membership::Left` where the network keeps
    /// it, else it goes. `delete == true`: leave, then `DeleteChat`. In a chat
    /// I asked to join (`Membership::Requested`) it takes the request back,
    /// without any capability.
    LeaveChat {
        account: String,
        chat: String,
        #[serde(default)]
        delete: bool,
    },
    /// Does one thing to several chats: what a selection of the list, "Mark
    /// all as read" or "Mute all" of a folder sends. The hub works through the
    /// list in its order, one request to a network at a time and 1 second
    /// apart, and stops an account at its first answer that is a wait or a
    /// refusal of the account. A chat without the capability is refused
    /// without asking. Returns `Reply::Managed` at the end, which can take
    /// minutes: each chat shows its change by `Event::Chat` before.
    ManageChats { chats: Vec<Target>, act: ChatAct },
    /// The pinned chats of an account in their new order (`cap::CHAT_ORDER`):
    /// every pinned chat of that list exactly once. `archived`: those of the
    /// archive. `parent`: the pinned topics of that forum.
    OrderPinned {
        account: String,
        #[serde(default)]
        archived: bool,
        #[serde(default)]
        parent: Option<String>,
        chats: Vec<String>,
    },
    /// Locks a chat or takes the lock off. Locking needs a passcode
    /// (`ServiceStatus::passcode`) and unlocking needs the service to be
    /// unlocked; else `Reply::Error`.
    SetLocked { account: String, chat: String, locked: bool },
    /// Sets, changes (`current` and `new`) or removes (`new == None`) the
    /// passcode of this program. Removing it takes off the locks the hub keeps
    /// itself. Both are secrets, never formatted into a log line. A passcode
    /// that a phone uses for its own locked chats cannot be used here: it
    /// never leaves the phone.
    SetPasscode {
        #[serde(default)]
        current: Option<String>,
        #[serde(default)]
        new: Option<String>,
    },
    /// `code` is a secret, never formatted into a log line. A wrong one is
    /// `Reply::Error`; after five wrong ones the service takes no other for 30
    /// seconds.
    Unlock { code: String },
    /// Locks now.
    Lock,
    /// Saves somebody as a contact, or changes how they are saved. One of
    /// `user` (a `Contact::id`, `Member::id` or the id of a direct chat) and
    /// `phone`. Returns `Reply::Chat` with the chat of that person. Never used
    /// for a whole address book.
    SaveContact {
        account: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        phone: Option<String>,
        first: String,
        #[serde(default)]
        last: Option<String>,
        /// Only I see it.
        #[serde(default)]
        note: Option<String>,
        /// File of a picture only I see; `Some("")` removes it.
        #[serde(default)]
        picture: Option<String>,
        /// They get my number. Off unless the user chose it.
        #[serde(default)]
        share_my_phone: bool,
    },
    RemoveContact { account: String, user: String },
    /// Closes the bar of `Chat::stranger`.
    CloseStranger { account: String, chat: String },
    /// `Chat::transcribe`. Kept by the hub.
    SetChatTranscribe { account: String, chat: String, on: bool },
    /// Returns `Reply::Looks`.
    ListLooks { account: String },
    /// `look`: a `Look::id`; `picture`: a file as background. Neither: back to
    /// the usual look. The other side sees it: say so.
    SetLook {
        account: String,
        chat: String,
        #[serde(default)]
        look: Option<String>,
        #[serde(default)]
        picture: Option<String>,
    },
    /// Returns `Reply::Sounds`.
    ListSounds { account: String },
    /// Returns `Reply::Sounds` with the new one in it.
    AddSound { account: String, path: String },
    /// `sound`: as `Chat::sound`.
    SetChatSound {
        account: String,
        chat: String,
        #[serde(default)]
        sound: Option<String>,
    },
    /// One boost of mine for this group or channel (`cap::CHAT_BOOST`).
    Boost { account: String, chat: String },
    /// Writes a chat to a folder: from the store, and from the network what
    /// the store lacks. `chat == None`: the whole account
    /// (`cap::ACCOUNT_EXPORT`). Not for a chat whose
    /// `ChatSettings::limited_sharing` or `protect` is on. Answers `Reply::Ok`
    /// once it has begun; the rest is `Event::Export`.
    ExportChat {
        account: String,
        #[serde(default)]
        chat: Option<String>,
        path: String,
        /// Pictures, films and files too.
        #[serde(default)]
        media: bool,
        /// "html" (also when empty) or "json".
        #[serde(default)]
        format: String,
    },
    CancelExport {
        account: String,
        #[serde(default)]
        chat: Option<String>,
    },
    /// Brings in the history another program wrote (`cap::CHAT_IMPORT`).
    /// `path`: its text file; `media`: the files it names. Cannot be undone.
    ImportChat { account: String, chat: String, path: String, media: Vec<String> },
    /// Business accounts: returns `Reply::Agents`.
    ListAgents { account: String },
    /// `agent == None`: nobody.
    AssignChat {
        account: String,
        chat: String,
        #[serde(default)]
        agent: Option<String>,
    },
    /// Blocks or unblocks a user. `user` is a `Member::id`, a
    /// `Contact::id`, or the id of a direct chat.
    SetBlocked { account: String, user: String, blocked: bool },
    /// Reports a chat or some of its messages. Returns `Reply::Report`;
    /// while `done` is false, the interface shows the step and sends the
    /// request again with `option` or `text` filled. `block` and `leave`
    /// are carried out once it is done.
    Report {
        account: String,
        chat: String,
        #[serde(default)]
        messages: Vec<String>,
        #[serde(default)]
        option: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        block: bool,
        #[serde(default)]
        leave: bool,
    },
    /// Stores the unsent text of a chat. `None` or empty clears it.
    SetDraft { account: String, chat: String, text: Option<String> },

    // -- information and administration --
    /// Returns `Reply::ChatInfo`. Changes arrive as `Event::ChatInfo` while
    /// the chat is the focused one.
    ChatInfo { account: String, chat: String },
    /// Returns `Reply::Members`. `cursor` is `next` of the previous page.
    ListMembers {
        account: String,
        chat: String,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        filter: MemberFilter,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },
    /// Returns `Reply::Found` (only `messages`, `next`, `total`): what was
    /// shared in a chat, newest first. From the network with
    /// `cap::INFO_SHARED`, else from the store.
    ListShared {
        account: String,
        chat: String,
        kind: SharedKind,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },
    /// Returns `Reply::Admin`. The chat is re-sent in `Event::Chat` and
    /// `Event::ChatInfo` when the network confirms.
    Administer { account: String, chat: String, action: AdminAction },
    /// The changes of the members of a group (added, joined, left, removed,
    /// promoted, demoted), newest first: its service lines, from the store.
    /// Returns `Reply::Messages`.
    ListMemberChanges {
        account: String,
        chat: String,
        #[serde(default)]
        before: Option<Timestamp>,
        limit: u32,
    },
    /// Returns `Reply::Statistics`: of a chat, or of one post of it.
    Statistics {
        account: String,
        chat: String,
        #[serde(default)]
        message: Option<String>,
    },
    /// All pictures a person or chat had, newest first. Returns
    /// `Reply::Pictures`. `user`: as in `SetBlocked`, or the id of a group.
    ListPictures {
        account: String,
        user: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// What a business sells (`cap::INFO_CATALOGUE`). Returns
    /// `Reply::Catalogue`.
    Catalogue {
        account: String,
        chat: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// The lines of the order that a message (`Card` of kind "order") holds.
    /// Returns `Reply::Catalogue`.
    Order { account: String, chat: String, message: String },
    /// Verifies a session of mine or a person. `action`: "start" (`target`:
    /// `None` = my other sessions, a `Session::id`, or a user id), "accept",
    /// "emoji", "match", "mismatch", "scan" (`target`: what their code says,
    /// base64), "cancel". `id`: the flow, for all but "start". Returns
    /// `Reply::Verification`; the rest is `Event::Verification`.
    Verification {
        account: String,
        #[serde(default)]
        id: Option<String>,
        action: String,
        #[serde(default)]
        target: Option<String>,
    },
    /// The recovery key of an account. `action`: "state", "enable", "reset",
    /// "disable", "reset_identity". `password` is a secret, never formatted
    /// into a log line, asked for after `PASSWORD_NEEDED`. Returns
    /// `Reply::Recovery`.
    Recovery {
        account: String,
        action: String,
        #[serde(default)]
        password: Option<String>,
    },
    /// Signs out of a network inside an account.
    LogoutNetwork { account: String, network: String, login: String },
    /// Creates a group, channel or community and returns `Reply::Chat`.
    /// Supersedes `CreateGroup`, which stays as the short form.
    NewChat {
        account: String,
        /// "group", "channel", "community".
        kind: String,
        name: String,
        #[serde(default)]
        about: Option<String>,
        #[serde(default)]
        picture: Option<String>,
        #[serde(default)]
        members: Vec<String>,
        #[serde(default)]
        settings: ChatSettings,
        /// A group made inside this community (`cap::ADMIN_CHILDREN` there).
        #[serde(default)]
        parent: Option<String>,
    },
    /// Opens an address of a network inside the program: a message, a chat, a
    /// pack, a text to send. Returns `Reply::Chat`, with what to do there in
    /// its other fields; `Reply::Error` when the address belongs to something
    /// this program cannot show (the browser then does). Nothing is joined or
    /// sent by it: a chat I am not in comes as `Membership::Visitor` or not at
    /// all, and `InvitePreview` is next.
    OpenLink { account: String, link: String },
    /// The address of a message, made now (`cap::MSG_LINK`). Returns
    /// `Reply::Link`.
    MessageLink { account: String, chat: String, message: String },
    /// Reads the square code in a picture. Returns `Reply::Code`. Everything
    /// in it stays data: what it says is shown before it is used.
    ReadCode { path: String },
    /// Returns `Reply::ChatInfo` for an invitation link or code, without
    /// joining (`cap::NEW_JOIN`).
    InvitePreview { account: String, link: String },
    /// Joins by link, code, public name, or (for `Membership::Invited`)
    /// chat id. Returns `Reply::Chat`; `membership` tells whether an admin
    /// must approve first. `accept == false` declines an invitation.
    JoinChat {
        account: String,
        link: String,
        #[serde(default = "yes")]
        accept: bool,
    },

    // -- messages --
    /// Returns `Reply::Window`: up to `before` messages before the anchor,
    /// the anchor, and up to `after` messages after it, oldest first. When
    /// the anchor is not stored the hub asks the network
    /// (`Backend::load_around`) before answering.
    GetMessagesAround {
        account: String,
        chat: String,
        anchor: Anchor,
        before: u32,
        after: u32,
        /// In the chat with oneself: only the messages of this origin
        /// (`ListSaved`, `Message::origin`).
        #[serde(default)]
        origin: Option<String>,
    },
    /// Sends anything. Returns `Reply::Sent` with the pending message at
    /// once; the rest is the outgoing queue. `SendText`, `SendMedia` and
    /// `SendSticker` stay and go through the same queue.
    Send {
        account: String,
        chat: String,
        item: Outgoing,
        #[serde(default)]
        options: SendOptions,
    },
    /// Returns `Reply::Messages`: my messages that wait for their time in this
    /// chat (`SendPhase::Scheduled`), the next one first. Sent now by
    /// `RetrySend`, taken back by `DeleteMessages`; another time is a new one
    /// and the old one taken back.
    ListScheduled { account: String, chat: String },
    /// Returns `Reply::Effects`.
    ListEffects { account: String },
    /// Shows my position in this chat for `seconds` (`cap::SEND_LIVE`), kept
    /// up to date by the service. Returns `Reply::Sent`. `Reply::Error` when
    /// the position cannot be had.
    StartLive { account: String, chat: String, seconds: u32 },
    StopLive { account: String, chat: String, message: String },
    /// Results of a bot for what is being written. `bot`: its @name. The hub
    /// waits 400 ms after the last one before it asks. Returns
    /// `Reply::Inline`.
    InlineQuery {
        account: String,
        chat: String,
        bot: String,
        query: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// Sends one of them. `query`: the `id` of `Reply::Inline`; `result`:
    /// `InlineResult::id`. Returns `Reply::Sent`.
    SendInline {
        account: String,
        chat: String,
        query: String,
        result: String,
        #[serde(default)]
        options: SendOptions,
    },
    /// The automated accounts the network itself offers (`cap::BOTS`). Returns
    /// `Reply::Contacts`.
    ListBots { account: String },
    /// Returns `Reply::QuickReplies`.
    QuickReplies { account: String },
    /// Sends one. Returns `Reply::Sent` with its first message.
    SendQuickReply { account: String, chat: String, id: String },
    /// Both return `Reply::QuickReplies`.
    SaveQuickReply { account: String, reply: QuickReply },
    DeleteQuickReply { account: String, id: String },
    /// Tries a failed or waiting message again now: the same row, the same
    /// send token. Returns `Reply::Sent`.
    RetrySend { account: String, chat: String, message: String },
    /// Deletes several messages. `for_everyone == false`: for this account
    /// (`action::DELETE_ME`), on this device only (`action::HIDE`), or
    /// unsent (`action::DISCARD`), whichever each message offers.
    DeleteMessages {
        account: String,
        chat: String,
        messages: Vec<String>,
        #[serde(default)]
        for_everyone: bool,
    },
    /// Forwards messages, in their order and with their albums whole, to
    /// one or more chats of any account. Returns `Reply::Forwarded` at once,
    /// with one pending row for EVERY message in every target. The rows are
    /// rows of the outgoing queue like any other: they stay pending until
    /// the network answered, and are tried again with the same ids.
    ForwardMessages {
        account: String,
        chat: String,
        messages: Vec<String>,
        to: Vec<Target>,
        /// Keep the original author visible, where the target can.
        #[serde(default = "yes")]
        with_author: bool,
        #[serde(default = "yes")]
        with_captions: bool,
        /// A text sent to each target after the forwarded messages.
        #[serde(default)]
        comment: Option<String>,
    },
    /// `cap::MSG_PIN`. `duration`: one of `ChatLimits::pin_durations`. An
    /// empty `message` with `pinned == false` unpins every message. At
    /// `ChatLimits::pinned_messages` the hub refuses a further pin; no
    /// backend takes an older one off by itself. "Replace the oldest pin" is
    /// two requests of the interface.
    PinMessage {
        account: String,
        chat: String,
        message: String,
        pinned: bool,
        #[serde(default)]
        duration: Option<u32>,
        /// Tell the members.
        #[serde(default)]
        notify: bool,
        /// Not for the other side (`cap::MSG_PIN_ME`).
        #[serde(default)]
        only_me: bool,
    },
    /// Keeps a message in a chat with a timer, or lets it go.
    KeepMessage { account: String, chat: String, message: String, keep: bool },
    /// A voice or round message as text. Returns `Reply::Readings`; while
    /// `pending`, `Event::Reading` brings the rest.
    Transcribe { account: String, chat: String, message: String },
    /// `to`: a language ("es"). Returns `Reply::Readings`. The text of the
    /// messages goes to the network's own service, nowhere else.
    Translate { account: String, chat: String, messages: Vec<String>, to: String },
    /// Returns `Reply::Messages`: the pinned messages, newest first.
    ListPinned { account: String, chat: String },
    StarMessage { account: String, chat: String, messages: Vec<String>, starred: bool },
    /// Returns `Reply::Found` (only `messages`, `next`): starred messages
    /// of one chat, of one account, or (`account == None`) of all.
    ListStarred {
        #[serde(default)]
        account: Option<String>,
        #[serde(default)]
        chat: Option<String>,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },
    /// Returns `Reply::MessageInfo`.
    MessageInfo { account: String, chat: String, message: String },
    /// Presses a button under a message. Returns `Reply::Pressed`. When that
    /// asked something (`ask`), the same request with `answer` goes on: the
    /// ids of the ticks left on.
    PressButton {
        account: String,
        chat: String,
        message: String,
        button: String,
        #[serde(default)]
        answer: Option<Vec<String>>,
    },
    /// Votes; an empty `options` takes the vote back.
    VotePoll { account: String, chat: String, message: String, options: Vec<String> },
    ClosePoll { account: String, chat: String, message: String },
    /// Returns `Reply::Members`: who voted for an option.
    PollVoters {
        account: String,
        chat: String,
        message: String,
        option: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// "going", "maybe", "not_going".
    AnswerEvent { account: String, chat: String, message: String, answer: String },
    MarkChecklist { account: String, chat: String, message: String, item: String, done: bool },
    /// Changes my event; `event.cancelled` cancels it.
    EditEvent { account: String, chat: String, message: String, event: EventInfo },
    /// Who gave this answer. Returns `Reply::Members`.
    EventGuests {
        account: String,
        chat: String,
        message: String,
        answer: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// `Poll::can_add`.
    AddPollOption { account: String, chat: String, message: String, text: String },
    /// `PollOption::removable`.
    RemovePollOption { account: String, chat: String, message: String, option: String },
    /// `Checklist::others_can_add`, or my own list.
    AddChecklistItems { account: String, chat: String, message: String, texts: Vec<String> },
    /// The page behind a `Card` of kind "article". Returns `Reply::Article`.
    OpenArticle { account: String, chat: String, message: String },

    // -- stories --
    /// Returns `Reply::Stories`: one row per person, unseen ones first. From
    /// what the service holds. `account == None`: every account.
    ListStories {
        #[serde(default)]
        account: Option<String>,
    },
    /// The stories of one person, oldest first. Returns `Reply::StoryItems`.
    /// `shelf`: "" those of the day; "profile" the ones kept on the profile;
    /// "archive" all of mine. Asking for them does not mark them as seen.
    GetStories {
        account: String,
        peer: String,
        #[serde(default)]
        shelf: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// It was on the screen. The other side is told unless read receipts are
    /// off.
    SeeStory { account: String, peer: String, id: String },
    /// Empty `emoji`: takes it back.
    ReactStory { account: String, peer: String, id: String, emoji: String },
    MuteStories { account: String, peer: String, muted: bool },
    /// Posts one: `Text` or `Media`. `audience`, `users`, `hours`: as
    /// `StoryRules` says. `local_id`: the send token, as in `SendOptions`.
    /// Answers `Reply::Ok` once it is posted.
    PostStory {
        account: String,
        item: Outgoing,
        #[serde(default)]
        audience: String,
        #[serde(default)]
        users: Vec<String>,
        #[serde(default)]
        hours: Option<u32>,
        /// Ground of a text: "#rrggbb".
        #[serde(default)]
        colour: Option<String>,
        /// Nobody may forward or save it.
        #[serde(default)]
        protect: bool,
        #[serde(default)]
        local_id: Option<String>,
    },
    /// Mine. Only what is `Some` changes.
    EditStory {
        account: String,
        id: String,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        audience: Option<String>,
        #[serde(default)]
        users: Vec<String>,
    },
    DeleteStory { account: String, id: String },
    /// `Story::kept`.
    KeepStory { account: String, id: String, keep: bool },
    /// Who saw mine (`Member::when`, `reaction`). Returns `Reply::Members`.
    StoryViews {
        account: String,
        id: String,
        #[serde(default)]
        cursor: Option<String>,
    },

    // -- search --
    /// The days of a month with messages in a chat, and how many each has.
    /// `month`: "2026-12", in the time zone of the service. From the store
    /// where the network has no such list. Returns `Reply::Days`.
    Days { account: String, chat: String, month: String },
    /// The chat with oneself by origin (`cap::SAVED_ORIGINS`): one entry per
    /// person or chat something was kept from, as `Chat`s that are NOT chats
    /// of the list. Their messages come with `GetMessagesAround::origin`.
    /// Returns `Reply::Chats`.
    ListSaved {
        account: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// Chats that use up a limit of the account, when it was reached:
    /// "public_names" (public channels of mine), "channels" (those nobody
    /// wrote in for long). Returns `Reply::Chats`.
    ListLimitChats { account: String, limit: String },
    /// Returns `Reply::Found`. `account == None`: every account. With `chat`,
    /// only messages of that chat. `SearchMessages` stays as the store-only
    /// short form.
    Search {
        #[serde(default)]
        account: Option<String>,
        #[serde(default)]
        chat: Option<String>,
        query: String,
        #[serde(default)]
        filter: SearchFilter,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },

    // -- account pages --
    /// Returns `Reply::AccountPage`.
    AccountPage { account: String, page: AccountPageKind },
    /// Returns `Reply::AccountPage` with the page as it is afterwards.
    AccountAction { account: String, action: AccountAction },
    /// `cap::ACCOUNT_PROXY`. `address`: "socks5://user:password@host:port" or
    /// the kind the network has of its own; a secret as a whole, never
    /// formatted into a log line. `None`: no proxy. The account connects
    /// again.
    SetProxy {
        account: String,
        #[serde(default)]
        address: Option<String>,
    },

    // -- folders --
    /// Returns `Reply::Folders`: of one account, or of all.
    ListFolders {
        #[serde(default)]
        account: Option<String>,
    },
    SetChatFolder { account: String, chat: String, folder: String, member: bool },
    /// Creates (`folder.id` empty) or changes a folder. Returns
    /// `Reply::Folders` for the account.
    EditFolder { folder: Folder },
    DeleteFolder { account: String, folder: String },
    OrderFolders { account: String, folders: Vec<String> },
    /// Makes an address for a folder of mine (`cap::FOLDERS_SHARE`), or takes
    /// it back. `chats`: which of its chats go with it. Returns
    /// `Reply::Folders`, with `Folder::shared` filled.
    ShareFolder {
        account: String,
        folder: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        chats: Vec<String>,
        #[serde(default)]
        stop: bool,
    },
    /// What is behind such an address. Returns `Reply::FolderPreview`.
    PreviewFolder { account: String, link: String },
    /// Joins every chat of `chats` and makes the folder; for one I have
    /// already, adds what is new. Returns `Reply::Folders`.
    JoinFolder { account: String, link: String, chats: Vec<String> },
    /// Lets go of a folder I joined and leaves the chats of `chats`.
    LeaveFolder {
        account: String,
        folder: String,
        #[serde(default)]
        chats: Vec<String>,
    },

    // -- sticker packs --
    /// Returns `Reply::StickerPacks`.
    ListStickerPacks,
    /// Downloads the stickers of a pack that are not here yet. Progress
    /// shows in `StickerPack::have` (`Event::StickerPacks`).
    FetchPack { pack: String },
    /// Puts a whole pack on a network or takes it off. On: the pack is
    /// installed there when it is native to that network, else copied as
    /// one pack where the account can own packs, else stickers are kept the
    /// way single stickers are. Off: its copies are removed, and the pack
    /// is excluded so that no sync puts it back. `folder` instead of
    /// `pack`: every pack of that folder. Returns `Reply::StickerPacks`.
    SetPackNetwork {
        #[serde(default)]
        pack: Option<String>,
        #[serde(default)]
        folder: Option<String>,
        network: Protocol,
        present: bool,
    },
    SetPackFolder { pack: String, folder: String },
    /// The name shown in Confluence only. `None` restores the current source title.
    SetPackAlias { pack: String, name: Option<String> },
    /// Creates (`id` empty), renames or (`name == None`) removes a
    /// user-made folder; its packs go back to their fixed folder.
    EditStickerFolder { id: String, name: Option<String> },
    /// A pack that need not be in the library, as `Media::pack` names it.
    /// Nothing is installed; its stickers are kept for an hour
    /// (`Backend::fetch_pack`). Returns `Reply::StickerPack`.
    ViewPack { account: String, pack: String },
    /// Public packs of the network; an empty query: the popular ones. Returns
    /// `Reply::StickerPacks` with `next`; `on` says where each one is already.
    FindPacks {
        account: String,
        #[serde(default)]
        query: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// Single stickers of the network for a word or an emoji. Returns
    /// `Reply::Stickers`.
    FindStickers { account: String, query: String },
    /// The packs whose stickers are on a picture (`Media::has_stickers`).
    /// Returns `Reply::StickerPacks`.
    AttachedStickers { account: String, chat: String, message: String },
    /// Makes (`pack == None`) or changes a pack of the library that is the
    /// user's own. `order`: every sticker of the pack once, or empty. A pack
    /// left without stickers is gone; the stickers stay in the library, loose.
    /// The networks where it was copied follow by themselves. Returns
    /// `Reply::StickerPacks`.
    EditPack {
        #[serde(default)]
        pack: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
        #[serde(default)]
        order: Vec<String>,
    },
    /// `cap::PACKS_ORDER`: every installed pack of the account once.
    OrderPacks { account: String, packs: Vec<String> },
    /// `cap::PACKS_ORDER`: puts a pack away on its network, or back.
    ArchivePack { account: String, pack: String, archived: bool },
    /// Makes a sticker of a picture: 512 pixels, WebP, with a clear margin. It
    /// joins the library. Returns `Reply::Sticker`.
    MakeSticker {
        path: String,
        #[serde(default)]
        emoji: Option<String>,
    },
    /// Takes a sticker out of "recent", here and on the networks that keep
    /// such a list; `None`: all of them.
    RemoveRecentSticker {
        #[serde(default)]
        sticker: Option<String>,
    },
    /// The saved GIFs, or with `query` the ones the network finds. Returns
    /// `Reply::Gifs`.
    ListGifs {
        account: String,
        #[serde(default)]
        query: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    /// Saves the GIF of a message, or takes it out.
    SaveGif { account: String, chat: String, message: String, on: bool },

    // -- calls --
    SetCallRoute { call: String, route: String },
    /// Tries the sound without a call: plays the user's own voice back, a
    /// second later. Returns `Reply::CallSound`.
    TestCallSound {
        #[serde(default)]
        seconds: Option<u32>,
    },
    /// `cap::CALL_LINK`. Returns `Reply::CallLink`.
    CreateCallLink { account: String, video: bool },
    /// What is behind such an address, before joining. Returns
    /// `Reply::CallLinkPreview`.
    PreviewCallLink { account: String, link: String },
    /// The calls of all chats, newest first, from the store. Returns
    /// `Reply::CallLog`.
    ListCallLog {
        #[serde(default)]
        account: Option<String>,
        #[serde(default)]
        before: Option<Timestamp>,
        limit: u32,
    },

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
    Chats {
        chats: Vec<Chat>,
        /// Next page of `ListSaved`. `ListChats` always gives everything.
        #[serde(default)]
        next: Option<String>,
    },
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
    Chat {
        chat: Chat,
        /// Go to this message.
        #[serde(default)]
        message: Option<String>,
        /// Open this pack (`ViewPack`).
        #[serde(default)]
        pack: Option<String>,
        /// Put this text into the entry, unsent.
        #[serde(default)]
        draft: Option<String>,
    },
    Contacts { contacts: Vec<Contact> },
    ChatDetails { details: ChatDetails },
    LinkPreview {
        #[serde(default)]
        preview: Option<LinkPreview>,
    },
    ChatInfo { info: ChatInfo },
    Members {
        members: Vec<Member>,
        #[serde(default)]
        next: Option<String>,
        #[serde(default)]
        total: Option<u32>,
    },
    Admin { result: AdminResult },
    Report { step: ReportStep },
    /// `found == false`: the anchor could not be reached; `messages` is
    /// then empty and the interface says so.
    Window {
        messages: Vec<Message>,
        found: bool,
        more_before: bool,
        more_after: bool,
    },
    /// The pending rows, one per forwarded message in each target that could
    /// be queued, and the targets that could not, each with an English
    /// reason.
    Forwarded {
        messages: Vec<Message>,
        #[serde(default)]
        refused: Vec<(Target, String)>,
    },
    MessageInfo { info: MessageInfo },
    /// What a button answered: a text to show, an address to open, or a
    /// question to answer first.
    Pressed {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        ask: Option<Ask>,
    },
    Found { found: Found },
    AccountPage { page: AccountPage },
    Folders { folders: Vec<Folder> },
    StickerPacks {
        packs: Vec<StickerPack>,
        folders: Vec<StickerFolder>,
        /// `FindPacks`: the next page.
        #[serde(default)]
        next: Option<String>,
    },
    /// Chats that were done, and those that were not, each with an English
    /// reason (also the ones left over after a stop).
    Managed {
        done: Vec<Target>,
        #[serde(default)]
        refused: Vec<(Target, String)>,
    },
    Verification { id: String },
    /// `state`: "disabled", "enabled", "incomplete". `key`: the new recovery
    /// key, a secret, never formatted into a log line and given once, after
    /// "enable" and "reset".
    Recovery {
        state: String,
        #[serde(default)]
        key: Option<String>,
    },
    Stories {
        rows: Vec<StoryRow>,
        /// One entry per account that lists `cap::STORIES_POST`.
        #[serde(default)]
        rules: Vec<StoryRules>,
    },
    StoryItems {
        stories: Vec<Story>,
        #[serde(default)]
        next: Option<String>,
    },
    Readings { readings: Vec<Reading> },
    StickerPack { pack: StickerPack, stickers: Vec<Sticker> },
    Sticker { sticker: Sticker },
    Gifs {
        gifs: Vec<Gif>,
        #[serde(default)]
        next: Option<String>,
    },
    /// `id`: what `SendInline::query` takes, for a few minutes.
    Inline {
        id: String,
        results: Vec<InlineResult>,
        #[serde(default)]
        next: Option<String>,
    },
    Effects { effects: Vec<Effect> },
    Looks { looks: Vec<Look> },
    Sounds { sounds: Vec<Sound> },
    Link { link: String },
    /// `payload`: what the code says, base64, whole also when it is not
    /// text; `None`: there is no code in the picture.
    Code {
        #[serde(default)]
        payload: Option<String>,
    },
    Statistics { rows: Vec<StatRow>, graphs: Vec<StatGraph> },
    /// (day of the month, messages); days without any are left out.
    Days { days: Vec<(u8, u32)> },
    /// Files, newest first.
    Pictures {
        pictures: Vec<String>,
        #[serde(default)]
        next: Option<String>,
    },
    Catalogue {
        items: Vec<Product>,
        #[serde(default)]
        next: Option<String>,
        /// Orders: the sum, with its currency.
        #[serde(default)]
        total: Option<String>,
    },
    QuickReplies { replies: Vec<QuickReply> },
    Agents { agents: Vec<Agent> },
    Article { article: Article },
    /// `chats`: what the folder holds; `Contact::chat` is set for those I am
    /// in already.
    FolderPreview { folder: Folder, chats: Vec<Contact> },
    CallSound { report: SoundReport },
    CallLink { link: String },
    CallLinkPreview {
        /// Who made it.
        #[serde(default)]
        by: Option<String>,
        #[serde(default)]
        video: bool,
        /// Somebody has to let me in.
        #[serde(default)]
        waiting_room: bool,
        /// Names of who is there now.
        #[serde(default)]
        people: Vec<String>,
    },
    CallLog { calls: Vec<CallRecord>, more: bool },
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
    /// The header line of the focused chat changed.
    Header { header: Header },
    /// Who is doing what in a chat; empty when nobody is. `Event::Typing`
    /// and `Event::Recording` are still sent, for old clients.
    Activity { account: String, chat: String, users: Vec<Activity> },
    /// The information of the focused chat changed.
    ChatInfo { info: ChatInfo },
    /// The folders of an account changed.
    Folders { account: String, folders: Vec<Folder> },
    /// Packs or sticker folders changed; ask for them again.
    StickerPacks,
    /// A chat took over from another (`Chat::replaces`): an interface that
    /// shows `old` shows `chat` instead, keeping its place.
    ChatRenamed { account: String, old: String, chat: Chat },
    /// A verification began or moved on.
    Verification { verification: Verification },
    /// Stories came, went or were seen; ask for the rows again.
    Stories { account: String },
    /// More of a transcript that was `pending`.
    Reading { account: String, chat: String, reading: Reading },
    /// An export began, advanced or ended.
    Export { export: Export },
}

/// Default of the flags that are on when they are left out.
fn yes() -> bool {
    true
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
            (
                "edit_message",
                Request::EditMessage { account: a(), chat: c(), message: m(), body: "b".into(), entities: None },
            ),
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
            ("set_chat_muted", Request::SetChatMuted { account: a(), chat: c(), until: Some(0), everyone: false }),
            ("set_chat_pinned", Request::SetChatPinned { account: a(), chat: c(), pinned: true }),
            ("set_chat_archived", Request::SetChatArchived { account: a(), chat: c(), archived: true }),
            ("delete_chat", Request::DeleteChat { account: a(), chat: c(), for_everyone: false }),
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
            (
                "chat",
                Reply::Chat {
                    chat: Chat { muted: true, muted_until: Some(5), ..Chat::default() },
                    message: None,
                    pack: None,
                    draft: None,
                },
            ),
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

    #[test]
    fn hello_parses_in_both_shapes() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        // The interfaces of 0.1.0 and 0.2.0 say no more than this.
        assert!(
            matches!(request(json!({ "method": "hello" })), Request::Hello { understands } if understands.is_empty())
        );
        let newer = request(json!({ "method": "hello", "understands": ["kinds", "something later"] }));
        assert!(matches!(newer, Request::Hello { understands } if understands == [feature::KINDS, "something later"]));
    }

    #[test]
    fn every_new_request_reply_event_round_trips() {
        /// Reads each one in its shortest form, with nothing that can be left
        /// out, and checks its name and that it comes back the same.
        fn check<T: Serialize + serde::de::DeserializeOwned>(tag: &str, forms: &[Value]) {
            for form in forms {
                let read: T = serde_json::from_value(form.clone()).unwrap_or_else(|e| panic!("{form}: {e}"));
                let whole = serde_json::to_value(&read).unwrap();
                assert_eq!(whole[tag], form[tag]);
                for (key, value) in form.as_object().unwrap() {
                    // An object gains the fields that were left out of it.
                    if !value.is_object() && !value.is_array() {
                        assert_eq!(&whole[key], value, "{form}");
                    }
                    assert!(!whole[key].is_null(), "{form}");
                }
                let again: T = serde_json::from_value(whole.clone()).unwrap();
                assert_eq!(serde_json::to_value(&again).unwrap(), whole);
            }
        }
        let chat = json!({
            "account": "a", "id": "c", "name": "Ana", "avatar": null, "kind": "direct", "unread": 0, "muted": false,
            "pinned": false, "archived": false, "last_ts": 5, "preview": "Hi", "network": null,
        });
        let message = json!({
            "account": "a", "chat": "c", "id": "m", "sender": "s", "sender_name": "S", "outgoing": false, "ts": 5,
            "content": { "type": "dice", "emoji": "🎲", "value": 5 }, "reply_to": null, "reactions": [],
            "status": "sent", "edited": false,
        });
        let sticker = json!({
            "id": "s", "path": "/s.webp", "favorite": false, "last_used": 0, "pack": null, "animated": false,
        });
        let requests = [
            json!({ "method": "set_chat_unread", "account": "a", "chat": "c", "unread": true }),
            json!({ "method": "clear_chat", "account": "a", "chat": "c" }),
            json!({ "method": "leave_chat", "account": "a", "chat": "c" }),
            json!({ "method": "manage_chats", "chats": [{ "account": "a", "chat": "c" }], "act": { "do": "read" } }),
            json!({ "method": "order_pinned", "account": "a", "chats": ["c"] }),
            json!({ "method": "set_locked", "account": "a", "chat": "c", "locked": true }),
            json!({ "method": "set_passcode" }),
            json!({ "method": "unlock", "code": "c" }),
            json!({ "method": "lock" }),
            json!({ "method": "save_contact", "account": "a", "first": "f" }),
            json!({ "method": "remove_contact", "account": "a", "user": "u" }),
            json!({ "method": "close_stranger", "account": "a", "chat": "c" }),
            json!({ "method": "set_chat_transcribe", "account": "a", "chat": "c", "on": true }),
            json!({ "method": "list_looks", "account": "a" }),
            json!({ "method": "set_look", "account": "a", "chat": "c" }),
            json!({ "method": "list_sounds", "account": "a" }),
            json!({ "method": "add_sound", "account": "a", "path": "/f" }),
            json!({ "method": "set_chat_sound", "account": "a", "chat": "c" }),
            json!({ "method": "boost", "account": "a", "chat": "c" }),
            json!({ "method": "export_chat", "account": "a", "path": "/f" }),
            json!({ "method": "cancel_export", "account": "a" }),
            json!({ "method": "import_chat", "account": "a", "chat": "c", "path": "/f", "media": ["m"] }),
            json!({ "method": "list_agents", "account": "a" }),
            json!({ "method": "assign_chat", "account": "a", "chat": "c" }),
            json!({ "method": "set_blocked", "account": "a", "user": "u", "blocked": true }),
            json!({ "method": "report", "account": "a", "chat": "c" }),
            json!({ "method": "set_draft", "account": "a", "chat": "c", "text": "t" }),
            json!({ "method": "chat_info", "account": "a", "chat": "c" }),
            json!({ "method": "list_members", "account": "a", "chat": "c", "limit": 5 }),
            json!({ "method": "list_shared", "account": "a", "chat": "c", "kind": "links", "limit": 5 }),
            json!({ "method": "administer", "account": "a", "chat": "c", "action": { "do": "log" } }),
            json!({ "method": "list_member_changes", "account": "a", "chat": "c", "limit": 5 }),
            json!({ "method": "statistics", "account": "a", "chat": "c" }),
            json!({ "method": "list_pictures", "account": "a", "user": "u" }),
            json!({ "method": "catalogue", "account": "a", "chat": "c" }),
            json!({ "method": "order", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "verification", "account": "a", "action": "a" }),
            json!({ "method": "recovery", "account": "a", "action": "a" }),
            json!({ "method": "logout_network", "account": "a", "network": "n", "login": "l" }),
            json!({ "method": "new_chat", "account": "a", "kind": "k", "name": "n" }),
            json!({ "method": "open_link", "account": "a", "link": "https://example.org/x" }),
            json!({ "method": "message_link", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "read_code", "path": "/f" }),
            json!({ "method": "invite_preview", "account": "a", "link": "https://example.org/x" }),
            json!({ "method": "join_chat", "account": "a", "link": "https://example.org/x" }),
            json!({
                "method": "get_messages_around", "account": "a", "chat": "c", "anchor": "first_unread", "before": 5,
                "after": 5,
            }),
            json!({ "method": "send", "account": "a", "chat": "c", "item": { "type": "sticker", "sticker": "s" } }),
            json!({ "method": "list_scheduled", "account": "a", "chat": "c" }),
            json!({ "method": "list_effects", "account": "a" }),
            json!({ "method": "start_live", "account": "a", "chat": "c", "seconds": 5 }),
            json!({ "method": "stop_live", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "inline_query", "account": "a", "chat": "c", "bot": "b", "query": "q" }),
            json!({ "method": "send_inline", "account": "a", "chat": "c", "query": "q", "result": "r" }),
            json!({ "method": "list_bots", "account": "a" }),
            json!({ "method": "quick_replies", "account": "a" }),
            json!({ "method": "send_quick_reply", "account": "a", "chat": "c", "id": "i" }),
            json!({ "method": "save_quick_reply", "account": "a", "reply": { "shortcut": "hi", "text": "Hello" } }),
            json!({ "method": "delete_quick_reply", "account": "a", "id": "i" }),
            json!({ "method": "retry_send", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "delete_messages", "account": "a", "chat": "c", "messages": ["m"] }),
            json!({
                "method": "forward_messages", "account": "a", "chat": "c", "messages": ["m"],
                "to": [{ "account": "a", "chat": "c" }],
            }),
            json!({ "method": "pin_message", "account": "a", "chat": "c", "message": "m", "pinned": true }),
            json!({ "method": "keep_message", "account": "a", "chat": "c", "message": "m", "keep": true }),
            json!({ "method": "transcribe", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "translate", "account": "a", "chat": "c", "messages": ["m"], "to": "t" }),
            json!({ "method": "list_pinned", "account": "a", "chat": "c" }),
            json!({ "method": "star_message", "account": "a", "chat": "c", "messages": ["m"], "starred": true }),
            json!({ "method": "list_starred", "limit": 5 }),
            json!({ "method": "message_info", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "press_button", "account": "a", "chat": "c", "message": "m", "button": "b" }),
            json!({ "method": "vote_poll", "account": "a", "chat": "c", "message": "m", "options": ["o"] }),
            json!({ "method": "close_poll", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "poll_voters", "account": "a", "chat": "c", "message": "m", "option": "o" }),
            json!({ "method": "answer_event", "account": "a", "chat": "c", "message": "m", "answer": "a" }),
            json!({
                "method": "mark_checklist", "account": "a", "chat": "c", "message": "m", "item": "i", "done": true,
            }),
            json!({
                "method": "edit_event", "account": "a", "chat": "c", "message": "m",
                "event": { "name": "Dinner", "start": 5 },
            }),
            json!({ "method": "event_guests", "account": "a", "chat": "c", "message": "m", "answer": "a" }),
            json!({ "method": "add_poll_option", "account": "a", "chat": "c", "message": "m", "text": "t" }),
            json!({ "method": "remove_poll_option", "account": "a", "chat": "c", "message": "m", "option": "o" }),
            json!({ "method": "add_checklist_items", "account": "a", "chat": "c", "message": "m", "texts": ["t"] }),
            json!({ "method": "open_article", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "list_stories" }),
            json!({ "method": "get_stories", "account": "a", "peer": "p" }),
            json!({ "method": "see_story", "account": "a", "peer": "p", "id": "i" }),
            json!({ "method": "react_story", "account": "a", "peer": "p", "id": "i", "emoji": "👍" }),
            json!({ "method": "mute_stories", "account": "a", "peer": "p", "muted": true }),
            json!({ "method": "post_story", "account": "a", "item": { "type": "sticker", "sticker": "s" } }),
            json!({ "method": "edit_story", "account": "a", "id": "i" }),
            json!({ "method": "delete_story", "account": "a", "id": "i" }),
            json!({ "method": "keep_story", "account": "a", "id": "i", "keep": true }),
            json!({ "method": "story_views", "account": "a", "id": "i" }),
            json!({ "method": "days", "account": "a", "chat": "c", "month": "2026-12" }),
            json!({ "method": "list_saved", "account": "a" }),
            json!({ "method": "list_limit_chats", "account": "a", "limit": "l" }),
            json!({ "method": "search", "query": "q", "limit": 5 }),
            json!({ "method": "account_page", "account": "a", "page": "sessions" }),
            json!({ "method": "account_action", "account": "a", "action": { "do": "load_history" } }),
            json!({ "method": "set_proxy", "account": "a" }),
            json!({ "method": "list_folders" }),
            json!({ "method": "set_chat_folder", "account": "a", "chat": "c", "folder": "f", "member": true }),
            json!({ "method": "edit_folder", "folder": { "account": "a", "name": "Work" } }),
            json!({ "method": "delete_folder", "account": "a", "folder": "f" }),
            json!({ "method": "order_folders", "account": "a", "folders": ["f"] }),
            json!({ "method": "share_folder", "account": "a", "folder": "f" }),
            json!({ "method": "preview_folder", "account": "a", "link": "https://example.org/x" }),
            json!({ "method": "join_folder", "account": "a", "link": "https://example.org/x", "chats": ["c"] }),
            json!({ "method": "leave_folder", "account": "a", "folder": "f" }),
            json!({ "method": "list_sticker_packs" }),
            json!({ "method": "fetch_pack", "pack": "p" }),
            json!({ "method": "set_pack_network", "network": "telegram", "present": true }),
            json!({ "method": "set_pack_folder", "pack": "p", "folder": "f" }),
            json!({ "method": "edit_sticker_folder", "id": "i", "name": "t" }),
            json!({ "method": "view_pack", "account": "a", "pack": "p" }),
            json!({ "method": "find_packs", "account": "a" }),
            json!({ "method": "find_stickers", "account": "a", "query": "q" }),
            json!({ "method": "attached_stickers", "account": "a", "chat": "c", "message": "m" }),
            json!({ "method": "edit_pack" }),
            json!({ "method": "order_packs", "account": "a", "packs": ["p"] }),
            json!({ "method": "archive_pack", "account": "a", "pack": "p", "archived": true }),
            json!({ "method": "make_sticker", "path": "/f" }),
            json!({ "method": "remove_recent_sticker" }),
            json!({ "method": "list_gifs", "account": "a" }),
            json!({ "method": "save_gif", "account": "a", "chat": "c", "message": "m", "on": true }),
            json!({ "method": "set_call_route", "call": "c", "route": "r" }),
            json!({ "method": "test_call_sound" }),
            json!({ "method": "create_call_link", "account": "a", "video": true }),
            json!({ "method": "preview_call_link", "account": "a", "link": "https://example.org/x" }),
            json!({ "method": "list_call_log", "limit": 5 }),
        ];
        check::<Request>("method", &requests);
        let replies = [
            json!({ "reply": "chat_info", "info": { "account": "a", "chat": "c", "about": "Hi" } }),
            json!({ "reply": "members", "members": [{ "id": "u", "name": "U", "role": "owner" }] }),
            json!({ "reply": "admin", "result": { "chat": "c" } }),
            json!({ "reply": "report", "step": { "done": true } }),
            json!({ "reply": "window", "messages": [message], "found": true, "more_before": true, "more_after": true }),
            json!({ "reply": "forwarded", "messages": [message] }),
            json!({ "reply": "message_info", "info": { "message": "m", "read": [] } }),
            json!({ "reply": "pressed" }),
            json!({ "reply": "found", "found": { "total": 0 } }),
            json!({ "reply": "account_page", "page": { "page": "options", "rows": [] } }),
            json!({ "reply": "folders", "folders": [{ "id": "f", "name": "Work" }] }),
            json!({
                "reply": "sticker_packs", "packs": [{ "id": "telegram:7", "title": "Cats" }],
                "folders": [{ "id": "mine", "fixed": true }],
            }),
            json!({ "reply": "managed", "done": [{ "account": "a", "chat": "c" }] }),
            json!({ "reply": "verification", "id": "i" }),
            json!({ "reply": "recovery", "state": "s" }),
            json!({ "reply": "stories", "rows": [{ "peer": "p", "unseen": 1 }] }),
            json!({ "reply": "story_items", "stories": [{ "account": "a", "peer": "p", "id": "s" }] }),
            json!({ "reply": "readings", "readings": [{ "message": "m", "kind": "transcript" }] }),
            json!({
                "reply": "sticker_pack",
                "pack": { "id": "telegram:7", "on": [{ "network": "telegram", "state": "native" }] },
                "stickers": [sticker],
            }),
            json!({ "reply": "sticker", "sticker": sticker }),
            json!({ "reply": "gifs", "gifs": [{ "id": "g" }] }),
            json!({ "reply": "inline", "id": "i", "results": [{ "id": "1", "kind": "photo" }] }),
            json!({ "reply": "effects", "effects": [{ "id": "e", "emoji": "🎉" }] }),
            json!({ "reply": "looks", "looks": [{ "id": "l", "colours": ["#102030"] }] }),
            json!({ "reply": "sounds", "sounds": [{ "id": "s", "title": "Bell" }] }),
            json!({ "reply": "link", "link": "https://example.org/x" }),
            json!({ "reply": "code" }),
            json!({
                "reply": "statistics", "rows": [{ "name": "views", "value": "10" }],
                "graphs": [{ "title": "Views", "x": [1, 2], "series": [["views", [3, 4]]] }],
            }),
            json!({ "reply": "days", "days": [[24, 3]] }),
            json!({ "reply": "pictures", "pictures": ["p"] }),
            json!({ "reply": "catalogue", "items": [{ "id": "p", "title": "Bread" }] }),
            json!({ "reply": "quick_replies", "replies": [{ "id": "q", "text": "Hello" }] }),
            json!({ "reply": "agents", "agents": [{ "id": "g", "name": "Ana" }] }),
            json!({ "reply": "article", "article": { "title": "News", "blocks": [{ "kind": "line" }] } }),
            json!({
                "reply": "folder_preview", "folder": { "account": "a", "name": "Work" },
                "chats": [{ "account": "a", "id": "u", "name": "U" }],
            }),
            json!({ "reply": "call_sound", "report": { "heard": true, "echo": "none" } }),
            json!({ "reply": "call_link", "link": "https://example.org/x" }),
            json!({ "reply": "call_link_preview" }),
            json!({ "reply": "call_log", "calls": [{ "chat": "c", "result": "busy" }], "more": true }),
        ];
        check::<Reply>("reply", &replies);
        let events = [
            json!({ "event": "header", "header": { "chat": "c", "members": 3 } }),
            json!({
                "event": "activity", "account": "a", "chat": "c",
                "users": [{ "user": "u", "name": "U", "kind": "typing" }],
            }),
            json!({ "event": "chat_info", "info": { "account": "a", "chat": "c", "about": "Hi" } }),
            json!({ "event": "folders", "account": "a", "folders": [{ "id": "f", "name": "Work" }] }),
            json!({ "event": "sticker_packs" }),
            json!({ "event": "chat_renamed", "account": "a", "old": "c0", "chat": chat }),
            json!({
                "event": "verification", "verification": { "id": "v", "state": "emoji", "emoji": [["🐶", "Dog"]] },
            }),
            json!({ "event": "stories", "account": "a" }),
            json!({ "event": "reading", "account": "a", "chat": "c", "reading": { "message": "m", "pending": true } }),
            json!({ "event": "export", "export": { "state": "running", "messages": 5 } }),
        ];
        check::<Event>("event", &events);
    }

    #[test]
    fn fetch_media_without_part_is_main() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        assert!(matches!(
            request(json!({ "method": "fetch_media", "account": "a", "chat": "c", "message": "m" })),
            Request::FetchMedia { part: MediaPart::Main, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "fetch_media", "account": "a", "chat": "c", "message": "m", "part": "motion" })),
            Request::FetchMedia { part: MediaPart::Motion, .. }
        ));
    }

    #[test]
    fn delete_chat_without_for_everyone_is_false() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        assert!(matches!(
            request(json!({ "method": "delete_chat", "account": "a", "chat": "c" })),
            Request::DeleteChat { for_everyone: false, .. }
        ));
        // Nor do the other two that change what others see.
        assert!(matches!(
            request(json!({ "method": "edit_message", "account": "a", "chat": "c", "message": "m", "body": "b" })),
            Request::EditMessage { entities: None, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "set_chat_muted", "account": "a", "chat": "c", "until": 0 })),
            Request::SetChatMuted { until: Some(0), everyone: false, .. }
        ));
    }

    #[test]
    fn join_chat_without_accept_is_true() {
        let request = |body: Value| serde_json::from_value::<Request>(body).unwrap();
        assert!(matches!(
            request(json!({ "method": "join_chat", "account": "a", "link": "x" })),
            Request::JoinChat { accept: true, .. }
        ));
        assert!(matches!(
            request(json!({ "method": "join_chat", "account": "a", "link": "x", "accept": false })),
            Request::JoinChat { accept: false, .. }
        ));
    }

    #[test]
    fn forward_defaults_keep_author_and_captions() {
        let forward = json!({
            "method": "forward_messages", "account": "a", "chat": "c", "messages": ["m1", "m2"],
            "to": [{ "account": "b", "chat": "d" }],
        });
        assert!(matches!(
            serde_json::from_value(forward).unwrap(),
            Request::ForwardMessages { with_author: true, with_captions: true, comment: None, .. }
        ));
    }

    #[test]
    fn answers_of_an_older_service_still_load() {
        let chat = serde_json::to_value(Chat::default()).unwrap();
        assert!(matches!(
            serde_json::from_value(json!({ "reply": "chat", "chat": chat })).unwrap(),
            Reply::Chat { message: None, pack: None, draft: None, .. }
        ));
        assert!(matches!(
            serde_json::from_value(json!({ "reply": "chats", "chats": [chat] })).unwrap(),
            Reply::Chats { chats, next: None } if chats.len() == 1
        ));
    }
}
