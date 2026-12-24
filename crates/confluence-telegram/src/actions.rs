//! What the admins of a supergroup or channel did lately, as lines like those
//! a chat has about itself. They are handed out and never stored.

use std::collections::HashMap;

use anyhow::{Context, Result};
use confluence_core::backend::Refused;
use confluence_core::model::{Content, Delivery, Message, ServiceLine};
use grammers_tl_types as tl;
use tl::functions::channels;

use crate::link::Link;
use crate::manage::agreed;
use crate::peers::{self, Kind, ban, forbids};
use crate::shared::{Shared, lock};
use crate::{convert, errors, words};

const EVENTS: i32 = 50;
/// What the name of a line starts with. No message has such a name.
const PREFIX: &str = "log-";
/// The value of a line about a message that the spam filter took away.
const BY_FILTER: &str = "spam_filter";

/// By chat, which event took which message away.
pub type Filtered = HashMap<i64, HashMap<i64, i32>>;

fn log_request(shared: &Shared, chat: i64) -> Result<channels::GetAdminLog> {
    Ok(channels::GetAdminLog {
        channel: channel_of(shared, chat)?,
        q: String::new(),
        events_filter: None,
        admins: None,
        max_id: 0,
        min_id: 0,
        limit: EVENTS,
    })
}

fn channel_of(shared: &Shared, chat: i64) -> Result<tl::enums::InputChannel> {
    shared.input_channel(chat)?.context(Refused(words::NOT_FOR_THIS_CHAT.into()))
}

/// Kind, names, value and text of a line.
struct Line(&'static str, Vec<String>, Option<String>, String);

fn is_out(participant: &tl::enums::ChannelParticipant) -> bool {
    matches!(participant, tl::enums::ChannelParticipant::Banned(p)
        if forbids(Some(peers::bans(&p.banned_rights).0), ban::VIEW))
}

fn is_admin(participant: &tl::enums::ChannelParticipant) -> bool {
    use tl::enums::ChannelParticipant as P;
    matches!(participant, P::Admin(_) | P::Creator(_))
}

fn who_is(participant: &tl::enums::ChannelParticipant) -> i64 {
    use tl::enums::ChannelParticipant as P;
    match participant {
        P::Participant(p) => p.user_id,
        P::ParticipantSelf(p) => p.user_id,
        P::Creator(p) => p.user_id,
        P::Admin(p) => p.user_id,
        P::Banned(p) => peers::of(&p.peer),
        P::Left(p) => peers::of(&p.peer),
    }
}

/// The name of the setting that an event switched.
fn setting(action: &tl::enums::ChannelAdminLogEventAction) -> Option<&'static str> {
    use tl::enums::ChannelAdminLogEventAction as A;
    Some(match action {
        A::ChangeUsername(_) | A::ChangeUsernames(_) => "public_name",
        A::ToggleInvites(_) => "add_members",
        A::ToggleSignatures(_) | A::ToggleSignatureProfiles(_) => "signatures",
        A::DefaultBannedRights(_) => "member_rights",
        A::TogglePreHistoryHidden(_) => "history_for_new",
        A::ToggleSlowMode(_) => "slow_mode",
        A::ToggleNoForwards(_) => "protect",
        A::ChangeAvailableReactions(_) => "reactions",
        A::ToggleForum(_) => "topics",
        // Not the word that marks what the filter took away.
        A::ToggleAntiSpam(_) => "anti_spam",
        A::ChangeLinkedChat(_) => "linked",
        A::ChangeStickerSet(_) => "sticker_pack",
        A::ChangeEmojiStickerSet(_) => "emoji_pack",
        A::ToggleAutotranslation(_) => "auto_translate",
        A::ChangeLocation(_) => "location",
        A::ToggleGroupCallSetting(_) => "calls",
        A::ChangePeerColor(_) | A::ChangeProfilePeerColor(_) => "color",
        A::ChangeWallpaper(_) => "background",
        A::ChangeEmojiStatus(_) => "emoji_status",
        _ => return None,
    })
}

/// What became of a topic: its new name, or what was done with it.
fn topic_change(before: &tl::enums::ForumTopic, after: &tl::enums::ForumTopic) -> Option<String> {
    let (tl::enums::ForumTopic::Topic(before), tl::enums::ForumTopic::Topic(after)) = (before, after) else {
        return None;
    };
    let done = |was: bool, is: bool, on: &str, off: &str| (was != is).then(|| if is { on } else { off }.to_string());
    let renamed = (before.title != after.title).then(|| after.title.clone());
    renamed
        .or_else(|| done(before.closed, after.closed, "closed", "reopened"))
        .or_else(|| done(before.hidden, after.hidden, "hidden", "shown"))
}

fn line(shared: &Shared, chat: i64, event: &tl::types::ChannelAdminLogEvent) -> Line {
    use tl::enums::ChannelAdminLogEventAction as A;
    let who = shared.person(event.user_id);
    let group = if shared.peer(chat).is_some_and(|p| p.kind == Kind::Channel) { "channel" } else { "group" };
    let person = |participant: &tl::enums::ChannelParticipant| vec![shared.person(who_is(participant))];
    let plain = |kind: &'static str, text: String| Line(kind, Vec::new(), None, text);
    let other = |sentence: &str| Line("other", Vec::new(), None, words::fill(sentence, &who));
    match &event.action {
        A::ChangeTitle(a) => {
            let text = format!("{who} renamed the {group} to “{}”", a.new_value);
            Line("renamed", Vec::new(), Some(a.new_value.clone()), text)
        }
        A::ChangeAbout(_) => plain("description", format!("{who} changed the {group}'s description")),
        A::ChangePhoto(a) => match a.new_photo {
            tl::enums::Photo::Empty(_) => plain("picture_removed", format!("{who} removed the {group}'s picture")),
            _ => plain("picture", format!("{who} changed the {group}'s picture")),
        },
        A::ParticipantJoin => plain("joined", format!("{who} joined")),
        A::ParticipantJoinByInvite(_) => plain("joined_by_link", format!("{who} joined with an invite link")),
        A::ParticipantJoinByRequest(_) => {
            plain("joined_by_request", format!("{who} was accepted into the {group}"))
        }
        A::ParticipantLeave => plain("left", format!("{who} left")),
        A::ParticipantInvite(a) => {
            let people = person(&a.participant);
            let text = format!("{who} added {}", people[0]);
            Line("added", people, None, text)
        }
        A::ParticipantToggleBan(a) if is_out(&a.new_participant) && !is_out(&a.prev_participant) => {
            let people = person(&a.new_participant);
            let text = format!("{who} removed {}", people[0]);
            Line("removed", people, None, text)
        }
        A::ParticipantToggleAdmin(a) if is_admin(&a.new_participant) != is_admin(&a.prev_participant) => {
            let people = person(&a.new_participant);
            if is_admin(&a.new_participant) {
                let text = format!("{} is now an administrator", people[0]);
                return Line("promoted", people, None, text);
            }
            let text = format!("{} is no longer an administrator", people[0]);
            Line("demoted", people, None, text)
        }
        A::ParticipantToggleBan(_) | A::ParticipantToggleAdmin(_) => other(words::MEMBER_CHANGED),
        A::ExportedInviteEdit(_) | A::ExportedInviteRevoke(_) | A::ExportedInviteDelete(_) => {
            other(words::LINK_CHANGED)
        }
        A::UpdatePinned(a) => match &a.message {
            tl::enums::Message::Message(m) if m.pinned => {
                Line("pinned", Vec::new(), Some(m.id.to_string()), format!("{who} pinned a message"))
            }
            _ => other(words::SOMETHING_CHANGED),
        },
        A::EditMessage(_) => other(words::MESSAGE_EDITED),
        A::DeleteMessage(_) => {
            let by_filter = shared.config().is_spam_filter(event.user_id).then(|| BY_FILTER.to_string());
            Line("other", Vec::new(), by_filter, words::fill(words::MESSAGE_DELETED, &who))
        }
        A::ChangeHistoryTtl(a) => {
            let text = match a.new_value {
                0 => format!("{who} turned off disappearing messages"),
                seconds => format!("{who} set messages to disappear after {}", convert::period(seconds)),
            };
            Line("timer", Vec::new(), Some(a.new_value.to_string()), text)
        }
        A::CreateTopic(a) => {
            let title = match &a.topic {
                tl::enums::ForumTopic::Topic(topic) => topic.title.clone(),
                tl::enums::ForumTopic::Deleted(_) => String::new(),
            };
            let text = format!("{who} created the topic “{title}”");
            Line("topic_created", Vec::new(), Some(title), text)
        }
        A::EditTopic(a) => {
            let change = topic_change(&a.prev_topic, &a.new_topic);
            Line("topic_edited", Vec::new(), change, format!("{who} changed a topic"))
        }
        A::StartGroupCall(_) => plain("call_started", format!("{who} started a voice chat")),
        A::DiscardGroupCall(_) => plain("call_ended", "The voice chat ended".into()),
        action => match setting(action) {
            Some(name) => {
                let text = format!("{who} changed the {group}'s settings");
                Line("settings", Vec::new(), Some(name.into()), text)
            }
            None => other(words::SOMETHING_CHANGED),
        },
    }
}

/// The lines of a log, newest first, as it comes. Remembers what the spam
/// filter took away, until the next log of the same chat.
fn take_log(shared: &Shared, chat: i64, answer: &tl::enums::channels::AdminLogResults) -> Vec<Message> {
    let tl::enums::channels::AdminLogResults::Results(log) = answer;
    shared.learn(&log.users, &log.chats);
    let config = shared.config();
    let mut filtered = HashMap::new();
    let mut lines = Vec::new();
    for tl::enums::ChannelAdminLogEvent::Event(event) in &log.events {
        if let tl::enums::ChannelAdminLogEventAction::DeleteMessage(gone) = &event.action
            && config.is_spam_filter(event.user_id)
        {
            filtered.insert(event.id, gone.message.id());
        }
        let Line(kind, targets, value, text) = line(shared, chat, event);
        lines.push(Message {
            account: shared.account.clone(),
            chat: chat.to_string(),
            id: format!("{PREFIX}{}", event.id),
            sender: chat.to_string(),
            ts: i64::from(event.date) * 1000,
            content: Content::Service(ServiceLine {
                kind: kind.into(),
                actor: Some(event.user_id.to_string()),
                actor_name: Some(shared.person(event.user_id)),
                targets,
                value,
                text,
            }),
            status: Delivery::Read,
            order: event.id,
            ..Message::default()
        });
    }
    lock(&shared.filtered).insert(chat, filtered);
    lines
}

/// What was done in a supergroup or channel in the last two days.
pub async fn log(shared: &Shared, link: &Link, chat: i64) -> Result<Vec<Message>> {
    let answer = link.call(&log_request(shared, chat)?).await.map_err(errors::refused)?;
    Ok(take_log(shared, chat, &answer))
}

/// Says that a message, given by its line in the log, was no spam.
fn not_spam_request(shared: &Shared, chat: i64, row: &str) -> Result<channels::ReportAntiSpamFalsePositive> {
    let event = row.strip_prefix(PREFIX).and_then(|id| id.parse::<i64>().ok());
    let message = event.and_then(|event| lock(&shared.filtered).get(&chat)?.get(&event).copied());
    let msg_id = message.context(Refused(words::NOT_BY_THE_FILTER.into()))?;
    Ok(channels::ReportAntiSpamFalsePositive { channel: channel_of(shared, chat)?, msg_id })
}

pub async fn not_spam(shared: &Shared, link: &Link, chat: i64, row: &str) -> Result<()> {
    agreed(link.call(&not_spam_request(shared, chat, row)?).await.map_err(errors::refused)?)
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;
    use tl::enums::ChannelAdminLogEventAction as A;

    use super::*;
    use crate::config::Config;
    use crate::members::testing::{admin, banned, event, log as answer, plain};
    use crate::peers::channel;
    use crate::tests::{ANA, GROUP, bench, text, user};

    const FILTER: i64 = 77;

    fn of(m: &Message) -> &ServiceLine {
        let Content::Service(line) = &m.content else { panic!("{m:?}") };
        line
    }

    fn deleted(id: i32) -> A {
        tl::types::ChannelAdminLogEventActionDeleteMessage { message: text(id, ANA, "x").into() }.into()
    }

    #[tokio::test]
    async fn log_events_become_service_lines() {
        let b = bench("log-lines");
        b.shared.learn(&[user(6, "Bob").into()], &[]);
        let values = |prev_value: &str, new_value: &str| (prev_value.to_string(), new_value.to_string());
        let (prev_value, new_value) = values("Trip", "Trips");
        let title = tl::types::ChannelAdminLogEventActionChangeTitle { prev_value, new_value }.into();
        let (prev_value, new_value) = values("a", "b");
        let about = tl::types::ChannelAdminLogEventActionChangeAbout { prev_value, new_value }.into();
        let ban = |prev_participant, new_participant| {
            tl::types::ChannelAdminLogEventActionParticipantToggleBan { prev_participant, new_participant }
        };
        let role = |prev_participant, new_participant| {
            tl::types::ChannelAdminLogEventActionParticipantToggleAdmin { prev_participant, new_participant }
        };
        let boss = || admin(6, 1, None);
        let added = tl::types::ChannelAdminLogEventActionParticipantInvite { participant: plain(6, None) };
        let timer = tl::types::ChannelAdminLogEventActionChangeHistoryTtl { prev_value: 0, new_value: 86_400 };
        let slow = tl::types::ChannelAdminLogEventActionToggleSlowMode { prev_value: 0, new_value: 30 };
        let pinned = tl::types::Message { pinned: true, ..text(12, ANA, "x") };
        let pinned = tl::types::ChannelAdminLogEventActionUpdatePinned { message: pinned.into() };
        /// What happened, its name, who and what it was about, and the line.
        type Told<'a> = (A, &'a str, &'a [&'a str], Option<&'a str>, &'a str);
        let expected: [Told; 13] = [
            (title, "renamed", &[], Some("Trips"), "Ana renamed the group to “Trips”"),
            (about, "description", &[], None, "Ana changed the group's description"),
            (A::ParticipantJoin, "joined", &[], None, "Ana joined"),
            (A::ParticipantLeave, "left", &[], None, "Ana left"),
            (added.into(), "added", &["Bob"], None, "Ana added Bob"),
            (ban(plain(6, None), banned(6, 1, 0)).into(), "removed", &["Bob"], None, "Ana removed Bob"),
            (ban(plain(6, None), banned(6, 2, 0)).into(), "other", &[], None, "Ana changed what a member can do"),
            (role(plain(6, None), boss()).into(), "promoted", &["Bob"], None, "Bob is now an administrator"),
            (role(boss(), plain(6, None)).into(), "demoted", &["Bob"], None, "Bob is no longer an administrator"),
            (role(boss(), admin(6, 9, None)).into(), "other", &[], None, "Ana changed what a member can do"),
            (timer.into(), "timer", &[], Some("86400"), "Ana set messages to disappear after 1 day"),
            (slow.into(), "settings", &[], Some("slow_mode"), "Ana changed the group's settings"),
            (pinned.into(), "pinned", &[], Some("12"), "Ana pinned a message"),
        ];
        let events = expected.iter().enumerate().map(|(i, (action, ..))| event(100 - i as i64, ANA, action.clone()));
        let lines = take_log(&b.shared, channel(9), &answer(events.collect()));
        assert_eq!(lines.len(), expected.len());
        for (m, (_, kind, targets, value, text)) in lines.iter().zip(&expected) {
            let line = of(m);
            assert_eq!((line.kind.as_str(), line.value.as_deref(), line.text.as_str()), (*kind, *value, *text));
            assert!(line.targets.iter().map(String::as_str).eq(targets.iter().copied()), "{line:?}");
            assert_eq!((line.actor.as_deref(), line.actor_name.as_deref()), (Some("5"), Some("Ana")));
        }
        assert_eq!((lines[0].id.as_str(), lines[0].ts), ("log-100", 1_700_000_100_000));
        // They are looked at, and are no part of the chat.
        assert!(b.host.get_message("", &channel(9).to_string(), "log-100").is_none());
        let request = log_request(&b.shared, channel(9)).unwrap();
        assert_eq!((request.limit, request.q.as_str(), request.max_id), (50, "", 0));
        assert!(log_request(&b.shared, GROUP).is_err());
    }

    #[tokio::test]
    async fn an_unknown_action_is_other_with_text() {
        let b = bench("log-other");
        let edited = tl::types::ChannelAdminLogEventActionEditMessage {
            prev_message: text(3, ANA, "a").into(),
            new_message: text(3, ANA, "b").into(),
        };
        let stopped = tl::types::ChannelAdminLogEventActionStopPoll { message: text(4, ANA, "x").into() };
        let link = tl::types::ChannelAdminLogEventActionExportedInviteDelete {
            invite: tl::enums::ExportedChatInvite::ChatInvitePublicJoinRequests,
        };
        let events = vec![event(3, ANA, stopped.into()), event(2, ANA, link.into()), event(1, ANA, edited.into())];
        let lines = take_log(&b.shared, channel(9), &answer(events));
        let told: Vec<_> = lines.iter().map(|m| (of(m).kind.as_str(), of(m).text.as_str())).collect();
        assert_eq!(told, [
            ("other", words::SOMETHING_CHANGED),
            ("other", "Ana changed an invitation link"),
            ("other", "Ana edited a message"),
        ]);
    }

    #[tokio::test]
    async fn only_the_filters_rows_are_marked() {
        let b = bench("log-filter");
        b.shared.set_config(Config::with_spam_filter(FILTER));
        let switch = tl::types::ChannelAdminLogEventActionToggleAntiSpam { new_value: true };
        let events = vec![event(3, FILTER, deleted(12)), event(2, ANA, deleted(11)), event(1, ANA, switch.into())];
        let lines = take_log(&b.shared, channel(9), &answer(events));
        let marked: Vec<_> = lines.iter().map(|m| of(m).value.as_deref() == Some(BY_FILTER)).collect();
        assert_eq!(marked, [true, false, false]);
        assert_eq!(of(&lines[1]).text, "Ana deleted a message");
    }

    #[tokio::test]
    async fn not_spam_names_the_removed_message() {
        let b = bench("log-not-spam");
        b.shared.set_config(Config::with_spam_filter(FILTER));
        let events = vec![event(3, FILTER, deleted(12)), event(2, ANA, deleted(11))];
        take_log(&b.shared, channel(9), &answer(events));
        let asked = |chat: i64, row: &str| not_spam_request(&b.shared, chat, row);
        assert_eq!(asked(channel(9), "log-3").unwrap().msg_id, 12);
        for (chat, row) in [(channel(9), "log-2"), (channel(9), "log-9"), (channel(9), "12"), (channel(8), "log-3")] {
            let e = asked(chat, row).unwrap_err();
            assert_eq!(e.downcast_ref::<Refused>().unwrap().0, words::NOT_BY_THE_FILTER, "{row}");
        }
        // Another log of the chat takes its place.
        take_log(&b.shared, channel(9), &answer(Vec::new()));
        assert!(asked(channel(9), "log-3").is_err());
    }
}
