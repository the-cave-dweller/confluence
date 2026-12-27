//! Protocol-neutral data model shared by the daemon, the backends and the UI.
//!
//! An older program must be able to read what a newer one writes. So a new field
//! always has a default, and the enums an interface receives are closed: whatever
//! may grow is a string with constants (`cap`, `action`, `fail`, `shape`,
//! `right`), and a string that is not known is ignored. `Content` is the
//! exception; see the remark inside it.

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
    /// Account-wide capabilities: names from `cap`. Sorted. Empty from a
    /// backend that does not say.
    #[serde(default)]
    pub caps: Vec<String>,
    /// Limits of the account on its network.
    #[serde(default)]
    pub limits: AccountLimits,
    /// The network asked this account to wait before sending anything
    /// (flood wait). The composer of every chat of the account shows it.
    /// Set by the hub from the outgoing queue, never stored.
    #[serde(default)]
    pub send_wait: Option<Timestamp>,
    /// Id of the chat with oneself, when the network has one.
    #[serde(default)]
    pub saved_chat: Option<String>,
    /// The account goes through a proxy. The address itself is a secret of the
    /// service (`SetProxy`) and is not told.
    #[serde(default)]
    pub proxy: bool,
    /// How much of the history the network is sending has been stored, in
    /// percent, while it is being sent. `None`: nothing is being loaded.
    /// Set by the backend with `account_state`, never stored.
    #[serde(default)]
    pub sync: Option<u8>,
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
    /// See `cap`. Backend-owned.
    #[serde(default)]
    pub caps: Option<Vec<String>>,
    /// Backend-owned. `None`: nothing known, no limit is assumed.
    #[serde(default)]
    pub limits: Option<ChatLimits>,
    /// See `shape`. Empty: nothing beyond `kind`.
    #[serde(default)]
    pub shape: String,
    /// The chat this one belongs to: the forum of a topic, the community of
    /// a group, the space of a room.
    #[serde(default)]
    pub parent: Option<String>,
    /// Ids of the folders that hold this chat (`Folder::id`). The backend
    /// works them out, also for folders defined by rules.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Marked unread by hand. Hub-owned without `cap::CHAT_UNREAD`.
    #[serde(default)]
    pub marked_unread: bool,
    /// Unread messages that mention me or answer me.
    #[serde(default)]
    pub mentions: u32,
    /// Reactions to messages of mine that were not seen yet.
    #[serde(default)]
    pub unseen_reactions: u32,
    /// Place among the pinned chats, 0 first, as the network orders them.
    #[serde(default)]
    pub pin_order: Option<u32>,
    #[serde(default)]
    pub membership: Membership,
    /// Why nothing can be written here now. `None`: the composer is open.
    #[serde(default)]
    pub closed: Option<Closed>,
    /// Direct chats: I blocked the other side.
    #[serde(default)]
    pub blocked: bool,
    /// Messages disappear after this many seconds. `None` or 0: off.
    #[serde(default)]
    pub disappearing: Option<u32>,
    /// Draft kept by the network (`cap::CHAT_DRAFT`) or, without it, by the
    /// hub.
    #[serde(default)]
    pub draft: Option<String>,
    /// Newest pinned message, for the bar under the header.
    #[serde(default)]
    pub pinned_message: Option<String>,
    /// The chat is locked: by the user here (`SetLocked`), or on the account's
    /// phone. Until `Unlock` the hub hands the chat out without `preview` and
    /// `draft`, gives none of its messages (`GetMessages`, searches,
    /// `ListMedia` and the like answer without them), and its notifications
    /// say only that there is a message. Interfaces keep it off every list but
    /// the page "Locked chats". Hub-owned without `cap::CHAT_LOCK`.
    #[serde(default)]
    pub locked: bool,
    /// Verified by the network (a tick beside the name).
    #[serde(default)]
    pub verified: bool,
    /// Set by a backend on an upsert only, never stored: this chat takes
    /// over from the chat with this id (a group that became a supergroup,
    /// an upgraded room, a number that became another address). The hub
    /// moves messages, settings and the open view, then drops the old id.
    #[serde(default)]
    pub replaces: Option<String>,
    /// The same conversation also exists under another account of this
    /// user (a bridged room and the native account).
    #[serde(default)]
    pub mirror: Option<Mirror>,
    /// The other side is not a contact and the network says what to offer
    /// about it: the bar under the header. `None`: no bar.
    #[serde(default)]
    pub stranger: Option<Stranger>,
    /// What can be typed after `/` here.
    #[serde(default)]
    pub commands: Vec<Command>,
    /// The look the network keeps for this chat.
    #[serde(default)]
    pub look: Option<Look>,
    /// Direct chats: the emoji the person shows beside the name, or
    /// `emoji:<id>` for one of a pack, whose picture is `emoji_picture`.
    #[serde(default)]
    pub emoji: Option<String>,
    #[serde(default)]
    pub emoji_picture: Option<String>,
    /// Mentions of everybody are muted until then; 0 = no end, `None` = not
    /// muted. `cap::CHAT_MUTE_EVERYONE`.
    #[serde(default)]
    pub everyone_muted_until: Option<Timestamp>,
    /// `Sound::id` of this chat's own notification sound; `Some("")`: silence;
    /// `None`: the usual one. `cap::CHAT_SOUND`.
    #[serde(default)]
    pub sound: Option<String>,
    /// Business accounts: name of the person who looks after it.
    #[serde(default)]
    pub agent: Option<String>,
    /// Hub-owned: voice messages are read as text by themselves when the chat
    /// is opened (`SetChatTranscribe`).
    #[serde(default)]
    pub transcribe: bool,
    /// Hub-owned: messages of mine that the network holds for later
    /// (`ListScheduled`). 0: the entry is absent.
    #[serde(default)]
    pub scheduled: u32,
}

impl Chat {
    /// Whether nothing but plain text goes from here to this chat: no files,
    /// recordings or stickers, and no answers or reactions either.
    pub fn takes_text_only(&self) -> bool {
        let has = |name: &str| self.caps.iter().flatten().any(|cap| cap == name);
        let more = [cap::SEND_PHOTO, cap::SEND_FILE, cap::SEND_VOICE, cap::SEND_STICKER, cap::SEND_REPLY, cap::MSG_REACT];
        has(cap::SEND_TEXT) && !more.into_iter().any(has)
    }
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
    #[serde(default)]
    pub quality: MediaQuality,
    /// A photo with a short film attached. `Request::FetchMedia` with
    /// `part: MediaPart::Motion` fetches the film.
    #[serde(default)]
    pub motion: bool,
    /// A looping silent video, drawn and played as a GIF.
    #[serde(default)]
    pub gif: bool,
    /// A round video message.
    #[serde(default)]
    pub round: bool,
    /// May be opened once; `path` is cleared after it was shown.
    #[serde(default)]
    pub view_once: bool,
    /// Hidden behind a veil until tapped.
    #[serde(default)]
    pub spoiler: bool,
    /// File of the short film of `motion`, once it was fetched.
    #[serde(default)]
    pub motion_path: Option<String>,
    /// The pack a received sticker belongs to, as `ViewPack` takes it:
    /// "<network>:<id>" or "<network>:name:<short name>".
    #[serde(default)]
    pub pack: Option<String>,
    /// Stickers were put on this picture (`AttachedStickers`).
    #[serde(default)]
    pub has_stickers: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Text { body: String },
    Media(Media),
    /// Membership changes, renames and other service lines.
    Notice { body: String },
    /// Call log entry.
    Call {
        video: bool,
        missed: bool,
        duration_ms: Option<u64>,
        /// How it ended, in the words of `CallInfo::ended`. `None`: old rows
        /// and networks that do not tell.
        #[serde(default)]
        result: Option<String>,
    },
    Deleted,
    Unsupported { description: String },
    // An interface older than the variants that follow cannot read them: a
    // client that did not name `feature::KINDS` in `Request::Hello` gets
    // `Unsupported` in their place, with a readable description.
    Poll(Poll),
    Location(Location),
    Contacts { contacts: Vec<SharedContact> },
    /// A centred line. `Notice` stays for free text.
    Service(ServiceLine),
    Event(EventInfo),
    Checklist(Checklist),
    /// One throw of an animated die: `value` is what came out.
    Dice { emoji: String, value: u32 },
    /// Anything shown as a card with a picture, lines and one action: a
    /// product, an order, an invoice, a group invitation, a shared story or
    /// channel post, a game, a giveaway.
    Card(Card),
}

impl Default for Content {
    fn default() -> Self {
        Content::Text { body: String::new() }
    }
}

impl Content {
    /// One-line text used in the chat list and in notifications.
    pub fn preview(&self) -> String {
        let line = |text: &str| text.lines().next().unwrap_or("").chars().take(160).collect::<String>();
        match self {
            Content::Text { body } | Content::Notice { body } => line(body),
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
            Content::Poll(p) if p.quiz => line(&format!("Quiz: {}", p.question)),
            Content::Poll(p) => line(&format!("Poll: {}", p.question)),
            Content::Location(l) => line(l.name.as_deref().unwrap_or("Location")),
            Content::Contacts { contacts } => match contacts.as_slice() {
                [contact] => line(&format!("Contact: {}", contact.name)),
                _ => format!("{} contacts", contacts.len()),
            },
            Content::Service(s) => line(&s.text),
            Content::Event(e) => line(&format!("Event: {}", e.name)),
            Content::Checklist(c) => line(&format!("List: {}", c.title)),
            Content::Dice { emoji, value } => line(&format!("{emoji} {value}")),
            Content::Card(c) => line(&c.title),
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

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    /// Whether the account's own user is among the senders.
    pub mine: bool,
    /// Picture of a reaction that is not a character: `emoji` is then
    /// `emoji:<id>`, which is never shown as text.
    #[serde(default)]
    pub picture: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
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
    /// Messages of one sender that the network sent as one item share this
    /// value. It groups; it is not part of the identity.
    #[serde(default)]
    pub album: Option<String>,
    /// History carried over from a group or room that became another chat,
    /// where nothing can be done to it any more. The hub keeps the content of
    /// such a row and offers no `reply`, `react`, `edit`, `pin` or
    /// `delete_all` for it. A backend does NOT set it on a photo whose better
    /// copy arrived, nor on a deleted message: other rules of the hub protect
    /// those.
    #[serde(default)]
    pub frozen: bool,
    /// What can be done with this message now: names from `action`. Worked out
    /// by the hub each time the message is handed out, never stored.
    #[serde(default)]
    pub actions: Vec<String>,
    /// `action::EDIT` holds until this time. `None`: no end.
    #[serde(default)]
    pub edit_until: Option<Timestamp>,
    /// `action::DELETE_ALL` holds until this time. `None`: no end.
    #[serde(default)]
    pub delete_until: Option<Timestamp>,
    /// The sender or the chat FORBIDS forwarding, copying and saving. Set
    /// for no other reason: the interface says so in these words.
    #[serde(default)]
    pub protected: bool,
    /// This network cannot forward this kind of message (a poll, an event, a
    /// live location, an invitation). Nothing else is withheld: copying its
    /// text and saving its file stay.
    #[serde(default)]
    pub no_forward: bool,
    /// Detail of a message that has not left yet. `None` once it is sent.
    #[serde(default)]
    pub send: Option<SendState>,
    /// Formatting of the text or caption.
    #[serde(default)]
    pub entities: Vec<TextEntity>,
    /// What the quoted message looked like, so that the quote can be drawn
    /// without the original. `reply_to` keeps the id.
    #[serde(default)]
    pub reply: Option<ReplyPreview>,
    #[serde(default)]
    pub forwarded: Option<Forwarded>,
    /// The link preview that travelled with the message.
    #[serde(default)]
    pub preview: Option<LinkPreview>,
    /// Rows of buttons under the message.
    #[serde(default)]
    pub buttons: Vec<Vec<Button>>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub starred: bool,
    /// Disappears at this time.
    #[serde(default)]
    pub expires: Option<Timestamp>,
    /// Member tag or admin title of the sender in this chat.
    #[serde(default)]
    pub sender_tag: Option<String>,
    /// Channel posts: how often it was seen.
    #[serde(default)]
    pub views: Option<u32>,
    /// Number of answers in its thread or comments.
    #[serde(default)]
    pub replies: Option<u32>,
    /// Id of the chat that holds the answers: a topic, a comments group
    /// (`shape::TOPIC`, whose `Chat::parent` is this chat).
    #[serde(default)]
    pub thread: Option<String>,
    /// Address of the message, where the network has one.
    #[serde(default)]
    pub link: Option<String>,
    /// Sent without sound: it notifies without sound and does not wake the
    /// screen.
    #[serde(default)]
    pub silent: bool,
    /// Kept in a chat with a timer: `expires` is `None`.
    #[serde(default)]
    pub kept: bool,
    /// A note of the network about what this message says (a correction by
    /// others), shown under it.
    #[serde(default)]
    pub note: Option<String>,
    /// In the chat with oneself: id of the origin this message is listed under
    /// (`ListSaved`).
    #[serde(default)]
    pub origin: Option<String>,
    /// `Effect::id` of the animation it was sent with.
    #[serde(default)]
    pub effect: Option<String>,
    /// Name of the admin who deleted this message of somebody else.
    /// `None`: its sender did, or the network does not tell.
    #[serde(default)]
    pub deleted_by: Option<String>,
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
    /// `StickerPack::id` of the pack it belongs to on the network.
    pub pack_id: Option<String>,
    /// Place inside that pack.
    pub position: u32,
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
    /// `StickerPack::id`. `pack` keeps the title, for old clients.
    #[serde(default)]
    pub pack_id: Option<String>,
    /// Place inside the pack.
    #[serde(default)]
    pub position: u32,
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
    /// Formatting of `caption`.
    #[serde(default)]
    pub entities: Vec<TextEntity>,
    /// File of the film of a motion photo, when the photo that was chosen
    /// has one.
    #[serde(default)]
    pub motion_path: Option<String>,
    #[serde(default)]
    pub quality: MediaQuality,
    #[serde(default)]
    pub gif: bool,
    #[serde(default)]
    pub round: bool,
    #[serde(default)]
    pub view_once: bool,
    #[serde(default)]
    pub spoiler: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallState {
    /// Incoming call waiting for an answer.
    Ringing,
    /// Outgoing call waiting for the peer.
    #[default]
    Dialing,
    Connecting,
    Active,
    Ended { reason: String },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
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
    /// The other side's device is ringing.
    #[serde(default)]
    pub ringing: bool,
    /// Sound stopped arriving and the call is trying to recover.
    #[serde(default)]
    pub reconnecting: bool,
    #[serde(default)]
    pub peer_muted: bool,
    /// 0 poor, 1 fair, 2 good; `None` until measured.
    #[serde(default)]
    pub quality: Option<u8>,
    /// Sound outputs that can be chosen now (earpiece, speaker, headset, a
    /// device). Fewer than two: no control is shown.
    #[serde(default)]
    pub routes: Vec<CallRoute>,
    #[serde(default)]
    pub route: Option<String>,
    /// Why it ended, in the one vocabulary that `reason` of `CallState::Ended`
    /// and `result` of `Content::Call` use too: "hangup", "declined", "busy",
    /// "missed", "connection_lost", "failed", "elsewhere", "no_audio".
    #[serde(default)]
    pub ended: Option<String>,
    /// Microphones that can be chosen now. Ids never repeat one of `routes`:
    /// `SetCallRoute` serves both.
    #[serde(default)]
    pub microphones: Vec<CallRoute>,
    #[serde(default)]
    pub microphone: Option<String>,
    /// Something to tell while the call goes on: "silent_microphone",
    /// "no_microphone", "held", "waiting" (I wait to be let in).
    #[serde(default)]
    pub notice: Option<String>,
    /// The others in a group call. Empty in a call between two.
    #[serde(default)]
    pub participants: Vec<CallParticipant>,
    /// Address others can join by.
    #[serde(default)]
    pub link: Option<String>,
    /// This account is sharing its screen.
    #[serde(default)]
    pub sharing: bool,
    /// A call made from a link of mine: whether people must be let in. `None`:
    /// not mine to decide, no switch is shown.
    #[serde(default)]
    pub approval: Option<bool>,
    /// I hear nothing. The others are not told.
    #[serde(default)]
    pub deaf: bool,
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
    /// `contact`: a `Contact::id`.
    Invite { call: String, contact: String },
    Share { call: String, enabled: bool },
    /// Raises or lowers my hand.
    Hand { call: String, raised: bool },
    /// Lets somebody who waits in, or not.
    Admit { call: String, participant: String, admit: bool },
    /// Whose picture the video socket carries.
    Show { call: String, participant: String },
    /// `cap::CALL_LINK`.
    Join { link: String, video: bool },
    /// Shows an emoji over my picture for a moment.
    React { call: String, emoji: String },
    /// `CallInfo::approval`.
    Approval { call: String, required: bool },
    /// Silences what I hear, here only: nothing is sent.
    Deafen { call: String, on: bool },
}

/// How to begin linking an account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginStart {
    /// `password` is a secret, never formatted into a log line.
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
    /// Connects a network inside an account that reaches several, or renews
    /// it (`login`: `BridgeState::login`).
    Network {
        account: String,
        network: String,
        #[serde(default)]
        login: Option<String>,
    },
}

impl LoginStart {
    pub fn protocol(&self) -> Protocol {
        match self {
            LoginStart::MatrixPassword { .. }
            | LoginStart::MatrixSso { .. }
            | LoginStart::Beeper { .. }
            | LoginStart::Network { .. } => Protocol::Matrix,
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
    /// Id of the sign-in on that network, for `LoginStart::Network` and
    /// `LogoutNetwork`.
    #[serde(default)]
    pub login: Option<String>,
    /// Number or name of the account there.
    #[serde(default)]
    pub name: Option<String>,
    /// The user must connect it again.
    #[serde(default)]
    pub renew: bool,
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
    /// How the sticker panel and the manager arrange the library.
    pub grouping: StickerGrouping,
}

impl Default for StickerSettings {
    fn default() -> Self {
        Self { import: true, grouping: StickerGrouping::Pack }
    }
}

/// The account of the WhatsApp that runs in ARTON. There is one at most.
pub const NATIVE_WHATSAPP: &str = "whatsapp-native";

/// Sole route for WhatsApp in this user profile. Matrix keeps its other
/// rooms connected even when its WhatsApp portals are not in use.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum WhatsappMode {
    #[default]
    None,
    Matrix,
    /// The WhatsApp Web backend linked directly as a companion.
    Bridge,
    /// The official Android application, delegated through ARTON.
    Arton,
}

/// Switches of each account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct AccountSettings {
    /// None until the user explicitly chooses how to use WhatsApp.
    pub whatsapp: WhatsappMode,
    /// With `Arton`: the chats of the application are shown here, as an
    /// account. Without it, only its own interface.
    pub whatsapp_chats: bool,
    /// Manage a dedicated local mautrix-whatsapp user unit on mode changes.
    pub whatsapp_service: bool,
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
    /// `CallRoute::id` a voice call and a video call start with. `None`:
    /// automatic.
    pub voice_route: Option<String>,
    pub video_route: Option<String>,
    pub microphone: Option<String>,
    /// Ring here when the desktop does not ring by itself.
    pub ringtone: bool,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self {
            camera: "last".into(),
            last_camera: None,
            rotation: BTreeMap::new(),
            voice_route: None,
            video_route: None,
            microphone: None,
            ringtone: true,
        }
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
    /// The folder chip that is selected: "<account>/<folder id>".
    pub folder: Option<String>,
    /// The row of stories above the chat list is shown.
    pub stories: bool,
    /// A chat is drawn with the look that was chosen for it.
    pub looks: bool,
}

impl Default for InterfaceSettings {
    fn default() -> Self {
        Self {
            tab: "all".into(),
            unread_only: false,
            groups_only: false,
            folder: None,
            stories: true,
            looks: true,
        }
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
    pub lock: LockSettings,
    pub stories: StorySettings,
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

    /// Whether the WhatsApp connection in use is the one of this account. The
    /// accounts of other networks have nothing to do with it.
    pub fn uses(&self, account: &str, protocol: Protocol) -> bool {
        match protocol {
            Protocol::Whatsapp if account == NATIVE_WHATSAPP => self.accounts.whatsapp == WhatsappMode::Arton && self.accounts.whatsapp_chats,
            Protocol::Whatsapp => self.accounts.whatsapp == WhatsappMode::Bridge,
            _ => true,
        }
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
    /// A passcode was set (`SetPasscode`).
    pub passcode: bool,
    /// The service is locked now: locked chats tell nothing, and with
    /// `lock.whole_program` the interfaces show only the passcode page.
    /// `Event::Settings` tells every change.
    pub locked: bool,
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
    /// Somebody I write to often, as the network says it.
    #[serde(default)]
    pub frequent: bool,
    /// What a first message to this person needs: "plan" (a paid
    /// subscription), "paid" (each message costs money, which this program
    /// never spends). `None`: nothing.
    #[serde(default)]
    pub needs: Option<String>,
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
    #[serde(default)]
    pub role: MemberRole,
    /// Member tag or admin title.
    #[serde(default)]
    pub tag: Option<String>,
    /// Phone number or @username, as the user would recognise it.
    #[serde(default)]
    pub detail: Option<String>,
    /// In the account's contacts.
    #[serde(default)]
    pub contact: bool,
    #[serde(default)]
    pub presence: Option<Presence>,
    /// Admin rights or, for a restricted member, what is taken away: names
    /// of `right`.
    #[serde(default)]
    pub rights: Vec<String>,
    /// Restricted or banned until this time. `None`: no end.
    #[serde(default)]
    pub until: Option<Timestamp>,
    /// When the thing this list is about happened: left (`Past`), voted,
    /// answered, saw the story.
    #[serde(default)]
    pub when: Option<Timestamp>,
    /// Lists of who saw a story: the reaction given.
    #[serde(default)]
    pub reaction: Option<String>,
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

/// Capability names. An account lists the ones that hold for the whole
/// account (`Account::caps`), a chat the ones that hold in it
/// (`Chat::caps`). Interfaces build menus, pages and composer buttons from
/// these lists and never from the name of the network.
///
/// `Chat::caps == None` means the backend does not say (stored data, an
/// older backend): the interface then falls back to the flags of
/// `Account::features` for the things those flags cover and offers nothing
/// else. `Some(list)` is the whole truth for that chat, also when it is
/// stricter than the account (a group where only admins write, a bridged
/// room without edits).
pub mod cap {
    // ---- chat list verbs (chat level) ----
    /// `SetChatArchived` reaches the network and comes back from it.
    pub const CHAT_ARCHIVE: &str = "chat.archive";
    pub const CHAT_PIN: &str = "chat.pin";
    /// The mute is written to the network. Without it the hub keeps the mute
    /// itself (`Chat::muted_here`); `Mute` is offered anyway.
    pub const CHAT_MUTE: &str = "chat.mute";
    /// `SetChatUnread` is written to the network. Without it the hub keeps
    /// the mark itself; `Mark as unread` is offered anyway.
    pub const CHAT_UNREAD: &str = "chat.unread";
    /// `ClearChat` empties the history on the network for this account.
    pub const CHAT_CLEAR: &str = "chat.clear";
    /// `ClearChat { for_everyone: true }`.
    pub const CHAT_CLEAR_ALL: &str = "chat.clear_all";
    /// `DeleteChat`: off this account's list, on the network.
    pub const CHAT_DELETE: &str = "chat.delete";
    /// `DeleteChat { for_everyone: true }`: the other side loses it too, or
    /// the group or channel is destroyed (owner).
    pub const CHAT_DELETE_ALL: &str = "chat.delete_all";
    /// `LeaveChat` (groups, channels, rooms).
    pub const CHAT_LEAVE: &str = "chat.leave";
    /// `SetBlocked` applies to the other side of this direct chat.
    pub const CHAT_BLOCK: &str = "chat.block";
    pub const CHAT_REPORT: &str = "chat.report";
    /// `SetDraft` is kept on the network and drafts written elsewhere arrive.
    pub const CHAT_DRAFT: &str = "chat.draft";
    /// `SetChatFolder` can put this chat into a folder or list.
    pub const CHAT_FOLDER: &str = "chat.folder";
    /// `SetLocked` is written to the network and a lock made on the phone
    /// arrives. Without it the hub keeps the lock itself; `Lock chat` is
    /// offered anyway.
    pub const CHAT_LOCK: &str = "chat.lock";
    /// `SetLook`: colours and background of this chat are kept on the network
    /// and shown to both sides.
    pub const CHAT_LOOK: &str = "chat.look";
    /// `SetChatMuted::everyone`: mentions of everybody (`@all`) can be muted
    /// apart from the chat.
    pub const CHAT_MUTE_EVERYONE: &str = "chat.mute_everyone";
    /// `SetChatSound`.
    pub const CHAT_SOUND: &str = "chat.sound";
    /// `ImportChat` can bring the history of another program in here.
    pub const CHAT_IMPORT: &str = "chat.import";
    /// `Boost`. It uses up something the account paid for: only after the user
    /// pressed it and answered a question.
    pub const CHAT_BOOST: &str = "chat.boost";

    // ---- what may be sent here (chat level) ----
    pub const SEND_TEXT: &str = "send.text";
    /// Bold, italic, strike, code, quote, spoiler, links (`TextEntity`).
    pub const SEND_FORMAT: &str = "send.format";
    pub const SEND_MENTION: &str = "send.mention";
    pub const SEND_PHOTO: &str = "send.photo";
    pub const SEND_VIDEO: &str = "send.video";
    pub const SEND_FILE: &str = "send.file";
    pub const SEND_AUDIO: &str = "send.audio";
    pub const SEND_VOICE: &str = "send.voice";
    pub const SEND_ROUND: &str = "send.round";
    pub const SEND_STICKER: &str = "send.sticker";
    pub const SEND_GIF: &str = "send.gif";
    /// Several photos, videos or files as one item (`Outgoing::Album`).
    pub const SEND_ALBUM: &str = "send.album";
    pub const SEND_POLL: &str = "send.poll";
    pub const SEND_QUIZ: &str = "send.quiz";
    pub const SEND_LOCATION: &str = "send.location";
    pub const SEND_CONTACT: &str = "send.contact";
    pub const SEND_DICE: &str = "send.dice";
    pub const SEND_EVENT: &str = "send.event";
    pub const SEND_CHECKLIST: &str = "send.checklist";
    pub const SEND_VIEW_ONCE: &str = "send.view_once";
    pub const SEND_SPOILER: &str = "send.spoiler";
    /// `MediaQuality::Hd` and `Original` are honoured for photos and videos.
    pub const SEND_HD: &str = "send.hd";
    pub const SEND_SILENT: &str = "send.silent";
    /// `SendOptions::at`: the network holds the message until then. Which
    /// times and kinds: `ChatLimits::schedule_min`, `schedule_max`,
    /// `schedule_kinds`.
    pub const SEND_SCHEDULE: &str = "send.schedule";
    /// `SendOptions::preview` travels with the message.
    pub const SEND_PREVIEW: &str = "send.preview";
    /// `SendOptions::reply_to`.
    pub const SEND_REPLY: &str = "send.reply";
    /// `SendOptions::quote`: a reply that quotes part of the original.
    pub const SEND_QUOTE: &str = "send.quote";
    /// `SendOptions::reply_chat`: a message of this chat can be answered in
    /// another chat (`action::REPLY_PRIVATE`).
    pub const SEND_REPLY_CHAT: &str = "send.reply_chat";
    /// `Outgoing::Pack`: a whole sticker pack as one message.
    pub const SEND_PACK: &str = "send.pack";
    /// `InlineQuery` and `SendInline`: results of a bot, asked for while
    /// writing.
    pub const SEND_INLINE: &str = "send.inline";
    /// I may write under another name: `ChatLimits::send_as`.
    pub const SEND_AS: &str = "send.as";
    /// `SendOptions::when_online`.
    pub const SEND_WHEN_ONLINE: &str = "send.when_online";
    /// `SendOptions::effect`, `ListEffects`.
    pub const SEND_EFFECT: &str = "send.effect";
    /// `SendOptions::preview_size` and `preview_above`.
    pub const SEND_PREVIEW_LAYOUT: &str = "send.preview_layout";
    /// `StartLive`: my position, kept up to date for a while.
    pub const SEND_LIVE: &str = "send.live_location";
    /// An emoji of a pack can be written inside a text (`TextEntity::emoji`).
    pub const SEND_CUSTOM_EMOJI: &str = "send.custom_emoji";

    // ---- message actions (chat level; `Message::actions` is per message) ----
    pub const MSG_REACT: &str = "msg.react";
    /// Any emoji may be a reaction (otherwise `ChatLimits::reactions`).
    pub const MSG_REACT_ANY: &str = "msg.react_any";
    pub const MSG_EDIT: &str = "msg.edit";
    /// Deleting for oneself is written to the network (the account's other
    /// devices lose the message too). Without it the hub hides the message
    /// on this device only.
    pub const MSG_DELETE_ME: &str = "msg.delete_me";
    /// Own messages can be deleted for everybody.
    pub const MSG_DELETE_ALL: &str = "msg.delete_all";
    /// I may delete other people's messages for everybody (admin).
    pub const MSG_DELETE_OTHERS: &str = "msg.delete_others";
    /// The network has a forward of its own (keeps the mark or the author).
    pub const MSG_FORWARD: &str = "msg.forward";
    /// A native forward can drop the author.
    pub const MSG_FORWARD_ANON: &str = "msg.forward_anon";
    pub const MSG_PIN: &str = "msg.pin";
    /// The star is written to the network. Without it the hub keeps it.
    pub const MSG_STAR: &str = "msg.star";
    /// `MessageInfo` tells who received, read or played a message.
    pub const MSG_INFO: &str = "msg.info";
    pub const MSG_REPORT: &str = "msg.report";
    /// The network can fetch history around any message id
    /// (`Backend::load_around`).
    pub const MSG_AROUND: &str = "msg.around";
    /// Messages here have an address. Read by the hub: `action::COPY_LINK`
    /// is offered when `Message::link` is set, or when this is listed; the
    /// address is then made when it is asked for (`Request::MessageLink`).
    pub const MSG_LINK: &str = "msg.link";
    /// `Transcribe`: a voice or round message as text.
    pub const MSG_TRANSCRIBE: &str = "msg.transcribe";
    /// `Translate`.
    pub const MSG_TRANSLATE: &str = "msg.translate";
    /// `KeepMessage`: in a chat with a timer, a message can be kept.
    pub const MSG_KEEP: &str = "msg.keep";
    /// `PinMessage::only_me`.
    pub const MSG_PIN_ME: &str = "msg.pin_me";

    // ---- information page (chat level) ----
    pub const INFO_PAGE: &str = "info.page";
    pub const INFO_MEMBERS: &str = "info.members";
    /// `ListMembers::query` is answered by the network (large groups). Read
    /// by the hub: without it the hub filters the whole list it holds. The
    /// field for searching is offered either way.
    pub const INFO_MEMBER_SEARCH: &str = "info.member_search";
    /// `ListShared` is answered by the network, not only from the store.
    pub const INFO_SHARED: &str = "info.shared";
    pub const INFO_COMMON: &str = "info.common";
    /// Security code of an end-to-end encrypted chat.
    pub const INFO_SECURITY_CODE: &str = "info.security_code";
    /// Read by the hub: the presence of this direct chat is asked for and
    /// kept fresh (`Backend::watch`, `Header::presence`) only with it.
    pub const INFO_PRESENCE: &str = "info.presence";
    /// Read by the interfaces: "{n} online" is shown only with it.
    pub const INFO_ONLINE_COUNT: &str = "info.online_count";
    /// The person of this direct chat can be verified
    /// (`Request::Verification`).
    pub const INFO_VERIFY: &str = "info.verify";
    /// `Statistics` of this chat or of a post of it.
    pub const INFO_STATS: &str = "info.stats";
    /// `Catalogue`: the other side sells things.
    pub const INFO_CATALOGUE: &str = "info.catalogue";

    // ---- administration (chat level: what I may do here, now) ----
    pub const ADMIN_NAME: &str = "admin.name";
    pub const ADMIN_DESCRIPTION: &str = "admin.description";
    pub const ADMIN_PICTURE: &str = "admin.picture";
    pub const ADMIN_ADD: &str = "admin.add";
    pub const ADMIN_REMOVE: &str = "admin.remove";
    /// Make and unmake admins.
    pub const ADMIN_ROLES: &str = "admin.roles";
    /// Individual admin rights can be chosen (`Member::rights`).
    pub const ADMIN_RIGHTS: &str = "admin.rights";
    /// I may set the member tag or admin title of OTHER members.
    pub const ADMIN_TAGS: &str = "admin.tags";
    /// I may set my own tag here: `AdminAction::Role` with only `tag`, on
    /// myself. `ADMIN_TAGS` includes it.
    pub const ADMIN_MY_TAG: &str = "admin.my_tag";
    /// Restrict or ban a member, list and lift bans.
    pub const ADMIN_BAN: &str = "admin.ban";
    /// `ChatSettings` can be changed; each field says by itself whether it
    /// applies (`None` = not in this chat).
    pub const ADMIN_SETTINGS: &str = "admin.settings";
    pub const ADMIN_LINK: &str = "admin.link";
    /// More than the one main link: named, expiring, limited links.
    pub const ADMIN_LINKS: &str = "admin.links";
    pub const ADMIN_REQUESTS: &str = "admin.requests";
    pub const ADMIN_DISAPPEARING: &str = "admin.disappearing";
    /// Forum topics can be created (the chat is a forum and I may).
    pub const ADMIN_TOPICS: &str = "admin.topics";
    pub const ADMIN_TRANSFER: &str = "admin.transfer";
    /// Recent actions of the admins (`AdminAction::Log`).
    pub const ADMIN_LOG: &str = "admin.log";
    /// `AdminAction::Children`: groups can be put into this community, taken
    /// out of it, and made inside it (`NewChat::parent`).
    pub const ADMIN_CHILDREN: &str = "admin.children";
    /// `AdminAction::Reports`: messages that members reported to the admins.
    pub const ADMIN_REPORTS: &str = "admin.reports";

    // ---- calls (chat level: with this chat; account level: at all) ----
    pub const CALL_VOICE: &str = "call.voice";
    pub const CALL_VIDEO: &str = "call.video";
    pub const CALL_GROUP: &str = "call.group";
    /// Video can be added to a running voice call.
    pub const CALL_UPGRADE: &str = "call.upgrade";
    pub const CALL_SCREEN: &str = "call.screen";
    /// `CreateCallLink`, `PreviewCallLink`, `CallAction::Join`.
    pub const CALL_LINK: &str = "call.link";

    // ---- account level only ----
    /// The backend derives the network's send token from
    /// `SendOptions::local_id`, so that repeating a send cannot deliver twice.
    /// Read by the hub: without it nothing whose outcome is unknown is
    /// repeated by itself.
    pub const SEND_TOKEN: &str = "send.token";
    pub const ACCOUNT_PROFILE: &str = "account.profile";
    /// Read by the interfaces: the username of the profile page is a field
    /// with it, a plain line without it.
    pub const ACCOUNT_USERNAME: &str = "account.username";
    pub const ACCOUNT_PRIVACY: &str = "account.privacy";
    pub const ACCOUNT_OPTIONS: &str = "account.options";
    pub const ACCOUNT_SESSIONS: &str = "account.sessions";
    /// Other sessions can be ended from here.
    pub const ACCOUNT_END_SESSIONS: &str = "account.end_sessions";
    pub const ACCOUNT_BLOCKED: &str = "account.blocked";
    pub const ACCOUNT_TWO_STEP: &str = "account.two_step";
    pub const ACCOUNT_STARRED: &str = "account.starred";
    /// This session can be verified against another one of mine.
    pub const ACCOUNT_VERIFY: &str = "account.verify";
    /// `Recovery`: set up, reset or switch off the recovery key.
    pub const ACCOUNT_RECOVERY: &str = "account.recovery";
    /// `LoginStart::Network`, `LogoutNetwork`: networks inside this account
    /// can be connected and disconnected.
    pub const ACCOUNT_NETWORKS: &str = "account.networks";
    /// `AccountAction::ApproveLogin`: another device can be let in from here.
    pub const ACCOUNT_APPROVE_LOGIN: &str = "account.approve_login";
    /// `SetProxy`.
    pub const ACCOUNT_PROXY: &str = "account.proxy";
    /// `AccountAction::LoadHistory`.
    pub const ACCOUNT_HISTORY: &str = "account.history";
    /// `AccountAction::Password`: the account's own password.
    pub const ACCOUNT_PASSWORD: &str = "account.password";
    /// `AccountAction::ExportKeys`, `ImportKeys`.
    pub const ACCOUNT_KEYS: &str = "account.keys";
    /// The account is a business: `AccountPageKind::Business`, `ListAgents`,
    /// `AssignChat`.
    pub const ACCOUNT_BUSINESS: &str = "account.business";
    /// `AccountAction::ChangePhone`.
    pub const ACCOUNT_PHONE: &str = "account.phone";
    /// `ExportChat` without a chat: the server hands out everything.
    pub const ACCOUNT_EXPORT: &str = "account.export";
    /// `OrderPinned`.
    pub const CHAT_ORDER: &str = "chat.order";
    /// `SaveContact`, `RemoveContact`.
    pub const CONTACTS_EDIT: &str = "contacts.edit";
    /// `QuickReplies` and what goes with it.
    pub const QUICK_REPLIES: &str = "quick_replies";
    /// `ListBots`: the network offers automated accounts.
    pub const BOTS: &str = "bots";
    /// `ListStories`, `GetStories`, `SeeStory`, `MuteStories`, `ReactStory`.
    pub const STORIES_VIEW: &str = "stories.view";
    /// `PostStory`, `EditStory`, `DeleteStory`, `KeepStory`.
    pub const STORIES_POST: &str = "stories.post";
    /// `StoryViews`: who saw mine.
    pub const STORIES_VIEWERS: &str = "stories.viewers";
    pub const NEW_GROUP: &str = "new.group";
    pub const NEW_CHANNEL: &str = "new.channel";
    /// `NewChat` of kind "community".
    pub const NEW_COMMUNITY: &str = "new.community";
    /// `JoinChat` and `InvitePreview`.
    pub const NEW_JOIN: &str = "new.join";
    /// `Search` with `SearchScope::Network` finds messages on the server.
    pub const SEARCH_MESSAGES: &str = "search.messages";
    /// ... and people, groups and channels that are not in the chat list.
    pub const SEARCH_PUBLIC: &str = "search.public";
    /// `SearchScope::Posts`: posts of public channels I am not in.
    pub const SEARCH_POSTS: &str = "search.posts";
    /// `ListSaved`: the chat with oneself can be seen by where the messages
    /// came from. `SearchFilter::tag` works there too.
    pub const SAVED_ORIGINS: &str = "saved.origins";
    pub const FOLDERS: &str = "folders";
    pub const FOLDERS_EDIT: &str = "folders.edit";
    /// `ShareFolder`, `PreviewFolder`, `JoinFolder`, `LeaveFolder`.
    pub const FOLDERS_SHARE: &str = "folders.share";
    /// Packs are objects on this network (`StickerPack`), and can be
    /// installed and removed as a whole.
    pub const PACKS: &str = "packs";
    /// The account can own packs: a pack of the library can be copied to it
    /// as one pack (`Backend::mirror_pack`).
    pub const PACKS_OWN: &str = "packs.own";
    /// `FindPacks` and `FindStickers`: the network's public packs.
    pub const PACKS_SEARCH: &str = "packs.search";
    /// `OrderPacks` and `ArchivePack`.
    pub const PACKS_ORDER: &str = "packs.order";
    /// `ListGifs`, `SaveGif`, `Outgoing::Gif`.
    pub const GIFS: &str = "gifs";
}

/// Names in `Message::actions`.
pub mod action {
    pub const REPLY: &str = "reply";
    pub const REACT: &str = "react";
    pub const EDIT: &str = "edit";
    /// Deleted for this account on the network.
    pub const DELETE_ME: &str = "delete_me";
    /// Hidden on this device only (the network has no "delete for me" here).
    pub const HIDE: &str = "hide";
    pub const DELETE_ALL: &str = "delete_all";
    pub const FORWARD: &str = "forward";
    pub const COPY: &str = "copy";
    /// Save the media to a folder of the user.
    pub const SAVE: &str = "save";
    pub const PIN: &str = "pin";
    pub const UNPIN: &str = "unpin";
    pub const STAR: &str = "star";
    pub const UNSTAR: &str = "unstar";
    pub const INFO: &str = "info";
    pub const REPORT: &str = "report";
    pub const COPY_LINK: &str = "copy_link";
    /// Failed or waiting: `RetrySend`.
    pub const RETRY: &str = "retry";
    /// Queued, waiting or failed: `DeleteMessages` drops it unsent.
    pub const DISCARD: &str = "discard";
    /// Scheduled on the network: send it now.
    pub const SEND_NOW: &str = "send_now";
    pub const VOTE: &str = "vote";
    pub const CLOSE_POLL: &str = "close_poll";
    /// Opens the chat named by `Message::thread`.
    pub const OPEN_THREAD: &str = "open_thread";
    /// Answer a member of a group in the direct chat with them.
    pub const REPLY_PRIVATE: &str = "reply_private";
    /// `KeepMessage`.
    pub const KEEP: &str = "keep";
    pub const UNKEEP: &str = "unkeep";
    /// `Transcribe`, `Translate`.
    pub const TRANSCRIBE: &str = "transcribe";
    pub const TRANSLATE: &str = "translate";
    /// `EditEvent`: my event, not over yet.
    pub const EDIT_EVENT: &str = "edit_event";
    /// `AddPollOption`.
    pub const ADD_OPTION: &str = "add_option";
    /// `AddChecklistItems`.
    pub const ADD_ITEMS: &str = "add_items";
    /// `StopLive`: my live location, still running.
    pub const STOP_LIVE: &str = "stop_live";
}

/// Reason codes of a failed or waiting send (`SendState::code`). The human
/// sentence stays in `Message::error`; interfaces translate by code and show
/// `error` for a code they do not know.
pub mod fail {
    /// No connection. Retried by itself.
    pub const OFFLINE: &str = "offline";
    /// No answer in time; whether it left is not known. Retried by itself
    /// with the same send token, only for a backend with `cap::SEND_TOKEN`.
    /// A backend never uses it for something it cannot repeat safely (a
    /// message whose id the library chooses): that is `OTHER` with a
    /// sentence that asks to look at the chat first.
    pub const UNCONFIRMED: &str = "unconfirmed";
    /// The network asks to wait (`SendState::at`). Retried by itself.
    pub const RATE: &str = "rate";
    /// Slow mode of the chat (`SendState::at`). Retried by itself.
    pub const SLOW_MODE: &str = "slow_mode";
    /// The bridge is down. Never retried on a timer: the message may have
    /// reached the remote network already, and a second try is a second
    /// message there. The hub holds it (`SendPhase::Waiting`, no time) until
    /// `Account::bridges` shows that network connected, tries once by
    /// itself, and after a second failure leaves it to the user (`Failed`,
    /// `retry: true`).
    pub const BRIDGE_DOWN: &str = "bridge_down";
    /// Keys or sessions are missing and being fetched. Retried by itself.
    pub const ENCRYPTION: &str = "encryption";
    /// The upload failed. Retried by itself.
    pub const UPLOAD: &str = "upload";
    /// Writing is not allowed here (rights, admins only, closed topic, a
    /// chat that only the phone may write in).
    pub const NOT_ALLOWED: &str = "not_allowed";
    /// This kind of message is not allowed here (media, stickers, polls).
    pub const KIND_NOT_ALLOWED: &str = "kind_not_allowed";
    pub const NOT_MEMBER: &str = "not_member";
    /// Blocked by the other side, or the other side's privacy refuses it.
    pub const REFUSED_BY_PEER: &str = "refused_by_peer";
    /// I blocked this user.
    pub const BLOCKED: &str = "blocked";
    pub const CHAT_GONE: &str = "chat_gone";
    pub const TOO_LONG: &str = "too_long";
    pub const TOO_LARGE: &str = "too_large";
    /// The network refused the file (format, size of a sticker, codec).
    pub const BAD_MEDIA: &str = "bad_media";
    /// The file to send is no longer on this device.
    pub const FILE_MISSING: &str = "file_missing";
    /// Needs a paid subscription of the network.
    pub const NEEDS_PLAN: &str = "needs_plan";
    /// The account is signed out or restricted by its network.
    pub const ACCOUNT: &str = "account";
    /// The bridge reported a permanent failure (`Message::error` has its text).
    pub const BRIDGE_REFUSED: &str = "bridge_refused";
    /// Gave up after the retry window (24 hours).
    pub const EXPIRED: &str = "expired";
    pub const OTHER: &str = "other";
}

/// Values of `Chat::shape`: what the chat is beyond `ChatKind`.
pub mod shape {
    /// The chat with oneself (Saved Messages, Message yourself, notes room).
    pub const SAVED: &str = "saved";
    pub const BOT: &str = "bot";
    /// A business or official account.
    pub const BUSINESS: &str = "business";
    /// A group that keeps its messages in topics; its topics are chats of
    /// shape `TOPIC` whose `Chat::parent` is this chat. The forum carries
    /// the unread count of all its topics.
    pub const FORUM: &str = "forum";
    /// A topic of a forum, or the comments and answers of one message
    /// (`Message::thread`). It is counted nowhere by itself: not in a tab,
    /// not in the launcher, not in a folder, not in `Archived`. Its parent
    /// carries the number.
    pub const TOPIC: &str = "topic";
    /// A container of groups (WhatsApp community, Telegram community):
    /// listed, opens its information page, has no messages. A Matrix space
    /// is NOT one: it is a `Folder` of kind "space", and
    /// `Backend::chat_info` accepts its folder id for its page.
    pub const COMMUNITY: &str = "community";
    /// The announcement group of a community.
    pub const ANNOUNCEMENTS: &str = "announcements";
    /// An outgoing-only list of recipients.
    pub const BROADCAST: &str = "broadcast";
    /// The service chat of the network (login codes, notices).
    pub const SERVICE: &str = "service";
}

/// Admin rights and member restrictions (`Member::rights`,
/// `ChatInfo::my_rights`, `ChatSettings::member_rights`).
pub mod right {
    pub const CHANGE_INFO: &str = "change_info";
    pub const DELETE_MESSAGES: &str = "delete_messages";
    pub const BAN: &str = "ban";
    pub const INVITE: &str = "invite";
    pub const PIN: &str = "pin";
    pub const ADD_ADMINS: &str = "add_admins";
    pub const POST: &str = "post";
    pub const EDIT_POSTS: &str = "edit_posts";
    pub const TOPICS: &str = "topics";
    pub const CALLS: &str = "calls";
    pub const ANONYMOUS: &str = "anonymous";
    pub const TAGS: &str = "tags";
    // What plain members may do (default rights and restrictions):
    pub const SEND_TEXT: &str = "send_text";
    pub const SEND_MEDIA: &str = "send_media";
    pub const SEND_STICKERS: &str = "send_stickers";
    pub const SEND_VOICE: &str = "send_voice";
    pub const SEND_FILES: &str = "send_files";
    pub const SEND_POLLS: &str = "send_polls";
    pub const SEND_LINKS: &str = "send_links";
    pub const REACT: &str = "react";
}

/// Limits of an account on its network. `None` means "not known", never zero.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct AccountLimits {
    pub pinned_chats: Option<u32>,
    pub folders: Option<u32>,
    /// Chats one forward may go to at once.
    pub forward_chats: Option<u32>,
    pub group_name: Option<u32>,
    pub group_description: Option<u32>,
    /// Bytes of the largest file that can be sent.
    pub file: Option<u64>,
    /// Favourite stickers the network keeps: beyond it the oldest leaves.
    pub favorite_stickers: Option<u32>,
    /// Saved GIFs, in the same way.
    pub gifs: Option<u32>,
    /// What can be edited in a contact besides the first name: "last",
    /// "note", "picture", "share_phone".
    pub contact_fields: Vec<String>,
}

/// Limits of one chat. `None` everywhere means "not known", never zero.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ChatLimits {
    /// Characters of a text message; longer text is split by the hub.
    pub text: Option<u32>,
    pub caption: Option<u32>,
    pub file: Option<u64>,
    pub album: Option<u32>,
    /// Seconds after sending during which an own message can be edited.
    /// `None`: no end.
    pub edit_window: Option<u32>,
    /// Seconds during which an own message can be deleted for everybody.
    pub delete_window: Option<u32>,
    /// The same for an admin deleting somebody else's message.
    pub delete_others_window: Option<u32>,
    /// Reactions one user may put on one message.
    pub reactions_each: Option<u32>,
    /// The only reactions allowed. `None`: see `cap::MSG_REACT_ANY`.
    pub reactions: Option<Vec<String>>,
    pub poll_options: Option<u32>,
    pub pinned_messages: Option<u32>,
    /// Choices for how long a message stays pinned, in seconds; 0 = no end.
    /// Empty: a pin has no duration here.
    pub pin_durations: Vec<u32>,
    /// Choices of the disappearing timer, in seconds.
    pub disappearing: Vec<u32>,
    /// Slow mode: seconds a member must wait between messages. `None`: off
    /// or it does not apply to me.
    pub slow_mode: Option<u32>,
    /// When I may send here next. Set by the backend from the network and
    /// moved forward by the hub after each send.
    pub next_send: Option<Timestamp>,
    /// With `cap::SEND_SCHEDULE`: how far ahead `SendOptions::at` must and may
    /// lie, in seconds from now. The hub refuses a time outside them; the
    /// sheet for date and time offers none. `None`: 10 seconds, and no end.
    pub schedule_min: Option<u32>,
    pub schedule_max: Option<u32>,
    /// What can be scheduled: names of `Outgoing` ("text") and, for
    /// `Outgoing::Media`, of the kind of file ("image", "video", "gif",
    /// "voice", ...). Empty: everything that can be sent here.
    pub schedule_kinds: Vec<String>,
    /// Pictures of the entries of `reactions` that are `emoji:<id>`: (name,
    /// file).
    pub reaction_pictures: Vec<(String, String)>,
    /// What can be chosen for a new poll besides the question, the options
    /// and several answers: "anonymous", "ends", "open" (others may add
    /// options), "explanation". What is not named has no switch. And
    /// "close": a poll of mine can be closed by hand; the hub offers
    /// `action::CLOSE_POLL` only with it.
    pub poll_parts: Vec<String>,
    /// Under which names I may write here (`SendOptions::send_as`), the one in
    /// use first. Fewer than two: no control is shown.
    pub send_as: Vec<Contact>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Membership {
    /// Also every direct chat, and every chat stored before this field.
    #[default]
    Member,
    /// I left; the chat stays listed with its history.
    Left,
    Removed,
    Banned,
    /// Invited, not answered yet: the composer is replaced by Accept and
    /// Decline.
    Invited,
    /// I asked to join and wait for an admin.
    Requested,
    /// Not a member, reading a public chat.
    Visitor,
}

/// Why the composer is closed.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Closed {
    /// "admins_only", "restricted", "not_member", "blocked" (by me), "channel"
    /// (readers cannot post), "topic_closed", "bot_not_started",
    /// "deleted_account", "needs_plan", "request" (a message request to accept
    /// first), "bridge" (the bridge is not connected), "phone_only" (this
    /// person or group does not allow linked devices; the account's phone can
    /// still write, and the sentence says so; there is no remedy here).
    pub reason: String,
    /// Restricted until this time, when it ends.
    pub until: Option<Timestamp>,
    /// What one button in place of the composer would do, when something
    /// can be done: "unblock", "join", "start", "accept".
    pub remedy: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Mirror {
    /// Effective network of the other copy.
    pub network: String,
    /// Address of the conversation on that network.
    pub remote: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaQuality {
    #[default]
    Standard,
    /// The better copy of a photo or video. Interfaces draw the mark "HD".
    Hd,
    /// Sent untouched, as a file would be.
    Original,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MediaPart {
    #[default]
    Main,
    Motion,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendPhase {
    /// Behind another message of the same chat.
    #[default]
    Queued,
    Uploading,
    /// Handed to the network, no answer yet.
    Sending,
    /// Held until `SendState::at`: slow mode, a wait asked by the network,
    /// no connection, the next automatic try.
    Waiting,
    /// Held by the network until `SendState::at` (`SendOptions::at`).
    Scheduled,
    /// Given up; `Message::status` is `Delivery::Failed`.
    Failed,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SendState {
    pub phase: SendPhase,
    /// `Waiting`: when the next try happens. `Scheduled`: when it is due.
    pub at: Option<Timestamp>,
    /// Tries made so far.
    pub attempts: u32,
    /// Name from `fail`; empty while nothing went wrong.
    pub code: String,
    /// `Failed`: trying again can work (`action::RETRY` is offered).
    pub retry: bool,
}

/// A stretch of formatted text. `start` and `len` count Unicode code
/// points of the body, so that neither interface depends on the other's
/// string encoding.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct TextEntity {
    pub start: u32,
    pub len: u32,
    /// "bold", "italic", "underline", "strike", "code", "pre", "quote",
    /// "spoiler", "link", "mention", "hashtag", "command", "email", "phone",
    /// "emoji" (a custom emoji; `value` is its file when it is here).
    pub kind: String,
    /// Link target, mentioned user id, language of a `pre` block.
    #[serde(default)]
    pub value: Option<String>,
    /// Of a custom emoji: `emoji:<id>`, its name on the network. This is what
    /// a backend reads when the text is sent or edited; the text itself holds
    /// a plain emoji in that place.
    #[serde(default)]
    pub emoji: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ReplyPreview {
    pub sender_name: String,
    /// Text or caption, cut to 200 characters; for media without caption,
    /// empty (the interface names the kind).
    pub text: String,
    pub kind: Option<MediaKind>,
    pub thumbnail: Option<String>,
    /// The part that was quoted, when the reply quotes a part.
    pub quote: Option<String>,
    /// The original lives in another chat of the account.
    pub chat: Option<String>,
    /// The original was deleted or cannot be reached: `text`, `quote` and
    /// `thumbnail` are empty. Once the hub has set it, a later upsert with
    /// the old text does not bring it back.
    pub gone: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Forwarded {
    /// Name of the original author; `None` when the network hides it or
    /// only marks the message as forwarded.
    pub name: Option<String>,
    /// Chat and message it came from, when they can be opened.
    pub chat: Option<String>,
    pub message: Option<String>,
    /// "Forwarded many times".
    pub many: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Button {
    /// What `Request::PressButton` takes.
    pub id: String,
    pub label: String,
    /// "reply" (sends the label as my answer), "callback" (asks the bot),
    /// "url", "call", "copy", "list" (opens `choices`), "flow" (cannot be
    /// opened here; drawn disabled).
    pub kind: String,
    /// Address, number or text of `url`, `call`, `copy`.
    pub value: Option<String>,
    /// Rows of a `list` button.
    pub choices: Vec<Button>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct PollOption {
    pub id: String,
    pub text: String,
    /// `None` while results are hidden.
    pub votes: Option<u32>,
    pub mine: bool,
    /// Quiz, once answered or closed.
    pub correct: Option<bool>,
    /// I added it and may take it out again (`RemovePollOption`).
    pub removable: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Poll {
    pub question: String,
    pub options: Vec<PollOption>,
    pub multiple: bool,
    pub quiz: bool,
    /// Voters are not shown to anybody.
    pub anonymous: bool,
    pub closed: bool,
    pub voters: Option<u32>,
    pub ends: Option<Timestamp>,
    /// Quiz: shown after answering.
    pub explanation: Option<String>,
    /// For a new quiz: index of the right option.
    pub correct: Option<u32>,
    /// I may add options to it now. For a new poll: others may.
    pub can_add: bool,
}

/// Coordinates are whole numbers, in millionths of a degree, so that
/// `Content` and `Message` keep deriving `Eq`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Location {
    pub latitude: i32,
    pub longitude: i32,
    /// Name and address of a place.
    pub name: Option<String>,
    pub address: Option<String>,
    /// A live location: updated until this time. Sent by `StartLive`, never
    /// through `Outgoing::Location`.
    pub live_until: Option<Timestamp>,
    /// Live: when the position last changed, how exact it is (metres) and
    /// where the person is heading (degrees).
    pub updated: Option<Timestamp>,
    pub accuracy: Option<u32>,
    pub heading: Option<u32>,
    /// Map picture supplied by the network, when there is one.
    pub thumbnail: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SharedContact {
    pub name: String,
    pub phones: Vec<String>,
    /// The whole card, for "Save contact".
    pub vcard: Option<String>,
    /// `Contact::id` when the person is on this network: "Message" opens
    /// the chat.
    pub contact: Option<String>,
}

/// A centred line of a chat. Interfaces translate by `kind` and fall back
/// to `text` for a kind they do not know.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ServiceLine {
    /// "created", "renamed", "picture", "picture_removed", "description",
    /// "joined", "joined_by_link", "joined_by_request", "added", "left",
    /// "removed", "promoted", "demoted", "pinned", "settings", "timer",
    /// "encryption", "security_code", "migrated", "topic_created",
    /// "topic_edited", "call_started", "call_ended", "blocked", "unblocked",
    /// "screenshot", "contact_joined", "business", "other".
    pub kind: String,
    pub actor: Option<String>,
    pub actor_name: Option<String>,
    /// Names of the people or things it is about.
    pub targets: Vec<String>,
    /// New title, timer in seconds, setting name.
    pub value: Option<String>,
    /// The whole line in English.
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct EventInfo {
    pub name: String,
    pub description: Option<String>,
    pub start: Timestamp,
    pub end: Option<Timestamp>,
    pub place: Option<String>,
    /// Link of the call it comes with.
    pub link: Option<String>,
    pub cancelled: bool,
    /// "going", "maybe", "not_going"; `None`: not answered.
    pub mine: Option<String>,
    pub going: Option<u32>,
    /// The people behind the numbers can be listed (`EventGuests`).
    pub guests: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Checklist {
    pub title: String,
    pub items: Vec<ChecklistItem>,
    pub others_can_add: bool,
    pub others_can_mark: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ChecklistItem {
    pub id: String,
    pub text: String,
    pub done: bool,
    pub done_by: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Card {
    /// "product", "order", "invoice", "invite", "story", "post", "game",
    /// "giveaway", "article", "sticker_pack", "other". Opened by: `Order`,
    /// `JoinChat`, `GetStories` (`story`), `OpenArticle`, `ViewPack`
    /// (`pack`); the others by `url`.
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub footer: Option<String>,
    pub image: Option<String>,
    /// Opened in the browser by the card's action, when set.
    pub url: Option<String>,
    /// An invitation: what `Request::JoinChat` takes.
    pub invite: Option<String>,
    /// A sticker pack: what `Request::ViewPack` takes.
    pub pack: Option<String>,
    /// A shared story: (peer, id).
    pub story: Option<(String, String)>,
}

/// What `Request::Send` sends.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outgoing {
    Text {
        body: String,
        #[serde(default)]
        entities: Vec<TextEntity>,
    },
    Media(OutgoingMedia),
    /// Two or more photos and videos, or files, as one item. The caption of
    /// the first is the caption of the album.
    Album { items: Vec<OutgoingMedia> },
    /// A sticker of the library.
    Sticker { sticker: String },
    Poll(Poll),
    Location(Location),
    Contacts { contacts: Vec<SharedContact> },
    Dice { emoji: String },
    Event(EventInfo),
    Checklist(Checklist),
    /// A whole pack of the library (`cap::SEND_PACK`). The hub turns it into
    /// `Backend::send_pack`: a backend never receives this variant.
    Pack { pack: String },
    /// A GIF of `Reply::Gifs`: `Gif::id`. Sent without an upload.
    Gif { gif: String },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SendOptions {
    pub reply_to: Option<String>,
    /// With `reply_to`: the part of the original that is quoted.
    pub quote: Option<String>,
    /// No sound on the other side.
    pub silent: bool,
    /// Deliver at this time (`cap::SEND_SCHEDULE`).
    pub at: Option<Timestamp>,
    /// The preview chosen in the composer. `None` with `no_preview == false`
    /// leaves it to the network.
    pub preview: Option<LinkPreview>,
    pub no_preview: bool,
    /// Id for the pending message, chosen by the interface ("local-...");
    /// the hub makes one when it is `None`. It is also the send token.
    pub local_id: Option<String>,
    /// `reply_to` is a message of this chat, not of the one written in
    /// (`cap::SEND_REPLY_CHAT`).
    pub reply_chat: Option<String>,
    /// An answer to a story: (peer, id). Sent in the direct chat.
    pub story: Option<(String, String)>,
    /// `Contact::id` of an entry of `ChatLimits::send_as`.
    pub send_as: Option<String>,
    /// Deliver when the other side is next online (`cap::SEND_WHEN_ONLINE`).
    /// Goes without `at`.
    pub when_online: bool,
    /// `Effect::id`.
    pub effect: Option<String>,
    /// Picture of the preview: "large" or "small"; `None`: the network
    /// decides.
    pub preview_size: Option<String>,
    pub preview_above: bool,
}

/// One destination of a forward.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Target {
    pub account: String,
    pub chat: String,
}

/// Which message a window of history is built around.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Message(String),
    /// The first message at or after this time.
    Time(Timestamp),
    FirstUnread,
    /// The oldest unread message that mentions me, after this one (`None`: the
    /// first). From the store; when `Chat::mentions` counts more than the
    /// store knows, from the network (`Backend::load_at`).
    NextMention {
        #[serde(default)]
        after: Option<String>,
    },
    /// The same for reactions to my messages that I have not seen.
    NextReaction {
        #[serde(default)]
        after: Option<String>,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    #[default]
    Member,
    Admin,
    Owner,
    /// A member with fewer rights than the others (`Member::rights` lists
    /// what is taken away).
    Restricted,
    Banned,
    Invited,
    /// Asked to join.
    Requested,
    Left,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemberFilter {
    #[default]
    All,
    Admins,
    Restricted,
    Banned,
    Requested,
    Bots,
    Contacts,
    /// People who left or were removed (`Member::when`), as far back as the
    /// network or the store tells.
    Past,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    #[default]
    Everyone,
    Admins,
}

/// Settings of a group, channel or room. A field that is `None` does not
/// exist in this chat and its row is not shown. In `AdminAction::Settings`
/// only the fields that are `Some` are changed.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ChatSettings {
    pub send: Option<Who>,
    pub edit_info: Option<Who>,
    pub add_members: Option<Who>,
    /// New members wait for an admin.
    pub approval: Option<bool>,
    /// Seconds; 0 = off.
    pub slow_mode: Option<u32>,
    /// Seconds; 0 = off.
    pub disappearing: Option<u32>,
    /// New members see the earlier history.
    pub history_for_new: Option<bool>,
    /// Forwarding and saving are forbidden to everybody. Not WhatsApp's
    /// "restricted chat": that is `limited_sharing`.
    pub protect: Option<bool>,
    /// What plain members may do: names of `right`.
    pub member_rights: Option<Vec<String>>,
    /// Allowed reactions; an empty list forbids them all.
    pub reactions: Option<Vec<String>>,
    /// Posts carry the author's name (channels).
    pub signatures: Option<bool>,
    /// The group keeps its messages in topics.
    pub topics: Option<bool>,
    /// Public @name or alias; `Some("")` = private.
    pub public_name: Option<String>,
    // -- the six of WhatsApp --
    /// Who may use and hand out the invitation link.
    pub invite_link: Option<Who>,
    /// Who may send recent messages along to somebody they add.
    pub share_history: Option<Who>,
    /// Messages forwarded many times are accepted.
    pub forwarded_many: Option<bool>,
    /// Members can report messages to the admins (`AdminAction::Reports`).
    pub admin_reports: Option<bool>,
    /// No export of the chat and no automatic saving of its media.
    pub limited_sharing: Option<bool>,
    /// Who may put groups into this community. Only read on one that
    /// exists: the library sets it when a community is created.
    pub subgroups: Option<Who>,
    // -- the rarer ones of Telegram --
    /// Id of the group where a channel's posts are discussed; `Some("")`:
    /// none. `NewChat` cannot set it.
    pub linked: Option<String>,
    /// Members do not see each other.
    pub hide_members: Option<bool>,
    pub spam_filter: Option<bool>,
    /// Only members write in the discussion group.
    pub join_to_send: Option<bool>,
    /// Posts are translated for each reader.
    pub auto_translate: Option<bool>,
    /// `StickerPack::id` of the group's own packs; `Some("")`: none.
    pub sticker_pack: Option<String>,
    pub emoji_pack: Option<String>,
    /// Only admins write, and there is no limit of members. It cannot be
    /// undone: `Some(false)` can become `true`, never back.
    pub broadcast: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct InviteLink {
    pub url: String,
    pub name: Option<String>,
    /// The chat's main link.
    pub main: bool,
    pub revoked: bool,
    pub expires: Option<Timestamp>,
    pub limit: Option<u32>,
    pub uses: Option<u32>,
    /// People who join by it wait for an admin.
    pub approval: bool,
    pub creator_name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum SharedKind {
    /// Photos and videos.
    #[default]
    Media,
    Documents,
    Links,
    Voice,
    Audio,
    Gifs,
    Polls,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct SharedCount {
    pub kind: SharedKind,
    pub count: u32,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Encryption {
    /// "none", "transport" (the network can read it), "end_to_end",
    /// "bridge" (encrypted up to a bridge, which reads it).
    pub kind: String,
    /// End to end: the other side's keys were checked by the user.
    pub verified: Option<bool>,
    /// Digits of the security code, in the network's grouping.
    pub code: Option<String>,
}

/// When somebody was last seen.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Presence {
    pub online: Option<bool>,
    pub last_seen: Option<Timestamp>,
    /// When the network gives no time: "recently", "week", "month",
    /// "long_ago", "hidden".
    pub about: Option<String>,
}

/// What to offer in a chat with somebody who is not a contact.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Stranger {
    /// In this order: "add" (`SaveContact`), "block" (`SetBlocked`),
    /// "report" (`Report`), "share_phone" (`SaveContact` with
    /// `share_my_phone`), "close" (`CloseStranger`).
    pub actions: Vec<String>,
    /// Country of the number, as the network or its prefix tells it (two
    /// letters).
    pub country: Option<String>,
    /// Groups in common.
    pub common: Option<u32>,
}

/// One command of a bot.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Command {
    /// Without the `/`.
    pub name: String,
    pub text: String,
    /// Groups with several bots: whose command it is (its @name).
    pub bot: Option<String>,
}

/// How a chat looks. The interface may use it or not.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Look {
    /// What `SetLook` takes; empty for one that cannot be chosen again.
    pub id: String,
    pub name: Option<String>,
    /// "#rrggbb", the main one first.
    pub colours: Vec<String>,
    /// File of the background.
    pub picture: Option<String>,
}

/// A public name of an account or a channel that has several.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct PublicName {
    pub name: String,
    pub active: bool,
    /// The one that can be renamed; the others can only be switched on, off
    /// and put in another order.
    pub main: bool,
}

/// How far a group or channel was boosted by its members.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Boosts {
    pub level: u32,
    pub count: u32,
    /// Boosts needed for the next level.
    pub next: Option<u32>,
    /// Boosts of mine in it.
    pub mine: u32,
}

/// The line under the title of a conversation, as data. The interface composes
/// it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Header {
    pub account: String,
    pub chat: String,
    /// Direct chats.
    pub presence: Option<Presence>,
    /// Groups and channels.
    pub members: Option<u32>,
    pub online: Option<u32>,
    /// Channels say "subscribers".
    pub subscribers: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Activity {
    pub user: String,
    pub name: String,
    /// "typing", "recording_voice", "recording_video", "sending_photo",
    /// "sending_video", "sending_file", "choosing_sticker", "playing".
    pub kind: String,
}

/// Everything the information page of a chat shows, for a contact, a group,
/// a channel, a forum topic and a bridged room alike. Every part is
/// optional: a backend fills what its network tells, and a row whose value
/// is `None` or empty is not shown.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ChatInfo {
    pub account: String,
    pub chat: String,
    // -- identity --
    pub name: String,
    /// The name the contact chose, when `name` is the one in my contacts.
    pub own_name: Option<String>,
    /// Full-size picture; `Chat::avatar` stays the small one.
    pub picture: Option<String>,
    pub phone: Option<String>,
    pub username: Option<String>,
    /// About text of a person, description of a group or channel.
    pub about: Option<String>,
    /// Who set the description and when.
    pub about_by: Option<String>,
    pub about_ts: Option<Timestamp>,
    pub created: Option<Timestamp>,
    pub created_by: Option<String>,
    /// Business accounts: category, address, website, e-mail, hours.
    pub business: Vec<InfoRow>,
    /// Public address of the chat.
    pub link: Option<String>,
    pub in_contacts: Option<bool>,
    /// As I saved this person: what the sheet "Edit contact" starts with, and
    /// my note about them. Only I see them.
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub note: Option<String>,
    /// The emoji that goes with `about`, and when both end by themselves.
    pub about_emoji: Option<String>,
    pub about_until: Option<Timestamp>,
    /// When there are several public names.
    pub names: Vec<PublicName>,
    // -- counts and people --
    pub members: Option<u32>,
    pub online: Option<u32>,
    pub admins: Option<u32>,
    pub requests: Option<u32>,
    /// The first page of members (owner and admins first, then by name), as
    /// `ListMembers` would give it; `None`: members are hidden.
    pub first_members: Option<Vec<Member>>,
    pub presence: Option<Presence>,
    // -- me --
    pub my_role: MemberRole,
    pub my_tag: Option<String>,
    /// My admin rights: names of `right`.
    pub my_rights: Vec<String>,
    /// Name of the person who becomes the owner when I, the owner, leave.
    /// `None` while `my_role` is `Owner`: nobody does.
    pub next_owner: Option<String>,
    // -- settings --
    pub settings: ChatSettings,
    pub main_link: Option<InviteLink>,
    // -- related --
    /// Ids of chats of this account both sides are in, up to 20.
    pub common: Vec<String>,
    pub common_count: Option<u32>,
    /// The community, forum or linked channel this chat belongs to, and the
    /// chats that belong to it (topics, groups of a community).
    pub parent: Option<String>,
    pub children: Vec<String>,
    pub shared: Vec<SharedCount>,
    pub pinned: Vec<String>,
    /// Channels like this one, as the network suggests them.
    pub similar: Vec<Contact>,
    pub boosts: Option<Boosts>,
    // -- state --
    pub encryption: Option<Encryption>,
    /// For a bridged room: the network behind it and the address there.
    pub bridge: Option<Mirror>,
}

/// One labelled line of an information page.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct InfoRow {
    /// "category", "address", "website", "email", "hours", "birthday", ...
    pub key: String,
    pub value: String,
}

/// One administrative act (`Request::Administer`). `chat` of the request
/// names the group; the capability beside each variant must be in its
/// `Chat::caps`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum AdminAction {
    /// `ADMIN_NAME`.
    Rename { name: String },
    /// `ADMIN_DESCRIPTION`.
    Describe { text: String },
    /// `ADMIN_PICTURE`. `None` removes it.
    Picture { path: Option<String> },
    /// `ADMIN_ADD`. `users` are `Contact::id`s. Users who do not allow being
    /// added come back in `AdminResult::invite`.
    Add {
        users: Vec<String>,
        /// Recent messages go along with them. Off unless the user chose it: a
        /// backend whose request has a number of messages sends 0. Offered
        /// where `ChatSettings::share_history` allows it, or the network has
        /// the choice.
        #[serde(default)]
        history: bool,
    },
    /// The second step of `Add`: sends those users an invitation instead.
    /// One message to a person at a time, 2 seconds apart.
    Invite { users: Vec<String> },
    /// Takes invitations back that were not answered (`MemberRole::Invited`).
    /// `ADMIN_ADD`.
    Uninvite { users: Vec<String> },
    /// `ADMIN_REMOVE`. In a community: out of all its groups.
    Remove {
        users: Vec<String>,
        /// Their messages and reactions here go too (`MSG_DELETE_OTHERS`).
        #[serde(default)]
        delete_messages: bool,
    },
    /// `ADMIN_ROLES` (`Member` or `Admin`), `ADMIN_RIGHTS` for `rights`,
    /// `ADMIN_TRANSFER` for `Owner`. `tag` alone, with the role as it is:
    /// `ADMIN_TAGS` for others, `ADMIN_MY_TAG` or `ADMIN_TAGS` for myself.
    Role {
        user: String,
        role: MemberRole,
        #[serde(default)]
        rights: Option<Vec<String>>,
        #[serde(default)]
        tag: Option<String>,
        /// A secret, never formatted into a log line: `ADMIN_TRANSFER` on a
        /// network that asks for the account's password. Without it such a
        /// network answers with `ipc::PASSWORD_NEEDED`.
        #[serde(default)]
        password: Option<String>,
    },
    /// `ADMIN_BAN`. `rights`: what stays allowed; `None` with
    /// `banned == true` removes and bans. `banned == false` lifts both.
    Ban {
        user: String,
        banned: bool,
        #[serde(default)]
        rights: Option<Vec<String>>,
        #[serde(default)]
        until: Option<Timestamp>,
        /// As in `Remove`.
        #[serde(default)]
        delete_messages: bool,
    },
    /// `ADMIN_SETTINGS`, `ADMIN_DISAPPEARING` for the timer alone.
    Settings { settings: ChatSettings },
    /// `ADMIN_LINK`. `reset` revokes the old main link.
    MainLink {
        #[serde(default)]
        reset: bool,
    },
    /// `ADMIN_LINKS`.
    Links,
    /// `ADMIN_LINKS`. An empty `url` creates a link.
    Link { link: InviteLink },
    /// `ADMIN_REQUESTS`: the pending members come from `ListMembers` with
    /// `MemberFilter::Requested`; this answers them. Empty `users`: all.
    Requests { users: Vec<String>, approve: bool },
    /// `ADMIN_TOPICS`.
    Topic {
        /// `None` creates one.
        #[serde(default)]
        topic: Option<String>,
        name: String,
        #[serde(default)]
        closed: Option<bool>,
    },
    /// `ADMIN_LOG`: recent actions, as `ServiceLine`s.
    Log,
    /// `ADMIN_LOG`: the network's filter took this message by mistake.
    NotSpam { message: String },
    /// `ADMIN_REPORTS`: what members reported, in `AdminResult::log`, with the
    /// names of those who reported it in `Message::sender_tag`.
    Reports,
    /// `ADMIN_CHILDREN`: ids of groups to put into this community or to take
    /// out of it.
    Children {
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    /// `ADMIN_SETTINGS`: the public names that are switched on, in their order
    /// (`ChatInfo::names`).
    Names { names: Vec<String> },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct AdminResult {
    /// Users that could not be added directly but may be sent an
    /// invitation (`AdminAction::Invite`).
    pub invite: Vec<Contact>,
    /// Users the network refused, each with an English reason.
    pub refused: Vec<(String, String)>,
    pub link: Option<InviteLink>,
    pub links: Vec<InviteLink>,
    pub log: Vec<Message>,
    /// A chat that was created (a topic).
    pub chat: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Receipt {
    pub user: String,
    pub name: String,
    pub avatar: Option<String>,
    pub ts: Option<Timestamp>,
    /// For the list of reactions.
    pub emoji: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct MessageInfo {
    pub account: String,
    pub chat: String,
    pub message: String,
    pub sent: Option<Timestamp>,
    /// `None`: the network does not tell this (the section is not shown);
    /// empty: nobody yet.
    pub delivered: Option<Vec<Receipt>>,
    pub read: Option<Vec<Receipt>>,
    pub played: Option<Vec<Receipt>>,
    /// Members that have not received it yet.
    pub remaining: Option<u32>,
    /// Who reacted. The only part an INCOMING message has: `delivered`,
    /// `read` and `played` are `None` for it.
    pub reactions: Vec<Receipt>,
    pub edited: Option<Timestamp>,
    pub views: Option<u32>,
    pub forwards: Option<u32>,
    /// Admins of a channel: who wrote a post that carries no name.
    pub author: Option<String>,
}

/// The text of a voice message, or a message in another language. The hub
/// keeps it with the message: asking again answers from the store.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Reading {
    pub message: String,
    /// "transcript", "translation".
    pub kind: String,
    /// Language of `text` ("es"), when it is known.
    pub lang: Option<String>,
    pub text: String,
    pub entities: Vec<TextEntity>,
    /// More of it is coming (`Event::Reading`).
    pub pending: bool,
    /// Transcripts the account may still ask for, when they are counted.
    pub left: Option<u32>,
}

/// One story or status: something posted for a day.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Story {
    pub account: String,
    /// Who posted it: a `Contact::id` or the id of a channel.
    pub peer: String,
    pub id: String,
    #[serde(default)]
    pub ts: Timestamp,
    #[serde(default)]
    pub expires: Timestamp,
    /// `Text` or `Media`, as in a message.
    #[serde(default)]
    pub content: Content,
    #[serde(default)]
    pub entities: Vec<TextEntity>,
    /// A text on a coloured ground: "#rrggbb".
    #[serde(default)]
    pub colour: Option<String>,
    #[serde(default)]
    pub viewed: bool,
    #[serde(default)]
    pub mine: bool,
    /// An answer can be written (`SendOptions::story`).
    #[serde(default)]
    pub can_reply: bool,
    #[serde(default)]
    pub reactions: Vec<Reaction>,
    /// Mine: how many saw it.
    #[serde(default)]
    pub views: Option<u32>,
    /// Mine: it stays on my profile after its day (`KeepStory`).
    #[serde(default)]
    pub kept: bool,
    /// Copying and forwarding are forbidden.
    #[serde(default)]
    pub protected: bool,
}

/// One ring of the row above the chat list. Built by the hub from the stories
/// it holds.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StoryRow {
    pub account: String,
    pub peer: String,
    pub name: String,
    pub avatar: Option<String>,
    pub mine: bool,
    pub unseen: u32,
    pub count: u32,
    pub muted: bool,
    pub newest: Timestamp,
}

/// What an account may choose when it posts a story.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StoryRules {
    pub account: String,
    /// "everyone", "contacts", "close_friends", "contacts_except",
    /// "selected"; the last two take `users`. The usual one first.
    pub audiences: Vec<String>,
    /// How long it can stay, in hours, the usual one first. One entry: no
    /// choice is shown.
    pub hours: Vec<u32>,
    /// "text", "image", "video".
    pub kinds: Vec<String>,
    /// Why nothing can be posted now, as an English sentence.
    pub refused: Option<String>,
    /// A story of mine can be edited, kept after it expires, protected
    /// against forwarding.
    pub can_edit: bool,
    pub can_keep: bool,
    pub can_protect: bool,
}

/// A saved or found GIF.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Gif {
    /// What `Outgoing::Gif` takes, on this account only.
    pub id: String,
    /// The film, once it is here; `thumbnail` is a still of it.
    pub path: Option<String>,
    pub thumbnail: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// One result of `InlineQuery`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct InlineResult {
    pub id: String,
    pub title: Option<String>,
    pub text: Option<String>,
    pub thumbnail: Option<String>,
    /// "article", "photo", "gif", "video", "audio", "voice", "sticker",
    /// "file", "location", "contact", "game".
    pub kind: String,
}

/// A button that wants an answer before anything happens (signing in to a
/// site). Shown as a question with every tick off; `PressButton::answer`
/// carries the ids of the ticks left on.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Ask {
    pub title: String,
    pub body: String,
    /// (id, label).
    pub ticks: Vec<(String, String)>,
}

/// An animation that can go with a message.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Effect {
    pub id: String,
    /// The emoji it is known by, and a picture when there is one.
    pub emoji: String,
    pub picture: Option<String>,
    /// Why this account cannot use it ("plan"); `None`: it can.
    pub needs: Option<String>,
}

/// A notification sound kept by the network.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Sound {
    pub id: String,
    pub title: String,
    pub path: Option<String>,
}

/// Numbers of a chat or a post.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Statistics {
    pub rows: Vec<StatRow>,
    pub graphs: Vec<StatGraph>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StatRow {
    /// "followers", "views", "shares", "reactions", "members", "messages",
    /// "viewers", "posters", "notifications"; an interface shows a name it
    /// does not know as it is.
    pub name: String,
    pub value: String,
    /// Against the period before: "+12 (3 %)".
    pub change: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StatGraph {
    /// English title from the network.
    pub title: String,
    /// `Timestamp`s, or hours of the day.
    pub x: Vec<i64>,
    /// (name, one value for each `x`).
    pub series: Vec<(String, Vec<i64>)>,
}

/// Something a business sells, or one line of an order.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Product {
    pub id: String,
    pub title: String,
    /// Description; in an order, the variant that was chosen.
    pub text: Option<String>,
    /// With its currency, as it is written.
    pub price: Option<String>,
    pub picture: Option<String>,
    pub url: Option<String>,
    /// Orders.
    pub quantity: Option<u32>,
}

/// Somebody who works on a business account.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Agent {
    pub id: String,
    pub name: String,
}

/// A text kept to be sent often.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct QuickReply {
    /// Empty in `SaveQuickReply`: a new one.
    pub id: String,
    /// What is typed to find it, without a sign in front.
    pub shortcut: String,
    pub text: String,
    /// It holds more than this text (pictures, several messages): it can be
    /// sent whole, and only renamed here.
    pub more: bool,
}

/// A page of the web that the network hands over whole, to be read here.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Article {
    pub url: String,
    pub site: Option<String>,
    pub title: String,
    pub author: Option<String>,
    pub ts: Option<Timestamp>,
    pub blocks: Vec<ArticleBlock>,
    /// Parts were left out: offer the browser.
    pub cut: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ArticleBlock {
    /// "heading", "subheading", "paragraph", "quote", "code", "item" (of a
    /// list), "number" (of a numbered list), "picture", "video", "line",
    /// "row" (of a table; cells apart by a tab).
    pub kind: String,
    pub text: String,
    pub entities: Vec<TextEntity>,
    /// File of a picture or video; `text` is then its caption.
    pub path: Option<String>,
}

/// One step of a report. Some networks ask a chain of questions.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct ReportStep {
    /// The report was filed.
    pub done: bool,
    pub title: Option<String>,
    /// (id, label): choose one and send `Report` again with it.
    pub options: Vec<(String, String)>,
    /// A comment is wanted (`Report::text`).
    pub ask_text: bool,
    /// Messages must be chosen first.
    pub ask_messages: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchScope {
    /// The messages and chats this device holds. Always available.
    #[default]
    Store,
    /// The network's own search (`cap::SEARCH_MESSAGES`, `SEARCH_PUBLIC`).
    Network,
    /// Posts of public channels (`cap::SEARCH_POSTS`). Only when the user
    /// chose it: the network counts these searches.
    Posts,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SearchFilter {
    pub scope: SearchScope,
    /// Only messages of these kinds; empty: all.
    pub kinds: Vec<SharedKind>,
    /// Only messages of this sender (`Member::id`).
    pub from: Option<String>,
    pub after: Option<Timestamp>,
    pub before: Option<Timestamp>,
    /// Global search only: "direct", "groups", "channels"; `None`: all.
    pub chats: Option<String>,
    /// In the chat with oneself: messages I marked with this reaction
    /// (`Reaction::emoji`).
    pub tag: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Found {
    /// Chats of the list whose name matches.
    pub chats: Vec<Chat>,
    pub contacts: Vec<Contact>,
    /// People, groups and channels outside the list (network scope).
    pub public: Vec<Contact>,
    pub messages: Vec<Message>,
    /// For the next page; `None`: that was all.
    pub next: Option<String>,
    pub total: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum AccountPageKind {
    Profile,
    Privacy,
    /// Network-side switches that are not privacy ("keep chats archived",
    /// "archive and mute new chats from strangers").
    Options,
    Sessions,
    Blocked,
    TwoStep,
    /// `cap::ACCOUNT_BUSINESS`.
    Business,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "page", rename_all = "snake_case")]
pub enum AccountPage {
    Profile(Profile),
    Privacy { rows: Vec<OptionRow> },
    Options { rows: Vec<OptionRow> },
    Sessions { sessions: Vec<Session> },
    Blocked { users: Vec<Contact> },
    TwoStep(TwoStep),
    Business(BusinessProfile),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub last_name: Option<String>,
    pub about: Option<String>,
    pub username: Option<String>,
    pub phone: Option<String>,
    pub picture: Option<String>,
    /// The emoji shown with `about` or beside the name, and when it ends by
    /// itself.
    pub emoji: Option<String>,
    pub until: Option<Timestamp>,
    /// "1990-05-31", or "--05-31" without the year.
    pub birthday: Option<String>,
    /// When the account has several public names.
    pub names: Vec<PublicName>,
    /// Which of the fields above can be changed from here: "name",
    /// "last_name", "about", "username", "picture", "emoji", "until",
    /// "birthday", "names", "phone" (`ChangePhone`).
    pub editable: Vec<String>,
}

/// What a business tells about itself. In `AccountAction::Business` only the
/// fields that are `Some` change.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct BusinessProfile {
    pub description: Option<String>,
    pub address: Option<String>,
    pub email: Option<String>,
    pub websites: Option<Vec<String>>,
    /// Shown, not changed from here: the network wants ids of a directory
    /// that the library does not give.
    pub categories: Option<Vec<String>>,
    /// One entry per day that has one.
    pub hours: Option<Vec<BusinessDay>>,
    pub timezone: Option<String>,
    /// File of the cover picture; `Some("")` removes it.
    pub cover: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct BusinessDay {
    /// 0 = Monday.
    pub day: u8,
    /// "open", "all_day", "appointment". A day that is closed has no entry.
    pub mode: String,
    /// "open": pairs of minutes after midnight.
    pub open: Vec<(u32, u32)>,
}

/// One setting kept by the network.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct OptionRow {
    /// Privacy: "last_seen", "online", "picture", "about", "status",
    /// "read_receipts", "groups", "calls", "phone", "forwards", "voice",
    /// "messages", "birthday", "disappearing" (default timer). Options:
    /// "keep_archived", "archive_strangers", "link_previews", ... An interface
    /// leaves out a row it has no title for.
    pub key: String,
    /// "everyone", "contacts", "nobody", "contacts_except", "selected",
    /// "known", "on", "off", or a number of seconds. A value an interface
    /// does not know is shown as it is and cannot be chosen.
    pub value: String,
    /// The values this row accepts, in menu order.
    pub choices: Vec<String>,
    /// Users excepted from `value` (always allowed / never allowed).
    pub allow: Vec<Contact>,
    pub deny: Vec<Contact>,
    /// The row takes exception lists.
    pub lists: bool,
    /// The row is a list of words ("words that notify me") and has no other
    /// value. `None`: it is not one.
    pub words: Option<Vec<String>>,
    /// Why the row cannot be changed from here; `None`: it can.
    pub locked: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Session {
    pub id: String,
    /// Device or application name.
    pub name: String,
    pub platform: Option<String>,
    pub place: Option<String>,
    pub created: Option<Timestamp>,
    pub active: Option<Timestamp>,
    /// This program.
    pub current: bool,
    pub verified: Option<bool>,
    /// `AccountAction::EndSession` works for it.
    pub can_end: bool,
    /// `AccountAction::RenameSession` works for it.
    pub can_rename: bool,
    /// A sign-in the network asks about: "Was it you?"
    /// (`ChangeSession::confirm`, or `EndSession`).
    pub unconfirmed: bool,
    /// Whether it may take calls and secret chats. `None`: not a choice here.
    pub calls: Option<bool>,
    pub secret_chats: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct TwoStep {
    pub enabled: Option<bool>,
    pub hint: Option<String>,
    pub email: Option<bool>,
    /// It can be set, changed or removed from here.
    pub editable: bool,
    /// An address that waits for the code sent to it (`TwoStepEmail`), as the
    /// network masks it.
    pub pending_email: Option<String>,
    /// A forgotten password can be replaced with a code sent to the recovery
    /// address (`RecoverPassword`).
    pub can_recover: bool,
    /// Without such an address: the password can be removed after a wait
    /// (`ResetPassword`), and when a wait that was started ends.
    pub can_reset: bool,
    pub reset_at: Option<Timestamp>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum AccountAction {
    /// Only the fields that are `Some` change.
    Profile {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        last_name: Option<String>,
        #[serde(default)]
        about: Option<String>,
        #[serde(default)]
        username: Option<String>,
        /// `Some("")` removes it.
        #[serde(default)]
        emoji: Option<String>,
        /// Seconds after which `about` and `emoji` end by themselves; `None`:
        /// they stay.
        #[serde(default)]
        ends_in: Option<u32>,
        /// As `Profile::birthday`; `Some("")` removes it.
        #[serde(default)]
        birthday: Option<String>,
    },
    /// `None` removes the picture.
    Picture { path: Option<String> },
    /// The public names that are switched on, in their order.
    Names { names: Vec<String> },
    /// `ACCOUNT_BUSINESS`.
    Business { profile: BusinessProfile },
    /// Changes one `OptionRow`. `allow` and `deny` are `Contact::id`s.
    Set {
        page: AccountPageKind,
        key: String,
        value: String,
        #[serde(default)]
        allow: Vec<String>,
        #[serde(default)]
        deny: Vec<String>,
        /// For a row with `OptionRow::words`: the whole new list.
        #[serde(default)]
        words: Vec<String>,
    },
    EndSession {
        session: String,
        /// A secret, never formatted into a log line. Asked for when the
        /// answer to the action without it was the error
        /// `ipc::PASSWORD_NEEDED`.
        #[serde(default)]
        password: Option<String>,
    },
    EndOtherSessions {
        /// A secret, as in `EndSession`: never formatted into a log line.
        #[serde(default)]
        password: Option<String>,
    },
    /// `Session::can_rename`.
    RenameSession { session: String, name: String },
    /// `Session::unconfirmed`, `calls`, `secret_chats`: only what is `true` or
    /// `Some` changes.
    ChangeSession {
        session: String,
        #[serde(default)]
        confirm: bool,
        #[serde(default)]
        calls: Option<bool>,
        #[serde(default)]
        secret_chats: Option<bool>,
    },
    /// `ACCOUNT_APPROVE_LOGIN`. `link`: what the code on the other device says
    /// (`Reply::Code::payload` when it is not an address). Whoever holds it is
    /// let into the account: the interface asks first, and never does it for a
    /// link of a message. Where the network wants more than the code, the rest
    /// is `Event::Verification`.
    ApproveLogin { link: String },
    /// `ACCOUNT_HISTORY`: asks the phone for older history; `None`:
    /// everything. The progress is `Account::sync`, as at sign-in.
    LoadHistory {
        #[serde(default)]
        days: Option<u32>,
    },
    /// `ACCOUNT_PASSWORD`: changes the password of the account. Both are
    /// secrets, never formatted into a log line.
    Password { current: String, new: String },
    /// `ACCOUNT_KEYS`: the keys of the encrypted history, in a file that
    /// `passphrase` locks. The passphrase is a secret, never formatted into a
    /// log line.
    ExportKeys { path: String, passphrase: String },
    /// As `ExportKeys`: `passphrase` is a secret, never formatted into a log
    /// line.
    ImportKeys { path: String, passphrase: String },
    /// `ACCOUNT_PHONE`. Without `code` one is sent to the new number; with it
    /// the number changes.
    ChangePhone {
        phone: String,
        #[serde(default)]
        code: Option<String>,
    },
    /// The code that confirms `TwoStep::pending_email`. Neither code nor
    /// cancel: a new code is sent.
    TwoStepEmail {
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        cancel: bool,
    },
    /// `TwoStep::can_recover`. Without `code` one is sent to the recovery
    /// address; with it the password is removed, or replaced by `new`. Both
    /// are secrets, never formatted into a log line.
    RecoverPassword {
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        new: Option<String>,
    },
    /// `TwoStep::can_reset`: starts the wait, or gives it up.
    ResetPassword {
        #[serde(default)]
        cancel: bool,
    },
    /// `new == None` removes it. `current` and `new` are secrets: they cross
    /// the local socket only, are never formatted into a log line and never
    /// stored.
    TwoStep {
        #[serde(default)]
        current: Option<String>,
        #[serde(default)]
        new: Option<String>,
        #[serde(default)]
        hint: Option<String>,
        #[serde(default)]
        email: Option<String>,
    },
}

/// A folder of Telegram, a list of WhatsApp, a space of Matrix.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Folder {
    pub account: String,
    pub id: String,
    pub name: String,
    /// An emoji or an icon name of the network.
    pub icon: Option<String>,
    /// "folder", "list", "space", "favourites".
    pub kind: String,
    pub position: u32,
    /// Chats inside with unread messages. Counted by the hub, whatever a
    /// backend puts here; chats of `shape::TOPIC` and locked chats are left
    /// out.
    pub unread: u32,
    /// Name, chats and place can be changed (`cap::FOLDERS_EDIT`, and the
    /// folder is not a fixed one).
    pub editable: bool,
    /// Chat kinds the folder takes in by rule: "contacts", "strangers",
    /// "groups", "channels", "bots"; and leaves out: "muted", "read",
    /// "archived". Chats named one by one are not listed here: they show in
    /// `Chat::folders`.
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// Not a folder of the account: one the network suggests. `EditFolder`
    /// with it (and an empty `id`) makes it real.
    pub suggested: bool,
    /// Address others can join it by, or that I joined it by.
    pub shared: Option<String>,
    /// A folder I joined: how many chats its owner added since.
    /// `PreviewFolder` with `shared` lists them.
    pub news: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum StickerGrouping {
    /// One section per pack, in the network's order.
    #[default]
    Pack,
    /// One section per sticker folder.
    Folder,
    /// One grid.
    All,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum PackState {
    /// Not on that network.
    #[default]
    Absent,
    /// It lives there: the account installed it or owns it.
    Native,
    /// The sticker sync or the user put a copy there.
    Copied,
    /// A copy is being made or removed.
    Working,
    /// The user took it out: no sync puts it back.
    Excluded,
    /// It cannot be there (the network has no place for it, or refused it).
    Refused,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct PackPresence {
    pub network: Protocol,
    pub state: PackState,
    /// Stickers of the pack that are there.
    #[serde(default)]
    pub count: u32,
    /// `Refused`: why, as an English sentence of the backend. Cleared by the
    /// next try.
    #[serde(default)]
    pub reason: Option<String>,
    /// Packs of WhatsApp that this one was made into and that wait for the
    /// user to accept them there.
    #[serde(default)]
    pub waiting: u32,
}

/// A sticker pack of the library.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StickerPack {
    /// "<network>:<pack id on the network>" for a pack that came from a
    /// network, "local:<slug>" for an imported one. Stable.
    pub id: String,
    pub title: String,
    /// Present in library replies only, when `title` is a local alias.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// The pack's public short name or link, when it has one.
    pub short_name: Option<String>,
    /// Where it came from; `None` for an imported pack.
    pub origin: Option<Protocol>,
    /// `StickerFolder::id`.
    pub folder: String,
    /// Place among the packs, as the origin network orders them.
    pub position: u32,
    /// Stickers the pack has, and how many of them are downloaded.
    pub count: u32,
    pub have: u32,
    /// File of the pack's icon (its cover or first sticker).
    pub icon: Option<String>,
    pub animated: bool,
    /// "stickers", "emoji", "masks".
    pub kind: String,
    /// Made by this user on the origin network.
    pub owned: bool,
    /// Kept but put away on the origin network.
    pub archived: bool,
    /// Where it is, network by network. Every linked network once.
    pub on: Vec<PackPresence>,
}

/// A group of packs in the sticker panel.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StickerFolder {
    /// Fixed ones: "favourites", "recent", "installed", "mine", "premium",
    /// "archived", "emoji", "masks", "imported", "loose". Others are made
    /// by the user ("user:<n>").
    pub id: String,
    /// Name of a user-made folder; fixed ones are named by the interface.
    pub name: Option<String>,
    pub position: u32,
    pub fixed: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct CallRoute {
    pub id: String,
    /// "earpiece", "speaker", "headset", "bluetooth", "device".
    pub kind: String,
    /// Name of a device, for the kinds "device" and "bluetooth".
    #[serde(default)]
    pub name: Option<String>,
}

/// Somebody else in a group call.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct CallParticipant {
    pub id: String,
    pub name: String,
    /// "ringing", "connected", "waiting" (asks to be let in), "left".
    pub state: String,
    pub muted: bool,
    pub video: bool,
    pub hand: bool,
    pub sharing: bool,
    /// An emoji just sent (`CallAction::React`). The service clears it
    /// after 5 seconds.
    pub reaction: Option<String>,
}

/// What `TestCallSound` found.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct SoundReport {
    /// Frames taken from the microphone and handed to the loudspeaker.
    pub captured: u32,
    pub played: u32,
    /// Loudest sample of the microphone.
    pub peak: u16,
    /// The microphone was not silent.
    pub heard: bool,
    /// Who cancels the echo: "webrtc", "server", "none".
    pub echo: String,
    pub microphone: Option<String>,
    pub speaker: Option<String>,
    pub error: Option<String>,
}

/// One line of the list of calls, made from a stored message.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct CallRecord {
    pub account: String,
    pub chat: String,
    pub name: String,
    pub message: String,
    pub ts: Timestamp,
    pub outgoing: bool,
    pub video: bool,
    /// In the words of `CallInfo::ended`.
    pub result: Option<String>,
    pub duration_ms: Option<u64>,
}

/// Checking that a session of mine, or a person, is who it says.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Verification {
    pub account: String,
    /// Stable for the whole exchange.
    pub id: String,
    /// The other side: my own user id when it is another session of mine.
    pub user: String,
    pub name: String,
    /// Session name, when it is one of my sessions.
    pub device: Option<String>,
    pub incoming: bool,
    /// "requested", "ready", "emoji", "qr", "scanned", "confirmed", "done",
    /// "cancelled". And for a device being let in (`ApproveLogin`): "code"
    /// (`digits` is typed on the other device), then "consent" (`url` is
    /// opened in the browser; "match" says that it was agreed to there).
    pub state: String,
    /// Seven (symbol, English name) pairs to compare.
    pub emoji: Vec<(String, String)>,
    /// The same as three numbers, for a device that cannot draw them.
    pub digits: Option<String>,
    /// Payload of the code to draw, base64, when this side shows a code.
    pub qr: Option<String>,
    /// State "consent": the page of the account's own server that asks.
    pub url: Option<String>,
    /// English reason of a cancellation.
    pub reason: Option<String>,
}

/// The settings group `lock`. The passcode is not here: it is kept as a salted
/// slow hash among the service's secrets.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct LockSettings {
    /// Minutes without use after which the service locks again; 0: only
    /// when it starts and on `Lock`.
    pub after_minutes: u32,
    /// The passcode covers the whole program, not only the locked chats.
    pub whole_program: bool,
}

impl Default for LockSettings {
    fn default() -> Self {
        Self { after_minutes: 5, whole_program: false }
    }
}

/// The settings group `stories`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct StorySettings {
    /// A new story of somebody notifies. Off unless the user wants it.
    pub notify: bool,
}

/// What `Request::ManageChats` does to each chat of its list. The words are
/// those of the request for one chat, with the same capability.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum ChatAct {
    /// `MarkRead`.
    Read,
    Unread { unread: bool },
    /// As `SetChatMuted::until`.
    Mute {
        #[serde(default)]
        until: Option<Timestamp>,
    },
    Archive { archived: bool },
    Pin { pinned: bool },
    Folder { folder: String, member: bool },
    Lock { locked: bool },
    Leave {
        #[serde(default)]
        delete: bool,
    },
    Delete {
        #[serde(default)]
        for_everyone: bool,
    },
}

/// How far `ExportChat` is.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(default)]
pub struct Export {
    pub account: String,
    /// `None`: the whole account.
    pub chat: Option<String>,
    /// "waiting" (the network makes a new session wait: until `at`),
    /// "running", "done", "cancelled", "failed".
    pub state: String,
    pub at: Option<Timestamp>,
    /// Messages written so far.
    pub messages: u32,
    pub path: String,
    pub error: Option<String>,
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
            "stickers": { "import": true, "grouping": "pack" },
            "accounts": { "connect": {}, "whatsapp": "none", "whatsapp_chats": false, "whatsapp_service": false },
            "calls": {
                "camera": "last", "last_camera": null, "rotation": {},
                "voice_route": null, "video_route": null, "microphone": null, "ringtone": true,
            },
            "composer": { "enter_sends": "auto" },
            "interface": {
                "tab": "all", "unread_only": false, "groups_only": false, "folder": null,
                "stories": true, "looks": true,
            },
            "lock": { "after_minutes": 5, "whole_program": false },
            "stories": { "notify": false },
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

    /// Reads an object an older program wrote, and checks that it still says
    /// everything it said when it is written again.
    fn load<T: Serialize + serde::de::DeserializeOwned>(old: Value) -> T {
        fn kept(old: &Value, new: &Value) -> bool {
            match (old, new) {
                (Value::Object(old), Value::Object(new)) => {
                    old.iter().all(|(k, v)| new.get(k).is_some_and(|n| kept(v, n)))
                }
                (Value::Array(old), Value::Array(new)) => {
                    old.len() == new.len() && old.iter().zip(new).all(|(o, n)| kept(o, n))
                }
                _ => old == new,
            }
        }
        let loaded: T = serde_json::from_value(old.clone()).unwrap();
        let written = serde_json::to_value(&loaded).unwrap();
        assert!(kept(&old, &written), "{old}\n{written}");
        loaded
    }

    /// The object goes to the wire in exactly this form and comes back.
    fn written_as<T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(value: T, form: Value) {
        assert_eq!(serde_json::to_value(&value).unwrap(), form);
        assert_eq!(serde_json::from_value::<T>(form).unwrap(), value);
    }

    // Rows and frames as the services before the networks' fields wrote them.

    #[test]
    fn old_rows_load() {
        // From the store of 0.1.0.
        let chat: Chat = load(json!({
            "account": "demo-1", "id": "ana", "name": "Ana", "avatar": null, "kind": "direct", "unread": 0,
            "muted": false, "pinned": false, "archived": false, "last_ts": 1798094877521i64,
            "preview": "Listen to that when you can 🙂", "network": null,
        }));
        // A backend that never spoke about them: not the same as an empty list.
        assert_eq!((&chat.caps, &chat.limits), (&None, &None));
        assert_eq!((chat.membership, chat.unseen_reactions, chat.mentions), (Membership::Member, 0, 0));
        assert!(chat.shape.is_empty() && chat.closed.is_none() && chat.draft.is_none() && !chat.locked);
        let bare = Chat {
            account: "demo-1".into(),
            id: "ana".into(),
            name: "Ana".into(),
            last_ts: 1798094877521,
            preview: "Listen to that when you can 🙂".into(),
            ..Chat::default()
        };
        assert_eq!(chat, bare);

        let message = |content: Value| {
            json!({
                "account": "demo-1", "chat": "luis", "id": "demo-1798097637521-11", "sender": "luis",
                "sender_name": "Luis", "outgoing": false, "ts": 1798080237521i64, "content": content,
                "reply_to": null, "reactions": [{ "emoji": "👍", "count": 2, "mine": true }], "status": "sent",
                "edited": false,
            })
        };
        let call: Message =
            load(message(json!({ "type": "call", "video": true, "missed": true, "duration_ms": null })));
        assert_eq!(call.content, Content::Call { video: true, missed: true, duration_ms: None, result: None });
        assert_eq!(call.reactions, [Reaction { emoji: "👍".into(), count: 2, mine: true, picture: None }]);
        assert_eq!((&call.deleted_by, &call.album, &call.send, &call.expires), (&None, &None, &None, &None));
        assert!(!call.frozen && !call.protected && !call.no_forward && !call.pinned && !call.starred);
        assert!(call.actions.is_empty() && call.entities.is_empty() && call.buttons.is_empty());

        // From the first builds of 0.2.0, which already had the fields of the interfaces.
        let mut newer = message(json!({
            "type": "media", "kind": "sticker", "mime": "image/webp", "file_name": null, "size": null, "caption": null,
            "duration_ms": null, "width": 512, "height": 512, "waveform": [], "path": null, "thumbnail": null,
            "state": "remote",
        }));
        for (key, value) in [
            ("played", json!(true)),
            ("error", json!("No route")),
            ("mention", json!(true)),
            ("order", json!(4)),
            ("replaces", json!("local-1-1")),
        ] {
            newer[key] = value;
        }
        let sticker: Message = load(newer);
        assert!(sticker.played && sticker.mention && sticker.order == 4);
        let Content::Media(media) = sticker.content else { panic!("not media") };
        assert_eq!((media.quality, media.motion, media.pack), (MediaQuality::Standard, false, None));
        assert!(!media.gif && !media.round && !media.view_once && !media.spoiler && !media.has_stickers);

        let chat: Chat = load(json!({
            "account": "demo-1", "id": "family", "name": "Family", "avatar": null, "kind": "group", "unread": 3,
            "muted": true, "pinned": false, "archived": false, "last_ts": 1798096688198i64, "preview": "Carlos: 🏷",
            "network": null, "keep_media": true, "last_outgoing": false, "last_status": "sent", "muted_until": 0,
            "muted_here": true,
        }));
        assert!(chat.keep_media && chat.muted_here && chat.caps.is_none() && chat.unseen_reactions == 0);
    }

    #[test]
    fn what_was_said_of_an_account_and_a_call_still_loads() {
        let first = json!({
            "id": "demo-1", "protocol": "demo", "label": "demo@localhost", "display_name": "Demo",
            "state": { "state": "online" }, "needs_verification": false, "calls": true,
        });
        let bridge = json!({ "network": "instagram", "connected": true, "detail": null });
        let mut second = first.clone();
        second["features"] = json!({ "edit": true, "copies_apart": true });
        second["bridges"] = json!([bridge]);
        for (old, bridges) in [(first, 0), (second, 1)] {
            let account: Account = load(old);
            assert_eq!((account.caps.len(), &account.limits), (0, &AccountLimits::default()));
            assert_eq!(
                (account.sync, account.send_wait, &account.saved_chat, account.proxy),
                (None, None, &None, false)
            );
            assert!(account.limits.contact_fields.is_empty() && account.bridges.len() == bridges);
        }
        let bridge: BridgeState = load(bridge);
        assert_eq!((bridge.login, bridge.name, bridge.renew), (None, None, false));

        let mut call = json!({
            "id": "demo-1798097828229-12", "account": "demo-1", "chat": "ana", "peer_name": "Ana", "video": true,
            "outgoing": true, "state": { "state": "dialing" }, "started_ts": 1798097828229i64, "muted": false,
            "camera_on": true,
        });
        let bare = CallInfo {
            id: "demo-1798097828229-12".into(),
            account: "demo-1".into(),
            chat: "ana".into(),
            peer_name: "Ana".into(),
            video: true,
            outgoing: true,
            started_ts: 1798097828229,
            camera_on: true,
            ..CallInfo::default()
        };
        assert_eq!(bare.state, CallState::Dialing);
        assert_eq!(load::<CallInfo>(call.clone()), bare);
        call["video_socket"] = json!("/run/user/1000/confluence/call.sock");
        let call: CallInfo = load(call);
        assert!(call.video_socket.is_some() && call.routes.is_empty() && call.ended.is_none() && !call.deaf);

        let settings: CallSettings =
            load(json!({ "camera": "back", "last_camera": "front", "rotation": { "front": 1 } }));
        assert_eq!((settings.voice_route, settings.video_route, settings.microphone), (None, None, None));
        assert!(settings.ringtone);

        for old in [
            json!({
                "kind": "image", "path": "/a.jpg", "mime": null, "caption": null, "duration_ms": null, "waveform": [],
            }),
            json!({
                "kind": "image", "path": "/a.jpg", "mime": null, "caption": "c", "duration_ms": null, "waveform": [],
                "reply_to": "m", "local_id": "local-1-1",
            }),
        ] {
            let media: OutgoingMedia = load(old);
            assert!(media.entities.is_empty() && media.motion_path.is_none() && !media.view_once && !media.spoiler);
            assert_eq!(media.quality, MediaQuality::Standard);
        }

        let sticker: Sticker = load(json!({
            "id": "0408ed98", "path": "/s.webp", "favorite": true, "last_used": 0, "pack": "Cats", "animated": false,
            "keywords": ["cat"], "networks": ["demo"], "mirrored": [], "excluded": [],
        }));
        assert_eq!((sticker.pack.as_deref(), sticker.pack_id, sticker.position), (Some("Cats"), None, 0));
    }

    #[test]
    fn new_content_shapes_are_flat() {
        written_as(
            Content::Poll(Poll {
                question: "Pizza?".into(),
                options: vec![PollOption {
                    id: "0".into(),
                    text: "Yes".into(),
                    votes: Some(2),
                    mine: true,
                    ..Default::default()
                }],
                voters: Some(2),
                ..Default::default()
            }),
            json!({
                "type": "poll", "question": "Pizza?",
                "options": [{
                    "id": "0", "text": "Yes", "votes": 2, "mine": true, "correct": null, "removable": false,
                }],
                "multiple": false, "quiz": false, "anonymous": false, "closed": false, "voters": 2, "ends": null,
                "explanation": null, "correct": null, "can_add": false,
            }),
        );
        written_as(
            Content::Location(Location {
                latitude: -34_603_722,
                longitude: -58_381_592,
                name: Some("Obelisco".into()),
                ..Default::default()
            }),
            json!({
                "type": "location", "latitude": -34603722, "longitude": -58381592, "name": "Obelisco", "address": null,
                "live_until": null, "updated": null, "accuracy": null, "heading": null, "thumbnail": null,
            }),
        );
        written_as(
            Content::Contacts {
                contacts: vec![SharedContact {
                    name: "Luis".into(),
                    phones: vec!["+1 555 0100".into()],
                    ..Default::default()
                }],
            },
            json!({
                "type": "contacts",
                "contacts": [{ "name": "Luis", "phones": ["+1 555 0100"], "vcard": null, "contact": null }],
            }),
        );
        written_as(
            Content::Dice { emoji: "🎲".into(), value: 5 },
            json!({ "type": "dice", "emoji": "🎲", "value": 5 }),
        );

        // The others: the name of the kind lies beside the fields, and what is
        // left out takes its default.
        for (kind, content) in [
            (
                "service",
                Content::Service(ServiceLine { kind: "left".into(), text: "Luis left".into(), ..Default::default() }),
            ),
            ("event", Content::Event(EventInfo { name: "Dinner".into(), start: 5, ..Default::default() })),
            ("checklist", Content::Checklist(Checklist { title: "Shopping".into(), ..Default::default() })),
            ("card", Content::Card(Card { kind: "invite".into(), title: "Family".into(), ..Default::default() })),
        ] {
            let value = serde_json::to_value(&content).unwrap();
            assert_eq!(value["type"], kind);
            assert!(value.as_object().unwrap().len() > 3, "{value}");
            assert_eq!(serde_json::from_value::<Content>(value).unwrap(), content);
            serde_json::from_value::<Content>(json!({ "type": kind })).unwrap();
        }
    }

    #[test]
    fn outgoing_shapes() {
        let photo = |path: &str| OutgoingMedia { kind: MediaKind::Image, path: path.into(), ..Default::default() };
        let photo_form = |path: &str| {
            json!({
                "kind": "image", "path": path, "mime": null, "caption": null, "duration_ms": null, "waveform": [],
                "reply_to": null, "local_id": null, "entities": [], "motion_path": null, "quality": "standard",
                "gif": false, "round": false, "view_once": false, "spoiler": false,
            })
        };

        let bold = TextEntity { start: 0, len: 2, kind: "bold".into(), ..Default::default() };
        written_as(
            Outgoing::Text { body: "Hi".into(), entities: vec![bold] },
            json!({
                "type": "text", "body": "Hi",
                "entities": [{ "start": 0, "len": 2, "kind": "bold", "value": null, "emoji": null }],
            }),
        );
        let bare: Outgoing = serde_json::from_value(json!({ "type": "text", "body": "Hi" })).unwrap();
        assert_eq!(bare, Outgoing::Text { body: "Hi".into(), entities: Vec::new() });

        let mut media = photo_form("/a.jpg");
        media["type"] = json!("media");
        written_as(Outgoing::Media(photo("/a.jpg")), media);
        written_as(
            Outgoing::Album { items: vec![photo("/a.jpg"), photo("/b.jpg")] },
            json!({ "type": "album", "items": [photo_form("/a.jpg"), photo_form("/b.jpg")] }),
        );
        written_as(Outgoing::Sticker { sticker: "s".into() }, json!({ "type": "sticker", "sticker": "s" }));
        written_as(
            Outgoing::Poll(Poll {
                question: "Capital of Peru?".into(),
                options: vec![PollOption { text: "Lima".into(), ..Default::default() }],
                quiz: true,
                correct: Some(0),
                ..Default::default()
            }),
            json!({
                "type": "poll", "question": "Capital of Peru?",
                "options": [{
                    "id": "", "text": "Lima", "votes": null, "mine": false, "correct": null, "removable": false,
                }],
                "multiple": false, "quiz": true, "anonymous": false, "closed": false, "voters": null, "ends": null,
                "explanation": null, "correct": 0, "can_add": false,
            }),
        );
        written_as(Outgoing::Pack { pack: "telegram:7".into() }, json!({ "type": "pack", "pack": "telegram:7" }));
        written_as(Outgoing::Gif { gif: "g".into() }, json!({ "type": "gif", "gif": "g" }));

        assert_eq!(serde_json::from_value::<SendOptions>(json!({})).unwrap(), SendOptions::default());
        let options: SendOptions = serde_json::from_value(json!({ "silent": true, "story": ["ana", "s1"] })).unwrap();
        assert!(options.silent && options.story == Some(("ana".into(), "s1".into())));
    }

    #[test]
    fn anchor_shapes() {
        written_as(Anchor::Message("id".into()), json!({ "message": "id" }));
        written_as(Anchor::Time(1700000000000), json!({ "time": 1700000000000i64 }));
        written_as(Anchor::FirstUnread, json!("first_unread"));
        written_as(Anchor::NextMention { after: Some("m1".into()) }, json!({ "next_mention": { "after": "m1" } }));
        written_as(Anchor::NextReaction { after: None }, json!({ "next_reaction": { "after": null } }));
        let first: Anchor = serde_json::from_value(json!({ "next_mention": {} })).unwrap();
        assert_eq!(first, Anchor::NextMention { after: None });
    }

    #[test]
    fn admin_action_has_its_do_tag() {
        written_as(AdminAction::Rename { name: "Family".into() }, json!({ "do": "rename", "name": "Family" }));
        written_as(AdminAction::Links, json!({ "do": "links" }));
        let action = |body: Value| serde_json::from_value::<AdminAction>(body).unwrap();
        assert_eq!(
            action(json!({ "do": "role", "user": "luis", "role": "admin" })),
            AdminAction::Role { user: "luis".into(), role: MemberRole::Admin, rights: None, tag: None, password: None }
        );
        assert_eq!(
            action(json!({ "do": "add", "users": ["luis"] })),
            AdminAction::Add { users: vec!["luis".into()], history: false }
        );
        assert_eq!(
            action(json!({ "do": "ban", "user": "luis", "banned": true })),
            AdminAction::Ban { user: "luis".into(), banned: true, rights: None, until: None, delete_messages: false }
        );
        assert_eq!(action(json!({ "do": "main_link" })), AdminAction::MainLink { reset: false });
        // Only what is named changes; the rest does not exist or stays.
        assert_eq!(
            action(json!({ "do": "settings", "settings": { "slow_mode": 30, "send": "admins" } })),
            AdminAction::Settings {
                settings: ChatSettings { slow_mode: Some(30), send: Some(Who::Admins), ..Default::default() }
            }
        );
    }

    #[test]
    fn account_action_has_its_do_tag() {
        written_as(AccountAction::Picture { path: None }, json!({ "do": "picture", "path": null }));
        written_as(
            AccountAction::EndOtherSessions { password: Some("p".into()) },
            json!({ "do": "end_other_sessions", "password": "p" }),
        );
        let action = |body: Value| serde_json::from_value::<AccountAction>(body).unwrap();
        assert_eq!(action(json!({ "do": "end_other_sessions" })), AccountAction::EndOtherSessions { password: None });
        assert_eq!(
            action(json!({ "do": "end_session", "session": "s" })),
            AccountAction::EndSession { session: "s".into(), password: None }
        );
        assert_eq!(
            action(json!({ "do": "set", "page": "privacy", "key": "last_seen", "value": "contacts" })),
            AccountAction::Set {
                page: AccountPageKind::Privacy,
                key: "last_seen".into(),
                value: "contacts".into(),
                allow: Vec::new(),
                deny: Vec::new(),
                words: Vec::new(),
            }
        );
        assert_eq!(
            action(json!({ "do": "two_step" })),
            AccountAction::TwoStep { current: None, new: None, hint: None, email: None }
        );
    }

    #[test]
    fn account_page_has_its_page_tag() {
        written_as(AccountPage::Blocked { users: Vec::new() }, json!({ "page": "blocked", "users": [] }));
        for (name, page) in [
            ("profile", AccountPage::Profile(Profile { name: "Demo".into(), ..Default::default() })),
            ("privacy", AccountPage::Privacy { rows: vec![OptionRow { key: "calls".into(), ..Default::default() }] }),
            ("options", AccountPage::Options { rows: Vec::new() }),
            ("sessions", AccountPage::Sessions { sessions: vec![Session { current: true, ..Default::default() }] }),
            ("two_step", AccountPage::TwoStep(TwoStep { enabled: Some(true), ..Default::default() })),
            ("business", AccountPage::Business(BusinessProfile::default())),
        ] {
            let value = serde_json::to_value(&page).unwrap();
            assert_eq!(value["page"], name);
            assert_eq!(serde_json::from_value::<AccountPage>(value).unwrap(), page);
        }
        // The page is asked for by the same names.
        assert_eq!(serde_json::to_value(AccountPageKind::TwoStep).unwrap(), "two_step");
    }

    #[test]
    fn chat_acts_have_their_do_tag() {
        for (act, form) in [
            (ChatAct::Read, json!({ "do": "read" })),
            (ChatAct::Unread { unread: true }, json!({ "do": "unread", "unread": true })),
            (ChatAct::Mute { until: Some(0) }, json!({ "do": "mute", "until": 0 })),
            (ChatAct::Archive { archived: true }, json!({ "do": "archive", "archived": true })),
            (ChatAct::Pin { pinned: false }, json!({ "do": "pin", "pinned": false })),
            (
                ChatAct::Folder { folder: "f".into(), member: true },
                json!({ "do": "folder", "folder": "f", "member": true }),
            ),
            (ChatAct::Lock { locked: true }, json!({ "do": "lock", "locked": true })),
            (ChatAct::Leave { delete: true }, json!({ "do": "leave", "delete": true })),
            (ChatAct::Delete { for_everyone: false }, json!({ "do": "delete", "for_everyone": false })),
        ] {
            written_as(act, form);
        }
        let act = |body: Value| serde_json::from_value::<ChatAct>(body).unwrap();
        assert_eq!(act(json!({ "do": "mute" })), ChatAct::Mute { until: None });
        assert_eq!(act(json!({ "do": "leave" })), ChatAct::Leave { delete: false });
        assert_eq!(act(json!({ "do": "delete" })), ChatAct::Delete { for_everyone: false });
    }

    #[test]
    fn stories_cross_the_wire() {
        let row = StoryRow {
            account: "a".into(),
            peer: "ana".into(),
            name: "Ana".into(),
            unseen: 1,
            count: 2,
            ..Default::default()
        };
        written_as(
            row,
            json!({
                "account": "a", "peer": "ana", "name": "Ana", "avatar": null, "mine": false, "unseen": 1, "count": 2,
                "muted": false, "newest": 0,
            }),
        );
        let story: Story = serde_json::from_value(json!({ "account": "a", "peer": "ana", "id": "s1" })).unwrap();
        assert_eq!(story.content, Content::default());
        assert!(!story.viewed && !story.can_reply);
        let rules: StoryRules = serde_json::from_value(json!({ "audiences": ["contacts"] })).unwrap();
        assert!(!rules.can_edit && !rules.can_keep && !rules.can_protect);
    }

    #[test]
    fn preview_of_new_kinds() {
        let contact = |name: &str| SharedContact { name: name.into(), ..Default::default() };
        let poll = |quiz| Content::Poll(Poll { question: "Pizza?\nOr pasta?".into(), quiz, ..Default::default() });
        for (content, line) in [
            (poll(false), "Poll: Pizza?"),
            (poll(true), "Quiz: Pizza?"),
            (Content::Location(Location { name: Some("Obelisco".into()), ..Default::default() }), "Obelisco"),
            (Content::Location(Location::default()), "Location"),
            (Content::Contacts { contacts: vec![contact("Luis")] }, "Contact: Luis"),
            (Content::Contacts { contacts: vec![contact("Luis"), contact("Ana")] }, "2 contacts"),
            (Content::Service(ServiceLine { text: "Luis left".into(), ..Default::default() }), "Luis left"),
            (Content::Event(EventInfo { name: "Dinner".into(), ..Default::default() }), "Event: Dinner"),
            (Content::Checklist(Checklist { title: "Shopping".into(), ..Default::default() }), "List: Shopping"),
            (Content::Dice { emoji: "🎲".into(), value: 5 }, "🎲 5"),
            (Content::Card(Card { title: "A bicycle".into(), ..Default::default() }), "A bicycle"),
        ] {
            assert_eq!(content.preview(), line);
        }
        // As long as the line of a text, no longer.
        let long = Content::Card(Card { title: "ñ".repeat(300), ..Default::default() });
        assert_eq!(long.preview(), "ñ".repeat(160));
        assert_eq!(Content::Text { body: "ñ".repeat(300) }.preview(), "ñ".repeat(160));
    }

    #[test]
    fn settings_have_grouping_and_no_folder() {
        let settings = Settings::default();
        assert_eq!((settings.stickers.grouping, &settings.interface.folder), (StickerGrouping::Pack, &None));
        assert!(settings.interface.stories && settings.interface.looks);

        // Those of a file written before them are at their defaults, and the
        // choices made then stay.
        let old: Settings = serde_json::from_value(json!({
            "stickers": { "import": false },
            "interface": { "tab": "groups", "unread_only": true, "groups_only": false },
            "calls": { "camera": "back" },
        }))
        .unwrap();
        assert_eq!((old.stickers.import, old.stickers.grouping), (false, StickerGrouping::Pack));
        assert_eq!((old.interface.tab.as_str(), &old.interface.folder), ("groups", &None));
        assert!(old.interface.unread_only && old.interface.stories && old.interface.looks);
        assert_eq!((old.calls.camera.as_str(), &old.lock), ("back", &LockSettings::default()));
        assert!(!old.stories.notify);
    }

    #[test]
    fn lock_settings_have_their_defaults() {
        assert_eq!(LockSettings::default(), LockSettings { after_minutes: 5, whole_program: false });
        let partly: LockSettings = serde_json::from_value(json!({ "whole_program": true })).unwrap();
        assert_eq!(partly, LockSettings { after_minutes: 5, whole_program: true });
        let status: ServiceStatus = serde_json::from_value(json!({ "metered": false })).unwrap();
        assert!(!status.passcode && !status.locked);
    }

    #[test]
    fn ringtone_is_on_by_default() {
        assert!(CallSettings::default().ringtone);
        assert!(serde_json::from_value::<CallSettings>(json!({})).unwrap().ringtone);
        assert!(!serde_json::from_value::<CallSettings>(json!({ "ringtone": false })).unwrap().ringtone);
    }

    #[test]
    fn a_network_inside_an_account_is_reached_through_matrix() {
        let start: LoginStart =
            serde_json::from_value(json!({ "kind": "network", "account": "matrix-1", "network": "instagram" }))
                .unwrap();
        assert_eq!(start.protocol(), Protocol::Matrix);
        assert!(matches!(start, LoginStart::Network { login: None, .. }));
    }
}
