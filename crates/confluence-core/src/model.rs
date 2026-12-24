//! Protocol-neutral data model shared by the daemon, the backends and the UI.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Milliseconds since the Unix epoch.
pub type Timestamp = i64;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Matrix,
    Whatsapp,
    Telegram,
    /// Offline fake account used for UI work and tests.
    Demo,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Matrix => "matrix",
            Protocol::Whatsapp => "whatsapp",
            Protocol::Telegram => "telegram",
            Protocol::Demo => "demo",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "matrix" => Some(Protocol::Matrix),
            "whatsapp" => Some(Protocol::Whatsapp),
            "telegram" => Some(Protocol::Telegram),
            "demo" => Some(Protocol::Demo),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AccountState {
    Offline,
    Connecting,
    Online,
    /// The stored session is gone or was revoked; the account has to be linked again.
    NeedsLogin,
    Error { message: String },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Account {
    /// Stable local identifier, e.g. `matrix-1`.
    pub id: String,
    pub protocol: Protocol,
    /// Protocol address: Matrix user id or phone number.
    pub label: String,
    pub display_name: Option<String>,
    pub state: AccountState,
    /// Matrix only: this session cannot read encrypted history until the user
    /// enters the recovery key or verifies from another session.
    #[serde(default)]
    pub needs_verification: bool,
    /// Whether this account can place voice and video calls.
    #[serde(default)]
    pub calls: bool,
    /// What this account's network can do, so interfaces show only what works.
    /// Filled by the hub from `Backend::features()`; all false while the
    /// account has no backend (signed out, paused, or still starting).
    ///
    /// For its own decisions the hub does not read this field while the
    /// account has no backend: it keeps the last `Features::copies_apart` a
    /// backend reported in its store, per account.
    #[serde(default)]
    pub features: Features,
    /// The networks reached through this account's bridges, and whether each
    /// is connected. Empty for every account that is not a Beeper account.
    /// Filled by the hub from `Host::account_bridges`. It never decides which
    /// tab a chat goes in (that is `Chat::network`); it is shown in the
    /// accounts page and in the chat list header.
    #[serde(default)]
    pub bridges: Vec<BridgeState>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    #[default]
    Direct,
    Group,
    Channel,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Chat {
    pub account: String,
    /// Protocol identifier: Matrix room id or WhatsApp JID.
    pub id: String,
    pub name: String,
    /// Local path of the avatar image, when downloaded.
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub kind: ChatKind,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    /// Time of the newest message. The daemon keeps this and `preview` current.
    #[serde(default)]
    pub last_ts: Timestamp,
    /// One-line summary of the newest message.
    #[serde(default)]
    pub preview: String,
    /// Matrix only: network a bridged room belongs to (`whatsapp`, `telegram`…).
    #[serde(default)]
    pub network: Option<String>,
    /// Hub-owned: downloaded files of this chat are never deleted by the
    /// automatic cleaning or by the storage ceiling (they still are by
    /// "clear now"). Backends leave it false; `Host::upsert_chat` keeps the
    /// stored value.
    #[serde(default)]
    pub keep_media: bool,
    /// Hub-owned: whether the newest message is the account's own.
    #[serde(default)]
    pub last_outgoing: bool,
    /// Hub-owned: delivery state of the newest message when it is the
    /// account's own; `Sent` otherwise.
    #[serde(default)]
    pub last_status: Delivery,
    /// With `muted == true`, the time the mute ends, in milliseconds; `None` =
    /// it has no end. Backends fill it when the network tells; the hub fills
    /// it for a mute kept here. A mute whose time has passed does not silence
    /// anything: the hub compares before it notifies, and clears a local mute
    /// when it expires.
    #[serde(default)]
    pub muted_until: Option<Timestamp>,
    /// Hub-owned. The mute was set on this device for an account whose network
    /// cannot store it (`Features::mute == false`), so it holds on this device
    /// only. While it is set, `Host::upsert_chat` keeps the stored `muted` and
    /// `muted_until` whatever the backend says.
    #[serde(default)]
    pub muted_here: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    /// Voice note recorded in the app (Opus in Ogg).
    Voice,
    Sticker,
    #[default]
    File,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Media {
    pub kind: MediaKind,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Voice notes: up to 64 amplitude samples, 0–100.
    #[serde(default)]
    pub waveform: Vec<u8>,
    /// Local path once downloaded; `None` means "fetch on demand".
    #[serde(default)]
    pub path: Option<String>,
    /// Local path of a small preview image, when the protocol ships one.
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// Resting state of the file while `path` is `None`. Meaningless when
    /// `path` is set. Written only by the hub. While a transfer for the
    /// message is alive (see `Transfer`), the transfer says more and wins.
    #[serde(default)]
    pub state: MediaState,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Text { body: String },
    Media(Media),
    /// Membership changes, renames and other service lines.
    Notice { body: String },
    /// Call log entry.
    Call { video: bool, missed: bool, duration_ms: Option<u64> },
    Deleted,
    Unsupported { description: String },
}

impl Content {
    /// One-line text used in the chat list and in notifications.
    pub fn preview(&self) -> String {
        match self {
            Content::Text { body } | Content::Notice { body } => {
                body.lines().next().unwrap_or("").chars().take(160).collect()
            }
            Content::Media(m) => {
                let tag = match m.kind {
                    MediaKind::Image => "📷",
                    MediaKind::Video => "🎬",
                    MediaKind::Audio => "🎵",
                    MediaKind::Voice => "🎤",
                    MediaKind::Sticker => "🏷",
                    MediaKind::File => "📎",
                };
                match (&m.caption, &m.file_name) {
                    (Some(c), _) if !c.is_empty() => format!("{tag} {c}"),
                    (_, Some(n)) if m.kind == MediaKind::File => format!("{tag} {n}"),
                    _ => tag.to_string(),
                }
            }
            Content::Call { video: true, .. } => "📹".into(),
            Content::Call { video: false, .. } => "📞".into(),
            Content::Deleted => "🚫".into(),
            Content::Unsupported { description } => description.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Pending,
    #[default]
    Sent,
    Delivered,
    Read,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// Whether the account's own user is among the senders.
    pub mine: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Message {
    pub account: String,
    pub chat: String,
    /// Protocol identifier: Matrix event id or WhatsApp message id.
    pub id: String,
    /// Protocol address of the sender.
    pub sender: String,
    pub sender_name: String,
    pub outgoing: bool,
    pub ts: Timestamp,
    pub content: Content,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub status: Delivery,
    #[serde(default)]
    pub edited: bool,
    /// Voice and audio messages only. Incoming: this account has listened to
    /// it (here, or on another device when the network says so). Outgoing:
    /// the other side has listened to it, on networks that tell
    /// (`Features::played`). Never goes back to false: `Host::upsert_message`
    /// keeps a stored `true`.
    #[serde(default)]
    pub played: bool,
    /// Why sending failed, as an English sentence the interface translates
    /// with its table of service messages. Set only with `Delivery::Failed`,
    /// and by every version of the service that knows this field: there is
    /// no feature name to check, an interface shows it whenever it is set.
    #[serde(default)]
    pub error: Option<String>,
    /// The message mentions the account's user, as the network says it: Matrix
    /// `m.mentions` or a highlight, the mentioned ids of a WhatsApp message,
    /// Telegram's `mentioned` flag. A reply to one of the account's own
    /// messages is not set here: the hub looks `reply_to` up itself. Used by
    /// `notifications.groups == mentions`.
    #[serde(default)]
    pub mention: bool,
    /// Place of the message among those of its chat that share its `ts`;
    /// larger = later. 0 = the backend has no such number, and the order of
    /// arrival decides, as before. Telegram gives its message id (it grows
    /// inside a chat); WhatsApp and Matrix may give a counter of their own
    /// when they hand over history out of order. The store orders by `ts`,
    /// then `order`, then arrival.
    #[serde(default)]
    pub order: i64,
    /// Set only in the `Event::Messages` that announces an outgoing message
    /// under its final id: the `local-…` id of the pending message it takes
    /// the place of. An interface that shows that pending message keeps its
    /// bubble and gives it the new id, instead of removing one bubble and
    /// adding another. The service sends `Event::MessageRemoved` for the local
    /// id right after, for interfaces that do not know this field. Never
    /// stored (`feature::REPLACES`).
    ///
    /// A backend that upserts the final message itself may set it too, to the
    /// local id it was given (`OutgoingMedia::local_id`). The hub accepts it
    /// only when that row exists in that chat and is its own pending or failed
    /// row, does what is described above, and strips the field before storing.
    /// Matching by content is only the fallback.
    #[serde(default)]
    pub replaces: Option<String>,
}

/// What an account knows about a sticker it reports to the library.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct StickerInfo {
    /// It is a favourite on the account. Only ever sets the flag.
    pub favorite: bool,
    /// When it was last sent, zero if unknown. Only moves forward.
    pub used_ts: Timestamp,
    /// Name of the pack it belongs to on the network.
    pub pack: Option<String>,
    /// Emojis or words it stands for.
    pub keywords: Vec<String>,
}

/// How many stickers a network is still missing.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct StickerSyncCount {
    pub network: Protocol,
    pub count: u32,
}

/// State of the sticker sync, which copies every sticker of the library
/// to each linked network that lacks it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct StickerSyncStatus {
    /// The user turned it on: new stickers are copied as they appear.
    pub enabled: bool,
    /// Copies are being made right now.
    pub running: bool,
    /// What each linked network still lacks.
    pub pending: Vec<StickerSyncCount>,
    /// Copies made so far and still in place.
    pub copied: u32,
    /// Copies a network refused; they are not tried again until restart.
    pub failed: u32,
    /// Copies are being taken off the networks: "Remove the copies" is
    /// running, or removals of deleted stickers wait for a network that could
    /// not be reached.
    #[serde(default)]
    pub removing: bool,
    /// Copies the user asked for with "Add to…" that are still waiting or
    /// under way. They run through the same worker as the sync, also while the
    /// sync is off; one that fails is listed in `failed`.
    #[serde(default)]
    pub asked: u32,
}

/// A sticker of the user's library, shared by every account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Sticker {
    /// SHA-256 of the file, in hexadecimal.
    pub id: String,
    /// Local WebP file.
    pub path: String,
    #[serde(default)]
    pub favorite: bool,
    /// When it was last sent; zero when never.
    #[serde(default)]
    pub last_used: Timestamp,
    /// Name of the pack it was imported with, if any.
    #[serde(default)]
    pub pack: Option<String>,
    #[serde(default)]
    pub animated: bool,
    /// Emojis and words the sticker stands for, as its network describes
    /// it. Search and the emotion categories go by these.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// The networks whose accounts hold this sticker: those it was synced
    /// from or saved to. Empty for stickers the user imported.
    #[serde(default)]
    pub networks: Vec<Protocol>,
    /// The networks among those where the sticker sync put it. There it may
    /// sit among the account's favourites only because that is the one
    /// place the network offers, which does not make it a favourite here.
    #[serde(default)]
    pub mirrored: Vec<Protocol>,
    /// Networks the user took it out of: it is neither copied there again
    /// nor filed there when an account of that network reports it.
    #[serde(default)]
    pub excluded: Vec<Protocol>,
    /// Hub-owned: ids of the accounts that hold this sticker, whether it
    /// came from them or was copied to them. `networks` stays what it was,
    /// the same thing counted per network, and is what interfaces read.
    #[serde(default)]
    pub accounts: Vec<String>,
    /// Hub-owned: ids of the accounts whose copy was made by the sticker
    /// sync or by "Add to…" (the per-account form of `mirrored`).
    #[serde(default)]
    pub mirrored_accounts: Vec<String>,
}

/// A file the UI asks a backend to send.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct OutgoingMedia {
    pub kind: MediaKind,
    pub path: String,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub waveform: Vec<u8>,
    /// Message this one answers, like `Request::SendText::reply_to`.
    /// Backends that cannot quote on media ignore it (`Features::reply_media`).
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Set by the hub, never by an interface: id of the pending message that
    /// stands for this upload. A backend passes it as `message` to
    /// `Host::transfer_progress` while it uploads.
    #[serde(default)]
    pub local_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallState {
    /// Incoming call waiting for an answer.
    Ringing,
    /// Outgoing call waiting for the peer.
    Dialing,
    Connecting,
    Active,
    Ended { reason: String },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct CallInfo {
    pub id: String,
    pub account: String,
    pub chat: String,
    pub peer_name: String,
    pub video: bool,
    pub outgoing: bool,
    pub state: CallState,
    #[serde(default)]
    pub started_ts: Timestamp,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub camera_on: bool,
    /// Unix socket carrying the call's video in both directions; see `crate::video`.
    #[serde(default)]
    pub video_socket: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CallAction {
    Start { chat: String, video: bool },
    Accept { call: String },
    Reject { call: String },
    Hangup { call: String },
    Mute { call: String, muted: bool },
    Camera { call: String, enabled: bool },
}

/// How to begin linking an account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginStart {
    MatrixPassword { homeserver: String, user: String, password: String },
    /// Single sign-on in the browser; the daemon answers with `LoginStep::OpenUrl`.
    MatrixSso { homeserver: String },
    /// Beeper's e-mail code login; the daemon answers with `LoginStep::NeedInput`.
    Beeper { email: String },
    /// WhatsApp Web linking by scanning a QR code from the phone.
    WhatsappQr,
    /// WhatsApp Web linking by typing an eight-character code on the phone.
    WhatsappCode { phone: String },
    /// Telegram login with the code Telegram sends to the user's other
    /// devices; the daemon answers with `LoginStep::NeedInput` for the code
    /// and, with two-step verification on, for the password.
    ///
    /// Telegram asks every application for its own API credentials. They are
    /// needed only when the daemon has none yet: it remembers the last pair
    /// given and may have a pair built in.
    Telegram {
        phone: String,
        #[serde(default)]
        api_id: Option<i32>,
        #[serde(default)]
        api_hash: Option<String>,
    },
    /// Telegram login by scanning a QR code with Telegram on another device;
    /// the daemon answers with `LoginStep::ShowQr`.
    TelegramQr {
        #[serde(default)]
        api_id: Option<i32>,
        #[serde(default)]
        api_hash: Option<String>,
    },
    Demo,
}

impl LoginStart {
    pub fn protocol(&self) -> Protocol {
        match self {
            LoginStart::MatrixPassword { .. } | LoginStart::MatrixSso { .. } | LoginStart::Beeper { .. } => {
                Protocol::Matrix
            }
            LoginStart::WhatsappQr | LoginStart::WhatsappCode { .. } => Protocol::Whatsapp,
            LoginStart::Telegram { .. } | LoginStart::TelegramQr { .. } => Protocol::Telegram,
            LoginStart::Demo => Protocol::Demo,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum LoginStep {
    Working { message: String },
    /// Open this address in the browser to continue.
    OpenUrl { url: String },
    /// The flow waits for text from the user (`Request::LoginInput`).
    NeedInput { prompt: String },
    /// QR payload to draw; replaced by a new one every few seconds.
    ShowQr { data: String },
    /// Code to type in WhatsApp on the phone.
    ShowPairCode {
        code: String,
        /// How long the code can be used, in milliseconds from the moment
        /// the step is sent, when the network tells. Interfaces show a
        /// countdown and nothing when it is `None`.
        #[serde(default)]
        valid_ms: Option<u64>,
    },
    Done { account: String },
    Failed { message: String },
}

/// Resting state of a media file that is not on this device.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaState {
    /// On the server, not asked for or not fetched yet. Also the value of
    /// every message stored before this field existed.
    #[default]
    Remote,
    /// The last download failed for a reason that may pass (network, time
    /// out). An automatic download is stored as failed only after its retries,
    /// and the service tries once more when the message is shown again more
    /// than six hours later or after a restart. A manual `FetchMedia` tries at
    /// once.
    Failed,
    /// The server no longer has the file. Neither the service nor an
    /// interface fetches it by itself, and interfaces show it as lost; but a
    /// tap sends `FetchMedia` all the same, because some networks can still
    /// produce the file then (WhatsApp asks the account's own phone to
    /// upload it again, and only for such a manual request).
    Gone,
    /// The user did not want this file: a download of it was cancelled
    /// (`Request::CancelTransfer`), or its file was deleted on purpose
    /// (`Request::DropMedia`). Interfaces draw it exactly like `Remote`. The
    /// service does not fetch it by itself; `FetchMedia` fetches it as
    /// usual, after which the state is whatever that download ends with.
    Declined,
}

/// What an account's network supports beyond the basics. One flag per
/// optional thing an interface would otherwise show and see fail.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Features {
    /// `Backend::mark_played` reaches the network, and the network reports
    /// when the other side played an outgoing voice message.
    pub played: bool,
    /// `OutgoingMedia::reply_to` is honoured.
    pub reply_media: bool,
    /// `Backend::edit_text` works for the account's own text messages.
    pub edit: bool,
    /// `Backend::delete_message` removes a message for everybody.
    pub delete: bool,
    /// `Backend::set_recording` tells the others "recording a voice message",
    /// and `Host::recording` is fed.
    pub recording: bool,
    /// Downloads report byte counts through `Host::transfer_progress`
    /// (otherwise interfaces show a spinner without a percentage).
    pub download_progress: bool,
    /// Uploads report byte counts through `Host::transfer_progress`.
    pub upload_progress: bool,
    /// `Backend::set_muted` writes the mute to the network, so the account's
    /// other devices agree. False: the hub keeps the mute here
    /// (`Chat::muted_here`). Interfaces offer `Mute` either way.
    pub mute: bool,
    /// `Backend::set_pinned` works. There is no local form: a pin kept only
    /// here would contradict the phone. Interfaces hide `Pin` while it is
    /// false.
    pub pin: bool,
    /// `Backend::set_archived` works. Same rule as `pin`.
    pub archive: bool,
    /// `Backend::delete_chat` works. Same rule as `pin`.
    pub delete_chat: bool,
    /// `Backend::contacts` and `Backend::start_chat` work.
    pub contacts: bool,
    /// `Backend::create_group` works.
    pub new_group: bool,
    /// `Backend::chat_details` answers with more than nothing.
    pub details: bool,
    /// The backend keeps the copies made by the sticker sync apart from the
    /// favourites the user made (`mirror_sticker` and `sticker_favorite` are
    /// two different things on this network). The hub reads this instead of
    /// naming networks in `stickers::mirror_is_favorite`: a favourite echoed
    /// by such a network is a favourite, never a copy. Telegram and Matrix set
    /// it; WhatsApp sets it once it tells them apart.
    pub copies_apart: bool,
}

/// One network a Beeper account reaches through a bridge.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct BridgeState {
    /// Network id, normalised with `network::normalize`.
    pub network: String,
    /// The bridge is logged in and running (`CONNECTED` or `BACKFILLING`).
    #[serde(default)]
    pub connected: bool,
    /// What the bridge says about itself when it is not connected, as it
    /// came (English); `None` when it says nothing.
    #[serde(default)]
    pub detail: Option<String>,
}

/// Life of one download or upload, as the hub's queue sees it.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    /// Not moving yet: queued behind others, waiting for the account to
    /// connect, or waiting for the next attempt after an automatic download
    /// failed.
    Waiting,
    /// Bytes are moving. `done` and `total` are meaningful.
    Running,
    /// Finished; for a download the message was re-sent with its `path`.
    Done,
    /// Ended with an error; `error` says why. A download also leaves
    /// `Media::state == Failed` on the message.
    Failed,
    /// Download only: the server has no such file any more
    /// (`Media::state == Gone`).
    Gone,
    /// Stopped. By `Request::CancelTransfer`: a download then leaves
    /// `Media::state == Declined`, an upload leaves its message failed. Or
    /// by the service itself, when an automatic download is no longer
    /// allowed (the connection became metered, a rule changed, the account
    /// stayed offline too long): the message then stays `Remote`.
    Cancelled,
}

/// One download (`upload == false`) or upload (`upload == true`).
/// `message` is the message id; for an upload it is the pending message's
/// `local-…` id. The states `Done`, `Failed`, `Gone` and `Cancelled` are sent
/// once in `Event::Transfer` and the transfer is then forgotten.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Transfer {
    pub account: String,
    pub chat: String,
    pub message: String,
    #[serde(default)]
    pub upload: bool,
    pub state: TransferState,
    /// Bytes moved so far.
    #[serde(default)]
    pub done: u64,
    /// Size of the whole file when known.
    #[serde(default)]
    pub total: Option<u64>,
    /// English sentence for `Failed`; interfaces translate it with their
    /// table of service messages and fall back to showing it as it is.
    #[serde(default)]
    pub error: Option<String>,
}

/// What may be downloaded without asking, on one kind of connection.
/// Stickers are not listed: they are always fetched.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct DownloadRule {
    pub images: bool,
    pub voice: bool,
    /// Audio files that are not voice messages (music, recordings).
    pub audio: bool,
    pub video: bool,
    pub files: bool,
    /// Largest file fetched without asking, in MiB; 0 = no limit. Applies to
    /// every kind in this rule. A file of unknown size counts as small for
    /// images and voice and as too large for the rest.
    pub max_mb: u32,
    /// Kinds of conversation the rule applies to.
    pub direct: bool,
    pub groups: bool,
    pub channels: bool,
}

impl DownloadRule {
    /// Default on a connection that is not metered.
    pub fn unmetered() -> Self {
        Self {
            images: true,
            voice: true,
            audio: true,
            video: true,
            files: false,
            max_mb: 25,
            direct: true,
            groups: true,
            channels: true,
        }
    }

    /// Default on mobile data or any connection marked as metered.
    pub fn metered() -> Self {
        Self {
            images: true,
            voice: true,
            audio: false,
            video: false,
            files: false,
            max_mb: 2,
            direct: true,
            groups: true,
            channels: false,
        }
    }
}

impl Default for DownloadRule {
    fn default() -> Self {
        Self::unmetered()
    }
}

/// `DownloadRule` read as the metered rule: a key that is missing takes the
/// default of `DownloadRule::metered`, not that of `DownloadRule::default`.
#[derive(Serialize, Deserialize)]
#[serde(remote = "DownloadRule", default = "DownloadRule::metered")]
struct MeteredRule {
    images: bool,
    voice: bool,
    audio: bool,
    video: bool,
    files: bool,
    max_mb: u32,
    direct: bool,
    groups: bool,
    channels: bool,
}

/// What is downloaded without asking.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct AutoDownload {
    /// Rule while the connection is not metered (Wi-Fi, cable).
    pub unmetered: DownloadRule,
    /// Rule while the connection is metered (mobile data, tethering).
    #[serde(with = "MeteredRule")]
    pub metered: DownloadRule,
}

impl Default for AutoDownload {
    fn default() -> Self {
        Self { unmetered: DownloadRule::unmetered(), metered: DownloadRule::metered() }
    }
}

/// Automatic deletion of downloaded files. Every value is a number of days
/// counted from the moment the file was last used on this device (saved,
/// played, opened in a viewer: its modification time); 0 = never, which is
/// the default of all four. Deleting a file never deletes the message: it
/// goes back to "not downloaded" (`MediaState::Remote`). Stickers have no
/// age rule. The service starts deleting as soon as a value arrives:
/// interfaces ask the user before they send a shorter period or a ceiling.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StorageSettings {
    pub images_days: u32,
    pub videos_days: u32,
    /// Voice messages and audio files.
    pub voice_days: u32,
    pub files_days: u32,
    /// Most space the downloaded files may take, in MiB; 0 = no limit. When
    /// it is passed, the least recently used files go first, whatever their
    /// kind (stickers included).
    pub max_mb: u32,
    /// Whether files this account sent (recordings and copies made for
    /// sending, never the user's own originals) are deleted like the rest.
    pub include_sent: bool,
}

/// How voice and audio messages play. Kept by the service so that both
/// interfaces behave alike.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct PlaybackSettings {
    /// After a voice message ends, play the next one of the conversation.
    pub continue_next: bool,
    /// Last speed chosen, in percent: 100, 150 or 200.
    pub speed: u32,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self { continue_next: true, speed: 100 }
    }
}

/// What this device tells the others. Turning one off stops the report
/// from here; it does not hide what the others report.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct PrivacySettings {
    /// Send read receipts (`Backend::mark_read`). Off: the chat is still
    /// marked read here, and on the account without telling the senders
    /// where the network has such a form (`Backend::mark_read_quietly`).
    pub read_receipts: bool,
    /// Send "typing" and "recording" (`Backend::set_typing`, `set_recording`).
    pub typing: bool,
    /// Tell the sender that a voice message was played (`Backend::mark_played`).
    pub played: bool,
    /// Show the account as online while it is used here. Only WhatsApp has the
    /// notion; the other backends ignore it.
    pub online: bool,
    /// The service may fetch the page of a link to show a preview of it
    /// (`Request::LinkPreview`). Off by default: the site learns that the link
    /// was opened.
    pub link_previews: bool,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self { read_receipts: true, typing: true, played: true, online: true, link_previews: false }
    }
}

/// Which messages of groups raise a notification.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum GroupNotifications {
    #[default]
    All,
    /// Only messages with `Message::mention`, and replies to one of the
    /// account's own messages.
    Mentions,
    None,
}

/// What raises a notification, and how.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct NotificationSettings {
    /// Show desktop notifications for new messages. Calls have their own
    /// switch (`calls`).
    pub enabled: bool,
    /// Put the message text in the notification. Off: the notification
    /// carries the conversation's name and an empty body (the service has
    /// no translations, so it adds no text of its own).
    pub preview: bool,
    /// Let the shell play its sound and vibration for a message. Off: the
    /// notification carries the `suppress-sound` hint (for a shell that
    /// ignores the hint, low urgency and no `im.received` category as well).
    /// Messages only: calls ring unless `calls` is off.
    pub sound: bool,
    pub groups: GroupNotifications,
    /// Everything an incoming call does by itself: the notification that
    /// stays, starting or raising the application, the call screen coming up.
    /// Off: a window that is already open still shows the call, in silence,
    /// and the missed-call line still lands in the chat. Independent of
    /// `enabled`.
    pub calls: bool,
    /// Per account, by account id; an id that is absent counts as `true`. Off
    /// silences the account's messages and its calls. The hub deletes the
    /// entry when the account is removed.
    pub accounts: BTreeMap<String, bool>,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            preview: true,
            sound: true,
            groups: GroupNotifications::All,
            calls: true,
            accounts: BTreeMap::new(),
        }
    }
}

/// The service's own life.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct ServiceSettings {
    /// Stay connected with every window closed. Off: the service ends 30 s
    /// after its last client left, once nothing is pending, and does not start
    /// with the session.
    pub background: bool,
    /// Start with the session. Off: `confluenced --session` exits at once with
    /// status 0; a window still starts the service.
    pub autostart: bool,
}

impl Default for ServiceSettings {
    fn default() -> Self {
        Self { background: true, autostart: true }
    }
}

/// What the service does with the stickers of the accounts.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct StickerSettings {
    /// Bring the stickers of each account (favourites, recent ones, packs)
    /// into the library after connecting. Off: the backends do not read
    /// those lists at all. The switch of the sticker sync is not here: it
    /// stays the top-level key `sticker_sync` of `daemon.json`, with its own
    /// requests.
    pub import: bool,
}

impl Default for StickerSettings {
    fn default() -> Self {
        Self { import: true }
    }
}

/// Switches of each account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct AccountSettings {
    /// Per account, by account id; an id that is absent counts as `true`.
    /// `false` = paused: not connected at start, disconnected if running,
    /// shown as `Offline`, no notifications, no sticker copies; a send answers
    /// `The account is paused`. The hub deletes the entry when the account is
    /// removed.
    pub connect: BTreeMap<String, bool>,
}

/// What calls start with. Written by the interfaces, read by both; the service
/// only stores it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct CallSettings {
    /// Camera a video call starts with: `last` (the one used last time) or
    /// a camera id.
    pub camera: String,
    /// Id of the camera used last.
    pub last_camera: Option<String>,
    /// Extra clockwise quarter turns per camera id, 0 to 3.
    pub rotation: BTreeMap<String, u8>,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self { camera: "last".into(), last_camera: None, rotation: BTreeMap::new() }
    }
}

/// What the Return key does in the composer.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum EnterSends {
    /// Return sends on a wide window and makes a new line on a narrow one.
    #[default]
    Auto,
    On,
    /// Return makes a new line; Ctrl+Return and the button send.
    Off,
}

/// How the composer behaves.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ComposerSettings {
    pub enter_sends: EnterSends,
}

/// What both interfaces remember about the chat list.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct InterfaceSettings {
    /// Selected tab: `all` or a network id.
    pub tab: String,
    pub unread_only: bool,
    pub groups_only: bool,
}

impl Default for InterfaceSettings {
    fn default() -> Self {
        Self { tab: "all".into(), unread_only: false, groups_only: false }
    }
}

/// Everything the user can set in the service. Stored under the key
/// `settings` of `~/.config/confluence/daemon.json`. A key that is missing
/// takes its default, an unknown key is ignored, so files written by older
/// and newer versions both load. Interfaces receive the whole object
/// (`Reply::Settings`, `Event::Settings`) but never send it: a change
/// travels as the keys it touches (`Request::SetSettings`).
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Settings {
    pub auto_download: AutoDownload,
    pub storage: StorageSettings,
    pub playback: PlaybackSettings,
    pub privacy: PrivacySettings,
    pub notifications: NotificationSettings,
    pub service: ServiceSettings,
    pub stickers: StickerSettings,
    pub accounts: AccountSettings,
    pub calls: CallSettings,
    pub composer: ComposerSettings,
    pub interface: InterfaceSettings,
}

impl Settings {
    /// Brings every value into its allowed range. The hub calls it on load
    /// and on the merged result of `Request::SetSettings`, and answers with
    /// what it kept.
    pub fn normalized(mut self) -> Self {
        for rule in [&mut self.auto_download.unmetered, &mut self.auto_download.metered] {
            rule.max_mb = rule.max_mb.min(4000);
        }
        let s = &mut self.storage;
        for days in [&mut s.images_days, &mut s.videos_days, &mut s.voice_days, &mut s.files_days] {
            *days = (*days).min(3650);
        }
        // Below 50 MiB a cap would delete what was just received.
        if s.max_mb != 0 {
            s.max_mb = s.max_mb.clamp(50, 1_000_000);
        }
        self.playback.speed = match self.playback.speed {
            0..=124 => 100,
            125..=174 => 150,
            _ => 200,
        };
        if self.calls.camera.trim().is_empty() {
            self.calls.camera = "last".into();
        }
        for turns in self.calls.rotation.values_mut() {
            *turns %= 4;
        }
        if self.interface.tab.trim().is_empty() {
            self.interface.tab = "all".into();
        }
        self
    }

    /// Whether messages and calls of this account may notify.
    pub fn notifies(&self, account: &str) -> bool {
        self.notifications.accounts.get(account).copied().unwrap_or(true)
    }

    /// Whether this account is to be connected (not paused).
    pub fn connects(&self, account: &str) -> bool {
        self.accounts.connect.get(account).copied().unwrap_or(true)
    }
}

/// Things the service found out about the machine, which interfaces show
/// next to the settings they affect. Not stored.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ServiceStatus {
    /// Whether the connection counts as metered right now.
    pub metered: bool,
    /// Who said so: `network_manager`, `interface`, `environment`, or
    /// `unknown` (then `metered` is false).
    pub metered_source: String,
    /// Program that converts audio into voice messages: `ffmpeg`,
    /// `gstreamer`, or `None` when neither is installed. Without one, only
    /// files that already are mono Ogg/Opus can leave as voice messages,
    /// and an audio file in a format WhatsApp does not take leaves for
    /// WhatsApp as a document. Looked for again on every `GetSettings`
    /// while it is `None`.
    pub voice_converter: Option<String>,
}

/// What a group of files on disk is, for the storage page.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[serde(rename_all = "snake_case")]
pub enum StorageClass {
    /// Downloaded or sent pictures. Clearable.
    Images,
    /// Downloaded or sent videos. Clearable.
    Videos,
    /// Voice messages and audio files. Clearable.
    Voice,
    /// Any other attachment. Clearable.
    Files,
    /// Stickers received in conversations (not the library). Clearable by
    /// "clear now" and by the ceiling; never by age.
    Stickers,
    /// Files that no message points at and whose name is not protected (see
    /// `Previews`): interrupted downloads and leftovers in the media folders,
    /// recordings never sent and old copies in the outgoing folder, and the
    /// pictures kept for link previews. Clearable by "clear now". Automatic
    /// passes take only stale `*.part` files and week-old orphans of the
    /// outgoing folder.
    Other,
    /// Thumbnails and avatars, and the caches the backends keep for
    /// themselves in the media folders: every file whose name starts with
    /// `sticker-`, `pack-`, `thumb-` or `avatar-`, or ends in `-preview`,
    /// whoever points at it. Shown, never deleted: the backends do not
    /// fetch them again once they are lost.
    Previews,
    /// The sticker library. Shown, managed in the sticker manager.
    Library,
    /// The message database and the accounts' sessions. Shown, never deleted.
    History,
}

/// Files of one class on disk.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct StorageItem {
    pub class: StorageClass,
    pub bytes: u64,
    pub files: u32,
    /// Whether `Request::ClearStorage` accepts this class.
    pub clearable: bool,
}

/// Disk use of the service. `items` always holds every `StorageClass`
/// once, in the order of the enum, also when it is empty.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct StorageUsage {
    pub items: Vec<StorageItem>,
    /// Free bytes on the file system that holds the cache, when it could be
    /// read.
    #[serde(default)]
    pub free: Option<u64>,
    /// The conversations whose downloaded files take the most space, largest
    /// first, at most 50. Only clearable classes are counted. Empty from a
    /// service that does not work it out.
    #[serde(default)]
    pub chats: Vec<ChatStorage>,
}

/// Downloaded files of one conversation, for the storage page.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct ChatStorage {
    pub account: String,
    pub chat: String,
    pub bytes: u64,
    pub files: u32,
}

/// Somebody the account can write to.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Contact {
    pub account: String,
    /// What `Request::StartChat` takes.
    pub id: String,
    pub name: String,
    /// Phone number, @username or Matrix id, as the user would recognise it.
    #[serde(default)]
    pub detail: Option<String>,
    /// Path of the avatar file when the backend has one.
    #[serde(default)]
    pub avatar: Option<String>,
    /// Id of the direct chat with this contact when one exists already.
    #[serde(default)]
    pub chat: Option<String>,
}

/// One member of a chat.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Member {
    /// The same string as `Message::sender` of that member's messages, so
    /// that an interface can find the picture of a sender.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub admin: bool,
    /// The account's own user.
    #[serde(default)]
    pub me: bool,
}

/// What the details page and the header of a conversation show beyond `Chat`.
/// Everything is optional: a backend fills what its network tells.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ChatDetails {
    pub account: String,
    pub chat: String,
    /// Description or topic of a group.
    pub topic: Option<String>,
    pub member_count: Option<u32>,
    /// At most 200, admins first, then by name. May be fewer than
    /// `member_count`.
    pub members: Vec<Member>,
    /// Direct chats: phone number, @username or Matrix id of the other side.
    pub address: Option<String>,
    /// Direct chats: whether the other side is online now, when known.
    pub online: Option<bool>,
    /// Direct chats: when the other side was last seen, when the network
    /// tells.
    pub last_seen: Option<Timestamp>,
}

/// What a link looks like, fetched by the service.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct LinkPreview {
    pub url: String,
    /// Name of the site (`og:site_name`, else the host).
    pub site: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// Path of the picture in the service's cache, when the page has one.
    pub image: Option<String>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    // The objects of the next test are what service 0.1.0 wrote.

    #[test]
    fn what_the_first_version_stored_still_loads() {
        let account: Account = serde_json::from_value(json!({
            "id": "demo-1", "protocol": "demo", "label": "demo@localhost", "display_name": "Demo",
            "state": { "state": "online" }, "needs_verification": false, "calls": true,
        }))
        .unwrap();
        assert!(account.calls);
        assert_eq!((account.features, account.bridges), (Features::default(), Vec::new()));

        let chat: Chat = serde_json::from_value(json!({
            "account": "demo-1", "id": "family", "name": "Family", "avatar": null, "kind": "group", "unread": 3,
            "muted": false, "pinned": false, "archived": false, "last_ts": 1798088486597i64, "preview": "Carlos: 🏷",
            "network": null,
        }))
        .unwrap();
        let bare = Chat {
            account: "demo-1".into(),
            id: "family".into(),
            name: "Family".into(),
            kind: ChatKind::Group,
            unread: 3,
            last_ts: 1798088486597,
            preview: "Carlos: 🏷".into(),
            ..Chat::default()
        };
        assert_eq!(chat, bare);
        assert!(!chat.keep_media && !chat.last_outgoing && !chat.muted_here);
        assert_eq!((chat.last_status, chat.muted_until), (Delivery::Sent, None));

        let message: Message = serde_json::from_value(json!({
            "account": "demo-1", "chat": "ana", "id": "demo-1798089626597-3", "sender": "ana", "sender_name": "Ana",
            "outgoing": false, "ts": 1798086806597i64,
            "content": {
                "type": "media", "kind": "voice", "mime": "audio/ogg", "file_name": null, "size": 18000,
                "caption": null, "duration_ms": 7000, "width": null, "height": null, "waveform": [10, 47],
                "path": null, "thumbnail": null,
            },
            "reply_to": null, "reactions": [], "status": "sent", "edited": false,
        }))
        .unwrap();
        assert!(!message.played && !message.mention);
        assert_eq!((message.error, message.order, message.replaces), (None, 0, None));
        let Content::Media(media) = message.content else { panic!("not media") };
        assert_eq!((media.kind, media.state), (MediaKind::Voice, MediaState::Remote));

        let sticker: Sticker = serde_json::from_value(json!({
            "id": "0408", "path": "/s/0408.webp", "favorite": true, "last_used": 0, "pack": null, "animated": false,
            "keywords": [], "networks": ["demo"], "mirrored": [], "excluded": [],
        }))
        .unwrap();
        assert_eq!(sticker.networks, [Protocol::Demo]);
        assert!(sticker.accounts.is_empty() && sticker.mirrored_accounts.is_empty());

        let status: StickerSyncStatus = serde_json::from_value(json!({
            "enabled": true, "running": false, "pending": [{ "network": "demo", "count": 2 }], "copied": 1, "failed": 0,
        }))
        .unwrap();
        assert_eq!((status.copied, status.removing, status.asked), (1, false, 0));
    }

    #[test]
    fn answers_without_the_newest_fields_load() {
        let step: LoginStep = serde_json::from_value(json!({ "step": "show_pair_code", "code": "ABCD1234" })).unwrap();
        assert_eq!(step, LoginStep::ShowPairCode { code: "ABCD1234".into(), valid_ms: None });

        let item = json!({ "class": "images", "bytes": 10, "files": 1, "clearable": true });
        let usage: StorageUsage = serde_json::from_value(json!({ "items": [item], "free": 100 })).unwrap();
        assert_eq!((usage.items.len(), usage.free), (1, Some(100)));
        assert!(usage.chats.is_empty());
    }

    #[test]
    fn default_settings_are_written_in_full() {
        let expected = json!({
            "auto_download": {
                "unmetered": {
                    "images": true, "voice": true, "audio": true, "video": true, "files": false,
                    "max_mb": 25, "direct": true, "groups": true, "channels": true,
                },
                "metered": {
                    "images": true, "voice": true, "audio": false, "video": false, "files": false,
                    "max_mb": 2, "direct": true, "groups": true, "channels": false,
                },
            },
            "storage": {
                "images_days": 0, "videos_days": 0, "voice_days": 0, "files_days": 0,
                "max_mb": 0, "include_sent": false,
            },
            "playback": { "continue_next": true, "speed": 100 },
            "privacy": {
                "read_receipts": true, "typing": true, "played": true, "online": true, "link_previews": false,
            },
            "notifications": {
                "enabled": true, "preview": true, "sound": true, "groups": "all", "calls": true, "accounts": {},
            },
            "service": { "background": true, "autostart": true },
            "stickers": { "import": true },
            "accounts": { "connect": {} },
            "calls": { "camera": "last", "last_camera": null, "rotation": {} },
            "composer": { "enter_sends": "auto" },
            "interface": { "tab": "all", "unread_only": false, "groups_only": false },
        });
        assert_eq!(serde_json::to_value(Settings::default()).unwrap(), expected);
        assert_eq!(serde_json::from_value::<Settings>(expected).unwrap(), Settings::default());
        // Every default is a value the service would keep.
        assert_eq!(Settings::default().normalized(), Settings::default());
    }

    #[test]
    fn settings_of_another_version_load() {
        let load = |value: Value| serde_json::from_value::<Settings>(value).unwrap();
        assert_eq!(load(json!({})), Settings::default());
        // Unknown keys at every depth, and groups and keys that are missing.
        let settings = load(json!({
            "playback": { "speed": 150, "pitch": 3 },
            "auto_download": { "unmetered": { "images": false }, "metered": { "images": false } },
            "calls": { "rotation": { "back": 1 } },
            "telepathy": { "enabled": true },
        }));
        let mut expected = Settings::default();
        expected.playback.speed = 150;
        expected.auto_download.unmetered.images = false;
        // What is missing from the metered rule takes the metered default.
        expected.auto_download.metered.images = false;
        expected.calls.rotation.insert("back".into(), 1);
        assert_eq!(settings, expected);
    }

    #[test]
    fn settings_are_brought_into_range() {
        let change = |change: fn(&mut Settings)| {
            let mut settings = Settings::default();
            change(&mut settings);
            settings.normalized()
        };

        let kept = change(|s| {
            s.auto_download.unmetered.max_mb = 4001;
            s.auto_download.metered.max_mb = u32::MAX;
        });
        assert_eq!((kept.auto_download.unmetered.max_mb, kept.auto_download.metered.max_mb), (4000, 4000));
        // No limit stays no limit.
        assert_eq!(change(|s| s.auto_download.unmetered.max_mb = 0).auto_download.unmetered.max_mb, 0);

        let kept = change(|s| {
            s.storage.images_days = 3651;
            s.storage.videos_days = 3650;
            s.storage.voice_days = 7;
            s.storage.files_days = u32::MAX;
        });
        let s = kept.storage;
        assert_eq!((s.images_days, s.videos_days, s.voice_days, s.files_days), (3650, 3650, 7, 3650));

        assert_eq!(change(|s| s.storage.max_mb = 0).storage.max_mb, 0);
        assert_eq!(change(|s| s.storage.max_mb = 1).storage.max_mb, 50);
        assert_eq!(change(|s| s.storage.max_mb = 500).storage.max_mb, 500);
        assert_eq!(change(|s| s.storage.max_mb = u32::MAX).storage.max_mb, 1_000_000);

        for (speed, kept) in [(0, 100), (124, 100), (125, 150), (174, 150), (175, 200), (u32::MAX, 200)] {
            let mut settings = Settings::default();
            settings.playback.speed = speed;
            assert_eq!(settings.normalized().playback.speed, kept, "{speed}");
        }

        assert_eq!(change(|s| s.calls.camera = " ".into()).calls.camera, "last");
        assert_eq!(change(|s| s.calls.camera = "front".into()).calls.camera, "front");
        let kept = change(|s| s.calls.rotation = [("a".into(), 3), ("b".into(), 4), ("c".into(), 7)].into());
        assert_eq!(kept.calls.rotation, [("a".into(), 3), ("b".into(), 0), ("c".into(), 3)].into());

        assert_eq!(change(|s| s.interface.tab = String::new()).interface.tab, "all");
        assert_eq!(change(|s| s.interface.tab = "signal".into()).interface.tab, "signal");
    }

    #[test]
    fn an_account_without_an_entry_connects_and_notifies() {
        let mut settings = Settings::default();
        assert!(settings.notifies("matrix-1") && settings.connects("matrix-1"));
        settings.notifications.accounts.insert("matrix-1".into(), false);
        settings.accounts.connect.insert("telegram-1".into(), false);
        assert!(!settings.notifies("matrix-1") && settings.connects("matrix-1"));
        assert!(settings.notifies("telegram-1") && !settings.connects("telegram-1"));
    }
}
