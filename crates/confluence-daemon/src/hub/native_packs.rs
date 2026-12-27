//! Packs of the library in the WhatsApp that runs in ARTON. WhatsApp takes
//! packs of 3 to 30 stickers, all still or all animated, and only once the user
//! accepts each of them there. A pack of the library is one or several of
//! those. What was accepted follows the library by itself.
use std::ffi::OsStr;

use serde::{Deserialize, Serialize};

use super::*;
use crate::official::{self, packs as files};
use crate::packs;

const LEAST: usize = 3;
const MOST: usize = 30;
const TOO_FEW: &str = "WhatsApp needs at least three stickers of a kind";
const TAKE_OUT: &str = "Delete it in WhatsApp too, under its stickers";
const NEEDS_UPDATE: &str = "Update ARTON to keep packs in WhatsApp";
const NOTHING_WAITS: &str = "No pack waits for WhatsApp";
/// Several changes in a row are looked at once.
const SOON: Duration = Duration::from_secs(2);
const KEY: &str = "native-pack:";

#[derive(Default)]
pub(super) struct Work {
    kick: Notify,
    turn: tokio::sync::Mutex<()>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
struct Part {
    id: String,
    animated: bool,
    stickers: Vec<String>,
    /// WhatsApp has it.
    added: bool,
    /// Name and stickers it was last given to ARTON with, and how many of them
    /// could be converted.
    made: String,
    count: u32,
}

impl Part {
    fn mark(&self, title: &str) -> String {
        files::digest(format!("{title}\n{}", self.stickers.join("\n")).as_bytes())
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
struct Kept {
    wanted: bool,
    /// Its stickers were looked for and divided.
    planned: bool,
    parts: Vec<Part>,
    /// Stickers that are in no part.
    left_out: u32,
    reason: Option<String>,
}

/// Divides the stickers that are here among the packs there are, and makes
/// more where they do not fit. What WhatsApp has stays where it is.
fn divide(prefix: &str, old: &[Part], here: &[(String, bool)]) -> (Vec<Part>, u32) {
    let is_here = |id: &String, animated: bool| here.iter().any(|(h, a)| h == id && *a == animated);
    let mut parts: Vec<Part> = Vec::new();
    for part in old {
        let left: Vec<String> = part.stickers.iter().filter(|id| is_here(id, part.animated)).cloned().collect();
        if left.len() >= LEAST {
            parts.push(Part { stickers: left, ..part.clone() });
        } else if part.added {
            // Too few to be a pack: WhatsApp keeps the last one that was.
            parts.push(part.clone());
        }
    }
    let mut left_out = 0;
    for animated in [false, true] {
        let placed: HashSet<&String> = parts.iter().filter(|p| p.animated == animated).flat_map(|p| &p.stickers).collect();
        let mut rest: Vec<String> =
            here.iter().filter(|(id, a)| *a == animated && !placed.contains(id)).map(|(id, _)| id.clone()).collect();
        for part in parts.iter_mut().filter(|p| p.animated == animated) {
            let fits = MOST.saturating_sub(part.stickers.len()).min(rest.len());
            part.stickers.extend(rest.drain(..fits));
        }
        if rest.is_empty() {
            continue;
        }
        let short = LEAST.saturating_sub(rest.len() % MOST);
        if rest.len() % MOST != 0 && short > 0 && rest.len() < MOST {
            // A few go along with those that fill the last pack.
            match parts.iter_mut().rfind(|p| p.animated == animated && p.stickers.len() == MOST) {
                Some(full) => rest.splice(0..0, full.stickers.split_off(MOST - short)).for_each(drop),
                None => {
                    left_out += rest.len() as u32;
                    continue;
                }
            }
        }
        while !rest.is_empty() {
            let mut take = rest.len().min(MOST);
            if (1..LEAST).contains(&(rest.len() - take)) {
                take -= LEAST;
            }
            let kind = if animated { "animated" } else { "static" };
            let number = (1..).find(|n| !parts.iter().any(|p| p.id == format!("{prefix}-{kind}-{n}"))).unwrap_or(1);
            let stickers = rest.drain(..take).collect();
            parts.push(Part { id: format!("{prefix}-{kind}-{number}"), animated, stickers, ..Part::default() });
        }
    }
    (parts, left_out)
}

/// The name of each part in WhatsApp, which shows 128 characters at most.
fn name_of(title: &str, parts: &[Part], at: usize) -> String {
    let clean: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let short: String = clean.trim().chars().take(56).collect();
    let short = if short.is_empty() { "Confluence".to_string() } else { short };
    if parts.len() == 1 { short } else { format!("{short} · {}", at + 1) }
}

/// The packs that WhatsApp was given.
async fn in_whatsapp() -> Result<HashSet<String>> {
    let answer = official::control_with("sticker-list", &[]).await?;
    let packs = answer["packs"].as_array().ok_or_else(|| anyhow!(NEEDS_UPDATE))?;
    Ok(packs.iter().filter_map(|p| p["id"].as_str()).map(str::to_string).collect())
}

impl Hub {
    fn kept_packs(&self) -> Result<HashMap<String, Kept>> {
        let stored = lock(&self.store).metas(KEY)?;
        Ok(stored.into_iter().filter_map(|(id, text)| Some((id, serde_json::from_str(&text).ok()?))).collect())
    }

    fn keep_pack(&self, pack: &str, kept: Option<&Kept>) -> Result<()> {
        let key = format!("{KEY}{pack}");
        let store = lock(&self.store);
        match kept {
            Some(kept) => store.set_meta(&key, &serde_json::to_string(kept)?),
            None => store.drop_meta(&key),
        }
    }

    pub(crate) fn look_at_native_packs(&self) {
        self.native_packs.kick.notify_one();
    }

    pub(super) async fn follow_native_packs(self: Arc<Hub>) {
        loop {
            tokio::select! {
                () = self.native_packs.kick.notified() => {}
                () = self.presence.closed() => return,
            }
            tokio::time::sleep(SOON).await;
            if self.whatsapp_mode() == WhatsappMode::Arton
                && let Err(e) = self.renew_native_packs().await
            {
                log::warn!("[packs] WhatsApp in ARTON: {e:#}");
            }
        }
    }

    /// Says how each pack is in that WhatsApp, in place of what is known of the
    /// linked one, which is not in use.
    pub(super) fn show_native_packs(&self, list: &mut [StickerPack]) {
        if self.whatsapp_mode() != WhatsappMode::Arton {
            return;
        }
        let kept = self.kept_packs().unwrap_or_default();
        for pack in list {
            pack.on.retain(|on| on.network != Protocol::Whatsapp);
            if pack.kind != packs::STICKERS {
                continue;
            }
            let now = kept.get(&pack.id).cloned().unwrap_or_default();
            let count = now.parts.iter().filter(|p| p.added).map(|p| p.count).sum();
            let waiting = now.parts.iter().filter(|p| !p.added && now.wanted).count() as u32;
            let state = match () {
                _ if now.wanted && !now.planned => PackState::Working,
                _ if !now.wanted && now.reason.is_some() => PackState::Excluded,
                _ if now.wanted && now.parts.is_empty() => PackState::Refused,
                _ if now.wanted && now.parts.iter().any(|p| p.added) => PackState::Copied,
                _ => PackState::Absent,
            };
            pack.on.push(PackPresence { network: Protocol::Whatsapp, state, count, reason: now.reason, waiting });
        }
    }

    pub(super) async fn set_native_packs(&self, pack: Option<&str>, folder: Option<&str>, present: bool) -> Result<Reply> {
        let chosen: Vec<String> = {
            let Reply::StickerPacks { packs: all, .. } = self.sticker_packs()? else { bail!(super::packs::NO_PACK) };
            match (pack, folder) {
                (Some(id), _) => {
                    let one = all.iter().find(|p| p.id == id).ok_or_else(|| anyhow!(super::packs::NO_PACK))?;
                    if one.kind != packs::STICKERS {
                        bail!(packs::KEEPS_TO_ITS_OWN);
                    }
                    vec![id.to_string()]
                }
                (None, Some(id)) => all.into_iter().filter(|p| p.folder == id && p.kind == packs::STICKERS).map(|p| p.id).collect(),
                (None, None) => bail!(super::packs::NO_PACK),
            }
        };
        let state = official::control_with("status", &[]).await?;
        if state["sync"] != true {
            bail!(NEEDS_UPDATE);
        }
        let _turn = self.native_packs.turn.lock().await;
        let known = self.kept_packs()?;
        for id in chosen {
            let old = known.get(&id).cloned().unwrap_or_default();
            if present {
                if !old.wanted || old.parts.is_empty() {
                    self.keep_pack(&id, Some(&Kept { wanted: true, planned: false, reason: None, ..old }))?;
                }
                continue;
            }
            let had = old.parts.iter().any(|p| p.added);
            for part in old.parts.iter().filter(|p| p.added) {
                official::control_with("sticker-forget", &[OsStr::new("/"), OsStr::new(&part.id)]).await?;
            }
            let gone = Kept { reason: Some(TAKE_OUT.into()), ..Kept::default() };
            self.keep_pack(&id, had.then_some(&gone))?;
        }
        self.tell_packs();
        self.sticker_packs()
    }

    /// Brings what is written down to what the library and WhatsApp have now.
    pub(super) async fn renew_native_packs(&self) -> Result<()> {
        let _turn = self.native_packs.turn.lock().await;
        let mut kept = self.kept_packs()?;
        kept.retain(|_, k| k.wanted);
        if kept.is_empty() {
            return Ok(());
        }
        let there = in_whatsapp().await?;
        let mut changed = false;
        for (id, old) in kept {
            let mut now = old.clone();
            if !old.planned && self.lacks_some(&id)? {
                // What is here has to do if the rest does not come.
                now.reason = self.fetch_pack(&id).await.err().map(|e| e.to_string());
            }
            let Some((title, here)) = self.stickers_for_whatsapp(&id)? else {
                self.keep_pack(&id, None)?;
                changed = true;
                continue;
            };
            for part in &mut now.parts {
                part.added = there.contains(&part.id);
            }
            let kinds: Vec<(String, bool)> = here.iter().map(|s| (s.id.clone(), s.animated)).collect();
            let prefix = format!("cf-{}", &files::digest(id.as_bytes())[..32]);
            (now.parts, now.left_out) = divide(&prefix, &now.parts, &kinds);
            now.planned = true;
            now.reason = match (now.parts.is_empty(), now.reason) {
                (true, None) => Some(TOO_FEW.into()),
                (false, Some(why)) if why == TOO_FEW => None,
                (_, reason) => reason,
            };
            for at in 0..now.parts.len() {
                let name = name_of(&title, &now.parts, at);
                let part = &mut now.parts[at];
                let mark = part.mark(&name);
                if !part.added || part.made == mark {
                    continue;
                }
                match self.make_part(part, &name, &here).await {
                    Ok(assets) => {
                        let given = [assets.root.as_os_str(), OsStr::new(&assets.id)];
                        official::control_with("sticker-update", &given).await?;
                        (part.made, part.count) = (mark, assets.count as u32);
                    }
                    Err(e) => {
                        // It stays as it was there.
                        log::warn!("[packs] {} was not renewed: {e:#}", part.id);
                        part.made = mark;
                    }
                }
            }
            if now != old {
                self.keep_pack(&id, Some(&now))?;
                changed = true;
            }
        }
        if changed {
            self.tell_packs();
        }
        Ok(())
    }

    fn lacks_some(&self, pack: &str) -> Result<bool> {
        let store = lock(&self.store);
        let shelf = self.shelf(&store)?;
        let all: HashMap<String, Sticker> = store.stickers()?.into_iter().map(|s| (s.id.clone(), s)).collect();
        Ok(shelf.pack(pack).is_some_and(|p| !shelf.is_all(p, shelf.here(pack, &all).len() as u32)))
    }

    /// The name of a pack and its stickers that are here, in its order.
    fn stickers_for_whatsapp(&self, pack: &str) -> Result<Option<(String, Vec<Sticker>)>> {
        let store = lock(&self.store);
        let shelf = self.shelf(&store)?;
        let Some(known) = shelf.pack(pack) else { return Ok(None) };
        let all: HashMap<String, Sticker> = store.stickers()?.into_iter().map(|s| (s.id.clone(), s)).collect();
        let title = store.pack_aliases()?.remove(pack).unwrap_or_else(|| known.pack.title.clone());
        Ok(Some((title, shelf.here(pack, &all).into_iter().cloned().collect())))
    }

    async fn make_part(&self, part: &Part, name: &str, here: &[Sticker]) -> Result<files::Assets> {
        let stickers = part.stickers.iter().filter_map(|id| here.iter().find(|s| &s.id == id)).cloned().collect();
        let (name, id, animated) = (name.to_string(), part.id.clone(), part.animated);
        tokio::task::spawn_blocking(move || files::build(&name, id, animated, stickers)).await?
    }

    /// Prepares the next pack that WhatsApp is to be asked about: of this one,
    /// or of any when it is not said.
    pub(crate) async fn next_native_pack(&self, pack: &str) -> Result<files::Assets> {
        let _turn = self.native_packs.turn.lock().await;
        let kept = self.kept_packs()?;
        // One that was accepted a moment ago is not asked about again.
        let there = in_whatsapp().await?;
        let Reply::StickerPacks { packs: all, .. } = self.sticker_packs()? else { bail!(NOTHING_WAITS) };
        // In the order in which they are shown.
        for one in all.iter().filter(|p| pack.is_empty() || p.id == pack) {
            let Some(now) = kept.get(&one.id).filter(|k| k.wanted) else { continue };
            let Some(at) = now.parts.iter().position(|p| !p.added && !there.contains(&p.id)) else { continue };
            let Some((title, here)) = self.stickers_for_whatsapp(&one.id)? else { continue };
            let name = name_of(&title, &now.parts, at);
            let made = self.make_part(&now.parts[at], &name, &here).await;
            let mut now = now.clone();
            match made {
                Ok(assets) => {
                    (now.parts[at].made, now.parts[at].count) = (now.parts[at].mark(&name), assets.count as u32);
                    self.keep_pack(&one.id, Some(&now))?;
                    return Ok(assets);
                }
                Err(e) => {
                    log::warn!("[packs] {} cannot go to WhatsApp: {e:#}", now.parts[at].id);
                    // The rest does not wait for this one.
                    now.left_out += now.parts.remove(at).stickers.len() as u32;
                    now.reason = Some(TOO_FEW.into());
                    self.keep_pack(&one.id, Some(&now))?;
                    self.tell_packs();
                }
            }
        }
        bail!(NOTHING_WAITS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(still: usize, moving: usize) -> Vec<(String, bool)> {
        (0..still).map(|n| (format!("s{n}"), false)).chain((0..moving).map(|n| (format!("a{n}"), true))).collect()
    }

    fn sizes(parts: &[Part]) -> Vec<(bool, usize)> {
        parts.iter().map(|p| (p.animated, p.stickers.len())).collect()
    }

    #[test]
    fn stickers_are_divided_into_packs_that_whatsapp_takes() {
        for still in 0..130 {
            for moving in [0, 1, 2, 3, 30, 31, 61] {
                let all = here(still, moving);
                let (parts, left_out) = divide("p", &[], &all);
                assert!(parts.iter().all(|p| (LEAST..=MOST).contains(&p.stickers.len())), "{still} {moving}: {:?}", sizes(&parts));
                let placed: HashSet<&String> = parts.iter().flat_map(|p| &p.stickers).collect();
                assert_eq!(placed.len() + left_out as usize, all.len());
                let few = |n: usize| if n < LEAST { n } else { 0 };
                assert_eq!(left_out as usize, few(still) + few(moving));
                let ids: HashSet<&String> = parts.iter().map(|p| &p.id).collect();
                assert_eq!(ids.len(), parts.len());
                assert_eq!(divide("p", &parts, &all).0, parts, "nothing moves without need");
            }
        }
        assert_eq!(sizes(&divide("p", &[], &here(31, 5)).0), [(false, 27), (false, 4), (true, 5)]);
    }

    #[test]
    fn packs_that_whatsapp_has_follow_the_library() {
        let (mut parts, _) = divide("p", &[], &here(29, 0));
        parts[0].added = true;
        // One fits, and the other two need a third.
        let (more, left_out) = divide("p", &parts, &here(32, 0));
        assert_eq!((sizes(&more), left_out), (vec![(false, 29), (false, 3)], 0));
        assert!(more[0].added && !more[1].added && more[0].id == parts[0].id);
        assert!(more[0].mark("x") != parts[0].mark("x") || more[0].stickers == parts[0].stickers);
        // Fewer than a pack can have: the last one stays.
        let (few, _) = divide("p", &parts, &here(2, 0));
        assert_eq!(few, parts);
        parts[0].added = false;
        assert!(divide("p", &parts, &here(2, 0)).0.is_empty());
    }

    #[test]
    fn the_name_says_which_part_it_is() {
        let (parts, _) = divide("p", &[], &here(40, 0));
        assert_eq!(name_of("Cats\n", &parts, 1), "Cats · 2");
        assert_eq!(name_of(" ", &parts[..1], 0), "Confluence");
        assert!(name_of(&"🐈".repeat(90), &parts, 1).encode_utf16().count() <= 128);
    }
}
