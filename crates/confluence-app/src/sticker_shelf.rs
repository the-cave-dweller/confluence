//! What of the sticker library is shown, and how it lies: the sections by pack,
//! by folder or all together, where each pack is, what the sync says, and which
//! packs are brought while they are looked at. Nothing here is a widget.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use confluence_core::ipc::Request;
use confluence_core::model::{
    Account, AccountState, NATIVE_WHATSAPP, PackPresence, PackState, Protocol, Sticker, StickerFolder, StickerGrouping, StickerPack, StickerSyncCount,
    StickerSyncStatus,
};

use crate::i18n::{tr, tr_dyn, trf, trf2};
use crate::network;

/// Recently used stickers shown in their section.
const RECENT_LIMIT: usize = 40;
/// Grey places shown until the library is there.
const UNTIL_KNOWN: usize = 12;
/// Packs brought at the same time.
const AT_ONCE: usize = 2;
/// The kind of pack that can be copied to other networks.
const STICKERS: &str = "stickers";
/// The folders that are always the same, in their order: their ids, names and
/// icons.
const FIXED: [(&str, &str, &str); 10] = [
    ("favourites", "Favourites", "starred-symbolic"),
    ("recent", "Recent", "document-open-recent-symbolic"),
    ("installed", "Installed", "confluence-sticker-symbolic"),
    ("mine", "My packs", "avatar-default-symbolic"),
    ("premium", "Premium", "star-new-symbolic"),
    ("archived", "Archived", "folder-documents-symbolic"),
    ("emoji", "Emoji", "emoji-symbols-symbolic"),
    ("masks", "Masks", "emoji-people-symbolic"),
    ("imported", "Imported", "folder-download-symbolic"),
    (LOOSE, "Loose stickers", LOOSE_ICON),
];
/// The folder of packs that are on no network of the user's: taken off, or only
/// looked at. The stickers without a pack are there too.
const LOOSE: &str = "loose";
const LOOSE_ICON: &str = "folder-pictures-symbolic";

/// Emotion categories, told by the emojis a sticker stands for. Each has
/// the emoji shown on its tab, its name and the emojis that belong to it.
pub const MOODS: [(&str, &str, &str); 6] = [
    ("❤️", "Love", "❤😍🥰😘💕💖💗💓💞💘💝😻🫶💋♥🩷💜💙💚🧡💛🤍🖤💑💏"),
    ("😂", "Happy", "😀😃😄😁😆😂🤣😊🙂😉😎🤩😋😛😜🤪😺😸😹🙃☺😇🤭😅"),
    ("😢", "Sad", "😢😭😞😔😟🙁☹😿🥺😥😓😩😫💔😪🥲"),
    ("😠", "Angry", "😠😡🤬😤👿💢😾🙄😒🖕"),
    ("🎉", "Celebration", "🎉🥳🎊🎂🎈🍾🥂🎁🏆👏🙌💃🕺✨🎆🎇"),
    ("👋", "Greetings", "👋🤗🙏🤝👍🫡✌🤙💪😴🌙☀🌅🫂"),
];

/// The stickers that are looked at.
#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    All,
    Network(Protocol),
    /// Imported by the user; no network holds them.
    Own,
}

impl Source {
    pub fn holds(&self, sticker: &Sticker) -> bool {
        match self {
            Source::All => true,
            Source::Network(protocol) => sticker.networks.contains(protocol),
            Source::Own => sticker.networks.is_empty(),
        }
    }

    /// Whether what a pack still lacks belongs here.
    fn has_pack(&self, pack: &StickerPack) -> bool {
        let is_on = |on: &PackPresence| is_there(on.state) || on.state == PackState::Working;
        match self {
            Source::All => true,
            Source::Network(protocol) => pack.on.iter().any(|on| on.network == *protocol && is_on(on)),
            Source::Own => !pack.on.iter().any(is_on),
        }
    }

    /// Its icon and its name.
    pub fn face(&self, accounts: &[Account]) -> (&'static str, &'static str) {
        match self {
            Source::All => ("view-app-grid-symbolic", tr("All networks")),
            Source::Network(protocol) => (network::icon(*protocol), network::name_for(*protocol, accounts)),
            Source::Own => (LOOSE_ICON, tr("My stickers")),
        }
    }
}

/// The source to show among `list`: the one the user picked while it is
/// still there, else the first, which is all of them when there are
/// several. A source that was never picked is not held on to: with one
/// network linked it is the only one, and the stickers imported later
/// would stay out of sight behind it.
pub fn settle_source(current: Option<&Source>, chosen: bool, list: &[Source]) -> Option<Source> {
    current.filter(|source| chosen && list.contains(source)).or(list.first()).cloned()
}

/// Whether a network has an account that can take a sticker in right now.
/// The daemon answers that it will copy and copies afterwards, without a
/// word when that fails: a copy that cannot even start is told here.
pub fn reachable(accounts: &[Account], network: Protocol) -> bool {
    accounts.iter().any(|a| a.protocol == network && a.state == AccountState::Online)
}

/// Emojis compare without the variation selector and skin tone they may
/// carry, which networks add or leave out freely.
fn plain(text: &str) -> String {
    text.chars().filter(|c| *c != '\u{fe0f}' && !('\u{1f3fb}'..='\u{1f3ff}').contains(c)).collect()
}

fn in_mood(sticker: &Sticker, mood: usize) -> bool {
    let members = MOODS[mood].2;
    sticker.keywords.iter().any(|k| plain(k).chars().any(|c| members.contains(c)))
}

/// Whether a sticker is found by what was written, in lower case.
fn matches(sticker: &Sticker, query: &str, accounts: &[Account]) -> bool {
    let query = plain(query);
    if sticker.pack.as_ref().is_some_and(|p| p.to_lowercase().contains(&query)) {
        return true;
    }
    if sticker.keywords.iter().any(|k| plain(&k.to_lowercase()).contains(&query)) {
        return true;
    }
    // A category's name finds the stickers of that category.
    let by_mood = MOODS.iter().enumerate().any(|(i, (_, name, _))| {
        let named = name.to_lowercase().starts_with(&query) || tr(name).to_lowercase().starts_with(&query);
        named && in_mood(sticker, i)
    });
    by_mood || sticker.networks.iter().any(|n| network::name_for(*n, accounts).to_lowercase().starts_with(&query))
}

/// Which stickers are shown of all that there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Filter {
    Mood(usize),
    Favorites,
}

/// How the library is looked at.
pub struct View<'a> {
    pub source: &'a Source,
    pub grouping: StickerGrouping,
    pub filter: Option<Filter>,
    /// What is looked for, in lower case; empty for nothing.
    pub query: &'a str,
    pub accounts: &'a [Account],
    /// The manager includes empty folders and never duplicates recent stickers in its combined view.
    pub managing: bool,
}

/// What a section is.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Recent,
    Favorites,
    /// By its id, or by its name with a service that knows no packs.
    Pack(String),
    Folder(String),
    Loose,
    Everything,
    Found,
    /// Nothing is known yet.
    Loading,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Icon {
    Name(&'static str),
    File(String),
}

/// A place in a grid.
#[derive(Clone, PartialEq, Debug)]
pub enum Tile {
    Sticker(Rc<Sticker>),
    /// One that is not here yet, of the pack with this id.
    Gap(Rc<str>),
}

impl Tile {
    /// Whether what stands for the one does for the other. That a sticker was
    /// sent, for one, changes nothing of how it looks.
    pub fn looks_like(&self, other: &Tile) -> bool {
        let shown = |s: &Sticker| (s.id.clone(), s.path.clone(), s.favorite, s.pack.clone(), s.keywords.clone(), s.networks.clone());
        match (self, other) {
            (Tile::Sticker(one), Tile::Sticker(other)) => Rc::ptr_eq(one, other) || shown(one) == shown(other),
            (one, other) => one == other,
        }
    }
}

/// What lies in a section without anything in between.
#[derive(Clone, PartialEq, Debug)]
pub struct Part {
    /// What stands over it.
    pub title: Option<String>,
    /// It is put away on its network.
    pub is_archived: bool,
    /// The pack these are of, by its id, when it is only one.
    pub pack: Option<String>,
    pub has_alias: bool,
    /// Address that pack can be had from.
    pub link: Option<String>,
    pub tiles: Vec<Tile>,
}

impl Part {
    fn of(stickers: Vec<Rc<Sticker>>) -> Part {
        Part { title: None, is_archived: false, pack: None, has_alias: false, link: None, tiles: stickers.into_iter().map(Tile::Sticker).collect() }
    }

    pub fn stickers(&self) -> impl Iterator<Item = &Rc<Sticker>> {
        self.tiles.iter().filter_map(|tile| match tile {
            Tile::Sticker(sticker) => Some(sticker),
            Tile::Gap(_) => None,
        })
    }

    /// The packs of which something is not here, and where they are among the
    /// tiles.
    pub fn lacking(&self) -> Vec<(String, Range<usize>)> {
        let mut found: Vec<(String, Range<usize>)> = Vec::new();
        for (at, tile) in self.tiles.iter().enumerate() {
            let Tile::Gap(pack) = tile else { continue };
            if self.pack.is_some() {
                return vec![(pack.to_string(), 0..self.tiles.len())];
            }
            match found.last_mut().filter(|(last, _)| **last == **pack) {
                Some((_, range)) => range.end = at + 1,
                None if !pack.is_empty() => found.push((pack.to_string(), at..at + 1)),
                None => {}
            }
        }
        found
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    pub key: Key,
    pub title: String,
    pub icon: Icon,
    pub count: usize,
    /// It is put away on its network.
    pub is_archived: bool,
    /// It goes on where the one before ended, without a heading.
    pub is_headless: bool,
    pub marks: Vec<Mark>,
    pub parts: Vec<Part>,
    /// The folder its pack is in, or a folder of the user itself.
    pub folder: Option<String>,
}

impl Section {
    fn new(key: Key, title: &str, icon: &'static str, parts: Vec<Part>) -> Section {
        Section {
            key,
            title: title.to_string(),
            icon: Icon::Name(icon),
            count: parts.iter().map(|part| part.tiles.len()).sum(),
            is_archived: false,
            is_headless: false,
            marks: Vec::new(),
            parts,
            folder: None,
        }
    }

    /// What a menu opened on it is about: all of it, or the pack of one of its
    /// parts.
    pub fn about(&self, part: Option<&Part>) -> About {
        let ids = |part: &Part| part.stickers().map(|sticker| sticker.id.clone()).collect::<Vec<_>>();
        match part {
            Some(part) => About {
                key: part.pack.clone().map_or(self.key.clone(), Key::Pack),
                title: part.title.clone().unwrap_or_else(|| self.title.clone()),
                has_alias: part.has_alias,
                link: part.link.clone(),
                folder: self.folder.clone().or(part.pack.as_ref().map(|_| String::new())),
                stickers: ids(part),
            },
            None => About {
                key: self.key.clone(),
                title: self.title.clone(),
                has_alias: self.parts.first().is_some_and(|part| part.has_alias),
                link: self.parts.first().filter(|_| matches!(self.key, Key::Pack(_))).and_then(|part| part.link.clone()),
                folder: self.folder.clone(),
                stickers: self.parts.iter().flat_map(ids).collect(),
            },
        }
    }

    /// The request that puts it on a network or takes it off.
    pub fn on_network(&self, network: Protocol, present: bool) -> Option<Request> {
        let (pack, folder) = match &self.key {
            Key::Pack(id) => (Some(id.clone()), None),
            Key::Folder(id) => (None, Some(id.clone())),
            _ => return None,
        };
        Some(Request::SetPackNetwork { pack, folder, network, present })
    }
}

/// What a menu is about.
#[derive(Clone, PartialEq, Debug)]
pub struct About {
    pub key: Key,
    pub title: String,
    pub has_alias: bool,
    pub link: Option<String>,
    /// Where a pack is, or the folder of the user this is. None where nothing
    /// is known of packs and folders.
    pub folder: Option<String>,
    /// The ids of what is shown of it.
    pub stickers: Vec<String>,
}

/// Something the menu of a heading offers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Move,
    CopyLink,
    SelectAll,
    Rename,
    DeleteFolder,
    RenamePack,
    RestorePack,
}

impl Act {
    pub fn face(self) -> (&'static str, &'static str) {
        match self {
            Act::Move => ("folder-symbolic", tr("Move to folder…")),
            Act::CopyLink => ("edit-copy-symbolic", tr("Copy link")),
            Act::SelectAll => ("edit-select-all-symbolic", tr("Select all of this pack")),
            Act::Rename => ("document-edit-symbolic", tr("Rename…")),
            Act::RenamePack => ("document-edit-symbolic", tr("Rename pack…")),
            Act::RestorePack => ("edit-undo-symbolic", tr("Restore original name")),
            Act::DeleteFolder => ("user-trash-symbolic", tr("Delete folder")),
        }
    }
}

/// What can be done with a pack or a folder. `selects` where stickers can be
/// selected.
pub fn acts(about: &About, selects: bool, aliases: bool) -> Vec<Act> {
    match about.key {
        Key::Pack(_) => [
            (about.folder.is_some(), Act::Move),
            (about.link.is_some(), Act::CopyLink),
            (selects && !about.stickers.is_empty(), Act::SelectAll),
            (aliases && about.folder.is_some(), Act::RenamePack),
            (aliases && about.folder.is_some() && about.has_alias, Act::RestorePack),
        ]
        .into_iter()
        .filter_map(|(can, act)| can.then_some(act))
        .collect(),
        Key::Folder(_) if about.folder.is_some() => vec![Act::Rename, Act::DeleteFolder],
        _ => Vec::new(),
    }
}

/// How a pack or a folder is on a network, as it is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// It lives there, or all of a folder is there.
    Full,
    /// A copy.
    Ring,
    /// Some of a folder is there.
    Half,
    Dim,
    /// The user took it out.
    Out,
    Busy,
    Refused,
}

/// What a tap on a mark does.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    /// Takes it off after a yes to this.
    Ask(String),
    TakeOff,
    PutOn,
    /// Says why it is not possible; another tap tries again.
    Tell(String),
    /// WhatsApp waits for a yes to this pack, or to any with an empty id.
    Approve(String),
    Nothing,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mark {
    pub network: Protocol,
    pub look: Look,
    pub tip: String,
    pub step: Step,
}

fn is_there(state: PackState) -> bool {
    matches!(state, PackState::Native | PackState::Copied)
}

/// The mark of a pack for a network. `name` is that of the network.
fn mark_of_pack(pack: &StickerPack, on: &PackPresence, name: &str) -> Mark {
    let of = |sentence: &'static str| trf2(sentence, &pack.title, name);
    let reason = || on.reason.as_deref().map(tr_dyn);
    let (look, mut tip, step) = match on.state {
        PackState::Native => (Look::Full, of("{} on {}: installed"), Step::Ask(trf("Remove this pack from your {} account?", name))),
        PackState::Copied => (Look::Ring, of("{} on {}: copy"), Step::TakeOff),
        PackState::Absent => (Look::Dim, of("{} on {}: not there"), Step::PutOn),
        PackState::Excluded => (Look::Out, of("{} on {}: taken out"), Step::PutOn),
        PackState::Working => (Look::Busy, of("{} on {}: copying…"), Step::Nothing),
        PackState::Refused => {
            let tip = of("{} on {}: not possible");
            let told = reason().unwrap_or_else(|| tip.clone());
            (Look::Refused, tip, Step::Tell(told))
        }
    };
    let (look, step) = if on.waiting > 0 {
        tip = of(if is_there(on.state) { "{} on {}: a part of it" } else { "{} on {}: waits for your approval" });
        (Look::Half, Step::Approve(pack.id.clone()))
    } else {
        (look, step)
    };
    if is_there(on.state) && on.count < pack.count {
        tip = format!("{tip}\n{}", trf2("{} of {} stickers", &on.count.to_string(), &pack.count.to_string()));
    }
    if let Some(reason) = reason() {
        tip = format!("{tip}\n{reason}");
    }
    Mark { network: on.network, look, tip, step }
}

/// The mark of a folder for a network, over the packs in it that can be there.
fn mark_of_folder(title: &str, packs: &[&StickerPack], network: Protocol, name: &str) -> Mark {
    let on: Vec<&PackPresence> = packs.iter().filter_map(|pack| pack.on.iter().find(|on| on.network == network)).collect();
    let states: Vec<PackState> = on.iter().map(|on| on.state).collect();
    let is_asked = on.iter().any(|on| on.waiting > 0) && on.iter().all(|on| on.waiting > 0 || is_there(on.state));
    let there = states.iter().filter(|state| is_there(**state)).count();
    let of = |sentence: &'static str| trf2(sentence, title, name);
    let (look, tip, step) = if states.contains(&PackState::Working) {
        (Look::Busy, of("{} on {}: copying…"), Step::Nothing)
    } else if is_asked {
        (Look::Half, of("{} on {}: waits for your approval"), Step::Approve(String::new()))
    } else if there == 0 {
        (Look::Dim, of("{} on {}: not there"), Step::PutOn)
    } else if there < states.len() {
        (Look::Half, of("{} on {}: a part of it"), Step::PutOn)
    } else {
        let step = match there {
            _ if !states.contains(&PackState::Native) => Step::TakeOff,
            1 => Step::Ask(trf("Remove this pack from your {} account?", name)),
            _ => Step::Ask(trf2("Remove {} packs from your {} account?", &there.to_string(), name)),
        };
        (Look::Full, of(if states.contains(&PackState::Native) { "{} on {}: installed" } else { "{} on {}: copy" }), step)
    };
    Mark { network, look, tip, step }
}

/// The address of a pack, when it has one others can open.
fn link_of(pack: &StickerPack) -> Option<String> {
    let name = pack.short_name.as_deref().filter(|name| !name.is_empty())?;
    if name.starts_with("https://") {
        return Some(name.to_string());
    }
    let what = if pack.kind == "emoji" { "addemoji" } else { "addstickers" };
    (pack.origin == Some(Protocol::Telegram)).then(|| format!("https://t.me/{what}/{name}"))
}

/// The stickers and their packs, as the service told them last.
#[derive(Default)]
pub struct Library {
    stickers: Vec<Rc<Sticker>>,
    /// None with a service that knows no packs.
    packs: Option<(Vec<StickerPack>, Vec<StickerFolder>)>,
    is_known: bool,
}

impl Library {
    pub fn new(stickers: Vec<Sticker>, packs: Option<(Vec<StickerPack>, Vec<StickerFolder>)>) -> Library {
        Library { stickers: stickers.into_iter().map(Rc::new).collect(), packs, is_known: true }
    }

    pub fn is_known(&self) -> bool {
        self.is_known
    }

    pub fn stickers(&self) -> &[Rc<Sticker>] {
        &self.stickers
    }

    /// Whether all that there is of a pack is here.
    fn is_whole(&self, pack: &str) -> bool {
        self.packs().iter().any(|one| one.id == pack && one.have >= one.count)
    }

    pub fn has_packs(&self) -> bool {
        self.packs.is_some()
    }

    fn packs(&self) -> &[StickerPack] {
        self.packs.as_ref().map_or(&[], |(packs, _)| packs)
    }

    /// How many packs of WhatsApp wait for the user to accept them there.
    pub fn waiting(&self) -> usize {
        self.packs().iter().flat_map(|pack| &pack.on).map(|on| on.waiting as usize).sum()
    }

    /// The folders the user made: their ids and names.
    pub fn own_folders(&self) -> Vec<(String, String)> {
        let folders = self.packs.as_ref().map_or(&[][..], |(_, folders)| folders);
        let mut own: Vec<&StickerFolder> = folders.iter().filter(|folder| !folder.fixed).collect();
        own.sort_by_key(|folder| folder.position);
        own.into_iter().map(|folder| (folder.id.clone(), folder.name.clone().unwrap_or_default())).collect()
    }

    /// Every network that is linked or has stickers.
    pub fn networks(&self, accounts: &[Account]) -> Vec<Protocol> {
        let mut networks = network::linked(accounts);
        for protocol in self.stickers.iter().flat_map(|s| s.networks.iter()) {
            if !networks.contains(protocol) {
                networks.push(*protocol);
            }
        }
        networks
    }

    /// The sources worth a button: every network that is linked or has
    /// stickers, and the user's own imports when there are any.
    pub fn sources(&self, accounts: &[Account]) -> Vec<Source> {
        let mut list: Vec<Source> = self.networks(accounts).into_iter().map(Source::Network).collect();
        if self.stickers.iter().any(|s| s.networks.is_empty()) {
            list.push(Source::Own);
        }
        // With a single source there is nothing to tell apart.
        if list.len() > 1 {
            list.insert(0, Source::All);
        }
        list
    }

    /// The moods some sticker of a source is of.
    pub fn moods(&self, source: &Source) -> Vec<usize> {
        let there: Vec<&Rc<Sticker>> = self.stickers.iter().filter(|s| source.holds(s)).collect();
        (0..MOODS.len()).filter(|mood| there.iter().any(|s| in_mood(s, *mood))).collect()
    }

    /// The packs and what is shown of each, in their order, and the stickers
    /// that are in none.
    fn by_pack(&self, shown: &[Rc<Sticker>], with_gaps: bool, source: &Source) -> (Vec<(StickerPack, Part)>, Vec<Rc<Sticker>>) {
        let mut of: HashMap<&str, Vec<Rc<Sticker>>> = HashMap::new();
        let mut loose = Vec::new();
        if let Some((packs, _)) = &self.packs {
            let known: HashSet<&str> = packs.iter().map(|pack| pack.id.as_str()).collect();
            for sticker in shown {
                match sticker.pack_id.as_deref().filter(|id| known.contains(id)) {
                    Some(id) => of.entry(id).or_default().push(sticker.clone()),
                    None => loose.push(sticker.clone()),
                }
            }
            let part = |pack: &StickerPack| {
                let mut stickers = of.remove(pack.id.as_str()).unwrap_or_default();
                stickers.sort_by_key(|sticker| sticker.position);
                let missing = if with_gaps && source.has_pack(pack) { pack.count.saturating_sub(pack.have) } else { 0 };
                let mut part = Part {
                    pack: Some(pack.id.clone()),
                    has_alias: pack.original_title.is_some(),
                    is_archived: pack.archived,
                    link: link_of(pack),
                    ..Part::of(stickers)
                };
                let gap = Tile::Gap(pack.id.as_str().into());
                part.tiles.extend(std::iter::repeat_n(gap, missing as usize));
                (!part.tiles.is_empty()).then(|| (pack.clone(), part))
            };
            return (packs.iter().filter_map(part).collect(), loose);
        }
        // Only their names are known.
        for sticker in shown {
            match sticker.pack.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => of.entry(name).or_default().push(sticker.clone()),
                None => loose.push(sticker.clone()),
            }
        }
        let mut packs: Vec<(StickerPack, Part)> = of
            .into_iter()
            .map(|(name, stickers)| (StickerPack { id: name.to_string(), title: name.to_string(), ..StickerPack::default() }, Part::of(stickers)))
            .collect();
        packs.sort_by_key(|(pack, _)| (pack.title.to_lowercase(), pack.title.clone()));
        (packs, loose)
    }

    /// The section of a pack that is one by itself.
    fn pack_section(&self, (pack, part): (StickerPack, Part), accounts: &[Account]) -> Section {
        let first = part.stickers().next().map(|sticker| sticker.path.clone());
        let icon = pack.icon.clone().or(first).map_or(Icon::Name("confluence-sticker-symbolic"), Icon::File);
        let marks = if self.can_be_marked(&pack, accounts) {
            let linked = network::linked(accounts);
            pack.on.iter().filter(|on| linked.contains(&on.network)).map(|on| mark_of_pack(&pack, on, network::name_for(on.network, accounts))).collect()
        } else {
            Vec::new()
        };
        Section {
            icon,
            marks,
            is_archived: pack.archived,
            folder: self.packs.is_some().then(|| pack.folder.clone()),
            ..Section::new(Key::Pack(pack.id.clone()), &pack.title, "", vec![part])
        }
    }

    /// Whether there is anything to choose between: another network, and a pack
    /// that may be on it.
    fn can_be_marked(&self, pack: &StickerPack, accounts: &[Account]) -> bool {
        // The one in ARTON never has a pack by itself.
        let some = network::linked(accounts).len() > 1 || accounts.iter().any(|a| a.id == NATIVE_WHATSAPP);
        self.packs.is_some() && pack.kind == STICKERS && some
    }

    /// The sections for a way of looking at the library, one after the other.
    pub fn sections(&self, view: &View) -> Vec<Section> {
        if !self.is_known {
            let part = Part { tiles: vec![Tile::Gap("".into()); UNTIL_KNOWN], ..Part::of(Vec::new()) };
            return vec![Section { count: 0, is_headless: true, ..Section::new(Key::Loading, tr("Stickers"), "confluence-sticker-symbolic", vec![part]) }];
        }
        let is_shown = |sticker: &&Rc<Sticker>| {
            view.source.holds(sticker)
                && match view.filter {
                    Some(Filter::Mood(mood)) => in_mood(sticker, mood),
                    Some(Filter::Favorites) => sticker.favorite,
                    None => true,
                }
        };
        let shown: Vec<Rc<Sticker>> = self.stickers.iter().filter(is_shown).cloned().collect();
        let some = |section: Section| (section.count > 0).then_some(section);
        if !view.query.is_empty() {
            let found = self.stickers.iter().filter(|s| view.source.holds(s) && matches(s, view.query, view.accounts)).cloned().collect();
            let found = Section::new(Key::Found, tr("Stickers"), "system-search-symbolic", vec![Part::of(found)]);
            return some(Section { is_headless: true, ..found }).into_iter().collect();
        }
        // The daemon lists the most recently used first.
        let recent: Vec<Rc<Sticker>> = shown.iter().filter(|s| s.last_used > 0).take(RECENT_LIMIT).cloned().collect();
        let favorites: Vec<Rc<Sticker>> = shown.iter().filter(|s| s.favorite).cloned().collect();
        let (packs, loose) = self.by_pack(&shown, view.filter.is_none(), view.source);
        let section = |key, name, icon, stickers| Section::new(key, tr(name), icon, vec![Part::of(stickers)]);
        let recent = section(Key::Recent, "Recent", "document-open-recent-symbolic", recent);
        let favorites = section(Key::Favorites, "Favourites", "starred-symbolic", favorites);
        let loose = section(Key::Loose, "Loose stickers", LOOSE_ICON, loose);
        // There is nothing else to go by where only the names are known.
        match if self.packs.is_some() { view.grouping } else { StickerGrouping::Pack } {
            StickerGrouping::Pack => {
                let packs = packs.into_iter().map(|one| self.pack_section(one, view.accounts));
                [recent, favorites].into_iter().chain(packs).chain([loose]).filter_map(some).collect()
            }
            StickerGrouping::Folder => self.folder_sections(view, packs, [favorites, recent, loose]),
            StickerGrouping::All => {
                let parts = packs.into_iter().flat_map(|(_, part)| part.tiles);
                let tiles = parts.chain(loose.parts.into_iter().flat_map(|part| part.tiles)).collect();
                let all = Section::new(Key::Everything, tr("All stickers"), "view-grid-symbolic", vec![Part { tiles, ..Part::of(Vec::new()) }]);
                if view.managing {
                    return some(all).into_iter().collect();
                }
                [recent, Section { is_headless: true, ..all }].into_iter().filter_map(some).collect()
            }
        }
    }

    fn folder_sections(&self, view: &View, packs: Vec<(StickerPack, Part)>, [favorites, recent, loose]: [Section; 3]) -> Vec<Section> {
        let mut own = [("favourites", favorites), ("recent", recent)].map(|(id, section)| (id, Some(section)));
        let user = self.own_folders();
        let all = FIXED.iter().map(|(id, name, icon)| (id.to_string(), tr(name).to_string(), *icon, false));
        let all: Vec<_> = all.chain(user.into_iter().map(|(id, name)| (id, name, "folder-symbolic", true))).collect();
        let known: HashSet<String> = all.iter().map(|(id, ..)| id.clone()).collect();
        let mut sections = Vec::new();
        for (id, title, icon, is_own) in all {
            if let Some((_, section)) = own.iter_mut().find(|(known, _)| *known == id) {
                sections.extend(section.take().filter(|section| section.count > 0).map(|section| Section { icon: Icon::Name(icon), ..section }));
                continue;
            }
            let is_loose = id == LOOSE;
            // One in a folder that nobody tells of is not lost.
            let there = |pack: &StickerPack| pack.folder == id || is_loose && !known.contains(&pack.folder);
            let mut parts: Vec<Part> =
                packs.iter().filter(|(pack, _)| there(pack)).map(|(pack, part)| Part { title: Some(pack.title.clone()), ..part.clone() }).collect();
            if is_loose {
                // Before the packs: under the title of one they would pass for
                // its own.
                parts.splice(0..0, loose.parts.iter().filter(|part| !part.tiles.is_empty()).cloned());
            }
            let is_empty = parts.is_empty();
            // One of the user that holds nothing at all can still be renamed
            // and deleted.
            let stays = is_own && view.managing && view.filter.is_none() && *view.source == Source::All && !self.packs().iter().any(there);
            if is_empty && !stays {
                continue;
            }
            if is_loose {
                // It is no folder that could be on a network as one.
                sections.push(Section::new(Key::Loose, &title, icon, parts));
                continue;
            }
            let marked: Vec<&StickerPack> =
                self.packs().iter().filter(|pack| there(pack) && self.can_be_marked(pack, view.accounts)).collect();
            let networks = if marked.is_empty() { Vec::new() } else { network::linked(view.accounts) };
            let mark = |network| mark_of_folder(&title, &marked, network, network::name_for(network, view.accounts));
            sections.push(Section {
                marks: networks.into_iter().map(mark).collect(),
                folder: is_own.then(|| id.clone()),
                ..Section::new(Key::Folder(id), &title, icon, parts)
            });
        }
        sections
    }
}

/// Where a pack lies that is not all here: from its first line to its last, in
/// the content that is scrolled.
#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub pack: String,
    pub top: f64,
    pub bottom: f64,
}

/// What was asked for of the packs that are not here, and how that went.
#[derive(Default)]
pub struct Bringing {
    /// Those that were asked for once.
    asked: HashSet<String>,
    under_way: HashSet<String>,
    /// Why one did not come.
    failed: HashMap<String, String>,
}

impl Bringing {
    /// The packs to ask for now that this part of the content is in view: each
    /// once, when it comes within one screen, the nearest first, and not many
    /// at the same time.
    pub fn next(&mut self, places: &[Place], top: f64, height: f64) -> Vec<String> {
        let away = |place: &Place| (place.top - (top + height)).max(top - place.bottom).max(0.0);
        let mut near: Vec<(f64, &str)> =
            places.iter().filter(|place| !self.asked.contains(&place.pack)).map(|place| (away(place), place.pack.as_str())).collect();
        near.retain(|(away, _)| *away <= height);
        near.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        let free = AT_ONCE.saturating_sub(self.under_way.len());
        let packs: Vec<String> = near.into_iter().take(free).map(|(_, pack)| pack.to_string()).collect();
        self.asked.extend(packs.iter().cloned());
        self.under_way.extend(packs.iter().cloned());
        packs
    }

    /// The service answered: a sentence when it did not come.
    pub fn over(&mut self, pack: &str, failed: Option<String>) {
        self.under_way.remove(pack);
        if let Some(reason) = failed {
            self.failed.insert(pack.to_string(), reason);
        }
    }

    pub fn failure(&self, pack: &str) -> Option<&String> {
        self.failed.get(pack)
    }

    /// Has it asked for once more.
    pub fn again(&mut self, pack: &str) {
        self.asked.remove(pack);
        self.failed.remove(pack);
    }

    /// Forgets those that are here: they may grow, and are then asked for
    /// again.
    pub fn look_at(&mut self, library: &Library) {
        self.asked.retain(|pack| !library.is_whole(pack));
        self.failed.retain(|pack, _| !library.is_whole(pack));
    }
}

/// What the sync does, or what is missing.
pub fn sync_sentence(status: &StickerSyncStatus, accounts: &[Account]) -> String {
    let left = sync_left(status).to_string();
    let mut text = if copies_left(status) > 0 {
        trf("Copying… {} left", &left)
    } else if is_removing(status) {
        trf("Removing the copies… {} left", &left)
    } else if status.removing {
        tr("Some copies are still to be removed").to_string()
    } else if missing(status) > 0 {
        let lacks = |lack: &StickerSyncCount| {
            let name = network::name_for(lack.network, accounts);
            match lack.count {
                1 => trf("{} is missing 1 sticker", name),
                count => trf2("{} is missing {} stickers", name, &count.to_string()),
            }
        };
        status.pending.iter().filter(|lack| lack.count > 0).map(lacks).collect::<Vec<_>>().join(" · ")
    } else if status.enabled {
        tr("Up to date").to_string()
    } else {
        tr("Every network already has every sticker").to_string()
    };
    if status.failed > 0 {
        text = format!("{text} · {}", trf("{} could not be copied", &status.failed.to_string()));
    }
    text
}

fn missing(status: &StickerSyncStatus) -> u32 {
    status.pending.iter().map(|lack| lack.count).sum()
}

/// How many copies are being made, by the sync or because the user asked for
/// them.
fn copies_left(status: &StickerSyncStatus) -> u32 {
    if status.enabled && status.running { missing(status).max(status.asked) } else { status.asked }
}

/// Whether all the copies are being taken back, which turns the sync off: the
/// ones still in place are the ones left to remove.
fn is_removing(status: &StickerSyncStatus) -> bool {
    status.removing && status.running && !status.enabled && status.copied > 0
}

/// Whether there are copies to take back. Also while others are being removed:
/// a sticker that was deleted may wait for days for its network.
pub fn can_remove_copies(status: &StickerSyncStatus) -> bool {
    status.copied > 0 && !status.running
}

/// How many it still has to copy or to remove. None while it does nothing.
pub fn sync_left(status: &StickerSyncStatus) -> u32 {
    match copies_left(status) {
        0 if is_removing(status) => status.copied,
        left => left,
    }
}

/// How far something is of which only what is left is known.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Progress {
    /// The most that was left since it began.
    of: u32,
    left: u32,
}

impl Progress {
    /// It is there now.
    pub fn after(self, left: u32) -> Progress {
        Progress { of: if left == 0 { 0 } else { self.of.max(left) }, left }
    }

    /// None while there is nothing to do.
    pub fn fraction(self) -> Option<f64> {
        (self.left > 0).then(|| (self.of - self.left) as f64 / self.of as f64)
    }
}

#[cfg(test)]
mod tests {
    use confluence_core::model::StickerSyncCount;

    use super::*;
    use crate::network::tests::account;

    const TELEGRAM: Protocol = Protocol::Telegram;
    const WHATSAPP: Protocol = Protocol::Whatsapp;

    fn sticker(id: &str, pack: Option<&str>, position: u32, networks: &[Protocol]) -> Sticker {
        let networks: Vec<&str> = networks.iter().map(|n| n.as_str()).collect();
        serde_json::from_value(serde_json::json!({
            "id": id, "path": format!("/stickers/{id}.webp"), "networks": networks, "position": position,
            "pack_id": pack, "pack": pack.map(|id| id.to_uppercase()),
        }))
        .unwrap()
    }

    fn pack(id: &str, folder: &str, (have, count): (u32, u32), on: &[(Protocol, PackState)]) -> StickerPack {
        let there = |state| if is_there(state) { count } else { 0 };
        let on = on.iter().map(|(network, state)| PackPresence { network: *network, state: *state, count: there(*state), reason: None, waiting: 0 });
        StickerPack {
            id: id.into(),
            title: id.to_uppercase(),
            folder: folder.into(),
            kind: STICKERS.into(),
            on: on.collect(),
            have,
            count,
            ..StickerPack::default()
        }
    }

    fn folder(id: &str, name: Option<&str>, position: u32) -> StickerFolder {
        StickerFolder { id: id.into(), name: name.map(str::to_string), position, fixed: name.is_none() }
    }

    /// Two packs of Telegram, the second one with nothing here yet, an imported
    /// one that is copied to Telegram, one sticker that is in none, and one that
    /// was sent and is a favourite.
    fn library() -> Library {
        use PackState::*;
        let mut stickers = vec![
            sticker("loose", None, 0, &[WHATSAPP]),
            sticker("a2", Some("a"), 1, &[TELEGRAM]),
            sticker("a1", Some("a"), 0, &[TELEGRAM, WHATSAPP]),
            sticker("c1", Some("c"), 0, &[TELEGRAM]),
        ];
        stickers[1].last_used = 5;
        stickers[1].keywords = vec!["❤️".into()];
        stickers[2].favorite = true;
        let packs = vec![
            pack("a", "user:1", (2, 2), &[(TELEGRAM, Native), (WHATSAPP, Copied)]),
            pack("b", "installed", (0, 3), &[(TELEGRAM, Native), (WHATSAPP, Absent)]),
            pack("c", "imported", (1, 1), &[(TELEGRAM, Copied), (WHATSAPP, Excluded)]),
        ];
        let folders = vec![folder("user:2", Some("Nothing"), 2), folder("user:1", Some("For work"), 1), folder("installed", None, 3)];
        Library::new(stickers, Some((packs, folders)))
    }

    fn both() -> [Account; 2] {
        [account("t", TELEGRAM), account("w", WHATSAPP)]
    }

    fn view<'a>(source: &'a Source, grouping: StickerGrouping, accounts: &'a [Account]) -> View<'a> {
        View { source, grouping, filter: None, query: "", accounts, managing: true }
    }

    /// The title of each section, and its stickers with a dot for each that is
    /// not here.
    fn lie(sections: &[Section]) -> Vec<(String, String)> {
        let tile = |tile: &Tile| match tile {
            Tile::Sticker(sticker) => sticker.id.clone(),
            Tile::Gap(_) => ".".into(),
        };
        let part = |part: &Part| {
            let tiles = part.tiles.iter().map(tile).collect::<Vec<_>>().join(" ");
            part.title.as_ref().map_or(tiles.clone(), |title| format!("{title}: {tiles}"))
        };
        let parts = |section: &Section| section.parts.iter().map(part).collect::<Vec<_>>().join(" | ");
        sections.iter().map(|section| (section.title.clone(), parts(section))).collect()
    }

    fn lies(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(title, tiles)| (title.to_string(), tiles.to_string())).collect()
    }

    #[test]
    fn by_pack_there_is_a_section_for_each_and_one_for_the_rest() {
        let (library, accounts) = (library(), both());
        let sections = library.sections(&view(&Source::All, StickerGrouping::Pack, &accounts));
        let expected =
            [(tr("Recent"), "a2"), (tr("Favourites"), "a1"), ("A", "a1 a2"), ("B", ". . ."), ("C", "c1"), (tr("Loose stickers"), "loose")];
        assert_eq!(lie(&sections), lies(&expected));
        assert!(sections.iter().all(|section| !section.is_headless));
        assert_eq!(sections[3].count, 3);
        // Only packs have marks.
        let marks: Vec<usize> = sections.iter().map(|section| section.marks.len()).collect();
        assert_eq!(marks, [0, 0, 2, 2, 2, 0]);
        // The network comes first. What a pack still lacks is where the pack is.
        let there = |source| lie(&library.sections(&view(&source, StickerGrouping::Pack, &accounts)));
        let whatsapp = [(tr("Favourites"), "a1"), ("A", "a1"), (tr("Loose stickers"), "loose")];
        assert_eq!(there(Source::Network(WHATSAPP)), lies(&whatsapp));
        let telegram = [(tr("Recent"), "a2"), (tr("Favourites"), "a1"), ("A", "a1 a2"), ("B", ". . ."), ("C", "c1")];
        assert_eq!(there(Source::Network(TELEGRAM)), lies(&telegram));
    }

    #[test]
    fn by_folder_the_fixed_ones_come_first_and_name_their_packs() {
        let (library, accounts) = (library(), both());
        let by_folder = view(&Source::All, StickerGrouping::Folder, &accounts);
        let expected = [
            (tr("Favourites"), "a1"),
            (tr("Recent"), "a2"),
            (tr("Installed"), "B: . . ."),
            (tr("Imported"), "C: c1"),
            (tr("Loose stickers"), "loose"),
            ("For work", "A: a1 a2"),
            ("Nothing", ""),
        ];
        let sections = library.sections(&by_folder);
        assert_eq!(lie(&sections), lies(&expected));
        // Those of the user can be renamed.
        let own: Vec<Option<&str>> = sections.iter().map(|section| section.folder.as_deref()).collect();
        assert_eq!(own, [None, None, None, None, None, Some("user:1"), Some("user:2")]);
        // Where nothing can be done with an empty one it is not there, and nor
        // is it among the stickers of one network.
        let names = |view: &View| library.sections(view).into_iter().map(|section| section.title).collect::<Vec<_>>();
        assert!(!names(&View { managing: false, ..by_folder }).contains(&"Nothing".to_string()));
        assert!(!names(&view(&Source::Network(TELEGRAM), StickerGrouping::Folder, &accounts)).contains(&"Nothing".to_string()));
        assert_eq!(library.own_folders(), [("user:1".into(), "For work".into()), ("user:2".into(), "Nothing".to_string())]);
    }

    #[test]
    fn by_folder_the_loose_packs_lie_with_the_loose_stickers() {
        let accounts = both();
        // One that was taken off its network, one that was only looked at, and
        // one in a folder that the service does not tell of.
        let packs = || {
            vec![
                pack("off", "loose", (1, 1), &[(TELEGRAM, PackState::Excluded), (WHATSAPP, PackState::Absent)]),
                pack("seen", "loose", (0, 2), &[(TELEGRAM, PackState::Absent), (WHATSAPP, PackState::Absent)]),
                pack("lost", "user:9", (1, 1), &[(TELEGRAM, PackState::Native)]),
            ]
        };
        let in_packs = || vec![sticker("o1", Some("off"), 0, &[]), sticker("l1", Some("lost"), 0, &[TELEGRAM])];
        let by_folder = view(&Source::All, StickerGrouping::Folder, &accounts);
        let library = Library::new([in_packs(), vec![sticker("alone", None, 0, &[])]].concat(), Some((packs(), Vec::new())));
        let sections = library.sections(&by_folder);
        assert_eq!(lie(&sections), lies(&[(tr("Loose stickers"), "alone | OFF: o1 | SEEN: . . | LOST: l1")]));
        assert_eq!((&sections[0].key, sections[0].count, sections[0].marks.len()), (&Key::Loose, 5, 0));
        // Each pack has its menu, the section and the stickers of no pack none.
        assert_eq!(acts(&sections[0].about(None), true, false), []);
        assert_eq!(acts(&sections[0].about(sections[0].parts.get(1)), true, false), [Act::Move, Act::SelectAll]);
        // There may be only packs.
        let library = Library::new(in_packs(), Some((packs(), Vec::new())));
        assert_eq!(lie(&library.sections(&by_folder)), lies(&[(tr("Loose stickers"), "OFF: o1 | SEEN: . . | LOST: l1")]));
        // What is shown of them is of the network that was chosen.
        let telegram = library.sections(&view(&Source::Network(TELEGRAM), StickerGrouping::Folder, &accounts));
        assert_eq!(lie(&telegram), lies(&[(tr("Loose stickers"), "LOST: l1")]));
    }

    #[test]
    fn all_together_is_one_grid_in_the_order_of_the_packs() {
        let (library, accounts) = (library(), both());
        let manager = view(&Source::Network(TELEGRAM), StickerGrouping::All, &accounts);
        let sections = library.sections(&manager);
        assert_eq!(lie(&sections), lies(&[(tr("All stickers"), "a1 a2 . . . c1")]));
        assert_eq!(sections[0].about(None).stickers, ["a1", "a2", "c1"]);
        assert_eq!(sections[0].parts[0].lacking(), [("b".to_string(), 2..5)]);
        // In the composer the shortcut to recent stickers remains.
        let sections = library.sections(&View { managing: false, ..view(&Source::All, StickerGrouping::All, &accounts) });
        assert_eq!(lie(&sections), lies(&[(tr("Recent"), "a2"), (tr("All stickers"), "a1 a2 . . . c1 loose")]));
        assert!(sections[1].is_headless && sections.iter().all(|section| section.marks.is_empty()));
        // What is not here is still known by its pack.
        assert_eq!(sections[1].parts[0].lacking(), [("b".to_string(), 2..5)]);
        let by_pack = library.sections(&view(&Source::All, StickerGrouping::Pack, &accounts));
        assert_eq!(by_pack[3].parts[0].lacking(), [("b".to_string(), 0..3)]);
        assert!(by_pack[4].parts[0].lacking().is_empty());
    }

    #[test]
    fn a_mood_narrows_every_section_and_a_search_has_only_one() {
        let (library, accounts) = (library(), both());
        let all = view(&Source::All, StickerGrouping::Pack, &accounts);
        assert_eq!(library.moods(&Source::All), [0]);
        assert!(library.moods(&Source::Network(WHATSAPP)).is_empty());
        let love = library.sections(&View { filter: Some(Filter::Mood(0)), ..all });
        assert_eq!(lie(&love), lies(&[(tr("Recent"), "a2"), ("A", "a2")]));
        let favorites = library.sections(&View { filter: Some(Filter::Favorites), ..view(&Source::All, StickerGrouping::All, &accounts) });
        assert_eq!(lie(&favorites), lies(&[(tr("All stickers"), "a1")]));
        let look_for = |query| lie(&library.sections(&View { query, ..view(&Source::All, StickerGrouping::Folder, &accounts) }));
        assert_eq!(look_for("a"), lies(&[(tr("Stickers"), "a2 a1")]));
        assert_eq!(look_for("love"), lies(&[(tr("Stickers"), "a2")]));
        assert!(look_for("nothing like it").is_empty());
    }

    #[test]
    fn without_packs_the_stickers_lie_by_the_name_of_theirs() {
        let accounts = both();
        let stickers = vec![sticker("z1", Some("z"), 0, &[]), sticker("own", None, 0, &[]), sticker("a1", Some("a"), 0, &[TELEGRAM])];
        let library = Library::new(stickers, None);
        // Whatever the grouping is that another service was told.
        for grouping in [StickerGrouping::Pack, StickerGrouping::Folder, StickerGrouping::All] {
            let sections = library.sections(&view(&Source::All, grouping, &accounts));
            assert_eq!(lie(&sections), lies(&[("A", "a1"), ("Z", "z1"), (tr("Loose stickers"), "own")]));
            assert!(sections.iter().all(|section| section.marks.is_empty() && section.folder.is_none()));
        }
        // And before anything is known there are grey places.
        let sections = Library::default().sections(&view(&Source::All, StickerGrouping::Pack, &accounts));
        assert_eq!((sections.len(), &sections[0].key), (1, &Key::Loading));
        assert_eq!(sections[0].parts[0].tiles.len(), UNTIL_KNOWN);
        assert!(sections[0].parts[0].lacking().is_empty());
    }

    #[test]
    fn imported_stickers_show_next_to_a_single_network() {
        let whatsapp = Source::Network(Protocol::Whatsapp);
        // One network linked: it is the only source and nobody picked it.
        let alone = [whatsapp.clone()];
        let opened = settle_source(None, false, &alone);
        assert_eq!(opened, Some(whatsapp.clone()));
        // Stickers are imported: there are sources to tell apart now, and
        // the panel moves to all of them instead of hiding the new ones.
        let with_own = [Source::All, whatsapp.clone(), Source::Own];
        assert_eq!(settle_source(opened.as_ref(), false, &with_own), Some(Source::All));
        // A source the user picked stays.
        assert_eq!(settle_source(Some(&whatsapp), true, &with_own), Some(whatsapp.clone()));
        assert_eq!(settle_source(Some(&Source::Own), true, &with_own), Some(Source::Own));
        // Until it is gone.
        assert_eq!(settle_source(Some(&Source::Own), true, &alone), Some(whatsapp));
        assert_eq!(settle_source(Some(&Source::All), true, &[]), None);
    }

    #[test]
    fn stickers_are_only_added_to_a_network_that_is_connected() {
        let account = |protocol, state| Account { state, ..account("a", protocol) };
        let accounts = [
            account(Protocol::Telegram, AccountState::Online),
            account(Protocol::Whatsapp, AccountState::Offline),
            account(Protocol::Whatsapp, AccountState::NeedsLogin),
            account(Protocol::Demo, AccountState::Error { message: "no route".into() }),
        ];
        assert!(reachable(&accounts, Protocol::Telegram));
        assert!(!reachable(&accounts, Protocol::Whatsapp));
        assert!(!reachable(&accounts, Protocol::Demo));
        assert!(!reachable(&accounts, Protocol::Matrix));
        // One connected account of several is enough.
        let both = [account(Protocol::Whatsapp, AccountState::Connecting), account(Protocol::Whatsapp, AccountState::Online)];
        assert!(reachable(&both, Protocol::Whatsapp));
        assert!(!reachable(&both[..1], Protocol::Whatsapp));
    }

    #[test]
    fn a_mark_says_how_a_pack_is_on_a_network_and_what_a_tap_does() {
        let of = |state, count, reason: Option<&str>| {
            let on = PackPresence { network: WHATSAPP, state, count, reason: reason.map(str::to_string), waiting: 0 };
            mark_of_pack(&pack("a", "installed", (4, 4), &[]), &on, "WhatsApp")
        };
        let seen = |state| {
            let mark = of(state, 4, None);
            (mark.look, mark.step)
        };
        assert_eq!(seen(PackState::Native), (Look::Full, Step::Ask(trf("Remove this pack from your {} account?", "WhatsApp"))));
        assert_eq!(seen(PackState::Copied), (Look::Ring, Step::TakeOff));
        assert_eq!(seen(PackState::Absent), (Look::Dim, Step::PutOn));
        assert_eq!(seen(PackState::Excluded), (Look::Out, Step::PutOn));
        assert_eq!(seen(PackState::Working), (Look::Busy, Step::Nothing));
        // Why it is not possible is told, and is in its name too.
        let refused = of(PackState::Refused, 0, Some("Only so many packs"));
        assert_eq!((refused.look, &refused.step), (Look::Refused, &Step::Tell("Only so many packs".into())));
        assert_eq!(refused.tip, format!("{}\nOnly so many packs", trf2("{} on {}: not possible", "A", "WhatsApp")));
        // Another tap leads to WhatsApp, which asks.
        let waits = PackPresence { network: WHATSAPP, state: PackState::Absent, count: 0, reason: None, waiting: 2 };
        let asked = StickerPack { on: vec![waits.clone()], ..pack("a", "installed", (4, 4), &[]) };
        let mark = mark_of_pack(&asked, &waits, "WhatsApp");
        assert_eq!((mark.look, mark.step), (Look::Half, Step::Approve("a".into())));
        assert_eq!(mark_of_folder("Mine", &[&asked], WHATSAPP, "WhatsApp").step, Step::Approve(String::new()));
        assert_eq!(Library::new(Vec::new(), Some((vec![asked], Vec::new()))).waiting(), 2);
        // Only some of its stickers are there.
        let whole = trf2("{} on {}: copy", "A", "WhatsApp");
        assert_eq!(of(PackState::Copied, 4, None).tip, whole);
        assert_eq!(of(PackState::Copied, 3, None).tip, format!("{whole}\n{}", trf2("{} of {} stickers", "3", "4")));
        assert_eq!(of(PackState::Excluded, 3, None).tip, trf2("{} on {}: taken out", "A", "WhatsApp"));
    }

    #[test]
    fn the_mark_of_a_folder_is_that_of_all_its_packs() {
        use PackState::*;
        let of = |states: &[PackState]| {
            let packs: Vec<StickerPack> = states.iter().map(|state| pack("a", "mine", (1, 1), &[(TELEGRAM, *state)])).collect();
            let mark = mark_of_folder("Mine", &packs.iter().collect::<Vec<_>>(), TELEGRAM, "Telegram");
            (mark.look, mark.step)
        };
        assert_eq!(of(&[Copied, Copied]), (Look::Full, Step::TakeOff));
        assert_eq!(of(&[Copied, Absent]), (Look::Half, Step::PutOn));
        assert_eq!(of(&[Native, Refused]), (Look::Half, Step::PutOn));
        assert_eq!(of(&[Absent, Excluded, Refused]), (Look::Dim, Step::PutOn));
        assert_eq!(of(&[Copied, Working]), (Look::Busy, Step::Nothing));
        // It asks once, about all of them, when one is of the account itself.
        assert_eq!(of(&[Native, Copied]), (Look::Full, Step::Ask(trf2("Remove {} packs from your {} account?", "2", "Telegram"))));
        assert_eq!(of(&[Native]), (Look::Full, Step::Ask(trf("Remove this pack from your {} account?", "Telegram"))));
    }

    #[test]
    fn marks_are_for_packs_that_can_be_on_another_network() {
        let marks = |library: &Library, grouping, accounts: &[Account]| -> usize {
            library.sections(&view(&Source::All, grouping, accounts)).iter().map(|section| section.marks.len()).sum()
        };
        let all = library();
        assert_eq!(marks(&all, StickerGrouping::Pack, &both()), 6);
        assert_eq!(marks(&all, StickerGrouping::Folder, &both()), 6);
        // Stale network marks must not offer an inactive WhatsApp route.
        let routed = [account("t", TELEGRAM), account("m", Protocol::Matrix)];
        assert_eq!(marks(&all, StickerGrouping::Pack, &routed), 3);
        // With one network there is nothing to choose.
        assert_eq!(marks(&all, StickerGrouping::Pack, &both()[..1]), 0);
        assert_eq!(marks(&all, StickerGrouping::Folder, &both()[..1]), 0);
        // Emoji stay on their own network.
        let emoji = StickerPack { kind: "emoji".into(), ..pack("e", "emoji", (0, 2), &[(TELEGRAM, PackState::Native)]) };
        let only = Library::new(Vec::new(), Some((vec![emoji], Vec::new())));
        assert_eq!(marks(&only, StickerGrouping::Pack, &both()) + marks(&only, StickerGrouping::Folder, &both()), 0);
        assert_eq!(only.sections(&view(&Source::All, StickerGrouping::Folder, &both()))[0].title, tr("Emoji"));
    }

    #[test]
    fn a_mark_asks_for_its_pack_or_its_folder() {
        let (library, accounts) = (library(), both());
        let asked = |grouping, key: Key| {
            let sections = library.sections(&view(&Source::All, grouping, &accounts));
            sections.iter().find(|section| section.key == key).unwrap().on_network(WHATSAPP, true)
        };
        let to = |pack: Option<&str>, folder: Option<&str>| {
            let (pack, folder) = (pack.map(str::to_string), folder.map(str::to_string));
            Some(Request::SetPackNetwork { pack, folder, network: WHATSAPP, present: true })
        };
        let same = |a: Option<Request>, b: Option<Request>| {
            assert_eq!(serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
        };
        same(asked(StickerGrouping::Pack, Key::Pack("b".into())), to(Some("b"), None));
        same(asked(StickerGrouping::Folder, Key::Folder("user:1".into())), to(None, Some("user:1")));
        same(asked(StickerGrouping::Pack, Key::Recent), None);
    }

    #[test]
    fn a_menu_offers_what_can_be_done_there() {
        let (library, accounts) = (library(), both());
        let sections = |grouping| library.sections(&view(&Source::All, grouping, &accounts));
        let by_pack = sections(StickerGrouping::Pack);
        assert_eq!(acts(&by_pack[2].about(None), true, false), [Act::Move, Act::SelectAll]);
        assert_eq!(acts(&by_pack[2].about(None), false, false), [Act::Move]);
        assert_eq!(by_pack[2].about(None).stickers, ["a1", "a2"]);
        assert_eq!(acts(&by_pack[2].about(None), true, true), [Act::Move, Act::SelectAll, Act::RenamePack]);
        // One that is not here has nothing to select.
        assert_eq!(acts(&by_pack[3].about(None), true, false), [Act::Move]);
        assert_eq!(acts(&by_pack[0].about(None), true, false), []);
        // A folder of the user, a fixed one, and a pack in each.
        let by_folder = sections(StickerGrouping::Folder);
        assert_eq!(acts(&by_folder[5].about(None), true, false), [Act::Rename, Act::DeleteFolder]);
        assert_eq!(acts(&by_folder[2].about(None), true, false), []);
        let inside = by_folder[5].about(by_folder[5].parts.first());
        assert_eq!((&inside.key, inside.folder.as_deref()), (&Key::Pack("a".into()), Some("user:1")));
        assert_eq!(acts(&inside, true, false), [Act::Move, Act::SelectAll]);
        assert_eq!(inside.title, "A");
        let named = About { has_alias: true, ..inside };
        assert_eq!(acts(&named, false, true), [Act::Move, Act::RenamePack, Act::RestorePack]);
        assert_eq!(by_folder[2].about(by_folder[2].parts.first()).folder.as_deref(), Some(""));
        // By name alone a pack cannot be moved.
        let named = Library::new(vec![sticker("z1", Some("z"), 0, &[])], None);
        let named = named.sections(&view(&Source::All, StickerGrouping::Pack, &accounts));
        assert_eq!(acts(&named[0].about(None), true, false), [Act::SelectAll]);
        assert_eq!(acts(&named[0].about(None), false, false), []);
    }

    #[test]
    fn a_pack_has_an_address_when_others_can_open_it() {
        let named = |origin, name: &str, kind: &str| {
            link_of(&StickerPack { origin, short_name: Some(name.into()), kind: kind.into(), ..StickerPack::default() })
        };
        assert_eq!(named(Some(TELEGRAM), "Cats", STICKERS).as_deref(), Some("https://t.me/addstickers/Cats"));
        assert_eq!(named(Some(TELEGRAM), "Cats", "emoji").as_deref(), Some("https://t.me/addemoji/Cats"));
        assert_eq!(named(Some(WHATSAPP), "https://example.org/p", STICKERS).as_deref(), Some("https://example.org/p"));
        assert_eq!(named(None, "cats", STICKERS), None);
        assert_eq!(named(Some(TELEGRAM), "", STICKERS), None);
    }

    #[test]
    fn packs_are_brought_once_they_come_near_and_two_at_a_time() {
        let place = |pack: &str, top: f64| Place { pack: pack.into(), top, bottom: top + 100.0 };
        let places = [place("above", 0.0), place("seen", 1000.0), place("next", 1300.0), place("below", 1700.0), place("far", 2200.0)];
        let mut bringing = Bringing::default();
        // A window 300 high, 1000 down: what is in sight comes first, and what
        // is more than a window away does not come.
        assert_eq!(bringing.next(&places, 1000.0, 300.0), ["seen", "next"]);
        assert_eq!(bringing.next(&places, 1500.0, 300.0), Vec::<String>::new());
        bringing.over("seen", None);
        assert_eq!(bringing.next(&places, 1500.0, 300.0), ["below"]);
        bringing.over("next", None);
        bringing.over("below", Some("No route".into()));
        // Each is asked for once, also one that failed, until the user wants it.
        assert_eq!(bringing.next(&places, 1500.0, 300.0), Vec::<String>::new());
        assert_eq!(bringing.failure("below").map(String::as_str), Some("No route"));
        bringing.again("below");
        assert_eq!(bringing.next(&places, 1500.0, 300.0), ["below"]);
        assert_eq!(bringing.failure("below"), None);
    }

    #[test]
    fn a_pack_that_grows_is_brought_again() {
        let mut bringing = Bringing::default();
        let place = [Place { pack: "b".into(), top: 0.0, bottom: 50.0 }];
        let with = |have| Library::new(Vec::new(), Some((vec![pack("b", "installed", (have, 3), &[])], Vec::new())));
        assert_eq!(bringing.next(&place, 0.0, 300.0), ["b"]);
        bringing.over("b", None);
        bringing.look_at(&with(2));
        assert_eq!(bringing.next(&place, 0.0, 300.0), Vec::<String>::new());
        bringing.look_at(&with(3));
        assert_eq!(bringing.next(&place, 0.0, 300.0), ["b"]);
    }

    #[test]
    fn the_sync_says_what_it_does() {
        let accounts = both();
        let pending = |counts: &[(Protocol, u32)]| counts.iter().map(|(network, count)| StickerSyncCount { network: *network, count: *count }).collect();
        let say = |status: StickerSyncStatus| sync_sentence(&status, &accounts);
        let missing: Vec<StickerSyncCount> = pending(&[(TELEGRAM, 6), (WHATSAPP, 1)]);
        let status = StickerSyncStatus { pending: missing.clone(), copied: 3, ..StickerSyncStatus::default() };
        let lacks = format!("{} · {}", trf2("{} is missing {} stickers", "Telegram", "6"), trf("{} is missing 1 sticker", "WhatsApp"));
        assert_eq!(say(status.clone()), lacks);
        // Copying everything, or only what the user asked for.
        assert_eq!(say(StickerSyncStatus { enabled: true, running: true, ..status.clone() }), trf("Copying… {} left", "7"));
        assert_eq!(say(StickerSyncStatus { asked: 2, running: true, ..status.clone() }), trf("Copying… {} left", "2"));
        // With the sync off, what it still ends is none of these.
        assert_eq!(say(StickerSyncStatus { running: true, ..status.clone() }), lacks);
        // Taking the copies back.
        assert_eq!(say(StickerSyncStatus { removing: true, running: true, ..status.clone() }), trf("Removing the copies… {} left", "3"));
        assert_eq!(say(StickerSyncStatus { removing: true, ..status.clone() }), tr("Some copies are still to be removed"));
        // One pack was taken off a network while the others are kept alike.
        let one = StickerSyncStatus { removing: true, running: true, enabled: true, copied: 3, ..StickerSyncStatus::default() };
        assert_eq!(say(one), tr("Some copies are still to be removed"));
        // Nothing going on.
        assert_eq!(say(StickerSyncStatus { enabled: true, ..StickerSyncStatus::default() }), tr("Up to date"));
        assert_eq!(say(StickerSyncStatus::default()), tr("Every network already has every sticker"));
        let failed = StickerSyncStatus { enabled: true, failed: 4, ..StickerSyncStatus::default() };
        assert_eq!(say(failed), format!("{} · {}", tr("Up to date"), trf("{} could not be copied", "4")));
    }

    #[test]
    fn copies_can_be_taken_back_while_there_are_any() {
        let can = |copied, running, removing| can_remove_copies(&StickerSyncStatus { copied, running, removing, ..StickerSyncStatus::default() });
        assert!(can(12, false, false));
        // One that was deleted waits for a network that is out of reach.
        assert!(can(12, false, true));
        // They are being taken back, or made.
        assert!(!can(12, true, true));
        assert!(!can(12, true, false));
        assert!(!can(0, false, false));
        assert!(!can(0, false, true));
    }

    #[test]
    fn progress_is_told_from_the_most_that_was_left() {
        let mut progress = Progress::default();
        let mut after = |left| {
            progress = progress.after(left);
            progress.fraction()
        };
        assert_eq!([after(0), after(8), after(6), after(2)], [None, Some(0.0), Some(0.25), Some(0.75)]);
        // There is more to do than before.
        assert_eq!([after(10), after(5)], [Some(0.0), Some(0.5)]);
        // It begins again from nothing.
        assert_eq!([after(0), after(4), after(1)], [None, Some(0.0), Some(0.75)]);
    }

    #[test]
    fn a_sticker_that_was_sent_looks_the_same() {
        let tile = |change: fn(&mut Sticker)| {
            let mut one = sticker("a1", Some("a"), 0, &[TELEGRAM]);
            change(&mut one);
            Tile::Sticker(Rc::new(one))
        };
        let before = tile(|_| {});
        assert!(before.looks_like(&tile(|one| one.last_used = 7)));
        assert!(!before.looks_like(&tile(|one| one.favorite = true)));
        assert!(!before.looks_like(&tile(|one| one.networks.push(WHATSAPP))));
        assert!(!before.looks_like(&Tile::Gap("a".into())));
        assert!(Tile::Gap("a".into()).looks_like(&Tile::Gap("a".into())));
    }
}
