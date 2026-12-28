//! What the service does by itself and what the settings keep it from doing.
//! Nothing here reads a clock, a store or a file: whoever asks brings the
//! facts.

use confluence_core::ipc::FileSelection;
use confluence_core::model::*;
use confluence_core::rights;

/// What is answered to something that a chat, an account or this service does
/// not allow.
pub const NOT_IN_CHAT: &str = "Not supported in this chat";
pub const NOT_ON_ACCOUNT: &str = "Not supported by this account";
pub const NOT_SERVED: &str = "Not supported by this service";

/// What else is said of a message that cannot be sent, or was not. None has a
/// number or a name in it: the interfaces translate each as a whole.
pub mod say {
    pub const EMPTY: &str = "empty message";
    pub const NOT_ALLOWED: &str = "You cannot send messages here";
    pub const NOT_MEMBER: &str = "You are no longer in this chat";
    pub const BLOCKED: &str = "You blocked this contact";
    pub const CHAT_GONE: &str = "This chat no longer exists";
    pub const TOO_LARGE: &str = "The file is too large for this network";
    pub const NEEDS_PLAN: &str = "This needs a paid plan of the network";
    pub const PHONE_ONLY: &str = "To send and receive new messages in this chat, use your primary phone.";
    pub const ADMINS_ONLY: &str = "Only administrators can write here";
    pub const NO_WRITING: &str = "You cannot write here";
    pub const TOPIC_CLOSED: &str = "This topic is closed";
    pub const START_FIRST: &str = "Start the bot first";
    pub const ACCEPT_FIRST: &str = "Accept the request first";
    pub const NOT_THIS_KIND: &str = "This kind of message is not allowed in this chat";
    pub const NO_REPLIES: &str = "Replies are not supported in this chat";
    pub const NO_SCHEDULING: &str = "Scheduling is not supported in this chat";
    pub const TIME_PASSED: &str = "That time has passed";
    pub const TOO_SOON: &str = "That time is too soon";
    pub const TOO_FAR: &str = "That time is too far away";
    pub const NOT_LATER: &str = "This kind of message cannot be scheduled here";
    pub const POLL_PART: &str = "This poll cannot have that here";
    pub const LONG_CAPTION: &str = "The caption is too long";
    pub const ALREADY_SENT: &str = "This message was already sent";
    pub const PINS: &str = "The limit of pinned chats is reached";
    pub const NEW_MESSAGE: &str = "New message";
    pub const INVITATION: &str = "Invitation";
}

/// Whether a chat allows something, by its name in `model::cap`. One that lists
/// what it allows is believed. For the others the flags of the account say it
/// where there is one, and what every network could always do is allowed.
pub fn may(account: &Account, chat: &Chat, name: &str) -> bool {
    let can = &account.features;
    match name {
        _ if chat.caps.is_some() => rights::allows(account, chat, name),
        cap::CHAT_ARCHIVE => can.archive,
        cap::CHAT_PIN => can.pin,
        cap::CHAT_MUTE => can.mute,
        cap::CHAT_DELETE => can.delete_chat,
        cap::MSG_EDIT => can.edit,
        cap::MSG_DELETE_ALL => can.delete,
        cap::INFO_PAGE => can.details,
        cap::SEND_TEXT | cap::SEND_PHOTO | cap::SEND_VIDEO | cap::SEND_FILE | cap::SEND_AUDIO | cap::SEND_VOICE => true,
        cap::SEND_STICKER | cap::SEND_REPLY | cap::MSG_REACT => true,
        _ => rights::allows(account, chat, name),
    }
}

/// Whether something that is written to a bot is what starts it.
pub fn is_start(item: &Outgoing) -> bool {
    matches!(item, Outgoing::Text { body, .. } if body.trim_start().starts_with("/start"))
}

/// Why nothing can be written in a chat, as far as that holds at that time.
pub fn closed(chat: &Chat, now: Timestamp) -> Option<&str> {
    let closed = chat.closed.as_ref().filter(|closed| closed.until.is_none_or(|until| until <= 0 || until > now))?;
    Some(&closed.reason)
}

/// Whether something can be written in a chat, now or once what is in the way
/// is over. An error is the sentence that says why not.
pub fn may_write(chat: &Chat, item: &Outgoing, now: Timestamp) -> Result<(), &'static str> {
    let why = match closed(chat, now) {
        // It waits until the bridge is back.
        Some("bridge") => return Ok(()),
        Some("bot_not_started") if is_start(item) => return Ok(()),
        Some("bot_not_started") => say::START_FIRST,
        Some("admins_only" | "channel") => say::ADMINS_ONLY,
        Some("not_member") => say::NOT_MEMBER,
        Some("blocked") => say::BLOCKED,
        Some("topic_closed") => say::TOPIC_CLOSED,
        Some("deleted_account") => say::CHAT_GONE,
        Some("needs_plan") => say::NEEDS_PLAN,
        Some("request") => say::ACCEPT_FIRST,
        Some("phone_only") => say::PHONE_ONLY,
        Some(_) => say::NO_WRITING,
        None => match chat.membership {
            Membership::Member => return Ok(()),
            Membership::Left | Membership::Removed | Membership::Banned => say::NOT_MEMBER,
            Membership::Invited => say::ACCEPT_FIRST,
            Membership::Requested | Membership::Visitor => say::NO_WRITING,
        },
    };
    Err(why)
}

/// Whether a message can answer another one of the same chat. Not every
/// network that does not list what it can do is able to with a file.
pub fn may_reply(account: &Account, chat: &Chat, item: &Outgoing) -> bool {
    let has_files = matches!(item, Outgoing::Media(_) | Outgoing::Album { .. });
    may(account, chat, cap::SEND_REPLY) && (chat.caps.is_some() || !has_files || account.features.reply_media)
}

/// Whether a chat takes such a file. A sentence says why not.
fn takes_file(account: &Account, chat: &Chat, file: &OutgoingMedia) -> Result<(), &'static str> {
    let lists = chat.caps.is_some();
    let name = match file.kind {
        // Whoever does not say what a chat takes says nothing of these two.
        MediaKind::Video if file.round && lists => cap::SEND_ROUND,
        MediaKind::Video | MediaKind::Image if file.gif && lists => cap::SEND_GIF,
        MediaKind::Image => cap::SEND_PHOTO,
        MediaKind::Video => cap::SEND_VIDEO,
        MediaKind::File => cap::SEND_FILE,
        MediaKind::Audio => cap::SEND_AUDIO,
        MediaKind::Voice => cap::SEND_VOICE,
        MediaKind::Sticker => cap::SEND_STICKER,
    };
    // It must not arrive as something that stays.
    if !may(account, chat, name) || (file.view_once && !may(account, chat, cap::SEND_VIEW_ONCE)) {
        return Err(say::NOT_THIS_KIND);
    }
    let longest = chat.limits.as_ref().and_then(|limits| limits.caption);
    if longest.is_some_and(|longest| file.caption.as_ref().is_some_and(|caption| caption.chars().count() > longest as usize)) {
        return Err(say::LONG_CAPTION);
    }
    Ok(())
}

/// The names of what is to be sent, as `ChatLimits::schedule_kinds` has them.
fn kinds_of(item: &Outgoing) -> Vec<&'static str> {
    let of_file = |file: &OutgoingMedia| match file.kind {
        _ if file.gif => "gif",
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::Audio => "audio",
        MediaKind::Voice => "voice",
        MediaKind::Sticker => "sticker",
        MediaKind::File => "file",
    };
    match item {
        Outgoing::Text { .. } => vec!["text"],
        Outgoing::Media(file) => vec![of_file(file)],
        Outgoing::Album { items } => items.iter().map(of_file).collect(),
        Outgoing::Sticker { .. } => vec!["sticker"],
        Outgoing::Poll(_) => vec!["poll"],
        Outgoing::Location(_) => vec!["location"],
        Outgoing::Contacts { .. } => vec!["contacts"],
        Outgoing::Dice { .. } => vec!["dice"],
        Outgoing::Event(_) => vec!["event"],
        Outgoing::Checklist(_) => vec!["checklist"],
        Outgoing::Pack { .. } => vec!["pack"],
        Outgoing::Gif { .. } => vec!["gif"],
    }
}

/// Whether a network can hold something until `at`.
fn may_wait(account: &Account, chat: &Chat, item: &Outgoing, at: Timestamp, now: Timestamp) -> Result<(), &'static str> {
    if !may(account, chat, cap::SEND_SCHEDULE) {
        return Err(say::NO_SCHEDULING);
    }
    let limits = chat.limits.clone().unwrap_or_default();
    let ahead = |seconds: u32| now + Timestamp::from(seconds) * 1000;
    if at <= now {
        return Err(say::TIME_PASSED);
    }
    if at < ahead(limits.schedule_min.unwrap_or(10)) {
        return Err(say::TOO_SOON);
    }
    if limits.schedule_max.is_some_and(|most| at > ahead(most)) {
        return Err(say::TOO_FAR);
    }
    let kinds = &limits.schedule_kinds;
    if !kinds.is_empty() && !kinds_of(item).iter().all(|kind| kinds.iter().any(|known| known == kind)) {
        return Err(say::NOT_LATER);
    }
    Ok(())
}

/// Whether a poll can be made in a chat as it is.
fn may_poll(chat: &Chat, poll: &Poll) -> Result<(), &'static str> {
    let limits = chat.limits.as_ref();
    let most = limits.and_then(|limits| limits.poll_options).map_or(usize::MAX, |most| most as usize);
    let is_right = |right: u32| poll.options.get(right as usize).is_some();
    if poll.question.trim().is_empty()
        || !(2..=most).contains(&poll.options.len())
        || poll.options.iter().any(|option| option.text.trim().is_empty())
        || (poll.quiz && !poll.correct.is_some_and(is_right))
    {
        return Err(crate::chats::BAD_REQUEST);
    }
    // It would be another poll without any of these.
    let has = |part: &str| limits.is_some_and(|limits| limits.poll_parts.iter().any(|known| known == part));
    let parts = [
        (poll.anonymous, "anonymous"),
        (poll.ends.is_some(), "ends"),
        (poll.can_add, "open"),
        (poll.explanation.is_some(), "explanation"),
    ];
    if parts.iter().any(|(wanted, part)| *wanted && !has(part)) { Err(say::POLL_PART) } else { Ok(()) }
}

/// What is to be sent, as a chat takes it. What only decorates a message goes
/// where there is no way to say it. Without what makes it what it is, or says
/// when it leaves, it is refused, and the sentence says why. `origin`: the chat
/// that the message is in which it answers, when it is another one.
pub fn sendable(
    account: &Account,
    chat: &Chat,
    origin: Option<&Chat>,
    mut item: Outgoing,
    mut options: SendOptions,
    now: Timestamp,
) -> Result<(Outgoing, SendOptions), &'static str> {
    let can = |name: &str| if may(account, chat, name) { Ok(()) } else { Err(say::NOT_THIS_KIND) };
    let bad = |is_bad: bool| if is_bad { Err(crate::chats::BAD_REQUEST) } else { Ok(()) };
    match &item {
        Outgoing::Text { body, .. } if body.trim().is_empty() => return Err(say::EMPTY),
        Outgoing::Text { .. } => can(cap::SEND_TEXT)?,
        Outgoing::Media(file) => takes_file(account, chat, file)?,
        Outgoing::Album { items } => {
            bad(items.is_empty())?;
            for file in items {
                takes_file(account, chat, file)?;
                let is_apart = file.round || matches!(file.kind, MediaKind::Voice | MediaKind::Sticker);
                if is_apart && items.len() > 1 {
                    return Err(say::NOT_THIS_KIND);
                }
            }
        }
        Outgoing::Poll(poll) => {
            can(cap::SEND_POLL)?;
            if poll.quiz {
                can(cap::SEND_QUIZ)?;
            }
            may_poll(chat, poll)?;
        }
        Outgoing::Location(place) => {
            can(cap::SEND_LOCATION)?;
            let is_on_earth = place.latitude.unsigned_abs() <= 90_000_000 && place.longitude.unsigned_abs() <= 180_000_000;
            bad(!is_on_earth || place.live_until.is_some())?;
        }
        Outgoing::Contacts { contacts } => {
            can(cap::SEND_CONTACT)?;
            bad(contacts.is_empty())?;
        }
        Outgoing::Dice { emoji } => {
            can(cap::SEND_DICE)?;
            bad(emoji.trim().is_empty())?;
        }
        Outgoing::Event(event) => {
            can(cap::SEND_EVENT)?;
            bad(event.name.trim().is_empty() || event.start <= 0)?;
        }
        Outgoing::Checklist(list) => {
            can(cap::SEND_CHECKLIST)?;
            bad(list.title.trim().is_empty() || list.items.is_empty())?;
        }
        // The hub makes a file of it before.
        Outgoing::Sticker { .. } => return Err(say::NOT_THIS_KIND),
        Outgoing::Pack { .. } | Outgoing::Gif { .. } => return Err(NOT_SERVED),
    }

    // A chat that does not list what it takes is not known to lack any of
    // these: its backend leaves out what it cannot say.
    let shows = |name: &str| chat.caps.is_none() || rights::allows(account, chat, name);
    let formatted = |entities: &mut Vec<TextEntity>| {
        entities.retain(|entity| match entity.kind.as_str() {
            "mention" => shows(cap::SEND_MENTION),
            "emoji" => shows(cap::SEND_CUSTOM_EMOJI),
            _ => shows(cap::SEND_FORMAT),
        });
    };
    let plain = |file: &mut OutgoingMedia| {
        formatted(&mut file.entities);
        file.spoiler &= shows(cap::SEND_SPOILER);
        if !shows(cap::SEND_HD) {
            file.quality = MediaQuality::Standard;
        }
    };
    match &mut item {
        Outgoing::Text { entities, .. } => formatted(entities),
        Outgoing::Media(file) => plain(file),
        Outgoing::Album { items } => items.iter_mut().for_each(plain),
        _ => {}
    }

    options.reply_chat = options.reply_chat.filter(|from| *from != chat.id);
    if options.reply_to.is_some() {
        let answers = match &options.reply_chat {
            Some(_) => origin.is_some_and(|origin| may(account, origin, cap::SEND_REPLY_CHAT)),
            None => may_reply(account, chat, &item),
        };
        if !answers {
            return Err(say::NO_REPLIES);
        }
    }
    // An answer to a story.
    if options.story.is_some() {
        return Err(NOT_SERVED);
    }
    if let Some(at) = options.at {
        bad(options.when_online)?;
        may_wait(account, chat, &item, at, now)?;
    }
    if options.when_online && !may(account, chat, cap::SEND_WHEN_ONLINE) {
        return Err(say::NO_SCHEDULING);
    }
    if options.reply_to.is_none() {
        options.reply_chat = None;
    }
    options.quote = options.quote.filter(|quote| options.reply_to.is_some() && !quote.is_empty() && shows(cap::SEND_QUOTE));
    options.preview = options.preview.filter(|_| shows(cap::SEND_PREVIEW) && matches!(item, Outgoing::Text { .. }));
    options.silent &= shows(cap::SEND_SILENT);
    options.effect = options.effect.filter(|_| shows(cap::SEND_EFFECT));
    if !shows(cap::SEND_PREVIEW_LAYOUT) {
        (options.preview_size, options.preview_above) = (None, false);
    }
    let names = chat.limits.as_ref().map(|limits| limits.send_as.as_slice()).unwrap_or_default();
    options.send_as = options.send_as.filter(|name| names.iter().any(|known| known.id == *name));
    Ok((item, options))
}

/// One policy for existing album requests and complete file selections.
/// Only adjacent compatible files travel together. A selectable file is
/// still a single message on a connection without outgoing albums.
fn file_groups(account: &Account, chat: &Chat, items: Vec<OutgoingMedia>) -> Vec<Outgoing> {
    let most = if may(account, chat, cap::SEND_ALBUM) {
        chat.limits.as_ref().and_then(|limits| limits.album).unwrap_or(u32::MAX).max(1) as usize
    } else {
        1
    };
    let class = |file: &OutgoingMedia| match file.kind {
        _ if file.round || file.gif || file.view_once => None,
        MediaKind::Voice | MediaKind::Sticker => None,
        MediaKind::Image | MediaKind::Video => Some(MediaKind::Image),
        other => Some(other),
    };
    let mut groups = Vec::new();
    let mut files = items.into_iter().peekable();
    while let Some(first) = files.next() {
        let kind = class(&first);
        let matches = |file: &OutgoingMedia| kind.is_some() && class(file) == kind;
        if most == 1 || !files.peek().is_some_and(matches) {
            groups.push(Outgoing::Media(first));
            continue;
        }
        let mut items = vec![first];
        while items.len() < most && let Some(file) = files.next_if(matches) {
            items.push(file);
        }
        groups.push(Outgoing::Album { items });
    }
    groups
}

/// Apply the user's choices to a fresh snapshot of the destination. Check
/// every part, including a separate leading caption, before saving anything.
pub fn file_plan(
    account: &Account, chat: &Chat, selection: FileSelection, now: Timestamp,
) -> Result<Vec<(Outgoing, SendOptions)>, &'static str> {
    let mut files = Vec::with_capacity(selection.files.len());
    for file in selection.files {
        let kind = match file.kind {
            MediaKind::Image | MediaKind::Video if selection.as_files => MediaKind::File,
            MediaKind::Audio if selection.as_voice => MediaKind::Voice,
            MediaKind::Voice | MediaKind::Sticker => return Err(crate::chats::BAD_REQUEST),
            kind => kind,
        };
        files.push(OutgoingMedia { kind, path: file.path, mime: file.mime, ..Default::default() });
    }
    let first = files.first_mut().ok_or(crate::chats::BAD_REQUEST)?;
    let caption = selection.caption.trim();
    let mut prefix = None;
    if !caption.is_empty() {
        if matches!(first.kind, MediaKind::Audio | MediaKind::Voice) {
            prefix = Some(Outgoing::Text { body: caption.into(), entities: Vec::new() });
        } else {
            first.caption = Some(caption.into());
        }
    }
    let mut reply = selection.reply_to;
    let mut plan = Vec::new();
    for item in prefix.into_iter().chain(file_groups(account, chat, files)) {
        may_write(chat, &item, now)?;
        let reply_to = reply.take().filter(|_| may_reply(account, chat, &item));
        let options = SendOptions { reply_to, ..Default::default() };
        let (item, options) = sendable(account, chat, None, item, options, now)?;
        if matches!(item, Outgoing::Text { .. }) {
            plan.extend(pieces(account, chat, item, options));
        } else {
            plan.push((item, options));
        }
    }
    Ok(plan)
}

/// The messages, or albums, that something leaves as where one cannot hold all
/// of it. Only the first answers another message.
pub fn pieces(account: &Account, chat: &Chat, item: Outgoing, options: SendOptions) -> Vec<(Outgoing, SendOptions)> {
    let limits = chat.limits.as_ref();
    let items: Vec<Outgoing> = match item {
        Outgoing::Text { body, entities } => match limits.and_then(|limits| limits.text) {
            Some(limit) => {
                let pieces = crate::outbox::split_text(&body, &entities, limit);
                pieces.into_iter().map(|(body, entities)| Outgoing::Text { body, entities }).collect()
            }
            None => vec![Outgoing::Text { body, entities }],
        },
        Outgoing::Album { items } => file_groups(account, chat, items),
        item => vec![item],
    };
    let further = SendOptions {
        reply_to: None,
        quote: None,
        reply_chat: None,
        preview: None,
        effect: None,
        ..options.clone()
    };
    let with = std::iter::once(options).chain(std::iter::repeat(further));
    items.into_iter().zip(with).collect()
}

/// How a notification is kept silent. `suppress-sound` is the hint there is for
/// it, but it speaks of sound alone and a shell may not look at it. With this,
/// a silent notification also has a low urgency and does not say that it is of
/// a message, which is what a shell picks its sound and its vibration by.
pub const SILENT_WITHOUT_CATEGORY: bool = false;

/// Where something that notifies comes from, as far as there are switches for
/// it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    Message {
        account: String,
        /// Everything that is not a chat between two.
        group: bool,
        /// It mentions the user, or answers one of the user's messages.
        to_me: bool,
    },
    Call {
        account: String,
    },
}

impl Source {
    /// Whether the settings let it notify. An account that is silenced, or that
    /// is paused, is so for its calls too.
    pub fn allowed(&self, settings: &Settings) -> bool {
        let wanted = &settings.notifications;
        let (account, on) = match self {
            Source::Message { account, group, to_me } => {
                let of_its_kind = match wanted.groups {
                    _ if !group => true,
                    GroupNotifications::All => true,
                    GroupNotifications::Mentions => *to_me,
                    GroupNotifications::None => false,
                };
                (account, wanted.enabled && of_its_kind)
            }
            Source::Call { account } => (account, wanted.calls),
        };
        on && settings.notifies(account) && settings.connects(account)
    }
}

/// What has to be known to say whether a message notifies.
pub struct Facts<'a> {
    pub message: &'a Message,
    pub chat: &'a Chat,
    pub settings: &'a Settings,
    pub now: Timestamp,
    /// Its chat is on screen.
    pub focused: bool,
    /// It answers a message of the user's.
    pub answers_me: bool,
    /// Its conversation is here through another account too, which tells of it.
    pub mirrored: bool,
    /// A notification of another part of its album is there.
    pub album_shown: bool,
    /// It is not the first thing that comes with an invitation.
    pub invited_before: bool,
}

/// What is older than this when it comes does not ring any more: the device was
/// off, or without a network.
const LATE: Timestamp = 24 * 60 * 60 * 1000;

/// How a message that notifies is shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shown {
    pub source: Source,
    /// With its text, and the name of its chat.
    pub preview: bool,
    pub sound: bool,
    /// It was sent without a sound: it does not wake the screen either.
    pub quiet: bool,
    /// It puts right what is shown already.
    pub update: bool,
}

/// Whether a message notifies, and how.
pub fn notify_decision(facts: &Facts) -> Option<Shown> {
    let Facts { message, chat, settings, now, focused, answers_me, mirrored, album_shown, invited_before } = *facts;
    let invited = chat.membership == Membership::Invited;
    let says_nothing = match message.content {
        // Its network tells of an invitation with one.
        Content::Service(_) => !invited,
        Content::Notice { .. } | Content::Deleted => true,
        _ => false,
    };
    if message.outgoing || says_nothing || message.ts < now - LATE {
        return None;
    }
    // Of a topic its forum tells. An archived chat is not among these: it
    // notifies like any other. A mention in a muted one does not ring either.
    if chat.shape == shape::TOPIC || focused || mirrored || is_muted(chat, now) || (invited && invited_before) {
        return None;
    }
    let source = Source::Message {
        account: message.account.clone(),
        group: chat.kind != ChatKind::Direct,
        to_me: message.mention || answers_me,
    };
    let wanted = &settings.notifications;
    source.allowed(settings).then_some(Shown {
        source,
        preview: wanted.preview && !chat.locked,
        sound: wanted.sound && !message.silent && !album_shown,
        quiet: message.silent,
        update: album_shown,
    })
}

/// Whether a chat is silent at that time. A mute whose time has passed silences
/// nothing, whoever has not taken it away yet.
pub fn is_muted(chat: &Chat, now: Timestamp) -> bool {
    chat.muted && chat.muted_until.is_none_or(|until| until <= 0 || until > now)
}

/// Whether the service runs when it is the session that starts it.
pub fn starts_with_session(settings: &Settings) -> bool {
    settings.service.autostart && settings.service.background
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: Timestamp = 1_000_000;

    fn settings(changes: serde_json::Value) -> Settings {
        crate::settings::merged(&Settings::default(), &changes).unwrap()
    }

    fn chat(kind: ChatKind) -> Chat {
        Chat { account: "a".into(), id: "c".into(), kind, ..Default::default() }
    }

    #[test]
    fn a_selection_has_one_policy_for_captions_voice_and_documents() {
        use confluence_core::ipc::ChosenFile;
        use MediaKind::*;
        let account: Account = serde_json::from_value(json!({
            "id":"a", "label":"test", "protocol":"demo", "state":{"state":"online"}
        })).unwrap();
        let mut chat = chat(ChatKind::Direct);
        chat.caps = Some([cap::SEND_REPLY, cap::SEND_TEXT, cap::SEND_FILE, cap::SEND_AUDIO,
            cap::SEND_PHOTO, cap::SEND_VIDEO, cap::SEND_VOICE, cap::SEND_ALBUM].map(String::from).to_vec());
        chat.limits = Some(ChatLimits { album: Some(10), ..Default::default() });
        let pick = |kinds: &[MediaKind], as_files, as_voice| FileSelection {
            local_id: "local-files".into(),
            files: kinds.iter().enumerate().map(|(i, &kind)| ChosenFile {
                path: i.to_string(), mime: None, kind,
            }).collect(),
            as_files, as_voice, caption: "  words  ".into(), reply_to: Some("answer".into()),
        };
        let mixed = [Audio, Audio, Image, Video, File, Image];
        let plan = file_plan(&account, &chat, pick(&mixed, false, true), NOW).unwrap();
        assert_eq!(plan.len(), 6);
        assert!(matches!(&plan[0].0, Outgoing::Text { body, .. } if body == "words"));
        assert_eq!(plan[0].1.reply_to.as_deref(), Some("answer"));
        assert!(plan[1..].iter().all(|(_, opt)| opt.reply_to.is_none()));
        for (item, _) in &plan[1..3] {
            assert!(matches!(item, Outgoing::Media(m) if m.kind == Voice && m.caption.is_none()));
        }
        assert!(matches!(&plan[3].0, Outgoing::Album { items } if items.len() == 2));
        let plan = file_plan(&account, &chat, pick(&mixed, true, false), NOW).unwrap();
        assert_eq!(plan.len(), 3);
        assert!(matches!(&plan[1].0, Outgoing::Album { items } if items.len() == 2 && items.iter().all(|m| m.kind == Audio)));
        assert!(matches!(&plan[2].0, Outgoing::Album { items } if items.len() == 4 && items.iter().all(|m| m.kind == File)));
        assert!(file_plan(&account, &chat, pick(&[], false, false), NOW).is_err());
        let plan = file_plan(&account, &chat, pick(&[Image; 11], true, false), NOW).unwrap();
        assert!(matches!(&plan[0].0, Outgoing::Album { items } if items.len() == 10 && items[0].caption.as_deref() == Some("words")));
        assert!(matches!(&plan[1].0, Outgoing::Media(m) if m.kind == File && m.caption.is_none()));
        chat.limits.as_mut().unwrap().album = Some(100);
        let plan = file_plan(&account, &chat, pick(&[Image; 101], false, false), NOW).unwrap();
        assert!(matches!(&plan[0].0, Outgoing::Album { items } if items.len() == 100));
        assert!(matches!(&plan[1].0, Outgoing::Media(m) if m.kind == Image));
    }

    #[test]
    fn file_batches_obey_the_chat_and_keep_selection_order() {
        let account: Account = serde_json::from_value(json!({
            "id":"a", "label":"test", "protocol":"demo", "state":{"state":"online"}
        })).unwrap();
        let mut chat = chat(ChatKind::Direct);
        chat.caps = Some(vec![cap::SEND_ALBUM.into()]);
        let plan = |chat: &Chat, kinds: &[MediaKind]| {
            let items = kinds.iter().enumerate().map(|(i, &kind)| OutgoingMedia {
                kind, path: i.to_string(), ..Default::default()
            }).collect();
            let options = SendOptions { reply_to: Some("q".into()), ..Default::default() };
            let rows = pieces(&account, chat, Outgoing::Album { items }, options);
            let mut order = Vec::new();
            let mut lengths = Vec::new();
            for (i, (item, opt)) in rows.into_iter().enumerate() {
                assert_eq!(opt.reply_to.as_deref(), (i == 0).then_some("q"));
                let batch = match item {
                    Outgoing::Album { items } if items.len() > 1 => items,
                    Outgoing::Media(file) => vec![file],
                    _ => panic!("invalid attachment group"),
                };
                lengths.push(batch.len());
                order.extend(batch.into_iter().map(|file| file.path));
            }
            assert_eq!(order, (0..kinds.len()).map(|i| i.to_string()).collect::<Vec<_>>());
            lengths
        };
        use MediaKind::*;
        for limit in [10, 100] {
            chat.limits = Some(ChatLimits { album: Some(limit as u32), ..Default::default() });
            for count in [1, 2, limit - 1, limit, limit + 1, limit * 2 + 1] {
                let expected = vec![Image; count].chunks(limit).map(<[_]>::len).collect::<Vec<_>>();
                assert_eq!(plan(&chat, &vec![Image; count]), expected);
                assert_eq!(plan(&chat, &vec![File; count]), expected);
            }
        }
        assert_eq!(plan(&chat, &[Image, Video, File, Image, Audio, Audio, File]), [2, 1, 1, 2, 1]);
        chat.limits = Some(ChatLimits { album: Some(0), ..Default::default() });
        assert_eq!(plan(&chat, &[Image, Image]), [1, 1]);
        chat.limits = Some(ChatLimits { album: Some(100), ..Default::default() });
        chat.caps = Some(vec![cap::SEND_PHOTO.into()]);
        assert_eq!(plan(&chat, &[Image; 100]), vec![1; 100]);
    }

    fn message() -> Message {
        Message { account: "a".into(), chat: "c".into(), id: "m".into(), ts: NOW, ..Default::default() }
    }

    /// A message that came just now, of which nothing special is known.
    fn facts<'a>(message: &'a Message, chat: &'a Chat, settings: &'a Settings) -> Facts<'a> {
        Facts {
            message,
            chat,
            settings,
            now: NOW,
            focused: false,
            answers_me: false,
            mirrored: false,
            album_shown: false,
            invited_before: false,
        }
    }

    fn decide(settings: &Settings, chat: &Chat, message: &Message, focused: bool, answers_me: bool) -> Option<Shown> {
        notify_decision(&Facts { focused, answers_me, ..facts(message, chat, settings) })
    }

    #[test]
    fn each_switch_stops_what_it_says() {
        use ChatKind::*;
        let mention = Message { mention: true, ..message() };
        let own = Message { outgoing: true, ..message() };
        // The settings, the chat, the message, whether it is an answer, and
        // whether it notifies.
        let rows = [
            (json!({}), Direct, message(), false, true),
            (json!({}), Group, message(), false, true),
            (json!({}), Channel, message(), false, true),
            (json!({}), Direct, own, false, false),
            (json!({"notifications": {"enabled": false}}), Direct, message(), false, false),
            (json!({"notifications": {"enabled": false}}), Group, mention.clone(), true, false),
            (json!({"notifications": {"calls": false}}), Direct, message(), false, true),
            (json!({"notifications": {"groups": "mentions"}}), Direct, message(), false, true),
            (json!({"notifications": {"groups": "mentions"}}), Group, message(), false, false),
            (json!({"notifications": {"groups": "mentions"}}), Group, mention.clone(), false, true),
            (json!({"notifications": {"groups": "mentions"}}), Group, message(), true, true),
            (json!({"notifications": {"groups": "mentions"}}), Channel, message(), false, false),
            (json!({"notifications": {"groups": "none"}}), Direct, message(), false, true),
            (json!({"notifications": {"groups": "none"}}), Group, message(), false, false),
            (json!({"notifications": {"groups": "none"}}), Group, mention.clone(), false, false),
            (json!({"notifications": {"groups": "none"}}), Group, message(), true, false),
            (json!({"notifications": {"accounts": {"a": false}}}), Direct, message(), false, false),
            (json!({"notifications": {"accounts": {"b": false}}}), Direct, message(), false, true),
            (json!({"accounts": {"connect": {"a": false}}}), Direct, message(), false, false),
            (json!({"accounts": {"connect": {"b": false}}}), Direct, message(), false, true),
        ];
        for (changes, kind, message, answers_me, notifies) in rows {
            let decided = decide(&settings(changes.clone()), &chat(kind), &message, false, answers_me);
            assert_eq!(decided.is_some(), notifies, "{changes} {kind:?} {} {answers_me}", message.mention);
        }
    }

    #[test]
    fn a_chat_on_screen_or_muted_does_not_notify() {
        let (all, direct) = (Settings::default(), chat(ChatKind::Direct));
        assert!(decide(&all, &direct, &message(), true, false).is_none());
        let muted = |muted_until| Chat { muted: true, muted_until, ..chat(ChatKind::Group) };
        let ends = [(None, true), (Some(0), true), (Some(-1), true), (Some(NOW + 1), true), (Some(NOW), false), (Some(1), false)];
        for (until, silent) in ends {
            assert_eq!(is_muted(&muted(until), NOW), silent, "{until:?}");
            // A mention in a muted group is as silent as the rest of it.
            let mention = Message { mention: true, ..message() };
            assert_eq!(decide(&all, &muted(until), &mention, false, true).is_none(), silent, "{until:?}");
        }
        assert!(!is_muted(&Chat { muted_until: Some(NOW + 1), ..direct }, NOW));
    }

    #[test]
    fn notify_decision_has_a_row_for_each_rule() {
        let (all, bell) = (Settings::default(), |sound, quiet, update| Some((sound, quiet, update)));
        let of = |content| Message { content, ..message() };
        let service = || Content::Service(ServiceLine { text: "x".into(), ..Default::default() });
        let (direct, group) = (chat(ChatKind::Direct), chat(ChatKind::Group));
        let invited = Chat { membership: Membership::Invited, ..group.clone() };
        let topic = Chat { shape: shape::TOPIC.into(), ..group.clone() };
        type Change = fn(&mut Facts);
        // What it is about, the message, its chat, what else is so, and
        // whether it rings: with a sound, quietly, and over another one.
        type Case<'a> = (&'static str, Message, &'a Chat, Change, Option<(bool, bool, bool)>);
        let rows: Vec<Case> = vec![
            ("a message", message(), &direct, |_| {}, bell(true, false, false)),
            ("one of the user", Message { outgoing: true, ..message() }, &direct, |_| {}, None),
            ("what happened in a group", of(service()), &group, |_| {}, None),
            ("a word of the program", of(Content::Notice { body: "x".into() }), &direct, |_| {}, None),
            ("one that was deleted", of(Content::Deleted), &direct, |_| {}, None),
            ("a day old", message(), &direct, |facts| facts.now += LATE, bell(true, false, false)),
            ("older than a day", message(), &direct, |facts| facts.now += LATE + 1, None),
            ("on screen", message(), &direct, |facts| facts.focused = true, None),
            ("here through another account", message(), &direct, |facts| facts.mirrored = true, None),
            ("of a topic", message(), &topic, |_| {}, None),
            ("sent without a sound", Message { silent: true, ..message() }, &direct, |_| {}, bell(false, true, false)),
            ("a further part of an album", message(), &direct, |facts| facts.album_shown = true, bell(false, false, true)),
            ("an invitation", of(service()), &invited, |_| {}, bell(true, false, false)),
            ("more of the same", message(), &invited, |facts| facts.invited_before = true, None),
            ("not an invitation", message(), &group, |facts| facts.invited_before = true, bell(true, false, false)),
        ];
        for (what, message, chat, change, expected) in rows {
            let mut facts = facts(&message, chat, &all);
            change(&mut facts);
            let shown = notify_decision(&facts).map(|shown| (shown.sound, shown.quiet, shown.update));
            assert_eq!(shown, expected, "{what}");
        }
    }

    #[test]
    fn an_archived_chat_that_is_not_muted_notifies() {
        let archived = Chat { archived: true, ..chat(ChatKind::Direct) };
        assert!(decide(&Settings::default(), &archived, &message(), false, false).is_some());
    }

    #[test]
    fn an_archived_muted_chat_does_not() {
        let archived = Chat { archived: true, muted: true, ..chat(ChatKind::Direct) };
        assert!(decide(&Settings::default(), &archived, &message(), false, false).is_none());
    }

    #[test]
    fn a_mute_that_ended_notifies_again() {
        let (message, settings) = (message(), Settings::default());
        let chat = Chat { muted: true, muted_until: Some(NOW), ..chat(ChatKind::Direct) };
        let at = |now| notify_decision(&Facts { now, ..facts(&message, &chat, &settings) }).is_some();
        assert_eq!((at(NOW - 1), at(NOW), at(NOW + 1)), (false, true, true));
    }

    #[test]
    fn the_text_and_the_sound_can_be_kept_back() {
        let shown = |changes| {
            let shown = decide(&settings(changes), &chat(ChatKind::Direct), &message(), false, false).unwrap();
            (shown.preview, shown.sound)
        };
        assert_eq!(shown(json!({})), (true, true));
        assert_eq!(shown(json!({"notifications": {"preview": false}})), (false, true));
        assert_eq!(shown(json!({"notifications": {"sound": false}})), (true, false));
        let locked = Chat { locked: true, ..chat(ChatKind::Direct) };
        assert!(!decide(&Settings::default(), &locked, &message(), false, false).unwrap().preview);
    }

    #[test]
    fn calls_have_a_switch_of_their_own() {
        let call = Source::Call { account: "a".into() };
        for (changes, notifies) in [
            (json!({}), true),
            (json!({"notifications": {"enabled": false, "groups": "none"}}), true),
            (json!({"notifications": {"calls": false}}), false),
            (json!({"notifications": {"accounts": {"a": false}}}), false),
            (json!({"accounts": {"connect": {"a": false}}}), false),
        ] {
            assert_eq!(call.allowed(&settings(changes.clone())), notifies, "{changes}");
        }
    }

    #[test]
    fn the_session_starts_the_service_only_with_both_switches_on() {
        let rows = [(true, true, true), (false, true, false), (true, false, false), (false, false, false)];
        for (autostart, background, starts) in rows {
            let settings = settings(json!({"service": {"autostart": autostart, "background": background}}));
            assert_eq!(starts_with_session(&settings), starts, "{autostart} {background}");
        }
    }
}
