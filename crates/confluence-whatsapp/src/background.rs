//! Lookups that decorate chats: profile pictures and group details, and the
//! synchronization of stickers. They run
//! one at a time so that a first sync with hundreds of chats does not flood
//! the server, stand still when it says that this was too much all the same,
//! and never hold back messages.

use std::collections::VecDeque;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use confluence_core::model::{ChatKind, MemberRole, Membership};
use tokio::sync::mpsc;
use whatsapp_rust::http::{HttpRequest, HttpStatusError};
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::message::AddressingMode;
use whatsapp_rust::{
    AppStateResyncMode, MemberAddMode, ParticipantType, ProfilePictureRequest, ProfilePictureTarget,
    ProfilePictureType, WAPatchName, schemas,
};

use crate::{errors, jid};
use crate::shared::{Shared, check, now_ms, safe_name};
use crate::stickers;
use crate::store::{CHATS_REPLAYED, FAVORITES_REPLAYED};
use crate::worker::Job;

pub const PAUSE: Duration = Duration::from_millis(250);
/// Rest after the server refused for being asked too much without saying for
/// how long.
const REST: Duration = Duration::from_secs(5 * 60);
/// Pictures are looked up again after this long, in case a change was missed.
const AVATAR_LIFETIME_MS: i64 = 14 * 24 * 3600 * 1000;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Errand {
    /// Subject and members of a group.
    Group(String),
    /// Profile picture; `changed` when the server announced a new one.
    Avatar { id: String, changed: bool },
    /// Tell the server that a sticker was starred or unstarred here.
    Star(String),
    /// Download of a sticker for the library.
    Sticker(String),
    /// Download of a pack of stickers.
    Pack(String),
    /// Ask for the favourites synced before stickers were kept.
    ReplayFavorites,
    /// Ask for what the devices of the account say of its chats, which older
    /// versions did not take all of.
    ReplayChats,
    /// The people the account blocked.
    Blocked,
}

impl Errand {
    /// Whether it brings stickers of the account to the library.
    fn imports(&self) -> bool {
        matches!(self, Errand::Sticker(_) | Errand::Pack(_) | Errand::ReplayFavorites)
    }
}

/// What to do now, if anything can be done.
fn next(waiting: &mut VecDeque<Errand>, stars: bool) -> Option<Errand> {
    let can = |e: &Errand| stars || !matches!(e, Errand::Star(_));
    // Nobody waits for a sticker, and a first sync brings a lot of them.
    let last = |e: &Errand| matches!(e, Errand::Sticker(_) | Errand::Pack(_));
    let at = waiting.iter().position(|e| can(e) && !last(e)).or_else(|| waiting.iter().position(can))?;
    waiting.remove(at)
}

/// Puts an errand among those that wait, once.
fn queue(waiting: &mut VecDeque<Errand>, e: Errand) {
    if waiting.contains(&e) {
        return;
    }
    // A group's name matters more than anybody's picture.
    match e {
        Errand::Group(_) | Errand::Star(_) => waiting.push_front(e),
        _ => waiting.push_back(e),
    }
}

/// How long to rest after an errand. One the server refused only because it
/// was asked too much goes back to be the next.
fn rest_after(waiting: &mut VecDeque<Errand>, errand: Errand, result: Result<()>) -> Duration {
    let Err(e) = result else { return PAUSE };
    if let Some(rest) = errors::pause(&e, REST) {
        log::warn!("[whatsapp] asked the server too much, no more lookups for {} s", rest.as_secs());
        waiting.push_front(errand);
        return rest.max(PAUSE);
    }
    if matches!(errand, Errand::Star(_)) {
        log::warn!("[whatsapp] a favourite sticker is not synced yet: {e:#}");
    } else {
        log::debug!("[whatsapp] lookup failed: {e:#}");
    }
    PAUSE
}

/// Does nothing for a while but take what is asked for. Returns whether there
/// is still somebody to ask.
async fn stand_still(
    waiting: &mut VecDeque<Errand>,
    errands: &mut mpsc::UnboundedReceiver<Errand>,
    rest: Duration,
) -> bool {
    let until_closed = async {
        while let Some(e) = errands.recv().await {
            queue(waiting, e);
        }
    };
    tokio::time::timeout(rest, until_closed).await.is_err()
}

pub async fn run(shared: Weak<Shared>, mut errands: mpsc::UnboundedReceiver<Errand>) {
    let mut waiting: VecDeque<Errand> = VecDeque::new();
    loop {
        if waiting.is_empty() {
            match errands.recv().await {
                Some(e) => waiting.push_back(e),
                None => return,
            }
        }
        while let Ok(e) = errands.try_recv() {
            queue(&mut waiting, e);
        }
        let Some(shared) = shared.upgrade() else { return };
        let Ok(client) = shared.online() else {
            drop(shared);
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        };
        // A star has to wait for the first sync of the account.
        let ready = shared.settings.is_ready(schemas::FAVORITE_STICKER.collection);
        let Some(errand) = next(&mut waiting, ready) else {
            drop(shared);
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        };
        // The user may have turned the import off since it was queued.
        if errand.imports() && !shared.imports_stickers() {
            continue;
        }
        let result = match &errand {
            Errand::Group(id) => group(&shared, &client, id).await,
            Errand::Avatar { id, changed } => avatar(&shared, &client, id, *changed).await,
            Errand::Star(hash) => stickers::send_star(&shared, &client, hash).await,
            Errand::Sticker(hash) => stickers::fetch(&shared, &client, hash).await,
            Errand::Pack(hash) => stickers::fetch_pack(&shared, &client, hash).await,
            Errand::ReplayFavorites => stickers::replay_favorites(&shared, &client).await,
            Errand::ReplayChats => replay_chats(&shared, &client).await,
            Errand::Blocked => blocked(&shared, &client).await,
        };
        drop(shared);
        let rest = rest_after(&mut waiting, errand, result);
        if !stand_still(&mut waiting, &mut errands, rest).await {
            return;
        }
    }
}

async fn group(shared: &Shared, client: &Arc<Client>, id: &str) -> Result<()> {
    let jid = jid::parse(id).context("not a group")?;
    let meta = match client.groups().fetch_metadata(&jid).await {
        // Only those inside are told.
        Err(e) if errors::is_outside(&e) => {
            shared.outside(id, Membership::Left);
            return Ok(());
        }
        meta => meta?,
    };
    shared.store.set_group(id, meta.subject.as_deref(), Some(meta.participants.len() as u32))?;
    shared.store.set_addressing(id, meta.addressing_mode == AddressingMode::Lid)?;
    shared.store.set_timer(id, meta.ephemeral.as_ref().and_then(|e| e.expiration).unwrap_or(0))?;
    let me = meta.participants.iter().find(|p| {
        let addresses = [Some(&p.jid), p.phone_number.as_ref(), p.lid.as_ref()];
        addresses.into_iter().flatten().any(|j| shared.is_me(&jid::bare(j)))
    });
    let role = me.map(|p| match p.participant_type {
        ParticipantType::SuperAdmin => MemberRole::Owner,
        ParticipantType::Admin => MemberRole::Admin,
        _ => MemberRole::Member,
    });
    shared.store.change_group(id, |group| {
        // The list does not name everybody in every group, so not being on it
        // says nothing.
        if role.is_some() || !matches!(group.standing, Some(Membership::Left | Membership::Removed)) {
            group.standing = Some(Membership::Member);
            group.role = role;
        }
        group.locked = Some(meta.is_locked);
        group.announce = Some(meta.is_announcement);
        group.approval = Some(meta.membership_approval);
        group.all_add = Some(matches!(meta.member_add_mode, Some(MemberAddMode::AllMemberAdd)));
        group.admin_reports = Some(meta.allow_admin_reports);
        group.parent = meta.parent_group_jid.as_ref().map(jid::bare);
        group.community = Some(meta.is_parent_group);
        group.announcements = Some(meta.is_default_sub_group);
        group.ended = Some(meta.is_suspended);
    })?;
    shared.refresh_name(id);
    shared.redescribe(id);
    shared.count_members(id);
    let mut pairs = Vec::new();
    for p in &meta.participants {
        pairs.extend([&p.phone_number, &p.lid].into_iter().flatten().filter_map(|other| jid::lid_pair(&p.jid, other)));
    }
    if !pairs.is_empty() {
        // Joining chats has to happen in order with their messages.
        shared.jobs.send(Job::Learned(pairs)).await?;
    }
    Ok(())
}

/// Takes the list of blocked people of the account.
async fn blocked(shared: &Shared, client: &Client) -> Result<()> {
    let people: Vec<Jid> = client.blocking().get_blocklist().await?.into_iter().map(|entry| entry.jid).collect();
    let unknown = people.iter().filter(|p| p.is_lid() && !shared.store.knows_lid(&jid::bare(p))).cloned().collect();
    shared.ask_addresses(unknown).await;
    let people: Vec<String> = people.iter().map(|p| shared.canonical(p)).collect();
    shared.take_blocked(&people);
    Ok(())
}

/// Has the server repeat what the devices of the account say of its chats,
/// once.
async fn replay_chats(shared: &Shared, client: &Client) -> Result<()> {
    if shared.store.is_done(CHATS_REPLAYED)? {
        return Ok(());
    }
    // Not under a timeout: cutting it short would leave a half applied state.
    let names = [WAPatchName::RegularLow, WAPatchName::RegularHigh];
    let report = client.resync_app_state(names, AppStateResyncMode::Snapshot).await?;
    if !report.retryable.is_empty() || !report.skipped.is_empty() {
        bail!("the state of the chats did not come, asking again with the next connection");
    }
    // A refusal is final, so it counts as done too.
    shared.store.set_done(CHATS_REPLAYED)
}

async fn avatar(shared: &Shared, client: &Arc<Client>, id: &str, changed: bool) -> Result<()> {
    let known = shared.store.avatar(id)?;
    if !changed && known.as_ref().is_some_and(|(_, checked)| now_ms() - checked < AVATAR_LIFETIME_MS) {
        return Ok(());
    }
    let jid = jid::parse(id).context("not a chat")?;
    let target = match jid::kind(id) {
        ChatKind::Direct => ProfilePictureTarget::Contact(&jid),
        ChatKind::Group => ProfilePictureTarget::Group(&jid),
        // Channel pictures come through another request the UI can do without.
        ChatKind::Channel => return shared.store.avatar_checked(id, None, now_ms()),
    };
    let request = ProfilePictureRequest::new(target, ProfilePictureType::Preview);
    let Some(picture) = client.pictures().lookup(request).await?.into_found() else {
        // No picture, or hidden from us.
        shared.store.avatar_checked(id, None, now_ms())?;
        if changed {
            shared.update_known_chat(id, |c| c.avatar = None);
        }
        return Ok(());
    };
    let path = shared.media_dir().join(format!("avatar-{}-{}.jpg", safe_name(id), safe_name(&picture.id)));
    if !path.exists() {
        let response = client.http_client().execute(HttpRequest::get(&picture.url)).await?;
        if response.status_code != 200 {
            return Err(HttpStatusError { status: response.status_code }).context("downloading a picture");
        }
        if response.body.is_empty() {
            bail!("a picture came empty");
        }
        tokio::fs::write(&path, &response.body).await?;
    }
    shared.store.avatar_checked(id, Some(&picture.id), now_ms())?;
    let path = path.to_string_lossy().into_owned();
    let mut old = None;
    shared.update_known_chat(id, |c| old = c.avatar.replace(path.clone()));
    if let Some(old) = old.filter(|o| *o != path) {
        let _ = tokio::fs::remove_file(old).await;
    }
    Ok(())
}

/// Queues the lookups a previous run did not get to.
pub fn resume(shared: &Shared) {
    for id in check("reading chats", shared.store.not_looked_up()) {
        shared.look_up(&id);
    }
    shared.ask_blocked();
    // On a failed read, better to replay once too often than never.
    if !shared.store.is_done(CHATS_REPLAYED).unwrap_or(false) {
        let _ = shared.errands.send(Errand::ReplayChats);
    }
    for hash in check("reading stickers", shared.store.unsent_stars()) {
        let _ = shared.errands.send(Errand::Star(hash));
    }
    resume_stickers(shared);
}

/// Queues what is still to come of the account's stickers, if they are wanted.
pub fn resume_stickers(shared: &Shared) {
    if !shared.imports_stickers() {
        return;
    }
    for hash in check("reading stickers", shared.store.stickers_to_fetch()) {
        let _ = shared.errands.send(Errand::Sticker(hash));
    }
    for hash in check("reading sticker packs", shared.store.packs_to_fetch()) {
        let _ = shared.errands.send(Errand::Pack(hash));
    }
    // On a failed read, better to replay once too often than never.
    if !shared.store.is_done(FAVORITES_REPLAYED).unwrap_or(false) {
        let _ = shared.errands.send(Errand::ReplayFavorites);
    }
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::GroupError;

    use super::*;

    #[test]
    fn stars_wait_for_the_sync_and_stickers_for_the_rest() {
        let group = Errand::Group("g".into());
        let (star, sticker) = (Errand::Star("a".into()), Errand::Sticker("b".into()));
        let mut waiting = VecDeque::from([sticker.clone(), star.clone(), group.clone()]);
        assert_eq!(next(&mut waiting, false), Some(group));
        assert_eq!(next(&mut waiting, false), Some(sticker));
        assert_eq!(next(&mut waiting, false), None);
        assert_eq!(next(&mut waiting, true), Some(star));
    }

    #[test]
    fn a_refusal_for_asking_too_much_stops_the_lane() {
        let (group, avatar) = (Errand::Group("g".into()), Errand::Avatar { id: "g".into(), changed: false });
        let after = |code, backoff| {
            let mut waiting = VecDeque::from([avatar.clone()]);
            let refused = GroupError::Iq(errors::tests::server(code, backoff));
            let rest = rest_after(&mut waiting, group.clone(), Err(refused.into()));
            (rest, Vec::from(waiting))
        };
        let both = vec![group.clone(), avatar.clone()];
        assert_eq!(after(429, Some(40)), (Duration::from_secs(40), both.clone()));
        assert_eq!(after(429, None), (Duration::from_secs(300), both.clone()));
        assert_eq!(after(503, Some(0)), (PAUSE, both));
        // Any other refusal is final for the errand and for nothing else.
        assert_eq!(after(403, None), (PAUSE, vec![avatar.clone()]));
        let mut waiting = VecDeque::from([avatar.clone()]);
        assert_eq!((rest_after(&mut waiting, group, Ok(())), waiting.len()), (PAUSE, 1));
    }

    #[tokio::test]
    async fn what_is_asked_for_meanwhile_waits_too() {
        let (ask, mut errands) = mpsc::unbounded_channel();
        let (group, sticker) = (Errand::Group("g".into()), Errand::Sticker("b".into()));
        let mut waiting = VecDeque::from([sticker.clone()]);
        for e in [&group, &sticker] {
            ask.send(e.clone()).unwrap();
        }
        assert!(stand_still(&mut waiting, &mut errands, Duration::from_millis(20)).await);
        assert_eq!(waiting, [group, sticker]);
        // Nobody waits out the rest of an account that is gone.
        drop(ask);
        let gone = stand_still(&mut waiting, &mut errands, Duration::from_secs(3600));
        assert!(!tokio::time::timeout(Duration::from_secs(5), gone).await.unwrap());
    }
}
