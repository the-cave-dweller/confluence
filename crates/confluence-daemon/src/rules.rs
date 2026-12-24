//! What the service does by itself and what the settings keep it from doing.
//! Nothing here reads a clock, a store or a file: whoever asks brings the
//! facts.

use confluence_core::model::*;
use confluence_core::rights;

/// What is answered to something that a chat, an account or this service does
/// not allow.
pub const NOT_IN_CHAT: &str = "Not supported in this chat";
pub const NOT_ON_ACCOUNT: &str = "Not supported by this account";
pub const NOT_SERVED: &str = "Not supported by this service";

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
}

/// How a message that notifies is shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shown {
    pub source: Source,
    /// With its text.
    pub preview: bool,
    pub sound: bool,
}

/// Whether a message notifies, and how.
pub fn notify_decision(facts: &Facts) -> Option<Shown> {
    let Facts { message, chat, settings, now, focused, answers_me, mirrored } = *facts;
    if message.outgoing || focused || mirrored || is_muted(chat, now) {
        return None;
    }
    let source = Source::Message {
        account: message.account.clone(),
        group: chat.kind != ChatKind::Direct,
        to_me: message.mention || answers_me,
    };
    let wanted = &settings.notifications;
    source.allowed(settings).then_some(Shown { source, preview: wanted.preview, sound: wanted.sound })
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

    fn message() -> Message {
        Message { account: "a".into(), chat: "c".into(), id: "m".into(), ..Default::default() }
    }

    fn decide(settings: &Settings, chat: &Chat, message: &Message, focused: bool, answers_me: bool) -> Option<Shown> {
        notify_decision(&Facts { message, chat, settings, now: NOW, focused, answers_me, mirrored: false })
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
    fn the_text_and_the_sound_can_be_kept_back() {
        let shown = |changes| {
            let shown = decide(&settings(changes), &chat(ChatKind::Direct), &message(), false, false).unwrap();
            (shown.preview, shown.sound)
        };
        assert_eq!(shown(json!({})), (true, true));
        assert_eq!(shown(json!({"notifications": {"preview": false}})), (false, true));
        assert_eq!(shown(json!({"notifications": {"sound": false}})), (true, false));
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
