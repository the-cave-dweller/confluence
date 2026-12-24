//! Lookups that decorate chats: profile pictures and group details, and the
//! synchronization of stickers. They run
//! one at a time so that a first sync with hundreds of chats does not flood
//! the server, stand still when it says that this was too much all the same,
//! and never hold back messages.

use std::collections::VecDeque;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use confluence_core::model::ChatKind;
use tokio::sync::mpsc;
use whatsapp_rust::prelude::*;
use whatsapp_rust::{
    AppStateResyncMode, GroupProfilePicture, PictureType, ProfilePictureRequest, ProfilePictureTarget,
    ProfilePictureType, WAPatchName, schemas,
};

use crate::pages::fetch_picture;
use crate::shared::{Shared, check, now_ms};
use crate::stickers;
use crate::store::{CHATS_REPLAYED, FAVORITES_REPLAYED};
use crate::{errors, jid};

pub const PAUSE: Duration = Duration::from_millis(250);
/// Rest after the server refused for being asked too much without saying for
/// how long.
const REST: Duration = Duration::from_secs(5 * 60);
/// Pictures are looked up again after this long, in case a change was missed.
const AVATAR_LIFETIME_MS: i64 = 14 * 24 * 3600 * 1000;
/// Groups whose pictures are asked for at once.
const PICTURES: usize = 50;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Errand {
    /// Subject and members of a group.
    Group(String),
    /// The list of the groups I am in.
    Groups,
    /// Profile picture; `changed` when the server announced a new one.
    Avatar { id: String, changed: bool },
    /// The same of several groups, made of those that wait.
    Pictures(Vec<(String, bool)>),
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
    let errand = waiting.remove(at)?;
    Some(if picture_of_group(&errand).is_some() { gather(waiting, errand) } else { errand })
}

/// The group whose picture an errand is about.
fn picture_of_group(errand: &Errand) -> Option<(String, bool)> {
    match errand {
        Errand::Avatar { id, changed } if jid::kind(id) == ChatKind::Group => Some((id.clone(), *changed)),
        _ => None,
    }
}

/// Puts the pictures of groups that wait into one errand, up to as many as are
/// asked for at once.
fn gather(waiting: &mut VecDeque<Errand>, first: Errand) -> Errand {
    let mut groups: Vec<_> = picture_of_group(&first).into_iter().collect();
    waiting.retain(|e| match picture_of_group(e) {
        Some(group) if groups.len() < PICTURES => {
            groups.push(group);
            false
        }
        _ => true,
    });
    Errand::Pictures(groups)
}

/// Puts an errand among those that wait, once.
fn queue(waiting: &mut VecDeque<Errand>, e: Errand) {
    if waiting.contains(&e) {
        return;
    }
    // A group's name matters more than anybody's picture.
    match e {
        Errand::Group(_) | Errand::Groups | Errand::Star(_) => waiting.push_front(e),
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
            Errand::Group(id) => shared.fetch_group(&client, id).await,
            Errand::Groups => groups(&shared, &client).await,
            Errand::Avatar { id, changed } => avatar(&shared, &client, id, *changed).await,
            Errand::Pictures(groups) => pictures(&shared, &client, groups).await,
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

async fn groups(shared: &Shared, client: &Client) -> Result<()> {
    shared.overview_apply(&client.groups().list_participating().await?);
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

/// Whether the picture of a chat has to be looked up.
fn is_wanted(shared: &Shared, id: &str, changed: bool) -> Result<bool> {
    let known = shared.store.avatar(id)?;
    Ok(changed || known.is_none_or(|(_, checked)| now_ms() - checked >= AVATAR_LIFETIME_MS))
}

async fn avatar(shared: &Shared, client: &Arc<Client>, id: &str, changed: bool) -> Result<()> {
    if !is_wanted(shared, id, changed)? {
        return Ok(());
    }
    let jid = jid::parse(id).context("not a chat")?;
    if jid::kind(id) == ChatKind::Channel {
        // Channel pictures come through another request the UI can do without.
        return shared.store.avatar_checked(id, None, now_ms());
    }
    let request = ProfilePictureRequest::new(ProfilePictureTarget::Contact(&jid), ProfilePictureType::Preview);
    let picture = client.pictures().lookup(request).await?.into_found();
    keep_picture(shared, client, id, picture.as_ref().map(|p| (p.id.as_str(), p.url.as_str())), changed).await
}

/// Shows the picture of a chat, given as its name and its address, or that it
/// has none, or one that is hidden from us.
async fn keep_picture(
    shared: &Shared,
    client: &Arc<Client>,
    id: &str,
    picture: Option<(&str, &str)>,
    changed: bool,
) -> Result<()> {
    let before = shared.store.avatar(id)?.and_then(|(picture, _)| picture);
    if let Some(old) = before.filter(|old| Some(old.as_str()) != picture.map(|(name, _)| name)) {
        shared.drop_full_picture(id, &old);
    }
    let Some((name, url)) = picture else {
        shared.store.avatar_checked(id, None, now_ms())?;
        if changed {
            shared.update_known_chat(id, |c| c.avatar = None);
        }
        return Ok(());
    };
    let path = shared.small_picture(id, name);
    fetch_picture(client, url, &path).await?;
    shared.store.avatar_checked(id, Some(name), now_ms())?;
    let path = path.to_string_lossy().into_owned();
    let mut old = None;
    shared.update_known_chat(id, |c| old = c.avatar.replace(path.clone()));
    if let Some(old) = old.filter(|o| *o != path) {
        let _ = tokio::fs::remove_file(old).await;
    }
    Ok(())
}

/// The pictures of several groups, with one request for their addresses.
async fn pictures(shared: &Shared, client: &Arc<Client>, groups: &[(String, bool)]) -> Result<()> {
    let mut wanted = Vec::new();
    for (id, changed) in groups {
        if is_wanted(shared, id, *changed)?
            && let Some(jid) = jid::parse(id)
        {
            wanted.push((jid, id, *changed));
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let asked = wanted.iter().map(|(jid, ..)| jid.clone()).collect();
    let answer = client.groups().get_profile_pictures(asked, PictureType::Preview).await?;
    let mut failed = None;
    for (jid, id, changed) in wanted {
        let picture = match answer.iter().find(|p| p.group_jid == jid) {
            Some(GroupProfilePicture { url: Some(url), photo_id: Some(name), .. }) => Some((name.as_str(), url.as_str())),
            // The server had trouble with this one.
            Some(p) if p.status.is_some_and(|status| status >= 500) => continue,
            _ => None,
        };
        if let Err(e) = keep_picture(shared, client, id, picture, changed).await {
            // Too much was asked: those that came are here, so the next time
            // it is about the others.
            if errors::pause(&e, REST).is_some() {
                return Err(e);
            }
            failed = Some(e);
        }
    }
    failed.map_or(Ok(()), Err)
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

    fn of_group(n: usize) -> Errand {
        Errand::Avatar { id: format!("12036300000000{n:04}@g.us"), changed: n == 0 }
    }

    #[test]
    fn pictures_go_in_batches_of_fifty() {
        let person = Errand::Avatar { id: "34600111222@s.whatsapp.net".into(), changed: false };
        let group = Errand::Group("g".into());
        let mut waiting: VecDeque<_> = (0..120).map(of_group).collect();
        waiting.insert(1, person.clone());
        waiting.insert(70, group.clone());
        let ids = |errand: Option<Errand>| match errand {
            Some(Errand::Pictures(groups)) => groups,
            other => panic!("not a batch: {other:?}"),
        };
        let first = ids(next(&mut waiting, true));
        assert_eq!((first.len(), first[0].1, first[1].1), (50, true, false));
        assert_eq!(first[49].0, "120363000000000049@g.us");
        // The others keep their turn, and people go one by one.
        assert_eq!(next(&mut waiting, true), Some(person));
        assert_eq!(ids(next(&mut waiting, true)).len(), 50);
        assert_eq!(next(&mut waiting, true), Some(group));
        assert_eq!((ids(next(&mut waiting, true)).len(), next(&mut waiting, true)), (20, None));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_request_asks_for_a_batch() {
        use crate::backend::tests::{attr, sent};
        use whatsapp_rust::NodeBuilder;
        use whatsapp_rust::wacore_binary::Node;
        let pictures = |iq: &Node| iq.children()?.iter().find(|n| n.tag == "pictures").cloned();
        let (_dir, _, wa, fixture) = crate::manage::tests::account("batch", move |iq| {
            let asked = pictures(iq)?;
            let status = |n: usize| if n == 1 { "500" } else { "204" };
            let answer = asked.children()?.iter().enumerate().map(|(n, one)| {
                let id = attr(one, "sub_group_jid").unwrap_or_default();
                NodeBuilder::new("picture").attr("sub_group_jid", id).attr("status", status(n)).build()
            });
            let answer = NodeBuilder::new("pictures").children(answer.collect::<Vec<_>>()).build();
            Some(crate::manage::tests::result().children([answer]))
        })
        .await;
        let shared = wa.shared();
        let id = |n: usize| of_group(n);
        let groups: Vec<_> = (0..3).filter_map(|n| picture_of_group(&id(n))).collect();
        // One that was looked up lately is left out.
        shared.store.avatar_checked(&groups[2].0, None, now_ms()).unwrap();
        super::pictures(shared, fixture.client(), &groups).await.unwrap();
        let checked = |n: usize| shared.store.avatar(&groups[n].0).unwrap().is_some();
        // The one the server had trouble with has another chance.
        assert_eq!([checked(0), checked(1), checked(2)], [true, false, true]);
        let requests: Vec<_> = sent(&fixture, "iq").iter().filter_map(pictures).collect();
        assert_eq!((requests.len(), requests[0].children().unwrap().len()), (1, 2));
        fixture.shutdown().await.unwrap();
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
