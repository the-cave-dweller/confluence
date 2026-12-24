//! The full information about a peer: asked for once, kept, and asked for
//! again only when it is old or known to have changed and somebody needs it.
//!
//! The server limits these requests hard. They go one at a time, never over a
//! list, and only for the chat on screen or what the user asks about.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::{Deserializable, Serializable};

use crate::background::PAUSE;
use crate::link::{Link, Pauses, explain};
use crate::origin;
use crate::peers::{self, Kind, Peer, flag};
use crate::shared::{Shared, check, now_ms};
use crate::store::Origin;
use crate::{focus, words};

#[derive(Clone, Debug, PartialEq)]
pub enum Full {
    User(Box<tl::types::UserFull>),
    Chat(Box<tl::types::ChatFull>),
    Channel(Box<tl::types::ChannelFull>),
}

impl Full {
    fn from_user(full: tl::enums::UserFull) -> Self {
        let tl::enums::UserFull::Full(u) = full;
        Full::User(Box::new(u))
    }

    fn from_chat(full: tl::enums::ChatFull) -> Option<Self> {
        match full {
            tl::enums::ChatFull::Full(c) => Some(Full::Chat(Box::new(c))),
            tl::enums::ChatFull::ChannelFull(c) => Some(Full::Channel(Box::new(c))),
            tl::enums::ChatFull::CommunityFull(_) => None,
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        match self.clone() {
            Full::User(u) => tl::enums::UserFull::Full(*u).to_bytes(),
            Full::Chat(c) => tl::enums::ChatFull::Full(*c).to_bytes(),
            Full::Channel(c) => tl::enums::ChatFull::ChannelFull(*c).to_bytes(),
        }
    }

    fn from_bytes(peer: i64, bytes: &[u8]) -> Option<Self> {
        // One written by another version of the program is as good as none.
        if peer > 0 {
            tl::enums::UserFull::from_bytes(bytes).ok().map(Full::from_user)
        } else {
            tl::enums::ChatFull::from_bytes(bytes).ok().and_then(Full::from_chat)
        }
    }

    /// After how many seconds messages there go away.
    pub fn ttl(&self) -> Option<u32> {
        let ttl = match self {
            Full::User(u) => u.ttl_period,
            Full::Chat(c) => c.ttl_period,
            Full::Channel(c) => c.ttl_period,
        };
        ttl.and_then(|s| u32::try_from(s).ok()).filter(|s| *s > 0)
    }

    /// The newest of its pinned messages.
    pub fn pinned(&self) -> Option<i32> {
        let pinned = match self {
            Full::User(u) => u.pinned_msg_id,
            Full::Chat(c) => c.pinned_msg_id,
            Full::Channel(c) => c.pinned_msg_id,
        };
        pinned.filter(|id| *id > 0)
    }
}

/// What is here about a peer, and whether it has changed since.
pub fn kept(shared: &Shared, peer: i64) -> Option<(Full, bool)> {
    let kept = check("reading what is known of a peer", shared.store.full(peer))?;
    Some((Full::from_bytes(peer, &kept.body)?, kept.stale))
}

/// The copy that is here, if it is young enough and still true.
fn fresh(shared: &Shared, peer: i64, max_age: Duration) -> Option<Full> {
    let kept = check("reading what is known of a peer", shared.store.full(peer))?;
    let age = now_ms() - kept.fetched;
    if kept.stale || !(0..=max_age.as_millis() as i64).contains(&age) {
        return None;
    }
    Full::from_bytes(peer, &kept.body)
}

/// Everything about a peer, from here when it is younger than `max_age` and
/// from the server otherwise.
pub async fn full(shared: &Arc<Shared>, peer: i64, max_age: Duration) -> Result<Full> {
    if let Some(full) = fresh(shared, peer, max_age) {
        return Ok(full);
    }
    let _turn = shared.careful.lock().await;
    // Whoever had the turn before may have asked for the same.
    if let Some(full) = fresh(shared, peer, max_age) {
        return Ok(full);
    }
    let link = shared.online()?;
    let answer = ask(shared, &link, peer).await;
    tokio::time::sleep(PAUSE).await;
    match answer {
        Ok(Some(full)) => {
            keep(shared, peer, &full)?;
            Ok(full)
        }
        Ok(None) => anyhow::bail!(words::NOT_FOR_THIS_KIND),
        Err(e) => {
            if e.is("CHANNEL_PRIVATE") {
                shut_out(shared, peer);
            }
            Err(explain(e))
        }
    }
}

async fn ask(shared: &Shared, link: &Link, id: i64) -> Result<Option<Full>, InvocationError> {
    let Some(peer) = shared.peer(id) else { return Ok(None) };
    let (full, chats, users) = match peer.kind {
        Kind::User => {
            let Some(id) = peer.input_user() else { return Ok(None) };
            let tl::enums::users::UserFull::Full(f) = link.call(&tl::functions::users::GetFullUser { id }).await?;
            (Some(Full::from_user(f.full_user)), f.chats, f.users)
        }
        Kind::Group => {
            let request = tl::functions::messages::GetFullChat { chat_id: -id };
            let tl::enums::messages::ChatFull::Full(f) = link.call(&request).await?;
            (Full::from_chat(f.full_chat), f.chats, f.users)
        }
        Kind::Supergroup | Kind::Channel => {
            let Some(channel) = peer.input_channel() else { return Ok(None) };
            let request = tl::functions::channels::GetFullChannel { channel };
            let tl::enums::messages::ChatFull::Full(f) = link.call(&request).await?;
            (Full::from_chat(f.full_chat), f.chats, f.users)
        }
    };
    shared.learn(&users, &chats);
    Ok(full)
}

/// Stores what the server said about a peer and shows what follows from it.
pub fn keep(shared: &Arc<Shared>, peer: i64, full: &Full) -> Result<()> {
    shared.store.set_full(peer, &full.to_bytes(), now_ms())?;
    if shared.knows_chat(peer) {
        shared.store.set_ttl(peer, full.ttl().unwrap_or(0))?;
    }
    if let Full::Channel(c) = full
        && let Some(group) = c.migrated_from_chat_id
    {
        origin::note(shared, peer, Origin { peer: -group, last: c.migrated_from_max_id });
    }
    shared.update_known_chat(peer, |_| {});
    tell(shared, peer);
    Ok(())
}

/// Asks one of the questions the server limits hard: one at a time, with a
/// pause after it.
pub async fn carefully<R: tl::RemoteCall>(
    shared: &Shared,
    link: &Link,
    request: &R,
    pauses: Pauses,
) -> Result<R::Return, InvocationError> {
    let _turn = shared.careful.lock().await;
    let answer = link.ask(request, pauses).await;
    tokio::time::sleep(PAUSE).await;
    answer
}

/// The page of a chat shows something else now.
pub fn tell(shared: &Shared, peer: i64) {
    if shared.knows_chat(peer) {
        shared.host.chat_info_changed(&shared.account, &peer.to_string());
    }
}

/// Something about a chat was changed from here, and all the server said to it
/// was yes.
pub fn renew(shared: &Arc<Shared>, peer: i64) {
    changed(shared, peer);
    tell(shared, peer);
}

/// The server does not let this account look into a channel any more.
fn shut_out(shared: &Shared, id: i64) {
    let Some(peer) = shared.peer(id) else { return };
    let flags = (peer.flags & !(flag::CREATOR | flag::LEFT)) | flag::FORBIDDEN;
    // What was said there stays, unless the chat list tells it is gone.
    shared.learn_peer(&Peer { flags, admin: None, ..peer });
}

/// Notes that something about a peer has changed. It is asked for again when
/// somebody needs it, which is now if the chat is on screen.
pub fn changed(shared: &Arc<Shared>, peer: i64) {
    check("saving what changed of a peer", shared.store.mark_stale(peer));
    shared.pages.outdate(peer);
    focus::changed(shared, peer);
}

/// Whose full information an update makes old, if any.
pub fn concerned(update: &tl::enums::Update) -> Option<i64> {
    use tl::enums::{ChatParticipants as P, Update as U};
    Some(match update {
        U::Channel(u) => peers::channel(u.channel_id),
        U::ChannelParticipant(u) => peers::channel(u.channel_id),
        U::Chat(u) => -u.chat_id,
        U::ChatParticipants(u) => match &u.participants {
            P::Participants(p) => -p.chat_id,
            P::Forbidden(p) => -p.chat_id,
        },
        U::ChatParticipantAdd(u) => -u.chat_id,
        U::ChatParticipantDelete(u) => -u.chat_id,
        U::ChatParticipantAdmin(u) => -u.chat_id,
        U::ChatDefaultBannedRights(u) => peers::of(&u.peer),
        U::User(u) => u.user_id,
        U::PeerSettings(u) => peers::of(&u.peer),
        U::PeerBlocked(u) => peers::of(&u.peer_id),
        U::PeerHistoryTtl(u) => peers::of(&u.peer),
        U::PendingJoinRequests(u) => peers::of(&u.peer),
        U::PinnedMessages(u) => peers::of(&u.peer),
        U::PinnedChannelMessages(u) => peers::channel(u.channel_id),
        _ => return None,
    })
}
