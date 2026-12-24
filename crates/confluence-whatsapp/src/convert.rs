//! Protobuf messages to the daemon's model. Pure functions, no I/O.

use confluence_core::model::{Content, Delivery, Media, MediaKind, MediaQuality};
use whatsapp_rust::prelude::*;
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::whatsapp::KeepType;
use whatsapp_rust::waproto::whatsapp::context_info::PairedMediaType;
use whatsapp_rust::waproto::whatsapp::message::pin_in_chat_message::Type as PinType;
use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type as ProtocolType;
use whatsapp_rust::waproto::whatsapp::message_association::AssociationType;
use whatsapp_rust::waproto::whatsapp::web_message_info::{Status, StubType};

use crate::stickers::LOTTIE;

/// Most amplitude samples a voice note keeps.
pub const WAVEFORM_SAMPLES: usize = 64;
/// How long a pin lasts that does not say, in seconds: what the phone offers first.
const PIN_LASTS: u32 = 7 * 24 * 3600;
/// Largest quoted message kept inside the one that quotes it.
const MAX_QUOTED: usize = 64 * 1024;

/// A message as it should appear in a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub content: Content,
    pub reply_to: Option<String>,
    /// What it answers, as it carries that along.
    pub quote: Option<Quote>,
    /// Addresses mentioned in the text, as the text spells them (`@<user>`).
    pub mentions: Vec<String>,
    /// Groups mentioned in the text, with the names they go by there.
    pub groups: Vec<(String, String)>,
    /// What the sender is called in the group, empty for nothing any more.
    pub label: Option<String>,
    /// JPEG preview shipped inside the message.
    pub thumbnail: Option<Vec<u8>>,
    /// Encoded message, as `encode_kept` leaves it, unless it is not to be
    /// kept.
    pub proto: Option<Vec<u8>>,
    /// What it is, as `kind` names it.
    pub kind: &'static str,
    /// It mentions everybody in the chat.
    pub all: bool,
    /// It is not for another chat: what makes it work stays where it is.
    pub no_forward: bool,
}

/// The copy of another message that an answer carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    /// Address of who wrote it.
    pub sender: Option<String>,
    /// Address of the chat it is in.
    pub chat: Option<String>,
    pub body: Option<Box<Body>>,
}

impl Quote {
    /// Reads what an answer says of the message it answers.
    fn of(context: &wa::ContextInfo) -> Option<Self> {
        context.stanza_id.as_ref().filter(|id| !id.is_empty())?;
        let said = |address: &Option<String>| address.clone().filter(|address| !address.is_empty());
        let body = context.quoted_message.as_option().and_then(body).map(Box::new);
        Some(Quote { sender: said(&context.participant), chat: said(&context.remote_jid), body })
    }
}

/// Whether a chat is left to the account's phone alone, as a message says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub on: bool,
    /// Since when, in the unit of the phone that said it.
    pub since: Option<i64>,
}

impl Limit {
    pub fn of(setting: &wa::ACP2Setting) -> Self {
        Limit { on: setting.enabled == Some(true), since: setting.setting_timestamp }
    }
}

/// Reads what a message says of its chat: one that is only about that, and any
/// other one beside what it is.
pub fn limit(message: &wa::Message) -> Option<Limit> {
    let mut level = message;
    loop {
        let changed = level.protocol_message.as_option().filter(|p| p.r#type == Some(ProtocolType::ACP2_SETTING));
        let changed = changed.and_then(|p| p.acp2_setting.as_option());
        let beside = || level.message_context_info.as_option()?.acp2_setting.as_option();
        if let Some(setting) = changed.or_else(beside) {
            return Some(Limit::of(setting));
        }
        level = opened(level)?;
    }
}

/// What a message is of the one it names as its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// One of the pictures of an album: shown, together with the others.
    Album,
    /// The same picture or film again, better.
    Copy(MediaQuality),
    /// The same film again, in a codec that may not play here.
    OtherCodec,
    /// The short film of a photo.
    Motion,
    EventCover,
    PollOption,
    /// Something this version does not know, which is not for the user to see.
    Hidden,
}

impl Link {
    /// The number the side store knows it by; see `store::SHOWN`.
    pub fn code(self) -> i64 {
        match self {
            Link::Album => 1,
            Link::Copy(MediaQuality::Original) => 3,
            Link::Copy(_) => 2,
            Link::OtherCodec => 4,
            Link::Motion => 5,
            Link::EventCover => 6,
            Link::PollOption => 7,
            Link::Hidden => 8,
        }
    }

    pub fn of(code: i64) -> Self {
        match code {
            1 => Link::Album,
            2 => Link::Copy(MediaQuality::Hd),
            3 => Link::Copy(MediaQuality::Original),
            4 => Link::OtherCodec,
            5 => Link::Motion,
            6 => Link::EventCover,
            7 => Link::PollOption,
            _ => Link::Hidden,
        }
    }
}

/// That a message belongs to another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Association {
    pub link: Link,
    pub parent: String,
    /// Its place among the pictures of an album, when that is said.
    pub index: Option<i32>,
}

/// Reads what a message belongs to. It travels beside the message or beside
/// what one of its wrappers holds; what it quotes has nothing to say here.
pub fn association(message: &wa::Message) -> Option<Association> {
    let mut level = message;
    loop {
        if let Some(found) = said_beside(level) {
            return Some(found);
        }
        level = opened(level)?;
    }
}

fn said_beside(message: &wa::Message) -> Option<Association> {
    let said = message.message_context_info.as_option()?.message_association.as_option()?;
    let parent = said.parent_message_key.as_option()?.id.clone().filter(|id| !id.is_empty())?;
    let link = match said.association_type {
        Some(AssociationType::MEDIA_ALBUM) => Link::Album,
        Some(AssociationType::HD_VIDEO_DUAL_UPLOAD | AssociationType::HD_IMAGE_DUAL_UPLOAD) => {
            Link::Copy(MediaQuality::Hd)
        }
        Some(AssociationType::ORIGINAL_VIDEO_DUAL_UPLOAD | AssociationType::ORIGINAL_IMAGE_DUAL_UPLOAD) => {
            Link::Copy(MediaQuality::Original)
        }
        Some(
            AssociationType::HEVC_VIDEO_DUAL_UPLOAD
            | AssociationType::AV1_VIDEO_DUAL_UPLOAD
            | AssociationType::STREAMED_HD_VIDEO_DUAL_UPLOAD,
        ) => Link::OtherCodec,
        Some(AssociationType::MOTION_PHOTO) => Link::Motion,
        Some(AssociationType::EVENT_COVER_IMAGE) => Link::EventCover,
        Some(AssociationType::MEDIA_POLL | AssociationType::POLL_ADD_OPTION) => Link::PollOption,
        // A number this version has no name for reads as none.
        _ => Link::Hidden,
    };
    Some(Association { link, parent, index: said.message_index })
}

/// The message inside a wrapper, or inside an edit.
fn opened(message: &wa::Message) -> Option<&wa::Message> {
    macro_rules! wrappers {
        ($($field:ident),*) => {
            [$(message.$field.as_option().and_then(|w| w.message.as_option())),*]
        };
    }
    wrappers!(
        device_sent_message,
        ephemeral_message,
        view_once_message,
        view_once_message_v2,
        view_once_message_v2_extension,
        document_with_caption_message,
        group_mentioned_message,
        bot_invoke_message,
        associated_child_message,
        poll_creation_option_image_message,
        event_cover_image,
        group_status_message,
        group_status_message_v2,
        group_status_mention_message,
        status_add_yours,
        status_mention_message,
        question_message,
        question_reply_message,
        spoiler_message,
        lottie_sticker_message,
        audio_sticker_message,
        limit_sharing_message,
        newsletter_admin_profile_message,
        newsletter_admin_profile_message_v2,
        poll_creation_message_v4,
        bot_forwarded_message,
        edited_message
    )
    .into_iter()
    .flatten()
    .next()
    .or_else(|| message.protocol_message.as_option()?.edited_message.as_option())
}

/// The mark two uploads of one picture or film carry: which of them this is.
pub fn pairing(message: &wa::Message) -> Option<PairedMediaType> {
    message.context_info()?.paired_media_type.filter(|t| *t != PairedMediaType::NOT_PAIRED_MEDIA)
}

/// The mark the other upload has when this one is the better of the two.
pub fn pair_of(child: PairedMediaType) -> Option<PairedMediaType> {
    match child {
        PairedMediaType::HD_IMAGE_CHILD => Some(PairedMediaType::SD_IMAGE_PARENT),
        PairedMediaType::HD_VIDEO_CHILD => Some(PairedMediaType::SD_VIDEO_PARENT),
        _ => None,
    }
}

/// Whether a message is the header of an album, which only names the pictures
/// that follow.
pub fn is_album(message: &wa::Message) -> bool {
    message.get_base_message().album_message.is_set()
}

/// What an incoming protobuf message asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Show(Box<Body>),
    Edit { target: String, body: Box<Body> },
    Revoke { target: String },
    React { target: String, emoji: String },
    /// New disappearing-message timer, in seconds.
    Timer { seconds: u32 },
    /// Pins a message for so many seconds, or with none takes the pin off.
    Pin { target: String, seconds: Option<u32> },
    /// Keeps a message that would disappear, or stops keeping it.
    Keep { target: String, kept: bool },
    /// A vote in the poll of that message.
    Vote { target: String },
    /// What the sender is called in the group from now on, empty for nothing.
    Label { text: String },
    /// Key exchanges and other traffic with nothing to show.
    Ignore,
}

pub fn action(message: &wa::Message) -> Action {
    let base = message.get_base_message();
    if let Some(p) = base.protocol_message.as_option() {
        let target = p.key.as_option().and_then(|k| k.id.clone());
        return match (p.r#type, target) {
            (Some(ProtocolType::REVOKE), Some(target)) => Action::Revoke { target },
            (Some(ProtocolType::MESSAGE_EDIT), Some(target)) => match p.edited_message.as_option().and_then(body) {
                Some(mut body) => match association(message) {
                    // The words of a copy are those of the message it copies,
                    // which keeps a file of its own.
                    Some(Association { link: Link::Copy(_) | Link::OtherCodec, parent, .. }) => {
                        body.proto = None;
                        Action::Edit { target: parent, body: Box::new(body) }
                    }
                    Some(Association { link, .. }) if link != Link::Album => Action::Ignore,
                    _ => Action::Edit { target, body: Box::new(body) },
                },
                None => Action::Ignore,
            },
            (Some(ProtocolType::EPHEMERAL_SETTING), _) => {
                Action::Timer { seconds: p.ephemeral_expiration.unwrap_or(0) }
            }
            (Some(ProtocolType::GROUP_MEMBER_LABEL_CHANGE), _) => {
                Action::Label { text: p.member_label.as_option().and_then(|l| l.label.clone()).unwrap_or_default() }
            }
            _ => Action::Ignore,
        };
    }
    if let Some(r) = base.reaction_message.as_option() {
        return match r.key.as_option().and_then(|k| k.id.clone()) {
            Some(target) => Action::React { target, emoji: r.text.clone().unwrap_or_default() },
            None => Action::Ignore,
        };
    }
    if let Some(p) = base.pin_in_chat_message.as_option() {
        let seconds = message.message_context_info.as_option().or(base.message_context_info.as_option());
        let seconds = seconds.and_then(|c| c.message_add_on_duration_in_secs).unwrap_or(PIN_LASTS);
        return match (p.key.as_option().and_then(|k| k.id.clone()), p.r#type) {
            (Some(target), Some(PinType::PIN_FOR_ALL)) => Action::Pin { target, seconds: Some(seconds) },
            (Some(target), Some(PinType::UNPIN_FOR_ALL)) => Action::Pin { target, seconds: None },
            _ => Action::Ignore,
        };
    }
    if let Some(k) = base.keep_in_chat_message.as_option() {
        return match (k.key.as_option().and_then(|k| k.id.clone()), k.keep_type) {
            (Some(target), Some(KeepType::KEEP_FOR_ALL)) => Action::Keep { target, kept: true },
            (Some(target), Some(KeepType::UNDO_KEEP_FOR_ALL)) => Action::Keep { target, kept: false },
            _ => Action::Ignore,
        };
    }
    if let Some(v) = base.poll_update_message.as_option() {
        return match v.poll_creation_message_key.as_option().and_then(|k| k.id.clone()) {
            Some(target) => Action::Vote { target },
            None => Action::Ignore,
        };
    }
    match body(message) {
        Some(body) => Action::Show(Box::new(body)),
        None => Action::Ignore,
    }
}

/// Whether a picture or film of this size counts as HD without a second copy.
fn quality(kind: MediaKind, width: Option<u32>, height: Option<u32>) -> MediaQuality {
    let (Some(w), Some(h)) = (width, height) else { return MediaQuality::Standard };
    let (short, long) = (w.min(h), w.max(h));
    let hd = match kind {
        MediaKind::Image => long >= 2560,
        MediaKind::Video => short >= 720 || (long > 864 && short >= 480),
        _ => false,
    };
    if hd { MediaQuality::Hd } else { MediaQuality::Standard }
}

/// The visible part of a message, or `None` when it has none.
fn body(message: &wa::Message) -> Option<Body> {
    // View-once media is withheld from linked devices or meant to be seen on
    // the phone only; keeping a copy would defeat the sender's choice.
    if message.is_view_once() {
        let content = unsupported("View-once message, open it on your phone");
        return Some(Body { no_forward: true, ..content.into() });
    }
    let base = message.get_base_message();
    let mut thumbnail = None;
    let mut content = None;

    if let Some(text) = message.text_content() {
        content = Some(Content::Text { body: text.to_string() });
    } else if let Some(m) = base.image_message.as_option() {
        thumbnail = m.jpeg_thumbnail.as_deref().map(<[u8]>::to_vec);
        content = Some(Content::Media(Media {
            size: m.file_length,
            caption: text(&m.caption),
            width: m.width,
            height: m.height,
            quality: quality(MediaKind::Image, m.width, m.height),
            ..media(MediaKind::Image, m.mimetype.as_deref(), "image/jpeg")
        }));
    } else if let Some(m) = base.video_message.as_option().or(base.ptv_message.as_option()) {
        thumbnail = m.jpeg_thumbnail.as_deref().map(<[u8]>::to_vec);
        content = Some(Content::Media(Media {
            size: m.file_length,
            caption: text(&m.caption),
            duration_ms: m.seconds.map(|s| u64::from(s) * 1000),
            width: m.width,
            height: m.height,
            quality: quality(MediaKind::Video, m.width, m.height),
            ..media(MediaKind::Video, m.mimetype.as_deref(), "video/mp4")
        }));
    } else if let Some(m) = base.audio_message.as_option() {
        let voice = m.ptt == Some(true);
        content = Some(Content::Media(Media {
            size: m.file_length,
            duration_ms: m.seconds.map(|s| u64::from(s) * 1000),
            waveform: if voice { waveform(m.waveform.as_deref().unwrap_or_default()) } else { Vec::new() },
            ..media(if voice { MediaKind::Voice } else { MediaKind::Audio }, m.mimetype.as_deref(), "audio/ogg")
        }));
    } else if let Some(m) = base.document_message.as_option() {
        thumbnail = m.jpeg_thumbnail.as_deref().map(<[u8]>::to_vec);
        content = Some(Content::Media(Media {
            size: m.file_length,
            caption: text(&m.caption),
            file_name: text(&m.file_name).or_else(|| text(&m.title)),
            ..media(MediaKind::File, m.mimetype.as_deref(), "application/octet-stream")
        }));
    } else if let Some(m) = base.sticker_message.as_option() {
        // Zipped animations are not pictures, even when labelled as one.
        let mime = if m.is_lottie == Some(true) { Some(LOTTIE) } else { m.mimetype.as_deref() };
        content = Some(Content::Media(Media {
            size: m.file_length,
            width: m.width,
            height: m.height,
            ..media(MediaKind::Sticker, mime, "image/webp")
        }));
    } else if let Some(c) = base.call_log_messsage.as_option() {
        use wa::message::call_log_message::CallOutcome;
        content = Some(Content::Call {
            video: c.is_video == Some(true),
            missed: matches!(
                c.call_outcome,
                Some(CallOutcome::MISSED | CallOutcome::SILENCED_BY_DND | CallOutcome::SILENCED_UNKNOWN_CALLER)
            ),
            duration_ms: c.duration_secs.filter(|s| *s > 0).map(|s| s as u64 * 1000),
            result: None,
        });
    }

    let content = content.or_else(|| other(base))?;
    let context = message.context_info();
    let kind = kind(base);
    let no_forward = matches!(kind, "poll" | "event" | "invite" | "call" | "buttons")
        || base.live_location_message.is_set()
        || base.secret_encrypted_message.is_set();
    Some(Body {
        content,
        reply_to: context.and_then(|c| c.stanza_id.clone()).filter(|id| !id.is_empty()),
        quote: context.and_then(Quote::of),
        mentions: context.map(|c| c.mentioned_jid.clone()).unwrap_or_default(),
        groups: context.map(|c| c.group_mentions.iter().filter_map(group).collect()).unwrap_or_default(),
        label: context.and_then(|c| c.member_label.as_option()).map(|l| l.label.clone().unwrap_or_default()),
        thumbnail: thumbnail.filter(|t| !t.is_empty()),
        proto: Some(encode_kept(base)),
        kind,
        all: context.and_then(|c| c.non_jid_mentions).is_some_and(|n| n > 0),
        no_forward,
    })
}

fn group(mention: &wa::GroupMention) -> Option<(String, String)> {
    Some((mention.group_jid.clone()?, mention.group_subject.clone().unwrap_or_default()))
}

/// A word for what a message is, for the side store.
fn kind(base: &wa::Message) -> &'static str {
    let polls = [
        &base.poll_creation_message,
        &base.poll_creation_message_v2,
        &base.poll_creation_message_v3,
        &base.poll_creation_message_v5,
    ];
    let kinds = [
        (base.text_content().is_some(), "text"),
        (
            base.image_message.is_set()
                || base.video_message.is_set()
                || base.ptv_message.is_set()
                || base.audio_message.is_set()
                || base.document_message.is_set()
                || base.sticker_message.is_set(),
            "media",
        ),
        (polls.iter().any(|p| p.is_set()), "poll"),
        (base.event_message.is_set(), "event"),
        (base.location_message.is_set() || base.live_location_message.is_set(), "location"),
        (base.contact_message.is_set() || base.contacts_array_message.is_set(), "contact"),
        (base.sticker_pack_message.is_set(), "pack"),
        (base.group_invite_message.is_set() || base.newsletter_admin_invite_message.is_set(), "invite"),
        (base.call_log_messsage.is_set(), "call"),
        (
            base.template_message.is_set()
                || base.buttons_message.is_set()
                || base.list_message.is_set()
                || base.interactive_message.is_set(),
            "buttons",
        ),
        (base.product_message.is_set() || base.order_message.is_set(), "product"),
    ];
    kinds.into_iter().find(|(set, _)| *set).map_or("other", |(_, kind)| kind)
}

/// What votes, answers and comments on a message are encrypted with. It
/// travels beside the message, in the outermost of its wrappers.
pub fn secret(message: &wa::Message) -> Option<[u8; 32]> {
    let of = |m: &wa::Message| as_secret(m.message_context_info.as_option()?.message_secret.as_deref());
    of(message).or_else(|| of(message.get_base_message()))
}

pub fn as_secret(bytes: Option<&[u8]>) -> Option<[u8; 32]> {
    bytes?.try_into().ok()
}

/// Messages shown as a description, and those with nothing to show.
fn other(base: &wa::Message) -> Option<Content> {
    if let Some(l) = base.location_message.as_option() {
        let place = text(&l.name).or_else(|| text(&l.address));
        // A geo link is something the user can open; the map preview is not needed.
        return match (l.degrees_latitude, l.degrees_longitude) {
            (Some(lat), Some(lon)) => {
                let link = format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=17/{lat:.6}/{lon:.6}");
                Some(Content::Text { body: format!("📍 {}\n{link}", place.as_deref().unwrap_or("Location")) })
            }
            _ => Some(unsupported("Location")),
        };
    }
    if let Some(c) = base.contact_message.as_option() {
        return Some(Content::Text { body: contact_card(c.display_name.as_deref(), c.vcard.as_deref()) });
    }
    if let Some(c) = base.contacts_array_message.as_option() {
        let cards: Vec<String> =
            c.contacts.iter().map(|c| contact_card(c.display_name.as_deref(), c.vcard.as_deref())).collect();
        return Some(if cards.is_empty() { unsupported("Contacts") } else { Content::Text { body: cards.join("\n") } });
    }
    let poll = [
        &base.poll_creation_message,
        &base.poll_creation_message_v2,
        &base.poll_creation_message_v3,
        &base.poll_creation_message_v5,
    ]
    .into_iter()
    .find_map(|p| p.as_option());
    if let Some(p) = poll {
        return Some(unsupported(&format!("Poll: {}", p.name.as_deref().unwrap_or("untitled"))));
    }
    if let Some(p) = base.sticker_pack_message.as_option() {
        return Some(unsupported(&format!("Sticker pack: {}", p.name.as_deref().unwrap_or("untitled"))));
    }
    let known = [
        (base.live_location_message.is_set(), "Live location"),
        (base.group_invite_message.is_set(), "Group invitation"),
        (base.event_message.is_set(), "Event"),
        (base.product_message.is_set(), "Product"),
        (base.order_message.is_set(), "Order"),
        (base.template_message.is_set(), "Business message"),
        (base.buttons_message.is_set(), "Business message"),
        (base.list_message.is_set(), "Business message"),
        (base.interactive_message.is_set(), "Business message"),
        (base.send_payment_message.is_set(), "Payment"),
        (base.request_payment_message.is_set(), "Payment request"),
        (base.scheduled_call_creation_message.is_set(), "Scheduled call"),
        (base.newsletter_admin_invite_message.is_set(), "Channel invitation"),
        (base.secret_encrypted_message.is_set(), "Encrypted message, open it on your phone"),
    ];
    // Everything else (votes, pins, album headers, key material) has no line
    // of its own in the official clients either.
    known.into_iter().find(|(set, _)| *set).map(|(_, what)| unsupported(what))
}

impl From<Content> for Body {
    fn from(content: Content) -> Self {
        let no_forward = matches!(content, Content::Unsupported { .. } | Content::Call { .. });
        Body {
            content,
            reply_to: None,
            quote: None,
            mentions: Vec::new(),
            groups: Vec::new(),
            label: None,
            thumbnail: None,
            proto: None,
            kind: "other",
            all: false,
            no_forward,
        }
    }
}

fn unsupported(description: &str) -> Content {
    Content::Unsupported { description: description.to_string() }
}

fn text(s: &Option<String>) -> Option<String> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn media(kind: MediaKind, mime: Option<&str>, default: &str) -> Media {
    // Parameters such as `; codecs=opus` are of no use to the UI.
    let mime = mime.and_then(|m| m.split(';').next()).map(str::trim).filter(|m| !m.is_empty()).unwrap_or(default);
    Media {
        kind,
        mime: mime.to_string(),
        file_name: None,
        size: None,
        caption: None,
        duration_ms: None,
        width: None,
        height: None,
        waveform: Vec::new(),
        path: None,
        thumbnail: None,
        ..Default::default()
    }
}

fn contact_card(name: Option<&str>, vcard: Option<&str>) -> String {
    let phones: Vec<&str> = vcard
        .unwrap_or_default()
        .lines()
        .filter(|l| {
            let key = l.split(':').next().unwrap_or_default().to_ascii_uppercase();
            key.split(';').next().is_some_and(|k| k == "TEL" || k.ends_with(".TEL"))
        })
        .filter_map(|l| l.split_once(':').map(|(_, v)| v.trim()))
        .filter(|v| !v.is_empty())
        .collect();
    let name = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Contact");
    if phones.is_empty() { format!("👤 {name}") } else { format!("👤 {name}: {}", phones.join(", ")) }
}

/// Encodes what is needed to download, quote, answer or resend a message. A
/// file goes without its inline picture and what it replied to, except for the
/// mark that it was sent twice, and any other message without a quoted one
/// that is too large.
pub fn encode_kept(base: &wa::Message) -> Vec<u8> {
    let mut m = base.clone();
    macro_rules! slim {
        ($($field:ident),*) => {$(
            if let Some(x) = m.$field.as_option_mut() {
                x.jpeg_thumbnail = None;
                x.context_info = match x.context_info.as_option().and_then(|c| c.paired_media_type) {
                    Some(mark) if mark != PairedMediaType::NOT_PAIRED_MEDIA => {
                        let mut kept = wa::ContextInfo::default();
                        kept.paired_media_type = Some(mark);
                        MessageField::some(kept)
                    }
                    _ => MessageField::none(),
                };
            }
        )*};
    }
    slim!(image_message, video_message, ptv_message, document_message);
    if let Some(x) = m.audio_message.as_option_mut() {
        x.context_info = MessageField::none();
    }
    if let Some(x) = m.sticker_message.as_option_mut() {
        x.png_thumbnail = None;
        x.context_info = MessageField::none();
    }
    if let Some(x) = m.sticker_pack_message.as_option_mut() {
        x.context_info = MessageField::none();
    }
    let quotes_much = |c: &&wa::ContextInfo| {
        c.quoted_message.as_option().is_some_and(|q| codec::message_to_vec(q).len() > MAX_QUOTED)
    };
    if let Some(mut context) = m.context_info().filter(quotes_much).cloned() {
        context.quoted_message = MessageField::none();
        m.set_context_info(context);
    }
    m.message_context_info = MessageField::none();
    codec::message_to_vec(&m)
}

/// Puts other words under a file.
pub fn set_caption(message: &mut wa::Message, caption: Option<String>) {
    if let Some(m) = message.image_message.as_option_mut() {
        m.caption = caption;
    } else if let Some(m) = message.video_message.as_option_mut() {
        m.caption = caption;
    } else if let Some(m) = message.document_message.as_option_mut() {
        m.caption = caption;
    }
}

/// Fits a waveform to the model: at most 64 samples from 0 to 100.
pub fn waveform(samples: &[u8]) -> Vec<u8> {
    if samples.len() <= WAVEFORM_SAMPLES {
        return samples.iter().map(|s| (*s).min(100)).collect();
    }
    (0..WAVEFORM_SAMPLES)
        .map(|i| {
            let from = i * samples.len() / WAVEFORM_SAMPLES;
            let to = ((i + 1) * samples.len() / WAVEFORM_SAMPLES).max(from + 1);
            samples[from..to].iter().copied().max().unwrap_or(0).min(100)
        })
        .collect()
}

pub fn status(s: Option<Status>) -> Delivery {
    match s {
        Some(Status::ERROR) => Delivery::Failed,
        Some(Status::PENDING) => Delivery::Pending,
        Some(Status::DELIVERY_ACK) => Delivery::Delivered,
        Some(Status::READ | Status::PLAYED) => Delivery::Read,
        _ => Delivery::Sent,
    }
}

/// Text of a service line kept in history. `who` is the person who acted and
/// `params` what the stub carries, with addresses already turned into names.
pub fn stub_notice(stub: StubType, who: &str, params: &[String]) -> Option<Content> {
    let people = params.join(", ");
    let first = params.first().map(String::as_str).unwrap_or_default();
    let body = match stub {
        StubType::GROUP_CREATE => format!("{who} created the group"),
        StubType::GROUP_CHANGE_SUBJECT => format!("{who} renamed the group to “{first}”"),
        StubType::GROUP_CHANGE_ICON => format!("{who} changed the group picture"),
        StubType::GROUP_CHANGE_DESCRIPTION => format!("{who} changed the group description"),
        StubType::GROUP_PARTICIPANT_ADD
        | StubType::GROUP_PARTICIPANT_INVITE
        | StubType::GROUP_PARTICIPANT_ADD_REQUEST_JOIN => joined(who, &people),
        StubType::GROUP_PARTICIPANT_REMOVE => format!("{who} removed {people}"),
        StubType::GROUP_PARTICIPANT_LEAVE => format!("{} left", if people.is_empty() { who } else { &people }),
        StubType::GROUP_PARTICIPANT_PROMOTE => format!("{people} is now an admin"),
        StubType::GROUP_PARTICIPANT_DEMOTE => format!("{people} is no longer an admin"),
        StubType::CALL_MISSED_VOICE | StubType::CALL_MISSED_GROUP_VOICE => {
            return Some(Content::Call { video: false, missed: true, duration_ms: None, result: None });
        }
        StubType::CALL_MISSED_VIDEO | StubType::CALL_MISSED_GROUP_VIDEO => {
            return Some(Content::Call { video: true, missed: true, duration_ms: None, result: None });
        }
        _ => return None,
    };
    Some(Content::Notice { body })
}

/// "X joined" when someone came in alone, "Y added X" otherwise.
pub fn joined(who: &str, people: &str) -> String {
    if people.is_empty() || people == who { format!("{who} joined") } else { format!("{who} added {people}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::waproto::whatsapp::message as pb;

    fn shown(m: &wa::Message) -> Body {
        match action(m) {
            Action::Show(b) => *b,
            other => panic!("expected a visible message, got {other:?}"),
        }
    }

    fn key(id: &str) -> MessageField<wa::MessageKey> {
        let mut k = wa::MessageKey::default();
        k.id = Some(id.into());
        MessageField::some(k)
    }

    #[test]
    fn plain_and_quoted_text() {
        assert_eq!(shown(&wa::Message::text("hi")).content, Content::Text { body: "hi".into() });
        let mut c = wa::ContextInfo::default();
        c.stanza_id = Some("ABC".into());
        c.mentioned_jid = vec!["99887766@lid".into()];
        let b = shown(&wa::Message::text_with_context("hi @99887766", c));
        assert_eq!(b.reply_to.as_deref(), Some("ABC"));
        assert_eq!(b.mentions, ["99887766@lid"]);
        // It says what it answers, but not what that was.
        assert_eq!(b.quote, Some(Quote { sender: None, chat: None, body: None }));
    }

    #[test]
    fn kept_proto_decodes() {
        let quoting = |size: usize| {
            let mut c = wa::ContextInfo::default();
            c.stanza_id = Some("ABC".into());
            c.quoted_message = MessageField::some(wa::Message::text("x".repeat(size)));
            let mut m = wa::Message::text_with_context("yes", c);
            let mut beside = wa::MessageContextInfo::default();
            beside.message_secret = Some(vec![7; 32]);
            m.message_context_info = MessageField::some(beside);
            m
        };
        let kept = |m: &wa::Message| codec::message_decode(&shown(m).proto.unwrap()).unwrap();
        let short = kept(&quoting(100));
        assert_eq!(short.text_content(), Some("yes"));
        let quoted = |m: &wa::Message| {
            let c = m.context_info().unwrap();
            (c.stanza_id.clone(), c.quoted_message.as_option().is_some())
        };
        assert_eq!(quoted(&short), (Some("ABC".into()), true));
        // What travels beside the message has a place of its own.
        assert!(!short.message_context_info.is_set());
        // Only the id is left of something this large.
        assert_eq!(quoted(&kept(&quoting(70 * 1024))), (Some("ABC".into()), false));

        let mut p = pb::PollCreationMessage::default();
        p.name = Some("Lunch?".into());
        p.enc_key = Some(vec![9; 32]);
        let mut m = wa::Message::default();
        m.poll_creation_message_v3 = MessageField::some(p);
        let poll = kept(&m);
        assert_eq!(poll.poll_creation_message_v3.as_option().unwrap().enc_key.as_deref(), Some(&[9u8; 32][..]));
        assert_eq!((shown(&m).kind, shown(&quoting(1)).kind), ("poll", "text"));

        // A view-once file is for the phone alone.
        let mut i = pb::ImageMessage::default();
        i.view_once = Some(true);
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(i);
        assert!(shown(&m).proto.is_none());
    }

    #[test]
    fn the_secret_is_read_from_the_envelope() {
        let with = |mut m: wa::Message, fill: u8| {
            let mut c = wa::MessageContextInfo::default();
            c.message_secret = Some(vec![fill; 32]);
            m.message_context_info = MessageField::some(c);
            m
        };
        let mut w = pb::FutureProofMessage::default();
        w.message = MessageField::some(with(wa::Message::text("hi"), 2));
        let mut wrapped = wa::Message::default();
        wrapped.ephemeral_message = MessageField::some(w);
        assert_eq!(secret(&wrapped), Some([2; 32]));
        assert_eq!(secret(&with(wrapped, 1)), Some([1; 32]));
        assert_eq!(secret(&wa::Message::text("hi")), None);
        assert_eq!(as_secret(Some(&[1; 31])), None);
    }

    #[test]
    fn image_keeps_keys_but_not_the_preview() {
        let mut i = pb::ImageMessage::default();
        i.caption = Some("sea".into());
        i.mimetype = Some("image/png".into());
        i.width = Some(640);
        i.height = Some(480);
        i.media_key = Some(vec![7; 32].into());
        i.jpeg_thumbnail = Some(vec![1, 2, 3].into());
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(i);
        let b = shown(&m);
        assert_eq!(b.thumbnail.as_deref(), Some(&[1u8, 2, 3][..]));
        let Content::Media(media) = &b.content else { panic!() };
        assert_eq!((media.kind, media.width, media.caption.as_deref()), (MediaKind::Image, Some(640), Some("sea")));
        let back = codec::message_decode(&b.proto.unwrap()).unwrap();
        let image = back.image_message.as_option().unwrap();
        assert!(image.jpeg_thumbnail.is_none());
        assert_eq!(image.media_key.as_deref(), Some(&[7u8; 32][..]));
    }

    #[test]
    fn voice_note() {
        let mut a = pb::AudioMessage::default();
        a.ptt = Some(true);
        a.seconds = Some(3);
        a.mimetype = Some("audio/ogg; codecs=opus".into());
        a.waveform = Some(vec![0, 50, 200].into());
        let mut m = wa::Message::default();
        m.audio_message = MessageField::some(a);
        let b = shown(&m);
        let Content::Media(media) = &b.content else { panic!() };
        assert_eq!(media.kind, MediaKind::Voice);
        assert_eq!(media.mime, "audio/ogg");
        assert_eq!(media.duration_ms, Some(3000));
        assert_eq!(media.waveform, [0, 50, 100]);
        assert_eq!(b.content.preview(), "🎤");
    }

    #[test]
    fn stickers_also_inside_wrappers() {
        let sticker = |lottie: bool| {
            let mut s = pb::StickerMessage::default();
            s.is_lottie = Some(lottie);
            s.media_key = Some(vec![7; 32].into());
            s.png_thumbnail = Some(vec![1].into());
            let mut c = wa::ContextInfo::default();
            c.stanza_id = Some("ABC".into());
            s.context_info = MessageField::some(c);
            let mut m = wa::Message::default();
            m.sticker_message = MessageField::some(s);
            m
        };
        let wrap = |m: wa::Message| {
            let mut w = pb::FutureProofMessage::default();
            w.message = MessageField::some(m);
            MessageField::some(w)
        };
        let mut lottie = wa::Message::default();
        lottie.lottie_sticker_message = wrap(sticker(true));
        let mut audio = wa::Message::default();
        audio.audio_sticker_message = wrap(sticker(false));
        for (m, mime) in [(sticker(false), "image/webp"), (audio, "image/webp"), (lottie, "application/was")] {
            let b = shown(&m);
            let Content::Media(media) = &b.content else { panic!() };
            assert_eq!((media.kind, media.mime.as_str(), b.reply_to.as_deref()), (MediaKind::Sticker, mime, Some("ABC")));
            let kept = codec::message_decode(&b.proto.unwrap()).unwrap();
            let kept = kept.sticker_message.as_option().unwrap();
            assert!(kept.media_key.is_some() && kept.png_thumbnail.is_none() && !kept.context_info.is_set());
        }
    }

    #[test]
    fn long_waveforms_keep_their_peaks() {
        let mut w = vec![10u8; 640];
        w[325] = 90;
        let got = waveform(&w);
        assert_eq!(got.len(), 64);
        assert_eq!(got[32], 90);
        assert_eq!(got.iter().filter(|s| **s == 10).count(), 63);
        assert_eq!(waveform(&[5; 65]).len(), 64);
    }

    #[test]
    fn revoke_edit_and_reaction() {
        let mut p = pb::ProtocolMessage::default();
        p.key = key("X1");
        p.r#type = Some(ProtocolType::REVOKE);
        let mut m = wa::Message::default();
        m.protocol_message = MessageField::some(p);
        assert_eq!(action(&m), Action::Revoke { target: "X1".into() });

        let mut p = pb::ProtocolMessage::default();
        p.key = key("X2");
        p.r#type = Some(ProtocolType::MESSAGE_EDIT);
        p.edited_message = MessageField::some(wa::Message::text("fixed"));
        let mut m = wa::Message::default();
        m.protocol_message = MessageField::some(p);
        let Action::Edit { target, body } = action(&m) else { panic!() };
        assert_eq!((target.as_str(), body.content), ("X2", Content::Text { body: "fixed".into() }));

        let mut r = pb::ReactionMessage::default();
        r.key = key("X3");
        r.text = Some("👍".into());
        let mut m = wa::Message::default();
        m.reaction_message = MessageField::some(r);
        assert_eq!(action(&m), Action::React { target: "X3".into(), emoji: "👍".into() });
    }

    fn beside(mut m: wa::Message, kind: Option<AssociationType>, parent: Option<&str>) -> wa::Message {
        let mut a = wa::MessageAssociation::default();
        a.association_type = kind;
        if let Some(parent) = parent {
            a.parent_message_key = key(parent);
        }
        let mut c = wa::MessageContextInfo::default();
        c.message_association = MessageField::some(a);
        m.message_context_info = MessageField::some(c);
        m
    }

    fn photo(width: u32, height: u32) -> wa::Message {
        let mut i = pb::ImageMessage::default();
        i.width = Some(width);
        i.height = Some(height);
        let mut m = wa::Message::default();
        m.image_message = MessageField::some(i);
        m
    }

    #[test]
    fn every_association_has_its_link() {
        use AssociationType as A;
        for (kind, link) in [
            (A::MEDIA_ALBUM, Link::Album),
            (A::HD_VIDEO_DUAL_UPLOAD, Link::Copy(MediaQuality::Hd)),
            (A::HD_IMAGE_DUAL_UPLOAD, Link::Copy(MediaQuality::Hd)),
            (A::ORIGINAL_VIDEO_DUAL_UPLOAD, Link::Copy(MediaQuality::Original)),
            (A::ORIGINAL_IMAGE_DUAL_UPLOAD, Link::Copy(MediaQuality::Original)),
            (A::HEVC_VIDEO_DUAL_UPLOAD, Link::OtherCodec),
            (A::AV1_VIDEO_DUAL_UPLOAD, Link::OtherCodec),
            (A::STREAMED_HD_VIDEO_DUAL_UPLOAD, Link::OtherCodec),
            (A::MOTION_PHOTO, Link::Motion),
            (A::EVENT_COVER_IMAGE, Link::EventCover),
            (A::MEDIA_POLL, Link::PollOption),
            (A::POLL_ADD_OPTION, Link::PollOption),
            (A::STICKER_ANNOTATION, Link::Hidden),
            (A::STATUS_EXTERNAL_RESHARE, Link::Hidden),
        ] {
            let found = association(&beside(photo(1, 1), Some(kind), Some("P"))).unwrap();
            assert_eq!((found.link, found.parent.as_str()), (link, "P"), "{kind:?}");
            assert_eq!(Link::of(link.code()), link);
        }
        // One that does not say of what is a message like any other.
        assert_eq!(association(&beside(photo(1, 1), Some(A::HD_IMAGE_DUAL_UPLOAD), None)), None);
        assert_eq!(association(&beside(photo(1, 1), Some(A::HD_IMAGE_DUAL_UPLOAD), Some(""))), None);
        assert_eq!(association(&photo(1, 1)), None);
    }

    #[test]
    fn unknown_association_is_hidden() {
        // Number 25, as it would come: beside the message, in field 1 of field 13.
        let mut known = codec::message_to_vec(&beside(photo(1, 1), Some(AssociationType::MEDIA_ALBUM), Some("P")));
        let at = known.windows(2).rposition(|w| w == [8, 1]).unwrap();
        known[at + 1] = 25;
        let found = association(&codec::message_decode(&known).unwrap()).unwrap();
        assert_eq!((found.link, found.parent.as_str()), (Link::Hidden, "P"));
    }

    #[test]
    fn associations_inside_wrappers_and_edits() {
        let copy = || beside(photo(1, 1), Some(AssociationType::HD_IMAGE_DUAL_UPLOAD), Some("P"));
        let wrap = |m: wa::Message| {
            let mut w = pb::FutureProofMessage::default();
            w.message = MessageField::some(m);
            MessageField::some(w)
        };
        let mut child = wa::Message::default();
        child.associated_child_message = wrap(copy());
        let mut ephemeral = wa::Message::default();
        ephemeral.ephemeral_message = wrap(child.clone());
        for m in [&child, &ephemeral] {
            assert_eq!(association(m).unwrap().link, Link::Copy(MediaQuality::Hd));
        }
        // An edit that a copy carries is one of the message it copies.
        let edit = |edited: wa::Message| {
            let mut p = pb::ProtocolMessage::default();
            p.key = key("C");
            p.r#type = Some(ProtocolType::MESSAGE_EDIT);
            p.edited_message = MessageField::some(edited);
            let mut m = wa::Message::default();
            m.protocol_message = MessageField::some(p);
            m
        };
        let Action::Edit { target, body } = action(&edit(copy())) else { panic!() };
        assert_eq!((target.as_str(), body.proto), ("P", None));
        let film = beside(photo(1, 1), Some(AssociationType::MOTION_PHOTO), Some("P"));
        assert_eq!(action(&edit(film)), Action::Ignore);
        let Action::Edit { target, .. } = action(&edit(photo(1, 1))) else { panic!() };
        assert_eq!(target, "C");
    }

    #[test]
    fn quoted_associations_are_ignored() {
        let mut c = wa::ContextInfo::default();
        c.stanza_id = Some("ABC".into());
        c.quoted_message =
            MessageField::some(beside(photo(1, 1), Some(AssociationType::HD_IMAGE_DUAL_UPLOAD), Some("P")));
        assert_eq!(association(&wa::Message::text_with_context("nice", c)), None);
    }

    #[test]
    fn large_files_are_hd_by_themselves() {
        let of = |kind, w, h| quality(kind, Some(w), Some(h));
        assert_eq!(of(MediaKind::Image, 1600, 1200), MediaQuality::Standard);
        assert_eq!(of(MediaKind::Image, 1920, 2560), MediaQuality::Hd);
        assert_eq!(of(MediaKind::Video, 848, 480), MediaQuality::Standard);
        assert_eq!(of(MediaKind::Video, 480, 865), MediaQuality::Hd);
        assert_eq!(of(MediaKind::Video, 720, 720), MediaQuality::Hd);
        assert_eq!(quality(MediaKind::Image, None, Some(9000)), MediaQuality::Standard);
        let Content::Media(m) = shown(&photo(4000, 3000)).content else { panic!() };
        assert_eq!(m.quality, MediaQuality::Hd);
    }

    #[test]
    fn a_file_keeps_the_mark_of_its_pair() {
        let mut m = photo(1, 1);
        let mut c = wa::ContextInfo::default();
        c.stanza_id = Some("ABC".into());
        c.paired_media_type = Some(PairedMediaType::SD_IMAGE_PARENT);
        m.image_message.as_option_mut().unwrap().context_info = MessageField::some(c);
        let kept = codec::message_decode(&shown(&m).proto.unwrap()).unwrap();
        assert_eq!(pairing(&kept), Some(PairedMediaType::SD_IMAGE_PARENT));
        assert_eq!(kept.context_info().unwrap().stanza_id, None);
        assert_eq!(pair_of(PairedMediaType::HD_IMAGE_CHILD), pairing(&kept));
        assert_eq!(pairing(&photo(1, 1)), None);
    }

    #[test]
    fn pins_keeps_and_votes() {
        let mut p = pb::PinInChatMessage::default();
        p.key = key("X1");
        p.r#type = Some(PinType::PIN_FOR_ALL);
        let mut m = wa::Message::default();
        m.pin_in_chat_message = MessageField::some(p);
        assert_eq!(action(&m), Action::Pin { target: "X1".into(), seconds: Some(PIN_LASTS) });
        let mut c = wa::MessageContextInfo::default();
        c.message_add_on_duration_in_secs = Some(86_400);
        m.message_context_info = MessageField::some(c);
        assert_eq!(action(&m), Action::Pin { target: "X1".into(), seconds: Some(86_400) });
        m.pin_in_chat_message.as_option_mut().unwrap().r#type = Some(PinType::UNPIN_FOR_ALL);
        assert_eq!(action(&m), Action::Pin { target: "X1".into(), seconds: None });

        let mut k = pb::KeepInChatMessage::default();
        k.key = key("X2");
        k.keep_type = Some(KeepType::KEEP_FOR_ALL);
        let mut m = wa::Message::default();
        m.keep_in_chat_message = MessageField::some(k);
        assert_eq!(action(&m), Action::Keep { target: "X2".into(), kept: true });

        let mut v = pb::PollUpdateMessage::default();
        v.poll_creation_message_key = key("X3");
        let mut m = wa::Message::default();
        m.poll_update_message = MessageField::some(v);
        assert_eq!(action(&m), Action::Vote { target: "X3".into() });
    }

    #[test]
    fn silent_and_unsupported() {
        assert_eq!(action(&wa::Message::default()), Action::Ignore);
        let mut p = pb::PollCreationMessage::default();
        p.name = Some("Lunch?".into());
        let mut m = wa::Message::default();
        m.poll_creation_message_v3 = MessageField::some(p);
        assert_eq!(shown(&m).content, unsupported("Poll: Lunch?"));
    }

    #[test]
    fn kinds_that_cannot_be_forwarded() {
        /// A message with an empty one of the kind in it.
        macro_rules! of {
            ($field:ident) => {{
                let mut m = wa::Message::default();
                m.$field = MessageField::some(Default::default());
                m
            }};
        }
        let mut once = photo(640, 480);
        once.image_message.as_option_mut().unwrap().view_once = Some(true);
        let mut poll = pb::PollCreationMessage::default();
        poll.name = Some("Lunch?".into());
        let mut asked = wa::Message::default();
        asked.poll_creation_message_v3 = MessageField::some(poll);
        let kept = [
            ("view once", once),
            ("poll", asked),
            ("event", of!(event_message)),
            ("group invitation", of!(group_invite_message)),
            ("channel invitation", of!(newsletter_admin_invite_message)),
            ("live location", of!(live_location_message)),
            ("call", of!(call_log_messsage)),
            ("only on the phone", of!(secret_encrypted_message)),
            ("buttons", of!(buttons_message)),
            ("template", of!(template_message)),
            ("list", of!(list_message)),
        ];
        for (kind, m) in &kept {
            assert!(shown(m).no_forward, "{kind}");
        }
        let mut place = pb::LocationMessage::default();
        place.degrees_latitude = Some(40.4);
        let mut there = wa::Message::default();
        there.location_message = MessageField::some(place);
        let passed_on = [("text", wa::Message::text("hi")), ("photo", photo(640, 480)), ("location", there)];
        for (kind, m) in &passed_on {
            assert!(!shown(m).no_forward, "{kind}");
        }
    }

    #[test]
    fn contact_cards() {
        let v = "BEGIN:VCARD\nFN:Ana\nitem1.TEL;waid=34600:+34 600\nEMAIL:x@y\nEND:VCARD";
        assert_eq!(contact_card(Some("Ana"), Some(v)), "👤 Ana: +34 600");
        assert_eq!(contact_card(None, None), "👤 Contact");
    }

    #[test]
    fn stubs() {
        let p = |s: &str| vec![s.to_string()];
        let notice = |s: &str| Some(Content::Notice { body: s.into() });
        assert_eq!(stub_notice(StubType::GROUP_CHANGE_SUBJECT, "Ana", &p("Trip")), notice("Ana renamed the group to “Trip”"));
        assert_eq!(stub_notice(StubType::GROUP_PARTICIPANT_ADD, "Ana", &p("Luis")), notice("Ana added Luis"));
        assert_eq!(stub_notice(StubType::GROUP_PARTICIPANT_ADD, "Ana", &p("Ana")), notice("Ana joined"));
        assert_eq!(stub_notice(StubType::GROUP_PARTICIPANT_LEAVE, "Ana", &[]), notice("Ana left"));
        assert_eq!(stub_notice(StubType::E2E_ENCRYPTED, "Ana", &[]), None);
        assert_eq!(status(Some(Status::PLAYED)), Delivery::Read);
        assert_eq!(status(None), Delivery::Sent);
    }
}
