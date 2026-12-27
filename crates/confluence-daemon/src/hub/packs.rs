//! Whole packs of stickers and the accounts: what the networks tell of them,
//! bringing the stickers of one, and putting it on a network or taking it off.
//!
//! What the user wants is written down first (`PackOn`), and the pack is
//! `Working` there until it is so, also over a restart. A network does one thing
//! after the other, in the order in which they were asked for. Where a pack
//! cannot be copied as one, its stickers are, one by one, which is the work of
//! the sticker sync; taking those off again waits with the other removals.

use confluence_core::backend::{Refused, RetryAfter};
use tokio::sync::{Semaphore, watch};

use super::copies::{NOBODY_THERE, TRIES};
use super::*;
use crate::packs::{self, KEEPS_TO_ITS_OWN, Shelf};
use crate::stickers::Linked;
use crate::store::{PackOn, Removal, StoredPack};
use crate::transfers::BROKE_OFF;

/// Longest that bringing a pack, or a change of one, may take, and copying one:
/// the backends sit out the shorter waits of their networks themselves.
const TIMEOUT: Duration = Duration::from_secs(900);
const COPY_TIMEOUT: Duration = Duration::from_secs(7200);
/// Packs that are brought from one account at a time.
const AT_ONCE: usize = 2;
/// The interfaces hear of changes not more often than this.
const TELL: Duration = Duration::from_millis(if cfg!(test) { 40 } else { 500 });
/// The copy of a pack that changed on its own network follows once a day.
const DAY: Timestamp = 86_400_000;
/// How often an account is asked what packs it has besides those in use.
const LISTS: Duration = Duration::from_secs(3600);

pub(crate) const NO_PACK: &str = "no such pack";
pub(crate) const NO_FOLDER: &str = "no such folder";
pub(crate) const NO_NAME: &str = "A folder needs a name";
const BAD_PACK_NAME: &str = "Use a single line of 1 to 80 characters for the pack name";
/// A pack was asked for, and its account does as the settings say.
pub(super) const NOT_WANTED: &str = "Bringing in stickers is turned off";
/// Nothing of a pack is here that could be copied.
pub(super) const NOT_HERE: &str = "Its stickers are not here, and no account that has them is connected";

/// Why something about a pack did not work out.
#[derive(Clone, Debug)]
struct Fault {
    /// Its network wants to be asked again after that.
    wait: Option<Duration>,
    /// Asking again cannot help.
    is_final: bool,
    sentence: String,
}

impl Fault {
    fn of(error: &anyhow::Error) -> Self {
        let wait = error.downcast_ref::<RetryAfter>().map(|RetryAfter(wait)| *wait).filter(|wait| !wait.is_zero());
        Fault { wait, is_final: error.downcast_ref::<Refused>().is_some(), sentence: in_words(error) }
    }

    fn new(sentence: &str) -> Self {
        Fault { wait: None, is_final: true, sentence: sentence.to_string() }
    }
}

/// What comes next for a pack on a network, and the account that does it.
#[derive(Clone, PartialEq, Debug)]
enum Step {
    /// Its stickers have to be here before anything else.
    Fetch,
    Install(String),
    Uninstall(String),
    Copy(String),
    TakeOff(String),
}

/// Says how it went, once a pack that is being brought is here.
type Coming = watch::Receiver<Option<Result<(), Fault>>>;

/// What is going on with packs.
#[derive(Default)]
pub(super) struct Packs {
    /// The networks that are being worked on, and whether something was asked
    /// for since they were looked at last.
    at_work: Mutex<HashMap<Protocol, bool>>,
    /// What an account is being asked for now.
    now: Mutex<HashSet<(String, Protocol)>>,
    /// The networks where something can be done now about a pack.
    unfinished: Mutex<HashSet<Protocol>>,
    /// How often the present step of a pack on a network failed.
    failed: Mutex<HashMap<(String, Protocol), u32>>,
    /// Packs whose stickers could not be brought for that, and why. What is here
    /// has to do.
    missing: Mutex<HashMap<String, String>>,
    /// The packs that are being brought, for everybody who asks for them.
    coming: Mutex<HashMap<String, Coming>>,
    /// Of whoever has an account bring one.
    gates: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// Packs that were brought and have less than their network says: how many
    /// stickers of each cannot be had.
    lacking: Mutex<HashMap<String, u32>>,
    /// When each account was asked what packs it has.
    asked: Mutex<HashMap<String, Instant>>,
    /// When the interfaces were told last, and whether they are about to be.
    told: Mutex<(Option<Instant>, bool)>,
}

/// The library by the ids of the stickers.
fn library(store: &Store) -> Result<HashMap<String, Sticker>> {
    Ok(store.stickers()?.into_iter().map(|s| (s.id.clone(), s)).collect())
}

impl Hub {
    /// What is known of the packs now.
    pub(super) fn shelf(&self, store: &Store) -> Result<Shelf> {
        let mut own: Vec<(bool, String)> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.can.iter().any(|name| name == cap::PACKS_OWN))
            .map(|e| (e.account.state != AccountState::Online || e.backend.is_none(), e.account.id.clone()))
            .collect();
        own.sort_by_key(|(is_away, _)| *is_away);
        let mut shelf = Shelf::read(store, self.linked(), own.into_iter().map(|(_, id)| id).collect())?;
        shelf.lacking.clone_from(&lock(&self.packs.lacking));
        Ok(shelf)
    }

    /// The library or its packs changed.
    pub(super) fn tell_stickers(&self) {
        self.emit(Event::Stickers);
        self.tell_packs();
    }

    /// Tells the interfaces that packs or folders changed: at once, unless they
    /// were told a moment ago.
    pub(super) fn tell_packs(&self) {
        self.look_at_native_packs();
        {
            let mut told = lock(&self.packs.told);
            if told.1 {
                return;
            }
            let wait = told.0.map_or(Duration::ZERO, |last| TELL.saturating_sub(last.elapsed()));
            if !wait.is_zero()
                && let Ok(runtime) = tokio::runtime::Handle::try_current()
            {
                told.1 = true;
                let hub = self.arc();
                runtime.spawn(async move {
                    tokio::time::sleep(wait).await;
                    *lock(&hub.packs.told) = (Some(Instant::now()), false);
                    hub.emit(Event::StickerPacks);
                });
                return;
            }
            told.0 = Some(Instant::now());
        }
        self.emit(Event::StickerPacks);
    }

    // What the user sees and asks for.

    /// The library as the interfaces see it: a copy of a whole pack counts for
    /// each of its stickers.
    pub(crate) fn sticker_list(&self) -> Result<Vec<Sticker>> {
        let store = lock(&self.store);
        let (mut stickers, shelf) = (store.stickers()?, self.shelf(&store)?);
        let aliases = store.pack_aliases()?;
        for sticker in &mut stickers {
            shelf.seen_sticker(sticker);
            if let Some(name) = sticker.pack_id.as_ref().and_then(|id| aliases.get(id)) {
                sticker.pack = Some(name.clone());
            }
        }
        Ok(stickers)
    }

    pub(super) fn sticker_packs(&self) -> Result<Reply> {
        let (shelf, all, user, mut aliases) = {
            let store = lock(&self.store);
            (self.shelf(&store)?, library(&store)?, store.sticker_folders()?, store.pack_aliases()?)
        };
        let mut packs: Vec<StickerPack> = shelf.packs.iter().map(|p| shelf.seen(p, &all)).collect();
        for pack in &mut packs {
            if let Some(name) = aliases.remove(&pack.id) {
                pack.original_title = Some(std::mem::replace(&mut pack.title, name));
            }
        }
        self.show_native_packs(&mut packs);
        let folders = shelf.folders(&packs, &all, user);
        Ok(Reply::StickerPacks { packs, folders, next: None })
    }

    /// The list of packs is open. Telegram looks at the packs besides those in
    /// use only when it is asked for something about a pack: this one is none,
    /// and what it says to that does not matter.
    pub(super) fn look_for_packs(&self) {
        let mut accounts: Vec<(String, BackendRef)> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.state == AccountState::Online && e.account.protocol == Protocol::Telegram)
            .filter(|e| e.can.iter().any(|name| name == cap::PACKS))
            .filter_map(|e| Some((e.account.id.clone(), e.backend.clone()?)))
            .collect();
        {
            let mut asked = lock(&self.packs.asked);
            accounts.retain(|(id, _)| asked.get(id).is_none_or(|last| last.elapsed() >= LISTS));
            asked.extend(accounts.iter().map(|(id, _)| (id.clone(), Instant::now())));
        }
        for (_, backend) in accounts {
            tokio::spawn(async move { backend.install_pack("", true).await });
        }
    }

    pub(super) fn set_pack_alias(&self, pack: &str, name: Option<&str>) -> Result<Reply> {
        let name = name.map(str::trim);
        if name.is_some_and(|s| s.is_empty() || s.chars().count() > 80 || s.contains(['\u{2028}', '\u{2029}']) || s.chars().any(char::is_control)) {
            bail!(BAD_PACK_NAME);
        }
        {
            let store = lock(&self.store);
            let known = store.pack(pack)?.ok_or_else(|| anyhow!(NO_PACK))?;
            store.set_pack_alias(pack, name.filter(|s| *s != known.pack.title))?;
        }
        self.tell_stickers();
        Ok(Reply::Ok)
    }

    pub(super) fn set_pack_folder(&self, pack: &str, folder: &str) -> Result<Reply> {
        {
            let store = lock(&self.store);
            let known = store.pack(pack)?.ok_or_else(|| anyhow!(NO_PACK))?;
            let is_fixed = folder.is_empty() || packs::FIXED.contains(&folder);
            if !is_fixed && !store.sticker_folders()?.iter().any(|(id, _)| id == folder) {
                bail!(NO_FOLDER);
            }
            // Those that are always the same hold what is in no other.
            store.save_pack(&StoredPack { folder: (!is_fixed).then(|| folder.to_string()), ..known })?;
        }
        self.tell_packs();
        self.sticker_packs()
    }

    pub(super) fn edit_sticker_folder(&self, id: &str, name: Option<&str>) -> Result<Reply> {
        let name = name.map(str::trim);
        if name.is_some_and(str::is_empty) {
            bail!(NO_NAME);
        }
        {
            let store = lock(&self.store);
            match name.filter(|_| id.is_empty()) {
                Some(name) => store.add_sticker_folder(name)?,
                None if store.change_sticker_folder(id, name)? => {}
                None => bail!(NO_FOLDER),
            }
        }
        self.tell_packs();
        self.sticker_packs()
    }

    /// Puts a pack, or those of a folder, on a network or takes them off. It is
    /// done in the background, and the pack says how far it is.
    pub(super) fn set_pack_network(&self, pack: Option<&str>, folder: Option<&str>, network: Protocol, present: bool) -> Result<Reply> {
        let connected = lock(&self.accounts)
            .iter()
            .any(|e| !e.provisional && e.account.protocol == network && e.account.state == AccountState::Online && e.backend.is_some());
        if present && !connected {
            bail!(NOBODY_THERE);
        }
        let accounts: Vec<String> = self.linked().into_iter().filter(|(_, n)| *n == network).map(|(id, _)| id).collect();
        let again: HashSet<String> = {
            let store = lock(&self.store);
            store.together(|store| {
                let (shelf, all) = (self.shelf(store)?, library(store)?);
                let chosen: Vec<&StoredPack> = match (pack, folder) {
                    (Some(id), _) => vec![shelf.pack(id).ok_or_else(|| anyhow!(NO_PACK))?],
                    (None, Some(id)) => {
                        if !packs::FIXED.contains(&id) && !store.sticker_folders()?.iter().any(|(known, _)| known == id) {
                            bail!(NO_FOLDER);
                        }
                        let is_in = |p: &&StoredPack| p.folder.as_deref().unwrap_or(packs::own_folder(p)) == id;
                        shelf.packs.iter().filter(is_in).collect()
                    }
                    (None, None) => bail!(NO_PACK),
                };
                let (mut turn, mut again, mut off) = (store.next_turn()?, HashSet::new(), Vec::new());
                for one in chosen {
                    let id = one.pack.id.as_str();
                    if one.pack.kind != packs::STICKERS && !shelf.is_home(one, network) {
                        if present && pack.is_some() {
                            bail!(KEEPS_TO_ITS_OWN);
                        }
                        continue;
                    }
                    let now = shelf.seen(one, &all).on.into_iter().find(|on| on.network == network);
                    let state = now.map(|on| on.state).unwrap_or_default();
                    let mut on = PackOn { wanted: Some(present), reason: None, ..shelf.on(id, network) };
                    let is_done = match state {
                        PackState::Native | PackState::Copied => present,
                        PackState::Excluded => !present,
                        PackState::Working => shelf.on(id, network).wanted == Some(present),
                        PackState::Absent | PackState::Refused => false,
                    };
                    if state == PackState::Native && present {
                        // An account says so by itself.
                        on.wanted = None;
                    }
                    if !is_done {
                        (on.state, on.turn) = (PackState::Working, turn);
                        turn += 1;
                        again.insert(id.to_string());
                    } else {
                        on.state = if state == PackState::Native { PackState::Absent } else { state };
                    }
                    if !present {
                        off.push(id);
                    } else {
                        // Copies that were still to go stay.
                        for sticker in shelf.members(id) {
                            for r in store.removals(Some(sticker))?.into_iter().filter(|r| r.network == network && r.copy) {
                                if !all.get(sticker).is_none_or(|s| s.excluded.contains(&network)) {
                                    store.save_removal(&Removal { copy: false, ..r })?;
                                }
                            }
                        }
                    }
                    store.save_pack_on(&on)?;
                }
                // A sticker that is in several of them goes too, which it does not
                // as long as one of its packs is still wanted there.
                let now = if off.is_empty() { Shelf::default() } else { self.shelf(store)? };
                for (sticker, account) in off.into_iter().flat_map(|id| now.copies(id, network, &all)) {
                    stickers::owe(store, self.removal(sticker, (&account, network), true, false))?;
                }
                let members = again.iter().flat_map(|id| shelf.members(id).iter().cloned());
                Ok(again.iter().cloned().chain(members).collect())
            })?
        };
        // What failed before gets another chance.
        lock(&self.packs.failed).retain(|(id, n), _| *n != network || !again.contains(id));
        lock(&self.packs.missing).retain(|id, _| !again.contains(id));
        self.forget_tries(|sticker, account| again.contains(sticker) && accounts.iter().any(|id| id == account));
        self.clear_off();
        self.work_on_packs();
        self.tell_packs();
        self.sticker_packs()
    }

    // What the accounts say.

    /// An account has a pack, or saw one.
    pub(super) fn take_pack(&self, account: &str, pack: StickerPack) -> Result<()> {
        let id = pack.id.clone();
        let (changed, renamed, count) = {
            let store = lock(&self.store);
            store.together(|store| {
                let known = store.pack(&id)?;
                let has = pack.folder != packs::LOOSE;
                let accounts = store.pack_accounts(Some(&id))?;
                let had = accounts.iter().any(|(_, of, has)| of == account && *has);
                let mut changed = store.save_pack_account(&id, account, Some(has))?;
                if has && !had {
                    self.pack_moved(store, account, &id)?;
                } else if had && !has {
                    self.leave_pack(store, account, &id)?;
                }
                let mut renamed = false;
                let is_theirs = accounts.iter().any(|(_, of, has)| of != account && *has);
                if known.is_none() || has || !is_theirs {
                    // How much of it is here, and where, is counted here.
                    let kind = if pack.kind.is_empty() { packs::STICKERS.to_string() } else { pack.kind.clone() };
                    let pack = StickerPack { have: 0, on: Vec::new(), kind, ..pack };
                    let new = StoredPack { pack, folder: known.as_ref().and_then(|k| k.folder.clone()), gone: false };
                    if known.as_ref() != Some(&new) {
                        store.save_pack(&new)?;
                        changed = true;
                    }
                    if known.as_ref().is_some_and(|k| k.pack.title != new.pack.title) {
                        renamed = true;
                        store.pack_is_another(&id)?;
                        for mut sticker in store.stickers()?.into_iter().filter(|s| s.pack_id.as_ref() == Some(&id)) {
                            sticker.pack = Some(new.pack.title.clone());
                            store.save_sticker(&sticker)?;
                        }
                    }
                    let count = known.is_none_or(|k| k.pack.count != new.pack.count);
                    if count {
                        // Its copies follow also when no sticker of it comes.
                        store.pack_is_another(&id)?;
                    }
                    return Ok((changed, renamed, count));
                }
                Ok((changed, renamed, false))
            })?
        };
        if count {
            lock(&self.packs.lacking).remove(&id);
        }
        if renamed {
            self.tell_stickers();
        } else if changed {
            self.tell_packs();
        }
        if changed && !lock(&self.packs.unfinished).is_empty() {
            self.settle_packs();
        }
        Ok(())
    }

    /// An account does not have a pack any more. The stickers of it that are
    /// here stay the user's.
    pub(super) fn lose_pack(&self, account: &str, pack: &str) -> Result<()> {
        let lost = {
            let store = lock(&self.store);
            store.together(|store| {
                if !store.save_pack_account(pack, account, None)? {
                    return Ok(false);
                }
                self.leave_pack(store, account, pack)?;
                store.tidy_packs()?;
                Ok(true)
            })?
        };
        if lost {
            self.tell_stickers();
            self.settle_packs();
        }
        Ok(())
    }

    /// A pack is on its own network again by what somebody did there: what was
    /// said here before is over.
    fn pack_moved(&self, store: &Store, account: &str, pack: &str) -> Result<()> {
        let Some(network) = self.protocol_of(account) else { return Ok(()) };
        let on = store.pack_on(pack, network)?;
        if on.state != PackState::Working && on.remote.is_empty() { store.save_pack_on(&PackOn::new(pack, network)) } else { Ok(()) }
    }

    /// The account does not hold the stickers of a pack any more, but for its
    /// favourites, the copies that were made there, and what the user put there.
    fn leave_pack(&self, store: &Store, account: &str, pack: &str) -> Result<()> {
        let Some(network) = self.protocol_of(account) else { return Ok(()) };
        self.pack_moved(store, account, pack)?;
        let (shelf, all, linked) = (self.shelf(store)?, library(store)?, self.linked());
        for id in shelf.members(pack) {
            let Some(mut sticker) = all.get(id).filter(|s| !s.favorite && !shelf.is_filed(id, network)).cloned() else { continue };
            let is_copy = stickers::copied_to(&sticker, network, &linked).iter().any(|of| of == account);
            let mut others = store.packs_of(id)?.into_iter().filter(|m| m.pack != pack);
            if is_copy || others.any(|m| shelf.holders(&m.pack, network).iter().any(|of| of == account)) {
                continue;
            }
            stickers::let_go(&mut sticker, &(account.to_string(), network), true, &linked);
            store.save_sticker(&sticker)?;
        }
        Ok(())
    }

    /// An account is gone, and with it what it had of packs. `is_last`: its
    /// network has no other.
    pub(super) fn forget_packs_of(&self, account: &str, network: Protocol) {
        let is_last = !self.linked().iter().any(|(_, n)| *n == network);
        let forgotten = {
            let store = lock(&self.store);
            store.together(|store| {
                for on in store.packs_on(None)?.into_iter().filter(|on| on.account.as_deref() == Some(account)) {
                    let new = PackOn::new(&on.pack, network);
                    // What was to go is gone, and stays out.
                    store.save_pack_on(&if on.wanted == Some(false) { PackOn { account: None, remote: Vec::new(), ..on } } else { new })?;
                }
                for (pack, of, _) in store.pack_accounts(None)?.into_iter().filter(|(_, of, _)| of == account) {
                    store.save_pack_account(&pack, &of, None)?;
                }
                if is_last {
                    store.forget_network(network)?;
                }
                store.tidy_packs()
            })
        };
        if let Err(e) = forgotten {
            log::error!("[hub] forgetting the packs of {account}: {e:#}");
        }
        lock(&self.packs.gates).remove(account);
        lock(&self.packs.asked).remove(account);
        self.tell_packs();
        self.settle_packs();
    }

    /// The copy of a pack has to be made anew, because the user took a sticker
    /// of it out of that network, or out of the library, or put it back.
    pub(super) fn redo_packs(&self, store: &Store, sticker: &str, network: Protocol) -> Result<bool> {
        let there = self.shelf(store)?.packs_there(sticker, network);
        let mut any = false;
        for on in there.into_iter().filter(|on| on.wanted != Some(false) && on.state != PackState::Working) {
            let turn = store.next_turn()?;
            store.save_pack_on(&PackOn { state: PackState::Working, wanted: Some(true), reason: None, turn, ..on })?;
            any = true;
        }
        Ok(any)
    }

    /// Brings the copies of packs that changed on their own network up to date,
    /// each once a day.
    pub(super) fn renew_packs(&self, now: Timestamp) {
        let renewed = {
            let store = lock(&self.store);
            store.together(|store| {
                let mut any = false;
                for on in store.packs_on(None)? {
                    let is_old = on.stale && on.state == PackState::Copied && !on.remote.is_empty() && on.wanted != Some(false);
                    // A clock that was set back does not hold it for ever.
                    if is_old && (now - on.made).abs() >= DAY {
                        lock(&self.packs.missing).remove(&on.pack);
                        store.save_pack_on(&PackOn { state: PackState::Working, wanted: Some(true), reason: None, turn: store.next_turn()?, ..on })?;
                        any = true;
                    }
                }
                Ok(any)
            })
        };
        match renewed {
            Ok(true) => {
                self.tell_packs();
                self.work_on_packs();
            }
            Ok(false) => {}
            Err(e) => log::error!("[hub] looking for packs that changed: {e:#}"),
        }
    }

    // Bringing the stickers of a pack.

    /// Brings what is not here of a pack. Whoever asks for one that is coming
    /// already waits for the same.
    pub(super) async fn fetch_pack(&self, pack: &str) -> Result<()> {
        self.bring(pack).await.map_err(|fault| anyhow!(fault.sentence))
    }

    async fn bring(&self, pack: &str) -> Result<(), Fault> {
        let mut coming = {
            let mut all = lock(&self.packs.coming);
            match all.get(pack) {
                Some(known) => known.clone(),
                None => {
                    let (over, coming) = watch::channel(None);
                    all.insert(pack.to_string(), coming.clone());
                    let (hub, pack) = (self.arc(), pack.to_string());
                    tokio::spawn(async move {
                        let result = hub.bring_now(&pack).await;
                        lock(&hub.packs.coming).remove(&pack);
                        let _ = over.send(Some(result));
                    });
                    coming
                }
            }
        };
        let over = coming.wait_for(Option::is_some).await;
        over.ok().and_then(|over| over.clone()).unwrap_or_else(|| Err(Fault::new(BROKE_OFF)))
    }

    /// The accounts that can bring a pack, the best one first.
    fn sources(&self, shelf: &Shelf, pack: &StoredPack) -> Vec<(String, BackendRef)> {
        let tellers = shelf.tellers(&pack.pack.id);
        let mut online: Vec<(usize, String, BackendRef)> = lock(&self.accounts)
            .iter()
            .filter(|e| !e.provisional && e.account.state == AccountState::Online)
            .filter_map(|e| {
                let place = tellers.iter().position(|id| *id == e.account.id);
                let place = place.or((pack.pack.origin == Some(e.account.protocol)).then_some(usize::MAX))?;
                Some((place, e.account.id.clone(), e.backend.clone()?))
            })
            .collect();
        online.sort_by_key(|(place, ..)| *place);
        online.into_iter().map(|(_, id, backend)| (id, backend)).collect()
    }

    /// Whether nobody can bring a pack now, and somebody can later.
    fn is_away(&self, shelf: &Shelf, pack: &StoredPack) -> bool {
        let tellers = shelf.tellers(&pack.pack.id);
        let is_one = |id: &String, network: Protocol| pack.pack.origin == Some(network) || tellers.contains(id);
        self.sources(shelf, pack).is_empty() && self.linked().iter().any(|(id, network)| is_one(id, *network) && !self.is_paused(id))
    }

    /// How many stickers of a pack are here, and how many are to be brought.
    /// `counted`: with those that could not be had the last time.
    fn amount(&self, pack: &str, counted: bool) -> Result<(u32, u32)> {
        let store = lock(&self.store);
        let (mut shelf, all) = (self.shelf(&store)?, library(&store)?);
        if counted {
            shelf.lacking.clear();
        }
        let known = shelf.pack(pack).ok_or_else(|| anyhow!(NO_PACK))?;
        let have = shelf.here(pack, &all).len() as u32;
        Ok((have, if shelf.is_all(known, have) { 0 } else { shelf.count(known, have) - have }))
    }

    /// Whether stickers are brought into the library.
    fn is_importing(&self) -> bool {
        self.settings_now(|settings| settings.stickers.import)
    }

    async fn bring_now(&self, pack: &str) -> Result<(), Fault> {
        let amount = |counted| self.amount(pack, counted).map_err(|e| Fault::of(&e));
        let (before, lacking) = amount(false)?;
        if lacking == 0 && before > 0 {
            return Ok(());
        }
        let source = {
            let store = lock(&self.store);
            let shelf = self.shelf(&store).map_err(|e| Fault::of(&e))?;
            shelf.pack(pack).and_then(|known| self.sources(&shelf, known).into_iter().next())
        };
        let Some((account, backend)) = source else { return Err(Fault::new(NOBODY_THERE)) };
        let gate = lock(&self.packs.gates).entry(account.clone()).or_insert_with(|| Arc::new(Semaphore::new(AT_ONCE))).clone();
        let _turn = gate.acquire_owned().await;
        let was_importing = self.is_importing();
        let brought = tokio::time::timeout(TIMEOUT, backend.fetch_pack(packs::id_there(pack))).await.unwrap_or_else(|_| Err(anyhow!(BROKE_OFF)));
        if let Err(e) = brought {
            log::warn!("[stickers] {account} for the pack {pack}: {e:#}");
            return Err(Fault::of(&e));
        }
        let (have, lacking) = amount(true)?;
        // Without the import a network may bring nothing and call that done. What
        // is not here then says nothing of what can be had.
        let is_importing = was_importing && self.is_importing();
        if !is_importing && (have == 0 || (lacking > 0 && have <= before)) {
            return Err(Fault::new(NOT_WANTED));
        }
        if lacking == 0 {
            lock(&self.packs.lacking).remove(pack);
            lock(&self.packs.missing).remove(pack);
        } else if is_importing && have > 0 && have >= before {
            // Some of it is there twice, or cannot be had.
            lock(&self.packs.lacking).insert(pack.to_string(), lacking);
        }
        self.tell_packs();
        Ok(())
    }

    // Bringing the networks to what is wanted.

    /// Goes on in the background with what is still to be done about packs.
    pub(super) fn work_on_packs(&self) {
        for network in self.settle_packs() {
            {
                let mut at_work = lock(&self.packs.at_work);
                if let Some(again) = at_work.get_mut(&network) {
                    *again = true;
                    continue;
                }
                at_work.insert(network, false);
            }
            tokio::spawn(self.arc().work_on(network));
        }
    }

    async fn work_on(self: Arc<Hub>, network: Protocol) {
        let _pending = self.is_pending();
        loop {
            while let Some((on, step)) = self.next_step(network) {
                let key = (on.pack.clone(), network);
                lock(&self.packs.now).insert(key.clone());
                self.take_step(on, step).await;
                lock(&self.packs.now).remove(&key);
                self.settle_packs();
            }
            // One by one, by the sticker sync and with the other removals.
            self.sync_kick.notify_one();
            let mut at_work = lock(&self.packs.at_work);
            match at_work.get_mut(&network) {
                Some(again) if *again => *again = false,
                _ => {
                    at_work.remove(&network);
                    return;
                }
            }
        }
    }

    /// Whether a pack is not yet as it is wanted because something is on its way
    /// that the service does not end before.
    pub(super) fn has_packs_to_move(&self) -> bool {
        let unfinished = lock(&self.packs.unfinished).clone();
        let linked = if unfinished.is_empty() { Vec::new() } else { self.linked() };
        self.can_go_on_soon(linked.iter().filter(|(_, network)| unfinished.contains(network)).map(|(id, _)| id))
    }

    /// The next thing to do about a pack on a network that can be done now.
    fn next_step(&self, network: Protocol) -> Option<(PackOn, Step)> {
        let of_it: Vec<String> = self.linked().into_iter().filter(|(_, n)| *n == network).map(|(id, _)| id).collect();
        // One wait holds for all that is asked of the network.
        if of_it.iter().any(|id| self.is_left_alone(id)) {
            return None;
        }
        let online: Vec<String> = of_it.into_iter().filter(|id| self.is_online(id) && self.backend(id).is_ok()).collect();
        if online.is_empty() {
            return None;
        }
        let missing = lock(&self.packs.missing).clone();
        let store = lock(&self.store);
        let (shelf, all) = (self.shelf(&store).ok()?, library(&store).ok()?);
        let working = shelf.all_on().into_iter().filter(|on| on.network == network && on.state == PackState::Working);
        working.into_iter().find_map(|on| {
            let pack = shelf.pack(&on.pack)?;
            let is_here = |id: &String| online.contains(id);
            let holders = shelf.holders(&on.pack, network);
            let step = match (on.wanted == Some(true), shelf.is_home(pack, network)) {
                (true, true) => holders.is_empty().then(|| Step::Install(online[0].clone())),
                (false, true) if !holders.is_empty() => holders.into_iter().find(is_here).map(Step::Uninstall),
                (true, false) => {
                    let (here, taker) = (shelf.here(&on.pack, &all), shelf.taker(on));
                    let is_all = shelf.is_all(pack, here.len() as u32);
                    let is_waiting = || {
                        let sources = self.sources(&shelf, pack);
                        self.is_away(&shelf, pack) || sources.first().is_some_and(|(id, _)| self.is_left_alone(id))
                    };
                    match taker {
                        _ if !is_all && !missing.contains_key(&on.pack) => (!is_waiting()).then_some(Step::Fetch),
                        Some(id) if here.iter().all(|s| s.excluded.contains(&network)) => {
                            (!on.remote.is_empty()).then_some(Step::TakeOff(id))
                        }
                        Some(id) => Some(Step::Copy(id)),
                        None => None,
                    }
                }
                (false, _) => on.account.clone().filter(|_| !on.remote.is_empty()).map(Step::TakeOff),
            };
            let account = match &step {
                Some(Step::Copy(id) | Step::TakeOff(id)) => Some(id),
                _ => None,
            };
            step.clone().filter(|_| account.is_none_or(is_here)).map(|step| (on.clone(), step))
        })
    }

    async fn take_step(&self, on: PackOn, step: Step) {
        let key = (on.pack.clone(), on.network);
        let account = match &step {
            Step::Fetch => return self.bring_for(&on).await,
            Step::Install(id) | Step::Uninstall(id) | Step::Copy(id) | Step::TakeOff(id) => id.clone(),
        };
        let Ok(backend) = self.backend(&account) else { return };
        let done = match &step {
            Step::Copy(_) => self.copy_pack(&on, &account, backend).await,
            Step::TakeOff(_) => self.take_pack_off(&on, backend).await,
            _ => self.install_pack(&on, &account, backend, matches!(step, Step::Install(_))).await,
        };
        match done {
            Ok(()) => {
                lock(&self.packs.failed).remove(&key);
                lock(&self.copies.paused).remove(&account);
            }
            Err(e) => {
                log::warn!("[stickers] {account} for the pack {}: {e:#}", on.pack);
                let fault = Fault::of(&e);
                if let Some(wait) = fault.wait {
                    return self.leave_alone(&account, wait, 0);
                }
                if !fault.is_final {
                    if !self.is_online(&account) {
                        // It is tried again once the account is back.
                        return;
                    }
                    let tries = self.count_failure(&key);
                    self.back_off(&account);
                    if tries < TRIES {
                        return;
                    }
                }
                lock(&self.packs.failed).remove(&key);
                self.leave_pack_as_it_was(&on, fault.sentence);
            }
        }
    }

    /// Brings the stickers of a pack that is to be copied. If that does not work
    /// out, what is here has to do.
    async fn bring_for(&self, on: &PackOn) {
        let source = {
            let store = lock(&self.store);
            let shelf = self.shelf(&store).ok();
            shelf.and_then(|shelf| self.sources(&shelf, shelf.pack(&on.pack)?).into_iter().next())
        };
        let key = (on.pack.clone(), on.network);
        let why = match (self.bring(&on.pack).await, source) {
            (Ok(()), _) if self.amount(&on.pack, false).is_ok_and(|(have, lacking)| have > 0 && lacking == 0) => {
                lock(&self.packs.failed).remove(&key);
                lock(&self.packs.missing).remove(&on.pack);
                return;
            }
            // Part of it came, which has to do.
            (Ok(()), _) if !self.is_importing() => NOT_WANTED.to_string(),
            (Ok(()), _) | (_, None) => NOT_HERE.to_string(),
            (Err(Fault { wait: Some(wait), .. }), Some((account, _))) => return self.leave_alone(&account, wait, 0),
            (Err(fault), Some((account, _))) => {
                if !fault.is_final && !self.is_online(&account) {
                    // It goes on once the account is back.
                    return;
                }
                let tries = self.count_failure(&key);
                if !fault.is_final && tries < TRIES {
                    return self.back_off(&account);
                }
                fault.sentence
            }
        };
        lock(&self.packs.failed).remove(&key);
        lock(&self.packs.missing).insert(on.pack.clone(), why);
    }

    /// How often a step of a pack failed, with this time.
    fn count_failure(&self, key: &(String, Protocol)) -> u32 {
        let mut failed = lock(&self.packs.failed);
        let tries = failed.entry(key.clone()).or_insert(0);
        *tries += 1;
        *tries
    }

    /// Changes what is written down of a pack on a network, if it is still being
    /// worked on. `still`: and still wanted like this.
    fn change_pack(&self, on: &PackOn, change: impl FnOnce(&Store, &mut PackOn, bool) -> Result<()>) -> Result<()> {
        {
            let store = lock(&self.store);
            store.together(|store| {
                let mut now = store.pack_on(&on.pack, on.network)?;
                let still = now.wanted == on.wanted && now.state == PackState::Working;
                change(store, &mut now, still)?;
                store.save_pack_on(&now)
            })?;
        }
        self.tell_packs();
        Ok(())
    }

    /// The network does not do it: the pack is there as it was before.
    fn leave_pack_as_it_was(&self, on: &PackOn, sentence: String) {
        let given_up = self.change_pack(on, |_, now, still| {
            if still {
                let has_old = !now.remote.is_empty();
                let was_there = has_old || now.wanted == Some(false);
                (now.state, now.reason) = (if was_there { PackState::Copied } else { PackState::Refused }, Some(sentence));
                if has_old && now.wanted == Some(true) {
                    // The copy that is there is not as the pack is: that is tried
                    // again another day.
                    (now.stale, now.made) = (true, now_ms());
                }
            }
            Ok(())
        });
        if let Err(e) = given_up {
            log::error!("[hub] saving the pack {}: {e:#}", on.pack);
        }
    }

    /// What stands for an account as long as it is linked. Another one may get
    /// its id later.
    fn link_of(&self, account: &str) -> Option<Arc<Link>> {
        lock(&self.accounts).iter().find(|e| e.account.id == account).map(|e| e.link.clone())
    }

    fn is_still(&self, account: &str, link: &Arc<Link>) -> bool {
        self.link_of(account).is_some_and(|now| Arc::ptr_eq(&now, link))
    }

    async fn install_pack(&self, on: &PackOn, account: &str, backend: BackendRef, installed: bool) -> Result<()> {
        let Some(link) = self.link_of(account) else { return Ok(()) };
        let done = backend.install_pack(packs::id_there(&on.pack), installed);
        tokio::time::timeout(TIMEOUT, done).await.map_err(|_| anyhow!(BROKE_OFF))??;
        // The account tells of it too, now or in a moment.
        let is_known = lock(&self.store).pack_accounts(Some(&on.pack))?.iter().any(|(_, of, has)| of == account && *has);
        if installed && !is_known {
            let store = lock(&self.store);
            store.together(|store| {
                if !self.is_still(account, &link) {
                    // It was removed meanwhile, and what it had is forgotten.
                    return Ok(());
                }
                store.save_pack_account(&on.pack, account, Some(true))?;
                let known = store.pack(&on.pack)?;
                known.map_or(Ok(()), |known| store.save_pack(&StoredPack { gone: false, ..known }))
            })?;
        } else if !installed && is_known && self.is_still(account, &link) {
            self.lose_pack(account, &on.pack)?;
        }
        Ok(())
    }

    /// Copies a pack to an account as one of its own, or brings the copy that is
    /// there up to date.
    async fn copy_pack(&self, on: &PackOn, account: &str, backend: BackendRef) -> Result<()> {
        let Some(link) = self.link_of(account) else { return Ok(()) };
        let gathered = {
            let store = lock(&self.store);
            let (shelf, all) = (self.shelf(&store)?, library(&store)?);
            let known = shelf.pack(&on.pack).ok_or_else(|| anyhow!(NO_PACK))?;
            let here = shelf.here(&on.pack, &all).into_iter().filter(|s| !s.excluded.contains(&on.network));
            let stickers: Vec<Sticker> = here.cloned().collect();
            // What changes from now on is not in this copy.
            store.save_pack_on(&PackOn { stale: false, ..store.pack_on(&on.pack, on.network)? })?;
            (shelf.seen(known, &all), stickers)
        };
        let (pack, stickers) = gathered;
        let copied = tokio::time::timeout(COPY_TIMEOUT, backend.mirror_pack(&pack, &stickers)).await;
        let remote = copied.map_err(|_| anyhow!(BROKE_OFF))??;
        let missing = lock(&self.packs.missing).get(&on.pack).cloned();
        let network = on.network;
        self.change_pack(on, |store, now, still| {
            if !self.is_still(account, &link) {
                // Its copy went with the account, which was removed meanwhile.
                return Ok(());
            }
            (now.remote, now.account) = (vec![remote], Some(account.to_string()));
            (now.count, now.made) = (stickers.len() as u32, now_ms());
            let all = library(store)?;
            // Taken out while it was copied, a sticker has to go again.
            let is_current = stickers.iter().all(|s| all.get(&s.id).is_some_and(|s| !s.excluded.contains(&network)));
            now.state = if still && is_current { PackState::Copied } else { PackState::Working };
            now.reason = missing.filter(|_| now.state == PackState::Copied && pack.have < pack.count);
            store.save_pack_on(now)?;
            // The copies that were made of its stickers before are too many now.
            let shelf = self.shelf(store)?;
            for (sticker, of) in shelf.copies(&on.pack, network, &all).into_iter().filter(|(_, of)| of == account) {
                stickers::owe(store, self.removal(sticker, (&of, network), true, false))?;
            }
            Ok(())
        })?;
        self.tell_stickers();
        self.clear_off();
        Ok(())
    }

    /// Takes the copy of a pack off its account.
    async fn take_pack_off(&self, on: &PackOn, backend: BackendRef) -> Result<()> {
        for remote in &on.remote {
            tokio::time::timeout(TIMEOUT, backend.unmirror_pack(remote)).await.map_err(|_| anyhow!(BROKE_OFF))??;
            self.change_pack(on, |_, now, _| {
                now.remote.retain(|known| known != remote);
                if now.remote.is_empty() {
                    (now.account, now.count, now.made) = (None, 0, 0);
                }
                Ok(())
            })?;
        }
        self.tell_stickers();
        Ok(())
    }

    /// Ends what is as it is wanted, and what cannot be. Returns the networks
    /// where something is still to be done.
    pub(super) fn settle_packs(&self) -> HashSet<Protocol> {
        let missing = lock(&self.packs.missing).clone();
        let is_now = lock(&self.packs.now).clone();
        let online: Vec<Linked> = self.takers().into_iter().map(|t| (t.account, t.network)).collect();
        let settled = {
            let store = lock(&self.store);
            store.together(|store| {
                let (mut unfinished, mut away, mut changed) = (HashSet::new(), HashSet::new(), false);
                if !store.packs_on(None)?.iter().any(|on| on.state == PackState::Working) {
                    return Ok((unfinished, away, changed));
                }
                let (shelf, all) = (self.shelf(store)?, library(store)?);
                for on in shelf.all_on().into_iter().filter(|on| on.state == PackState::Working) {
                    let known = shelf.pack(&on.pack);
                    let is_all = known.is_some_and(|pack| shelf.is_all(pack, shelf.here(&on.pack, &all).len() as u32));
                    // Why less than all of it is here.
                    let why = missing.get(&on.pack).filter(|_| !is_all);
                    // Its stickers are still to be brought.
                    let is_coming = |pack| on.wanted == Some(true) && !shelf.is_home(pack, on.network) && !is_all && why.is_none();
                    let left = known.is_some_and(is_coming);
                    let new = match known {
                        // What comes of it is known in a moment.
                        _ if is_now.contains(&(on.pack.clone(), on.network)) => None,
                        None => Some(PackOn::new(&on.pack, on.network)),
                        Some(_) if left => None,
                        Some(pack) if on.wanted == Some(true) => self.settle_on(&shelf, pack, on, &all, &online, why),
                        Some(pack) => self.settle_off(store, &shelf, pack, on, &all)?,
                    };
                    match new {
                        Some(new) => {
                            store.save_pack_on(&new)?;
                            changed = true;
                        }
                        None if known.is_some_and(|pack| left && self.is_away(&shelf, pack)) => _ = away.insert(on.network),
                        None => _ = unfinished.insert(on.network),
                    }
                }
                if changed {
                    store.tidy_packs()?;
                }
                Ok((unfinished, away, changed))
            })
        };
        let (mut unfinished, away, changed) = settled.unwrap_or_else(|e| {
            log::error!("[hub] saving the packs: {e:#}");
            Default::default()
        });
        lock(&self.packs.unfinished).clone_from(&unfinished);
        if changed {
            self.tell_packs();
            self.presence.look_again();
        }
        unfinished.extend(away);
        unfinished
    }

    /// What a pack that is wanted on a network is there, if nothing more is to be
    /// done.
    fn settle_on(
        &self,
        shelf: &Shelf,
        pack: &StoredPack,
        on: &PackOn,
        all: &HashMap<String, Sticker>,
        online: &[Linked],
        missing: Option<&String>,
    ) -> Option<PackOn> {
        if shelf.is_home(pack, on.network) {
            // The account that has it says so.
            return (!shelf.holders(&on.pack, on.network).is_empty()).then(|| PackOn::new(&on.pack, on.network));
        }
        let here = shelf.here(&on.pack, all);
        let wanted: Vec<&Sticker> = here.into_iter().filter(|s| !s.excluded.contains(&on.network)).collect();
        if wanted.is_empty() {
            if !on.remote.is_empty() {
                return None;
            }
            // The user took all of it out, or nothing of it could be brought.
            let state = if missing.is_some() { PackState::Refused } else { PackState::Absent };
            let wanted = missing.and(on.wanted);
            return Some(PackOn { state, reason: missing.cloned(), wanted, stale: false, ..on.clone() });
        }
        if shelf.taker(on).is_some() {
            return None;
        }
        let accounts: Vec<&Linked> = online.iter().filter(|(_, network)| *network == on.network).collect();
        let failed = lock(&self.copies.failed).clone();
        let is_over = |s: &Sticker, id: &str| failed.get(&(s.id.clone(), id.to_string())).is_some_and(|n| *n >= TRIES);
        let is_left = |s: &&Sticker| accounts.iter().any(|a| shelf.lacks(s, a, false) && !is_over(s, &a.0));
        if accounts.is_empty() || wanted.iter().any(is_left) {
            return None;
        }
        let refused = wanted.iter().flat_map(|s| accounts.iter().map(move |a| (*s, *a))).find(|(s, a)| shelf.lacks(s, a, false));
        let why = refused.and_then(|(s, a)| self.why_not(&s.id, &a.0)).or(missing.cloned());
        let is_any = wanted.iter().any(|s| shelf.is_there(s, on.network));
        Some(PackOn { state: if is_any { PackState::Copied } else { PackState::Refused }, reason: why, stale: false, ..on.clone() })
    }

    /// The same of one that is not wanted there.
    fn settle_off(
        &self,
        store: &Store,
        shelf: &Shelf,
        pack: &StoredPack,
        on: &PackOn,
        all: &HashMap<String, Sticker>,
    ) -> Result<Option<PackOn>> {
        if !on.remote.is_empty() || (shelf.is_home(pack, on.network) && !shelf.holders(&on.pack, on.network).is_empty()) {
            return Ok(None);
        }
        let mut kept = None;
        for (sticker, account) in shelf.copies(&on.pack, on.network, all) {
            let is_waiting = store.removals(Some(&sticker.id))?.iter().any(|r| r.account == account && r.copy);
            if is_waiting && !self.is_stuck(&sticker.id, &account) {
                return Ok(None);
            }
            // The account did not take it off, and will not.
            kept = Some(self.why_not(&sticker.id, &account));
        }
        let state = if kept.is_some() { PackState::Copied } else { PackState::Excluded };
        Ok(Some(PackOn { state, reason: kept.flatten(), account: None, stale: false, count: 0, ..on.clone() }))
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests;
