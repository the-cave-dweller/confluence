//! From Telegram's types to Confluence's model. Nothing here has side effects.

use grammers_client::media::{Downloadable, Photo as Sizes};
use grammers_tl_types as tl;
use confluence_core::model::*;
use tl::{Deserializable, Serializable};

use crate::{peers, words};

/// Samples the model takes per voice note.
const WAVEFORM_SAMPLES: usize = 64;
/// Samples Telegram's own apps send.
const SENT_SAMPLES: usize = 100;

pub const TGS: &str = "application/x-tgsticker";
/// The reaction that costs something. None of these is ever sent from here.
pub const PAID_REACTION: &str = "⭐";

/// What a message shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub content: Content,
    /// Encoded media, when there is something to download.
    pub media: Option<Vec<u8>>,
    /// Small preview that came inside the message.
    pub preview: Option<Vec<u8>>,
    /// Encoded media that are no file, or the film of a photo that has one.
    pub extra: Option<Vec<u8>>,
}

impl Body {
    fn plain(content: Content) -> Self {
        Body { content, media: None, preview: None, extra: None }
    }
}

pub fn unsupported(description: impl Into<String>) -> Body {
    Body::plain(Content::Unsupported { description: description.into() })
}

fn text(body: impl Into<String>) -> Body {
    Body::plain(Content::Text { body: body.into() })
}

fn some(s: &str) -> Option<String> {
    Some(s.trim()).filter(|s| !s.is_empty()).map(str::to_string)
}

fn plain(t: &tl::enums::TextWithEntities) -> &str {
    let tl::enums::TextWithEntities::Entities(t) = t;
    &t.text
}

// Messages

/// Content of a message with this text and media.
pub fn body(message: &str, media: Option<&tl::enums::MessageMedia>) -> Body {
    use tl::enums::MessageMedia as M;
    let shown = shown(message, media);
    match media {
        None | Some(M::Empty | M::Unsupported | M::Photo(_) | M::Document(_)) => shown,
        Some(other) => Body { extra: Some(other.to_bytes()), ..shown },
    }
}

fn shown(message: &str, media: Option<&tl::enums::MessageMedia>) -> Body {
    use tl::enums::MessageMedia as M;
    let with_text = |s: &str| if message.is_empty() { s.to_string() } else { format!("{s}\n{message}") };
    match media {
        None | Some(M::Empty | M::WebPage(_)) => text(message),
        Some(M::Photo(p)) => photo(p, message),
        Some(M::Document(d)) => document(d, message),
        Some(M::Geo(g)) => place(&g.geo, words::LOCATION),
        Some(M::GeoLive(g)) => place(&g.geo, words::LIVE_LOCATION),
        Some(M::Venue(v)) => {
            let name = [v.title.as_str(), v.address.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>();
            place(&v.geo, &name.join(", "))
        }
        Some(M::Contact(c)) => {
            let name = peers::full_name(Some(&c.first_name), Some(&c.last_name));
            text(format!("👤 {name}: {}", c.phone_number))
        }
        Some(M::Dice(d)) => text(format!("{} {}", d.emoticon, d.value)),
        Some(M::Poll(p)) => {
            let tl::enums::Poll::Poll(p) = &p.poll;
            unsupported(words::fill(words::POLL, plain(&p.question)))
        }
        Some(M::ToDo(t)) => {
            let tl::enums::TodoList::List(t) = &t.todo;
            unsupported(words::fill(words::CHECKLIST, plain(&t.title)))
        }
        Some(M::Game(g)) => {
            let tl::enums::Game::Game(g) = &g.game;
            unsupported(words::fill(words::GAME, &g.title))
        }
        Some(M::Invoice(i)) => unsupported(words::fill(words::INVOICE, &i.title)),
        Some(M::PaidMedia(_)) => unsupported(with_text(words::PAID_MEDIA)),
        Some(M::Story(_)) => unsupported(words::STORY),
        Some(M::Giveaway(_) | M::GiveawayResults(_)) => unsupported(words::GIVEAWAY),
        Some(M::VideoStream(_)) => unsupported(words::LIVE_STREAM),
        Some(M::Unsupported | M::Widget(_)) => unsupported(with_text(words::NOT_SUPPORTED)),
    }
}

fn place(geo: &tl::enums::GeoPoint, name: &str) -> Body {
    let name = if name.is_empty() { words::LOCATION } else { name };
    match geo {
        tl::enums::GeoPoint::Point(p) => text(format!(
            "📍 {name}\nhttps://www.openstreetmap.org/?mlat={0}&mlon={1}#map=17/{0}/{1}",
            p.lat, p.long
        )),
        tl::enums::GeoPoint::Empty => text(format!("📍 {name}")),
    }
}

fn side(n: i32) -> Option<u32> {
    u32::try_from(n).ok().filter(|n| *n > 0)
}

/// Longest side, in pixels, of a photo that was not sent for its detail.
const PLAIN_SIDE: u32 = 1280;

/// What is left of a file the server gives no more: one that was to be seen
/// once, or just words.
fn lost(once: bool, kind: MediaKind, caption: &str, words: &str) -> Body {
    if !once {
        return unsupported(words);
    }
    let mime = match kind {
        MediaKind::Image => "image/jpeg",
        MediaKind::Video => "video/mp4",
        MediaKind::Voice => "audio/ogg",
        _ => "application/octet-stream",
    };
    Body::plain(Content::Media(Media {
        kind,
        mime: mime.into(),
        caption: some(caption),
        view_once: true,
        state: MediaState::Gone,
        ..Default::default()
    }))
}

/// The film of a photo that moves for a moment, as a file of its own.
fn film(m: &tl::types::MessageMediaPhoto) -> Option<Vec<u8>> {
    let film = m.video.clone().filter(|v| m.live_photo && matches!(v, tl::enums::Document::Document(_)))?;
    let film = tl::types::MessageMediaDocument {
        nopremium: false,
        spoiler: false,
        video: true,
        round: false,
        voice: false,
        document: Some(film),
        alt_documents: None,
        video_cover: None,
        video_timestamp: None,
        ttl_seconds: None,
    };
    Some(tl::enums::MessageMedia::from(film).to_bytes())
}

fn photo(m: &tl::types::MessageMediaPhoto, caption: &str) -> Body {
    let once = m.ttl_seconds.is_some();
    let Some(tl::enums::Photo::Photo(p)) = &m.photo else {
        return lost(once, MediaKind::Image, caption, words::EXPIRED_PHOTO);
    };
    let largest = largest(&p.sizes);
    let film = film(m);
    let (width, height) = largest.as_ref().map_or((None, None), |s| (side(s.width), side(s.height)));
    let detailed = width.max(height).is_some_and(|longest| longest > PLAIN_SIDE);
    let media = Media {
        kind: MediaKind::Image,
        mime: "image/jpeg".into(),
        file_name: None,
        size: largest.as_ref().map(|s| s.bytes as u64),
        caption: some(caption),
        duration_ms: None,
        width,
        height,
        waveform: Vec::new(),
        path: None,
        thumbnail: None,
        quality: if detailed { MediaQuality::Hd } else { MediaQuality::Standard },
        motion: film.is_some(),
        view_once: once,
        spoiler: m.spoiler,
        has_stickers: p.has_stickers,
        ..Default::default()
    };
    Body {
        content: Content::Media(media),
        media: Some(tl::enums::MessageMedia::from(m.clone()).to_bytes()),
        preview: preview(&p.sizes),
        extra: film,
    }
}

/// The attributes of a document that matter here.
#[derive(Default)]
struct Traits {
    kind: Option<MediaKind>,
    name: Option<String>,
    duration_ms: Option<u64>,
    size: Option<(i32, i32)>,
    waveform: Vec<u8>,
    /// Plays by itself, over and over and without sound.
    animated: bool,
    /// The set of a sticker, by the name the interfaces ask for it.
    pack: Option<String>,
    has_stickers: bool,
}

/// What a sticker set is called outside this crate.
fn pack(set: &tl::enums::InputStickerSet) -> Option<String> {
    match set {
        tl::enums::InputStickerSet::Id(set) => Some(format!("telegram:{}", set.id)),
        tl::enums::InputStickerSet::ShortName(set) => Some(format!("telegram:name:{}", set.short_name)),
        _ => None,
    }
}

fn traits(d: &tl::types::Document) -> Traits {
    use tl::enums::DocumentAttribute as A;
    let mut t = Traits::default();
    for a in &d.attributes {
        match a {
            // Video stickers carry a video attribute too.
            A::Sticker(s) => (t.kind, t.pack) = (Some(MediaKind::Sticker), pack(&s.stickerset)),
            A::Video(v) => {
                t.kind = t.kind.or(Some(MediaKind::Video));
                t.duration_ms = Some((v.duration * 1000.0) as u64);
                t.size = Some((v.w, v.h));
            }
            A::Audio(a) => {
                t.kind = t.kind.or(Some(if a.voice { MediaKind::Voice } else { MediaKind::Audio }));
                t.duration_ms = Some(a.duration.max(0) as u64 * 1000);
                t.waveform = a.waveform.as_deref().map(unpack_waveform).unwrap_or_default();
            }
            A::ImageSize(s) => t.size = t.size.or(Some((s.w, s.h))),
            A::Filename(f) => t.name = some(&f.file_name),
            A::Animated => t.animated = true,
            A::HasStickers => t.has_stickers = true,
            A::CustomEmoji(_) => {}
        }
    }
    if t.animated && t.kind.is_none() {
        // A GIF that was never converted.
        t.kind = Some(if d.mime_type.starts_with("video/") { MediaKind::Video } else { MediaKind::Image });
    }
    t
}

fn document(m: &tl::types::MessageMediaDocument, caption: &str) -> Body {
    let once = m.ttl_seconds.is_some();
    let Some(tl::enums::Document::Document(d)) = &m.document else {
        let (kind, words) = if m.voice {
            (MediaKind::Voice, words::EXPIRED_VOICE)
        } else if m.video || m.round {
            (MediaKind::Video, words::EXPIRED_VIDEO)
        } else {
            (MediaKind::File, words::EXPIRED_FILE)
        };
        return lost(once, kind, caption, words);
    };
    let t = traits(d);
    let kind = t.kind.unwrap_or(MediaKind::File);
    let media = Media {
        kind,
        mime: d.mime_type.split(';').next().unwrap_or_default().trim().to_string(),
        file_name: t.name.filter(|_| !matches!(kind, MediaKind::Sticker | MediaKind::Voice)),
        size: u64::try_from(d.size).ok(),
        caption: some(caption),
        duration_ms: t.duration_ms.filter(|_| kind != MediaKind::Sticker),
        width: t.size.and_then(|s| side(s.0)),
        height: t.size.and_then(|s| side(s.1)),
        waveform: t.waveform,
        path: None,
        thumbnail: None,
        gif: t.animated && kind == MediaKind::Video,
        round: m.round,
        view_once: once,
        spoiler: m.spoiler,
        pack: t.pack,
        has_stickers: t.has_stickers,
        ..Default::default()
    };
    let thumbs = d.thumbs.as_deref().unwrap_or_default();
    Body {
        content: Content::Media(media),
        media: Some(tl::enums::MessageMedia::from(m.clone()).to_bytes()),
        // What stickers carry is an outline, not a picture.
        preview: if kind == MediaKind::Sticker { None } else { preview(thumbs) },
        extra: None,
    }
}

/// Whether the UI can draw this sticker.
pub fn drawable(mime: &str) -> bool {
    !matches!(mime, TGS | "video/webm")
}

// Sizes of a picture

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Size {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub bytes: i32,
}

/// The versions the server keeps as files.
pub fn sizes(sizes: &[tl::enums::PhotoSize]) -> Vec<Size> {
    use tl::enums::PhotoSize as P;
    sizes
        .iter()
        .filter_map(|s| match s {
            P::Size(s) => Some(Size { name: s.r#type.clone(), width: s.w, height: s.h, bytes: s.size }),
            P::Progressive(s) => Some(Size {
                name: s.r#type.clone(),
                width: s.w,
                height: s.h,
                bytes: s.sizes.iter().copied().max().unwrap_or(0),
            }),
            _ => None,
        })
        .collect()
}

/// The largest of them.
pub fn largest(all: &[tl::enums::PhotoSize]) -> Option<Size> {
    sizes(all).into_iter().max_by_key(|s| i64::from(s.width) * i64::from(s.height))
}

/// The preview that came along, as a picture file.
fn preview(sizes: &[tl::enums::PhotoSize]) -> Option<Vec<u8>> {
    use tl::enums::PhotoSize as P;
    let inside = |s: &&tl::enums::PhotoSize| match s {
        P::PhotoCachedSize(_) => true,
        // Shorter ones have no picture, only a header.
        P::PhotoStrippedSize(s) => s.bytes.len() > 3 && s.bytes[0] == 1,
        _ => false,
    };
    let best = sizes.iter().filter(inside).max_by_key(|s| matches!(s, P::PhotoCachedSize(_)))?;
    // The library knows how to complete stripped pictures.
    let holder = tl::types::Photo {
        has_stickers: false,
        id: 0,
        access_hash: 0,
        file_reference: Vec::new(),
        date: 0,
        sizes: vec![best.clone()],
        video_sizes: None,
        dc_id: 0,
    };
    Sizes::from_raw(holder.into()).thumbs().first()?.to_data()
}

// Stored media

pub fn decode(media: &[u8]) -> anyhow::Result<tl::enums::MessageMedia> {
    tl::enums::MessageMedia::from_bytes(media).map_err(|e| anyhow::anyhow!("stored media: {e}"))
}

pub fn document_of(media: &tl::enums::MessageMedia) -> Option<&tl::types::Document> {
    match media {
        tl::enums::MessageMedia::Document(m) => match &m.document {
            Some(tl::enums::Document::Document(d)) => Some(d),
            _ => None,
        },
        _ => None,
    }
}

/// Number of the file inside, to tell whether an edit replaced it.
pub fn file_id(media: &[u8]) -> Option<i64> {
    let media = decode(media).ok()?;
    match &media {
        tl::enums::MessageMedia::Photo(m) => m.photo.as_ref().map(|p| match p {
            tl::enums::Photo::Photo(p) => p.id,
            tl::enums::Photo::Empty(p) => p.id,
        }),
        _ => document_of(&media).map(|d| d.id),
    }
}

// Waveforms

/// Unpacks Telegram's five-bit samples and fits them to the model.
pub fn unpack_waveform(packed: &[u8]) -> Vec<u8> {
    let count = packed.len() * 8 / 5;
    let samples: Vec<u8> = (0..count)
        .map(|i| {
            let bit = i * 5;
            let low = u16::from(packed[bit / 8]);
            let high = packed.get(bit / 8 + 1).copied().map_or(0, u16::from);
            let value = ((low | high << 8) >> (bit % 8)) & 31;
            (u32::from(value) * 100 / 31) as u8
        })
        .collect();
    if samples.len() <= WAVEFORM_SAMPLES {
        return samples;
    }
    (0..WAVEFORM_SAMPLES)
        .map(|i| {
            let from = i * samples.len() / WAVEFORM_SAMPLES;
            let to = ((i + 1) * samples.len() / WAVEFORM_SAMPLES).max(from + 1);
            samples[from..to].iter().copied().max().unwrap_or(0)
        })
        .collect()
}

/// The reverse, stretched to the number of samples Telegram's apps expect.
pub fn pack_waveform(samples: &[u8]) -> Option<Vec<u8>> {
    if samples.is_empty() {
        return None;
    }
    let mut packed = vec![0u8; (SENT_SAMPLES * 5).div_ceil(8)];
    for i in 0..SENT_SAMPLES {
        let sample = u32::from(samples[i * samples.len() / SENT_SAMPLES].min(100));
        let value = ((sample * 31 + 50) / 100) << (i * 5 % 8);
        packed[i * 5 / 8] |= value as u8;
        if let Some(next) = packed.get_mut(i * 5 / 8 + 1) {
            *next |= (value >> 8) as u8;
        }
    }
    Some(packed)
}

// Reactions

/// The name of a reaction: itself, or `emoji:<id>` for a picture.
pub fn emoji(reaction: &tl::enums::Reaction) -> Option<String> {
    use tl::enums::Reaction as R;
    match reaction {
        // Sent bare; without the selector it is drawn as a black sign.
        R::Emoji(e) if e.emoticon == "❤" => Some("❤\u{fe0f}".into()),
        R::Emoji(e) => Some(e.emoticon.clone()),
        R::CustomEmoji(e) => Some(format!("emoji:{}", e.document_id)),
        R::Paid => Some(PAID_REACTION.into()),
        R::Empty => None,
    }
}

/// The reaction to send for an emoji; none of the ones Telegram takes ends in
/// the selector.
pub fn reaction(emoji: &str) -> Vec<tl::enums::Reaction> {
    // One of a pack, by the name the limits of the chat give it.
    if let Some(document_id) = emoji.strip_prefix("emoji:").and_then(|id| id.parse().ok()) {
        return vec![tl::types::ReactionCustomEmoji { document_id }.into()];
    }
    match emoji.trim_end_matches('\u{fe0f}') {
        "" => Vec::new(),
        e => vec![tl::types::ReactionEmoji { emoticon: e.to_string() }.into()],
    }
}

/// Reactions of a message. Shortened ones do not say which is ours, so that
/// is kept from `before`.
pub fn reactions(all: Option<&tl::enums::MessageReactions>, before: &[Reaction]) -> Vec<Reaction> {
    let Some(tl::enums::MessageReactions::Reactions(all)) = all else { return Vec::new() };
    let mut out: Vec<Reaction> = Vec::new();
    for tl::enums::ReactionCount::Count(c) in &all.results {
        let Some(emoji) = emoji(&c.reaction).filter(|_| c.count > 0) else { continue };
        let known = before.iter().find(|b| b.emoji == emoji);
        let mine = if all.min { known.is_some_and(|b| b.mine) } else { c.chosen_order.is_some() };
        out.push(Reaction { emoji, count: c.count as u32, mine, picture: known.and_then(|b| b.picture.clone()) });
    }
    out
}

/// The own ones among them, the oldest first, as the side store keeps them.
pub fn chosen(all: Option<&tl::enums::MessageReactions>) -> Option<String> {
    let Some(tl::enums::MessageReactions::Reactions(all)) = all else { return Some(String::new()) };
    if all.min {
        return None;
    }
    let one = |tl::enums::ReactionCount::Count(c): &_| Some((c.chosen_order?, emoji(&c.reaction)?));
    let own = all.results.iter().filter_map(one);
    let mut own: Vec<_> = own.collect();
    own.sort();
    Some(own.into_iter().map(|(_, name)| name).collect::<Vec<_>>().join(" "))
}

// Service messages

/// What a service message shows; `None` for those without anything to tell.
/// `who` is the author's name and `person` finds the others'.
pub fn action(
    action: &tl::enums::MessageAction,
    from: i64,
    channel: bool,
    who: &str,
    person: &dyn Fn(i64) -> String,
) -> Option<Content> {
    use tl::enums::{MessageAction as A, PhoneCallDiscardReason as Why};
    let group = if channel { "channel" } else { "group" };
    let people = |ids: &[i64]| ids.iter().map(|u| person(*u)).collect::<Vec<_>>().join(", ");
    let body = match action {
        A::Empty | A::HistoryClear => return None,
        A::PhoneCall(c) => {
            return Some(Content::Call {
                video: c.video,
                missed: matches!(c.reason, Some(Why::Missed | Why::Busy)),
                duration_ms: c.duration.filter(|d| *d > 0).map(|d| d as u64 * 1000),
                result: None,
            });
        }
        A::ConferenceCall(c) => {
            return Some(Content::Call {
                video: c.video,
                missed: c.missed,
                duration_ms: c.duration.filter(|d| *d > 0).map(|d| d as u64 * 1000),
                result: None,
            });
        }
        A::ChatCreate(_) | A::ChannelCreate(_) if channel => "The channel was created".into(),
        A::ChatCreate(_) | A::ChannelCreate(_) => format!("{who} created the group"),
        A::ChatEditTitle(a) => format!("{who} renamed the {group} to “{}”", a.title),
        A::ChatEditPhoto(_) => format!("{who} changed the {group}'s picture"),
        A::ChatDeletePhoto => format!("{who} removed the {group}'s picture"),
        A::ChatAddUser(a) if a.users == [from] => format!("{who} joined"),
        A::ChatAddUser(a) => format!("{who} added {}", people(&a.users)),
        A::ChatDeleteUser(a) if a.user_id == from => format!("{who} left"),
        A::ChatDeleteUser(a) => format!("{who} removed {}", person(a.user_id)),
        A::ChatJoinedByLink(_) => format!("{who} joined with an invite link"),
        A::ChatJoinedByRequest => format!("{who} was accepted into the {group}"),
        A::ChatMigrateTo(_) | A::ChannelMigrateFrom(_) => "The group became a supergroup".into(),
        A::PinMessage => format!("{who} pinned a message"),
        A::GameScore(a) => format!("{who} scored {}", a.score),
        A::ScreenshotTaken => format!("{who} took a screenshot"),
        A::CustomAction(a) => a.message.clone(),
        A::ContactSignUp => format!("{who} joined Telegram"),
        A::GroupCall(a) if a.duration.is_some() => "The voice chat ended".into(),
        A::GroupCall(_) => format!("{who} started a voice chat"),
        A::GroupCallScheduled(_) => format!("{who} scheduled a voice chat"),
        A::InviteToGroupCall(a) => format!("{who} invited {} to the voice chat", people(&a.users)),
        A::SetMessagesTtl(a) if a.period == 0 => format!("{who} turned off disappearing messages"),
        A::SetMessagesTtl(a) => format!("{who} set messages to disappear after {}", period(a.period)),
        A::SetChatTheme(_) => format!("{who} changed the chat's theme"),
        A::SetChatWallPaper(_) => format!("{who} changed the chat's background"),
        A::TopicCreate(a) => format!("{who} created the topic “{}”", a.title),
        A::TopicEdit(a) => match &a.title {
            Some(title) => format!("{who} renamed the topic to “{title}”"),
            None => format!("{who} changed the topic"),
        },
        A::SuggestProfilePhoto(_) => format!("{who} suggested a profile picture"),
        A::GiftPremium(_) | A::GiftCode(_) | A::GiftStars(_) | A::StarGift(_) | A::StarGiftUnique(_) => {
            format!("{who} sent a gift")
        }
        A::PaymentSent(_) | A::PaymentSentMe(_) => "A payment was made".into(),
        A::PaymentRefunded(_) => "A payment was refunded".into(),
        A::GiveawayLaunch(_) => format!("{who} started a giveaway"),
        A::GiveawayResults(_) => "The giveaway ended".into(),
        A::BoostApply(_) => format!("{who} boosted the {group}"),
        _ => words::SOMETHING_CHANGED.into(),
    };
    Some(Content::Notice { body })
}

pub fn period(seconds: i32) -> String {
    let (n, unit) = match seconds {
        s if s % 604_800 == 0 => (s / 604_800, "week"),
        s if s % 86_400 == 0 => (s / 86_400, "day"),
        s if s % 3600 == 0 => (s / 3600, "hour"),
        s => (s / 60, "minute"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{doc, sticker_doc};

    fn media(d: tl::types::Document, caption: &str) -> (Media, Body) {
        let b = body(caption, Some(&crate::tests::document_media(d)));
        let Content::Media(m) = b.content.clone() else { panic!("{b:?}") };
        (m, b)
    }

    #[test]
    fn waveforms_go_both_ways() {
        assert_eq!(unpack_waveform(&[0xff; 5]), [100; 8]);
        // 1, 2, 3 in five bits each, lowest first.
        assert_eq!(unpack_waveform(&[0b0100_0001, 0b0000_1100]), [3, 6, 9]);
        assert!(unpack_waveform(&[]).is_empty());
        assert_eq!(pack_waveform(&[]), None);
        let packed = pack_waveform(&[0, 100]).unwrap();
        assert_eq!(packed.len(), 63);
        let back = unpack_waveform(&packed);
        assert_eq!((back.len(), back[0], back[63]), (64, 0, 100));
        let ramp: Vec<u8> = (0..64).map(|i| (i * 100 / 63) as u8).collect();
        let back = unpack_waveform(&pack_waveform(&ramp).unwrap());
        assert!(ramp.iter().zip(&back).all(|(a, b)| a.abs_diff(*b) <= 6), "{back:?}");
    }

    #[test]
    fn waveform_packs_to_five_bits() {
        // As many samples as Telegram's apps expect, five bits each, whatever
        // number the recorder gave.
        for count in [1, 64, 100, 300] {
            assert_eq!(pack_waveform(&vec![100; count]).unwrap().len(), (100 * 5usize).div_ceil(8), "{count}");
        }
        let packed = pack_waveform(&[100; 100]).unwrap();
        assert!(packed[..62].iter().all(|b| *b == 0xff) && packed[62] == 0x0f, "{packed:?}");
        // The loudest there is, however loud it says to be.
        assert_eq!(pack_waveform(&[255; 100]), Some(packed));
        assert_eq!(pack_waveform(&[0; 100]), Some(vec![0; 63]));
    }

    #[test]
    fn documents_are_told_apart_by_their_attributes() {
        use tl::enums::DocumentAttribute as A;
        let video = || {
            A::Video(tl::types::DocumentAttributeVideo {
                round_message: false,
                supports_streaming: true,
                nosound: false,
                duration: 2.5,
                w: 640,
                h: 360,
                preload_prefix_size: None,
                video_start_ts: None,
                video_codec: None,
            })
        };
        let audio = |voice: bool| {
            A::Audio(tl::types::DocumentAttributeAudio {
                voice,
                duration: 3,
                title: None,
                performer: None,
                waveform: voice.then(|| vec![0xff; 5]),
            })
        };
        let name = || A::Filename(tl::types::DocumentAttributeFilename { file_name: "a.pdf".into() });

        let (m, b) = media(doc(1, "application/pdf", vec![name()]), " look ");
        assert_eq!((m.kind, m.file_name.as_deref(), m.caption.as_deref()), (MediaKind::File, Some("a.pdf"), Some("look")));
        assert_eq!(file_id(&b.media.unwrap()), Some(1));
        let (m, _) = media(doc(1, "video/mp4", vec![video()]), "");
        assert_eq!((m.kind, m.duration_ms, m.width, m.height), (MediaKind::Video, Some(2500), Some(640), Some(360)));
        let (m, _) = media(doc(1, "video/mp4", vec![A::Animated, video()]), "");
        assert_eq!(m.kind, MediaKind::Video);
        let (m, _) = media(doc(1, "audio/ogg; codecs=opus", vec![audio(true)]), "");
        assert_eq!((m.kind, m.mime.as_str(), m.duration_ms), (MediaKind::Voice, "audio/ogg", Some(3000)));
        assert_eq!(m.waveform, [100; 8]);
        assert_eq!(media(doc(1, "audio/mpeg", vec![audio(false)]), "").0.kind, MediaKind::Audio);

        let (m, _) = media(sticker_doc(1, "image/webp"), "");
        assert_eq!((m.kind, m.file_name, m.width), (MediaKind::Sticker, None, Some(512)));
        let mut d = sticker_doc(1, "video/webm");
        d.attributes.insert(0, video());
        let (m, _) = media(d, "");
        assert_eq!((m.kind, m.mime.as_str()), (MediaKind::Sticker, "video/webm"));
        assert!(!drawable(&m.mime) && !drawable(TGS) && drawable("image/webp"));
    }

    #[test]
    fn photos_use_their_largest_size_and_carry_a_preview() {
        let sizes = vec![
            tl::types::PhotoStrippedSize { r#type: "i".into(), bytes: vec![1, 40, 30, 9, 9, 9] }.into(),
            tl::types::PhotoSize { r#type: "m".into(), w: 320, h: 240, size: 9000 }.into(),
            tl::types::PhotoSizeProgressive { r#type: "y".into(), w: 1280, h: 960, sizes: vec![10, 90_000] }.into(),
        ];
        let b = body("hi", Some(&crate::tests::photo_media(5, sizes)));
        let Content::Media(m) = &b.content else { panic!() };
        assert_eq!((m.kind, m.width, m.size, m.caption.as_deref()), (MediaKind::Image, Some(1280), Some(90_000), Some("hi")));
        assert_eq!(&b.preview.unwrap()[..3], [0xff, 0xd8, 0xff]);
        assert_eq!(file_id(&b.media.unwrap()), Some(5));
    }

    #[test]
    fn what_cannot_be_shown_is_named() {
        let contact = tl::types::MessageMediaContact {
            phone_number: "+34600".into(),
            first_name: "Ana".into(),
            last_name: String::new(),
            vcard: String::new(),
            user_id: 0,
        };
        assert_eq!(body("", Some(&contact.into())).content, Content::Text { body: "👤 Ana: +34600".into() });
        let point = tl::types::GeoPoint { long: -3.5, lat: 40.25, access_hash: 0, accuracy_radius: None };
        let Content::Text { body: b } = body("", Some(&tl::types::MessageMediaGeo { geo: point.into() }.into())).content
        else {
            panic!()
        };
        assert!(b.ends_with("?mlat=40.25&mlon=-3.5#map=17/40.25/-3.5"), "{b}");
        assert!(matches!(body("", Some(&tl::enums::MessageMedia::Unsupported)).content, Content::Unsupported { .. }));
        let gone = tl::types::MessageMediaPhoto {
            spoiler: false,
            live_photo: false,
            photo: None,
            ttl_seconds: None,
            video: None,
        };
        assert_eq!(body("", Some(&gone.into())).content, Content::Unsupported { description: "Expired photo".into() });
    }

    #[test]
    fn service_messages_become_notices_and_calls() {
        use tl::enums::{MessageAction as A, PhoneCallDiscardReason as Why};
        let names = |id: i64| if id == 1 { "You".to_string() } else { format!("P{id}") };
        let say = |a: A, from: i64| match action(&a, from, false, &names(from), &names) {
            Some(Content::Notice { body }) => body,
            other => panic!("{other:?}"),
        };
        assert_eq!(say(tl::types::MessageActionChatAddUser { users: vec![1, 3] }.into(), 2), "P2 added You, P3");
        assert_eq!(say(tl::types::MessageActionChatAddUser { users: vec![2] }.into(), 2), "P2 joined");
        assert_eq!(say(tl::types::MessageActionChatDeleteUser { user_id: 2 }.into(), 2), "P2 left");
        let title = tl::types::MessageActionChatEditTitle { title: "Trip".into() };
        assert_eq!(say(title.into(), 1), "You renamed the group to “Trip”");
        let ttl = |period| tl::types::MessageActionSetMessagesTtl { period, auto_setting_from: None }.into();
        assert_eq!(say(ttl(86_400), 2), "P2 set messages to disappear after 1 day");
        assert_eq!(say(ttl(0), 2), "P2 turned off disappearing messages");
        assert_eq!(action(&A::HistoryClear, 2, false, "x", &names), None);

        let call = |reason, duration| {
            let c = tl::types::MessageActionPhoneCall { video: true, call_id: 1, reason, duration };
            action(&c.into(), 2, false, "x", &names).unwrap()
        };
        let entry = |missed, duration_ms| Content::Call { video: true, missed, duration_ms, result: None };
        assert_eq!(call(Some(Why::Hangup), Some(9)), entry(false, Some(9000)));
        assert_eq!(call(Some(Why::Missed), None), entry(true, None));
    }

    #[test]
    fn reactions_remember_whose_they_are() {
        use crate::tests::{reaction_count as count, reaction_list as all};
        let full = reactions(Some(&all(false, vec![count("❤", 2, true), count("👍", 1, false)])), &[]);
        let expect = |e: &str, count, mine| Reaction { emoji: e.into(), count, mine, ..Default::default() };
        assert_eq!(full, [expect("❤️", 2, true), expect("👍", 1, false)]);
        let short = reactions(Some(&all(true, vec![count("❤", 3, false), count("👍", 1, false)])), &full);
        assert_eq!(short, [expect("❤️", 3, true), expect("👍", 1, false)]);
        assert_eq!(reaction("❤️"), reaction("❤"));
        assert!(reaction("").is_empty());
    }

    #[test]
    fn a_custom_reaction_keeps_its_name() {
        use crate::tests::reaction_list as all;
        let picture = |document_id, chosen_order| {
            let reaction = tl::types::ReactionCustomEmoji { document_id }.into();
            tl::types::ReactionCount { chosen_order, reaction, count: 1 }.into()
        };
        let both = all(false, vec![picture(71, Some(1)), picture(72, Some(0))]);
        let names: Vec<_> = reactions(Some(&both), &[]).into_iter().map(|r| r.emoji).collect();
        assert_eq!(names, ["emoji:71", "emoji:72"]);
        assert_eq!(chosen(Some(&both)).as_deref(), Some("emoji:72 emoji:71"));
        assert_eq!(reaction(&names[0]), [tl::types::ReactionCustomEmoji { document_id: 71 }.into()]);
        // The picture of one stays when the numbers change.
        let known = Reaction { emoji: "emoji:71".into(), picture: Some("/p.webp".into()), ..Reaction::default() };
        assert_eq!(reactions(Some(&both), &[known])[0].picture.as_deref(), Some("/p.webp"));
    }

    #[test]
    fn min_reactions_keep_mine() {
        use crate::tests::{reaction_count as count, reaction_list as all};
        assert_eq!(chosen(Some(&all(true, vec![count("👍", 1, false)]))), None);
        assert_eq!(chosen(Some(&all(false, vec![count("👍", 1, false)]))).as_deref(), Some(""));
        assert_eq!(chosen(None).as_deref(), Some(""));
    }
}
