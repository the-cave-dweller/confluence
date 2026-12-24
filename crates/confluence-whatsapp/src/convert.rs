//! Protobuf messages to the daemon's model. Pure functions, no I/O.

use confluence_core::model::{Content, Delivery, Media, MediaKind};
use whatsapp_rust::prelude::*;
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type as ProtocolType;
use whatsapp_rust::waproto::whatsapp::web_message_info::{Status, StubType};

use crate::stickers::LOTTIE;

/// Most amplitude samples a voice note keeps.
pub const WAVEFORM_SAMPLES: usize = 64;
/// Largest quoted message kept inside the one that quotes it.
const MAX_QUOTED: usize = 64 * 1024;

/// A message as it should appear in a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub content: Content,
    pub reply_to: Option<String>,
    /// Addresses mentioned in the text, as the text spells them (`@<user>`).
    pub mentions: Vec<String>,
    /// JPEG preview shipped inside the message.
    pub thumbnail: Option<Vec<u8>>,
    /// Encoded message, as `encode_kept` leaves it, unless it is not to be
    /// kept.
    pub proto: Option<Vec<u8>>,
    /// What it is, as `kind` names it.
    pub kind: &'static str,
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
    /// Key exchanges, votes and other traffic with nothing to show.
    Ignore,
}

pub fn action(message: &wa::Message) -> Action {
    let base = message.get_base_message();
    if let Some(p) = base.protocol_message.as_option() {
        let target = p.key.as_option().and_then(|k| k.id.clone());
        return match (p.r#type, target) {
            (Some(ProtocolType::REVOKE), Some(target)) => Action::Revoke { target },
            (Some(ProtocolType::MESSAGE_EDIT), Some(target)) => match p.edited_message.as_option().and_then(body) {
                Some(body) => Action::Edit { target, body: Box::new(body) },
                None => Action::Ignore,
            },
            (Some(ProtocolType::EPHEMERAL_SETTING), _) => {
                Action::Timer { seconds: p.ephemeral_expiration.unwrap_or(0) }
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
    match body(message) {
        Some(body) => Action::Show(Box::new(body)),
        None => Action::Ignore,
    }
}

/// The visible part of a message, or `None` when it has none.
fn body(message: &wa::Message) -> Option<Body> {
    // View-once media is withheld from linked devices or meant to be seen on
    // the phone only; keeping a copy would defeat the sender's choice.
    if message.is_view_once() {
        return Some(unsupported("View-once message, open it on your phone").into());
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
    Some(Body {
        content,
        reply_to: context.and_then(|c| c.stanza_id.clone()).filter(|id| !id.is_empty()),
        mentions: context.map(|c| c.mentioned_jid.clone()).unwrap_or_default(),
        thumbnail: thumbnail.filter(|t| !t.is_empty()),
        proto: Some(encode_kept(base)),
        kind: kind(base),
    })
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
        Body { content, reply_to: None, mentions: Vec::new(), thumbnail: None, proto: None, kind: "other" }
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
/// file goes without its inline picture and what it replied to, and any other
/// message without a quoted one that is too large.
pub fn encode_kept(base: &wa::Message) -> Vec<u8> {
    let mut m = base.clone();
    macro_rules! slim {
        ($($field:ident),*) => {$(
            if let Some(x) = m.$field.as_option_mut() {
                x.jpeg_thumbnail = None;
                x.context_info = MessageField::none();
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

/// Replaces `@<number>` mentions by names.
pub fn name_mentions(text: &str, mentions: &[String], name: impl Fn(&str) -> String) -> String {
    let mut out = text.to_string();
    for jid in mentions {
        let user = jid.split(['@', ':']).next().unwrap_or_default();
        if !user.is_empty() {
            out = out.replace(&format!("@{user}"), &format!("@{}", name(jid)));
        }
    }
    out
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
        assert_eq!(name_mentions("hi @99887766", &b.mentions, |_| "Ana".into()), "hi @Ana");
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
