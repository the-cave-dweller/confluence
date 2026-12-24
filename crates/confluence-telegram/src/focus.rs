//! The chat on screen: who is there, how many, and whether anything of it was
//! missed. Also whether the account shows as online, which it does only while
//! a chat is looked at.
//!
//! All of it lasts as long as the chat stays on screen. Nothing here runs for
//! any other.

use std::sync::Arc;
use std::time::Duration;

use confluence_core::model::{Header, Presence, Timestamp};
use grammers_tl_types as tl;
use tokio::task::AbortHandle;

use crate::background::{self, Errand};
use crate::ids::ChatRef;
use crate::info::{self, Full};
use crate::link::Link;
use crate::peers::{Kind, Peer, Status, flag};
use crate::shared::{Shared, check, lock, now_ms};
use crate::{caps, config, screen};

/// How old the full information of the chat on screen may be.
const FRESH: Duration = Duration::from_secs(300);
/// How often what nobody tells is asked for: who is online in a large group,
/// and whether messages of it got lost.
const AGAIN: Duration = Duration::from_secs(60);
/// News of a chat come in bursts: this long after the first one it is asked.
const BURST: Duration = Duration::from_secs(3);
/// How long the server has to hear that nobody is here any more.
const LEAVING: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Focus {
    chat: Option<ChatRef>,
    task: Option<AbortHandle>,
    /// How many are online in the large group on screen, when last asked.
    online: Option<u32>,
    /// The chat about which something changed and is about to be asked for.
    asking: Option<i64>,
    /// What the server was told last of this account, and when.
    told: Option<(bool, Timestamp)>,
    /// The chat the account left while it was on screen, which goes away after.
    left: Option<i64>,
}

/// Row of the store's `state`: `Focus::left`, for when the program stops before
/// that chat goes away.
const LEFT: &str = "left_on_screen";

/// Keeps a chat that the account has left for as long as it is on screen, if
/// it is.
pub fn hold(shared: &Shared, chat: i64) -> bool {
    let mut focus = lock(&shared.focus);
    let here = focus.chat.is_some_and(|c| c.peer == chat);
    if here {
        focus.left = Some(chat);
        check("saving a chat", shared.store.set_number(LEFT, chat));
    }
    here
}

/// Takes the chat the account left while it was on screen, unless this is the
/// one there.
fn over(shared: &Shared, focus: &mut Focus) -> Option<i64> {
    let here = focus.chat.map(|c| c.peer);
    let left = focus.left.take_if(|left| here != Some(*left))?;
    check("saving a chat", shared.store.forget(LEFT));
    Some(left)
}

/// Lets that chat go, unless the account came back meanwhile.
fn let_go(shared: &Shared, left: Option<i64>) {
    if let Some(left) = left.filter(|left| shared.peer(*left).is_none_or(|p| p.is_out())) {
        shared.forget(left);
    }
}

/// Same, one that was still on screen when the program stopped.
pub fn restore(shared: &Shared) {
    let left = {
        let mut focus = lock(&shared.focus);
        if focus.left.is_none() {
            focus.left = check("reading the chat that was left", shared.store.number(LEFT));
        }
        over(shared, &mut focus)
    };
    let_go(shared, left);
}

/// The chat on screen, `None` for none.
pub fn focused(shared: &Shared) -> Option<i64> {
    lock(&shared.focus).chat.map(|c| c.peer)
}

/// Turns to another chat, and drops what was going on for the one before.
pub fn watch(shared: &Arc<Shared>, chat: Option<ChatRef>) {
    let mut focus = lock(&shared.focus);
    if let Some(task) = focus.task.take() {
        task.abort();
    }
    if focus.chat != chat {
        focus.online = None;
    }
    focus.chat = chat;
    let left = over(shared, &mut focus);
    let next = shared.clone();
    match chat {
        Some(chat) => {
            let task = shared.runtime.spawn(async move {
                tokio::join!(follow(&next, chat.peer), stay(&next), screen::keep(&next, chat.peer))
            });
            focus.task = Some(task.abort_handle());
        }
        None => drop(shared.runtime.spawn(async move { tell(&next).await })),
    }
    drop(focus);
    let_go(shared, left);
}

/// Drops what is going on, for good.
pub fn stop(shared: &Shared) {
    if let Some(task) = lock(&shared.focus).task.take() {
        task.abort();
    }
}

/// Keeps the header line of a chat true.
async fn follow(shared: &Arc<Shared>, id: i64) {
    show(shared, id);
    let Some(peer) = shared.peer(id) else { return };
    let link = background::connection(shared).await;
    drop(link);
    if config::is_old(shared) {
        shared.errand(Errand::Config);
    }
    if id != shared.me() && id != caps::SERVICE_CHAT {
        look_up(shared, id).await;
    }
    let large = matches!(peer.kind, Kind::Supergroup | Kind::Channel);
    loop {
        if large {
            // Messages of channels can get lost without a word.
            shared.errand(Errand::Refresh(id));
        }
        tokio::time::sleep(until_next(shared, id)).await;
        if peer.kind == Kind::Supergroup
            && let Ok(link) = shared.online()
        {
            count_online(shared, &link, id).await;
        }
        show(shared, id);
    }
}

/// Has the full information of a chat here, and shows what it says.
async fn look_up(shared: &Arc<Shared>, id: i64) {
    match info::full(shared, id, FRESH).await {
        Ok(full) => {
            if let Full::Channel(c) = &full
                && focused(shared) == Some(id)
            {
                lock(&shared.focus).online = c.online_count.map(|n| n.unsigned_abs());
            }
            show(shared, id);
        }
        Err(e) => log::info!("[telegram] reading about the chat on screen: {e:#}"),
    }
}

async fn count_online(shared: &Shared, link: &Link, id: i64) {
    let Ok(peer) = shared.input(id) else { return };
    match link.call_now(&tl::functions::messages::GetOnlines { peer }).await {
        Ok(tl::enums::ChatOnlines::Onlines(o)) => {
            let mut focus = lock(&shared.focus);
            if focus.chat.is_some_and(|c| c.peer == id) {
                focus.online = Some(o.onlines.unsigned_abs());
            }
        }
        Err(e) => log::info!("[telegram] asking who is online: {e}"),
    }
}

/// When to look again: at the latest when the person on screen stops being
/// online without a word. Once that has been shown there is nothing to wait for.
fn until_next(shared: &Shared, id: i64) -> Duration {
    let left = match shared.peer(id).and_then(|p| p.status) {
        Some(Status::Online { until }) => i64::from(until) * 1000 - now_ms(),
        _ => 0,
    };
    if left > 0 { Duration::from_millis(left as u64 + 500).min(AGAIN) } else { AGAIN }
}

// The header line

/// What the server says of somebody's presence, `now` in milliseconds.
pub fn presence(status: Status, now: Timestamp) -> Presence {
    let about = |about: &str, hidden: bool| {
        let about = if hidden { "hidden" } else { about };
        Presence { about: Some(about.into()), ..Presence::default() }
    };
    let gone = |since: i32| {
        Presence { online: Some(false), last_seen: Some(i64::from(since) * 1000), ..Presence::default() }
    };
    match status {
        Status::Online { .. } if status.is_online(now / 1000) => {
            Presence { online: Some(true), ..Presence::default() }
        }
        Status::Online { until } => gone(until),
        Status::Offline { since } => gone(since),
        Status::Recently { hidden } => about("recently", hidden),
        Status::Week { hidden } => about("week", hidden),
        Status::Month { hidden } => about("month", hidden),
        Status::LongAgo => about("long_ago", false),
    }
}

/// How many of these people are there now.
pub fn online(shared: &Shared, people: &[i64]) -> u32 {
    let now = now_ms() / 1000;
    let here = |id: &&i64| shared.peer(**id).and_then(|p| p.status).is_some_and(|s| s.is_online(now));
    people.iter().filter(here).count() as u32
}

/// The header line of a chat from what is here. `None` for one that has none:
/// the interface has fixed words for the chat with oneself, for bots and for
/// Telegram's own.
fn header(shared: &Shared, peer: &Peer, online: Option<u32>) -> Option<Header> {
    let line = Header { account: shared.account.clone(), chat: peer.id.to_string(), ..Header::default() };
    let count = |n: i32| u32::try_from(n).ok();
    let full = info::kept(shared, peer.id).map(|(full, _)| full);
    let now = now_ms();
    Some(match (peer.kind, &full) {
        (Kind::User, _) => {
            let told = caps::has_presence(shared, peer) && !peer.is(flag::DELETED);
            Header { presence: Some(presence(peer.status.filter(|_| told)?, now)), ..line }
        }
        (Kind::Group, Some(Full::Chat(c))) => {
            let members = caps::members(c);
            let there = self::online(shared, &members);
            let all = if members.is_empty() { peer.members.and_then(count) } else { Some(members.len() as u32) };
            Header { members: all, online: (!members.is_empty()).then_some(there), ..line }
        }
        (Kind::Group, _) => Header { members: peer.members.and_then(count), ..line },
        (kind, full) => {
            let told = match full {
                Some(Full::Channel(c)) => c.participants_count,
                _ => None,
            };
            let members = told.or(peer.members).and_then(count);
            let channel = kind == Kind::Channel;
            Header { members, online: online.filter(|_| !channel), subscribers: channel, ..line }
        }
    })
}

/// Shows the header line of the chat on screen.
fn show(shared: &Shared, id: i64) {
    let online = lock(&shared.focus).online;
    if let Some(header) = shared.peer(id).and_then(|peer| header(shared, &peer, online)) {
        shared.host.header(header);
    }
}

/// Somebody came or went. Shown right away where it can be seen.
pub fn seen(shared: &Shared, user: i64, status: Status) {
    if check("saving when somebody was here", shared.store.set_status(user, status)) {
        refresh(shared, user);
    }
}

/// Shows the header line again if it depends on this peer.
pub fn refresh(shared: &Shared, peer: i64) {
    let Some(chat) = focused(shared) else { return };
    let counted = || match shared.peer(chat).map(|p| p.kind) {
        Some(Kind::Group) => match info::kept(shared, chat) {
            Some((Full::Chat(c), _)) => caps::members(&c).contains(&peer),
            _ => false,
        },
        _ => false,
    };
    if chat == peer || counted() {
        show(shared, chat);
    }
}

/// Something about a peer is no longer what is here. For the chat on screen it
/// is asked for again.
pub fn changed(shared: &Arc<Shared>, peer: i64) {
    {
        let mut focus = lock(&shared.focus);
        if focus.asking == Some(peer) || focus.chat.is_none_or(|c| c.peer != peer) {
            return;
        }
        focus.asking = Some(peer);
    }
    let shared = shared.clone();
    shared.runtime.clone().spawn(async move {
        tokio::time::sleep(BURST).await;
        if is_due(&shared, peer) && shared.online().is_ok() {
            look_up(&shared, peer).await;
        }
    });
}

/// The burst of news about a chat is over. Tells whether it is still the one on
/// screen, and leaves alone what waits for another.
fn is_due(shared: &Shared, peer: i64) -> bool {
    let mut focus = lock(&shared.focus);
    focus.asking.take_if(|asked| *asked == peer);
    focus.chat.is_some_and(|c| c.peer == peer)
}

// Whether the account is online

/// What to tell the server of this account, if anything. `last`: what it was
/// told and how long ago.
fn next_status(focused: bool, allowed: bool, last: Option<(bool, Duration)>, every: Duration) -> Option<bool> {
    match (focused && allowed, last) {
        (true, Some((true, ago))) if ago < every => None,
        (true, _) => Some(true),
        // The phone gets no notifications while this account seems to be here.
        (false, Some((true, _))) => Some(false),
        (false, _) => None,
    }
}

fn how_often(shared: &Shared) -> Duration {
    shared.config().pick(false).online_every
}

/// Says again and again that the account is online, as long as a chat is on
/// screen.
async fn stay(shared: &Shared) {
    loop {
        drop(background::connection(shared).await);
        tell(shared).await;
        tokio::time::sleep(how_often(shared)).await;
    }
}

/// Tells the server whether the account is online, if it has to know.
pub async fn tell(shared: &Shared) {
    // One after the other, or an old word could arrive last.
    let _turn = shared.telling.lock().await;
    let Ok(link) = shared.online() else { return };
    let online = {
        let mut focus = lock(&shared.focus);
        let ago = |at: Timestamp| Duration::from_millis((now_ms() - at).max(0) as u64);
        let last = focus.told.map(|(online, at)| (online, ago(at)));
        let next = next_status(focus.chat.is_some(), shared.privacy().online, last, how_often(shared));
        let Some(online) = next else { return };
        // Noted first: once asked, the server may have heard it.
        focus.told = Some((online, now_ms()));
        online
    };
    if let Err(e) = link.call_now(&tl::functions::account::UpdateStatus { offline: !online }).await {
        log::info!("[telegram] telling whether the account is online: {e}");
    }
}

/// Takes leave before the connection is closed.
pub async fn leave(shared: &Shared) {
    let told = lock(&shared.focus).told.take_if(|(online, _)| *online).is_some();
    if told && let Ok(link) = shared.online() {
        let request = tl::functions::account::UpdateStatus { offline: true };
        let _ = tokio::time::timeout(LEAVING, link.call_now(&request)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::bench;

    const NOW: Timestamp = 1_700_000_000_000;
    const SECOND: i32 = 1_700_000_000;

    #[test]
    fn status_becomes_presence() {
        use tl::enums::UserStatus as S;
        let of = |status: S| {
            let p = presence(Status::of(&status), NOW);
            (p.online, p.last_seen, p.about)
        };
        let about = |about: &str| (None, None, Some(about.to_string()));
        let online = |expires| tl::types::UserStatusOnline { expires }.into();
        assert_eq!(of(online(SECOND + 60)), (Some(true), None, None));
        // Its time has passed without another word.
        assert_eq!(of(online(SECOND - 60)), (Some(false), Some(NOW - 60_000), None));
        let left = tl::types::UserStatusOffline { was_online: SECOND - 100 }.into();
        assert_eq!(of(left), (Some(false), Some(NOW - 100_000), None));
        assert_eq!(of(tl::types::UserStatusRecently { by_me: false }.into()), about("recently"));
        assert_eq!(of(tl::types::UserStatusLastWeek { by_me: false }.into()), about("week"));
        assert_eq!(of(tl::types::UserStatusLastMonth { by_me: false }.into()), about("month"));
        assert_eq!(of(S::Empty), about("long_ago"));
    }

    #[test]
    fn by_me_is_hidden() {
        for status in [
            tl::types::UserStatusRecently { by_me: true }.into(),
            tl::types::UserStatusLastWeek { by_me: true }.into(),
            tl::types::UserStatusLastMonth { by_me: true }.into(),
        ] {
            assert_eq!(presence(Status::of(&status), NOW).about.as_deref(), Some("hidden"));
        }
    }

    #[tokio::test]
    async fn focus_change_drops_the_old_task() {
        let b = bench("focus");
        let going_on = || lock(&b.shared.focus).task.clone();
        watch(&b.shared, Some(5.into()));
        let first = going_on().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!first.is_finished() && focused(&b.shared) == Some(5));
        lock(&b.shared.focus).online = Some(3);
        let trip = crate::peers::channel(9);
        watch(&b.shared, Some(trip.into()));
        let second = going_on().unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(first.is_finished() && !second.is_finished());
        // What was counted belongs to the chat before.
        assert_eq!((focused(&b.shared), lock(&b.shared.focus).online), (Some(trip), None));
        watch(&b.shared, None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(second.is_finished() && going_on().is_none() && focused(&b.shared).is_none());
    }

    #[tokio::test]
    async fn a_presence_that_is_over_is_not_watched() {
        let b = bench("until-next");
        let ana = 5;
        let wait = |left: i64| {
            let until = (now_ms() / 1000 + left) as i32;
            b.shared.store.set_status(ana, Status::Online { until }).unwrap();
            until_next(&b.shared, ana)
        };
        let soon = wait(20);
        assert!(soon > Duration::from_secs(18) && soon < Duration::from_secs(21), "{soon:?}");
        assert_eq!((wait(300), wait(-1), wait(-3600)), (AGAIN, AGAIN, AGAIN));
        b.shared.store.set_status(ana, Status::Recently { hidden: false }).unwrap();
        assert_eq!(until_next(&b.shared, ana), AGAIN);
    }

    #[tokio::test]
    async fn news_of_one_chat_do_not_hold_up_those_of_the_next() {
        let b = bench("asking");
        let (ana, trip) = (5, crate::peers::channel(9));
        let asking = || lock(&b.shared.focus).asking;
        changed(&b.shared, ana);
        assert_eq!(asking(), None);
        watch(&b.shared, Some(ana.into()));
        changed(&b.shared, ana);
        assert_eq!(asking(), Some(ana));
        watch(&b.shared, Some(trip.into()));
        changed(&b.shared, trip);
        assert_eq!(asking(), Some(trip));
        // The wait for the first one ends, and the second one still goes on.
        assert!(!is_due(&b.shared, ana) && asking() == Some(trip));
        assert!(is_due(&b.shared, trip) && asking().is_none());
    }

    #[test]
    fn the_status_follows_focus() {
        let every = Duration::from_secs(120);
        let ago = |online, seconds| Some((online, Duration::from_secs(seconds)));
        for (focused, allowed, last, expected) in [
            (true, true, None, Some(true)),
            (true, true, ago(true, 119), None),
            (true, true, ago(true, 120), Some(true)),
            (true, true, ago(false, 1), Some(true)),
            (false, true, ago(true, 1), Some(false)),
            (false, true, ago(false, 1), None),
            // Never seen here: nothing to take back.
            (false, true, None, None),
            (true, false, None, None),
            // Switched off while it showed.
            (true, false, ago(true, 1), Some(false)),
            (true, false, ago(false, 500), None),
        ] {
            assert_eq!(next_status(focused, allowed, last, every), expected, "{focused} {allowed} {last:?}");
        }
    }
}
