//! Chats kept silent, and until when.
//!
//! The server has one record of notification settings for each chat, and how
//! long the chat stays silent is one number in it. Who writes that number sends
//! the whole record, so what came last is kept as it came. Nobody says when the
//! time is over: `run` looks at the clock.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, bail};
use confluence_core::model::Timestamp;
use grammers_tl_types as tl;
use tl::{Deserializable, Serializable};
use tokio::sync::Notify;

use crate::ids::{ChatRef, Thread};
use crate::link::Link;
use crate::shared::{Shared, check, lock, now_ms};
use crate::{errors, manage, words};

/// The date that stands for no end.
const FOR_EVER: i32 = i32::MAX;
/// The clock of a wait stands still while the device sleeps, so the time of day
/// is looked at this often.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// Whether notification settings keep a chat silent at this moment, and until
/// when if that has an end. `None` leaves it to the default of its kind.
///
/// Their field `silent` is about something else: whether what one writes there
/// goes out without a sound.
pub fn silence(settings: &tl::enums::PeerNotifySettings, now: Timestamp) -> Option<(bool, Option<Timestamp>)> {
    let tl::enums::PeerNotifySettings::Settings(s) = settings;
    let until = s.mute_until?;
    let end = i64::from(until) * 1000;
    Some(if end <= now { (false, None) } else { (true, (until != FOR_EVER).then_some(end)) })
}

/// The settings kept of a chat.
pub fn read(body: &[u8]) -> Option<tl::enums::PeerNotifySettings> {
    // Written by another version of the program they are as good as none.
    tl::enums::PeerNotifySettings::from_bytes(body).ok()
}

/// Takes over the settings of a chat or topic, whoever changed them.
pub fn arrived(shared: &Shared, chat: ChatRef, settings: &tl::enums::PeerNotifySettings) {
    if chat.thread.is_none() {
        check("saving a chat", shared.store.set_notify(chat.peer, &settings.to_bytes()));
        return shared.update_known_chat(chat.peer, |_| {});
    }
    // A topic without a word of its own does what the forum does.
    let forum = || shared.host.get_chat(&shared.account, &chat.peer.to_string());
    let silence = silence(settings, now_ms())
        .unwrap_or_else(|| forum().map_or((false, None), |forum| (forum.muted, forum.muted_until)));
    shared.update_part(chat, |c| (c.muted, c.muted_until) = silence);
}

// Changing it

/// Whose settings these are: those of a chat or of a topic in it.
fn scope(shared: &Shared, chat: ChatRef) -> Result<tl::enums::InputNotifyPeer> {
    let peer = shared.input(chat.peer)?;
    Ok(match chat.thread {
        None => tl::types::InputNotifyPeer { peer }.into(),
        Some(Thread::Message(top_msg_id)) => tl::types::InputNotifyForumTopic { peer, top_msg_id }.into(),
        Some(Thread::Person(_)) => bail!(words::NOT_FOR_THIS_KIND),
    })
}

/// When a mute ends, as the server counts: `None` ends it now, zero never.
fn end_of(until: Option<Timestamp>) -> i32 {
    match until {
        None => 0,
        Some(0) => FOR_EVER,
        // Not a moment before what was asked for.
        Some(at) => i32::try_from(at.saturating_add(999) / 1000).unwrap_or(FOR_EVER),
    }
}

/// The same settings with another end. All that is known goes back as it came:
/// what is left out is reset.
fn request(
    peer: tl::enums::InputNotifyPeer,
    settings: &tl::enums::PeerNotifySettings,
) -> tl::functions::account::UpdateNotifySettings {
    let tl::enums::PeerNotifySettings::Settings(s) = settings.clone();
    let settings = tl::types::InputPeerNotifySettings {
        show_previews: s.show_previews,
        silent: s.silent,
        mute_until: s.mute_until,
        // Of the sounds kept by kind of device, the one for computers.
        sound: s.other_sound,
        stories_muted: s.stories_muted,
        stories_hide_sender: s.stories_hide_sender,
        stories_sound: s.stories_other_sound,
    };
    tl::functions::account::UpdateNotifySettings { peer, settings: settings.into() }
}

fn ending(settings: &tl::enums::PeerNotifySettings, until: Option<Timestamp>) -> tl::enums::PeerNotifySettings {
    let tl::enums::PeerNotifySettings::Settings(s) = settings.clone();
    tl::types::PeerNotifySettings { mute_until: Some(end_of(until)), ..s }.into()
}

/// Keeps a chat or topic silent until then, on every device.
pub async fn set(shared: &Shared, link: &Link, chat: ChatRef, until: Option<Timestamp>) -> Result<()> {
    let peer = scope(shared, chat)?;
    let known = if chat.thread.is_none() { shared.store.listed(chat.peer)?.notify } else { None };
    let known = match known.as_deref().and_then(read) {
        Some(known) => known,
        // Asked first, or its sound would be lost.
        None => {
            let ask = tl::functions::account::GetNotifySettings { peer: peer.clone() };
            link.call(&ask).await.map_err(errors::refused)?
        }
    };
    let settings = ending(&known, until);
    manage::agreed(link.call(&request(peer, &settings)).await.map_err(errors::refused)?)?;
    arrived(shared, chat, &settings);
    Ok(())
}

// The end of it

/// When chats stop being silent.
#[derive(Default)]
pub struct Ends {
    at: Mutex<HashMap<ChatRef, Timestamp>>,
    news: Notify,
}

impl Ends {
    pub fn set(&self, chat: ChatRef, end: Option<Timestamp>) {
        let before = match end {
            Some(end) => lock(&self.at).insert(chat, end),
            None => lock(&self.at).remove(&chat),
        };
        if end.is_some() && before != end {
            self.news.notify_one();
        }
    }

    fn next(&self) -> Option<Timestamp> {
        lock(&self.at).values().min().copied()
    }

    /// The chats whose time is over, each of them once.
    fn over(&self, now: Timestamp) -> Vec<ChatRef> {
        lock(&self.at).extract_if(|_, end| *end <= now).map(|(chat, _)| chat).collect()
    }
}

/// Shows the chats whose time is over as they are now.
fn end(shared: &Shared, now: Timestamp) {
    for chat in shared.mutes.over(now) {
        match chat.thread {
            None => shared.update_known_chat(chat.peer, |_| {}),
            Some(_) => shared.update_part(chat, |c| (c.muted, c.muted_until) = (false, None)),
        }
    }
}

/// Notes the ends that were known when the program stopped.
fn restore(shared: &Shared) {
    for (chat, body) in check("reading the chats", shared.store.all_notify()) {
        let Some(tl::enums::PeerNotifySettings::Settings(s)) = read(&body) else { continue };
        let end = s.mute_until.filter(|until| *until > 0 && *until != FOR_EVER);
        shared.mutes.set(chat.into(), end.map(|until| i64::from(until) * 1000));
    }
}

/// Lets chats speak again when their time comes, for as long as the account is
/// here.
pub async fn run(shared: Arc<Shared>) {
    restore(&shared);
    loop {
        end(&shared, now_ms());
        let heard = shared.mutes.news.notified();
        match shared.mutes.next() {
            None => heard.await,
            Some(at) => {
                let left = Duration::from_millis((at - now_ms()).max(1) as u64);
                let _ = tokio::time::timeout(left.min(LOOK_AGAIN), heard).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;
    use confluence_core::model::Chat;

    use super::*;
    use crate::peers::{self, channel};
    use crate::tests::{ANA, bench};

    fn none() -> tl::types::PeerNotifySettings {
        tl::types::PeerNotifySettings::from_bytes(&[0; 4]).unwrap()
    }

    fn until(mute_until: i32) -> tl::enums::PeerNotifySettings {
        tl::types::PeerNotifySettings { mute_until: Some(mute_until), ..none() }.into()
    }

    fn written(settings: &tl::enums::PeerNotifySettings) -> tl::types::InputPeerNotifySettings {
        let peer = tl::enums::InputNotifyPeer::InputNotifyUsers;
        let tl::enums::InputPeerNotifySettings::Settings(s) = request(peer, settings).settings;
        s
    }

    #[test]
    fn mute_until_a_date_is_in_seconds() {
        assert_eq!((end_of(None), end_of(Some(0))), (0, i32::MAX));
        assert_eq!((end_of(Some(1_700_000_000_000)), end_of(Some(1_700_000_000_001))), (1_700_000_000, 1_700_000_001));
        // Further away than the server can count is for ever.
        assert_eq!(end_of(Some(Timestamp::MAX)), i32::MAX);
        let settings = ending(&none().into(), Some(1_700_000_000_000));
        assert_eq!(written(&settings).mute_until, Some(1_700_000_000));
        assert_eq!(silence(&settings, 1_699_999_999_999), Some((true, Some(1_700_000_000_000))));
        assert_eq!(silence(&until(i32::MAX), 1_700_000_000_000), Some((true, None)));
        assert_eq!(silence(&none().into(), 0), None);
    }

    #[test]
    fn a_mute_keeps_the_sound() {
        let known = tl::types::PeerNotifySettings {
            show_previews: Some(false),
            silent: Some(true),
            other_sound: Some(tl::types::NotificationSoundRingtone { id: 7 }.into()),
            android_sound: Some(tl::enums::NotificationSound::Default),
            stories_muted: Some(true),
            stories_hide_sender: Some(true),
            stories_other_sound: Some(tl::enums::NotificationSound::None),
            ..none()
        };
        let sent = written(&ending(&known.clone().into(), Some(0)));
        let expected = tl::types::InputPeerNotifySettings {
            show_previews: Some(false),
            silent: Some(true),
            mute_until: Some(i32::MAX),
            sound: known.other_sound.clone(),
            stories_muted: Some(true),
            stories_hide_sender: Some(true),
            stories_sound: known.stories_other_sound.clone(),
        };
        assert_eq!(sent, expected);
        // What one writes there in silence does not make the chat silent.
        assert_eq!(silence(&ending(&known.into(), None), 1), Some((false, None)));
    }

    #[tokio::test]
    async fn a_passed_mute_reads_as_unmuted() {
        let b = bench("mute-over");
        b.shared.update_chat(ANA, |_| {});
        let muted = || b.shared.host.get_chat("", "5").map(|c| (c.muted, c.muted_until)).unwrap();
        let soon = (now_ms() / 1000 + 100) as i32;
        arrived(&b.shared, ANA.into(), &until(soon));
        let at = i64::from(soon) * 1000;
        assert_eq!(muted(), (true, Some(at)));
        assert_eq!(b.shared.mutes.next(), Some(at));
        // Not a moment too soon, and once.
        end(&b.shared, at - 1);
        assert_eq!((muted(), b.shared.mutes.next()), ((true, Some(at)), Some(at)));
        // The time passes: nobody says anything.
        b.shared.store.set_notify(ANA, &until(1_700_000_000).to_bytes()).unwrap();
        end(&b.shared, at);
        assert_eq!((muted(), b.shared.mutes.next()), ((false, None), None));

        // One that has no end needs no clock.
        arrived(&b.shared, ANA.into(), &until(i32::MAX));
        assert_eq!((muted(), b.shared.mutes.next()), ((true, None), None));
    }

    #[tokio::test]
    async fn a_mute_ends_once_whatever_is_known_of_the_chat() {
        let b = bench("mute-once");
        b.shared.update_chat(ANA, |_| {});
        let muted = |chat: &str| b.host.get_chat("", chat).map(|c| (c.muted, c.muted_until)).unwrap();
        let soon = (now_ms() / 1000 + 100) as i32;
        let at = i64::from(soon) * 1000;
        // Until then, and after that as its kind, of which nothing is known.
        arrived(&b.shared, ANA.into(), &until(soon));
        arrived(&b.shared, ANA.into(), &none().into());
        assert_eq!((muted("5"), b.shared.mutes.next()), ((true, Some(at)), Some(at)));
        let past = now_ms() - 1;
        b.shared.update_chat(ANA, |c| c.muted_until = Some(past));
        assert_eq!((muted("5"), b.shared.mutes.next()), ((false, None), None));
        // Where its kind is silent the end is the end of the other mute only.
        b.shared.set_muted_by_default(peers::Kind::User, true);
        b.shared.update_chat(ANA, |c| (c.muted, c.muted_until) = (true, Some(past)));
        assert_eq!((muted("5"), b.shared.mutes.next()), ((true, None), None));

        // One kept on this device is not this clock's, nor is that of a chat
        // nobody has told about.
        let here = Chat { id: "5".into(), muted: true, muted_here: true, muted_until: Some(past), ..Chat::default() };
        b.host.upsert_chat(here);
        b.shared.store.set_notify(ANA, &[]).unwrap();
        b.shared.update_chat(ANA, |_| {});
        b.shared.update_chat(-77, |c| (c.muted, c.muted_until) = (true, Some(past)));
        assert_eq!((muted("5"), b.shared.mutes.next()), ((true, Some(past)), None));
    }

    #[tokio::test]
    async fn a_mute_ends_by_itself_also_after_a_restart() {
        let b = bench("mute-restart");
        b.shared.update_chat(ANA, |_| {});
        let muted = || b.shared.host.get_chat("", "5").unwrap().muted;
        // As it was left, one second before its end.
        b.shared.store.set_notify(ANA, &until((now_ms() / 1000 + 1) as i32).to_bytes()).unwrap();
        b.shared.update_known_chat(ANA, |_| {});
        b.shared.mutes.set(ANA.into(), None);
        assert!(muted());
        let lane = tokio::spawn(run(b.shared.clone()));
        let over = async {
            while muted() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), over).await.unwrap();
        lane.abort();
    }

    #[tokio::test]
    async fn a_topic_uses_its_own_scope() {
        let b = bench("mute-topic");
        let forum = channel(9);
        let topic = ChatRef { peer: forum, thread: Some(Thread::Message(77)) };
        let own = |chat| scope(&b.shared, chat).unwrap();
        assert!(matches!(own(forum.into()), tl::enums::InputNotifyPeer::Peer(_)));
        let tl::enums::InputNotifyPeer::InputNotifyForumTopic(of) = own(topic) else { panic!("not a topic") };
        assert_eq!((of.top_msg_id, of.peer), (77, b.shared.input(forum).unwrap()));
        assert!(scope(&b.shared, ChatRef { thread: Some(Thread::Person(5)), ..topic }).is_err());

        // The chat of the topic falls silent and the forum does not.
        b.shared.update_chat(forum, |_| {});
        let name = topic.to_string();
        b.host.upsert_chat(Chat { id: name.clone(), ..Chat::default() });
        let muted = |chat: &str| b.host.get_chat("", chat).unwrap().muted;
        arrived(&b.shared, topic, &until(i32::MAX));
        assert!(muted(&name) && !muted(&forum.to_string()));
        // Without a word of its own it does what the forum does.
        arrived(&b.shared, topic, &none().into());
        assert!(!muted(&name));
        arrived(&b.shared, forum.into(), &until(i32::MAX));
        arrived(&b.shared, topic, &none().into());
        assert!(muted(&name));
    }

    #[tokio::test]
    async fn chats_follow_the_default_of_their_kind_once_it_is_known() {
        let b = bench("mute-default");
        b.shared.update_chat(ANA, |c| c.muted = true);
        let muted = || b.shared.host.get_chat("", "5").unwrap().muted;
        // Before the server has said anything nothing is made up.
        arrived(&b.shared, ANA.into(), &none().into());
        assert!(muted());
        assert!(b.shared.set_muted_by_default(peers::Kind::User, false));
        assert!(!b.shared.set_muted_by_default(peers::Kind::User, false));
        b.shared.update_known_chat(ANA, |_| {});
        assert!(!muted());
        assert_eq!(b.shared.store.number("muted_people").unwrap(), Some(0));
    }
}
