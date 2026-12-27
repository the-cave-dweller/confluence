//! Packs of stickers: which folder of the panel each is in, how each is on
//! every network, and what that means for a sticker of it. All of it is worked
//! out from what the store holds; asking the accounts is `hub::packs`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use confluence_core::model::*;

use crate::store::{PackOn, Store, StoredPack};
use crate::stickers::{self, Linked};

/// The folders that are always the same, in their order. The interfaces name
/// them.
pub const FIXED: [&str; 10] =
    ["favourites", "recent", "installed", "mine", "premium", "archived", "emoji", "masks", "imported", "loose"];
const FAVOURITES: &str = "favourites";
const RECENT: &str = "recent";
/// Stickers without a pack, and packs that were only looked at.
pub const LOOSE: &str = "loose";
const IMPORTED: &str = "imported";
/// What the id of an imported pack begins with.
pub const LOCAL: &str = "local:";

/// Kinds of a pack. Only the first can be copied to another network.
pub const STICKERS: &str = "stickers";
pub const KEEPS_TO_ITS_OWN: &str = "Packs of emoji and masks can only be used on their own network";

/// The id of an imported pack, which no other has.
pub fn local_id(title: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        match c.is_alphanumeric() {
            true => slug.push(c),
            false if !slug.is_empty() && !slug.ends_with('-') => slug.push('-'),
            false => {}
        }
    }
    let slug: String = slug.chars().take(48).collect();
    let slug = Some(slug.trim_end_matches('-')).filter(|slug| !slug.is_empty()).unwrap_or("pack");
    let numbered = (2..).map(|n| format!("{LOCAL}{slug}-{n}"));
    std::iter::once(format!("{LOCAL}{slug}")).chain(numbered).find(|id| !is_taken(id)).unwrap_or_default()
}

/// What a network calls a pack of its own: the id without the name of the
/// network, which is the first part of it.
pub fn id_there(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, rest)| rest)
}

/// The folder a pack is in as long as the user puts it in no other.
pub fn own_folder(StoredPack { pack, gone, .. }: &StoredPack) -> &'static str {
    let kind = FIXED.iter().find(|id| **id == pack.kind && matches!(**id, "emoji" | "masks"));
    match kind {
        _ if *gone || pack.origin.is_none() => IMPORTED,
        _ if pack.folder == LOOSE => LOOSE,
        _ if pack.archived => "archived",
        _ if pack.owned => "mine",
        Some(kind) => kind,
        None if pack.folder == "premium" => "premium",
        None => "installed",
    }
}

/// Whether a sticker is to be on a network. What the user said of the sticker
/// comes first: that it is not to be there, then that it is (`filed`). Then what
/// they said of its pack, and then what holds for the whole library.
pub fn wanted_on(sticker: &Sticker, network: Protocol, filed: bool, pack: Option<bool>, all: bool) -> bool {
    !sticker.excluded.contains(&network) && (filed || pack.unwrap_or(all))
}

/// What is known of the packs at one moment, and of the accounts they are on.
#[derive(Default)]
pub struct Shelf {
    pub packs: Vec<StoredPack>,
    /// The stickers of each pack, in its order.
    members: HashMap<String, Vec<String>>,
    /// The packs of each sticker.
    of: HashMap<String, Vec<String>>,
    /// The accounts that told of each, and whether it is theirs.
    accounts: HashMap<String, Vec<(String, bool)>>,
    on: HashMap<(String, Protocol), PackOn>,
    filed: HashSet<(String, Protocol)>,
    /// How many stickers of each the user took out of the library.
    removed: HashMap<String, u32>,
    /// How many stickers of each cannot be had, though its network counts them.
    pub lacking: HashMap<String, u32>,
    linked: Vec<Linked>,
    /// The accounts that take a pack as one, those that are connected first.
    own: Vec<String>,
}

impl Shelf {
    pub fn read(store: &Store, linked: Vec<Linked>, own: Vec<String>) -> Result<Self> {
        let mut shelf = Shelf { packs: store.packs()?, filed: store.filed()?, removed: store.removed_members()?, linked, own, ..Shelf::default() };
        // Those of a network one behind the other, in the order it has them.
        shelf.packs.sort_by_key(|p| (p.pack.origin.is_none(), p.pack.origin.map(Protocol::as_str), p.pack.position));
        let known: HashSet<&str> = shelf.packs.iter().map(|p| p.pack.id.as_str()).collect();
        for member in store.members(None)?.into_iter().filter(|m| known.contains(m.pack.as_str())) {
            shelf.of.entry(member.sticker.clone()).or_default().push(member.pack.clone());
            shelf.members.entry(member.pack).or_default().push(member.sticker);
        }
        for (pack, account, has) in store.pack_accounts(None)? {
            shelf.accounts.entry(pack).or_default().push((account, has));
        }
        shelf.on = store.packs_on(None)?.into_iter().map(|on| ((on.pack.clone(), on.network), on)).collect();
        Ok(shelf)
    }

    pub fn pack(&self, id: &str) -> Option<&StoredPack> {
        self.packs.iter().find(|p| p.pack.id == id)
    }

    pub fn members(&self, pack: &str) -> &[String] {
        self.members.get(pack).map_or(&[], Vec::as_slice)
    }

    /// How a pack is on a network, as it is written down.
    pub fn on(&self, pack: &str, network: Protocol) -> PackOn {
        self.on.get(&(pack.to_string(), network)).cloned().unwrap_or_else(|| PackOn::new(pack, network))
    }

    /// Everything that is written down of that, the oldest wish first.
    pub fn all_on(&self) -> Vec<&PackOn> {
        let mut all: Vec<&PackOn> = self.on.values().collect();
        all.sort_by_key(|on| on.turn);
        all
    }

    fn network_of(&self, account: &str) -> Option<Protocol> {
        self.linked.iter().find(|(id, _)| id == account).map(|(_, network)| *network)
    }

    /// The accounts of a network that have a pack as one of theirs.
    pub fn holders(&self, pack: &str, network: Protocol) -> Vec<String> {
        let told = self.accounts.get(pack).into_iter().flatten();
        told.filter(|(id, has)| *has && self.network_of(id) == Some(network)).map(|(id, _)| id.clone()).collect()
    }

    /// The accounts that know a pack, first those that have it.
    pub fn tellers(&self, pack: &str) -> Vec<String> {
        let mut told = self.accounts.get(pack).cloned().unwrap_or_default();
        told.sort_by_key(|(_, has)| !has);
        told.into_iter().map(|(id, _)| id).collect()
    }

    /// Whether a pack is a network's own, so that it is installed there and not
    /// copied.
    pub fn is_home(&self, pack: &StoredPack, network: Protocol) -> bool {
        let told = self.accounts.get(&pack.pack.id).into_iter().flatten();
        pack.pack.origin == Some(network) || told.map(|(id, _)| self.network_of(id)).any(|of| of == Some(network))
    }

    /// The account of a network that takes this pack as one; none if its
    /// stickers go there one by one.
    pub fn taker(&self, on: &PackOn) -> Option<String> {
        let is_one = |id: &&String| self.network_of(id) == Some(on.network);
        // The one that has it keeps it, whatever it can do now.
        let known = on.account.iter().find(|id| is_one(id) && !on.remote.is_empty());
        // What was begun one by one goes on like that.
        let begun = on.state == PackState::Copied && on.remote.is_empty();
        known.or_else(|| self.own.iter().filter(|_| !begun).find(is_one)).cloned()
    }

    /// The account of a network that has a sticker in a copy of its pack, or is
    /// about to.
    pub fn covering(&self, sticker: &Sticker, network: Protocol) -> Option<String> {
        if sticker.excluded.contains(&network) {
            return None;
        }
        self.of.get(&sticker.id)?.iter().filter_map(|pack| self.on.get(&(pack.clone(), network))).find_map(|on| {
            let is_coming = on.state == PackState::Working && on.wanted == Some(true) && !self.is_home(self.pack(&on.pack)?, network);
            if on.remote.is_empty() && !is_coming { None } else { self.taker(on) }
        })
    }

    /// The same of one that has it already.
    fn covered(&self, sticker: &Sticker, network: Protocol) -> Option<String> {
        if sticker.excluded.contains(&network) {
            return None;
        }
        let on = self.of.get(&sticker.id)?.iter().filter_map(|pack| self.on.get(&(pack.clone(), network)));
        on.filter(|on| !on.remote.is_empty()).find_map(|on| on.account.clone())
    }

    /// What the packs of a sticker say of its being on a network as a copy of
    /// its own. In several, it is there when one of them is.
    pub fn says(&self, sticker: &str, network: Protocol) -> Option<bool> {
        self.says_without(None, sticker, network)
    }

    /// The same without one of them.
    fn says_without(&self, but: Option<&str>, sticker: &str, network: Protocol) -> Option<bool> {
        let packs = self.of.get(sticker).into_iter().flatten().filter(|id| Some(id.as_str()) != but);
        let says = |id: &String| {
            let pack = self.pack(id)?;
            let on = self.on(id, network);
            if self.is_home(pack, network) {
                // Taken off its own network, it does not come back in parts.
                return self.holders(id, network).is_empty().then_some(false);
            }
            match on.wanted {
                Some(true) if on.state == PackState::Refused || self.taker(&on).is_some() => None,
                wanted => wanted,
            }
        };
        packs.filter_map(says).reduce(|a, b| a || b)
    }

    pub fn is_filed(&self, sticker: &str, network: Protocol) -> bool {
        self.filed.contains(&(sticker.to_string(), network))
    }

    /// Whether a sticker is to be on a network as a copy of its own, `all` being
    /// what holds for the library.
    pub fn wants(&self, sticker: &Sticker, network: Protocol, all: bool) -> bool {
        wanted_on(sticker, network, self.is_filed(&sticker.id, network), self.says(&sticker.id, network), all)
    }

    /// Whether a sticker is still to be copied to an account.
    pub fn lacks(&self, sticker: &Sticker, account: &Linked, all: bool) -> bool {
        stickers::lacks(sticker, account, &self.linked)
            && self.covering(sticker, account.1).as_ref() != Some(&account.0)
            && self.wants(sticker, account.1, all)
    }

    /// Whether a sticker is on a network, in whatever way.
    pub fn is_there(&self, sticker: &Sticker, network: Protocol) -> bool {
        !stickers::holders(sticker, network, &self.linked).is_empty() || self.covered(sticker, network).is_some()
    }

    /// The copies of a pack's stickers that go with it when it is taken off a
    /// network: not those the user put there, nor those another pack wants. The
    /// sticker and the account of each.
    pub fn copies<'a>(&self, pack: &str, network: Protocol, here: &'a HashMap<String, Sticker>) -> Vec<(&'a Sticker, String)> {
        let stickers = self.members(pack).iter().filter_map(|id| here.get(id));
        let goes = stickers.filter(|s| !self.is_filed(&s.id, network) && self.says_without(Some(pack), &s.id, network) != Some(true));
        goes.flat_map(|s| stickers::copied_to(s, network, &self.linked).into_iter().map(move |account| (s, account))).collect()
    }

    /// The stickers of a pack that are here, in its order.
    pub fn here<'a>(&self, pack: &str, all: &'a HashMap<String, Sticker>) -> Vec<&'a Sticker> {
        self.members(pack).iter().filter_map(|id| all.get(id)).filter(|s| Path::new(&s.path).is_file()).collect()
    }

    /// How many stickers a pack has for the user, `have` of them being here.
    pub fn count(&self, pack: &StoredPack, have: u32) -> u32 {
        let of = |known: &HashMap<String, u32>| known.get(&pack.pack.id).copied().unwrap_or(0);
        let count = if pack.pack.origin.is_none() { self.members(&pack.pack.id).len() as u32 } else { pack.pack.count };
        count.saturating_sub(of(&self.removed)).saturating_sub(of(&self.lacking)).max(have)
    }

    /// Whether nothing of a pack is to be brought, `have` of its stickers being
    /// here. An imported one comes from nowhere.
    pub fn is_all(&self, pack: &StoredPack, have: u32) -> bool {
        pack.pack.origin.is_none() || have >= self.count(pack, have)
    }

    /// The next sticker to be copied by itself because the user put its pack on
    /// a network, and the account among these that gets it.
    pub fn next_copy(&self, all: &[Sticker], to: &[Linked], can: impl Fn(&Sticker, &str) -> bool) -> Option<(Sticker, Linked)> {
        let wanted = self.all_on().into_iter().filter(|on| on.wanted == Some(true) && to.iter().any(|(_, n)| *n == on.network));
        let mut wanted = wanted.peekable();
        wanted.peek()?;
        let all: HashMap<&str, &Sticker> = all.iter().map(|s| (s.id.as_str(), s)).collect();
        wanted.find_map(|on| {
            let is_next = |s: &Sticker, account: &Linked| {
                account.1 == on.network && self.says(&s.id, on.network) == Some(true) && self.lacks(s, account, false) && can(s, &account.0)
            };
            let here = self.members(&on.pack).iter().filter_map(|id| all.get(id.as_str())).filter(|s| Path::new(&s.path).is_file());
            here.into_iter().find_map(|s| Some(((*s).clone(), to.iter().find(|account| is_next(s, account))?.clone())))
        })
    }

    /// How a pack is on a network, `here` being its stickers that are here and
    /// `count` how many it has.
    fn presence(&self, pack: &StoredPack, network: Protocol, here: &[&Sticker], count: u32) -> PackPresence {
        let on = self.on(&pack.pack.id, network);
        let there = here.iter().filter(|s| self.is_there(s, network)).count() as u32;
        let at = |state, count, reason| PackPresence { network, state, count, reason, waiting: 0 };
        if on.state == PackState::Working {
            return at(PackState::Working, there, None);
        }
        if self.is_home(pack, network) {
            return match on.state {
                _ if !self.holders(&pack.pack.id, network).is_empty() => at(PackState::Native, count, on.reason),
                PackState::Refused => at(PackState::Refused, there, on.reason),
                _ if on.wanted == Some(false) => at(PackState::Excluded, there, None),
                _ => at(PackState::Absent, there, None),
            };
        }
        if pack.pack.kind != STICKERS {
            return at(PackState::Refused, 0, Some(KEEPS_TO_ITS_OWN.to_string()));
        }
        if !on.remote.is_empty() {
            return at(PackState::Copied, on.count, on.reason);
        }
        if on.wanted == Some(false) {
            // What could not be taken off is there.
            let is_left = on.state == PackState::Copied && there > 0;
            return if is_left { at(PackState::Copied, there, on.reason) } else { at(PackState::Excluded, there, None) };
        }
        // Also when the sticker sync brought it there, or the user did, one by
        // one.
        let is_whole = there > 0 && there as usize == here.len();
        if is_whole || (there > 0 && on.wanted == Some(true)) {
            // The rest came since then: there is nothing to give a reason for.
            return at(PackState::Copied, there, on.reason.filter(|_| there < count));
        }
        if on.state == PackState::Refused { at(PackState::Refused, there, on.reason) } else { at(PackState::Absent, there, None) }
    }

    /// A pack as the interfaces see it.
    pub fn seen(&self, pack: &StoredPack, all: &HashMap<String, Sticker>) -> StickerPack {
        let here = self.here(&pack.pack.id, all);
        let have = here.len() as u32;
        let count = self.count(pack, have);
        let mut on: Vec<PackPresence> = Vec::new();
        for (_, network) in &self.linked {
            if !on.iter().any(|known| known.network == *network) {
                on.push(self.presence(pack, *network, &here, count));
            }
        }
        let cover = pack.pack.icon.clone().filter(|icon| Path::new(icon).is_file());
        StickerPack {
            folder: pack.folder.clone().unwrap_or_else(|| own_folder(pack).to_string()),
            count,
            have,
            icon: cover.or_else(|| here.first().map(|s| s.path.clone())),
            animated: pack.pack.animated || here.iter().any(|s| s.animated),
            on,
            ..pack.pack.clone()
        }
    }

    /// The folders of the panel, `packs` being what is in them and `user` those
    /// the user made. One that is always the same is only there while something
    /// is in it.
    pub fn folders(&self, packs: &[StickerPack], all: &HashMap<String, Sticker>, user: Vec<(String, String)>) -> Vec<StickerFolder> {
        let is_in_use = |id: &str| {
            packs.iter().any(|p| p.folder == id)
                || match id {
                    FAVOURITES => all.values().any(|s| s.favorite),
                    RECENT => all.values().any(|s| s.last_used > 0),
                    LOOSE => all.values().any(|s| s.pack_id.is_none()),
                    _ => false,
                }
        };
        let fixed = (0..).zip(FIXED).filter(|(_, id)| is_in_use(id));
        let fixed = fixed.map(|(position, id)| StickerFolder { id: id.to_string(), name: None, position, fixed: true });
        let user = (FIXED.len() as u32..).zip(user);
        let user = user.map(|(position, (id, name))| StickerFolder { id, name: Some(name), position, fixed: false });
        fixed.chain(user).collect()
    }

    /// A sticker as the interfaces see it: also on the networks that have it in
    /// a copy of its pack.
    pub fn seen_sticker(&self, sticker: &mut Sticker) {
        let mut networks: Vec<Protocol> = Vec::new();
        networks.extend(self.of.get(&sticker.id).into_iter().flatten().flat_map(|pack| self.networks_with(pack)));
        for network in networks {
            if let Some(account) = self.covered(sticker, network) {
                stickers::hold(sticker, network, &[account], true, &self.linked);
            }
        }
    }

    /// The networks that have a copy of a pack as one.
    fn networks_with(&self, pack: &str) -> Vec<Protocol> {
        self.on.values().filter(|on| on.pack == pack && !on.remote.is_empty()).map(|on| on.network).collect()
    }

    /// The packs of a sticker that a network has as one, or is about to.
    pub fn packs_there(&self, sticker: &str, network: Protocol) -> Vec<PackOn> {
        let packs = self.of.get(sticker).into_iter().flatten();
        packs.filter_map(|pack| self.on.get(&(pack.clone(), network))).filter(|on| !on.remote.is_empty()).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(excluded: &[Protocol]) -> Sticker {
        let mut sticker: Sticker = serde_json::from_str(r#"{"id":"s","path":"/s.webp"}"#).unwrap();
        sticker.excluded = excluded.to_vec();
        sticker
    }

    #[test]
    fn fixed_folders_are_worked_out() {
        let telegram = StickerPack { origin: Some(Protocol::Telegram), folder: "installed".into(), kind: STICKERS.into(), ..Default::default() };
        let of = |pack: StickerPack| own_folder(&StoredPack { pack, ..Default::default() });
        assert_eq!(of(telegram.clone()), "installed");
        assert_eq!(of(StickerPack { folder: "premium".into(), ..telegram.clone() }), "premium");
        assert_eq!(of(StickerPack { owned: true, ..telegram.clone() }), "mine");
        assert_eq!(of(StickerPack { owned: true, archived: true, ..telegram.clone() }), "archived");
        assert_eq!(of(StickerPack { kind: "emoji".into(), ..telegram.clone() }), "emoji");
        assert_eq!(of(StickerPack { kind: "masks".into(), ..telegram.clone() }), "masks");
        assert_eq!(of(StickerPack { kind: "emoji".into(), owned: true, ..telegram.clone() }), "mine");
        assert_eq!(of(StickerPack { folder: "loose".into(), ..telegram.clone() }), "loose");
        assert_eq!(of(StickerPack { origin: None, ..telegram.clone() }), "imported");
        // One that no account has any more is only here.
        assert_eq!(own_folder(&StoredPack { pack: telegram.clone(), gone: true, folder: None }), "imported");
        // Whatever else a network calls a folder, or a kind.
        assert_eq!(of(StickerPack { folder: "favourites".into(), kind: "new".into(), ..telegram }), "installed");
    }

    #[test]
    fn wanted_on_a_network() {
        let network = Protocol::Whatsapp;
        // Taken out, put there by hand, its pack, everything: is it there?
        let cases = [
            (false, false, None, false, false),
            (false, false, None, true, true),
            (false, false, Some(true), false, true),
            (false, false, Some(false), true, false),
            (false, true, None, false, true),
            (false, true, Some(false), true, true),
            (true, false, Some(true), true, false),
            (true, true, Some(true), true, false),
        ];
        for (out, filed, pack, all, there) in cases {
            let sticker = sticker(if out { &[Protocol::Whatsapp] } else { &[Protocol::Telegram] });
            assert_eq!(wanted_on(&sticker, network, filed, pack, all), there, "{out} {filed} {pack:?} {all}");
        }
    }

    #[test]
    fn imported_packs_have_an_id_of_their_own() {
        let free = |_: &str| false;
        assert_eq!(local_id("Día de  Campo!", free), "local:día-de-campo");
        assert_eq!(local_id("  ¡¿?! ", free), "local:pack");
        assert_eq!(local_id("Кошки 2", free), "local:кошки-2");
        assert_eq!(local_id("a", |id| ["local:a", "local:a-2"].contains(&id)), "local:a-3");
        assert_eq!(local_id(&"long ".repeat(40), free).chars().count(), LOCAL.len() + 48);
    }

    #[test]
    fn a_network_knows_its_packs_without_its_name() {
        assert_eq!(id_there("telegram:123"), "123");
        // Only the first part is that.
        assert_eq!(id_there("matrix:url:https://example.org/cats"), "url:https://example.org/cats");
        assert_eq!((id_there("matrix:!room:example.org/cats"), id_there("")), ("!room:example.org/cats", ""));
    }

    #[test]
    fn a_sticker_in_several_packs_is_there_when_one_of_them_is() {
        let network = Protocol::Whatsapp;
        let store = Store::in_memory();
        for id in ["local:a", "local:b"] {
            let pack = StickerPack { id: id.into(), kind: STICKERS.into(), ..Default::default() };
            store.save_pack(&StoredPack { pack, ..Default::default() }).unwrap();
            store.put_in_pack(id, "s", 0).unwrap();
        }
        let says = |wanted: [Option<bool>; 2]| {
            for (id, wanted) in ["local:a", "local:b"].into_iter().zip(wanted) {
                store.save_pack_on(&PackOn { wanted, state: PackState::Copied, ..PackOn::new(id, network) }).unwrap();
            }
            Shelf::read(&store, vec![("whatsapp-1".into(), network)], Vec::new()).unwrap().says("s", network)
        };
        assert_eq!(says([None, None]), None);
        assert_eq!(says([None, Some(false)]), Some(false));
        assert_eq!(says([Some(true), Some(false)]), Some(true));
        // Nothing is kept of what nobody wants or has.
        store.save_pack_on(&PackOn { count: 3, turn: 7, ..PackOn::new("local:a", network) }).unwrap();
        assert_eq!(store.packs_on(None).unwrap().len(), 1);
    }
}
