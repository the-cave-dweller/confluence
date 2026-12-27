//! Sticker packs: which ones the account has, in its order, and what is in
//! those that somebody looks at.
//!
//! The lists of the server only bring headers. The contents of a pack are read,
//! and its stickers downloaded, once it is opened: an account with hundreds of
//! packs costs nothing until then.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result, anyhow};
use confluence_core::backend::{Refused, RetryAfter};
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tokio::sync::oneshot;

use crate::background::{PAUSE, retry_after};
use crate::errors::{or_wait, refused};
use crate::link::{Link, flood_wait, is, offline};
use crate::media;
use crate::mirror::{self, Pace};
use crate::shared::{Shared, check, lock, now_ms};
use crate::stickers::{self, Errand, records};
use crate::store::{Member, Pack, PackKind, Tally, pack_bit};
use crate::words;

/// Calls that switch packs on or off within this time become one request.
const GATHER: Duration = Duration::from_millis(300);
/// How often the daemon hears that a pack has grown while it downloads.
const GROWTH: Duration = Duration::from_secs(1);
/// A list of packs is asked for again after this long, in milliseconds.
const LIST_AGE: Timestamp = 3600 * 1000;
/// Before the order of the packs is replaced, a list older than this is read
/// again.
const ORDER_AGE: Timestamp = 60 * 1000;
/// A pack that was only looked at is kept for this long.
const LOOSE_AGE: Timestamp = 24 * 3600 * 1000;
/// Whoever waits for a pack does not sit out pauses longer than this, in
/// seconds.
const LONGEST_WAIT: u32 = 30;
/// Packs in a page of the lists that come in pages, and pages at most.
const PAGE: i32 = 100;
const MAX_PAGES: usize = 20;
/// The lists of packs beside those of the installed ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// The installed packs of custom emoji, and of masks.
    Emoji,
    Masks,
    /// Put away, of every kind.
    Archived,
    /// Made by this account, installed or not.
    Mine,
}

/// A pack as the daemon asks for it: `StickerPack::id` without the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    Number(i64),
    /// By its public address, for one that was never seen.
    Name(String),
}

impl Which {
    fn parse(pack: &str) -> Result<Self> {
        let pack = pack.strip_prefix("telegram:").unwrap_or(pack);
        let which = match pack.strip_prefix("name:") {
            Some(name) => (!name.is_empty()).then(|| Which::Name(name.to_string())),
            None => pack.parse().ok().map(Which::Number),
        };
        which.ok_or_else(no_pack)
    }

    fn known(&self, shared: &Shared) -> Result<Option<Pack>> {
        match self {
            Which::Number(id) => shared.store.pack(*id),
            Which::Name(name) => shared.store.pack_named(name),
        }
    }

    /// The pack as requests name it. One that is known by its number alone
    /// cannot be asked for.
    fn input(&self, shared: &Shared) -> Result<tl::enums::InputStickerSet> {
        if let Some(pack) = self.known(shared)? {
            return Ok(input(&pack));
        }
        match self {
            Which::Number(id) => {
                let access_hash = shared.store.set_hash(*id)?.ok_or_else(no_pack)?;
                Ok(tl::types::InputStickerSetId { id: *id, access_hash }.into())
            }
            Which::Name(name) => Ok(tl::types::InputStickerSetShortName { short_name: name.clone() }.into()),
        }
    }
}

fn no_pack() -> Error {
    Refused(words::PACK_GONE.into()).into()
}

fn input(pack: &Pack) -> tl::enums::InputStickerSet {
    tl::types::InputStickerSetId { id: pack.id, access_hash: pack.access_hash }.into()
}

/// What a pack is called outside this crate.
pub fn name(id: i64) -> String {
    format!("telegram:{id}")
}

/// Why something that several callers wait for failed: an error cannot be given
/// to more than one.
#[derive(Debug, Clone)]
enum Trouble {
    Refused(String),
    Wait(Duration),
    Other(String),
}

impl Trouble {
    fn of(e: &Error) -> Self {
        if let Some(seconds) = flood_wait(e) {
            return Trouble::Wait(Duration::from_secs(u64::from(seconds)));
        }
        match (e.downcast_ref::<RetryAfter>(), e.downcast_ref::<Refused>()) {
            (Some(wait), _) => Trouble::Wait(wait.0),
            (_, Some(refused)) => Trouble::Refused(refused.0.clone()),
            _ => Trouble::Other(format!("{e:#}")),
        }
    }

    fn error(self) -> Error {
        match self {
            Trouble::Refused(sentence) => Refused(sentence).into(),
            Trouble::Wait(wait) => RetryAfter(wait).into(),
            Trouble::Other(said) => anyhow!(said),
        }
    }
}

/// The request for each list that is asked for now and then, those that whoever
/// looks at packs sees first in front.
const LISTS: [Errand; 5] = [
    Errand::Packs,
    Errand::List(List::Mine),
    Errand::List(List::Archived),
    Errand::List(List::Emoji),
    Errand::List(List::Masks),
];

/// Row of the store's `state` with when a list was last asked for, whatever
/// the answer was; `None` for what is no list of packs.
fn asked_at(errand: &Errand) -> Option<&'static str> {
    Some(match errand {
        Errand::Packs => "packs_asked",
        Errand::List(List::Mine) => "own_packs_asked",
        Errand::List(List::Archived) => "archived_packs_asked",
        Errand::List(List::Emoji) => "emoji_packs_asked",
        Errand::List(List::Masks) => "mask_packs_asked",
        _ => return None,
    })
}

/// Whether it is one of the lists of packs.
pub fn is_list(errand: &Errand) -> bool {
    asked_at(errand).is_some()
}

type Answer = oneshot::Sender<Result<(), Trouble>>;

/// Somebody who waits for all the stickers of a pack.
struct Reader {
    which: Which,
    done: Answer,
}

/// A pack to be put on the account or taken off it.
struct Switch {
    which: Which,
    on: bool,
    done: Answer,
}

/// What goes on with the packs of an account.
#[derive(Default)]
pub struct Packs {
    /// Each pack as the daemon was told last, and when.
    told: Mutex<HashMap<i64, (StickerPack, Instant)>>,
    readers: Mutex<Vec<Reader>>,
    /// Until when the server wants to hear nothing about stickers.
    paused: Mutex<Option<tokio::time::Instant>>,
    /// The lists that are asked for already, by their row of `asked_at`.
    asking: Mutex<HashSet<&'static str>>,
    /// Gathered for a moment, see `GATHER`.
    switches: Mutex<Vec<Switch>>,
    /// Held while the packs of the account change from here.
    changing: tokio::sync::Mutex<()>,
    /// Held while a pack of another network is copied.
    pub copying: tokio::sync::Mutex<()>,
    /// How fast copies are made.
    pub pace: Mutex<Pace>,
}

// What Telegram says about them

/// What the header of a set says.
pub fn record(set: &tl::enums::StickerSet) -> Pack {
    let tl::enums::StickerSet::Set(s) = set;
    let flags = [
        (s.archived, pack_bit::ARCHIVED),
        (s.creator, pack_bit::CREATOR),
        (s.official, pack_bit::OFFICIAL),
        (s.text_color, pack_bit::TEXT_COLOR),
    ];
    // An icon of its own, which is no document.
    let apart = s.thumb_document_id.is_none() && s.thumbs.as_ref().is_some_and(|t| !t.is_empty());
    Pack {
        id: s.id,
        access_hash: s.access_hash,
        title: s.title.clone(),
        version: s.hash,
        short_name: Some(s.short_name.clone()).filter(|name| !name.is_empty()),
        kind: match (s.emojis, s.masks) {
            (true, _) => PackKind::Emoji,
            (_, true) => PackKind::Masks,
            _ => PackKind::Stickers,
        },
        count: u32::try_from(s.count).unwrap_or(0),
        flags: flags.into_iter().filter(|(is, _)| *is).fold(0, |all, (_, bit)| all | bit),
        installed: s.installed_date.map(i64::from),
        thumb: s.thumb_document_id,
        thumb_version: apart.then(|| s.thumb_version.unwrap_or(0)),
        thumb_dc: s.thumb_dc_id.filter(|_| apart),
        ..Pack::default()
    }
}

/// The header of a set in a list, and a sticker that stands for it.
fn covered(set: &tl::enums::StickerSetCovered) -> (&tl::enums::StickerSet, Option<&tl::enums::Document>) {
    use tl::enums::StickerSetCovered as C;
    match set {
        C::Covered(s) => (&s.set, Some(&s.cover)),
        C::StickerSetMultiCovered(s) => (&s.set, s.covers.first()),
        C::StickerSetFullCovered(s) => (&s.set, s.documents.first()),
        C::StickerSetNoCovered(s) => (&s.set, None),
    }
}

/// Whether a sticker has the effect that only subscribers can send.
fn is_premium(d: &tl::enums::Document) -> bool {
    let tl::enums::Document::Document(d) = d else { return false };
    let effect = |v: &tl::enums::VideoSize| matches!(v, tl::enums::VideoSize::Size(v) if v.r#type == "f");
    d.video_thumbs.iter().flatten().any(effect)
}

/// The folder of the sticker panel that a pack goes in.
fn folder(pack: &Pack) -> &'static str {
    if !pack.is_had() {
        return "loose";
    }
    match pack.kind {
        _ if pack.is(pack_bit::ARCHIVED) => "archived",
        PackKind::Emoji => "emoji",
        PackKind::Masks => "masks",
        _ if pack.is(pack_bit::CREATOR) => "mine",
        _ if pack.is(pack_bit::PREMIUM) => "premium",
        _ => "installed",
    }
}

/// A pack as the daemon knows it. `first` is the file of its first sticker.
fn present(pack: &Pack, tally: Tally, first: Option<String>) -> StickerPack {
    // What cannot be had is not part of it, or its place would stay empty.
    let count = if pack.synced { tally.members } else { pack.count.max(tally.have) };
    StickerPack {
        id: name(pack.id),
        title: pack.title.clone(),
        original_title: None,
        short_name: pack.short_name.clone(),
        origin: Some(Protocol::Telegram),
        folder: folder(pack).into(),
        position: pack.position,
        count: count.saturating_sub(tally.lost).max(tally.have),
        have: tally.have,
        icon: pack.icon.clone().or(first),
        animated: tally.moving > 0,
        kind: pack.kind.name().into(),
        owned: pack.is(pack_bit::CREATOR),
        archived: pack.is(pack_bit::ARCHIVED),
        on: Vec::new(),
    }
}

/// Rows of the store's `state` with what the server calls the list of a kind,
/// and when it was last read.
fn rows(kind: PackKind) -> (&'static str, &'static str) {
    match kind {
        PackKind::Stickers => ("packs_hash", "packs_at"),
        PackKind::Emoji => ("emoji_packs_hash", "emoji_packs_at"),
        PackKind::Masks => ("mask_packs_hash", "mask_packs_at"),
    }
}

fn kind_of(masks: bool, emojis: bool) -> PackKind {
    match (emojis, masks) {
        (true, _) => PackKind::Emoji,
        (_, true) => PackKind::Masks,
        _ => PackKind::Stickers,
    }
}

/// Whether the account has the pack among those it uses.
fn is_in_use(pack: &Pack) -> bool {
    pack.installed.is_some() && !pack.is(pack_bit::ARCHIVED)
}

impl Shared {
    // Telling the daemon

    /// Tells the daemon about a pack, when anything of it changed.
    fn tell_pack(&self, id: i64) {
        self.tell_growing_pack(id, false);
    }

    /// Same. While it is `growing`, that more of it is here is told once in a
    /// while.
    fn tell_growing_pack(&self, id: i64, growing: bool) {
        // Copies of library files are no packs: the daemon has the originals.
        if !self.imports_stickers() || self.is_own_set(id) {
            return;
        }
        // Held to the end, so that what is told last is what is so.
        let mut told = lock(&self.packs.told);
        let Some(pack) = check("reading a sticker pack", self.store.pack(id)) else { return };
        let tally = check("reading a sticker pack", self.store.tally(id));
        let now = present(&pack, tally, check("reading a sticker pack", self.store.first_file(id)));
        if let Some((last, at)) = told.get(&id) {
            let only_grew = || StickerPack { have: last.have, icon: last.icon.clone(), ..now.clone() } == *last;
            if *last == now || (growing && at.elapsed() < GROWTH && only_grew()) {
                return;
            }
        }
        told.insert(id, (now.clone(), Instant::now()));
        self.host.sync_pack(&self.account, now);
    }

    fn packs_of(&self, kind: PackKind) -> Vec<Pack> {
        let mut packs = check("reading the sticker packs", self.store.packs());
        packs.retain(|p| p.kind == kind);
        packs
    }

    /// Tells every pack that is known here: the server says nothing about those
    /// that did not change since the program ran last.
    pub fn tell_known_packs(&self) {
        for pack in check("reading the sticker packs", self.store.packs()) {
            self.tell_pack(pack.id);
        }
    }

    /// Tells those of a kind whose place, or anything else, changed.
    fn tell_packs(&self, kind: PackKind) {
        for pack in self.packs_of(kind).iter().filter(|p| is_in_use(p)) {
            self.tell_pack(pack.id);
        }
    }

    /// The account has a pack no more, or it does not exist. Whoever waits for
    /// it hears so, as nothing of it will come.
    fn drop_pack(&self, id: i64) {
        let own = self.is_own_set(id);
        check("forgetting a sticker pack", self.store.drop_pack(id));
        self.untell_pack(id, own);
        self.answer(Err(Trouble::Refused(words::PACK_GONE.into())), |which| *which == Which::Number(id));
    }

    fn untell_pack(&self, id: i64, own: bool) {
        lock(&self.packs.told).remove(&id);
        if !own && self.imports_stickers() {
            self.host.drop_pack(&self.account, &name(id));
        }
    }

    /// A pack was taken off the account. One the account made is still its own.
    fn uninstalled(&self, pack: &Pack) {
        if !pack.is(pack_bit::CREATOR) {
            return self.drop_pack(pack.id);
        }
        let change = |p: &mut Pack| (p.installed, p.flags) = (None, p.flags & !pack_bit::ARCHIVED);
        check("saving a sticker pack", self.store.change_pack(pack.id, change));
        self.untell_pack(pack.id, self.is_own_set(pack.id));
    }

    /// Puts a pack in front of the others of its kind.
    fn pack_to_top(&self, id: i64) {
        let Some(pack) = check("reading a sticker pack", self.store.pack(id)) else { return };
        let others = self.packs_of(pack.kind).into_iter().filter(|p| is_in_use(p) && p.id != id).map(|p| p.id);
        let order: Vec<i64> = std::iter::once(id).chain(others).collect();
        check("saving the order of the sticker packs", self.store.place_packs(&order));
        self.tell_pack(id);
        self.tell_packs(pack.kind);
    }

    // What the server says

    /// Takes over the list of the installed packs of a kind.
    pub fn on_packs(&self, kind: PackKind, sets: &[tl::enums::StickerSet]) {
        // The sets this account made from the library are told apart first:
        // what is in them came from here and is no pack to bring in.
        check("saving the own sticker packs", mirror::adopt(self, sets));
        let listed: Vec<Pack> =
            sets.iter().map(record).filter(|p| p.kind == kind && !p.is(pack_bit::ARCHIVED)).collect();
        for pack in &listed {
            let pack = Pack { installed: pack.installed.or(Some(0)), ..pack.clone() };
            check("saving a sticker pack", self.store.note_pack(&pack));
        }
        let order: Vec<i64> = listed.iter().map(|p| p.id).collect();
        for pack in self.packs_of(kind).iter().filter(|p| is_in_use(p) && !order.contains(&p.id)) {
            self.uninstalled(pack);
        }
        check("saving the order of the sticker packs", self.store.place_packs(&order));
        self.tell_packs(kind);
    }

    /// Takes over a list of packs that shows a sticker of each. `whole` when
    /// it has all there are of the kind.
    fn on_covered(&self, list: List, kind: PackKind, sets: &[tl::enums::StickerSetCovered], whole: bool) {
        let mark = if list == List::Mine { pack_bit::CREATOR } else { pack_bit::ARCHIVED };
        let mut order = Vec::new();
        for (set, cover) in sets.iter().map(covered) {
            check("saving the own sticker packs", mirror::adopt(self, std::slice::from_ref(set)));
            let mut pack = record(set);
            if pack.thumb.is_none()
                && pack.thumb_version.is_none()
                && let Some(cover) = cover.and_then(|c| records(std::slice::from_ref(c)).next())
            {
                // For its permit; it does not make it a sticker of the user's.
                check("saving a sticker", self.store.note_sticker(&cover));
                pack.thumb = Some(cover.doc);
            }
            // The other list may have it too.
            let known = check("reading a sticker pack", self.store.pack(pack.id)).unwrap_or_default();
            pack.flags |= mark | (known.flags & (pack_bit::CREATOR | pack_bit::ARCHIVED));
            check("saving a sticker pack", self.store.note_pack(&pack));
            order.push(pack.id);
        }
        if whole {
            for pack in check("reading the sticker packs", self.store.packs()) {
                if !pack.is(mark) || order.contains(&pack.id) {
                    continue;
                }
                match list {
                    // The lists of the installed ones tell about those.
                    List::Mine if pack.installed.is_none() && !pack.is(pack_bit::ARCHIVED) => self.drop_pack(pack.id),
                    List::Archived if pack.kind == kind => self.uninstalled(&pack),
                    _ => {}
                }
            }
        }
        for id in order {
            self.tell_pack(id);
        }
    }

    /// Another device installed a pack. It comes with its contents.
    pub fn on_new_pack(&self, set: &tl::types::messages::StickerSet) {
        check("saving the own sticker packs", mirror::adopt(self, std::slice::from_ref(&set.set)));
        let pack = record(&set.set);
        if !self.imports_stickers() && !self.is_own_set(pack.id) {
            // The next list has it.
            return;
        }
        let pack = Pack { installed: pack.installed.or(Some(0)), ..pack };
        check("saving a sticker pack", self.store.note_pack(&pack));
        self.on_pack(set);
        self.pack_to_top(pack.id);
    }

    /// Another device put the packs of a kind in this order.
    pub fn on_pack_order(&self, masks: bool, emojis: bool, order: &[i64]) {
        if !self.imports_stickers() {
            return;
        }
        let kind = kind_of(masks, emojis);
        let known = self.packs_of(kind);
        if order.iter().any(|id| !known.iter().any(|p| p.id == *id && is_in_use(p))) {
            return self.ask_for_packs(masks, emojis);
        }
        check("saving the order of the sticker packs", self.store.place_packs(&complete(order, &known)));
        self.tell_packs(kind);
    }

    /// Another device used a pack, which puts it in front.
    pub fn on_pack_moved_up(&self, masks: bool, emojis: bool, id: i64) {
        match check("reading a sticker pack", self.store.pack(id)) {
            Some(pack) if is_in_use(&pack) && self.imports_stickers() => self.pack_to_top(id),
            _ => self.ask_for_packs(masks, emojis),
        }
    }

    /// The packs of a kind changed, nobody says how.
    pub fn ask_for_packs(&self, masks: bool, emojis: bool) {
        self.sticker_errand(match kind_of(masks, emojis) {
            PackKind::Stickers => Errand::Packs,
            PackKind::Emoji => Errand::List(List::Emoji),
            PackKind::Masks => Errand::List(List::Masks),
        });
    }

    /// Takes over what a set holds. Those that nobody had until now are only
    /// for the ones who asked.
    pub fn on_pack(&self, set: &tl::types::messages::StickerSet) {
        self.on_contents(set, false);
    }

    /// Same. `opening` the pack brings every sticker of it that is here into the
    /// library.
    fn on_contents(&self, set: &tl::types::messages::StickerSet, opening: bool) {
        let tl::enums::StickerSet::Set(info) = &set.set;
        check("saving the own sticker packs", mirror::adopt(self, std::slice::from_ref(&set.set)));
        if self.is_own_set(info.id) {
            // Copies of library files, put there by this device or by another
            // one: which file each one is, and its permit, are the news.
            check("saving the own sticker pack", mirror::learn(self, set));
            check("saving a sticker pack", self.store.change_pack(info.id, |p| p.synced = true));
            return;
        }
        let mut emojis: HashMap<i64, Vec<String>> = HashMap::new();
        for tl::enums::StickerPack::Pack(p) in &set.packs {
            for doc in &p.documents {
                emojis.entry(*doc).or_default().push(p.emoticon.clone());
            }
        }
        let mut members = Vec::new();
        for sticker in records(&set.documents) {
            // What it says itself goes first.
            let mut said = sticker.keywords.clone();
            said.extend(emojis.remove(&sticker.doc).into_iter().flatten());
            let mut seen = HashSet::new();
            said.retain(|emoji| seen.insert(emoji.clone()));
            members.push(Member { doc: sticker.doc, emoji: said.join(" ") });
            // Its permit now: how much of the pack is here depends on it.
            let permit = stickers::Record { keywords: Vec::new(), ..sticker };
            check("saving a sticker", self.store.note_sticker(&permit));
        }
        check("saving a sticker pack", self.store.note_pack(&record(&set.set)));
        let news = check("saving a sticker pack", self.store.set_members(info.id, &members));
        let premium = if set.documents.iter().any(is_premium) { pack_bit::PREMIUM } else { 0 };
        let read = |p: &mut Pack| (p.synced, p.flags) = (true, p.flags & !pack_bit::PREMIUM | premium);
        check("saving a sticker pack", self.store.change_pack(info.id, read));
        self.tell_pack(info.id);
        for member in members {
            let news = opening || news.contains(&member.doc);
            self.note_member(&member, news);
        }
    }

    /// A sticker is in a pack: what it stands for there, and the pack, go to
    /// the library with it.
    fn note_member(&self, member: &Member, news: bool) {
        if check("reading a sticker", self.store.is_mirror(member.doc)) {
            // Put there from the library.
            return;
        }
        let Some(known) = check("reading a sticker", self.store.sticker(member.doc)) else { return };
        let title = check("reading a sticker pack", self.store.membership(member.doc)).map(|(_, title, _)| title);
        let keywords = member.emoji.split(' ').map(str::to_string).collect();
        self.note_news(&stickers::Record { pack: title, keywords, ..known }, news);
    }

    /// Brings the stickers of a pack that are here into the library, as somebody
    /// looks at it.
    fn reveal(&self, id: i64) {
        self.tell_pack(id);
        for member in check("reading a sticker pack", self.store.members(id)) {
            self.note_member(&member, true);
        }
    }

    /// A sticker was sent from here, with the wish that its pack moves up.
    pub fn pack_used(&self, doc: i64) {
        let packs = check("reading a sticker", self.store.packs_with(doc));
        let mut packs = packs.into_iter().filter_map(|id| check("reading a sticker pack", self.store.pack(id)));
        let Some(pack) = packs.find(|p| is_in_use(p) && p.kind == PackKind::Stickers) else { return };
        if pack.position == 0 {
            return;
        }
        // The next list tells where it really is.
        check("saving the state of the sticker packs", self.store.set_number(rows(pack.kind).0, 0));
        self.pack_to_top(pack.id);
    }

    // Downloads

    /// What became of the download of a sticker: the packs it is in have
    /// changed, and whoever waits for one may have it now.
    pub fn pack_progress(&self, doc: i64) {
        for id in check("reading a sticker", self.store.packs_with(doc)) {
            let whole = check("reading a sticker pack", self.store.tally(id)).is_whole();
            let opened = check("reading a sticker pack", self.store.pack(id)).is_some_and(|p| p.opened.is_some());
            // More of it comes in a moment, unless this one came by itself.
            self.tell_growing_pack(id, opened && !whole);
            if whole {
                self.pack_is_here(id);
            }
        }
    }

    fn pack_is_here(&self, id: i64) {
        self.answer(Ok(()), |which| *which == Which::Number(id));
    }

    fn answer(&self, result: Result<(), Trouble>, to: impl Fn(&Which) -> bool) {
        for reader in lock(&self.packs.readers).extract_if(.., |r| to(&r.which)) {
            // Nobody may be left.
            let _ = reader.done.send(result.clone());
        }
    }

    /// Lets everybody go who waits for a pack, because none will come.
    pub fn no_more_packs(&self) {
        self.answer(Ok(()), |_| true);
    }

    /// Asking for this pack failed for good.
    pub fn pack_failed(&self, which: &Which, e: &Error) {
        self.answer(Err(Trouble::of(e)), |w| w == which);
    }

    /// Whether somebody waits for a pack.
    pub fn awaits_pack(&self) -> bool {
        lock(&self.packs.readers).iter().any(|r| !r.done.is_closed())
    }

    fn is_awaited(&self, which: &Which) -> bool {
        lock(&self.packs.readers).iter().any(|r| r.which == *which)
    }

    /// The server wants a pause. One that is too long for whoever waits for a
    /// pack is told, also to those who come during it; the work goes on after
    /// it.
    pub fn held_up(&self, e: &Error) {
        let Some(seconds) = flood_wait(e).filter(|seconds| *seconds > LONGEST_WAIT) else { return };
        let until = tokio::time::Instant::now() + Duration::from_secs(u64::from(seconds));
        *lock(&self.packs.paused) = Some(until);
        self.answer(Err(Trouble::of(e)), |_| true);
    }

    /// The background work goes on, or does something else.
    pub fn goes_on(&self) {
        *lock(&self.packs.paused) = None;
    }

    /// What is left of a pause that is too long to sit out.
    fn long_pause(&self) -> Option<Duration> {
        let left = (*lock(&self.packs.paused))?.saturating_duration_since(tokio::time::Instant::now());
        (left > Duration::from_secs(LONGEST_WAIT.into())).then_some(left)
    }
}

/// The whole order of the packs of a kind: these first, and those that nobody
/// named behind them, as they were.
fn complete(order: &[i64], known: &[Pack]) -> Vec<i64> {
    let used: Vec<i64> = known.iter().filter(|p| is_in_use(p)).map(|p| p.id).collect();
    let mut all: Vec<i64> = Vec::with_capacity(used.len());
    for id in order.iter().filter(|id| used.contains(id)).chain(&used) {
        if !all.contains(id) {
            all.push(*id);
        }
    }
    all
}

// Lists

/// Reads the list of the installed packs of a kind. Only the own copies are
/// read further.
pub async fn read_list(shared: &Shared, link: &Link, kind: PackKind) -> Result<()> {
    {
        // What changes from here meanwhile would be undone by a list from
        // before.
        let _one = shared.packs.changing.lock().await;
        read_list_now(shared, link, kind).await?;
    }
    for id in shared.store.unread_copies()? {
        let Some(pack) = shared.store.pack(id)? else { continue };
        match stickers::read_pack(shared, link, (pack.id, pack.access_hash)).await {
            // Deleted by hand since.
            Err(e) if is(&e, "STICKERSET_INVALID") => shared.store.drop_own_set(id)?,
            other => other?,
        }
        tokio::time::sleep(PAUSE).await;
    }
    Ok(())
}

/// Reads the list alone, for whoever has the packs to itself already.
async fn read_list_now(shared: &Shared, link: &Link, kind: PackKind) -> Result<()> {
    let (row, at) = rows(kind);
    let hash = shared.store.number(row)?.unwrap_or(0);
    let answer = match kind {
        PackKind::Stickers => link.call(&tl::functions::messages::GetAllStickers { hash }).await?,
        PackKind::Emoji => link.call(&tl::functions::messages::GetEmojiStickers { hash }).await?,
        PackKind::Masks => link.call(&tl::functions::messages::GetMaskStickers { hash }).await?,
    };
    if !shared.imports_stickers() {
        // Turned off meanwhile. The list is news again when it is wanted.
        return Ok(());
    }
    if let tl::enums::messages::AllStickers::Stickers(s) = answer {
        {
            let _guard = shared.own_sets.lock().await;
            shared.on_packs(kind, &s.sets);
        }
        // Kept last, so that a list cut short is read again.
        shared.store.set_number(row, s.hash)?;
    }
    let now = now_ms();
    shared.store.set_number(at, now)?;
    for pack in shared.store.packs()? {
        let is_old = !pack.is_had() && pack.opened.unwrap_or(0) < now - LOOSE_AGE;
        if is_old && !shared.is_awaited(&Which::Number(pack.id)) {
            shared.drop_pack(pack.id);
        }
    }
    Ok(())
}

pub async fn read_other_list(shared: &Shared, link: &Link, list: List) -> Result<()> {
    match list {
        List::Emoji => read_list(shared, link, PackKind::Emoji).await,
        List::Masks => read_list(shared, link, PackKind::Masks).await,
        List::Mine => read_pages(shared, link, list, PackKind::Stickers).await,
        List::Archived => {
            for kind in [PackKind::Stickers, PackKind::Masks, PackKind::Emoji] {
                read_pages(shared, link, list, kind).await?;
                tokio::time::sleep(PAUSE).await;
            }
            Ok(())
        }
    }
}

async fn read_pages(shared: &Shared, link: &Link, list: List, kind: PackKind) -> Result<()> {
    let _one = shared.packs.changing.lock().await;
    let mut sets = Vec::new();
    let mut whole = false;
    let mut offset_id = 0;
    for _ in 0..MAX_PAGES {
        let (count, page) = if list == List::Mine {
            let request = tl::functions::messages::GetMyStickers { offset_id, limit: PAGE };
            let tl::enums::messages::MyStickers::Stickers(s) = link.call(&request).await?;
            (s.count, s.sets)
        } else {
            let (masks, emojis) = (kind == PackKind::Masks, kind == PackKind::Emoji);
            let request = tl::functions::messages::GetArchivedStickers { masks, emojis, offset_id, limit: PAGE };
            let tl::enums::messages::ArchivedStickers::Stickers(s) = link.call(&request).await?;
            (s.count, s.sets)
        };
        let last = page.last().map(|set| record(covered(set).0).id);
        sets.extend(page);
        whole = last.is_none() || usize::try_from(count).is_ok_and(|count| sets.len() >= count);
        match last.filter(|last| !whole && *last != offset_id) {
            Some(last) => offset_id = last,
            None => break,
        }
        tokio::time::sleep(PAUSE).await;
    }
    if shared.imports_stickers() {
        let _guard = shared.own_sets.lock().await;
        shared.on_covered(list, kind, &sets, whole);
    }
    Ok(())
}

fn is_older(shared: &Shared, row: &str, age: Timestamp) -> bool {
    check("reading the state of the sticker packs", shared.store.number(row)).unwrap_or(0) < now_ms() - age
}

/// Asks for a list that was not asked for in the last hour.
fn ask_if_old(shared: &Shared, list: &Errand) {
    if let Some(row) = asked_at(list)
        && shared.imports_stickers()
        && is_older(shared, row, LIST_AGE)
        && lock(&shared.packs.asking).insert(row)
    {
        shared.sticker_errand(list.clone());
    }
}

/// After connecting: what the account has installed.
pub fn ask_for_installed(shared: &Shared) {
    ask_if_old(shared, &Errand::Packs);
}

/// Somebody uses the sticker panel or the list of packs: the lists that were
/// not asked for in the last hour are asked for now.
pub fn packs_wanted(shared: &Shared) {
    LISTS.iter().for_each(|list| ask_if_old(shared, list));
}

/// What became of asking for a list. One that the server refused is left alone
/// for as long as one that came; after a failure that passes the next one who
/// wants it asks again.
pub fn list_over(shared: &Shared, list: &Errand, result: &Result<()>) {
    let Some(row) = asked_at(list) else { return };
    lock(&shared.packs.asking).remove(row);
    let passes = result.as_ref().is_err_and(|e| retry_after(e).is_some() || mirror::passes(e));
    if !passes && shared.imports_stickers() {
        check("saving the state of the sticker packs", shared.store.set_number(row, now_ms()));
    }
}

/// What is known of the lists is worth nothing: they are read whole the next
/// time, and the daemon hears about every pack.
pub fn forget_lists(shared: &Shared) {
    lock(&shared.packs.told).clear();
    lock(&shared.packs.asking).clear();
    let read = [PackKind::Stickers, PackKind::Emoji, PackKind::Masks].map(rows);
    for row in LISTS.iter().filter_map(asked_at).chain(read.into_iter().flat_map(|(hash, at)| [hash, at])) {
        check("saving the state of the sticker packs", shared.store.set_number(row, 0));
    }
}

// Looking at one

/// Brings all of a pack here: those stickers that are missing are downloaded
/// before anything else. Ends when they are here or cannot be had.
pub async fn fetch(shared: &Shared, pack: &str) -> Result<()> {
    if !shared.imports_stickers() {
        return Ok(());
    }
    let which = Which::parse(pack)?;
    shared.online()?;
    let mut link = shared.watch_link();
    let (done, result) = oneshot::channel();
    let queued = {
        let mut readers = lock(&shared.packs.readers);
        readers.retain(|r| !r.done.is_closed());
        // With the readers held: whoever comes too early to see a pause here
        // is among them when it is told.
        match shared.long_pause() {
            Some(left) => Err(left),
            None => {
                let first = !readers.iter().any(|r| r.which == which);
                readers.push(Reader { which: which.clone(), done });
                Ok(first)
            }
        }
    };
    match queued {
        Ok(true) => shared.sticker_errand(Errand::Pack(which)),
        Ok(false) => {}
        // One that is all here needs no server.
        Err(_) if show_whole(shared, &which)?.is_some() => return Ok(()),
        Err(left) => return Err(RetryAfter(left).into()),
    }
    // Behind the pack.
    packs_wanted(shared);
    tokio::select! {
        biased;
        result = result => result.map_err(|_| offline())?.map_err(Trouble::error),
        _ = link.wait_for(Option::is_none) => Err(offline()),
    }
}

/// Brings a pack of which nothing is missing into the library and returns its
/// number; `None` when there is something to ask the server.
fn show_whole(shared: &Shared, which: &Which) -> Result<Option<i64>> {
    let Some(pack) = which.known(shared)?.filter(|p| p.synced) else { return Ok(None) };
    for member in shared.store.members(pack.id)? {
        let file = shared.store.sticker(member.doc)?.and_then(|s| s.path);
        if file.is_some_and(|path| !Path::new(&path).exists()) {
            // Somebody made room.
            shared.store.lose_sticker_file(member.doc)?;
        }
    }
    if !shared.store.tally(pack.id)?.is_whole() {
        return Ok(None);
    }
    shared.store.change_pack(pack.id, |p| p.opened = Some(now_ms()))?;
    shared.reveal(pack.id);
    Ok(Some(pack.id))
}

/// Reads a pack that somebody wants to see, unless all of it is here. Its
/// downloads are the next ones.
pub async fn open(shared: &Shared, link: &Link, which: &Which) -> Result<()> {
    let known = which.known(shared)?;
    // It left the account while it waited for its turn, or during the request:
    // whoever wanted it was told, and it is not to come back.
    let is_given_up = |is_known: bool| !is_known && !shared.is_awaited(which);
    if matches!(which, Which::Number(_)) && is_given_up(known.is_some()) {
        return Ok(());
    }
    let id = match show_whole(shared, which)? {
        Some(id) => id,
        None => {
            let request = tl::functions::messages::GetStickerSet { stickerset: which.input(shared)?, hash: 0 };
            let set = match link.call_now(&request).await {
                Ok(tl::enums::messages::StickerSet::Set(set)) => set,
                Ok(tl::enums::messages::StickerSet::NotModified) => return Err(anyhow!(words::PACK_NOT_RETURNED)),
                Err(e) if e.is("STICKERSET_INVALID") => {
                    if let Some(pack) = known {
                        shared.drop_pack(pack.id);
                    }
                    return Err(no_pack());
                }
                Err(e) => return Err(e.into()),
            };
            if let Some(pack) = known
                && is_given_up(shared.store.pack(pack.id)?.is_some())
            {
                return Ok(());
            }
            let header = record(&set.set);
            shared.store.note_pack(&header)?;
            shared.store.change_pack(header.id, |p| p.opened = Some(now_ms()))?;
            let _guard = shared.own_sets.lock().await;
            shared.on_contents(&set, true);
            header.id
        }
    };
    for reader in lock(&shared.packs.readers).iter_mut().filter(|r| r.which == *which) {
        reader.which = Which::Number(id);
    }
    if shared.store.tally(id)?.is_whole() {
        shared.pack_is_here(id);
    }
    Ok(())
}

/// Gets the icon of a pack.
pub async fn fetch_icon(shared: &Shared, link: Arc<Link>, id: i64) -> Result<()> {
    let Some(pack) = shared.store.pack(id)? else { return Ok(()) };
    // Counted first, so that a file that breaks us is not tried forever.
    shared.store.icon_tried(id, true)?;
    match icon(shared, &link, &pack).await {
        Ok(path) => {
            shared.store.set_icon(&pack, &path)?;
            shared.tell_pack(id);
            Ok(())
        }
        Err(e) => {
            if retry_after(&e).is_some() {
                shared.store.icon_tried(id, false)?;
            }
            Err(e)
        }
    }
}

async fn icon(shared: &Shared, link: &Link, pack: &Pack) -> Result<String> {
    let file = |version: i64| shared.media_dir().join(format!("pack-{}-{version}.webp", pack.id));
    let path = if let Some(doc) = pack.thumb {
        let sticker = match shared.store.sticker(doc)? {
            Some(sticker) => sticker,
            None => {
                let request = tl::functions::messages::GetCustomEmojiDocuments { document_id: vec![doc] };
                let answer = link.call_now(&request).await?;
                let sticker = records(&answer).next().context(words::STICKER_UNAVAILABLE)?;
                shared.store.note_sticker(&sticker)?;
                sticker
            }
        };
        let path = file(doc);
        tokio::fs::copy(stickers::get(shared, link, sticker).await?, &path).await?;
        path
    } else {
        let version = pack.thumb_version.context(words::STICKER_UNAVAILABLE)?;
        let path = file(version.into());
        if !path.exists() {
            let location = tl::types::InputStickerSetThumb { stickerset: input(pack), thumb_version: version };
            let dc = pack.thumb_dc.unwrap_or_else(|| link.home());
            let part = path.with_extension("part");
            let told = &media::unheard;
            tokio::time::timeout(stickers::FETCH_TIMEOUT, media::download(link, dc, location.into(), &part, told))
                .await
                .context(words::DOWNLOAD_TOO_SLOW)??;
            let made = stickers::as_webp(shared, &part, &path).await;
            let _ = tokio::fs::remove_file(&part).await;
            made?;
        }
        path
    };
    Ok(path.to_string_lossy().into_owned())
}

// Changing what the account has

/// Puts a pack on the account, or takes it off.
pub async fn install(shared: &Arc<Shared>, pack: &str, on: bool) -> Result<()> {
    let which = Which::parse(pack)?;
    shared.online()?;
    let (done, result) = oneshot::channel();
    let first = {
        let mut switches = lock(&shared.packs.switches);
        switches.push(Switch { which, on, done });
        switches.len() == 1
    };
    if first {
        let shared = shared.clone();
        shared.runtime.clone().spawn(async move {
            tokio::time::sleep(GATHER).await;
            switch(&shared).await;
        });
    }
    result.await.map_err(|_| offline())?.map_err(Trouble::error)
}

/// What it takes to have a pack as somebody wants it.
enum Step {
    Nothing,
    Off(Pack),
    /// It was put away.
    Back(Pack),
    New(tl::enums::InputStickerSet),
}

fn step(shared: &Shared, which: &Which, on: bool) -> Result<Step> {
    let known = which.known(shared)?;
    Ok(match known {
        Some(pack) if on && is_in_use(&pack) => Step::Nothing,
        Some(pack) if on && pack.is(pack_bit::ARCHIVED) => Step::Back(pack),
        _ if on => Step::New(which.input(shared)?),
        Some(pack) if pack.installed.is_some() || pack.is(pack_bit::ARCHIVED) => Step::Off(pack),
        // The account does not have it.
        _ => Step::Nothing,
    })
}

/// Does what was gathered.
async fn switch(shared: &Shared) {
    let _one = shared.packs.changing.lock().await;
    // The last word about a pack counts, for whoever said another one too.
    let mut wanted: Vec<(Which, bool, Vec<Answer>)> = Vec::new();
    for switch in std::mem::take(&mut *lock(&shared.packs.switches)) {
        match wanted.iter_mut().find(|(which, ..)| *which == switch.which) {
            Some((_, on, waiting)) => {
                *on = switch.on;
                waiting.push(switch.done);
            }
            None => wanted.push((switch.which, switch.on, vec![switch.done])),
        }
    }
    let (mut off, mut back, mut new) = (Vec::new(), Vec::new(), Vec::new());
    for (which, on, waiting) in wanted {
        match step(shared, &which, on) {
            Ok(Step::Nothing) => tell(waiting, Ok(())),
            Ok(Step::Off(pack)) => off.push((pack, waiting)),
            Ok(Step::Back(pack)) => back.push((pack, waiting)),
            Ok(Step::New(set)) => new.push((which, set, waiting)),
            Err(e) => tell(waiting, Err(Trouble::of(&e))),
        }
    }
    let link = match shared.online() {
        Ok(link) => link,
        Err(e) => {
            let waiting = off.into_iter().chain(back).map(|(_, w)| w).chain(new.into_iter().map(|(.., w)| w));
            return waiting.for_each(|w| tell(w, Err(Trouble::of(&e))));
        }
    };
    toggle(shared, &link, off, false).await;
    toggle(shared, &link, back, true).await;
    for (which, set, waiting) in new {
        let result = add(shared, &link, &which, set).await;
        tell(waiting, result.map_err(|e| Trouble::of(&e)));
        tokio::time::sleep(PAUSE).await;
    }
}

fn tell(waiting: Vec<Answer>, result: Result<(), Trouble>) {
    for done in waiting {
        let _ = done.send(result.clone());
    }
}

/// Takes packs off the account, or brings back those that were put away: all
/// of them in one request, unless there is one that the server does not know.
async fn toggle(shared: &Shared, link: &Link, packs: Vec<(Pack, Vec<Answer>)>, on: bool) {
    let mut together = None;
    if packs.len() > 1 {
        let request = toggled(packs.iter().map(|(pack, _)| input(pack)).collect(), on);
        together = Some(link.call(&request).await);
        if let Some(Err(e)) = &together {
            log::info!("[telegram] changing {} sticker packs at once: {e}", packs.len());
        }
    }
    let one_by_one = match together {
        None => true,
        Some(Ok(_)) => false,
        Some(Err(e)) if e.is("STICKERSET_INVALID") => true,
        Some(Err(e)) => {
            let trouble = Trouble::of(&refused(e));
            return packs.into_iter().for_each(|(_, waiting)| tell(waiting, Err(trouble.clone())));
        }
    };
    for (pack, waiting) in packs {
        let result = if one_by_one { toggle_one(shared, link, &pack, on).await } else { Ok(()) };
        if result.is_ok() {
            if on { shared.brought_back(&pack) } else { shared.uninstalled(&pack) }
        }
        tell(waiting, result.map_err(|e| Trouble::of(&e)));
    }
}

fn toggled(stickersets: Vec<tl::enums::InputStickerSet>, on: bool) -> tl::functions::messages::ToggleStickerSets {
    tl::functions::messages::ToggleStickerSets { uninstall: !on, archive: false, unarchive: on, stickersets }
}

async fn toggle_one(shared: &Shared, link: &Link, pack: &Pack, on: bool) -> Result<()> {
    let result = if on {
        link.call(&toggled(vec![input(pack)], on)).await
    } else {
        link.call(&tl::functions::messages::UninstallStickerSet { stickerset: input(pack) }).await
    };
    match result {
        Ok(_) => Ok(()),
        // Off is what was asked for.
        Err(e) if !on && e.is("STICKERSET_INVALID") => Ok(()),
        Err(e) => Err(shared.pack_refused(Some(pack), e)),
    }
}

/// Installs a pack the account does not have.
async fn add(shared: &Shared, link: &Link, which: &Which, set: tl::enums::InputStickerSet) -> Result<()> {
    let known = which.known(shared)?;
    let request = tl::functions::messages::InstallStickerSet { stickerset: set.clone(), archived: false };
    let answer = link.call(&request).await.map_err(|e| shared.pack_refused(known.as_ref(), e))?;
    match known {
        Some(pack) => {
            shared.store.change_pack(pack.id, |p| p.installed = Some(now_ms() / 1000))?;
            shared.pack_to_top(pack.id);
        }
        None => {
            // Nothing is known of it but that it is there now.
            let request = tl::functions::messages::GetStickerSet { stickerset: set, hash: 0 };
            match link.call(&request).await {
                Ok(tl::enums::messages::StickerSet::Set(set)) => {
                    let _guard = shared.own_sets.lock().await;
                    shared.on_new_pack(&set);
                }
                _ => shared.ask_for_packs(false, false),
            }
        }
    }
    shared.put_away(&answer);
    Ok(())
}

impl Shared {
    /// Why the server did not do something with a pack. One that does not exist
    /// goes away here too.
    fn pack_refused(&self, pack: Option<&Pack>, e: InvocationError) -> Error {
        if e.is("STICKERSET_INVALID")
            && let Some(pack) = pack
        {
            self.drop_pack(pack.id);
        }
        refused(e)
    }

    /// The packs that the server put away to make room for a new one.
    fn put_away(&self, answer: &tl::enums::messages::StickerSetInstallResult) {
        let tl::enums::messages::StickerSetInstallResult::Archive(a) = answer else { return };
        for (set, _) in a.sets.iter().map(covered) {
            let pack = record(set);
            let pack = Pack { flags: pack.flags | pack_bit::ARCHIVED, ..pack };
            check("saving a sticker pack", self.store.note_pack(&pack));
            self.tell_pack(pack.id);
        }
    }

    /// A pack that was put away is back among the others.
    fn brought_back(&self, pack: &Pack) {
        let now = now_ms() / 1000;
        let change = |p: &mut Pack| (p.installed, p.flags) = (Some(now), p.flags & !pack_bit::ARCHIVED);
        check("saving a sticker pack", self.store.change_pack(pack.id, change));
        self.pack_to_top(pack.id);
        // Only the list says where the server put it.
        check("saving the state of the sticker packs", self.store.set_number(rows(pack.kind).0, 0));
        self.ask_for_packs(pack.kind == PackKind::Masks, pack.kind == PackKind::Emoji);
    }
}

/// Puts a pack of the account away, or brings it back.
pub async fn archive(shared: &Shared, pack: &str, archived: bool) -> Result<()> {
    let which = Which::parse(pack)?;
    let link = shared.online()?;
    let _one = shared.packs.changing.lock().await;
    let pack = which.known(shared)?.ok_or_else(no_pack)?;
    if pack.is(pack_bit::ARCHIVED) == archived {
        return Ok(());
    }
    if !archived {
        toggle_one(shared, &link, &pack, true).await?;
        shared.brought_back(&pack);
        return Ok(());
    }
    let request = tl::functions::messages::InstallStickerSet { stickerset: input(&pack), archived: true };
    let answer = link.call(&request).await.map_err(|e| shared.pack_refused(Some(&pack), e))?;
    shared.store.change_pack(pack.id, |p| p.flags |= pack_bit::ARCHIVED)?;
    shared.tell_pack(pack.id);
    shared.put_away(&answer);
    Ok(())
}

/// Gives the packs of the account a new order. Those that are not named stay
/// behind the others, as they were.
pub async fn order(shared: &Shared, packs: &[String]) -> Result<()> {
    let named = packs.iter().map(|p| Which::parse(p)).collect::<Result<Vec<_>>>()?;
    let link = shared.online()?;
    // What was switched on just before is part of it.
    while !lock(&shared.packs.switches).is_empty() {
        tokio::time::sleep(GATHER / 4).await;
    }
    let _one = shared.packs.changing.lock().await;
    let mut kinds: Vec<(PackKind, Vec<i64>)> = Vec::new();
    for which in named {
        // One that is gone has no place.
        let Some(pack) = which.known(shared)? else { continue };
        match kinds.iter_mut().find(|(kind, _)| *kind == pack.kind) {
            Some((_, order)) => order.push(pack.id),
            None => kinds.push((pack.kind, vec![pack.id])),
        }
    }
    for (kind, order) in kinds {
        // The whole order is replaced: one that another device installed since
        // would be lost.
        if is_older(shared, rows(kind).1, ORDER_AGE) {
            read_list_now(shared, &link, kind).await.map_err(or_wait)?;
        }
        let known = shared.packs_of(kind);
        let order = complete(&order, &known);
        if known.iter().filter(|p| is_in_use(p)).map(|p| p.id).eq(order.iter().copied()) {
            continue;
        }
        let request = tl::functions::messages::ReorderStickerSets {
            masks: kind == PackKind::Masks,
            emojis: kind == PackKind::Emoji,
            order: order.clone(),
        };
        link.call(&request).await.map_err(refused)?;
        shared.store.place_packs(&order)?;
        shared.tell_packs(kind);
        tokio::time::sleep(PAUSE).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_folder_has_its_rule() {
        use pack_bit::*;
        let had = Pack { installed: Some(1), ..Pack::default() };
        let of = |kind, flags| folder(&Pack { kind, flags, ..had.clone() });
        assert_eq!(of(PackKind::Stickers, 0), "installed");
        assert_eq!(of(PackKind::Stickers, OFFICIAL), "installed");
        assert_eq!(of(PackKind::Stickers, PREMIUM), "premium");
        assert_eq!(of(PackKind::Stickers, PREMIUM | CREATOR), "mine");
        assert_eq!(of(PackKind::Masks, CREATOR), "masks");
        assert_eq!(of(PackKind::Emoji, CREATOR | PREMIUM), "emoji");
        assert_eq!(of(PackKind::Emoji, ARCHIVED), "archived");
        assert_eq!(folder(&Pack::default()), "loose");
        // Those the user made are theirs whether they are installed or not.
        assert_eq!(folder(&Pack { flags: CREATOR, ..Pack::default() }), "mine");
        assert_eq!(folder(&Pack { flags: ARCHIVED, ..Pack::default() }), "archived");
    }

    #[test]
    fn only_the_effect_of_subscribers_makes_a_sticker_premium() {
        let with = |r#type: &str| {
            let effect = tl::types::VideoSize { r#type: r#type.into(), w: 1, h: 1, size: 1, video_start_ts: None };
            let document = crate::tests::sticker_doc(4, crate::convert::TGS);
            tl::enums::Document::from(tl::types::Document { video_thumbs: Some(vec![effect.into()]), ..document })
        };
        assert!(is_premium(&with("f")) && !is_premium(&with("v")));
        assert!(!is_premium(&crate::tests::sticker_doc(4, "image/webp").into()));
    }

    #[test]
    fn what_cannot_be_had_is_not_counted() {
        let pack = Pack { count: 10, synced: true, ..Pack::default() };
        let count = |pack: &Pack, members, have, lost| {
            let told = present(pack, Tally { members, have, lost, moving: 0 }, None);
            (told.have, told.count)
        };
        assert_eq!(count(&pack, 9, 4, 2), (4, 7));
        assert_eq!(count(&pack, 9, 7, 2), (7, 7));
        // Before it is read only the header says how many there are.
        assert_eq!(count(&Pack { synced: false, ..pack }, 0, 0, 0), (0, 10));
    }

    #[test]
    fn packs_go_by_their_number_or_address() {
        assert_eq!(Which::parse("telegram:7").unwrap(), Which::Number(7));
        assert_eq!(Which::parse("-7").unwrap(), Which::Number(-7));
        for name in ["name:cats", "telegram:name:cats"] {
            assert_eq!(Which::parse(name).unwrap(), Which::Name("cats".into()));
        }
        for other in ["", "name:", "cats", "whatsapp:7"] {
            assert!(Which::parse(other).unwrap_err().is::<Refused>(), "{other}");
        }
    }
}
