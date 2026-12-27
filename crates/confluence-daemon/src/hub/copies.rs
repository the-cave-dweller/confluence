//! The sticker library and the accounts: the copies the sticker sync makes
//! there, those the user asks for one by one, and what is taken off again.
//!
//! What is to be taken off an account is written down first and waits in the
//! store until the account has done it, also over a restart. What is to be
//! copied is not: the library tells what each account lacks.

use confluence_core::backend::{Refused, RetryAfter};

use super::*;
use crate::stickers::{Linked, Report};
use crate::store::Removal;
use crate::transfers::BROKE_OFF;

/// Pause after an account was asked for something about a sticker, to stay
/// well clear of the networks' rate limits.
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 1500 });
/// Longest one copy may take: it can include a conversion, an upload and
/// the waits a network asks for between requests, which the backends sit
/// out themselves for some minutes before they give up.
const TIMEOUT: Duration = Duration::from_secs(600);
/// How long an account is left alone after it failed. Doubled for every
/// further failure in a row, up to `BACKOFF_MAX`.
const BACKOFF: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(1800);
/// Failures after which an account is taken to refuse a sticker.
pub(super) const TRIES: u32 = 3;
/// The service does not end before a copy the user asked for, unless that has
/// to wait for longer than this.
const PATIENCE: Duration = Duration::from_secs(60);
/// Stands for a wait that no clock can hold.
const FOREVER: Duration = Duration::from_secs(365 * 86_400);

pub(crate) const NO_STICKER: &str = "no such sticker";
/// "Add to…" has nobody to give the sticker to.
pub(super) const NOBODY_THERE: &str = "No account of that network is connected";

/// What an account said when it was asked for something about a sticker.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Answer {
    Done,
    /// Its network wants to be asked again later.
    Wait(Duration),
    /// Asking again cannot help.
    Refused,
    Failed,
}

/// An account that can be asked for something now.
pub(super) struct Target {
    pub(super) account: String,
    pub(super) network: Protocol,
    backend: BackendRef,
}

/// What the accounts are asked for about stickers, and how that went. One
/// thing about one sticker is asked at a time.
#[derive(Default)]
pub(super) struct Copies {
    /// Of whoever asks an account.
    turn: tokio::sync::Mutex<()>,
    /// What is being copied or taken off now: the sticker and the account.
    now: Mutex<Option<(String, String)>>,
    /// The copies the user asked for one by one, sticker and account, that are
    /// still to be made, in that order.
    asked: Mutex<Vec<(String, String)>>,
    /// How often each copy failed. At `TRIES` the account is taken to refuse
    /// the sticker, which is left alone until the daemon restarts.
    pub(super) failed: Mutex<HashMap<(String, String), u32>>,
    /// The same for what is to be taken off, until the account is connected the
    /// next time: that waits in the store, and nobody would ask for it again.
    stuck: Mutex<HashMap<(String, String), u32>>,
    /// Why the last try of each of those failed, for the packs they are in.
    said: Mutex<HashMap<(String, String), String>>,
    /// Accounts that are left alone for now: until when, and how many times
    /// in a row they failed. None: the network named the time.
    pub(super) paused: Mutex<HashMap<String, (Instant, u32)>>,
}

impl Hub {
    pub(super) fn whatsapp_copying(&self) -> bool {
        lock(&self.copies.now).as_ref().is_some_and(|(_, account)| !self.active_chat(account, ""))
    }

    /// Every linked account with its network. The WhatsApp in ARTON takes whole
    /// packs only, and by another way (`native_packs`).
    pub(super) fn linked(&self) -> Vec<Linked> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.id != native::ACCOUNT)
            .map(|e| (e.account.id.clone(), e.account.protocol))
            .collect()
    }

    /// The accounts that are connected.
    pub(super) fn takers(&self) -> Vec<Target> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.id != native::ACCOUNT)
            .filter(|e| e.account.state == AccountState::Online && self.active_chat(&e.account.id, ""))
            .filter_map(|e| Some(Target { account: e.account.id.clone(), network: e.account.protocol, backend: e.backend.clone()? }))
            .collect()
    }

    /// The accounts of a network that have a backend.
    fn connected_to(&self, network: Protocol) -> Vec<String> {
        lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.protocol == network && e.account.id != native::ACCOUNT && e.backend.is_some())
            .map(|e| e.account.id.clone())
            .collect()
    }

    /// `stickers::mirror_is_favorite` of an account, also while it has no
    /// backend that could be asked.
    pub(super) fn mirror_is_favorite(&self, account: &str) -> bool {
        lock(&self.accounts)
            .iter()
            .find(|e| e.account.id == account)
            .is_some_and(|e| stickers::mirror_is_favorite(e.copies_apart, e.account.protocol))
    }

    /// The same of the copy that an account has of a sticker, which can be from
    /// before its network kept them apart.
    fn copy_is_favorite(&self, store: &Store, sticker: &str, account: &str) -> bool {
        self.mirror_is_favorite(account) || store.is_starred_copy(sticker, account).unwrap_or(false)
    }

    /// Whether an account is not to be asked for anything for now.
    pub(super) fn is_left_alone(&self, account: &str) -> bool {
        lock(&self.copies.paused).get(account).is_some_and(|(until, _)| *until > Instant::now())
    }

    pub(super) fn sync_status(&self) -> StickerSyncStatus {
        let (all, removals, shelf) = {
            let store = lock(&self.store);
            (store.stickers().unwrap_or_default(), store.removals(None).unwrap_or_default(), self.shelf(&store).unwrap_or_default())
        };
        let online: Vec<Linked> = self.takers().into_iter().map(|t| (t.account, t.network)).collect();
        let failed = lock(&self.copies.failed).clone();
        let stuck = lock(&self.copies.stuck).clone();
        let is_over =
            |tries: &HashMap<(String, String), u32>, sticker: &str, account: &str| {
                tries.get(&(sticker.to_string(), account.to_string())).is_some_and(|n| *n >= TRIES)
            };
        let mut pending: Vec<StickerSyncCount> = Vec::new();
        for (_, network) in &online {
            if pending.iter().any(|p| p.network == *network) {
                continue;
            }
            // Counted once, however many of its accounts lack it.
            let is_missing = |s: &&Sticker| {
                let mut accounts = online.iter().filter(|(_, n)| n == network);
                accounts.any(|account| shelf.lacks(s, account, true) && !is_over(&failed, &s.id, &account.0))
            };
            pending.push(StickerSyncCount { network: *network, count: all.iter().filter(is_missing).count() as u32 });
        }
        let undoing = self.sync_undo.load(Ordering::SeqCst);
        // A favourite that was taken back is no copy.
        let is_removal = |r: &Removal| (r.copy || !all.iter().any(|s| s.id == r.sticker)) && !is_over(&stuck, &r.sticker, &r.account);
        StickerSyncStatus {
            enabled: self.sticker_sync.load(Ordering::Relaxed),
            running: self.sync_running.load(Ordering::Relaxed) || undoing,
            pending,
            copied: all.iter().map(|s| s.mirrored.iter().filter(|n| shelf.says(&s.id, **n) != Some(true)).count() as u32).sum(),
            failed: failed.values().filter(|n| **n >= TRIES).count() as u32,
            removing: undoing || self.sync_undoing.load(Ordering::SeqCst) || removals.iter().any(is_removal),
            asked: lock(&self.copies.asked).len() as u32,
        }
    }

    pub(super) fn emit_sync_status(&self) {
        self.emit(Event::StickerSync { status: self.sync_status() });
    }

    /// Whether a copy the user asked for is about to be made.
    pub(super) fn has_copies_to_make(&self) -> bool {
        let asked: HashSet<String> = lock(&self.copies.asked).iter().map(|(_, account)| account.clone()).collect();
        self.can_go_on_soon(asked.iter())
    }

    /// Whether one of these accounts is connected and need not be left alone
    /// for long.
    pub(super) fn can_go_on_soon<'a>(&self, mut accounts: impl Iterator<Item = &'a String>) -> bool {
        let paused = lock(&self.copies.paused).clone();
        let soon = Instant::now() + PATIENCE;
        accounts.any(|account| self.is_online(account) && paused.get(account).is_none_or(|(until, _)| *until <= soon))
    }

    /// Changes a stored sticker and tells clients.
    pub(super) fn change_sticker<T>(&self, id: &str, change: impl FnOnce(&Store, &mut Sticker) -> Result<T>) -> Result<T> {
        let (done, changed) = {
            let store = lock(&self.store);
            store.together(|store| {
                let before = store.sticker(id)?.ok_or_else(|| anyhow!(NO_STICKER))?;
                let mut sticker = before.clone();
                let done = change(store, &mut sticker)?;
                if sticker != before {
                    store.save_sticker(&sticker)?;
                }
                Ok((done, sticker != before))
            })?
        };
        if changed {
            self.tell_stickers();
        }
        Ok(done)
    }

    /// Waits for an account's answer about a sticker, for as long as a copy
    /// may take.
    async fn answered(&self, sticker: &str, account: &str, work: impl Future<Output = Result<()>>) -> Answer {
        if !self.active_chat(account, "") {
            return Answer::Wait(PAUSE);
        }
        let key = (sticker.to_string(), account.to_string());
        let error = match tokio::time::timeout(TIMEOUT, work).await {
            Ok(Ok(())) => {
                lock(&self.copies.said).remove(&key);
                return Answer::Done;
            }
            Ok(Err(e)) => e,
            Err(_) => anyhow!(BROKE_OFF),
        };
        log::warn!("[stickers] {account} for sticker {sticker}: {error:#}");
        lock(&self.copies.said).insert(key, in_words(&error));
        match error.downcast_ref::<RetryAfter>() {
            // One that names no time says nothing more than any other.
            Some(RetryAfter(wait)) if !wait.is_zero() => Answer::Wait(*wait),
            _ if error.downcast_ref::<Refused>().is_some() => Answer::Refused,
            _ => Answer::Failed,
        }
    }

    /// Leaves an account alone for a while, `streak` failures in a row being
    /// the reason.
    pub(super) fn leave_alone(&self, account: &str, wait: Duration, streak: u32) {
        let wait = wait.min(FOREVER);
        lock(&self.copies.paused).insert(account.to_string(), (Instant::now() + wait, streak));
        // Nothing else goes on when the wait is over.
        let hub = self.arc();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            hub.sync_kick.notify_one();
            hub.work_on_packs();
            hub.work_off().await;
        });
    }

    /// The same after a failure. The cause may be the network's trouble of the
    /// moment (the connection is poor) as well as the sticker, so nothing is
    /// asked of the account for a while, longer after each failure in a row,
    /// and a sticker is only given up when it failed `TRIES` times.
    pub(super) fn back_off(&self, account: &str) {
        let streak = lock(&self.copies.paused).get(account).map_or(0, |(_, streak)| *streak);
        let wait = BACKOFF.saturating_mul(1 << streak.min(16)).min(BACKOFF_MAX);
        self.leave_alone(account, wait, streak + 1);
    }

    /// The sticker sync: while it is on, copies every sticker of the
    /// library to each connected account that lacks it, one at a time. Those
    /// the user asked for, one by one or with their pack, come first, also while
    /// it is off. It also takes the copies back when asked, so that the two never run side
    /// by side.
    pub(crate) async fn sync_worker(self: Arc<Hub>) {
        loop {
            self.sync_kick.notified().await;
            loop {
                let is_on = self.sticker_sync.load(Ordering::Relaxed);
                if is_on || self.sync_undo.load(Ordering::Relaxed) {
                    self.sync_running.store(true, Ordering::Relaxed);
                }
                // Asked for during a copy, the undo starts when that copy ends.
                if self.sync_undo.load(Ordering::SeqCst) {
                    // One of the two says so at every moment until it is over.
                    self.sync_undoing.store(true, Ordering::SeqCst);
                    self.sync_undo.store(false, Ordering::SeqCst);
                    self.undo_sync().await;
                    self.sync_undoing.store(false, Ordering::SeqCst);
                    self.presence.look_again();
                } else if !self.copy_next().await {
                    break;
                }
            }
            self.sync_running.store(false, Ordering::Relaxed);
            self.emit_sync_status();
            self.presence.look_again();
        }
    }

    /// The next copy to make, if there is one that can be made right now.
    fn next_copy(&self) -> Option<(Sticker, Target)> {
        let mut targets = self.takers();
        targets.retain(|t| !self.is_left_alone(&t.account));
        let linked = self.linked();
        let (all, shelf) = {
            let store = lock(&self.store);
            (store.stickers().unwrap_or_default(), self.shelf(&store).unwrap_or_default())
        };
        let failed = lock(&self.copies.failed).clone();
        let (mut next, mut over) = (None, Vec::new());
        for (sticker, account) in lock(&self.copies.asked).iter() {
            let of = linked.iter().find(|(id, _)| id == account);
            let known = all.iter().find(|s| s.id == *sticker);
            match known.filter(|s| of.is_some_and(|of| stickers::lacks(s, of, &linked))) {
                Some(s) => {
                    if let Some(at) = targets.iter().position(|t| t.account == *account) {
                        next = Some((s.clone(), at));
                        break;
                    }
                }
                // It is there by now, or not wanted any more.
                None => over.push((sticker.clone(), account.clone())),
            }
        }
        lock(&self.copies.asked).retain(|asked| !over.contains(asked));
        if next.is_none() {
            let accounts: Vec<Linked> = targets.iter().map(|t| (t.account.clone(), t.network)).collect();
            let is_left = |sticker: &Sticker, account: &str| {
                failed.get(&(sticker.id.clone(), account.to_string())).is_none_or(|n| *n < TRIES)
            };
            let is_on = self.sticker_sync.load(Ordering::Relaxed);
            // Those of the packs that the user put on a network come first.
            let mut found = shelf.next_copy(&all, &accounts, is_left);
            if found.is_none() && is_on {
                let lacking = |s: &Sticker| accounts.iter().find(|a| shelf.lacks(s, a, true) && is_left(s, &a.0)).cloned();
                found = all.iter().find_map(|s| Some((s.clone(), lacking(s)?)));
            }
            next = found.and_then(|(s, (account, _))| Some((s, targets.iter().position(|t| t.account == account)?)));
        }
        let (sticker, at) = next?;
        Some((sticker, targets.swap_remove(at)))
    }

    /// Makes the next copy that an account lacks. False when there is none
    /// to make right now.
    async fn copy_next(&self) -> bool {
        let _turn = self.copies.turn.lock().await;
        let Some((sticker, to)) = self.next_copy() else { return false };
        let key = (sticker.id.clone(), to.account.clone());
        *lock(&self.copies.now) = Some(key.clone());
        let file = PathBuf::from(&sticker.path);
        let answer = self.answered(&key.0, &key.1, to.backend.mirror_sticker(&file, &sticker.keywords)).await;
        let is_made = answer == Answer::Done;
        match answer {
            Answer::Done => {
                lock(&self.copies.paused).remove(&to.account);
                lock(&self.copies.failed).remove(&key);
                self.note_copy(&sticker, &to);
            }
            Answer::Wait(wait) => self.leave_alone(&to.account, wait, 0),
            Answer::Refused => {
                lock(&self.copies.failed).insert(key.clone(), TRIES);
            }
            // Otherwise the connection went away under the copy, which says
            // nothing about the sticker: it is tried again once it is back.
            Answer::Failed if self.is_online(&to.account) => {
                *lock(&self.copies.failed).entry(key.clone()).or_insert(0) += 1;
                self.back_off(&to.account);
            }
            Answer::Failed => {}
        }
        if is_made || lock(&self.copies.failed).get(&key).is_some_and(|n| *n >= TRIES) {
            lock(&self.copies.asked).retain(|asked| *asked != key);
        }
        *lock(&self.copies.now) = None;
        self.settle_packs();
        self.emit_sync_status();
        Self::rest(to.network).await;
        true
    }

    /// Records a copy that was made.
    fn note_copy(&self, sticker: &Sticker, to: &Target) {
        let linked = self.linked();
        if !linked.iter().any(|(id, _)| *id == to.account) {
            return;
        }
        let noted = {
            let store = lock(&self.store);
            store.together(|store| {
                let known = store.sticker(&sticker.id)?.filter(|s| !s.excluded.contains(&to.network));
                let Some(mut s) = known else {
                    // Removed, or taken out of the network, while it was copied.
                    stickers::owe(store, self.removal(sticker, (&to.account, to.network), true, false))?;
                    return Ok(false);
                };
                stickers::hold(&mut s, to.network, std::slice::from_ref(&to.account), true, &linked);
                store.save_sticker(&s)?;
                // Its pack was taken off that network while it was copied.
                let is_wanted = self.shelf(store)?.wants(&s, to.network, true);
                if !is_wanted {
                    stickers::owe(store, self.removal(&s, (&to.account, to.network), true, false))?;
                }
                Ok(is_wanted)
            })
        };
        match noted {
            Ok(true) => self.tell_stickers(),
            Ok(false) => self.clear_off(),
            Err(e) => {
                log::error!("[hub] saving sticker: {e:#}");
                // It must not be copied again right away.
                self.back_off(&to.account);
            }
        }
    }

    async fn rest(network: Protocol) {
        if network != Protocol::Demo {
            tokio::time::sleep(PAUSE).await;
        }
    }

    pub(super) fn removal(&self, sticker: &Sticker, (account, network): (&str, Protocol), copy: bool, favorite: bool) -> Removal {
        let (path, account) = (sticker.path.clone(), account.to_string());
        Removal { sticker: sticker.id.clone(), account, network, path, copy, favorite, undo: false }
    }

    /// Works off in the background what is to be taken off the accounts. The
    /// service does not end before what can be done now is done.
    pub(super) fn clear_off(&self) {
        if lock(&self.store).removals(None).is_ok_and(|left| left.is_empty()) {
            return;
        }
        self.emit_sync_status();
        let (hub, pending) = (self.arc(), self.is_pending());
        tokio::spawn(async move {
            hub.work_off().await;
            drop(pending);
        });
    }

    /// Takes off the accounts, one by one, what is to go and can go now.
    async fn work_off(&self) {
        let mut pending = None;
        loop {
            let _turn = self.copies.turn.lock().await;
            let Some((removal, from)) = self.next_removal() else { return };
            pending.get_or_insert_with(|| self.is_pending());
            self.take_from(&removal, &from).await;
            self.settle_packs();
            self.emit_sync_status();
            Self::rest(from.network).await;
        }
    }

    fn next_removal(&self) -> Option<(Removal, Target)> {
        let waiting = lock(&self.store).removals(None).unwrap_or_default();
        if waiting.is_empty() {
            return None;
        }
        let mut targets = self.takers();
        targets.retain(|t| !self.is_left_alone(&t.account));
        waiting.into_iter().find_map(|r| {
            let at = targets.iter().position(|t| t.account == r.account)?;
            (!self.is_stuck(&r.sticker, &r.account)).then(|| (r, targets.swap_remove(at)))
        })
    }

    /// Whether an account is not asked any more to drop a sticker, until it is
    /// connected the next time.
    pub(super) fn is_stuck(&self, sticker: &str, account: &str) -> bool {
        lock(&self.copies.stuck).get(&(sticker.to_string(), account.to_string())).is_some_and(|n| *n >= TRIES)
    }

    /// What an account said when it did not do what it was asked about a
    /// sticker.
    pub(super) fn why_not(&self, sticker: &str, account: &str) -> Option<String> {
        lock(&self.copies.said).get(&(sticker.to_string(), account.to_string())).cloned()
    }

    /// How that went does not count any more.
    pub(super) fn forget_tries(&self, is_one: impl Fn(&str, &str) -> bool) {
        lock(&self.copies.failed).retain(|(sticker, account), _| !is_one(sticker, account));
        lock(&self.copies.stuck).retain(|(sticker, account), _| !is_one(sticker, account));
        lock(&self.copies.said).retain(|(sticker, account), _| !is_one(sticker, account));
    }

    /// Asks an account to drop a sticker: the copy that was made there, the
    /// favourite, or both.
    async fn take_from(&self, removal: &Removal, from: &Target) {
        let (id, account, file) = (removal.sticker.as_str(), from.account.as_str(), PathBuf::from(&removal.path));
        let (known, is_one_entry) = {
            let store = lock(&self.store);
            (store.sticker(id).ok().flatten(), self.copy_is_favorite(&store, id, account))
        };
        let is_favorite = known.as_ref().is_some_and(|s| s.favorite);
        let mut settled = None;
        if removal.undo && is_favorite && is_one_entry {
            // The user made the sticker a favourite meanwhile: the entry is
            // theirs now.
            settled = Some((Answer::Done, None));
        } else if !file.is_file() {
            log::warn!("[stickers] the file of sticker {id} is gone, and {account} keeps it");
            settled = Some((Answer::Refused, Some(Answer::Refused)));
        }
        if let Some((copy, favorite)) = settled {
            if !self.note_removal(removal, Some(copy), favorite, false) {
                self.back_off(account);
            }
            return;
        }
        *lock(&self.copies.now) = Some((id.to_string(), account.to_string()));
        // Each on its own: one may work without a connection where the
        // other does not.
        let mut copy = None;
        if removal.copy {
            copy = Some(self.answered(id, account, from.backend.unmirror_sticker(&file)).await);
        }
        let waits = |answer: &Option<Answer>| matches!(answer, Some(Answer::Wait(_)));
        let mut favorite = None;
        if removal.favorite && !waits(&copy) {
            favorite = Some(self.answered(id, account, from.backend.sticker_favorite(&file, false)).await);
        } else if copy == Some(Answer::Done) && from.network == Protocol::Matrix && !is_favorite {
            // Earlier versions kept the copies there among the favourites.
            copy = Some(self.answered(id, account, from.backend.sticker_favorite(&file, false)).await);
        }
        // Nothing says that there is a copy: this was in case there is one.
        let is_copy = known.is_none_or(|s| stickers::copied_to(&s, from.network, &self.linked()).contains(&removal.account));
        if copy == Some(Answer::Failed) && !is_copy && self.is_online(account) {
            copy = Some(Answer::Refused);
        }
        let is_noted = self.note_removal(removal, copy, favorite, true);
        *lock(&self.copies.now) = None;
        let key = (removal.sticker.clone(), removal.account.clone());
        let answers = [copy, favorite];
        if let Some(wait) = answers.iter().flatten().find_map(|a| if let Answer::Wait(wait) = a { Some(*wait) } else { None }) {
            self.leave_alone(account, wait, 0);
        } else if !is_noted {
            // It must not be asked for the same again right away.
            self.back_off(account);
        } else if !answers.contains(&Some(Answer::Failed)) {
            lock(&self.copies.stuck).remove(&key);
            lock(&self.copies.paused).remove(account);
        } else if self.is_online(account) {
            *lock(&self.copies.stuck).entry(key).or_insert(0) += 1;
            self.back_off(account);
        }
    }

    /// Records what an account said to that. A copy that it could not take off
    /// stays recorded as one. With `whole` the account does not hold the
    /// sticker any more once its copy is gone. No: it could not be written down,
    /// and the removal still waits.
    fn note_removal(&self, removal: &Removal, copy: Option<Answer>, favorite: Option<Answer>, whole: bool) -> bool {
        let is_over = |answer| matches!(answer, Some(Answer::Done | Answer::Refused));
        let linked = self.linked();
        let noted = {
            let store = lock(&self.store);
            store.together(|store| {
                // More may be asked for by now, or it is not wanted any more.
                let now = store.removals(Some(&removal.sticker))?.into_iter().find(|r| r.account == removal.account);
                let is_wanted = now.is_some();
                if let Some(now) = now {
                    let (copy, favorite) = (now.copy && !is_over(copy), now.favorite && !is_over(favorite));
                    store.save_removal(&Removal { copy, favorite, ..now })?;
                }
                if copy == Some(Answer::Done) {
                    store.forget_starred_copy(&removal.sticker, Some(&removal.account))?;
                }
                let gone = (copy == Some(Answer::Done)).then(|| store.sticker(&removal.sticker)).transpose()?.flatten();
                if let Some(mut s) = gone {
                    // Filed there again as a favourite, it is there once that
                    // was said, which is what comes next.
                    let whole = whole && (is_wanted || !s.favorite);
                    stickers::let_go(&mut s, &(removal.account.clone(), removal.network), whole, &linked);
                    store.save_sticker(&s)?;
                }
                Ok(())
            })
        };
        if let Err(e) = noted {
            log::error!("[hub] saving sticker: {e:#}");
            return false;
        }
        if copy == Some(Answer::Done) {
            self.tell_stickers();
        }
        stickers::remove_file(&self.store, &removal.sticker, &removal.path);
        true
    }

    /// An account is connected again: what it could not take off before gets
    /// another chance. The wait after its last failure still holds.
    pub(super) fn retry_removals(&self, account: &str) {
        lock(&self.copies.stuck).retain(|(_, of), _| of != account);
    }

    /// Takes every copy that was made off the accounts, and stops when the user
    /// turns the sync on again. An account that is away has it done when it
    /// is back.
    pub(super) async fn undo_sync(&self) {
        lock(&self.copies.asked).clear();
        lock(&self.copies.stuck).clear();
        let linked = self.linked();
        let mut changed = false;
        let wanted = {
            let store = lock(&self.store);
            store.together(|store| {
                if self.sticker_sync.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                let shelf = self.shelf(store)?;
                for mut s in store.stickers()?.into_iter().filter(|s| !s.mirrored.is_empty()) {
                    let before = s.clone();
                    // What the user put there with its pack goes with its pack.
                    for network in before.mirrored.iter().copied().filter(|n| shelf.says(&before.id, *n) != Some(true)) {
                        store.set_filed(&s.id, network, false)?;
                        let accounts = stickers::copied_to(&s, network, &linked);
                        for account in &accounts {
                            // Where the copy is an entry among the favourites and
                            // the user made the sticker a favourite, the entry is
                            // theirs now.
                            if s.favorite && self.copy_is_favorite(store, &s.id, account) {
                                stickers::let_go(&mut s, &(account.clone(), network), false, &linked);
                                store.forget_starred_copy(&s.id, Some(account))?;
                            } else {
                                stickers::owe(store, Removal { undo: true, ..self.removal(&s, (account, network), true, false) })?;
                            }
                        }
                        if accounts.is_empty() {
                            // Nobody is left to have one.
                            s.mirrored.retain(|n| *n != network);
                            s.networks.retain(|n| *n != network);
                        }
                    }
                    if s != before {
                        store.save_sticker(&s)?;
                        changed = true;
                    }
                }
                Ok(true)
            })
        };
        match wanted {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => return log::error!("[hub] taking the copies back: {e:#}"),
        }
        if changed {
            self.tell_stickers();
        }
        self.emit_sync_status();
        self.work_off().await;
    }

    /// The sync was turned on: what a network refused gets another chance, and
    /// copies that were still to be taken back stay.
    pub(super) fn start_sync(&self) {
        lock(&self.copies.failed).clear();
        // Not the waits a network asked for.
        lock(&self.copies.paused).retain(|_, (_, streak)| *streak == 0);
        if let Err(e) = lock(&self.store).keep_copies() {
            log::error!("[hub] keeping the copies: {e:#}");
        }
        self.sync_kick.notify_one();
    }

    /// Adds a sticker that accounts of a network hold to the library, or the
    /// user puts there (`asked`). Tells whether that changed it.
    pub(super) fn take_sticker(
        &self,
        file: &std::path::Path,
        info: &StickerInfo,
        (accounts, network): (&[String], Protocol),
        asked: bool,
    ) -> Result<Option<(Sticker, bool)>> {
        let mirror_is_favorite = accounts.iter().any(|account| self.mirror_is_favorite(account));
        let report = Report { network, accounts, mirror_is_favorite, linked: &self.linked() };
        stickers::sync(&self.store, file, info, &report, asked)
    }

    /// Makes a sticker of a conversation a favourite of the library and of a
    /// network.
    pub(super) async fn save_sticker(&self, file: PathBuf, network: Protocol) -> Result<()> {
        let told = self.connected_to(network);
        let holders = told.clone();
        let info = StickerInfo { favorite: true, ..StickerInfo::default() };
        let (sticker, _) = self
            .blocking(move |hub| hub.take_sticker(&file, &info, (&holders, network), true))
            .await?
            .ok_or_else(|| anyhow!("the sticker could not be saved"))?;
        lock(&self.store).set_filed(&sticker.id, network, true)?;
        self.tell_stickers();
        self.star(&sticker, told);
        // The other networks may lack it now.
        self.sync_kick.notify_one();
        Ok(())
    }

    /// Tells accounts, which may keep favourites on their servers, in the
    /// background that a sticker is one now.
    fn star(&self, sticker: &Sticker, accounts: Vec<String>) {
        if accounts.is_empty() {
            return;
        }
        let (hub, pending, id, file) = (self.arc(), self.is_pending(), sticker.id.clone(), PathBuf::from(&sticker.path));
        tokio::spawn(async move {
            // After what is being taken off right now.
            let turn = hub.copies.turn.lock().await;
            for account in accounts {
                let wanted = lock(&hub.store).sticker(&id).ok().flatten().is_some_and(|s| s.favorite);
                let Some(backend) = hub.backend(&account).ok().filter(|_| wanted) else { continue };
                if let Answer::Wait(wait) = hub.answered(&id, &account, backend.sticker_favorite(&file, true)).await {
                    hub.leave_alone(&account, wait, 0);
                }
            }
            drop(turn);
            drop(pending);
        });
    }

    /// Makes a sticker a favourite or takes that back, here and on the accounts
    /// that hold it. One that is away is told that it is none any more when it
    /// is back.
    pub(super) fn set_sticker_favorite(&self, id: &str, favorite: bool) -> Result<()> {
        let linked = self.linked();
        let (sticker, told) = self.change_sticker(id, |store, s| {
            let mut told = Vec::new();
            if s.favorite != favorite {
                s.favorite = favorite;
                if favorite {
                    store.forget_starred_copy(id, None)?;
                }
                for (account, network) in &linked {
                    if !stickers::holders(s, *network, &linked).contains(account) {
                        continue;
                    }
                    if favorite {
                        let known = store.removals(Some(id))?.into_iter().find(|r| r.account == *account);
                        if let Some(known) = known {
                            store.save_removal(&Removal { favorite: false, ..known })?;
                        }
                        told.push(account.clone());
                    } else if !(stickers::copied_to(s, *network, &linked).contains(account) && self.copy_is_favorite(store, id, account)) {
                        // Where the copy is an entry among the account's
                        // favourites, taking the favourite back would take the
                        // copy away.
                        stickers::owe(store, self.removal(s, (account, *network), false, true))?;
                    }
                }
            }
            Ok((s.clone(), told))
        })?;
        self.star(&sticker, told);
        if !favorite {
            self.clear_off();
        }
        Ok(())
    }

    /// Files a sticker of the library under a network as well: as a favourite,
    /// or as a copy like those of the sync, which the worker makes.
    pub(super) fn file_sticker(&self, id: &str, network: Protocol, favorite: bool) -> Result<()> {
        let linked = self.linked();
        if favorite {
            let told = self.connected_to(network);
            let sticker = self.change_sticker(id, |store, s| {
                stickers::take_in(store, s, network, &linked)?;
                stickers::hold(s, network, &told, false, &linked);
                store.forget_starred_copy(id, None)?;
                store.set_filed(id, network, true)?;
                s.favorite = true;
                Ok(s.clone())
            })?;
            self.star(&sticker, told);
            return Ok(());
        }
        let online: Vec<Linked> =
            self.takers().into_iter().filter(|t| t.network == network).map(|t| (t.account, t.network)).collect();
        let wanted: Vec<(String, String)> = self.change_sticker(id, |store, s| {
            if s.networks.contains(&network) || self.shelf(store)?.is_there(s, network) {
                // Already there. It must not become a copy, which goes when the
                // copies do.
                store.set_filed(id, network, true)?;
                return Ok(Vec::new());
            }
            if online.is_empty() {
                bail!(NOBODY_THERE);
            }
            stickers::take_in(store, s, network, &linked)?;
            store.set_filed(id, network, true)?;
            // Where its pack is, it goes back into that.
            store.save_sticker(s)?;
            if self.redo_packs(store, id, network)? {
                return Ok(Vec::new());
            }
            let now = lock(&self.copies.now).clone();
            let is_going = |account: &str| now.as_ref().is_some_and(|(sticker, of)| sticker == id && of == account);
            let lacking = online.iter().filter(|a| stickers::lacks(s, a, &linked) || is_going(&a.0));
            Ok(lacking.map(|(account, _)| (id.to_string(), account.clone())).collect())
        })?;
        if wanted.is_empty() {
            self.work_on_packs();
            return Ok(());
        }
        lock(&self.copies.failed).retain(|copy, _| !wanted.contains(copy));
        {
            let mut asked = lock(&self.copies.asked);
            asked.retain(|copy| !wanted.contains(copy));
            asked.extend(wanted);
        }
        self.emit_sync_status();
        self.sync_kick.notify_one();
        Ok(())
    }

    /// Takes a sticker out of a network, where it is not filed again by itself.
    pub(super) fn unfile_sticker(&self, id: &str, network: Protocol) -> Result<()> {
        let (linked, connected) = (self.linked(), self.connected_to(network));
        self.change_sticker(id, |store, s| {
            stickers::settle(s, network, &linked);
            for (account, _) in linked.iter().filter(|(_, n)| *n == network) {
                if s.accounts.contains(account) || s.mirrored_accounts.contains(account) || connected.contains(account) {
                    // Where favourites are kept apart from the copies, the
                    // sticker may be held as either.
                    let favorite = !self.mirror_is_favorite(account);
                    stickers::owe(store, self.removal(s, (account, network), true, favorite))?;
                }
            }
            s.accounts.retain(|id| !linked.iter().any(|(account, n)| account == id && *n == network));
            s.networks.retain(|n| *n != network);
            // A copy is one until its account has dropped it.
            if !linked.iter().any(|(account, n)| *n == network && s.mirrored_accounts.contains(account)) {
                s.mirrored.retain(|n| *n != network);
            }
            // It leaves the copies of its packs as well.
            self.redo_packs(store, id, network)?;
            store.set_filed(id, network, false)?;
            if !s.excluded.contains(&network) {
                s.excluded.push(network);
            }
            Ok(())
        })?;
        self.work_on_packs();
        self.forget_asked(|sticker, account| sticker == id && linked.iter().any(|(of, n)| of == account && *n == network));
        self.clear_off();
        Ok(())
    }

    /// Takes a sticker out of the library and off the accounts, which need its
    /// file to name it: that goes when all of them were told. This can take a
    /// while, and the user may be removing many: it is not waited for.
    pub(super) fn remove_sticker(&self, id: &str) -> Result<()> {
        let linked = self.linked();
        let removed = stickers::remove(&self.store, id, |s| {
            let now = lock(&self.copies.now).clone();
            let mut owed = Vec::new();
            for (account, network) in &linked {
                // What the account holds: a copy, a favourite, or one entry
                // that is both.
                let is_now = now.as_ref().is_some_and(|(sticker, of)| sticker == id && of == account);
                let copy = is_now || stickers::copied_to(s, *network, &linked).contains(account);
                let favorite = s.favorite && stickers::holders(s, *network, &linked).contains(account);
                let favorite = favorite && !(copy && self.mirror_is_favorite(account));
                owed.push(self.removal(s, (account, *network), copy, favorite));
            }
            owed.retain(|r| r.copy || r.favorite);
            owed
        })?;
        removed.ok_or_else(|| anyhow!(NO_STICKER))?;
        let networks: HashSet<Protocol> = linked.iter().map(|(_, network)| *network).collect();
        let left = {
            let store = lock(&self.store);
            store.together(|store| {
                for network in networks {
                    self.redo_packs(store, id, network)?;
                }
                store.tidy_packs()
            })
        };
        if let Err(e) = left {
            log::error!("[hub] taking a sticker out of its packs: {e:#}");
        }
        self.forget_asked(|sticker, _| sticker == id);
        self.tell_stickers();
        self.clear_off();
        self.work_on_packs();
        Ok(())
    }

    /// Copies the user asked for, by the sticker and the account, are not wanted
    /// any more, and how they went does not count.
    fn forget_asked(&self, is_one: impl Fn(&str, &str) -> bool) {
        lock(&self.copies.asked).retain(|(sticker, account)| !is_one(sticker, account));
        self.forget_tries(is_one);
    }

    /// An account is about to join a network: what is recorded for the network
    /// as a whole is of the accounts it had until now.
    pub(super) fn make_room_in(&self, network: Protocol) {
        let linked = self.linked();
        let is_first = !linked.iter().any(|(_, n)| *n == network);
        self.change_stickers(|s| {
            stickers::settle(s, network, &linked);
            if is_first {
                s.networks.retain(|n| *n != network);
                s.mirrored.retain(|n| *n != network);
            }
        });
    }

    /// Forgets which stickers an account held that is gone. When it was the
    /// last one of its network, one linked later starts without them, and the
    /// sync copies them there again.
    pub(super) fn forget_stickers_of(&self, account: &str, network: Protocol) {
        let gone = (account.to_string(), network);
        let mut linked = self.linked();
        linked.push(gone.clone());
        self.change_stickers(|s| stickers::let_go(s, &gone, true, &linked));
    }

    /// The same for what was to be asked of it, under an id that may be given
    /// to another account.
    pub(super) fn forget_copies_of(&self, account: &str) {
        self.forget_asked(|_, of| of == account);
        lock(&self.copies.paused).remove(account);
    }

    /// An account goes on under the id of another: what `from` held, `into`
    /// holds.
    pub(super) fn hand_stickers_over(&self, from: &str, into: &str) {
        self.change_stickers(|s| {
            for holders in [&mut s.accounts, &mut s.mirrored_accounts] {
                if holders.iter().any(|id| id == from) {
                    holders.retain(|id| id != from && id != into);
                    holders.push(into.to_string());
                }
            }
        });
    }

    fn change_stickers(&self, change: impl Fn(&mut Sticker)) {
        let mut changed = false;
        {
            let store = lock(&self.store);
            let done = store.together(|store| {
                for before in store.stickers()? {
                    let mut sticker = before.clone();
                    change(&mut sticker);
                    if sticker != before {
                        store.save_sticker(&sticker)?;
                        changed = true;
                    }
                }
                Ok(())
            });
            if let Err(e) = done {
                log::error!("[hub] saving stickers: {e:#}");
            }
        }
        if changed {
            self.tell_stickers();
            self.emit_sync_status();
        }
    }
}

// One runtime of one thread for each test, as for those of the hub.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::hub::tests::{Fake, hub, hub_on, link, set, set_state, sticker, stored, until};
    use crate::schema::tests::old_database;
    use crate::stickers::tests::{ENV, png, scratch};

    fn fake() -> Arc<Fake> {
        Arc::new(Fake::default())
    }

    /// One that keeps its copies apart from the favourites.
    fn with_sets() -> Arc<Fake> {
        Arc::new(Fake::with_sets())
    }

    async fn add_to(hub: &Hub, sticker: &Sticker, network: Protocol) -> Reply {
        hub.handle(Request::FileSticker { sticker: sticker.id.clone(), network, favorite: false }).await
    }

    async fn remove(hub: &Hub, sticker: &Sticker) {
        assert!(matches!(hub.handle(Request::RemoveSticker { sticker: sticker.id.clone() }).await, Reply::Ok));
    }

    /// Held by accounts, by their ids.
    fn held(network: Protocol, accounts: &[&str]) -> impl Fn(&mut Sticker) {
        let accounts: Vec<String> = accounts.iter().map(|id| id.to_string()).collect();
        move |s| {
            s.networks = vec![network];
            s.accounts = accounts.clone();
        }
    }

    /// The same as copies.
    fn copied(network: Protocol, accounts: &[&str]) -> impl Fn(&mut Sticker) {
        let held = held(network, accounts);
        move |s| {
            held(s);
            (s.mirrored, s.mirrored_accounts) = (s.networks.clone(), s.accounts.clone());
        }
    }

    #[tokio::test]
    async fn a_sticker_added_to_a_network_is_copied_with_the_sync_off() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("add-to");
        let whatsapp = fake();
        link(&hub, "whatsapp-1", Protocol::Whatsapp, Some(whatsapp.clone()));
        link(&hub, "matrix-1", Protocol::Matrix, None);
        tokio::spawn(hub.clone().sync_worker());

        // The user's own is there already, and does not become a copy, which
        // would go with the others.
        let own = sticker(&hub, 1, held(Protocol::Whatsapp, &["whatsapp-1"]));
        assert!(matches!(add_to(&hub, &own, Protocol::Whatsapp).await, Reply::Ok));
        assert!(hub.sync_status().asked == 0 && stored(&hub, &own) == own);

        // Nobody is there to take one, which changes nothing.
        let one = sticker(&hub, 2, |s| s.excluded = vec![Protocol::Matrix, Protocol::Whatsapp]);
        let Reply::Error { message } = add_to(&hub, &one, Protocol::Matrix).await else { panic!() };
        assert_eq!(message, NOBODY_THERE);
        assert_eq!(stored(&hub, &one), one);

        assert!(matches!(add_to(&hub, &one, Protocol::Whatsapp).await, Reply::Ok));
        let status = hub.sync_status();
        assert!(status.asked == 1 && !status.enabled && hub.is_busy(Duration::MAX), "{status:?}");
        until("the copy", || hub.sync_status().asked == 0).await;
        let one = stored(&hub, &one);
        assert_eq!((&one.networks, &one.mirrored, &one.excluded), (&vec![Protocol::Whatsapp], &one.networks, &vec![Protocol::Matrix]));
        assert_eq!((one.accounts, one.mirrored_accounts), (vec!["whatsapp-1".to_string()], vec!["whatsapp-1".to_string()]));
        // The other stickers are none of its business.
        let other = sticker(&hub, 3, |_| {});
        hub.sync_kick.notify_one();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(whatsapp.asked(), ["star"]);
        assert!(stored(&hub, &other).networks.is_empty() && !hub.is_busy(Duration::MAX));

        // One the network does not take is told of, and is not tried again.
        whatsapp.says(Refused("Not this one".into()));
        add_to(&hub, &other, Protocol::Whatsapp).await;
        until("the end of it", || hub.sync_status().asked == 0).await;
        assert_eq!(hub.sync_status().failed, 1);
        assert!(whatsapp.asked().len() == 2 && stored(&hub, &other).networks.is_empty());
        // Unless the user asks for it again.
        add_to(&hub, &other, Protocol::Whatsapp).await;
        until("the copy", || !stored(&hub, &other).networks.is_empty()).await;
        assert_eq!(hub.sync_status().failed, 0);
    }

    #[tokio::test]
    async fn every_account_of_a_network_gets_its_own_copy() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("each-account");
        let (first, second) = (fake(), fake());
        link(&hub, "demo-1", Protocol::Demo, Some(first.clone()));
        link(&hub, "demo-2", Protocol::Demo, Some(second.clone()));
        tokio::spawn(hub.clone().sync_worker());
        // It came from one of the two.
        let one = sticker(&hub, 1, |_| {});
        let info = StickerInfo::default();
        assert!(hub.take_sticker(Path::new(&one.path), &info, (&["demo-1".into()], Protocol::Demo), false).unwrap().unwrap().1);
        assert_eq!(hub.sync_status().pending, [StickerSyncCount { network: Protocol::Demo, count: 1 }]);
        // Recorded by an earlier version, both hold it.
        let old = sticker(&hub, 2, |s| s.networks = vec![Protocol::Demo]);

        hub.handle(Request::SetStickerSync { enabled: true }).await;
        until("the copy", || hub.sync_status().copied == 1).await;
        let copied = stored(&hub, &one);
        assert_eq!((copied.networks, copied.mirrored), (vec![Protocol::Demo], vec![Protocol::Demo]));
        assert_eq!((copied.accounts, copied.mirrored_accounts), (vec!["demo-1".into(), "demo-2".into()], vec!["demo-2".to_string()]));
        assert_eq!((first.asked(), second.asked()), (vec![], vec!["star".to_string()]));

        // Only the copy goes, and the network still has the sticker.
        hub.handle(Request::UndoStickerSync).await;
        until("the undo", || !hub.sync_status().running).await;
        let back = stored(&hub, &one);
        assert!(back.networks == [Protocol::Demo] && back.accounts == ["demo-1"] && back.mirrored.is_empty(), "{back:?}");
        assert_eq!((first.asked().len(), second.asked().len()), (0, 2));

        // The one that had it goes: the network has it no more, but for what
        // both had.
        hub.remove_account("demo-1").await.unwrap();
        assert!(stored(&hub, &one).networks.is_empty());
        let old = stored(&hub, &old);
        assert!(old.networks == [Protocol::Demo] && old.accounts == ["demo-2"], "{old:?}");
    }

    #[tokio::test]
    async fn what_is_removed_leaves_an_account_that_is_away_when_it_is_back() {
        let _guard = lock(&ENV);
        let dir = scratch("removals");
        let start = || hub_on(Store::open(&dir.join("confluence.db")).unwrap(), &dir, outbox::Timing::default());
        let (first, second) = {
            let hub = start();
            link(&hub, "telegram-1", Protocol::Telegram, Some(with_sets()));
            link(&hub, "matrix-1", Protocol::Matrix, None);
            set_state(&hub, "telegram-1", AccountState::Offline);
            set_state(&hub, "matrix-1", AccountState::Offline);
            let first = sticker(&hub, 1, |s| {
                s.favorite = true;
                s.networks = vec![Protocol::Telegram, Protocol::Matrix];
                s.mirrored = vec![Protocol::Telegram];
            });
            remove(&hub, &first).await;
            let second = sticker(&hub, 2, |s| {
                s.favorite = true;
                s.networks = vec![Protocol::Matrix];
            });
            hub.handle(Request::SetStickerFavorite { sticker: second.id.clone(), favorite: false }).await;
            // It does not keep the service running.
            until("nothing to be left to do now", || !hub.is_busy(Duration::MAX)).await;
            let status = hub.sync_status();
            assert!(status.removing && !status.running, "{status:?}");
            (first, second)
        };

        // The service was started again.
        let hub = start();
        assert!(hub.sync_status().removing && Path::new(&first.path).is_file());
        let (telegram, matrix) = (with_sets(), with_sets());
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));
        link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
        for account in ["telegram-1", "matrix-1"] {
            set_state(&hub, account, AccountState::Connecting);
        }
        // Until it was told, what an account says of its favourites is old.
        let star = StickerInfo { favorite: true, ..StickerInfo::default() };
        hub.sync_sticker("matrix-1", Path::new(&second.path), star.clone());
        assert!(!stored(&hub, &second).favorite);

        hub.account_state("telegram-1", AccountState::Online);
        until("Telegram to be told", || telegram.asked() == ["unmirror", "unstar"]).await;
        assert!(hub.sync_status().removing && Path::new(&first.path).is_file());
        hub.account_state("matrix-1", AccountState::Online);
        until("Matrix to be told of both", || matrix.asked() == ["unstar", "unstar"]).await;
        until("the file to go", || !Path::new(&first.path).exists()).await;
        assert!(!hub.sync_status().removing && Path::new(&second.path).is_file());
        hub.sync_sticker("matrix-1", Path::new(&second.path), star);
        assert!(stored(&hub, &second).favorite);
    }

    #[tokio::test]
    async fn an_account_that_goes_takes_what_it_was_to_be_told_along() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("removals-gone");
        link(&hub, "demo-1", Protocol::Demo, None);
        set_state(&hub, "demo-1", AccountState::Offline);
        let one = sticker(&hub, 1, copied(Protocol::Demo, &["demo-1"]));
        remove(&hub, &one).await;
        assert!(Path::new(&one.path).is_file() && hub.sync_status().removing);
        hub.remove_account("demo-1").await.unwrap();
        assert!(!Path::new(&one.path).exists() && !hub.sync_status().removing);
    }

    #[tokio::test]
    async fn a_sticker_that_goes_while_it_is_copied_is_taken_off_again() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("gone-while-copied");
        let demo = Arc::new(Fake::slow(Duration::from_millis(60)));
        link(&hub, "demo-1", Protocol::Demo, Some(demo.clone()));
        tokio::spawn(hub.clone().sync_worker());
        for (n, taken_out) in [(1, false), (2, true)] {
            let one = sticker(&hub, n, |_| {});
            add_to(&hub, &one, Protocol::Demo).await;
            until("the copy to begin", || lock(&hub.copies.now).is_some()).await;
            if taken_out {
                hub.handle(Request::UnfileSticker { sticker: one.id.clone(), network: Protocol::Demo }).await;
            } else {
                remove(&hub, &one).await;
            }
            assert!(Path::new(&one.path).is_file());
            until("the copy to go", || demo.asked().len() == 2 * usize::from(n)).await;
            assert_eq!(demo.asked()[2 * usize::from(n) - 2..], ["star", "unstar"]);
            until("the end of it", || !hub.sync_status().removing).await;
            let left = lock(&hub.store).sticker(&one.id).unwrap();
            assert!(left.is_none_or(|s| taken_out && s.networks.is_empty() && s.accounts.is_empty() && s.mirrored.is_empty()));
            assert_eq!(Path::new(&one.path).exists(), taken_out);
        }
    }

    #[tokio::test]
    async fn a_backend_says_where_its_copies_are() {
        let _guard = lock(&ENV);
        let dir = scratch("apart");
        let path = dir.join("confluence.db");
        let hub = hub_on(Store::open(&path).unwrap(), &dir, outbox::Timing::default());
        for (id, protocol, apart) in
            [("whatsapp-1", Protocol::Whatsapp, true), ("telegram-1", Protocol::Telegram, true), ("telegram-2", Protocol::Telegram, false)]
        {
            let fake = with_sets();
            lock(&fake.features).copies_apart = apart;
            link(&hub, id, protocol, Some(fake));
            let account = hub.account(id).unwrap();
            lock(&hub.store).save_account(&account).unwrap();
            // Nobody has said yet: it is as it always was.
            assert_eq!(hub.mirror_is_favorite(id), protocol == Protocol::Whatsapp);
            hub.account_state(id, AccountState::Online);
            assert_eq!(hub.mirror_is_favorite(id), !apart);
        }
        for (id, protocol) in [("whatsapp-2", Protocol::Whatsapp), ("matrix-1", Protocol::Matrix)] {
            lock(&hub.store).save_account(&crate::hub::new_account(id, protocol)).unwrap();
        }
        // Paused, there is no backend to ask, and it stays as it was said.
        let paused = ["whatsapp-1", "whatsapp-2", "telegram-1", "telegram-2", "matrix-1"].map(|id| (id.to_string(), json!(false)));
        set(&hub, json!({"accounts": {"connect": serde_json::Map::from_iter(paused)}})).await.unwrap();
        let of = |hub: &Hub| ["whatsapp-1", "telegram-1", "telegram-2"].map(|id| hub.mirror_is_favorite(id));
        assert_eq!(of(&hub), [false, false, true]);
        assert!(hub.backend("telegram-1").is_err() && !hub.features_of("telegram-2").copies_apart);

        // Also after a restart, and one that never had a backend is as its
        // network was when nobody could say.
        let again = hub_on(Store::open(&path).unwrap(), &dir, outbox::Timing::default());
        again.start();
        assert_eq!(of(&again), [false, false, true]);
        assert_eq!(["whatsapp-2", "matrix-1"].map(|id| again.mirror_is_favorite(id)), [true, false]);
    }

    #[tokio::test]
    async fn copies_from_when_they_were_favourites_do_not_become_the_users() {
        let _guard = lock(&ENV);
        let dir = scratch("old-copies");
        // As 0.1.0 left them on WhatsApp, the last one a favourite as well.
        let path = old_database(&dir);
        let old = {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute("INSERT INTO accounts VALUES('whatsapp-1', 'whatsapp', '', NULL)", []).unwrap();
            let files = Mutex::new(Store::in_memory());
            [1, 2, 3].map(|shade| {
                let (s, _) = stickers::add_bytes(&files, &png([shade, 0, 0, 255], 8, 8), false, 0, None).unwrap();
                let data = json!({"id": s.id, "path": s.path, "favorite": shade == 3, "networks": ["whatsapp"], "mirrored": ["whatsapp"]});
                db.execute("INSERT INTO stickers VALUES(?1, 0, ?2)", [&s.id, &data.to_string()]).unwrap();
                s
            })
        };
        let hub = hub_on(Store::open(&path).unwrap(), &dir, outbox::Timing::default());
        let whatsapp = with_sets();
        lock(&whatsapp.features).copies_apart = true;
        link(&hub, "whatsapp-1", Protocol::Whatsapp, Some(whatsapp.clone()));
        hub.account_state("whatsapp-1", AccountState::Online);
        assert!(!hub.mirror_is_favorite("whatsapp-1"));
        // Whether it is a favourite once its account says so, having used it.
        let said = |sticker: &Sticker, used_ts| {
            let info = StickerInfo { favorite: true, used_ts, ..StickerInfo::default() };
            hub.sync_sticker("whatsapp-1", Path::new(&sticker.path), info);
            let now = stored(&hub, sticker);
            assert_eq!(now.last_used, used_ts);
            now.favorite
        };
        let favorite = |sticker: &Sticker, favorite| Request::SetStickerFavorite { sticker: sticker.id.clone(), favorite };
        let [one, two, starred] = &old;
        assert!(!said(one, 5) && !said(two, 5) && said(starred, 5));
        // One that is made now is not mistaken for that.
        assert!(said(&sticker(&hub, 4, copied(Protocol::Whatsapp, &["whatsapp-1"])), 5));

        // The entry there is still the copy when the favourite goes.
        hub.handle(favorite(starred, false)).await;
        assert!(whatsapp.asked().is_empty() && !said(starred, 6));
        // Starred here it is the user's, and goes and comes as they say.
        hub.handle(favorite(one, true)).await;
        until("the account to be told", || whatsapp.asked() == ["star"]).await;
        hub.handle(favorite(one, false)).await;
        until("the account to be told", || whatsapp.asked() == ["star", "unstar"]).await;
        until("the end of it", || !hub.is_busy(Duration::MAX)).await;
        assert!(said(one, 7));

        // With its copy gone, a favourite there is one.
        hub.handle(Request::UnfileSticker { sticker: two.id.clone(), network: Protocol::Whatsapp }).await;
        until("the copy to go", || whatsapp.asked()[2..] == ["unmirror", "unstar"]).await;
        until("the end of it", || !hub.is_busy(Duration::MAX)).await;
        assert!(!lock(&hub.store).is_starred_copy(&two.id, "whatsapp-1").unwrap());
        assert!(said(two, 8));
        // One the user has made a favourite stays when the copies go.
        let theirs = Sticker { favorite: true, ..stored(&hub, starred) };
        lock(&hub.store).save_sticker(&theirs).unwrap();
        hub.undo_sync().await;
        assert!(!whatsapp.asked()[4..].contains(&"unstar".to_string()), "{:?}", whatsapp.asked());
        let kept = stored(&hub, starred);
        assert!(kept.networks == [Protocol::Whatsapp] && kept.mirrored.is_empty(), "{kept:?}");
        assert!(!lock(&hub.store).is_starred_copy(&starred.id, "whatsapp-1").unwrap());
    }

    /// Has the wait after a failure be over.
    fn wait_over(hub: &Hub, account: &str) {
        lock(&hub.copies.paused).get_mut(account).unwrap().0 = Instant::now();
        hub.clear_off();
    }

    #[tokio::test]
    async fn what_could_not_be_taken_off_is_tried_again_when_the_account_is_back() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("removals-stuck");
        let telegram = with_sets();
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));
        for _ in 0..TRIES {
            telegram.says(anyhow!("The server is busy"));
        }
        let one = sticker(&hub, 1, copied(Protocol::Telegram, &["telegram-1"]));
        let tries = || lock(&hub.copies.stuck).values().sum::<u32>();
        remove(&hub, &one).await;
        for failures in 1..=TRIES {
            until("the next failure", || tries() == failures && !hub.is_busy(Duration::MAX)).await;
            wait_over(&hub, "telegram-1");
        }
        // It is left alone for as long as it stays connected.
        until("nothing to be left to do", || !hub.is_busy(Duration::MAX)).await;
        assert!(telegram.asked().len() == TRIES as usize && !hub.sync_status().removing && Path::new(&one.path).is_file());

        hub.account_state("telegram-1", AccountState::Offline);
        hub.account_state("telegram-1", AccountState::Online);
        until("the file to go", || !Path::new(&one.path).exists()).await;
        assert_eq!(telegram.asked().len(), TRIES as usize + 1);
        assert!(tries() == 0 && lock(&hub.store).removals(None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_answer_that_cannot_be_kept_is_not_asked_for_without_end() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("removals-full");
        let telegram = with_sets();
        link(&hub, "telegram-1", Protocol::Telegram, Some(telegram.clone()));
        set_state(&hub, "telegram-1", AccountState::Offline);
        let one = sticker(&hub, 1, copied(Protocol::Telegram, &["telegram-1"]));
        remove(&hub, &one).await;
        lock(&hub.store).only_read(true);
        set_state(&hub, "telegram-1", AccountState::Online);
        for times in 1..=2 {
            hub.clear_off();
            until("the account to be asked", || telegram.asked().len() == times && !hub.is_busy(Duration::MAX)).await;
            // Many times what it rests after a request.
            tokio::time::sleep(PAUSE * 20).await;
            assert_eq!((telegram.asked().len(), lock(&hub.copies.paused)["telegram-1"].1), (times, times as u32));
            assert!(hub.sync_status().removing && Path::new(&one.path).is_file());
            lock(&hub.copies.paused).get_mut("telegram-1").unwrap().0 = Instant::now();
        }
        lock(&hub.store).only_read(false);
        hub.clear_off();
        until("the file to go", || !Path::new(&one.path).exists()).await;
        assert!(telegram.asked().len() == 3 && lock(&hub.copies.paused).is_empty());

        // The same for one whose file is gone, which nobody is asked for.
        set_state(&hub, "telegram-1", AccountState::Offline);
        let two = sticker(&hub, 2, copied(Protocol::Telegram, &["telegram-1"]));
        remove(&hub, &two).await;
        std::fs::remove_file(&two.path).unwrap();
        lock(&hub.store).only_read(true);
        set_state(&hub, "telegram-1", AccountState::Online);
        hub.clear_off();
        until("a wait", || !lock(&hub.copies.paused).is_empty() && !hub.is_busy(Duration::MAX)).await;
        assert_eq!(telegram.asked().len(), 3);
    }

    #[tokio::test]
    async fn a_copy_that_cannot_be_taken_off_stays_one() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("undo-fails");
        let matrix = with_sets();
        link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
        let copy = copied(Protocol::Matrix, &["matrix-1"]);
        let (one, two) = (sticker(&hub, 1, &copy), sticker(&hub, 2, &copy));
        let starred = sticker(&hub, 3, |s| {
            copy(s);
            s.favorite = true;
        });
        matrix.says(Refused("Not a copy of ours".into()));
        hub.undo_sync().await;
        // Copies that earlier versions made there are among the favourites,
        // but the favourites of the user stay.
        assert_eq!(matrix.asked(), ["unmirror", "unmirror", "unstar", "unmirror"]);
        let kept = stored(&hub, &one);
        assert!(kept.mirrored == [Protocol::Matrix] && kept.networks == [Protocol::Matrix], "{kept:?}");
        for sticker in [&two, &starred] {
            assert!(stored(&hub, sticker).mirrored.is_empty());
        }
        let status = hub.sync_status();
        assert!(status.copied == 1 && !status.removing, "{status:?}");
    }

    #[tokio::test]
    async fn a_network_is_asked_again_when_it_said() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("copies-wait");
        let demo = fake();
        link(&hub, "demo-1", Protocol::Demo, Some(demo.clone()));
        tokio::spawn(hub.clone().sync_worker());
        let one = sticker(&hub, 1, |_| {});
        let wait = Duration::from_millis(250);
        // More often than anything is tried that fails.
        for _ in 0..=TRIES {
            demo.says(RetryAfter(wait));
        }
        let began = Instant::now();
        hub.handle(Request::SetStickerSync { enabled: true }).await;
        until("the first answer", || demo.asked().len() == 1).await;
        // Turning it on again does not make the wait any shorter.
        hub.handle(Request::SetStickerSync { enabled: true }).await;
        until("the copy", || hub.sync_status().copied == 1).await;
        let took = began.elapsed();
        assert!(took >= wait * (TRIES + 1) && took < wait * (TRIES + 3), "{took:?}");
        assert_eq!((demo.asked().len(), hub.sync_status().failed), (TRIES as usize + 2, 0));

        // The same for what is to go.
        demo.says(RetryAfter(wait));
        let began = Instant::now();
        remove(&hub, &one).await;
        until("the file to go", || !Path::new(&one.path).exists()).await;
        assert!(began.elapsed() >= wait);

        // Refused: not a second time, and the next one has its turn at once.
        demo.says(Refused("Too large".into()));
        let (two, three) = (sticker(&hub, 2, |_| {}), sticker(&hub, 3, |_| {}));
        let before = demo.asked().len();
        hub.sync_kick.notify_one();
        until("the copy", || !stored(&hub, &three).networks.is_empty()).await;
        assert!(demo.asked().len() == before + 2 && stored(&hub, &two).networks.is_empty());
        assert_eq!(hub.sync_status().failed, 1);
        assert!(lock(&hub.copies.paused).is_empty());
    }

    #[tokio::test]
    async fn turning_the_sync_on_again_ends_the_undo() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("undo-ends");
        link(&hub, "demo-1", Protocol::Demo, None);
        set_state(&hub, "demo-1", AccountState::Offline);
        let copy = copied(Protocol::Demo, &["demo-1"]);
        let (one, two) = (sticker(&hub, 1, &copy), sticker(&hub, 2, &copy));
        hub.undo_sync().await;
        hub.handle(Request::UnfileSticker { sticker: two.id.clone(), network: Protocol::Demo }).await;
        assert_eq!(lock(&hub.store).removals(None).unwrap().len(), 2);
        hub.handle(Request::SetStickerSync { enabled: true }).await;
        // What the user took out of the network goes all the same.
        let left = lock(&hub.store).removals(None).unwrap();
        assert!(left.len() == 1 && left[0].sticker == two.id && !left[0].undo, "{left:?}");
        assert_eq!(stored(&hub, &one).mirrored_accounts, ["demo-1"]);
        // Until it is filed there again.
        hub.handle(Request::FileSticker { sticker: two.id.clone(), network: Protocol::Demo, favorite: true }).await;
        let two = stored(&hub, &two);
        assert!(two.networks == [Protocol::Demo] && two.mirrored_accounts == ["demo-1"] && two.favorite, "{two:?}");
        assert!(lock(&hub.store).removals(None).unwrap().is_empty());
    }
}
