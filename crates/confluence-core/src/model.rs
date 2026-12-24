//! Protocol-neutral data model shared by the daemon, the backends and the UI.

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
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    /// Voice note recorded in the app (Opus in Ogg).
    Voice,
    Sticker,
    File,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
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
}

/// A file the UI asks a backend to send.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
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
    ShowPairCode { code: String },
    Done { account: String },
    Failed { message: String },
}
