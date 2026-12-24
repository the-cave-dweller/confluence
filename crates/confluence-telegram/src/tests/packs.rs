//! Sticker packs: the lists of the account, one that somebody opens, and the
//! copies of those of other networks.

use confluence_core::backend::{Backend, Refused, RetryAfter};
use tl::enums::messages as said;
use tl::functions::{messages as api, stickers as sets, upload};

use anyhow::Result;

use super::acting::served;
use super::*;
use crate::backend::Telegram;
use crate::ids::ChatRef;
use crate::link::Link;
use crate::link::tests::{is_a, rpc, scripted};
use crate::packs::{self, List, Which};
use crate::stickers::{Download, Errand};
use crate::store::{OwnPack, Pack, pack_bit};
use crate::{emoji, mirror, outgoing, words};

type Asked = grammers_client::InvocationError;

fn read<R: Deserializable>(request: &[u8]) -> R {
    R::from_bytes(&request[4..]).unwrap()
}

fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
    result.unwrap_err().downcast_ref::<Refused>().expect("a refusal").0.clone()
}

// A made-up server

/// The header of a set, whose permit is its number and one.
fn header(id: i64, title: &str) -> tl::types::StickerSet {
    let tl::enums::StickerSet::Set(set) = sticker_set(id, title, false);
    set
}

fn headers(ids: &[i64]) -> Vec<tl::enums::StickerSet> {
    ids.iter().map(|id| header(*id, &format!("Pack {id}")).into()).collect()
}

/// A sticker of a set.
fn member(id: i64, set: i64) -> tl::types::Document {
    let mut d = sticker_doc(id, "image/webp");
    for attribute in &mut d.attributes {
        if let tl::enums::DocumentAttribute::Sticker(s) = attribute {
            s.stickerset = tl::types::InputStickerSetId { id: set, access_hash: set + 1 }.into();
        }
    }
    d
}

/// A set with these stickers in it.
fn contents(set: tl::types::StickerSet, docs: &[i64]) -> tl::types::messages::StickerSet {
    let documents = docs.iter().map(|doc| member(*doc, set.id).into()).collect();
    let set = tl::types::StickerSet { count: docs.len() as i32, ..set };
    tl::types::messages::StickerSet { set: set.into(), packs: Vec::new(), keywords: Vec::new(), documents }
}

fn info(set: &tl::types::messages::StickerSet) -> &tl::types::StickerSet {
    let tl::enums::StickerSet::Set(info) = &set.set;
    info
}

fn docs(set: &tl::types::messages::StickerSet) -> Vec<i64> {
    set.documents.iter().map(tl::enums::Document::id).collect()
}

/// What the server has of sticker sets, which is all it knows about.
#[derive(Default)]
struct Sets {
    sets: Vec<tl::types::messages::StickerSet>,
    /// Files that came up, and sets that were made.
    uploads: i64,
    made: i64,
}

impl Sets {
    fn find(&mut self, set: &tl::enums::InputStickerSet) -> Result<usize, Asked> {
        let is_it = |s: &tl::types::messages::StickerSet| match set {
            tl::enums::InputStickerSet::Id(asked) => info(s).id == asked.id && info(s).access_hash == asked.access_hash,
            tl::enums::InputStickerSet::ShortName(asked) => info(s).short_name == asked.short_name,
            _ => false,
        };
        self.sets.iter().position(is_it).ok_or_else(|| rpc(400, "STICKERSET_INVALID"))
    }

    /// The set that a document is in, and its place there.
    fn place(&self, doc: &tl::enums::InputDocument) -> (usize, usize) {
        let tl::enums::InputDocument::Document(doc) = doc else { panic!("no document") };
        let at = |s: &tl::types::messages::StickerSet| docs(s).iter().position(|id| *id == doc.id);
        self.sets.iter().enumerate().find_map(|(i, s)| Some((i, at(s)?))).expect("in no set")
    }

    fn put(&mut self, set: usize, item: &tl::enums::InputStickerSetItem) {
        let tl::enums::InputStickerSetItem::Item(item) = item;
        let tl::enums::InputDocument::Document(doc) = &item.document else { panic!("no document") };
        self.describe(set, doc.id, item.keywords.as_deref());
        let set = &mut self.sets[set];
        let new = member(doc.id, info(set).id);
        set.documents.push(new.into());
    }

    fn describe(&mut self, set: usize, document_id: i64, words: Option<&str>) {
        let known = &mut self.sets[set].keywords;
        known.retain(|tl::enums::StickerKeyword::Keyword(k)| k.document_id != document_id);
        let keyword: Vec<String> = words.iter().flat_map(|w| w.split(',')).map(str::to_string).collect();
        known.push(tl::types::StickerKeyword { document_id, keyword }.into());
    }

    fn told(&mut self, set: usize) -> Result<Vec<u8>, Asked> {
        let set = &mut self.sets[set];
        let count = set.documents.len() as i32;
        let tl::enums::StickerSet::Set(info) = &mut set.set;
        info.count = count;
        Ok(said::StickerSet::Set(set.clone()).to_bytes())
    }

    fn answer(&mut self, request: &[u8]) -> Result<Vec<u8>, Asked> {
        if is_a::<upload::SaveFilePart>(request) {
            Ok(true.to_bytes())
        } else if is_a::<api::UploadMedia>(request) {
            self.uploads += 1;
            Ok(document_media(member(1000 + self.uploads, 0)).to_bytes())
        } else if is_a::<sets::CreateStickerSet>(request) {
            let asked = read::<sets::CreateStickerSet>(request);
            assert!(asked.software.is_none() && !asked.masks && !asked.emojis);
            self.made += 1;
            let set = header(500 + self.made, &asked.title);
            let set = tl::types::StickerSet { creator: true, short_name: asked.short_name, ..set };
            self.sets.insert(0, contents(set, &[]));
            asked.stickers.iter().for_each(|item| self.put(0, item));
            self.told(0)
        } else if is_a::<sets::AddStickerToSet>(request) {
            let asked = read::<sets::AddStickerToSet>(request);
            let set = self.find(&asked.stickerset)?;
            self.put(set, &asked.sticker);
            self.told(set)
        } else if is_a::<sets::RemoveStickerFromSet>(request) {
            let (set, place) = self.place(&read::<sets::RemoveStickerFromSet>(request).sticker);
            self.sets[set].documents.remove(place);
            self.told(set)
        } else if is_a::<sets::ChangeStickerPosition>(request) {
            let asked = read::<sets::ChangeStickerPosition>(request);
            let (set, place) = self.place(&asked.sticker);
            let moved = self.sets[set].documents.remove(place);
            self.sets[set].documents.insert(asked.position as usize, moved);
            self.told(set)
        } else if is_a::<sets::ChangeSticker>(request) {
            let asked = read::<sets::ChangeSticker>(request);
            let (set, place) = self.place(&asked.sticker);
            self.describe(set, docs(&self.sets[set])[place], asked.keywords.as_deref());
            self.told(set)
        } else if is_a::<sets::RenameStickerSet>(request) {
            let asked = read::<sets::RenameStickerSet>(request);
            let set = self.find(&asked.stickerset)?;
            let tl::enums::StickerSet::Set(info) = &mut self.sets[set].set;
            info.title = asked.title;
            self.told(set)
        } else if is_a::<sets::DeleteStickerSet>(request) {
            let set = self.find(&read::<sets::DeleteStickerSet>(request).stickerset)?;
            self.sets.remove(set);
            Ok(true.to_bytes())
        } else if is_a::<api::GetStickerSet>(request) {
            let set = self.find(&read::<api::GetStickerSet>(request).stickerset)?;
            self.told(set)
        } else if is_a::<api::InstallStickerSet>(request) {
            self.find(&read::<api::InstallStickerSet>(request).stickerset)?;
            Ok(said::StickerSetInstallResult::Success.to_bytes())
        } else if is_a::<api::GetAllStickers>(request) {
            let sets = self.sets.iter().map(|s| s.set.clone()).collect();
            Ok(said::AllStickers::Stickers(tl::types::messages::AllStickers { hash: 5, sets }).to_bytes())
        } else if is_a::<api::GetEmojiStickers>(request) || is_a::<api::GetMaskStickers>(request) {
            Ok(said::AllStickers::NotModified.to_bytes())
        } else if is_a::<api::GetMyStickers>(request) {
            Ok(said::MyStickers::Stickers(tl::types::messages::MyStickers { count: 0, sets: Vec::new() }).to_bytes())
        } else if is_a::<api::GetArchivedStickers>(request) {
            Ok(archived(Vec::new()))
        } else if is_a::<api::GetRecentStickers>(request) {
            Ok(said::RecentStickers::NotModified.to_bytes())
        } else if is_a::<upload::GetFile>(request) {
            Ok(file_of(request))
        } else if is_a::<api::UninstallStickerSet>(request)
            || is_a::<api::ToggleStickerSets>(request)
            || is_a::<api::ReorderStickerSets>(request)
            || is_a::<api::SaveRecentSticker>(request)
            || is_a::<api::ClearRecentStickers>(request)
        {
            Ok(true.to_bytes())
        } else {
            Err(rpc(400, "METHOD_INVALID"))
        }
    }
}

fn archived(sets: Vec<tl::enums::StickerSetCovered>) -> Vec<u8> {
    let count = sets.len() as i32;
    said::ArchivedStickers::Stickers(tl::types::messages::ArchivedStickers { count, sets }).to_bytes()
}

/// The document whose file is asked for.
fn wanted(request: &[u8]) -> Option<i64> {
    match is_a::<upload::GetFile>(request).then(|| read::<upload::GetFile>(request).location)? {
        tl::enums::InputFileLocation::InputDocumentFileLocation(at) => Some(at.id),
        _ => None,
    }
}

/// A picture that no other document has.
fn file_of(request: &[u8]) -> Vec<u8> {
    let bytes = webp(wanted(request).unwrap_or(1) as u32, 2);
    let r#type = tl::enums::storage::FileType::FileWebp;
    tl::enums::upload::File::File(tl::types::upload::File { r#type, mtime: 0, bytes }).to_bytes()
}

/// A connection to a server with these sets, which refuses some things.
fn serving(sets: &Arc<Mutex<Sets>>, refuse: impl Fn(&[u8]) -> Option<Asked> + Send + Sync + 'static) -> Arc<Link> {
    let sets = sets.clone();
    Arc::new(scripted(move |_, request| match refuse(request) {
        Some(e) => Err(e),
        None => lock(&sets).answer(request),
    }))
}

fn server(sets: Vec<tl::types::messages::StickerSet>) -> Arc<Mutex<Sets>> {
    Arc::new(Mutex::new(Sets { sets, ..Sets::default() }))
}

fn willing(_: &[u8]) -> Option<Asked> {
    None
}

/// What was asked since the last look, in short. Parts of files are left out.
fn asked(link: &Link) -> Vec<&'static str> {
    let short = |r: &Vec<u8>| {
        Some(match r {
            _ if is_a::<upload::SaveFilePart>(r) => return None,
            _ if is_a::<api::UploadMedia>(r) => "upload",
            _ if is_a::<upload::GetFile>(r) => "file",
            _ if is_a::<api::GetStickerSet>(r) => "read",
            _ if is_a::<api::GetAllStickers>(r) => "list",
            _ if is_a::<api::InstallStickerSet>(r) => "install",
            _ if is_a::<api::UninstallStickerSet>(r) => "uninstall",
            _ if is_a::<api::ToggleStickerSets>(r) => "toggle",
            _ if is_a::<api::ReorderStickerSets>(r) => "reorder",
            _ if is_a::<sets::CreateStickerSet>(r) => "create",
            _ if is_a::<sets::AddStickerToSet>(r) => "add",
            _ if is_a::<sets::RemoveStickerFromSet>(r) => "remove",
            _ if is_a::<sets::DeleteStickerSet>(r) => "delete",
            _ if is_a::<sets::RenameStickerSet>(r) => "rename",
            _ if is_a::<sets::ChangeStickerPosition>(r) => "move",
            _ if is_a::<sets::ChangeSticker>(r) => "describe",
            _ if is_a::<api::ClearRecentStickers>(r) => "clear",
            _ => "other",
        })
    };
    link.asked().iter().filter_map(short).collect()
}

/// Has all the lists of packs count as read at that time.
fn lists_read_at(shared: &Shared, at: Timestamp) {
    let kinds = ["packs_at", "emoji_packs_at", "mask_packs_at"];
    let asked = ["packs_asked", "own_packs_asked", "archived_packs_asked", "emoji_packs_asked", "mask_packs_asked"];
    for row in kinds.iter().chain(&asked) {
        shared.store.set_number(row, at).unwrap();
    }
}

/// Waits until this holds, for as long as that may take.
async fn until(what: impl Fn() -> bool) {
    let holds = async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), holds).await.expect("it never came");
}

/// How long the service is told to wait.
fn pause(result: Result<()>) -> Duration {
    result.unwrap_err().downcast_ref::<RetryAfter>().expect("a pause").0
}

impl Bench {
    /// The library was told this since the last look.
    fn library(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.host.library))
    }

    /// What was told last about a pack.
    fn pack(&self, id: i64) -> StickerPack {
        let name = packs::name(id);
        lock(&self.host.packs).iter().rev().find(|p| p.id == name).cloned().expect("never told")
    }

    fn list(&self, ids: &[i64]) {
        self.shared.on_packs(PackKind::Stickers, &headers(ids));
    }

    /// The packs of a kind that the account has, in its order.
    fn order(&self, kind: PackKind) -> Vec<i64> {
        let packs = self.shared.store.packs().unwrap();
        packs.iter().filter(|p| p.kind == kind && p.installed.is_some()).map(|p| p.id).collect()
    }

    fn queued(&mut self) -> Vec<stickers::Errand> {
        std::iter::from_fn(|| self.stickers.try_recv().ok()).collect()
    }

    /// Has the work on stickers done with this connection, for as long as the
    /// test runs. The lists of packs count as read.
    fn work(&mut self, link: &Arc<Link>) {
        lists_read_at(&self.shared, now_ms());
        self.shared.set_link(Some(link.clone()));
        let todo = std::mem::replace(&mut self.stickers, mpsc::unbounded_channel().1);
        tokio::spawn(stickers::run(self.shared.clone(), todo));
    }

    /// A sticker of the library, made up from a number.
    fn sticker(&self, n: u32) -> Sticker {
        let path = self.host.dir.join(format!("library-{n}.webp"));
        let bytes = webp(n, 1);
        std::fs::write(&path, &bytes).unwrap();
        let id = stickers::file_hash(&bytes);
        let keywords = vec!["cat".to_string(), "😺".into()];
        let sticker = serde_json::json!({ "id": id, "path": path, "keywords": keywords });
        serde_json::from_value(sticker).unwrap()
    }

    fn stickers(&self, numbers: impl IntoIterator<Item = u32>) -> Vec<Sticker> {
        numbers.into_iter().map(|n| self.sticker(n)).collect()
    }
}

// The record of a pack

#[tokio::test]
async fn a_pack_keeps_its_place_name_and_flags() {
    let b = bench("pack-record");
    let cats = tl::types::StickerSet {
        short_name: "cats".into(),
        count: 7,
        official: true,
        installed_date: Some(1_700_000_000),
        thumb_document_id: Some(70),
        ..header(1, "Cats")
    };
    b.shared.on_packs(PackKind::Stickers, &[header(2, "Dogs").into(), cats.clone().into()]);
    let known = b.shared.store.pack(1).unwrap().unwrap();
    let expected = Pack {
        id: 1,
        access_hash: 2,
        title: "Cats".into(),
        version: 1,
        short_name: Some("cats".into()),
        kind: PackKind::Stickers,
        position: 1,
        count: 7,
        flags: pack_bit::OFFICIAL,
        installed: Some(1_700_000_000),
        thumb: Some(70),
        ..Pack::default()
    };
    assert_eq!(known, expected);
    let told = b.pack(1);
    let names = (told.title.as_str(), told.short_name.as_deref(), told.folder.as_str());
    assert_eq!(names, ("Cats", Some("cats"), "installed"));
    assert_eq!((told.position, told.count, told.have, told.kind.as_str()), (1, 7, 0, "stickers"));
    assert!(told.origin == Some(Protocol::Telegram) && !told.owned && !told.archived && told.on.is_empty());
    // What it holds says nothing of its place.
    b.shared.on_pack(&contents(cats, &[4, 5]));
    let known = b.shared.store.pack(1).unwrap().unwrap();
    assert_eq!((known.position, known.count, known.synced, known.installed), (1, 2, true, Some(1_700_000_000)));
}

#[tokio::test]
async fn one_sticker_in_two_packs_has_two_memberships() {
    let b = bench("pack-two");
    b.list(&[1, 2]);
    b.shared.on_pack(&contents(header(1, "Pack 1"), &[4, 5]));
    b.shared.on_pack(&contents(header(2, "Pack 2"), &[6, 4]));
    let store = &b.shared.store;
    let mut packs = store.packs_with(4).unwrap();
    packs.sort_unstable();
    assert_eq!(packs, [1, 2]);
    assert_eq!(store.sticker(4).unwrap().unwrap().pack.as_deref(), Some("Pack 1"));
    // Its file counts for both.
    arrive(&b, 4).await;
    assert_eq!((b.pack(1).have, b.pack(2).have), (1, 1));
    // One it leaves takes nothing from the other.
    b.shared.on_pack(&contents(header(1, "Pack 1"), &[5]));
    assert_eq!(store.packs_with(4).unwrap(), [2]);
}

#[tokio::test]
async fn two_packs_with_one_title_stay_apart() {
    let b = bench("pack-title");
    b.shared.on_packs(PackKind::Stickers, &[header(1, "Cats").into(), header(2, "Cats").into()]);
    for (set, doc) in [(1, 4), (2, 5)] {
        b.shared.on_pack(&contents(header(set, "Cats"), &[doc]));
        b.shared.store.change_pack(set, |p| p.opened = Some(1)).unwrap();
        arrive(&b, doc).await;
    }
    let pack = |(_, info): &(PathBuf, StickerInfo)| (info.pack.clone(), info.pack_id.clone());
    let told: Vec<_> = lock(&b.host.stickers).iter().map(pack).collect();
    let of = |id: &str| (Some("Cats".to_string()), Some(id.to_string()));
    assert_eq!(told, [of("telegram:1"), of("telegram:2")]);
    assert_eq!((b.pack(1).have, b.pack(2).have), (1, 1));
}

#[tokio::test]
async fn the_icon_changes_with_its_version() {
    let b = bench("pack-icon");
    let with_icon = |version| {
        let thumbs = Some(vec![tl::types::PhotoSizeEmpty { r#type: "s".into() }.into()]);
        let set = header(1, "Cats");
        let set = tl::types::StickerSet { thumbs, thumb_version: Some(version), thumb_dc_id: Some(2), ..set };
        b.shared.on_packs(PackKind::Stickers, &[set.into()]);
    };
    let link = serving(&server(Vec::new()), willing);
    let versions = || {
        let version = |r: &Vec<u8>| match read::<upload::GetFile>(r).location {
            tl::enums::InputFileLocation::InputStickerSetThumb(at) => at.thumb_version,
            _ => panic!("another file"),
        };
        link.asked().iter().map(version).collect::<Vec<_>>()
    };
    for version in [3, 4] {
        with_icon(version);
        assert_eq!(b.pack(1).icon, None);
        assert_eq!(stickers::next_download(&b.shared), Some(Download::Icon(1)));
        packs::fetch_icon(&b.shared, link.clone(), 1).await.unwrap();
        assert_eq!(versions(), [version]);
        let icon = b.pack(1).icon.unwrap();
        assert!(icon.ends_with(&format!("/pack-1-{version}.webp")) && Path::new(&icon).exists());
        with_icon(version);
        assert_eq!((b.pack(1).icon, stickers::next_download(&b.shared)), (Some(icon), None));
    }
}

// What the service hears

#[tokio::test]
async fn the_service_hears_about_the_packs_when_the_program_starts() {
    let dir = scratch("packs-restart");
    let all = |sets| said::AllStickers::Stickers(tl::types::messages::AllStickers { hash: 5, sets }).to_bytes();
    let unchanged = move |_: usize, r: &[u8]| {
        let is_known = is_a::<api::GetAllStickers>(r) && read::<api::GetAllStickers>(r).hash == 5;
        Ok(if is_known { said::AllStickers::NotModified.to_bytes() } else { all(headers(&[1, 2])) })
    };
    let start = || {
        let host = Daemon::at(&dir);
        let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
        telegram.shared().signed_in_as(&user(ME, "Me").into()).unwrap();
        (host, telegram)
    };
    let told = |host: &Daemon| std::mem::take(&mut *lock(&host.library));
    let (host, telegram) = start();
    packs::read_list(telegram.shared(), &scripted(unchanged), PackKind::Stickers).await.unwrap();
    assert_eq!(told(&host), ["pack telegram:1", "pack telegram:2"]);
    drop(telegram);

    // The list says nothing this time.
    let (host, telegram) = start();
    packs::read_list(telegram.shared(), &scripted(unchanged), PackKind::Stickers).await.unwrap();
    assert!(told(&host).is_empty());
    stickers::resume(telegram.shared());
    assert_eq!(told(&host), ["pack telegram:1", "pack telegram:2"]);
    // Nor does the next connection.
    stickers::resume(telegram.shared());
    assert!(told(&host).is_empty());
}

#[tokio::test]
async fn turning_the_import_on_reads_the_lists_again() {
    let dir = scratch("packs-switch");
    let host = Daemon::at(&dir);
    let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
    let shared = telegram.shared();
    shared.signed_in_as(&user(ME, "Me").into()).unwrap();
    let sets = server(vec![contents(header(1, "Pack 1"), &[11]), contents(header(2, "Pack 2"), &[21])]);
    let link = serving(&sets, willing);
    packs::read_list(shared, &link, PackKind::Stickers).await.unwrap();
    lists_read_at(shared, now_ms());
    telegram.settings_changed(&host.import_stickers(false));
    // Nobody hears of this.
    lock(&sets).sets.reverse();
    shared.on_pack_order(false, false, &[2, 1]);
    link.asked();
    // Without a connection it is the next one that reads them.
    telegram.settings_changed(&host.import_stickers(true));
    assert_eq!(shared.store.number("packs_asked").unwrap(), Some(0));
    shared.set_link(Some(link.clone()));
    stickers::resume(shared);
    let order = || shared.store.packs().unwrap().iter().map(|p| p.id).collect::<Vec<_>>();
    until(|| order() == [2, 1]).await;
    let lists: Vec<_> = link.asked().into_iter().filter(|r| is_a::<api::GetAllStickers>(r)).collect();
    assert_eq!(lists.iter().map(|r| read::<api::GetAllStickers>(r).hash).collect::<Vec<_>>(), [0]);
}

#[tokio::test]
async fn packs_come_before_their_stickers() {
    let mut b = bench("pack-before");
    let sets = server(vec![contents(header(1, "Cats"), &[11, 12]), contents(header(2, "Dogs"), &[21])]);
    b.work(&serving(&sets, willing));
    b.list(&[1, 2]);
    assert_eq!(b.library(), ["pack telegram:1", "pack telegram:2"]);
    packs::fetch(&b.shared, "telegram:1").await.unwrap();
    let told = b.library();
    let stickers: Vec<&String> = told.iter().filter(|line| line.starts_with("sticker")).collect();
    assert_eq!(stickers, ["sticker-11 in telegram:1", "sticker-12 in telegram:1"]);
    assert_eq!(told[0], "pack telegram:1");
    assert_eq!((b.pack(1).have, b.pack(1).count), (2, 2));
}

#[tokio::test]
async fn an_unchanged_pack_is_silent() {
    let b = bench("pack-silent");
    b.list(&[1, 2]);
    assert_eq!(b.library().len(), 2);
    b.list(&[1, 2]);
    assert!(b.library().is_empty());
    b.shared.on_packs(PackKind::Stickers, &[header(1, "Cats").into(), header(2, "Pack 2").into()]);
    assert_eq!(b.library(), ["pack telegram:1"]);
    // Nothing is told while the user wants none of them.
    b.shared.set_imports_stickers(false);
    b.shared.on_packs(PackKind::Stickers, &headers(&[1, 2, 3]));
    b.shared.on_pack(&contents(header(1, "Pack 1"), &[4]));
    assert!(b.library().is_empty());
}

#[tokio::test]
async fn an_own_copy_is_not_a_pack() {
    let b = bench("pack-own");
    let own = |id, title: &str, short_name: &str| {
        let set = header(id, title);
        tl::types::StickerSet { creator: true, short_name: short_name.into(), ..set }
    };
    // One of single stickers, one made here from a pack, one that another
    // device made, and one the user made by hand.
    let here = OwnPack { source: "a".into(), part: 1, set: Some((2, 3)), ..OwnPack::default() };
    b.shared.store.save_own_pack(&here).unwrap();
    let elsewhere = format!("confluence_{}", "x".repeat(22));
    let sets =
        [own(1, "Confluence", "a"), own(2, "Cats", "b"), own(3, "Dogs", &elsewhere), own(4, "Mine", "confluence_mine")];
    b.shared.on_packs(PackKind::Stickers, &sets.map(Into::into));
    assert_eq!(b.library(), ["pack telegram:4"]);
    assert_eq!(b.pack(4).folder, "mine");
    assert_eq!([1, 2, 3, 4].map(|id| b.shared.is_own_set(id)), [true, true, true, false]);
}

#[tokio::test]
async fn a_sticker_names_its_pack_and_place() {
    let b = bench("pack-place");
    b.list(&[1]);
    b.shared.on_pack(&contents(header(1, "Pack 1"), &[4, 5, 6]));
    b.shared.store.change_pack(1, |p| p.opened = Some(1)).unwrap();
    arrive(&b, 6).await;
    let (_, info) = lock(&b.host.stickers).pop().unwrap();
    assert_eq!((info.pack_id.as_deref(), info.pack.as_deref(), info.position), (Some("telegram:1"), Some("Pack 1"), 2));
    favorites(&b, &[9], Missing::Removed);
    arrive(&b, 9).await;
    let (_, info) = lock(&b.host.stickers).pop().unwrap();
    assert_eq!((info.pack_id, info.position), (None, 0));
}

// The list

#[tokio::test]
async fn positions_follow_the_answer() {
    let b = bench("pack-positions");
    b.list(&[1, 2, 3]);
    assert_eq!([1, 2, 3].map(|id| b.pack(id).position), [0, 1, 2]);
    b.library();
    b.list(&[3, 1, 2]);
    assert_eq!([1, 2, 3].map(|id| b.pack(id).position), [1, 2, 0]);
    assert_eq!(b.library(), ["pack telegram:3", "pack telegram:1", "pack telegram:2"]);
}

#[tokio::test]
async fn a_missing_pack_is_dropped() {
    let b = bench("pack-missing");
    b.list(&[1, 2, 3]);
    b.shared.store.change_pack(3, |p| p.flags |= pack_bit::ARCHIVED).unwrap();
    let faces = tl::types::StickerSet { emojis: true, ..header(8, "Faces") };
    b.shared.on_packs(PackKind::Emoji, &[faces.into()]);
    b.library();
    // Those that are put away, and those of custom emoji, have other lists.
    b.list(&[1]);
    assert_eq!(b.library(), ["no pack telegram:2"]);
    let left: Vec<i64> = b.shared.store.packs().unwrap().iter().map(|p| p.id).collect();
    assert!(left.len() == 3 && !left.contains(&2));
}

#[tokio::test]
async fn a_changed_pack_is_not_read_yet() {
    let mut b = bench("pack-changed");
    b.list(&[1]);
    b.shared.on_pack(&contents(header(1, "Pack 1"), &[4]));
    let synced = || b.shared.store.pack(1).unwrap().unwrap().synced;
    assert!(synced());
    let changed = tl::types::StickerSet { hash: 9, count: 1, ..header(1, "Pack 1") };
    let sets = server(vec![contents(changed, &[4, 5])]);
    let link = serving(&sets, willing);
    packs::read_list(&b.shared, &link, PackKind::Stickers).await.unwrap();
    assert_eq!(asked(&link), ["list"]);
    assert!(!synced());
    assert_eq!(b.shared.store.members(1).unwrap().len(), 1);
    // The next time only changes are asked for, and not right away.
    b.queued();
    packs::list_over(&b.shared, &Errand::Packs, &Ok(()));
    packs::ask_for_installed(&b.shared);
    assert!(b.queued().is_empty());
    packs::read_list(&b.shared, &link, PackKind::Stickers).await.unwrap();
    assert_eq!(read::<api::GetAllStickers>(&link.asked()[0]).hash, 5);
}

// Changes made on other devices

#[tokio::test]
async fn a_pack_installed_elsewhere_comes_first_with_its_stickers() {
    let b = bench("pack-new");
    b.list(&[1, 2]);
    b.library();
    let stickerset = said::StickerSet::Set(contents(header(3, "New"), &[4, 5]));
    b.update(tl::types::UpdateNewStickerSet { stickerset });
    assert_eq!(b.order(PackKind::Stickers), [3, 1, 2]);
    assert_eq!([3, 1, 2].map(|id| b.pack(id).position), [0, 1, 2]);
    assert_eq!((b.pack(3).count, b.shared.store.members(3).unwrap().len()), (2, 2));
    assert!(b.shared.store.pack(3).unwrap().unwrap().synced);
    // Its files wait until somebody looks at it.
    assert_eq!(stickers::next_download(&b.shared), None);
}

fn order_of(order: &[i64]) -> tl::types::UpdateStickerSetsOrder {
    tl::types::UpdateStickerSetsOrder { masks: false, emojis: false, order: order.to_vec() }
}

#[tokio::test]
async fn an_order_made_elsewhere_stays() {
    let mut b = bench("pack-order");
    b.list(&[1, 2, 3]);
    b.queued();
    b.update(order_of(&[3, 1, 2]));
    assert_eq!([1, 2, 3].map(|id| b.pack(id).position), [1, 2, 0]);
    // It is the one of the next list too, and what is in a pack does not
    // change it.
    b.shared.on_pack(&contents(header(2, "Pack 2"), &[4]));
    assert_eq!(b.order(PackKind::Stickers), [3, 1, 2]);
    b.list(&[3, 1, 2]);
    assert_eq!([1, 2, 3].map(|id| b.pack(id).position), [1, 2, 0]);
    assert!(b.queued().is_empty());
    // One that is not known here can only be read.
    b.update(order_of(&[4, 3, 1, 2]));
    assert_eq!(b.queued(), [stickers::Errand::Packs]);
    assert_eq!(b.order(PackKind::Stickers), [3, 1, 2]);
}

#[tokio::test]
async fn a_pack_used_elsewhere_moves_up() {
    let mut b = bench("pack-up");
    b.list(&[1, 2, 3]);
    b.queued();
    let moved = |stickerset| tl::types::UpdateMoveStickerSetToTop { masks: false, emojis: false, stickerset };
    b.update(moved(2));
    assert_eq!(b.order(PackKind::Stickers), [2, 1, 3]);
    assert_eq!([1, 2, 3].map(|id| b.pack(id).position), [1, 0, 2]);
    assert!(b.queued().is_empty());
    b.update(moved(7));
    assert_eq!(b.queued(), [stickers::Errand::Packs]);
}

#[tokio::test]
async fn a_change_nobody_describes_reads_the_list() {
    use stickers::Errand as E;
    let mut b = bench("pack-changes");
    b.queued();
    for (masks, emojis, errand) in
        [(false, false, E::Packs), (true, false, E::List(List::Masks)), (false, true, E::List(List::Emoji))]
    {
        b.update(tl::types::UpdateStickerSets { masks, emojis });
        assert_eq!(b.queued(), [errand]);
    }
}

#[tokio::test]
async fn favourites_and_recents_changed_elsewhere_are_read() {
    let mut b = bench("pack-faved");
    b.queued();
    b.update(tl::enums::Update::FavedStickers);
    b.update(tl::enums::Update::RecentStickers);
    assert_eq!(b.queued(), [stickers::Errand::Favorites, stickers::Errand::Recents]);
}

// A pack that somebody looks at

#[tokio::test]
async fn nothing_is_downloaded_before_it_is_asked_for() {
    let b = bench("pack-unopened");
    let ids: Vec<i64> = (1..=10).collect();
    b.list(&ids);
    for id in &ids {
        b.shared.on_pack(&contents(header(*id, &format!("Pack {id}")), &[id * 10, id * 10 + 1]));
    }
    assert_eq!(stickers::next_download(&b.shared), None);
    // Icons, favourites and recent ones come by themselves.
    let cover = tl::types::StickerSet { thumb_document_id: Some(900), count: 2, ..header(3, "Pack 3") };
    b.shared.store.note_pack(&packs::record(&cover.into())).unwrap();
    assert_eq!(stickers::next_download(&b.shared), Some(Download::Icon(3)));
    b.shared.store.set_icon(&b.shared.store.pack(3).unwrap().unwrap(), "/icon").unwrap();
    favorites(&b, &[50], Missing::Removed);
    assert_eq!(stickers::next_download(&b.shared), Some(Download::Sticker(50)));
    arrive(&b, 50).await;
    let lately = (now_ms() / 1000) as i32 - 60;
    b.shared.on_recents(&[member(70, 7).into(), member(71, 7).into()], &[lately, 1_600_000_000]);
    assert_eq!(stickers::next_download(&b.shared), Some(Download::Sticker(70)));
    arrive(&b, 70).await;
    assert_eq!(stickers::next_download(&b.shared), None);
    assert_eq!(lock(&b.host.stickers).len(), 2);
}

#[tokio::test]
async fn an_opened_pack_goes_first() {
    let b = bench("pack-opened");
    let sets = server(vec![contents(header(1, "Pack 1"), &[12, 11])]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    favorites(&b, &[50, 51], Missing::Removed);
    assert!(matches!(stickers::next_download(&b.shared), Some(Download::Sticker(50 | 51))));
    packs::open(&b.shared, &link, &Which::Number(1)).await.unwrap();
    for doc in [12, 11] {
        assert_eq!(stickers::next_download(&b.shared), Some(Download::Sticker(doc)));
        arrive(&b, doc).await;
    }
    assert!(matches!(stickers::next_download(&b.shared), Some(Download::Sticker(50 | 51))));
    // All of it is here: looking at it again asks nothing.
    asked(&link);
    packs::open(&b.shared, &link, &Which::Number(1)).await.unwrap();
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn two_calls_are_one_fetch() {
    let mut b = bench("pack-joined");
    let sets = server(vec![contents(header(1, "Pack 1"), &[11, 12])]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    b.work(&link);
    let (one, two) = tokio::join!(packs::fetch(&b.shared, "1"), packs::fetch(&b.shared, "telegram:1"));
    assert!(one.is_ok() && two.is_ok());
    assert_eq!(asked(&link), ["read", "file", "file"]);
    assert_eq!((b.pack(1).have, b.pack(1).folder.as_str()), (2, "installed"));
    packs::fetch(&b.shared, "1").await.unwrap();
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn a_broken_sticker_does_not_hold_the_pack() {
    let mut b = bench("pack-broken");
    let sets = server(vec![contents(header(1, "Pack 1"), &[11, 12, 13])]);
    let link = serving(&sets, |r| (wanted(r) == Some(12)).then(|| rpc(400, "LOCATION_INVALID")));
    b.list(&[1]);
    b.work(&link);
    packs::fetch(&b.shared, "1").await.unwrap();
    // It has no place in the pack any more.
    assert_eq!((b.pack(1).have, b.pack(1).count), (2, 2));
    let names: Vec<_> = lock(&b.host.stickers).iter().map(|(path, _)| path.clone()).collect();
    assert_eq!(names, [11, 13].map(|doc| stickers::file(&b.shared, doc)));
}

#[tokio::test]
async fn a_pack_looked_at_is_not_installed() {
    let mut b = bench("pack-loose");
    let cats = tl::types::StickerSet { short_name: "cats".into(), ..header(9, "Cats") };
    let sets = server(vec![contents(cats, &[11])]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    b.work(&link);
    packs::fetch(&b.shared, "name:cats").await.unwrap();
    let told = b.pack(9);
    assert_eq!((told.folder.as_str(), told.have, told.on.len()), ("loose", 1, 0));
    assert_eq!(b.order(PackKind::Stickers), [1]);
    assert!(!asked(&link).contains(&"install"));
    // It goes after a day.
    lock(&sets).sets.clear();
    b.library();
    packs::read_list(&b.shared, &link, PackKind::Stickers).await.unwrap();
    assert!(b.shared.store.pack(9).unwrap().is_some());
    b.shared.store.change_pack(9, |p| p.opened = Some(now_ms() - 25 * 3600 * 1000)).unwrap();
    packs::read_list(&b.shared, &link, PackKind::Stickers).await.unwrap();
    assert!(b.shared.store.pack(9).unwrap().is_none());
    assert!(b.library().contains(&"no pack telegram:9".to_string()));
}

#[tokio::test]
async fn a_pack_that_is_gone_says_so() {
    let mut b = bench("pack-gone");
    let link = serving(&server(Vec::new()), willing);
    b.list(&[1]);
    b.work(&link);
    b.library();
    assert_eq!(refused(packs::fetch(&b.shared, "1").await), words::PACK_GONE);
    assert_eq!(b.library(), ["no pack telegram:1"]);
    assert_eq!(refused(packs::fetch(&b.shared, "name:cats").await), words::PACK_GONE);
    // Nothing is known of this one, so nothing can be asked.
    asked(&link);
    assert_eq!(refused(packs::fetch(&b.shared, "404").await), words::PACK_GONE);
    assert_eq!(refused(packs::fetch(&b.shared, "local:cats").await), words::PACK_GONE);
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn a_long_pause_is_told_to_whoever_waits() {
    let mut b = bench("pack-pause");
    let sets = server(vec![contents(header(1, "Pack 1"), &[11])]);
    let link = serving(&sets, |r| wanted(r).map(|_| rpc(420, "FLOOD_WAIT_40")));
    b.list(&[1]);
    b.work(&link);
    let e = packs::fetch(&b.shared, "1").await.unwrap_err();
    assert_eq!(e.downcast_ref::<RetryAfter>().unwrap().0, Duration::from_secs(40));
    // The sticker is still to come.
    assert_eq!(stickers::next_download(&b.shared), Some(Download::Sticker(11)));
}

#[tokio::test]
async fn whoever_comes_during_a_long_pause_hears_it_too() {
    let mut b = bench("pack-pause-late");
    let sets = server((1..=3).map(|id| contents(header(id, "Pack"), &[id * 10])).collect());
    let link = serving(&sets, |r| (wanted(r) == Some(10)).then(|| rpc(420, "FLOOD_WAIT_40")));
    b.list(&[1, 2, 3]);
    b.work(&link);
    packs::fetch(&b.shared, "3").await.unwrap();
    assert_eq!(pause(packs::fetch(&b.shared, "1").await), Duration::from_secs(40));
    asked(&link);
    let late = async |pack| tokio::time::timeout(Duration::from_secs(5), packs::fetch(&b.shared, pack)).await;
    let left = pause(late("2").await.expect("nobody said anything"));
    assert!((30..=40).contains(&left.as_secs()));
    // What is here needs no server.
    late("3").await.unwrap().unwrap();
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn a_pack_that_leaves_during_its_fetch_says_so() {
    let mut b = bench("pack-leaves");
    let docs: Vec<i64> = (11..=18).collect();
    let sets = server(vec![contents(header(1, "Pack 1"), &docs)]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    b.work(&link);
    let both = async { tokio::join!(packs::fetch(&b.shared, "1"), packs::install(&b.shared, "1", false)) };
    let (fetched, gone) = tokio::time::timeout(Duration::from_secs(10), both).await.expect("nobody said anything");
    gone.unwrap();
    assert_eq!(refused(fetched), words::PACK_GONE);
    // The rest of it does not come.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let files = link.asked().iter().filter(|r| wanted(r).is_some()).count();
    assert!(files < docs.len() && b.shared.store.pack(1).unwrap().is_none());

    // Nor is one read that left before its turn came, as nobody waits for it.
    b.list(&[1]);
    b.list(&[]);
    packs::open(&b.shared, &link, &Which::Number(1)).await.unwrap();
    assert!(link.asked().is_empty() && b.shared.store.pack(1).unwrap().is_none());
}

#[tokio::test]
async fn an_opened_pack_whose_files_are_gone_is_read_again() {
    let mut b = bench("pack-repair");
    let sets = server(vec![contents(header(1, "Pack 1"), &[11, 12])]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    b.work(&link);
    packs::fetch(&b.shared, "1").await.unwrap();
    asked(&link);
    b.library();
    // Whoever looks at it again hears about every sticker again.
    let both = ["11 in telegram:1", "12 in telegram:1"].map(|end| format!("sticker-{end}"));
    let stickers = |lines: Vec<String>| lines.into_iter().filter(|l| !l.starts_with("pack ")).collect::<Vec<_>>();
    packs::fetch(&b.shared, "1").await.unwrap();
    assert_eq!((stickers(b.library()), asked(&link)), (both.to_vec(), Vec::new()));
    std::fs::remove_file(stickers::file(&b.shared, 12)).unwrap();
    packs::fetch(&b.shared, "1").await.unwrap();
    assert_eq!((stickers(b.library()), asked(&link)), (both.to_vec(), vec!["read", "file"]));
    assert!(stickers::file(&b.shared, 12).exists() && b.pack(1).have == 2);
}

#[tokio::test]
async fn an_opened_pack_goes_before_the_lists() {
    let mut b = bench("pack-before-lists");
    let sets = server(vec![contents(header(1, "Pack 1"), &[11, 12])]);
    let link = serving(&sets, willing);
    b.list(&[1]);
    b.work(&link);
    lists_read_at(&b.shared, 0);
    packs::fetch(&b.shared, "1").await.unwrap();
    assert_eq!(asked(&link), ["read", "file", "file"]);
    // They follow when nobody waits.
    until(|| b.shared.store.number("mask_packs_asked").unwrap() > Some(0)).await;
    assert_eq!(asked(&link), ["list", "other", "other", "other", "other", "other", "other"]);
}

#[tokio::test]
async fn a_refused_list_is_left_alone_and_a_lost_one_is_not() {
    let mut b = bench("lists-refused");
    let sets = server(Vec::new());
    let link = serving(&sets, |r| is_a::<api::GetMaskStickers>(r).then(|| rpc(400, "METHOD_INVALID")));
    b.work(&link);
    lists_read_at(&b.shared, 0);
    packs::packs_wanted(&b.shared);
    until(|| b.shared.store.number("mask_packs_asked").unwrap() > Some(0)).await;
    asked(&link);
    packs::packs_wanted(&b.shared);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(asked(&link).is_empty());

    // A pause, or no connection, says nothing about the list. The others keep
    // their hour.
    let mut b = bench("lists-lost");
    lists_read_at(&b.shared, 0);
    packs::packs_wanted(&b.shared);
    let lists = b.queued();
    assert_eq!(lists.len(), 5);
    for list in &lists {
        let lost = *list == Errand::List(List::Archived);
        let result = if lost { Err(rpc(420, "FLOOD_WAIT_9000").into()) } else { Ok(()) };
        packs::list_over(&b.shared, list, &result);
    }
    packs::packs_wanted(&b.shared);
    assert_eq!(b.queued(), [Errand::List(List::Archived)]);
    let gone = Asked::Io(std::io::ErrorKind::BrokenPipe.into());
    packs::list_over(&b.shared, &Errand::List(List::Archived), &Err(gone.into()));
    // Nor is one asked for twice while it is on its way.
    packs::packs_wanted(&b.shared);
    packs::packs_wanted(&b.shared);
    assert_eq!(b.queued(), [Errand::List(List::Archived)]);
}

// Putting packs on the account

/// A pack that is not of the account, as one that was looked at.
fn loose(b: &Bench, id: i64) {
    let [set] = &headers(&[id])[..] else { panic!() };
    b.shared.store.note_pack(&packs::record(set)).unwrap();
}

#[tokio::test]
async fn installing_moves_it_to_the_top() {
    let b = bench("pack-install");
    let cats = tl::types::StickerSet { short_name: "cats".into(), ..header(4, "Cats") };
    let sets = server(vec![contents(header(3, "Pack 3"), &[]), contents(cats, &[11])]);
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2]);
    loose(&b, 3);
    packs::install(&b.shared, "telegram:3", true).await.unwrap();
    let request = link.asked().remove(0);
    assert!(is_a::<api::InstallStickerSet>(&request) && !read::<api::InstallStickerSet>(&request).archived);
    assert_eq!(b.order(PackKind::Stickers), [3, 1, 2]);
    assert_eq!((b.pack(3).position, b.pack(3).folder.as_str(), b.pack(2).position), (0, "installed", 2));
    // It is there: nothing to ask.
    packs::install(&b.shared, "telegram:3", true).await.unwrap();
    assert!(asked(&link).is_empty());
    // Hearing of it from the server changes nothing.
    b.library();
    let stickerset = said::StickerSet::Set(contents(header(3, "Pack 3"), &[]));
    b.update(tl::types::UpdateNewStickerSet { stickerset });
    assert!(b.library().is_empty());
    // One that only its address is known of.
    packs::install(&b.shared, "name:cats", true).await.unwrap();
    assert_eq!(b.order(PackKind::Stickers), [4, 3, 1, 2]);
}

#[tokio::test]
async fn packs_pushed_out_are_archived() {
    let b = bench("pack-pushed");
    let answer = || {
        let set = header(1, "Pack 1").into();
        let sets = vec![tl::types::StickerSetNoCovered { set }.into()];
        said::StickerSetInstallResult::Archive(tl::types::messages::StickerSetInstallResultArchive { sets }).to_bytes()
    };
    b.shared.set_link(Some(Arc::new(scripted(move |_, _| Ok(answer())))));
    b.list(&[1, 2]);
    loose(&b, 3);
    packs::install(&b.shared, "3", true).await.unwrap();
    let gone = b.pack(1);
    assert_eq!((gone.folder.as_str(), gone.archived, b.pack(3).folder.as_str()), ("archived", true, "installed"));
}

#[tokio::test]
async fn removing_drops_it() {
    let b = bench("pack-remove");
    let link = serving(&server(Vec::new()), |r| {
        is_a::<api::UninstallStickerSet>(r).then(|| rpc(400, "STICKERSET_INVALID")).filter(|_| r[8] == 2)
    });
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2]);
    let mine = tl::types::StickerSet { creator: true, ..header(3, "Mine") };
    b.shared.on_packs(PackKind::Stickers, &[&headers(&[1, 2])[..], &[mine.into()]].concat());
    b.library();
    packs::install(&b.shared, "1", false).await.unwrap();
    assert_eq!(asked(&link), ["uninstall"]);
    assert_eq!(b.library(), ["no pack telegram:1"]);
    assert!(b.shared.store.pack(1).unwrap().is_none());
    // Off is off, also for one that is not there.
    for pack in ["1", "2", "2", "77"] {
        packs::install(&b.shared, pack, false).await.unwrap();
    }
    assert_eq!(asked(&link), ["uninstall"]);
    // One the user made is not deleted by that.
    packs::install(&b.shared, "3", false).await.unwrap();
    assert!(b.shared.store.pack(3).unwrap().is_some_and(|p| p.installed.is_none() && p.is(pack_bit::CREATOR)));
    // One that is no more cannot come back.
    b.list(&[5]);
    b.shared.store.change_pack(5, |p| p.installed = None).unwrap();
    assert_eq!(refused(packs::install(&b.shared, "5", true).await), words::PACK_GONE);
    assert!(b.shared.store.pack(5).unwrap().is_none());
}

#[tokio::test]
async fn a_folder_switch_is_one_request() {
    let b = bench("pack-folder");
    let link = serving(&server(Vec::new()), willing);
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2, 3]);
    let all = |on| {
        let shared = &b.shared;
        async move {
            let (a, b, c) = tokio::join!(
                packs::install(shared, "1", on),
                packs::install(shared, "2", on),
                packs::install(shared, "3", on)
            );
            assert!(a.is_ok() && b.is_ok() && c.is_ok());
        }
    };
    // Put away before, they come back together.
    for id in [1, 2, 3] {
        b.shared.store.change_pack(id, |p| p.flags |= pack_bit::ARCHIVED).unwrap();
    }
    all(true).await;
    let requests = link.asked();
    let toggled: api::ToggleStickerSets = read(&requests[0]);
    assert!(requests.len() == 1 && toggled.unarchive && !toggled.uninstall && toggled.stickersets.len() == 3);
    assert!([1, 2, 3].iter().all(|id| b.pack(*id).folder == "installed"));
    all(false).await;
    let requests = link.asked();
    let toggled: api::ToggleStickerSets = read(&requests[0]);
    assert!(requests.len() == 1 && toggled.uninstall && !toggled.unarchive && toggled.stickersets.len() == 3);
    assert!(b.shared.store.packs().unwrap().is_empty());
}

#[tokio::test]
async fn an_order_is_complete() {
    let b = bench("pack-complete");
    // Another device installed the last one since the list was read.
    let sets = [1, 2, 3, 4].map(|id| contents(header(id, &format!("Pack {id}")), &[])).to_vec();
    let link = serving(&server(sets), willing);
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2, 3]);
    packs::order(&b.shared, &["telegram:3".into(), "telegram:1".into(), "telegram:77".into()]).await.unwrap();
    let requests = link.asked();
    assert!(requests.len() == 2 && is_a::<api::GetAllStickers>(&requests[0]));
    let sent: api::ReorderStickerSets = read(&requests[1]);
    assert_eq!((sent.masks, sent.emojis, sent.order), (false, false, vec![3, 1, 2, 4]));
    assert_eq!(b.order(PackKind::Stickers), [3, 1, 2, 4]);
    assert_eq!([3, 1, 2, 4].map(|id| b.pack(id).position), [0, 1, 2, 3]);
    // The list is young enough now, and this is how they are.
    packs::order(&b.shared, &["telegram:3".into()]).await.unwrap();
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn an_archived_pack_changes_its_folder() {
    let mut b = bench("pack-archive");
    let sets = server(vec![contents(header(2, "Pack 2"), &[])]);
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2]);
    packs::archive(&b.shared, "telegram:2", true).await.unwrap();
    let request = link.asked().remove(0);
    assert!(is_a::<api::InstallStickerSet>(&request) && read::<api::InstallStickerSet>(&request).archived);
    assert_eq!((b.pack(2).folder.as_str(), b.pack(2).archived), ("archived", true));
    // The list of the installed ones, which has it no more, does not drop it.
    b.library();
    b.list(&[1]);
    assert!(b.library().is_empty());
    b.queued();
    packs::archive(&b.shared, "telegram:2", false).await.unwrap();
    let request = link.asked().remove(0);
    assert!(is_a::<api::ToggleStickerSets>(&request) && read::<api::ToggleStickerSets>(&request).unarchive);
    assert_eq!((b.pack(2).folder.as_str(), b.pack(2).archived), ("installed", false));
    // Where the server put it is in the list.
    assert_eq!(b.queued(), [stickers::Errand::Packs]);
}

#[tokio::test]
async fn emoji_packs_are_ordered_apart() {
    let b = bench("pack-kinds");
    let link = serving(&server([1, 2].map(|id| contents(header(id, &format!("Pack {id}")), &[])).to_vec()), willing);
    b.shared.set_link(Some(link.clone()));
    b.list(&[1, 2]);
    let faces = [7, 8].map(|id| tl::types::StickerSet { emojis: true, ..header(id, "Faces") }.into());
    b.shared.on_packs(PackKind::Emoji, &faces);
    assert_eq!((b.pack(7).kind.as_str(), b.pack(7).folder.as_str(), b.pack(7).position), ("emoji", "emoji", 0));
    let order = [8, 2, 7, 1].map(packs::name);
    packs::order(&b.shared, &order).await.unwrap();
    let requests = link.asked();
    let sent: Vec<api::ReorderStickerSets> =
        requests.iter().filter(|r| is_a::<api::ReorderStickerSets>(r)).map(|r| read(r)).collect();
    let sent: Vec<_> = sent.into_iter().map(|r| (r.emojis, r.order)).collect();
    assert_eq!(sent, [(true, vec![8, 7]), (false, vec![2, 1])]);
    assert_eq!((b.order(PackKind::Emoji), b.order(PackKind::Stickers)), (vec![8, 7], vec![2, 1]));
}

// Favourites and recent ones

#[tokio::test]
async fn a_used_pack_moves_up() {
    let b = bench("pack-used");
    b.list(&[1, 2]);
    let sticker = b.sticker(20);
    b.shared.on_pack(&contents(header(2, "Pack 2"), &[4]));
    b.shared.store.set_sticker_file(4, &sticker.id, &sticker.path).unwrap();
    // The server is told to do the same.
    let (to, plain) = (ChatRef::from(ANA), SendOptions::default());
    let media = tl::enums::InputMedia::Empty;
    let request = outgoing::media_request(&b.shared, &to, media, "", &[], &plain, 1).unwrap();
    assert!(request.update_stickersets_order);
    let sent = stickers::Outgoing {
        media: tl::enums::InputMedia::Empty,
        doc: Some(4),
        hash: Some(sticker.id.clone()),
        size: 9,
    };
    stickers::sent(&b.shared, &sent, Some(&document_media(member(4, 2))), &sticker.path).unwrap();
    assert_eq!(b.order(PackKind::Stickers), [2, 1]);
    assert_eq!([1, 2].map(|id| b.pack(id).position), [1, 0]);
}

/// The recent stickers of the account, used a minute ago.
fn recents(b: &Bench, docs: &[i64]) {
    let lately = (now_ms() / 1000) as i32 - 60;
    let documents: Vec<_> = docs.iter().map(|doc| member(*doc, 7).into()).collect();
    b.shared.on_recents(&documents, &vec![lately; docs.len()]);
}

#[tokio::test]
async fn a_removed_recent_does_not_come_back_with_the_list() {
    let b = bench("recent-removed");
    let link = serving(&server(Vec::new()), willing);
    b.shared.set_link(Some(link.clone()));
    recents(&b, &[4, 5]);
    let id = arrive(&b, 4).await;
    let sticker = Sticker { id, ..b.sticker(9) };
    stickers::forget_recent(&b.shared, Some(&sticker)).await.unwrap();
    let request: api::SaveRecentSticker = read(&link.asked()[0]);
    let tl::enums::InputDocument::Document(doc) = request.id else { panic!() };
    assert_eq!((doc.id, request.unsave, request.attached), (4, true, false));
    // A list from before that still has it.
    recents(&b, &[4, 5]);
    let used = |doc| b.shared.store.sticker(doc).unwrap().unwrap().used_ts > 0;
    assert_eq!((used(4), used(5)), (false, true));
    // Used again, it is one of them again.
    let later = (now_ms() / 1000) as i32 + 60;
    b.shared.on_recents(&[member(4, 7).into()], &[later]);
    assert!(used(4));
    // One that is not among them is out already.
    stickers::forget_recent(&b.shared, Some(&b.sticker(9))).await.unwrap();
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn clearing_empties_the_list() {
    let b = bench("recent-cleared");
    let link = serving(&server(Vec::new()), willing);
    b.shared.set_link(Some(link.clone()));
    recents(&b, &[4, 5]);
    stickers::forget_recent(&b.shared, None).await.unwrap();
    let requests = link.asked();
    assert!(requests.len() == 1 && is_a::<api::ClearRecentStickers>(&requests[0]));
    recents(&b, &[4, 5]);
    let used = |doc| b.shared.store.sticker(doc).unwrap().unwrap().used_ts;
    assert_eq!((used(4), used(5)), (0, 0));
    assert_eq!(stickers::next_download(&b.shared), None);
}

// Copies of the packs of other networks

/// A pack of another network.
fn foreign(title: &str) -> StickerPack {
    StickerPack {
        id: "whatsapp:cats".into(),
        title: title.into(),
        origin: Some(Protocol::Whatsapp),
        kind: "stickers".into(),
        ..StickerPack::default()
    }
}

/// The marks and the other words of the stickers of a set.
fn words_of(set: &tl::types::messages::StickerSet) -> Vec<Vec<String>> {
    let of = |doc: &i64| {
        let said = set.keywords.iter().find_map(|tl::enums::StickerKeyword::Keyword(k)| {
            (k.document_id == *doc).then(|| k.keyword.clone())
        });
        said.unwrap_or_default()
    };
    docs(set).iter().map(of).collect()
}

#[tokio::test]
async fn one_source_pack_is_one_set() {
    let b = bench("copy-one");
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    let stickers = b.stickers([20, 21, 20, 22]);
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.unwrap();
    assert_eq!(remote, "501");
    // All of them in one request, and then on the user's other devices.
    assert_eq!(asked(&link), ["list", "upload", "upload", "upload", "create", "install"]);
    let sets = lock(&sets);
    let set = &sets.sets[0];
    assert_eq!((sets.sets.len(), info(set).title.as_str(), docs(set)), (1, "Cats", vec![1001, 1002, 1003]));
    // Each says which file it is, and the first one which pack this is.
    let source = format!("src{}", mirror::source_of("whatsapp:cats"));
    let marks = [0, 1, 3].map(|i| stickers[i].id[..32].to_string());
    let [first, second, third] = marks;
    assert_eq!(words_of(set), [vec![first, source], vec![second], vec![third]]);
    let kept = b.shared.store.own_packs().unwrap().remove(0);
    assert_eq!((kept.part, kept.set, kept.count, kept.title.as_str()), (1, Some((501, 502)), 3, "Cats"));
    assert_eq!(b.shared.store.mirrored(&stickers[3].id).unwrap(), Some((1003, 501)));
    // It is not one of the packs of the account.
    b.shared.on_packs(PackKind::Stickers, std::slice::from_ref(&set.set));
    assert!(b.library().is_empty());
}

#[tokio::test]
async fn a_hundred_and_fifty_are_two_parts() {
    let b = bench("copy-parts");
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers(20..170)).await.unwrap();
    assert_eq!(remote, "501+502");
    let made: Vec<_> = lock(&sets).sets.iter().rev().map(|s| (info(s).title.clone(), docs(s).len())).collect();
    assert_eq!(made, [("Cats".to_string(), 120), ("Cats 2".to_string(), 30)]);
    assert_eq!(asked(&link).iter().filter(|what| **what == "create").count(), 2);

    // Less than it was: the second part goes.
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers(20..23)).await;
    assert_eq!((remote.unwrap().as_str(), lock(&sets).sets.len()), ("501", 1));
    assert_eq!(docs(&lock(&sets).sets[0]).len(), 3);
}

#[tokio::test]
async fn the_short_name_says_nothing() {
    let b = bench("copy-name");
    let sets = server(Vec::new());
    b.shared.set_link(Some(serving(&sets, willing)));
    for id in ["whatsapp:cats", "whatsapp:dogs"] {
        let pack = StickerPack { id: id.into(), ..foreign("Cats of Ana") };
        mirror::copy_pack(&b.shared, &pack, &b.stickers([20])).await.unwrap();
    }
    let names: Vec<String> = lock(&sets).sets.iter().map(|s| info(s).short_name.clone()).collect();
    assert!(names.len() == 2 && names[0] != names[1]);
    for name in names {
        let random = name.strip_prefix("confluence_").unwrap();
        assert!(random.len() >= 16 && random.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
        assert!(!name.contains("cats") && !name.contains("ana"));
    }
}

#[tokio::test]
async fn a_lost_answer_is_found_by_name() {
    let b = bench("copy-lost");
    let sets = server(Vec::new());
    // The set is made, and nobody hears of it.
    let (lost, server) = (Arc::new(AtomicBool::new(false)), sets.clone());
    let link = serving(&sets, move |r| {
        if !is_a::<sets::CreateStickerSet>(r) {
            return None;
        }
        if lost.swap(true, Ordering::Relaxed) {
            return Some(rpc(400, "PACK_SHORT_NAME_OCCUPIED"));
        }
        lock(&server).answer(r).unwrap();
        Some(Asked::Dropped("the line is gone"))
    });
    b.shared.set_link(Some(link.clone()));
    let stickers = b.stickers([20, 21]);
    assert!(mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.is_err());
    let kept = b.shared.store.own_packs().unwrap().remove(0);
    assert_eq!((kept.set, kept.short_name.clone()), (None, info(&lock(&sets).sets[0]).short_name.clone()));
    asked(&link);
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.unwrap();
    assert_eq!((remote.as_str(), lock(&sets).sets.len()), ("501", 1));
    assert_eq!(asked(&link), ["create", "read", "install"]);
    assert_eq!(b.shared.store.own_packs().unwrap()[0].set, Some((501, 502)));
}

#[tokio::test]
async fn a_second_run_adds_only_the_new_one() {
    let b = bench("copy-again");
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers([20, 21])).await.unwrap();
    asked(&link);
    mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers([20, 21])).await.unwrap();
    assert_eq!(asked(&link), ["read"]);
    mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers([20, 21, 22])).await.unwrap();
    assert_eq!(asked(&link), ["read", "upload", "add"]);
    // The first one leaves, the others change places, and the title changes.
    let remote = mirror::copy_pack(&b.shared, &foreign("Kittens"), &b.stickers([22, 21])).await.unwrap();
    assert_eq!((remote.as_str(), asked(&link)), ("501", vec!["read", "remove", "rename", "move", "describe"]));
    let sets = lock(&sets);
    assert_eq!((info(&sets.sets[0]).title.as_str(), docs(&sets.sets[0])), ("Kittens", vec![1003, 1002]));
    // Other devices still know which pack it is.
    let source = format!("src{}", mirror::source_of("whatsapp:cats"));
    assert_eq!(words_of(&sets.sets[0])[0][1], source);
}

#[tokio::test]
async fn another_device_recognises_the_source() {
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    let one = bench("copy-device-one");
    one.shared.set_link(Some(link.clone()));
    let remote = mirror::copy_pack(&one.shared, &foreign("Cats"), &one.stickers([20, 21])).await.unwrap();
    asked(&link);

    let two = bench("copy-device-two");
    two.shared.set_link(Some(link.clone()));
    let same = mirror::copy_pack(&two.shared, &foreign("Cats"), &two.stickers([20, 21])).await.unwrap();
    assert_eq!((same, lock(&sets).sets.len()), (remote, 1));
    let did = asked(&link);
    assert!(did.iter().all(|what| ["list", "read"].contains(what)), "{did:?}");
    let kept = two.shared.store.own_packs().unwrap();
    assert!(kept.len() == 1 && kept[0].source == mirror::source_of("whatsapp:cats"));
}

#[tokio::test]
async fn the_refused_one_is_left_out() {
    let b = bench("copy-refused");
    let sets = server(Vec::new());
    // The server takes no document that came up second.
    let is_bad = |item: &tl::enums::InputStickerSetItem| {
        let tl::enums::InputStickerSetItem::Item(item) = item;
        matches!(&item.document, tl::enums::InputDocument::Document(d) if d.id == 1002)
    };
    let link = serving(&sets, move |r| {
        let bad = if is_a::<sets::CreateStickerSet>(r) {
            read::<sets::CreateStickerSet>(r).stickers.iter().any(is_bad)
        } else {
            is_a::<sets::AddStickerToSet>(r) && is_bad(&read::<sets::AddStickerToSet>(r).sticker)
        };
        bad.then(|| rpc(400, "STICKER_PNG_DIMENSIONS"))
    });
    b.shared.set_link(Some(link.clone()));
    let stickers = b.stickers([20, 21, 22]);
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.unwrap();
    assert_eq!((remote.as_str(), docs(&lock(&sets).sets[0])), ("501", vec![1001, 1003]));
    assert_eq!(b.shared.store.mirrored(&stickers[1].id).unwrap(), None);

    // Nothing of a pack taken is a refusal of the pack.
    let all = serving(&sets, |r| is_a::<sets::CreateStickerSet>(r).then(|| rpc(400, "STICKER_PNG_DIMENSIONS")));
    b.shared.set_link(Some(all));
    let dogs = StickerPack { id: "whatsapp:dogs".into(), ..foreign("Dogs") };
    assert_eq!(refused(mirror::copy_pack(&b.shared, &dogs, &b.stickers([30])).await), words::PACK_NOT_TAKEN);
}

#[tokio::test]
async fn only_sticker_packs_of_others_are_copied() {
    let b = bench("copy-kinds");
    let link = serving(&server(Vec::new()), willing);
    b.shared.set_link(Some(link.clone()));
    let stickers = b.stickers([20]);
    for kind in ["emoji", "masks"] {
        let pack = StickerPack { kind: kind.into(), ..foreign("Faces") };
        assert_eq!(refused(mirror::copy_pack(&b.shared, &pack, &stickers).await), words::PACK_NOT_COPIED);
    }
    b.list(&[7]);
    let here = StickerPack { on: Vec::new(), ..b.pack(7) };
    assert_eq!(refused(mirror::copy_pack(&b.shared, &here, &stickers).await), words::PACK_IS_HERE);
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn a_long_pause_stops_the_copies() {
    let b = bench("copy-pause");
    let link =
        serving(&server(Vec::new()), |r| is_a::<sets::CreateStickerSet>(r).then(|| rpc(420, "FLOOD_WAIT_7200")));
    b.shared.set_link(Some(link.clone()));
    let wait = |e: anyhow::Error| e.downcast_ref::<RetryAfter>().unwrap().0.as_secs();
    let stickers = b.stickers([20]);
    let pack = foreign("Cats");
    let copy = || mirror::copy_pack(&b.shared, &pack, &stickers);
    assert_eq!(wait(copy().await.unwrap_err()), 7200);
    asked(&link);
    // The next one hears it without anything being asked.
    assert!((7100..=7200).contains(&wait(copy().await.unwrap_err())));
    assert!(asked(&link).is_empty());
}

#[tokio::test]
async fn only_own_copies_can_be_deleted() {
    let b = bench("copy-delete");
    // The user made this one by hand, and somebody else that one.
    let mine = tl::types::StickerSet { creator: true, ..header(7, "Mine") };
    let sets = server(vec![contents(mine, &[4]), contents(header(8, "Pack 8"), &[5])]);
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    for remote in ["7", "8", "404", "", "x", "7+8"] {
        assert_eq!(refused(mirror::remove_pack(&b.shared, remote).await), words::PACK_NOT_OURS, "{remote}");
    }
    let copy = mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers([20])).await.unwrap();
    assert_eq!(refused(mirror::remove_pack(&b.shared, &format!("{copy}+7")).await), words::PACK_NOT_OURS);
    assert!(!asked(&link).contains(&"delete"));
    mirror::remove_pack(&b.shared, &copy).await.unwrap();
    assert_eq!(asked(&link), ["delete"]);
    assert_eq!(lock(&sets).sets.iter().map(|s| info(s).id).collect::<Vec<_>>(), [7, 8]);
}

#[tokio::test]
async fn both_parts_go() {
    let b = bench("copy-both");
    let sets = server(Vec::new());
    b.shared.set_link(Some(serving(&sets, willing)));
    let stickers = b.stickers(20..150);
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.unwrap();
    assert_eq!((remote.as_str(), lock(&sets).sets.len()), ("501+502", 2));
    mirror::remove_pack(&b.shared, &remote).await.unwrap();
    assert!(lock(&sets).sets.is_empty() && b.shared.store.own_packs().unwrap().is_empty());
    assert!(stickers.iter().all(|s| b.shared.store.mirrored(&s.id).unwrap().is_none()));
}

#[tokio::test]
async fn a_deletion_that_was_cut_short_goes_on() {
    let b = bench("copy-cut-short");
    let sets = server(Vec::new());
    let deletions = AtomicUsize::new(0);
    // The second one has to wait.
    let link = serving(&sets, move |r| {
        let is_second = is_a::<sets::DeleteStickerSet>(r) && deletions.fetch_add(1, Ordering::Relaxed) == 1;
        is_second.then(|| rpc(420, "FLOOD_WAIT_40"))
    });
    b.shared.set_link(Some(link.clone()));
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers(20..150)).await.unwrap();
    assert_eq!(remote, "501+502");
    // The last ones there is room for.
    for part in 0..98 {
        let set = Some((600 + i64::from(part), 1));
        let other = OwnPack { source: "other".into(), part, set, ..OwnPack::default() };
        b.shared.store.save_own_pack(&other).unwrap();
    }
    assert!(!mirror::has_room(&b.shared));
    assert_eq!(pause(mirror::remove_pack(&b.shared, &remote).await), Duration::from_secs(40));
    assert!(mirror::has_room(&b.shared) && lock(&sets).sets.len() == 1);
    asked(&link);
    mirror::remove_pack(&b.shared, &remote).await.unwrap();
    assert_eq!(asked(&link), ["delete"]);
    assert!(lock(&sets).sets.is_empty());
    // Its answer may have been lost.
    mirror::remove_pack(&b.shared, &remote).await.unwrap();
    assert!(asked(&link).is_empty());
    // What was never made here is still nobody's to delete.
    assert_eq!(refused(mirror::remove_pack(&b.shared, "501+7").await), words::PACK_NOT_OURS);
}

#[tokio::test]
async fn a_set_deleted_by_hand_is_fine() {
    let b = bench("copy-by-hand");
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &b.stickers([20])).await.unwrap();
    lock(&sets).sets.clear();
    mirror::remove_pack(&b.shared, &remote).await.unwrap();
    assert!(b.shared.store.own_packs().unwrap().is_empty());
}

#[tokio::test]
async fn the_last_sticker_takes_the_copy_with_it() {
    let b = bench("copy-last");
    let sets = server(Vec::new());
    let link = serving(&sets, willing);
    b.shared.set_link(Some(link.clone()));
    let stickers = b.stickers([20, 21]);
    let remote = mirror::copy_pack(&b.shared, &foreign("Cats"), &stickers).await.unwrap();
    asked(&link);
    mirror::remove(&b.shared, &link, Path::new(&stickers[0].path)).await.unwrap();
    assert_eq!((asked(&link), docs(&lock(&sets).sets[0])), (vec!["read", "remove"], vec![1002]));
    mirror::remove(&b.shared, &link, Path::new(&stickers[1].path)).await.unwrap();
    assert_eq!(asked(&link), ["read", "delete"]);
    assert!(lock(&sets).sets.is_empty() && b.shared.store.own_packs().unwrap().is_empty());
    // Whoever wants the copy deleted then has it so.
    mirror::remove_pack(&b.shared, &remote).await.unwrap();
    assert!(asked(&link).is_empty());
}

// The other lists

fn with_cover(set: tl::types::StickerSet, cover: i64) -> tl::enums::StickerSetCovered {
    let cover = member(cover, set.id).into();
    tl::types::StickerSetCovered { set: set.into(), cover }.into()
}

/// A connection to an account with one pack that is put away, one it made and
/// two of the other kinds.
fn with_lists() -> Link {
    let away = || tl::types::StickerSet { archived: true, ..header(21, "Away") };
    let mine = || tl::types::StickerSet { creator: true, ..header(22, "Mine") };
    let all = |sets| said::AllStickers::Stickers(tl::types::messages::AllStickers { hash: 5, sets }).to_bytes();
    scripted(move |_, r| {
        Ok(if is_a::<api::GetMyStickers>(r) {
            let sets = vec![with_cover(mine(), 220)];
            said::MyStickers::Stickers(tl::types::messages::MyStickers { count: 1, sets }).to_bytes()
        } else if is_a::<api::GetArchivedStickers>(r) {
            let asked: api::GetArchivedStickers = read(r);
            let both = vec![with_cover(away(), 210), tl::types::StickerSetNoCovered { set: mine().into() }.into()];
            archived(if asked.masks || asked.emojis { Vec::new() } else { both })
        } else if is_a::<api::GetEmojiStickers>(r) {
            all(vec![tl::types::StickerSet { emojis: true, ..header(23, "Faces") }.into()])
        } else {
            all(vec![tl::types::StickerSet { masks: true, ..header(24, "Hats") }.into()])
        })
    })
}

#[tokio::test]
async fn each_list_has_its_folder() {
    let b = bench("lists");
    let link = with_lists();
    for list in [List::Mine, List::Emoji, List::Masks] {
        packs::read_other_list(&b.shared, &link, list).await.unwrap();
    }
    assert_eq!([22, 23, 24].map(|id| b.pack(id).folder), ["mine", "emoji", "masks"]);
    assert_eq!([22, 23, 24].map(|id| b.pack(id).kind), ["stickers", "emoji", "masks"]);
    packs::read_other_list(&b.shared, &link, List::Archived).await.unwrap();
    assert_eq!((b.pack(21).folder.as_str(), b.pack(21).archived), ("archived", true));
    // What is in them is not read for that.
    assert!(!asked(&link).contains(&"read"));
    // They are asked for once an hour, when somebody uses them.
    let mut b = b;
    b.queued();
    packs::packs_wanted(&b.shared);
    let first = b.queued();
    for list in [List::Mine, List::Archived, List::Emoji, List::Masks] {
        assert!(first.contains(&stickers::Errand::List(list)));
    }
    packs::packs_wanted(&b.shared);
    assert!(!b.queued().iter().any(|errand| matches!(errand, stickers::Errand::List(_))));
}

#[tokio::test]
async fn a_pack_in_two_lists_is_one() {
    let b = bench("lists-both");
    let link = with_lists();
    for list in [List::Mine, List::Archived, List::Mine] {
        packs::read_other_list(&b.shared, &link, list).await.unwrap();
    }
    let told = b.pack(22);
    assert_eq!((told.folder.as_str(), told.owned, told.archived), ("archived", true, true));
    let known: Vec<i64> = b.shared.store.packs().unwrap().iter().map(|p| p.id).collect();
    assert_eq!(known.iter().filter(|id| **id == 22).count(), 1);
    // Told once with each thing that was learned about it.
    assert_eq!(b.library().iter().filter(|line| *line == "pack telegram:22").count(), 2);
}

#[tokio::test]
async fn covered_kinds_give_an_icon() {
    let b = bench("lists-icons");
    let answer = || {
        let away = |id| tl::enums::StickerSet::from(tl::types::StickerSet { archived: true, ..header(id, "Away") });
        let covers = vec![member(320, 32).into(), member(321, 32).into()];
        let full = contents(header(33, "Away"), &[330, 331]);
        archived(vec![
            tl::types::StickerSetCovered { set: away(31), cover: member(310, 31).into() }.into(),
            tl::types::StickerSetMultiCovered { set: away(32), covers }.into(),
            tl::types::StickerSetFullCovered {
                set: away(33),
                packs: Vec::new(),
                keywords: Vec::new(),
                documents: full.documents,
            }
            .into(),
            tl::types::StickerSetNoCovered { set: away(34) }.into(),
        ])
    };
    let link = Arc::new(scripted(move |_, r| {
        let asked = is_a::<api::GetArchivedStickers>(r).then(|| read::<api::GetArchivedStickers>(r));
        Ok(match asked {
            None => file_of(r),
            Some(asked) if asked.masks || asked.emojis => archived(Vec::new()),
            Some(_) => answer(),
        })
    }));
    packs::read_other_list(&b.shared, &link, List::Archived).await.unwrap();
    let thumb = |id| b.shared.store.pack(id).unwrap().unwrap().thumb;
    assert_eq!([31, 32, 33, 34].map(thumb), [Some(310), Some(320), Some(330), None]);
    while let Some(Download::Icon(id)) = stickers::next_download(&b.shared) {
        packs::fetch_icon(&b.shared, link.clone(), id).await.unwrap();
    }
    let icons = [31, 32, 33, 34].map(|id| b.pack(id).icon.is_some());
    assert_eq!(icons, [true, true, true, false]);
    // Those are not stickers of the user's.
    assert_eq!(stickers::next_download(&b.shared), None);
    assert!(lock(&b.host.stickers).is_empty());
}

// Custom emoji

/// A custom emoji.
fn emoji_doc(id: i64, set: i64) -> tl::types::Document {
    let of_set = tl::types::InputStickerSetId { id: set, access_hash: set + 1 }.into();
    let emoji = tl::types::DocumentAttributeCustomEmoji {
        free: false,
        text_color: id % 2 == 1,
        alt: "🎉".into(),
        stickerset: of_set,
    };
    doc(id, "image/webp", vec![emoji.into()])
}

/// A message with a custom emoji in its text.
fn with_emoji(id: i32, document_id: i64) -> tl::types::Message {
    let entity = tl::types::MessageEntityCustomEmoji { offset: 3, length: 2, document_id };
    tl::types::Message { entities: Some(vec![entity.into()]), ..text(id, ANA, "hi 🎉") }
}

/// A server that has the custom emoji up to this number.
fn with_faces(last: i64) -> Arc<Link> {
    Arc::new(scripted(move |_, r| {
        if is_a::<upload::GetFile>(r) {
            return Ok(file_of(r));
        } else if !is_a::<api::GetCustomEmojiDocuments>(r) {
            return Err(rpc(400, "METHOD_INVALID"));
        }
        let ids = read::<api::GetCustomEmojiDocuments>(r).document_id;
        let known = ids.into_iter().filter(|id| *id <= last).map(|id| emoji_doc(id, 7).into());
        Ok(known.collect::<Vec<tl::enums::Document>>().to_bytes())
    }))
}

/// The numbers of each request for custom emoji.
fn faces_asked(link: &Link) -> Vec<Vec<i64>> {
    let requests = link.asked();
    let faces = requests.iter().filter(|r| is_a::<api::GetCustomEmojiDocuments>(r));
    faces.map(|r| read::<api::GetCustomEmojiDocuments>(r).document_id).collect()
}

/// Has the chat with Ana on screen.
async fn look(b: &Bench) {
    focus::watch(&b.shared, Some(ANA.into()));
    tokio::time::sleep(Duration::from_millis(20)).await;
}

#[tokio::test]
async fn ids_are_asked_together() {
    let mut b = bench("emoji-together");
    look(&b).await;
    b.queued();
    for n in 0..130 {
        b.live(with_emoji(100 + n, 900 + i64::from(n)));
    }
    // One errand a moment later, however many are wanted.
    let errand = tokio::time::timeout(Duration::from_secs(5), b.stickers.recv()).await.unwrap();
    assert_eq!(errand, Some(stickers::Errand::Emoji));
    assert!(b.queued().is_empty());
    let link = with_faces(2000);
    emoji::ask(&b.shared, &link).await.unwrap();
    let asked = faces_asked(&link);
    assert_eq!(asked.iter().map(Vec::len).collect::<Vec<_>>(), [100, 30]);
    // And only once.
    emoji::ask(&b.shared, &link).await.unwrap();
    assert!(faces_asked(&link).is_empty());
}

#[tokio::test]
async fn a_message_is_shown_again_when_its_emoji_arrives() {
    let mut b = bench("emoji-arrives");
    // Out of the library, custom emoji are shown all the same.
    b.shared.set_imports_stickers(false);
    look(&b).await;
    let loved = tl::types::ReactionCustomEmoji { document_id: 901 }.into();
    let results = vec![tl::types::ReactionCount { chosen_order: None, reaction: loved, count: 2 }.into()];
    let reactions = Some(reaction_list(false, results));
    b.live(tl::types::Message { reactions, ..with_emoji(10, 900) });
    let shown = |b: &Bench, id| {
        let m = b.message(ANA, id).unwrap();
        (m.entities[0].value.clone(), m.reactions.first().and_then(|r| r.picture.clone()))
    };
    let before = b.message(ANA, 10).unwrap();
    assert_eq!((shown(&b, 10), before.entities[0].emoji.as_deref()), ((None, None), Some("emoji:900")));
    let link = with_faces(2000);
    b.work(&link);
    let both = async {
        while !matches!(shown(&b, 10), (Some(_), Some(_))) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), both).await.unwrap();
    let (written, reacted) = shown(&b, 10);
    let (written, reacted) = (written.unwrap(), reacted.unwrap());
    assert!(written != reacted && Path::new(&written).exists() && Path::new(&reacted).exists());
    // Nothing of that is for the library.
    assert!(lock(&b.host.stickers).is_empty());
    // The next message has it from the start.
    link.asked();
    b.live(with_emoji(11, 900));
    assert_eq!(shown(&b, 11).0, Some(written));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(link.asked().is_empty());
}

#[tokio::test]
async fn off_screen_asks_nothing() {
    let mut b = bench("emoji-off-screen");
    b.live(with_emoji(10, 900));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!b.queued().contains(&stickers::Errand::Emoji));
    assert!(b.shared.store.unknown_emoji().unwrap().is_empty());
    // They are asked for when the chat comes on screen, as far back as the
    // fifty newest messages go.
    for n in 0..50 {
        b.live(with_emoji(11 + n, 901 + i64::from(n)));
    }
    look(&b).await;
    let mut wanted = b.shared.store.unknown_emoji().unwrap();
    wanted.sort_unstable();
    assert_eq!(wanted, (901..951).collect::<Vec<_>>());
}

#[tokio::test]
async fn what_a_chat_allows_is_shown_with_its_pictures() {
    let mut b = bench("emoji-allowed");
    b.in_channel(in_channel(10, 9, "hi"));
    let custom = tl::types::ReactionCustomEmoji { document_id: 900 }.into();
    let reactions = vec![tl::types::ReactionEmoji { emoticon: "👍".into() }.into(), custom];
    let some = tl::types::ChatReactionsSome { reactions }.into();
    let full = tl::types::ChannelFull { available_reactions: Some(some), ..channel_full(9) };
    info::keep(&b.shared, channel(9), &Full::Channel(Box::new(full))).unwrap();
    b.shared.update_known_chat(channel(9), |_| {});
    let limits = |b: &Bench| b.chat(channel(9)).unwrap().limits.unwrap();
    assert_eq!(limits(&b).reactions, Some(vec!["👍".to_string(), "emoji:900".into()]));
    assert!(limits(&b).reaction_pictures.is_empty());
    b.work(&with_faces(2000));
    focus::watch(&b.shared, Some(channel(9).into()));
    let shown = async {
        while limits(&b).reaction_pictures.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), shown).await.unwrap();
    let pictures = limits(&b).reaction_pictures;
    assert!(pictures.len() == 1 && pictures[0].0 == "emoji:900" && Path::new(&pictures[0].1).exists());
}

#[tokio::test]
async fn an_unknown_id_is_not_asked_forever() {
    let b = bench("emoji-unknown");
    look(&b).await;
    let link = with_faces(0);
    for n in 0..5 {
        b.live(with_emoji(10 + n, 900));
        emoji::ask(&b.shared, &link).await.unwrap();
    }
    assert_eq!(faces_asked(&link), [[900], [900], [900]]);
}

#[tokio::test]
async fn an_emoji_of_the_panel_finds_its_document() {
    let b = bench("emoji-panel");
    // The same picture as a sticker and in a pack of custom emoji.
    let sticker = b.sticker(20);
    let faces = tl::types::StickerSet { emojis: true, ..header(7, "Faces") };
    b.shared.on_packs(PackKind::Emoji, &[faces.clone().into()]);
    let documents = vec![emoji_doc(900, 7).into()];
    b.shared.on_pack(&tl::types::messages::StickerSet { documents, ..contents(faces, &[]) });
    favorites(&b, &[4], Missing::Removed);
    for doc in [4, 900] {
        b.shared.store.set_sticker_file(doc, &sticker.id, &sticker.path).unwrap();
    }
    let name = |name: String| {
        let entity = TextEntity { kind: "emoji".into(), start: 0, len: 1, emoji: Some(name), ..TextEntity::default() };
        crate::entities::sent(&b.shared, "🎉", &[entity], true)
    };
    let sent = name(format!("emoji:{}", sticker.id)).unwrap();
    assert!(matches!(&sent[..], [tl::enums::MessageEntity::CustomEmoji(e)] if e.document_id == 900));
    // One that nothing here is goes as the character it stands for.
    assert!(name(format!("emoji:{}", "0".repeat(64))).is_none());
}

// The way from the service

#[tokio::test]
async fn packs_are_served() {
    let sets = server(vec![contents(header(1, "Pack 1"), &[11]), contents(header(2, "Pack 2"), &[21])]);
    let server = sets.clone();
    let (_dir, telegram, link) = served("served-packs", move |r| lock(&server).answer(r));
    // The other lists are not asked for: this server has nothing in them.
    lists_read_at(telegram.shared(), now_ms());
    packs::read_list(telegram.shared(), &link, PackKind::Stickers).await.unwrap();
    link.asked();
    telegram.archive_pack("telegram:1", true).await.unwrap();
    telegram.order_packs(&["telegram:2".into()]).await.unwrap();
    telegram.remove_recent_sticker(None).await.unwrap();
    telegram.install_pack("telegram:2", false).await.unwrap();
    let did: Vec<_> = asked(&link).into_iter().filter(|what| *what != "other").collect();
    assert_eq!(did, ["install", "clear", "uninstall"]);
    assert_eq!(refused(telegram.unmirror_pack("1").await), words::PACK_NOT_OURS);
    let emoji = StickerPack { kind: "emoji".into(), ..StickerPack::default() };
    assert_eq!(refused(telegram.mirror_pack(&emoji, &[]).await), words::PACK_NOT_COPIED);
    // The lane of the backend brings what somebody opens.
    telegram.fetch_pack("telegram:1").await.unwrap();
    assert!(stickers::file(telegram.shared(), 11).exists());
}
