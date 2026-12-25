//! What this backend offers, as the daemon and the interfaces are told.
//!
//! A chat offers what its room allows: in a room of its own network, what the
//! power levels let the account do; in a bridged one also what the bridge says
//! that the other network takes.

use std::collections::HashMap;

use matrix_sdk::ruma::UserId;
use matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels;
use matrix_sdk::ruma::events::{MessageLikeEventType, StateEventType};
use serde::Deserialize;
use serde_json::Value;
use confluence_core::model::{ChatLimits, Features, Timestamp, cap};

/// State event in which a bridge says what its network takes.
pub const ROOM_FEATURES: &str = "com.beeper.room_features";
/// State event with the time after which the messages of a chat disappear.
pub const TIMER: &str = "com.beeper.disappearing_timer";

/// Kinds of file as a bridge names them.
pub const IMAGE: &str = "m.image";
pub const VIDEO: &str = "m.video";
pub const AUDIO: &str = "m.audio";
pub const FILE: &str = "m.file";
pub const VOICE: &str = "org.matrix.msc3245.voice";
pub const STICKER: &str = "m.sticker";
pub const GIF: &str = "fi.mau.gif";

pub fn features() -> Features {
    Features {
        reply_media: true,
        edit: true,
        delete: true,
        download_progress: true,
        upload_progress: true,
        pin: true,
        archive: true,
        mute: true,
        copies_apart: true,
        delete_chat: true,
        contacts: true,
        new_group: true,
        details: true,
        ..Default::default()
    }
}

/// What works for the account, whatever the chat.
pub fn account_caps(own_packs: bool) -> Vec<String> {
    let mut names = vec![
        cap::CHAT_ARCHIVE,
        cap::CHAT_PIN,
        cap::CHAT_ORDER,
        cap::CHAT_MUTE,
        cap::CHAT_UNREAD,
        cap::CHAT_DELETE,
        cap::CHAT_BLOCK,
        cap::CHAT_REPORT,
        cap::SEND_TOKEN,
        cap::NEW_GROUP,
        cap::NEW_JOIN,
        cap::PACKS,
    ];
    if own_packs {
        names.push(cap::PACKS_OWN);
    }
    names.into_iter().map(str::to_string).collect()
}

/// The capabilities of a chat that this backend has a function for. One that
/// the room allows and that is not here is not offered.
const BUILT: &[&str] = &[
    cap::CHAT_ARCHIVE,
    cap::CHAT_PIN,
    cap::CHAT_MUTE,
    cap::CHAT_UNREAD,
    cap::CHAT_LEAVE,
    cap::CHAT_DELETE,
    cap::CHAT_DELETE_ALL,
    cap::CHAT_BLOCK,
    cap::CHAT_REPORT,
    cap::SEND_TEXT,
    cap::SEND_FORMAT,
    cap::SEND_MENTION,
    cap::SEND_CUSTOM_EMOJI,
    cap::SEND_PREVIEW,
    cap::SEND_REPLY,
    cap::SEND_PHOTO,
    cap::SEND_VIDEO,
    cap::SEND_AUDIO,
    cap::SEND_FILE,
    cap::SEND_VOICE,
    cap::SEND_STICKER,
    cap::SEND_GIF,
    cap::MSG_REACT,
    cap::MSG_REACT_ANY,
    cap::MSG_EDIT,
    cap::MSG_DELETE_ALL,
    cap::MSG_DELETE_OTHERS,
    cap::MSG_REPORT,
    cap::MSG_PIN,
    cap::MSG_INFO,
    cap::MSG_LINK,
    cap::MSG_AROUND,
    cap::INFO_PAGE,
    cap::INFO_MEMBERS,
    cap::INFO_SECURITY_CODE,
    cap::INFO_PRESENCE,
    cap::ADMIN_NAME,
    cap::ADMIN_DESCRIPTION,
    cap::ADMIN_PICTURE,
    cap::ADMIN_ADD,
    cap::ADMIN_LINK,
    cap::ADMIN_REMOVE,
    cap::ADMIN_BAN,
    cap::ADMIN_ROLES,
    cap::ADMIN_SETTINGS,
    cap::ADMIN_REQUESTS,
    cap::ADMIN_DISAPPEARING,
];

/// Those of some capabilities that there is a function for.
pub fn built(names: &[&str]) -> Vec<String> {
    names.iter().filter(|name| BUILT.contains(name)).map(ToString::to_string).collect()
}

/// What a chat is shown to allow.
pub fn offered(facts: &Facts) -> (Vec<String>, ChatLimits) {
    let (mut caps, limits) = chat_caps(facts);
    // A recording goes out in the one form this program makes.
    let voice = facts.features.is_none_or(|f| f.file.get(VOICE).is_some_and(|file| file.recording_level() >= 1));
    caps.retain(|name| BUILT.contains(&name.as_str()) && (voice || name != cap::SEND_VOICE));
    (caps, limits)
}

/// How well a bridge passes something on: 2 whole, 1 in part, 0 or absent not
/// at all, below that it is dropped or refused.
type Level = i8;

/// What the network behind a bridged room takes, as its bridge says it. A key
/// that is not there is not supported.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RoomFeatures {
    pub formatting: HashMap<String, Level>,
    pub file: HashMap<String, FileFeatures>,
    pub state: HashMap<String, StateFeature>,
    pub member_actions: HashMap<String, Level>,
    pub max_text_length: u32,
    pub location_message: Level,
    pub poll: Level,
    pub poll_end: Level,
    pub poll_max_options: u32,
    pub poll_option_max_length: u32,
    pub poll_multiple_choice_only: bool,
    pub thread: Level,
    pub reply: Level,
    pub edit: Level,
    pub edit_max_count: u32,
    /// Seconds.
    pub edit_max_age: Option<u32>,
    pub delete: Level,
    pub delete_for_me: bool,
    /// Seconds.
    pub delete_max_age: Option<u32>,
    pub delete_hide_placeholder: bool,
    pub disappearing_timer: Option<Timers>,
    pub reaction: Level,
    pub reaction_count: u32,
    pub allowed_reactions: Vec<String>,
    /// Only some reactions pass, and it is not known here which. No bridge
    /// says this: it gives the list.
    #[serde(skip)]
    pub reactions_unlisted: bool,
    pub custom_emoji_reactions: bool,
    pub read_receipts: bool,
    pub typing_notifications: bool,
    pub archive: bool,
    pub mark_as_unread: bool,
    pub delete_chat: bool,
    pub delete_chat_for_everyone: bool,
    pub block_user: bool,
    pub no_unblock: bool,
    pub report_spam: bool,
    pub message_request: Option<Requests>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct FileFeatures {
    pub mime_types: HashMap<String, Level>,
    pub caption: Level,
    pub max_caption_length: u32,
    pub max_size: u64,
    pub max_width: u32,
    pub max_height: u32,
    /// Seconds.
    pub max_duration: Option<u32>,
    pub view_limited_types: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StateFeature {
    pub level: Level,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Timers {
    pub types: Vec<String>,
    /// Milliseconds.
    pub timers: Vec<u64>,
    pub omit_empty_timer: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Requests {
    pub accept_with_message: Level,
    pub accept_with_button: Level,
}

/// Level of a type that no entry speaks of.
const REJECTED: Level = -2;

impl FileFeatures {
    /// How well files of a type pass: by the entry of the type itself, then by
    /// the one without its parameters, then by those for more than one type.
    pub fn mime_level(&self, mime: &str) -> Level {
        // Some write a space before the parameters and some do not.
        let bare = |mime: &str| mime.split_whitespace().collect::<String>().to_ascii_lowercase();
        let mime = bare(mime);
        let plain = mime.split(';').next().unwrap_or_default();
        let general = format!("{}/*", plain.split('/').next().unwrap_or_default());
        [&mime, plain, &general, "*/*"]
            .into_iter()
            .find_map(|wanted| self.mime_types.iter().find(|(name, _)| bare(name) == wanted))
            .map_or(REJECTED, |(_, level)| *level)
    }

    /// How well the recordings of this program pass. It is the same file
    /// whether the codec is named or not, and a bridge that wants it named says
    /// no to the other.
    pub fn recording_level(&self) -> Level {
        self.mime_level("audio/ogg").max(self.mime_level("audio/ogg; codecs=opus"))
    }

    fn any(&self) -> bool {
        self.mime_types.values().any(|level| *level >= 1)
    }

    fn view_once(&self) -> bool {
        self.view_limited_types.iter().any(|kind| kind["count"].as_u64() == Some(1))
    }
}

impl RoomFeatures {
    fn sends(&self, kind: &str) -> bool {
        self.file.get(kind).is_some_and(FileFeatures::any)
    }

    fn state(&self, kind: &str) -> bool {
        self.state.get(kind).is_some_and(|state| state.level >= 1)
    }

    fn action(&self, name: &str) -> bool {
        self.member_actions.get(name).is_some_and(|level| *level >= 1)
    }
}

/// A state event as the choice between several of one type needs it.
#[derive(Debug, Clone, Default)]
pub struct StateItem {
    pub key: String,
    pub sender: String,
    pub ts: Timestamp,
    pub content: Value,
}

/// The features among the events of a room: those with the state key of the
/// bridge's own event, else with none, else the newest. On a Beeper account
/// only a bridge is believed.
pub fn declared(events: &[StateItem], bridge_key: Option<&str>, beeper: bool) -> Option<RoomFeatures> {
    let said = |event: &&StateItem| {
        // An empty one is what is left of an event that was taken back.
        event.content.as_object().is_some_and(|content| !content.is_empty())
            && (!beeper || crate::mapping::is_bridge_bot(&event.sender))
    };
    let events: Vec<&StateItem> = events.iter().filter(said).collect();
    let keyed = |key: &str| events.iter().find(|event| event.key == key);
    let chosen = bridge_key.and_then(keyed).or_else(|| keyed("")).or_else(|| events.iter().max_by_key(|e| e.ts))?;
    match RoomFeatures::deserialize(&chosen.content) {
        Ok(features) => Some(features),
        Err(e) => {
            log::debug!("[matrix] the features of a bridged room have another shape: {e}");
            None
        }
    }
}

const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;
const MB: u64 = 1_000_000;
const MIB: u64 = 1 << 20;

/// Networks whose groups can be left, and whose members invited and removed.
const LEFT: &[&str] = &[
    "facebook",
    "gmessages",
    "instagram",
    "kakaotalk",
    "linkedin",
    "signal",
    "slack",
    "telegram",
    "threads",
    "twitter",
    "viber",
    "wechat",
    "whatsapp",
];
/// Networks where a person can be blocked.
const BLOCKED: &[&str] = &[
    "discord",
    "facebook",
    "gmessages",
    "instagram",
    "linkedin",
    "signal",
    "telegram",
    "threads",
    "tumblr",
    "twitter",
    "viber",
    "wechat",
    "whatsapp",
];
/// Networks where messages can disappear after a time.
const TIMED: &[&str] = &["facebook", "instagram", "signal", "telegram", "twitter", "viber", "whatsapp"];

const KINDS: &[&str] = &[IMAGE, VIDEO, AUDIO, FILE, VOICE, STICKER, GIF];

fn types(levels: &[(&str, Level)]) -> HashMap<String, Level> {
    levels.iter().map(|(name, level)| (name.to_string(), *level)).collect()
}

/// What a network is known to take, for a room whose bridge does not say. This
/// is the only place where the name of a network decides what a chat offers.
/// Nothing for a network of which nothing is known.
pub fn fallback(network: &str) -> Option<RoomFeatures> {
    // Names that some bridges have for a network of the table.
    let network = match network {
        "tumblrdms" => "tumblr",
        "google-messages" => "gmessages",
        other => other,
    };
    // What is not said below passes, and has no limit that is known.
    let any = || FileFeatures { mime_types: types(&[("*/*", 1)]), caption: 1, ..Default::default() };
    let mut f = RoomFeatures {
        file: KINDS.iter().map(|kind| (kind.to_string(), any())).collect(),
        reply: 1,
        edit: 1,
        delete: 1,
        reaction: 1,
        read_receipts: true,
        typing_notifications: true,
        ..Default::default()
    };
    let each = |f: &mut RoomFeatures, kinds: &[&str], change: &dyn Fn(&mut FileFeatures)| {
        f.file.iter_mut().filter(|(kind, _)| kinds.contains(&kind.as_str())).for_each(|(_, file)| change(file));
    };
    let takes = |f: &mut RoomFeatures, kind: &str, levels: &[(&str, Level)]| {
        each(f, &[kind], &|file| file.mime_types = types(levels));
    };
    match network {
        "whatsapp" => {
            f.max_text_length = 65_536;
            (f.edit_max_count, f.edit_max_age) = (10, Some(15 * MINUTE));
            f.delete_max_age = Some(2 * DAY);
            f.reaction_count = 1;
            (f.poll, f.poll_max_options, f.poll_option_max_length) = (1, 12, 100);
            each(&mut f, KINDS, &|file| file.max_size = 2_097_152_000);
            each(&mut f, &[VOICE, STICKER], &|file| file.caption = -1);
            takes(&mut f, IMAGE, &[("image/gif", REJECTED), ("*/*", 1)]);
            takes(&mut f, VIDEO, &[("video/webm", REJECTED), ("*/*", 1)]);
            takes(&mut f, VOICE, &[("audio/ogg", 2)]);
            takes(&mut f, GIF, &[("video/mp4", 2)]);
        }
        "telegram" => {
            f.max_text_length = 4096;
            f.reactions_unlisted = true;
            each(&mut f, KINDS, &|file| (file.max_size, file.max_caption_length) = (2048 * MIB, 1024));
            each(&mut f, &[IMAGE], &|file| file.max_size = 10 * MIB);
            takes(&mut f, VOICE, &[("audio/mp4", 2), ("audio/mpeg", 2), ("audio/ogg", 2)]);
            takes(&mut f, STICKER, &[("image/webp", 2), ("video/webm", 2)]);
        }
        "signal" => {
            f.max_text_length = 2000;
            (f.edit_max_count, f.edit_max_age, f.delete_max_age) = (10, Some(DAY), Some(DAY));
            f.reaction_count = 1;
            (f.poll, f.poll_max_options, f.location_message) = (1, 10, 1);
            each(&mut f, KINDS, &|file| file.max_size = 100 * MIB);
            each(&mut f, &[IMAGE], &|file| (file.max_width, file.max_height) = (4096, 4096));
            each(&mut f, &[VOICE], &|file| file.max_duration = Some(HOUR));
            takes(&mut f, VOICE, &[("audio/aac", 2)]);
        }
        "facebook" | "instagram" => {
            f.max_text_length = 20_000;
            (f.edit_max_count, f.edit_max_age) = (10, Some(DAY));
            f.reaction_count = 1;
            each(&mut f, KINDS, &|file| file.max_size = 8 * MB);
            each(&mut f, &[VIDEO, AUDIO, FILE], &|file| file.max_size = 25 * MB);
            each(&mut f, &[VOICE, AUDIO], &|file| file.caption = -1);
            takes(&mut f, VOICE, &[("audio/mp4", 2), ("audio/ogg", 1)]);
        }
        "slack" => {
            f.max_text_length = 40_000;
            (f.thread, f.location_message) = (1, REJECTED);
            each(&mut f, KINDS, &|file| file.max_size = 1000 * MB);
            each(&mut f, &[VOICE], &|file| file.max_duration = Some(5 * MINUTE));
            takes(&mut f, VOICE, &[("audio/webm;codecs=opus", 2), ("audio/ogg", 1)]);
        }
        "discord" => {
            each(&mut f, KINDS, &|file| file.max_size = 100 * MIB);
            each(&mut f, &[FILE], &|file| file.max_size = 100 * MB);
            each(&mut f, &[VOICE], &|file| (file.max_size, file.caption) = (20 * MB, -1));
            takes(&mut f, VOICE, &[("audio/ogg", 2)]);
        }
        "gmessages" => {
            f.delete = REJECTED;
            f.reaction_count = 1;
            // Of the better of its two kinds of chat; the other takes less.
            each(&mut f, KINDS, &|file| file.max_size = 100 * MIB);
            takes(&mut f, VOICE, &[("audio/mp4", 2), ("audio/ogg", 1)]);
        }
        "googlechat" => {
            f.delete = REJECTED;
            each(&mut f, KINDS, &|file| file.max_size = 200 * MIB);
        }
        "twitter" => {
            f.max_text_length = 10_000;
            (f.edit_max_count, f.edit_max_age) = (10, Some(15 * MINUTE));
            f.reaction_count = 1;
            each(&mut f, KINDS, &|file| file.max_size = 5 * MIB);
            takes(&mut f, GIF, &[("image/gif", 2), ("video/mp4", 2)]);
        }
        "linkedin" => {
            f.edit = REJECTED;
            f.allowed_reactions = ["👏", "👍", "👎", "😊", "😞"].map(str::to_string).into();
            each(&mut f, KINDS, &|file| file.max_size = 20 * MIB);
            takes(&mut f, VOICE, &[("audio/ogg", 2), ("audio/mpeg", 2), ("audio/mp4", 2)]);
        }
        "line" => {
            f.delete_max_age = Some(DAY);
            f.reaction_count = 1;
            each(&mut f, KINDS, &|file| file.caption = REJECTED);
        }
        "kakaotalk" => {
            f.max_text_length = 10_000;
            f.reactions_unlisted = true;
            (f.edit_max_age, f.delete_max_age) = (Some(DAY), Some(DAY));
            each(&mut f, KINDS, &|file| file.max_size = 300 * MIB);
            each(&mut f, &[IMAGE], &|file| file.max_size = 20 * MIB);
            takes(&mut f, VOICE, &[("audio/mp4", 2), ("audio/ogg", 2)]);
        }
        "viber" => {
            f.reaction_count = 1;
            each(&mut f, KINDS, &|file| file.max_size = 50 * MIB);
            takes(&mut f, VOICE, &[("audio/mp4", 2), ("audio/ogg", 2), ("audio/webm", 1)]);
        }
        "wechat" => {
            (f.edit, f.reaction) = (REJECTED, REJECTED);
            each(&mut f, KINDS, &|file| (file.max_size, file.caption) = (50 * MIB, REJECTED));
            each(&mut f, &[IMAGE], &|file| file.max_size = 8 * MIB);
            each(&mut f, &[VOICE], &|file| (file.max_size, file.max_duration) = (4 * MIB, Some(MINUTE)));
            takes(&mut f, VOICE, &[("audio/ogg", 1)]);
        }
        "threads" => f.reaction_count = 1,
        "tumblr" => {
            f.max_text_length = 4096;
            (f.edit, f.delete, f.reaction) = (REJECTED, REJECTED, REJECTED);
            f.file.retain(|kind, _| kind == IMAGE);
            each(&mut f, KINDS, &|file| file.max_size = 5 * MIB);
        }
        "snapchat" => {
            f.max_text_length = 31_000;
            f.reaction = REJECTED;
        }
        "matrix" => {
            (f.poll, f.poll_max_options) = (1, 20);
            each(&mut f, KINDS, &|file| file.max_size = 100 * MB);
            takes(&mut f, VOICE, &[("audio/ogg", 2)]);
            let editable = ["m.room.name", "m.room.topic", "m.room.avatar", TIMER];
            f.state = editable.map(|kind| (kind.to_string(), StateFeature { level: 1 })).into();
        }
        _ => return None,
    }
    if LEFT.contains(&network) {
        f.member_actions = types(&[("leave", 1), ("invite", 1), ("kick", 1)]);
    }
    if TIMED.contains(&network) {
        f.state.insert(TIMER.into(), StateFeature { level: 1 });
    }
    f.disappearing_timer = f.state.contains_key(TIMER).then(Timers::default);
    f.block_user = BLOCKED.contains(&network);
    f.delete_chat = network != "slack";
    Some(f)
}

/// What the rules of the room let the account do.
#[derive(Debug, Clone, PartialEq)]
pub struct Own {
    pub send_message: bool,
    pub reaction: bool,
    pub poll: bool,
    /// Send a place that moves, which is a state of the room and a message for
    /// each place.
    pub live: bool,
    pub state_name: bool,
    pub state_topic: bool,
    pub state_avatar: bool,
    pub state_power_levels: bool,
    pub state_join_rules: bool,
    pub invite: bool,
    pub kick: bool,
    pub ban: bool,
    pub redact_own: bool,
    pub redact_other: bool,
    pub pin: bool,
}

/// Of a room whose rules are not known yet: nothing is taken away for it.
impl Default for Own {
    fn default() -> Self {
        Self {
            send_message: true,
            reaction: true,
            poll: true,
            live: true,
            state_name: true,
            state_topic: true,
            state_avatar: true,
            state_power_levels: true,
            state_join_rules: true,
            invite: true,
            kick: true,
            ban: true,
            redact_own: true,
            redact_other: true,
            pin: true,
        }
    }
}

impl Own {
    pub fn of(levels: &RoomPowerLevels, me: &UserId) -> Self {
        let message = |kind| levels.user_can_send_message(me, kind);
        let state = |kind| levels.user_can_send_state(me, kind);
        Self {
            send_message: message(MessageLikeEventType::RoomMessage),
            reaction: message(MessageLikeEventType::Reaction),
            poll: message(MessageLikeEventType::PollStart),
            live: state(StateEventType::BeaconInfo) && message(MessageLikeEventType::Beacon),
            state_name: state(StateEventType::RoomName),
            state_topic: state(StateEventType::RoomTopic),
            state_avatar: state(StateEventType::RoomAvatar),
            state_power_levels: state(StateEventType::RoomPowerLevels),
            state_join_rules: state(StateEventType::RoomJoinRules),
            invite: levels.user_can_invite(me),
            kick: levels.user_can_kick(me),
            ban: levels.user_can_ban(me),
            redact_own: levels.user_can_redact_own_event(me),
            redact_other: levels.user_can_redact_event_of_other(me),
            pin: state(StateEventType::RoomPinnedEvents),
        }
    }
}

/// What decides the capabilities of a chat.
#[derive(Debug, Clone, Default)]
pub struct Facts<'a> {
    pub beeper: bool,
    pub bridged: bool,
    pub direct: bool,
    pub encrypted: bool,
    /// A direct chat with somebody who is not a bot.
    pub person: bool,
    /// People may ask to be let into the room.
    pub knock_room: bool,
    /// The server tells who is online.
    pub plain_presence: bool,
    /// The account may put the room into one of its spaces.
    pub space_editable: bool,
    pub own: Own,
    /// What the bridge says, or what is known of its network.
    pub features: Option<&'a RoomFeatures>,
    /// Largest file the server takes.
    pub upload_limit: Option<u64>,
}

/// Everything the room of a chat allows, sorted, and within which limits.
pub fn chat_caps(facts: &Facts) -> (Vec<String>, ChatLimits) {
    let Facts { beeper, bridged, direct, person, own, .. } = facts;
    let (beeper, bridged, direct, person) = (*beeper, *bridged, *direct, *person);
    // What the bridge says, or without its word what a room has by itself.
    let said = |plain: bool, bridge: &dyn Fn(&RoomFeatures) -> bool| facts.features.map_or(plain, bridge);
    let send = own.send_message;
    let file = |kind: &'static str| send && said(true, &move |f| f.sends(kind));
    let react = own.reaction && said(true, &|f| f.reaction >= 1);
    // Of a network nobody knows, nothing about its groups is promised.
    let admin = |right: bool, bridge: &dyn Fn(&RoomFeatures) -> bool| !direct && right && said(!bridged, bridge);
    let timer = said(false, &|f| f.disappearing_timer.is_some() && f.state(TIMER));
    let settings = !direct && (own.state_power_levels || own.state_join_rules);

    let table = [
        (cap::CHAT_ARCHIVE, true),
        (cap::CHAT_PIN, true),
        (cap::CHAT_MUTE, true),
        (cap::CHAT_UNREAD, true),
        (cap::CHAT_DELETE, true),
        (cap::CHAT_DELETE_ALL, said(false, &|f| f.delete_chat_for_everyone)),
        (cap::CHAT_LEAVE, !direct && said(true, &|f| f.action("leave"))),
        (cap::CHAT_BLOCK, person && said(true, &|f| f.block_user)),
        // A report to the server of the account does not reach another network.
        (cap::CHAT_REPORT, if bridged { person && said(false, &|f| f.report_spam) } else { true }),
        (cap::CHAT_FOLDER, beeper || facts.space_editable),
        (cap::SEND_TEXT, send),
        (cap::SEND_MENTION, send),
        (cap::SEND_REPLY, send && said(true, &|f| f.reply >= 1)),
        (cap::SEND_FORMAT, send && said(true, &|f| f.formatting.values().any(|level| *level >= 1))),
        (cap::SEND_PHOTO, file(IMAGE)),
        (cap::SEND_VIDEO, file(VIDEO)),
        (cap::SEND_AUDIO, file(AUDIO)),
        (cap::SEND_FILE, file(FILE)),
        (cap::SEND_VOICE, file(VOICE)),
        (cap::SEND_STICKER, file(STICKER)),
        (cap::SEND_GIF, file(GIF)),
        (cap::SEND_POLL, own.poll && said(true, &|f| f.poll >= 1)),
        (cap::SEND_LOCATION, send && said(true, &|f| f.location_message >= 1)),
        // No bridge passes the later places on.
        (cap::SEND_LIVE, own.live && !bridged),
        (
            cap::SEND_CUSTOM_EMOJI,
            send && said(true, &|f| f.formatting.get("custom_emoji").is_some_and(|level| *level >= 1)),
        ),
        (cap::SEND_SPOILER, send && !bridged),
        (cap::SEND_PREVIEW, send && beeper),
        (cap::SEND_VIEW_ONCE, send && said(false, &|f| f.file.values().any(FileFeatures::view_once))),
        (cap::MSG_REACT, react),
        (cap::MSG_REACT_ANY, react && said(true, &|f| f.allowed_reactions.is_empty() && !f.reactions_unlisted)),
        (cap::MSG_EDIT, send && said(true, &|f| f.edit >= 1)),
        (cap::MSG_DELETE_ALL, own.redact_own && said(true, &|f| f.delete >= 1)),
        (cap::MSG_DELETE_OTHERS, own.redact_other && said(true, &|f| f.delete >= 1)),
        (cap::MSG_PIN, own.pin),
        (cap::MSG_INFO, said(true, &|f| f.read_receipts)),
        (cap::MSG_REPORT, !bridged),
        // The address of a message leads nowhere on another network.
        (cap::MSG_LINK, !bridged),
        (cap::MSG_AROUND, true),
        (cap::INFO_PAGE, true),
        (cap::INFO_MEMBERS, true),
        // The other side of a bridged chat is a stand-in without devices.
        (cap::INFO_SECURITY_CODE, person && facts.encrypted && !bridged),
        (cap::INFO_VERIFY, person && facts.encrypted && !bridged),
        (cap::INFO_PRESENCE, person && facts.plain_presence && !bridged),
        (cap::ADMIN_NAME, admin(own.state_name, &|f| f.state("m.room.name"))),
        (cap::ADMIN_DESCRIPTION, admin(own.state_topic, &|f| f.state("m.room.topic"))),
        (cap::ADMIN_PICTURE, admin(own.state_avatar, &|f| f.state("m.room.avatar"))),
        (cap::ADMIN_ADD, admin(own.invite, &|f| f.action("invite"))),
        (cap::ADMIN_LINK, admin(own.invite, &|_| false)),
        (cap::ADMIN_REMOVE, admin(own.kick, &|f| f.action("kick"))),
        (cap::ADMIN_BAN, admin(own.ban, &|f| f.action("ban"))),
        (
            cap::ADMIN_ROLES,
            admin(own.state_power_levels, &|f| f.state.get("m.room.power_levels").is_none_or(|state| state.level >= 1)),
        ),
        (cap::ADMIN_SETTINGS, if bridged { timer } else { settings }),
        (cap::ADMIN_REQUESTS, own.invite && facts.knock_room && !bridged),
        (cap::ADMIN_DISAPPEARING, timer),
    ];
    let allowed = table.iter().filter(|(_, allowed)| *allowed);
    let mut caps: Vec<String> = allowed.map(|(name, _)| name.to_string()).collect();
    caps.sort();
    (caps, chat_limits(facts.features, bridged, facts.upload_limit))
}

fn chat_limits(features: Option<&RoomFeatures>, bridged: bool, upload_limit: Option<u64>) -> ChatLimits {
    let closing = || vec!["close".to_string()];
    let Some(f) = features else {
        let poll_parts = if bridged { Vec::new() } else { closing() };
        return ChatLimits { file: upload_limit, poll_parts, ..Default::default() };
    };
    let some = |number: u32| Some(number).filter(|number| *number > 0);
    let captioned = f.file.values().filter(|file| file.caption >= 1);
    let largest = f.file.values().map(|file| file.max_size).max().filter(|size| *size > 0);
    ChatLimits {
        text: some(f.max_text_length),
        caption: captioned.filter_map(|file| some(file.max_caption_length)).min(),
        file: largest.into_iter().chain(upload_limit).min(),
        edit_window: f.edit_max_age,
        delete_window: f.delete_max_age,
        delete_others_window: f.delete_max_age,
        reactions_each: some(f.reaction_count),
        reactions: Some(f.allowed_reactions.clone()).filter(|allowed| !allowed.is_empty()),
        poll_options: some(f.poll_max_options),
        disappearing: timer_choices(f),
        poll_parts: if f.poll_end >= 1 { closing() } else { Vec::new() },
        ..Default::default()
    }
}

/// The times a chat can be given, in seconds.
fn timer_choices(features: &RoomFeatures) -> Vec<u32> {
    let timers = features.disappearing_timer.iter().flat_map(|timer| &timer.timers);
    timers.filter_map(|timer| u32::try_from(timer / 1000).ok()).collect()
}

#[cfg(test)]
pub mod tests {
    use matrix_sdk::ruma::events::room::power_levels::{RoomPowerLevelsEventContent, RoomPowerLevelsSource};
    use matrix_sdk::ruma::room_version_rules::AuthorizationRules;
    use matrix_sdk::ruma::{OwnedUserId, user_id};
    use serde_json::json;

    use super::*;

    /// What the bridge of WhatsApp says of a group.
    pub fn whatsapp_group() -> Value {
        let file = |types: Value, caption: i8| {
            json!({"mime_types": types, "caption": caption, "max_caption_length": 65536, "max_size": 2_097_152_000u64})
        };
        let mut image = file(json!({"image/jpeg": 2, "image/png": 2, "image/webp": 1, "image/gif": -2}), 2);
        image["view_limited_types"] = json!([{"count": 1, "mime_types": {"image/jpeg": 2}}]);
        json!({
            "id": "fi.mau.whatsapp.capabilities.group",
            "formatting": {"bold": 2, "italic": 2, "user_link": 2, "syntax_highlighting": -1},
            "file": {
                "m.image": image,
                "m.video": file(json!({"video/mp4": 2, "video/webm": -2}), 2),
                "m.audio": file(json!({"audio/mpeg": 2, "audio/mp4": 2, "audio/ogg": 2, "audio/aac": 2}), -1),
                "m.file": file(json!({"*/*": 2}), 2),
                "org.matrix.msc3245.voice": file(json!({"audio/ogg; codecs=opus": 2, "audio/ogg": 0}), -1),
                "fi.mau.gif": file(json!({"video/mp4": 2}), 2),
                "m.sticker": file(json!({"image/webp": 2, "image/png": 1}), -1),
            },
            "state": {
                "m.room.name": {"level": 2}, "m.room.avatar": {"level": 2}, "m.room.topic": {"level": 2},
                "com.beeper.disappearing_timer": {"level": 2},
            },
            "member_actions": {"kick": 2, "invite": 2, "leave": 2, "revoke_invite": 2, "ban": -2},
            "max_text_length": 65536,
            "location_message": 2,
            "poll": 2,
            "poll_max_options": 12,
            "reply": 2,
            "edit": 2, "edit_max_count": 10, "edit_max_age": 900,
            "delete": 2, "delete_for_me": false, "delete_max_age": 172_800,
            "disappearing_timer": {"types": ["after_send"], "timers": [86_400_000, 604_800_000, 7_776_000_000u64]},
            "reaction": 2, "reaction_count": 1,
            "read_receipts": true, "typing_notifications": true,
            "delete_chat": true,
        })
    }

    fn whatsapp_direct() -> Value {
        let mut features = whatsapp_group();
        features["member_actions"] = json!({});
        features["block_user"] = json!(true);
        features["state"] = json!({"com.beeper.disappearing_timer": {"level": 2}});
        features
    }

    fn telegram_group() -> Value {
        json!({
            "file": {
                "m.image": {"mime_types": {"image/jpeg": 2, "image/png": 1}, "caption": 2, "max_caption_length": 1024,
                    "max_size": 10_485_760},
                "m.file": {"mime_types": {"*/*": 2}, "caption": 2, "max_caption_length": 1024,
                    "max_size": 2_147_483_648u64},
            },
            "max_text_length": 4096, "reply": 2, "edit": 2, "delete": 2, "reaction": 2, "reaction_count": 1,
            "allowed_reactions": ["👍", "👎"], "poll": 2, "poll_end": 2,
            "member_actions": {"leave": 2}, "delete_chat": true, "delete_chat_for_everyone": true,
        })
    }

    fn read(features: Value) -> RoomFeatures {
        serde_json::from_value(features).unwrap()
    }

    fn bridged(features: Option<&RoomFeatures>) -> Facts<'_> {
        // The bridge keeps the rights of the room to itself.
        let own = Own { state_power_levels: false, state_join_rules: false, ..Default::default() };
        Facts { beeper: true, bridged: true, own, features, ..Default::default() }
    }

    /// Asserts which names are in a list and which are not.
    #[track_caller]
    fn check(caps: &[String], there: &[&str], missing: &[&str]) {
        for name in there {
            assert!(caps.iter().any(|cap| cap == name), "{name} is missing in {caps:?}");
        }
        for name in missing {
            assert!(!caps.iter().any(|cap| cap == name), "{name} is in {caps:?}");
        }
    }

    #[test]
    fn whatsapp_group_offers_what_the_bridge_declares() {
        let features = read(whatsapp_group());
        let (caps, limits) = chat_caps(&bridged(Some(&features)));
        check(
            &caps,
            &["send.poll", "msg.delete_all", "chat.leave", "admin.disappearing", "send.voice", "send.format"],
            &["msg.delete_me", "chat.delete_all", "admin.ban", "admin.roles", "chat.block", "msg.link"],
        );
        assert!(caps.is_sorted());
        assert_eq!((limits.edit_window, limits.delete_window), (Some(900), Some(172_800)));
        assert_eq!((limits.reactions_each, limits.reactions), (Some(1), None));
        assert_eq!((limits.poll_options, limits.text), (Some(12), Some(65536)));
        assert_eq!((limits.caption, limits.file), (Some(65536), Some(2_097_152_000)));
        assert_eq!(limits.disappearing, [86_400, 604_800, 7_776_000]);

        // The server of the account may take less than the network.
        let (_, limits) = chat_caps(&Facts { upload_limit: Some(1000), ..bridged(Some(&features)) });
        assert_eq!(limits.file, Some(1000));
    }

    #[test]
    fn whatsapp_direct_can_block_and_not_leave() {
        let features = read(whatsapp_direct());
        let facts = Facts { direct: true, person: true, encrypted: true, ..bridged(Some(&features)) };
        let (caps, _) = chat_caps(&facts);
        let never = ["chat.leave", "admin.name", "admin.add", "info.verify", "info.security_code", "chat.report"];
        check(&caps, &["chat.block", "chat.delete", "send.text"], &never);
        // The chat with the bridge itself.
        check(&chat_caps(&Facts { person: false, ..facts }).0, &["chat.delete"], &["chat.block"]);
    }

    #[test]
    fn telegram_small_group_can_delete_for_everyone() {
        let features = read(telegram_group());
        let (caps, limits) = chat_caps(&bridged(Some(&features)));
        check(&caps, &["chat.delete_all", "msg.react"], &["msg.react_any", "admin.name", "send.voice"]);
        assert_eq!(limits.reactions, Some(vec!["👍".to_string(), "👎".to_string()]));
        assert_eq!((limits.caption, limits.edit_window), (Some(1024), None));
    }

    fn levels(content: Value) -> RoomPowerLevels {
        let content: RoomPowerLevelsEventContent = serde_json::from_value(content).unwrap();
        let source = RoomPowerLevelsSource::from(content);
        RoomPowerLevels::new(source, &AuthorizationRules::V6, None::<OwnedUserId>)
    }

    #[test]
    fn plain_room_follows_power_levels() {
        let rules = json!({"users": {"@me:x": 50}, "kick": 60, "ban": 50, "invite": 0, "events_default": 0,
            "state_default": 50, "redact": 60, "events": {"m.room.power_levels": 100, "m.room.join_rules": 100}});
        let own = |rules: &Value| Own::of(&levels(rules.clone()), user_id!("@me:x"));
        let facts = |rules: &Value| Facts { own: own(rules), ..Default::default() };
        let (caps, limits) = chat_caps(&Facts { upload_limit: Some(7), ..facts(&rules) });
        check(
            &caps,
            &["send.text", "admin.ban", "admin.name", "admin.add", "msg.delete_all", "msg.link", "chat.leave"],
            &["admin.remove", "admin.roles", "admin.settings", "msg.delete_others", "chat.block", "send.view_once"],
        );
        assert_eq!((limits.file, limits.text, limits.poll_parts), (Some(7), None, vec!["close".to_string()]));

        // Where only some may write there is nothing to write with.
        let mut quiet = rules;
        quiet["events_default"] = json!(100);
        check(&chat_caps(&facts(&quiet)).0, &["chat.mute"], &["send.text", "send.photo", "msg.edit", "msg.react"]);
    }

    #[test]
    fn mime_level_falls_back_to_wildcards() {
        let levels = json!({"audio/ogg; codecs=opus": 2, "audio/ogg": 0, "audio/*": 1, "video/mp4": -1});
        let file: FileFeatures = serde_json::from_value(json!({"mime_types": levels})).unwrap();
        let expected = [
            ("audio/ogg; codecs=opus", 2),
            ("audio/ogg;codecs=opus", 2),
            ("audio/ogg", 0),
            ("audio/ogg; codecs=flac", 0),
            ("audio/mpeg", 1),
            ("video/mp4", -1),
            ("video/webm", -2),
        ];
        for (mime, level) in expected {
            assert_eq!(file.mime_level(mime), level, "{mime}");
        }
        let all: FileFeatures = serde_json::from_value(json!({"mime_types": {"*/*": 1}})).unwrap();
        assert_eq!(all.mime_level("application/pdf"), 1);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let features = read(json!({"reply": 3, "com.example.new": {"level": 1}, "file": {"m.image": {"new": true}}}));
        assert_eq!(features.reply, 3);
        let (caps, _) = chat_caps(&bridged(Some(&features)));
        check(&caps, &["send.reply", "send.text"], &["send.photo", "msg.edit"]);
    }

    #[test]
    fn a_room_without_features_uses_the_table() {
        let signal = fallback("signal").unwrap();
        let voice = &signal.file[VOICE];
        assert_eq!((voice.mime_level("audio/aac"), voice.mime_level("audio/ogg")), (2, -2));
        let (caps, limits) = chat_caps(&bridged(Some(&signal)));
        assert_eq!((limits.edit_window, limits.text), (Some(86400), Some(2000)));
        check(&caps, &["send.voice", "msg.edit", "chat.leave"], &["admin.ban", "chat.delete_all"]);

        let of = |network: &str| fallback(network).unwrap();
        assert_eq!(of("whatsapp").file[IMAGE].mime_level("image/gif"), -2);
        assert_eq!(of("whatsapp").file[IMAGE].mime_level("image/png"), 1);
        assert_eq!(of("instagram").file[IMAGE].max_size, 8_000_000);
        check(&chat_caps(&bridged(Some(&of("tumblrdms")))).0, &["send.photo"], &["send.file", "msg.edit", "msg.react"]);
        check(&chat_caps(&bridged(Some(&of("slack")))).0, &["chat.delete"], &["chat.block", "send.location"]);
    }

    #[test]
    fn a_recording_is_offered_where_its_form_passes() {
        let voice = |features: Option<&RoomFeatures>| {
            offered(&bridged(features)).0.iter().any(|name| name == cap::SEND_VOICE)
        };
        // Signal takes voice notes, in a form that is not the one made here.
        let takes: Vec<bool> = ["signal", "whatsapp", "telegram", "facebook", "slack", "gmessages", "tumblrdms"]
            .map(|network| voice(fallback(network).as_ref()))
            .into();
        assert_eq!(takes, [false, true, true, true, true, true, false]);
        // With the codec named, as the bridge of WhatsApp wants it.
        assert!(voice(Some(&read(whatsapp_group()))) && voice(None));
        let aac = json!({"file": {VOICE: {"mime_types": {"audio/aac": 2, "audio/ogg": -2}}}});
        assert!(!voice(Some(&read(aac))));
    }

    #[test]
    fn a_network_with_reactions_of_its_own_does_not_take_any() {
        for (network, any) in [("telegram", false), ("kakaotalk", false), ("linkedin", false), ("whatsapp", true)] {
            let (caps, limits) = offered(&bridged(fallback(network).as_ref()));
            let has = |name: &str| caps.iter().any(|cap| cap == name);
            assert_eq!((has("msg.react"), has("msg.react_any")), (true, any), "{network}");
            assert_eq!(limits.reactions.is_some(), network == "linkedin", "{network}");
        }
    }

    #[test]
    fn an_unknown_network_without_features_is_not_empty() {
        assert_eq!(fallback("carrier-pigeon"), None);
        let (caps, limits) = chat_caps(&Facts { person: true, encrypted: true, ..bridged(None) });
        check(
            &caps,
            &["send.text", "send.photo", "send.voice", "msg.react_any", "msg.edit", "msg.delete_all", "chat.leave"],
            &["admin.name", "admin.add", "admin.remove", "admin.settings", "msg.link", "info.verify"],
        );
        assert_eq!(limits, ChatLimits::default());
    }

    fn item(key: &str, sender: &str, ts: Timestamp, text: u32) -> StateItem {
        StateItem { key: key.into(), sender: sender.into(), ts, content: json!({"max_text_length": text}) }
    }

    #[test]
    fn either_state_key_is_read() {
        const BOT: &str = "@whatsappbot:beeper.local";
        let text = |events: &[StateItem], key| declared(events, key, true).map(|features| features.max_text_length);
        let (old, own, bare) = (item("old", BOT, 9, 1), item("own", BOT, 1, 2), item("", BOT, 1, 3));
        assert_eq!(text(&[old.clone(), bare.clone(), own.clone()], Some("own")), Some(2));
        assert_eq!(text(&[old.clone(), bare.clone(), own.clone()], Some("other")), Some(3));
        assert_eq!(text(&[own, old], None), Some(1));
        assert_eq!(text(&[], None), None);
        // What was taken back says nothing, rather than that nothing passes.
        assert_eq!(text(&[StateItem { content: json!({}), ..bare }], None), None);
    }

    #[test]
    fn features_from_a_member_are_ignored() {
        let events = [item("", "@whatsapp_1:beeper.local", 1, 5), item("", "@ana:beeper.com", 2, 6)];
        assert_eq!(declared(&events, None, true), None);
        // Bridges on other servers have names of any form.
        assert!(declared(&events, None, false).is_some());
    }

    #[test]
    fn view_once_needs_an_entry_of_count_one() {
        let caps = |kinds: Value| {
            let features = read(json!({"file": {"m.image": {"view_limited_types": kinds}}}));
            chat_caps(&bridged(Some(&features))).0
        };
        check(&caps(json!([{"count": 1}])), &["send.view_once"], &[]);
        check(&caps(json!([{"count": 0}, {"max_duration": 10}])), &[], &["send.view_once"]);
    }

    #[test]
    fn live_location_needs_the_right_to_send_its_state() {
        let caps = |state: u32| {
            let rules = levels(json!({"events": {"org.matrix.msc3672.beacon_info": state}}));
            chat_caps(&Facts { own: Own::of(&rules, user_id!("@me:x")), ..Default::default() }).0
        };
        check(&caps(0), &["send.live_location", "send.location"], &[]);
        check(&caps(50), &["send.location"], &["send.live_location"]);
        let features = read(whatsapp_group());
        check(&chat_caps(&bridged(Some(&features))).0, &["send.location"], &["send.live_location"]);
    }

    #[test]
    fn delete_for_me_is_never_offered() {
        let mut said = whatsapp_group();
        said["delete_for_me"] = json!(true);
        let features = read(said);
        for facts in [bridged(Some(&features)), bridged(None), Facts::default()] {
            check(&chat_caps(&facts).0, &["msg.delete_all"], &["msg.delete_me"]);
        }
    }

    #[test]
    fn a_poll_can_be_closed_where_the_bridge_says_so() {
        let parts = |features: Value| chat_caps(&bridged(Some(&read(features)))).1.poll_parts;
        assert_eq!(parts(telegram_group()), ["close"]);
        assert!(parts(whatsapp_group()).is_empty());
    }

    #[test]
    fn custom_emoji_need_their_format_key() {
        let caps = |format: Value| chat_caps(&bridged(Some(&read(json!({"formatting": format}))))).0;
        check(&caps(json!({"custom_emoji": 1})), &["send.custom_emoji", "send.format"], &[]);
        check(&caps(json!({"bold": 2, "custom_emoji": -1})), &["send.format"], &["send.custom_emoji"]);
        check(&chat_caps(&Facts::default()).0, &["send.custom_emoji"], &[]);
    }

    #[test]
    fn what_has_no_function_yet_is_not_offered() {
        let features = read(whatsapp_group());
        let (caps, limits) = offered(&bridged(Some(&features)));
        let there =
            ["send.voice", "msg.edit", "chat.archive", "send.format", "send.mention", "send.gif", "send.preview"];
        check(&caps, &there, &["send.poll", "send.location", "send.custom_emoji", "send.view_once"]);
        assert_eq!(limits.poll_options, Some(12));
    }
}
