//! Lookups that decorate chats: profile pictures and group details, and the
//! synchronization of stickers. They run
//! one at a time so that a first sync with hundreds of chats does not flood
//! the server, and never hold back messages.

use std::collections::VecDeque;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use confluence_core::model::ChatKind;
use tokio::sync::mpsc;
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::*;
use whatsapp_rust::{ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType};

use crate::jid;
use crate::shared::{Shared, check, now_ms, safe_name};
use crate::stickers;
use crate::store::FAVORITES_REPLAYED;
use crate::worker::Job;

const PAUSE: Duration = Duration::from_millis(250);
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
            if !waiting.contains(&e) {
                // A group's name matters more than anybody's picture.
                match e {
                    Errand::Group(_) | Errand::Star(_) => waiting.push_front(e),
                    _ => waiting.push_back(e),
                }
            }
        }
        let Some(shared) = shared.upgrade() else { return };
        let Ok(client) = shared.online() else {
            drop(shared);
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        };
        // Nobody waits for a sticker, and a first sync brings a lot of them.
        let next = waiting.iter().position(|e| !matches!(e, Errand::Sticker(_) | Errand::Pack(_))).unwrap_or(0);
        let Some(errand) = waiting.remove(next) else { continue };
        let result = match &errand {
            Errand::Group(id) => group(&shared, &client, id).await,
            Errand::Avatar { id, changed } => avatar(&shared, &client, id, *changed).await,
            Errand::Star(hash) => stickers::send_star(&shared, &client, hash).await,
            Errand::Sticker(hash) => stickers::fetch(&shared, &client, hash).await,
            Errand::Pack(hash) => stickers::fetch_pack(&shared, &client, hash).await,
            Errand::ReplayFavorites => stickers::replay_favorites(&shared, &client).await,
        };
        if let Err(e) = result {
            if matches!(errand, Errand::Star(_)) {
                log::warn!("[whatsapp] a favourite sticker is not synced yet: {e:#}");
            } else {
                log::debug!("[whatsapp] lookup failed: {e:#}");
            }
        }
        drop(shared);
        tokio::time::sleep(PAUSE).await;
    }
}

async fn group(shared: &Shared, client: &Arc<Client>, id: &str) -> Result<()> {
    let jid = jid::parse(id).context("not a group")?;
    let meta = client.groups().fetch_metadata(&jid).await?;
    shared.store.set_group(id, meta.subject.as_deref(), Some(meta.participants.len() as u32))?;
    shared.store.set_timer(id, meta.ephemeral.as_ref().and_then(|e| e.expiration).unwrap_or(0))?;
    shared.refresh_name(id);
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
        if response.status_code != 200 || response.body.is_empty() {
            bail!("picture download answered {}", response.status_code);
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
    for hash in check("reading stickers", shared.store.unsent_stars()) {
        let _ = shared.errands.send(Errand::Star(hash));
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
