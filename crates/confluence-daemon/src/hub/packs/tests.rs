use std::ops::Range;

use serde_json::json;

use super::*;
use crate::hub::tests::{Fake, hub, hub_on, link, set, set_state, sticker, stored, told, until};
use crate::stickers::tests::{ENV, Folder, png, scratch};

const TELEGRAM: Protocol = Protocol::Telegram;
const WHATSAPP: Protocol = Protocol::Whatsapp;

/// One that takes a pack as one.
fn with_packs() -> Arc<Fake> {
    let fake = Fake::with_sets();
    *lock(&fake.caps) = vec![cap::PACKS.into(), cap::PACKS_OWN.into()];
    Arc::new(fake)
}

/// A pack of Telegram with this many stickers.
fn pack(n: u32, count: u32) -> StickerPack {
    StickerPack {
        id: format!("telegram:{n}"),
        title: format!("Pack {n}"),
        origin: Some(TELEGRAM),
        folder: "installed".into(),
        position: n,
        count,
        kind: packs::STICKERS.into(),
        ..StickerPack::default()
    }
}

/// An account tells of some stickers of a pack. Returns their ids.
fn report(hub: &Hub, dir: &Folder, account: &str, pack: &StickerPack, places: Range<u32>) -> Vec<String> {
    for place in places {
        let file = dir.join(format!("{}-{place}.png", pack.position));
        std::fs::write(&file, png([pack.position as u8, place as u8 + 1, 0, 255], 8, 8)).unwrap();
        let info = StickerInfo { pack: Some(pack.title.clone()), pack_id: Some(pack.id.clone()), position: place, ..Default::default() };
        hub.sync_sticker(account, &file, info);
    }
    lock(&hub.store).members(Some(&pack.id)).unwrap().into_iter().map(|m| m.sticker).collect()
}

/// A Telegram account that has these packs, with all of their stickers here.
fn telegram(hub: &Hub, dir: &Folder, packs: &[StickerPack]) -> Arc<Fake> {
    let fake = with_packs();
    link(hub, "telegram-1", TELEGRAM, Some(fake.clone()));
    for pack in packs {
        hub.sync_pack("telegram-1", pack.clone());
        report(hub, dir, "telegram-1", pack, 0..pack.count);
    }
    fake
}

fn shown(reply: Reply) -> (Vec<StickerPack>, Vec<StickerFolder>) {
    match reply {
        Reply::StickerPacks { packs, folders, .. } => (packs, folders),
        other => panic!("{other:?}"),
    }
}

fn seen(hub: &Hub, pack: &StickerPack) -> StickerPack {
    shown(hub.sticker_packs().unwrap()).0.into_iter().find(|p| p.id == pack.id).unwrap_or_else(|| panic!("no {}", pack.id))
}

/// How a pack is on a network: the state, the count and the reason.
fn on(hub: &Hub, pack: &StickerPack, network: Protocol) -> (PackState, u32, Option<String>) {
    let on = seen(hub, pack).on.into_iter().find(|on| on.network == network).unwrap();
    (on.state, on.count, on.reason)
}

fn is(state: PackState, count: u32) -> (PackState, u32, Option<String>) {
    (state, count, None)
}

fn folders(hub: &Hub) -> Vec<String> {
    shown(hub.sticker_packs().unwrap()).1.into_iter().map(|f| f.id).collect()
}

async fn put(hub: &Hub, pack: &StickerPack, network: Protocol, present: bool) -> Reply {
    hub.handle(Request::SetPackNetwork { pack: Some(pack.id.clone()), folder: None, network, present }).await
}

async fn put_folder(hub: &Hub, folder: &str, network: Protocol, present: bool) -> Reply {
    hub.handle(Request::SetPackNetwork { pack: None, folder: Some(folder.into()), network, present }).await
}

fn refusal(reply: Reply) -> String {
    match reply {
        Reply::Error { message } => message,
        other => panic!("{other:?}"),
    }
}

/// Nothing is left to be done anywhere.
async fn all_done(hub: &Hub) {
    let is_idle = || {
        let is_at_work = !lock(&hub.packs.at_work).is_empty() || !hub.settle_packs().is_empty();
        !is_at_work && lock(&hub.store).removals(None).unwrap().is_empty()
    };
    until("the end of it", is_idle).await;
}

#[test]
fn the_sentences_can_be_translated() {
    let texts = include_str!("../../../TEXTS.md");
    for said in [NO_PACK, NO_FOLDER, NO_NAME, BAD_PACK_NAME, NOT_WANTED, NOT_HERE, BROKE_OFF, KEEPS_TO_ITS_OWN, NOBODY_THERE] {
        assert!(texts.contains(&format!("\n{said}\t")), "{said}");
    }
}

#[tokio::test]
async fn have_follows_the_library() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-have");
    link(&hub, "telegram-1", TELEGRAM, Some(with_packs()));
    let cats = pack(1, 4);
    // What its account says of that does not count.
    hub.sync_pack("telegram-1", StickerPack { have: 4, icon: Some("/nowhere.webp".into()), ..cats.clone() });
    let known = seen(&hub, &cats);
    assert_eq!((known.have, known.count, known.icon, known.folder.as_str()), (0, 4, None, "installed"));
    let ids = report(&hub, &dir, "telegram-1", &cats, 0..3);
    let known = seen(&hub, &cats);
    assert_eq!((known.have, known.count), (3, 4));
    let stickers = hub.sticker_list().unwrap();
    let first = stickers.iter().find(|s| s.id == ids[0]).unwrap();
    // The first one stands for a pack whose cover is not here.
    assert_eq!(known.icon.as_ref(), Some(&first.path));
    assert_eq!((first.pack_id.as_deref(), first.pack.as_deref(), first.position), (Some("telegram:1"), Some("Pack 1"), 0));
    let cover = dir.join("cover.webp");
    std::fs::write(&cover, "cover").unwrap();
    hub.sync_pack("telegram-1", StickerPack { icon: Some(cover.to_string_lossy().into()), ..cats.clone() });
    assert_eq!(seen(&hub, &cats).icon.as_deref(), cover.to_str());

    // A file that is gone is not here, and one the user removed is not missed.
    std::fs::remove_file(&first.path).unwrap();
    assert_eq!((seen(&hub, &cats).have, seen(&hub, &cats).count), (2, 4));
    hub.handle(Request::RemoveSticker { sticker: ids[1].clone() }).await;
    assert_eq!((seen(&hub, &cats).have, seen(&hub, &cats).count), (1, 3));
    // Told again, it stays out.
    report(&hub, &dir, "telegram-1", &cats, 1..2);
    assert_eq!((seen(&hub, &cats).have, seen(&hub, &cats).count), (1, 3));
    // Nothing new is no news.
    tokio::time::sleep(3 * TELL).await;
    let mut events = hub.subscribe();
    hub.sync_pack("telegram-1", StickerPack { have: 2, icon: Some(cover.to_string_lossy().into()), ..cats.clone() });
    report(&hub, &dir, "telegram-1", &cats, 2..3);
    tokio::time::sleep(3 * TELL).await;
    let news = told(&mut events, |e| matches!(e, Event::StickerPacks | Event::Stickers).then_some(()));
    assert!(news.is_empty());

    // Another title is that of its stickers as well.
    hub.sync_pack("telegram-1", StickerPack { title: "Cats".into(), ..cats.clone() });
    assert!(hub.sticker_list().unwrap().iter().all(|s| s.pack.as_deref() == Some("Cats")));
}

#[tokio::test]
async fn a_pack_alias_is_private_persistent_and_independent_of_the_source_name() {
    let _guard = lock(&ENV);
    let dir = scratch("pack-alias");
    let start = || hub_on(Store::open(&dir.join("confluence.db")).unwrap(), &dir, outbox::Timing::default());
    let cats = StickerPack { short_name: Some("CatsByAna".into()), ..pack(1, 1) };
    let dogs = StickerPack { title: cats.title.clone(), ..pack(2, 1) };
    let alias = |name: Option<&str>| Request::SetPackAlias { pack: cats.id.clone(), name: name.map(Into::into) };
    {
        let hub = start();
        let fake = telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
        for bad in ["  ", "bad\nname", "a\0b", &"x".repeat(81)] {
            assert_eq!(refusal(hub.handle(alias(Some(bad))).await), BAD_PACK_NAME);
        }
        let missing = Request::SetPackAlias { pack: "unknown".into(), name: Some("Other".into()) };
        assert_eq!(refusal(hub.handle(missing).await), NO_PACK);
        assert!(matches!(hub.handle(alias(Some("  Mis gatos 🐈  "))).await, Reply::Ok));
        assert_eq!(seen(&hub, &cats).title, "Mis gatos 🐈");
        assert_eq!(seen(&hub, &dogs).title, dogs.title);
        hub.sync_pack("telegram-1", StickerPack { title: "Kittens".into(), ..cats.clone() });
        let shown = seen(&hub, &cats);
        assert_eq!(shown.short_name, cats.short_name);
        assert_eq!(shown.original_title.as_deref(), Some("Kittens"));
        assert_eq!(shown.title, "Mis gatos 🐈");
        let stickers = hub.sticker_list().unwrap();
        let first = stickers.iter().find(|s| s.pack_id.as_ref() == Some(&cats.id)).unwrap();
        assert_eq!(first.pack.as_deref(), Some("Mis gatos 🐈"));
        // Only the views know the alias, never the data used for a copy.
        let store = lock(&hub.store);
        assert_eq!(store.pack(&cats.id).unwrap().unwrap().pack.title, "Kittens");
        assert_eq!(store.sticker(&first.id).unwrap().unwrap().pack.as_deref(), Some("Kittens"));
        assert!(fake.asked().is_empty());
    }
    let hub = start();
    assert_eq!(seen(&hub, &cats).title, "Mis gatos 🐈");
    assert!(matches!(hub.handle(alias(None)).await, Reply::Ok));
    assert_eq!(seen(&hub, &cats).title, "Kittens");
    assert!(seen(&hub, &cats).original_title.is_none());
    assert!(lock(&hub.store).pack_aliases().unwrap().is_empty());
}

#[tokio::test]
async fn a_pack_dropped_elsewhere_keeps_the_users_stickers() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-dropped");
    let (cats, dogs, birds) = (pack(1, 2), pack(2, 1), pack(3, 1));
    telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
    hub.sync_pack("telegram-1", birds.clone());
    link(&hub, "whatsapp-1", WHATSAPP, Some(Arc::new(Fake::default())));
    tokio::spawn(hub.clone().sync_worker());
    let ids: Vec<String> = lock(&hub.store).members(Some(&cats.id)).unwrap().into_iter().map(|m| m.sticker).collect();
    hub.handle(Request::SetStickerFavorite { sticker: ids[0].clone(), favorite: true }).await;
    assert_eq!(on(&hub, &cats, TELEGRAM), is(PackState::Native, 2));
    assert_eq!(on(&hub, &cats, WHATSAPP), is(PackState::Absent, 0));

    hub.drop_pack("telegram-1", &cats.id);
    hub.drop_pack("telegram-1", &birds.id);
    let known = seen(&hub, &cats);
    assert_eq!((known.have, known.folder.as_str()), (2, "imported"));
    assert_eq!(on(&hub, &cats, TELEGRAM).0, PackState::Absent);
    // Only the favourite is still there.
    let networks = |id: &String| hub.sticker_list().unwrap().into_iter().find(|s| s.id == *id).unwrap().networks;
    assert!(networks(&ids[0]) == [TELEGRAM] && networks(&ids[1]).is_empty());
    // Of the other nothing was here, and nobody has it.
    assert!(!shown(hub.sticker_packs().unwrap()).0.iter().any(|p| p.id == birds.id));

    // The sync does not bring it back there in parts, but copies it elsewhere.
    hub.handle(Request::SetStickerSync { enabled: true }).await;
    until("the copies", || hub.sync_status().pending.iter().all(|p| p.count == 0)).await;
    assert_eq!(on(&hub, &cats, WHATSAPP), is(PackState::Copied, 2));
    assert!(networks(&ids[1]) == [WHATSAPP]);

    // The user installs it on the phone again.
    hub.sync_pack("telegram-1", cats.clone());
    assert_eq!((on(&hub, &cats, TELEGRAM), seen(&hub, &cats).folder), (is(PackState::Native, 2), "installed".into()));
    // It goes when nothing of it is left.
    hub.drop_pack("telegram-1", &cats.id);
    for id in &ids {
        hub.handle(Request::RemoveSticker { sticker: id.clone() }).await;
    }
    all_done(&hub).await;
    assert_eq!(shown(hub.sticker_packs().unwrap()).0.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), [dogs.id.as_str()]);
}

#[tokio::test]
async fn an_empty_folder_is_not_listed() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-folders");
    assert!(folders(&hub).is_empty());
    let (cats, dogs) = (pack(1, 1), StickerPack { owned: true, ..pack(2, 0) });
    telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
    assert_eq!(folders(&hub), ["installed", "mine"]);
    let loose = sticker(&hub, 200, |s| s.favorite = true);
    assert_eq!(folders(&hub), ["favourites", "installed", "mine", "loose"]);
    hub.handle(Request::RemoveSticker { sticker: loose.id }).await;

    let edit = |id: &str, name: Option<&str>| Request::EditStickerFolder { id: id.into(), name: name.map(Into::into) };
    let move_to = |pack: &StickerPack, folder: &str| Request::SetPackFolder { pack: pack.id.clone(), folder: folder.into() };
    tokio::time::sleep(3 * TELL).await;
    let mut events = hub.subscribe();
    let (_, all) = shown(hub.handle(edit("", Some(" For work "))).await);
    // Those of the user are there with nothing in them.
    let work = all.last().unwrap().clone();
    assert_eq!((work.name.as_deref(), work.fixed, all.len()), (Some("For work"), false, 3));
    assert!(work.id.starts_with("user:") && work.position > all[1].position && all[0].fixed && all[0].name.is_none());
    assert_eq!(told(&mut events, |e| matches!(e, Event::StickerPacks).then_some(())).len(), 1);
    let (moved, all) = shown(hub.handle(move_to(&cats, &work.id)).await);
    assert!(moved[0].folder == work.id && !all.iter().any(|f| f.id == "installed"));
    // It stays there whatever its account says of it.
    hub.sync_pack("telegram-1", StickerPack { archived: true, ..cats.clone() });
    assert_eq!(seen(&hub, &cats).folder, work.id);
    let (_, all) = shown(hub.handle(edit(&work.id, Some("Work"))).await);
    assert_eq!(all.last().unwrap().name.as_deref(), Some("Work"));

    // Back to its own one, by no name and by that of any that is always there.
    for back in ["", "installed"] {
        hub.handle(move_to(&cats, &work.id)).await;
        assert_eq!(shown(hub.handle(move_to(&cats, back)).await).0[0].folder, "archived");
    }
    hub.handle(move_to(&cats, &work.id)).await;
    let (packs, all) = shown(hub.handle(edit(&work.id, None)).await);
    assert!(packs[0].folder == "archived" && all.iter().all(|f| f.fixed));

    assert_eq!(refusal(hub.handle(move_to(&cats, &work.id)).await), NO_FOLDER);
    assert_eq!(refusal(hub.handle(move_to(&pack(9, 0), "")).await), NO_PACK);
    assert_eq!(refusal(hub.handle(edit(&work.id, Some("x"))).await), NO_FOLDER);
    assert_eq!(refusal(hub.handle(edit("installed", None)).await), NO_FOLDER);
    assert_eq!(refusal(hub.handle(edit("", Some("  "))).await), NO_NAME);
    assert_eq!(refusal(put_folder(&hub, &work.id, TELEGRAM, true).await), NO_FOLDER);
}

#[tokio::test]
async fn off_removes_every_part_and_excludes() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-off");
    let cats = pack(1, 3);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let (whatsapp, matrix) = (Arc::new(Fake::with_sets()), with_packs());
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let count = |fake: &Fake, what: &str| fake.asked().iter().filter(|asked| *asked == what).count();

    // One by one, where there is no other way, and as one where there is.
    let (now, _) = shown(put(&hub, &cats, WHATSAPP, true).await);
    assert_eq!(now[0].on.iter().find(|on| on.network == WHATSAPP).unwrap().state, PackState::Working);
    assert!(hub.is_busy(Duration::MAX));
    shown(put(&hub, &cats, Protocol::Matrix, true).await);
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), count(&whatsapp, "mirror")), (is(PackState::Copied, 3), 3));
    assert_eq!((on(&hub, &cats, Protocol::Matrix), matrix.asked()), (is(PackState::Copied, 3), vec!["copy telegram:1 with 3".to_string()]));
    // Each of its stickers is there for the interfaces.
    let all = hub.sticker_list().unwrap();
    assert!(all.iter().all(|s| s.networks.len() == 3 && s.mirrored_accounts.len() == 2), "{all:?}");
    assert!(!hub.is_busy(Duration::MAX));
    // Asked for again, there is nothing to do.
    put(&hub, &cats, WHATSAPP, true).await;
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!((whatsapp.asked().len(), matrix.asked().len()), (3, 1));

    put(&hub, &cats, WHATSAPP, false).await;
    put(&hub, &cats, Protocol::Matrix, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), count(&whatsapp, "unmirror")), (is(PackState::Excluded, 0), 3));
    assert_eq!((on(&hub, &cats, Protocol::Matrix), matrix.asked()[1].clone()), (is(PackState::Excluded, 0), "take off set-1".to_string()));
    assert!(hub.sticker_list().unwrap().iter().all(|s| s.networks == [TELEGRAM] && s.excluded.is_empty()));

    // What could not be taken off is there as before, and says why.
    put(&hub, &cats, Protocol::Matrix, true).await;
    put(&hub, &cats, WHATSAPP, true).await;
    all_done(&hub).await;
    matrix.says(Refused("Not that one".into()));
    whatsapp.says(Refused("Not this one".into()));
    put(&hub, &cats, Protocol::Matrix, false).await;
    put(&hub, &cats, WHATSAPP, false).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), (PackState::Copied, 3, Some("Not that one".into())));
    assert_eq!(on(&hub, &cats, WHATSAPP), (PackState::Copied, 1, Some("Not this one".into())));
    // Asked again, it goes.
    put(&hub, &cats, Protocol::Matrix, false).await;
    put(&hub, &cats, WHATSAPP, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, Protocol::Matrix), on(&hub, &cats, WHATSAPP)), (is(PackState::Excluded, 0), is(PackState::Excluded, 0)));
}

#[tokio::test]
async fn a_pack_is_installed_on_its_own_network() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-own-network");
    let cats = pack(1, 2);
    let telegram = telegram(&hub, &dir, std::slice::from_ref(&cats));
    link(&hub, "whatsapp-1", WHATSAPP, Some(Arc::new(Fake::default())));

    telegram.says(Refused("Not that one".into()));
    put(&hub, &cats, TELEGRAM, false).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, TELEGRAM), (PackState::Native, 2, Some("Not that one".into())));
    put(&hub, &cats, TELEGRAM, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, TELEGRAM), seen(&hub, &cats).have), (is(PackState::Excluded, 0), 2));
    put(&hub, &cats, TELEGRAM, true).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, TELEGRAM), seen(&hub, &cats).folder), (is(PackState::Native, 2), "installed".into()));
    assert_eq!(telegram.asked(), ["uninstall 1", "uninstall 1", "install 1"]);

    // With nobody there it can go, once somebody is, and cannot come.
    set_state(&hub, "telegram-1", AccountState::Offline);
    assert_eq!(refusal(put(&hub, &cats, TELEGRAM, true).await), NOBODY_THERE);
    put(&hub, &cats, TELEGRAM, false).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(on(&hub, &cats, TELEGRAM).0 == PackState::Working && telegram.asked().len() == 3 && !hub.is_busy(Duration::MAX));
    hub.set_state("telegram-1", AccountState::Online);
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, TELEGRAM), is(PackState::Excluded, 0));

    // Emoji are only of use on their own network.
    let emoji = StickerPack { kind: "emoji".into(), ..pack(2, 1) };
    hub.sync_pack("telegram-1", emoji.clone());
    assert_eq!(on(&hub, &emoji, WHATSAPP), (PackState::Refused, 0, Some(KEEPS_TO_ITS_OWN.into())));
    assert_eq!(on(&hub, &emoji, TELEGRAM), is(PackState::Native, 1));
    assert_eq!(refusal(put(&hub, &emoji, WHATSAPP, true).await), KEEPS_TO_ITS_OWN);
    assert_eq!(seen(&hub, &emoji).folder, "emoji");
    assert_eq!(refusal(put(&hub, &pack(9, 1), WHATSAPP, true).await), NO_PACK);
}

#[tokio::test]
async fn a_sticker_taken_out_stays_out_when_its_pack_is_switched_on() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-taken-out");
    let cats = pack(1, 3);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let (whatsapp, matrix) = (Arc::new(Fake::with_sets()), with_packs());
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let ids: Vec<String> = lock(&hub.store).members(Some(&cats.id)).unwrap().into_iter().map(|m| m.sticker).collect();
    let out = |id: &String, network| Request::UnfileSticker { sticker: id.clone(), network };
    let networks = |id: &String| hub.sticker_list().unwrap().into_iter().find(|s| s.id == *id).unwrap().networks;

    hub.handle(out(&ids[1], WHATSAPP)).await;
    hub.handle(out(&ids[1], Protocol::Matrix)).await;
    put(&hub, &cats, WHATSAPP, true).await;
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &cats, Protocol::Matrix)), (is(PackState::Copied, 2), is(PackState::Copied, 2)));
    assert!(networks(&ids[0]).len() == 3 && networks(&ids[1]) == [TELEGRAM]);
    assert!(matrix.asked().contains(&"copy telegram:1 with 2".to_string()));

    // Another one taken out of the copy of the whole: that is made again.
    hub.handle(out(&ids[0], Protocol::Matrix)).await;
    all_done(&hub).await;
    assert!(matrix.asked().contains(&"copy telegram:1 with 1".to_string()), "{:?}", matrix.asked());
    assert_eq!((on(&hub, &cats, Protocol::Matrix), networks(&ids[0])), (is(PackState::Copied, 1), vec![TELEGRAM, WHATSAPP]));
    // The same when it is put back, and when it leaves the library.
    hub.handle(Request::FileSticker { sticker: ids[0].clone(), network: Protocol::Matrix, favorite: false }).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Copied, 2));
    hub.handle(Request::RemoveSticker { sticker: ids[2].clone() }).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, Protocol::Matrix), on(&hub, &cats, WHATSAPP)), (is(PackState::Copied, 1), is(PackState::Copied, 1)));
    // With the last one gone there is no pack to keep.
    hub.handle(out(&ids[0], Protocol::Matrix)).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Absent, 0));
    assert!(matrix.asked().contains(&"take off set-4".to_string()), "{:?}", matrix.asked());
}

#[tokio::test]
async fn a_folder_is_one_job_per_pack() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-folder");
    let (cats, dogs, birds) = (pack(1, 1), pack(2, 1), pack(3, 1));
    let emoji = StickerPack { kind: "emoji".into(), ..pack(4, 1) };
    telegram(&hub, &dir, &[cats.clone(), dogs.clone(), birds.clone(), emoji.clone()]);
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let (_, all) = shown(hub.handle(Request::EditStickerFolder { id: String::new(), name: Some("Animals".into()) }).await);
    let animals = all.last().unwrap().id.clone();
    for pack in [&dogs, &cats, &birds, &emoji] {
        hub.handle(Request::SetPackFolder { pack: pack.id.clone(), folder: animals.clone() }).await;
    }
    put(&hub, &dogs, Protocol::Matrix, true).await;
    all_done(&hub).await;

    // One after the other, and nothing for what is there or cannot be.
    put_folder(&hub, &animals, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked(), ["copy telegram:2 with 1", "copy telegram:1 with 1", "copy telegram:3 with 1"]);
    assert_eq!(on(&hub, &emoji, Protocol::Matrix).0, PackState::Refused);
    put_folder(&hub, &animals, Protocol::Matrix, false).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked()[3..], ["take off set-2", "take off set-1", "take off set-3"]);
    assert!([&cats, &dogs, &birds].iter().all(|p| on(&hub, p, Protocol::Matrix) == is(PackState::Excluded, 0)));
    put_folder(&hub, &animals, Protocol::Matrix, false).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked().len(), 6);
    // One of the folders that are always there works as well.
    put_folder(&hub, "installed", Protocol::Matrix, true).await;
    assert_eq!(matrix.asked().len(), 6);
}

#[tokio::test]
async fn a_job_goes_on_after_a_restart() {
    let _guard = lock(&ENV);
    let dir = scratch("packs-restart");
    let start = || hub_on(Store::open(&dir.join("confluence.db")).unwrap(), &dir, outbox::Timing::default());
    let (cats, dogs) = (pack(1, 2), pack(2, 2));
    let old = Arc::new(Fake::with_sets());
    {
        let hub = start();
        telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
        link(&hub, "whatsapp-1", WHATSAPP, Some(old.clone()));
        link(&hub, "matrix-1", Protocol::Matrix, Some(with_packs()));
        // Nobody copies here: it is as if the service ended first.
        put(&hub, &cats, WHATSAPP, true).await;
        put(&hub, &dogs, Protocol::Matrix, true).await;
        all_done_there(&hub, Protocol::Matrix).await;
        set_state(&hub, "matrix-1", AccountState::Offline);
        put(&hub, &dogs, Protocol::Matrix, false).await;
        let one = &lock(&hub.store).members(Some(&cats.id)).unwrap()[0].sticker.clone();
        // One was copied already.
        hub.change_sticker(one, |_, s| {
            stickers::hold(s, WHATSAPP, &["whatsapp-1".into()], true, &hub.linked());
            Ok(())
        })
        .unwrap();
        assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, Protocol::Matrix).0), (is(PackState::Working, 1), PackState::Working));
        hub.sync_kick.notify_one();
    }
    let hub = start();
    let (whatsapp, matrix) = (Arc::new(Fake::with_sets()), with_packs());
    link(&hub, "telegram-1", TELEGRAM, Some(with_packs()));
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    set_state(&hub, "whatsapp-1", AccountState::Connecting);
    set_state(&hub, "matrix-1", AccountState::Connecting);
    tokio::spawn(hub.clone().sync_worker());
    assert_eq!(on(&hub, &cats, WHATSAPP), is(PackState::Working, 1));
    hub.set_state("whatsapp-1", AccountState::Online);
    hub.set_state("matrix-1", AccountState::Online);
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), whatsapp.asked()), (is(PackState::Copied, 2), vec!["mirror".to_string()]));
    assert_eq!((on(&hub, &dogs, Protocol::Matrix), matrix.asked()), (is(PackState::Excluded, 0), vec!["take off set-1".to_string()]));
    assert!(old.asked().is_empty());
}

async fn all_done_there(hub: &Hub, network: Protocol) {
    until("the end of it there", || !lock(&hub.packs.at_work).contains_key(&network) && !hub.settle_packs().contains(&network)).await;
}

#[tokio::test]
async fn a_wait_pauses_the_network() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-wait");
    let (cats, dogs) = (pack(1, 1), pack(2, 1));
    telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
    let (matrix, other) = (with_packs(), with_packs());
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    link(&hub, "whatsapp-1", WHATSAPP, Some(other.clone()));
    matrix.says(RetryAfter(Duration::from_millis(400)));
    let begun = Instant::now();
    put(&hub, &cats, Protocol::Matrix, true).await;
    put(&hub, &dogs, Protocol::Matrix, true).await;
    put(&hub, &dogs, WHATSAPP, true).await;
    all_done_there(&hub, WHATSAPP).await;
    assert!(begun.elapsed() < Duration::from_millis(300), "{:?}", begun.elapsed());
    // Nothing else is asked of it meanwhile, and nobody is told of a failure.
    assert_eq!((matrix.asked().len(), other.asked().len()), (1, 1));
    assert_eq!((on(&hub, &cats, Protocol::Matrix), on(&hub, &dogs, Protocol::Matrix)), (is(PackState::Working, 0), is(PackState::Working, 0)));
    all_done(&hub).await;
    assert!(begun.elapsed() >= Duration::from_millis(400));
    assert_eq!(matrix.asked(), ["copy telegram:1 with 1", "copy telegram:1 with 1", "copy telegram:2 with 1"]);
}

#[tokio::test]
async fn a_limit_gives_a_smaller_count() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-limit");
    let cats = pack(1, 3);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let whatsapp = Arc::new(Fake::with_sets());
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    tokio::spawn(hub.clone().sync_worker());
    whatsapp.says(Refused("There is no room for it".into()));
    put(&hub, &cats, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, WHATSAPP), (PackState::Copied, 2, Some("There is no room for it".into())));
    // It is not tried again by itself.
    hub.sync_kick.notify_one();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(whatsapp.asked().len(), 3);

    // A new sticker of the pack goes there too, with the sync off.
    hub.sync_pack("telegram-1", StickerPack { count: 4, ..cats.clone() });
    report(&hub, &dir, "telegram-1", &cats, 3..4);
    until("the new one", || on(&hub, &cats, WHATSAPP).1 == 3).await;
    // And a pack whose every sticker is refused is refused.
    let dogs = pack(2, 2);
    hub.sync_pack("telegram-1", dogs.clone());
    report(&hub, &dir, "telegram-1", &dogs, 0..2);
    whatsapp.says(Refused("Full".into()));
    whatsapp.says(Refused("Full".into()));
    put(&hub, &dogs, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &dogs, WHATSAPP), (PackState::Refused, 0, Some("Full".into())));
    put(&hub, &dogs, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &dogs, WHATSAPP), is(PackState::Copied, 2));
}

#[tokio::test]
async fn two_fetches_of_one_pack_ask_once() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-fetch");
    let telegram = Arc::new(Fake::slow(Duration::from_millis(60)));
    *lock(&telegram.caps) = vec![cap::PACKS.into()];
    link(&hub, "telegram-1", TELEGRAM, Some(telegram.clone()));
    let all: Vec<StickerPack> = (1..=3).map(|n| pack(n, 1)).collect();
    all.iter().for_each(|p| hub.sync_pack("telegram-1", p.clone()));
    let (host, dir) = (Arc::downgrade(&hub), Arc::new(dir));
    let (of, files) = (all.clone(), dir.clone());
    *lock(&telegram.brings) = Some(Arc::new(move |id| {
        let pack = of.iter().find(|p| packs::id_there(&p.id) == id).unwrap();
        report(&host.upgrade().unwrap(), &files, "telegram-1", pack, 0..1);
    }));
    let fetch = |n: usize| hub.handle(Request::FetchPack { pack: all[n].id.clone() });
    let asked = async {
        tokio::time::sleep(Duration::from_millis(30)).await;
        telegram.asked()
    };
    let (a, b, c, d, asked) = tokio::join!(fetch(0), fetch(0), fetch(1), fetch(2), asked);
    assert!([a, b, c, d].iter().all(|reply| matches!(reply, Reply::Ok)));
    // Two at a time, and the first only once.
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(telegram.asked().len(), 3);
    assert!(all.iter().all(|p| seen(&hub, p).have == 1));
    // What is here is not asked for.
    assert!(matches!(fetch(0).await, Reply::Ok) && telegram.asked().len() == 3);

    // Less than there should be: that is all there is.
    let (few, unknown) = (pack(4, 5), pack(9, 1));
    hub.sync_pack("telegram-1", few.clone());
    let host = Arc::downgrade(&hub);
    *lock(&telegram.brings) = Some(Arc::new(move |_| _ = report(&host.upgrade().unwrap(), &dir, "telegram-1", &pack(4, 5), 0..2)));
    let fetch = |pack: &StickerPack| Request::FetchPack { pack: pack.id.clone() };
    assert!(matches!(hub.handle(fetch(&few)).await, Reply::Ok));
    assert_eq!((seen(&hub, &few).have, seen(&hub, &few).count), (2, 2));

    let none = pack(5, 5);
    hub.sync_pack("telegram-1", none.clone());
    *lock(&telegram.brings) = None;
    assert_eq!(refusal(hub.handle(fetch(&unknown)).await), NO_PACK);
    telegram.says(RetryAfter(Duration::from_secs(150)));
    assert_eq!(refusal(hub.handle(fetch(&none)).await), "The network asks to wait 2 minutes");
    set(&hub, json!({"stickers": {"import": false}})).await.unwrap();
    assert_eq!(refusal(hub.handle(fetch(&none)).await), NOT_WANTED);
    set_state(&hub, "telegram-1", AccountState::Offline);
    assert_eq!(refusal(hub.handle(fetch(&none)).await), NOBODY_THERE);
}

#[tokio::test]
async fn a_pack_is_brought_before_it_is_copied() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-brought");
    let telegram = telegram(&hub, &dir, &[]);
    let (cats, dogs) = (pack(1, 2), pack(2, 2));
    [&cats, &dogs].iter().for_each(|p| hub.sync_pack("telegram-1", StickerPack::clone(p)));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    // Its account is not there yet, as after a start: that is waited for.
    set_state(&hub, "telegram-1", AccountState::Connecting);
    put(&hub, &cats, Protocol::Matrix, true).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(on(&hub, &cats, Protocol::Matrix).0 == PackState::Working && !hub.is_busy(Duration::MAX));
    let (host, files) = (Arc::downgrade(&hub), Arc::new(dir));
    let kept = files.clone();
    *lock(&telegram.brings) = Some(Arc::new(move |_| _ = report(&host.upgrade().unwrap(), &files, "telegram-1", &pack(1, 2), 0..2)));
    hub.set_state("telegram-1", AccountState::Online);
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, Protocol::Matrix), matrix.asked()), (is(PackState::Copied, 2), vec!["copy telegram:1 with 2".to_string()]));

    // What cannot be brought cannot be copied, and part of it can.
    *lock(&telegram.brings) = None;
    telegram.says(Refused("This pack no longer exists".into()));
    put(&hub, &dogs, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &dogs, Protocol::Matrix), (PackState::Refused, 0, Some("This pack no longer exists".into())));
    report(&hub, &kept, "telegram-1", &dogs, 0..1);
    telegram.says(Refused("This pack no longer exists".into()));
    put(&hub, &dogs, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &dogs, Protocol::Matrix), (PackState::Copied, 1, Some("This pack no longer exists".into())));
}

#[tokio::test]
async fn a_refused_pack_says_why() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-refused");
    let cats = pack(1, 2);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    tokio::spawn(hub.clone().sync_worker());
    matrix.says(Refused("There is no room for more packs".into()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), (PackState::Refused, 0, Some("There is no room for more packs".into())));
    assert_eq!(matrix.asked().len(), 1);

    // Any other failure is tried a few times.
    for _ in 0..TRIES {
        matrix.says(anyhow!("no luck"));
    }
    put(&hub, &cats, Protocol::Matrix, true).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Working, 0));
    for n in 1..=TRIES as usize {
        until("a try", || matrix.asked().len() == 1 + n && hub.is_left_alone("matrix-1")).await;
        lock(&hub.copies.paused).clear();
        hub.work_on_packs();
    }
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), (PackState::Refused, 0, Some("no luck".into())));
    // The next one works, and nothing is left of the reason.
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Copied, 2));
}

#[tokio::test]
async fn an_excluded_pack_stays_out() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-excluded");
    let (cats, dogs) = (pack(1, 2), pack(2, 1));
    telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
    let whatsapp = Arc::new(Fake::with_sets());
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let ids: Vec<String> = lock(&hub.store).members(Some(&cats.id)).unwrap().into_iter().map(|m| m.sticker).collect();

    // Saved there by hand, a sticker is the user's own.
    hub.handle(Request::FileSticker { sticker: ids[0].clone(), network: WHATSAPP, favorite: false }).await;
    until("the copy", || hub.sync_status().asked == 0).await;
    put(&hub, &cats, WHATSAPP, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), whatsapp.asked()), (is(PackState::Excluded, 1), vec!["mirror".to_string()]));

    // The sync copies the other pack and nothing of this one.
    hub.handle(Request::SetStickerSync { enabled: true }).await;
    until("the sync", || hub.sync_status().pending.iter().all(|p| p.count == 0) && !hub.sync_status().running).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, WHATSAPP)), (is(PackState::Excluded, 1), is(PackState::Copied, 1)));
    assert_eq!(whatsapp.asked(), ["mirror", "mirror"]);
    let networks = |id: &String| hub.sticker_list().unwrap().into_iter().find(|s| s.id == *id).unwrap().networks;
    assert!(networks(&ids[0]) == [TELEGRAM, WHATSAPP] && networks(&ids[1]) == [TELEGRAM]);

    // Switched on, it is there also when the other copies are taken back.
    put(&hub, &cats, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, WHATSAPP), is(PackState::Copied, 2));
    hub.handle(Request::UndoStickerSync).await;
    until("the undo", || !hub.sync_status().removing && !hub.sync_status().running).await;
    let status = hub.sync_status();
    assert_eq!((status.copied, status.enabled), (0, false));
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, WHATSAPP)), (is(PackState::Copied, 2), is(PackState::Absent, 0)));
    // Switched off while the sync is on, what that brought goes.
    hub.handle(Request::SetStickerSync { enabled: true }).await;
    until("the sync", || on(&hub, &dogs, WHATSAPP) == is(PackState::Copied, 1)).await;
    put(&hub, &dogs, WHATSAPP, false).await;
    all_done(&hub).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(on(&hub, &dogs, WHATSAPP), is(PackState::Excluded, 0));
}

#[tokio::test]
async fn a_pack_switched_off_during_its_copy_does_not_stay() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-meanwhile");
    let cats = pack(1, 2);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let slow = Fake::slow(Duration::from_millis(80));
    *lock(&slow.caps) = vec![cap::PACKS_OWN.into()];
    let (matrix, whatsapp) = (Arc::new(slow), Arc::new(Fake::slow(Duration::from_millis(80))));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    tokio::spawn(hub.clone().sync_worker());
    for network in [Protocol::Matrix, WHATSAPP] {
        put(&hub, &cats, network, true).await;
    }
    until("the copy to begin", || !matrix.asked().is_empty()).await;
    for network in [Protocol::Matrix, WHATSAPP] {
        put(&hub, &cats, network, false).await;
    }
    all_done(&hub).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked(), ["copy telegram:1 with 2", "take off set-1"]);
    assert_eq!((on(&hub, &cats, Protocol::Matrix), on(&hub, &cats, WHATSAPP)), (is(PackState::Excluded, 0), is(PackState::Excluded, 0)));
    // One was on its way, and went again.
    assert_eq!(whatsapp.asked(), ["star", "unstar"]);
}

#[tokio::test]
async fn copies_of_single_stickers_go_when_the_pack_comes_as_one() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-singles");
    let cats = pack(1, 2);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let ids: Vec<String> = lock(&hub.store).members(Some(&cats.id)).unwrap().into_iter().map(|m| m.sticker).collect();
    for id in &ids[..1] {
        hub.change_sticker(id, |_, s| {
            stickers::hold(s, Protocol::Matrix, &["matrix-1".into()], true, &hub.linked());
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Absent, 1));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked().iter().filter(|a| *a == "unmirror").count(), 1);
    assert!(lock(&hub.store).stickers().unwrap().iter().all(|s| s.networks == [TELEGRAM]));
    // The sync sees that they are there.
    hub.handle(Request::SetStickerSync { enabled: true }).await;
    until("the sync", || !hub.sync_status().running).await;
    assert!(!matrix.asked().contains(&"mirror".to_string()) && hub.sync_status().pending.iter().all(|p| p.count == 0));
}

#[tokio::test]
async fn a_copy_follows_its_pack_once_a_day() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-renewed");
    let cats = pack(1, 1);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    let now = now_ms();
    hub.renew_packs(now + 2 * DAY);
    assert_eq!(matrix.asked().len(), 1);
    hub.sync_pack("telegram-1", StickerPack { count: 2, ..cats.clone() });
    report(&hub, &dir, "telegram-1", &cats, 1..2);
    hub.renew_packs(now + DAY / 2);
    assert_eq!((matrix.asked().len(), on(&hub, &cats, Protocol::Matrix)), (1, is(PackState::Copied, 1)));
    hub.renew_packs(now + 2 * DAY);
    all_done(&hub).await;
    // The same copy, by its new name: the old one is not taken off.
    assert_eq!(matrix.asked()[1..], ["copy telegram:1 with 2"]);
    assert_eq!(on(&hub, &cats, Protocol::Matrix), is(PackState::Copied, 2));
    put(&hub, &cats, Protocol::Matrix, false).await;
    all_done(&hub).await;
    assert_eq!(matrix.asked()[2..], ["take off set-2"]);
}

#[tokio::test]
async fn an_account_takes_its_packs_with_it() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-account");
    let (cats, dogs, birds) = (pack(1, 1), pack(2, 1), pack(3, 0));
    telegram(&hub, &dir, &[cats.clone(), dogs.clone(), birds.clone()]);
    link(&hub, "matrix-1", Protocol::Matrix, Some(with_packs()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    put(&hub, &dogs, Protocol::Matrix, false).await;
    all_done(&hub).await;
    hub.remove_account("matrix-1").await.unwrap();
    assert!(seen(&hub, &cats).on.iter().all(|on| on.network == TELEGRAM));
    link(&hub, "matrix-1", Protocol::Matrix, Some(with_packs()));
    // What the user kept out stays out; what was there is not any more.
    assert_eq!((on(&hub, &cats, Protocol::Matrix), on(&hub, &dogs, Protocol::Matrix)), (is(PackState::Absent, 0), is(PackState::Excluded, 0)));
    // Of its own packs, those stay of which something is here.
    hub.remove_account("telegram-1").await.unwrap();
    let (left, _) = shown(hub.sticker_packs().unwrap());
    assert_eq!(left.iter().map(|p| (p.id.as_str(), p.folder.as_str())).collect::<Vec<_>>(), [("telegram:1", "imported"), ("telegram:2", "imported")]);
}

#[tokio::test]
async fn an_imported_pack_goes_to_a_network_too() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-imported");
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    for place in 0..3 {
        let file = dir.join(format!("{place}.png"));
        std::fs::write(&file, png([90, place, 0, 255], 8, 8)).unwrap();
        hub.add_pack_sticker(&file, "Día de campo");
    }
    let (packs, folders) = shown(hub.handle(Request::ListStickerPacks).await);
    assert_eq!(packs.len(), 1);
    let trip = &packs[0];
    assert_eq!((trip.id.as_str(), trip.title.as_str(), trip.folder.as_str()), ("local:día-de-campo", "Día de campo", "imported"));
    assert_eq!((trip.have, trip.count, trip.origin, trip.kind.as_str(), folders.len()), (3, 3, None, "stickers", 1));
    // There is nowhere to bring it from.
    assert!(matches!(hub.handle(Request::FetchPack { pack: trip.id.clone() }).await, Reply::Ok));
    put(&hub, trip, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, trip, Protocol::Matrix), is(PackState::Copied, 3));
    // With its last sticker the pack is gone, here and there.
    for sticker in hub.sticker_list().unwrap() {
        hub.handle(Request::RemoveSticker { sticker: sticker.id }).await;
        all_done(&hub).await;
    }
    assert!(matrix.asked().last().unwrap().starts_with("take off "), "{:?}", matrix.asked());
    until("the end of the pack", || shown(hub.sticker_packs().unwrap()).0.is_empty()).await;
}

#[tokio::test]
async fn telegram_is_asked_for_its_other_packs_once_an_hour() {
    let _guard = lock(&ENV);
    let (hub, _dir) = hub("packs-lists");
    let (telegram, matrix) = (with_packs(), with_packs());
    link(&hub, "telegram-1", TELEGRAM, Some(telegram.clone()));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    hub.handle(Request::ListStickerPacks).await;
    hub.handle(Request::ListStickerPacks).await;
    until("the question", || !telegram.asked().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!((telegram.asked(), matrix.asked().len()), (vec!["install ".to_string()], 0));
}

#[tokio::test]
async fn news_of_packs_come_together() {
    let _guard = lock(&ENV);
    let (hub, _dir) = hub("packs-news");
    let mut events = hub.subscribe();
    link(&hub, "telegram-1", TELEGRAM, Some(with_packs()));
    for n in 0..20 {
        hub.sync_pack("telegram-1", pack(n, 1));
    }
    tokio::time::sleep(3 * TELL).await;
    // The first at once, and one for the rest.
    assert_eq!(told(&mut events, |e| matches!(e, Event::StickerPacks).then_some(())).len(), 2);
}

#[tokio::test]
async fn grouping_round_trips() {
    let _guard = lock(&ENV);
    let (hub, _dir) = hub("packs-grouping");
    assert_eq!(json!(hub.settings().stickers.grouping), "pack");
    for grouping in ["folder", "all", "pack"] {
        let settings = set(&hub, json!({"stickers": {"grouping": grouping}})).await.unwrap();
        assert_eq!(json!(settings.stickers.grouping), grouping);
        let Reply::Settings { settings, .. } = hub.handle(Request::GetSettings).await else { panic!() };
        assert!(json!(settings.stickers.grouping) == grouping && settings.stickers.import);
    }
    assert!(set(&hub, json!({"stickers": {"grouping": "none"}})).await.is_err());
}

#[tokio::test]
async fn an_unwritten_wish_changes_nothing() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-read-only");
    let cats = pack(1, 1);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    link(&hub, "matrix-1", Protocol::Matrix, Some(with_packs()));
    let whole = stored(&hub, &hub.sticker_list().unwrap()[0]);
    lock(&hub.store).only_read(true);
    assert!(matches!(put(&hub, &cats, Protocol::Matrix, true).await, Reply::Error { .. }));
    lock(&hub.store).only_read(false);
    assert_eq!((on(&hub, &cats, Protocol::Matrix), stored(&hub, &whole)), (is(PackState::Absent, 0), whole));
}

/// Has an account bring these stickers of a pack when it is asked for one.
fn brings(hub: &Arc<Hub>, telegram: &Fake, dir: &Arc<Folder>, pack: &StickerPack, places: Range<u32>) {
    let (host, dir, pack) = (Arc::downgrade(hub), dir.clone(), pack.clone());
    *lock(&telegram.brings) = Some(Arc::new(move |_| _ = report(&host.upgrade().unwrap(), &dir, "telegram-1", &pack, places.clone())));
}

async fn fetch(hub: &Hub, pack: &StickerPack) -> Reply {
    hub.handle(Request::FetchPack { pack: pack.id.clone() }).await
}

fn amount(hub: &Hub, pack: &StickerPack) -> (u32, u32) {
    let seen = seen(hub, pack);
    (seen.have, seen.count)
}

#[tokio::test]
async fn a_reason_is_only_given_for_what_is_missing() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-reason");
    let telegram = telegram(&hub, &dir, &[]);
    let dir = Arc::new(dir);
    let (cats, dogs) = (pack(1, 2), pack(2, 3));
    [&cats, &dogs].iter().for_each(|p| hub.sync_pack("telegram-1", StickerPack::clone(p)));
    link(&hub, "whatsapp-1", WHATSAPP, Some(Arc::new(Fake::with_sets())));
    link(&hub, "matrix-1", Protocol::Matrix, Some(with_packs()));
    tokio::spawn(hub.clone().sync_worker());
    // Brought for that, and copied one by one.
    brings(&hub, &telegram, &dir, &cats, 0..2);
    put(&hub, &cats, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, WHATSAPP), is(PackState::Copied, 2));
    // With one that is not to be had there are that many less of it.
    brings(&hub, &telegram, &dir, &dogs, 0..2);
    put(&hub, &dogs, WHATSAPP, true).await;
    put(&hub, &dogs, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &dogs, WHATSAPP), on(&hub, &dogs, Protocol::Matrix)), (is(PackState::Copied, 2), is(PackState::Copied, 2)));
    assert_eq!(telegram.asked(), ["fetch 1", "fetch 2"]);

    // Nothing came, which is no reason to ask for ever.
    let birds = pack(3, 2);
    hub.sync_pack("telegram-1", birds.clone());
    *lock(&telegram.brings) = None;
    put(&hub, &birds, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &birds, WHATSAPP), telegram.asked().len()), ((PackState::Refused, 0, Some(NOT_HERE.into())), 3));
    // Part of it is here: the reason holds until the rest is there as well.
    report(&hub, &dir, "telegram-1", &birds, 0..1);
    telegram.says(Refused("Not that one".into()));
    put(&hub, &birds, WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &birds, WHATSAPP), (PackState::Copied, 1, Some("Not that one".into())));
    brings(&hub, &telegram, &dir, &birds, 0..2);
    assert!(matches!(fetch(&hub, &birds).await, Reply::Ok));
    until("the rest", || on(&hub, &birds, WHATSAPP) == is(PackState::Copied, 2)).await;
}

#[tokio::test]
async fn a_fetch_without_the_import_says_so() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-import-off");
    let telegram = telegram(&hub, &dir, &[]);
    let dir = Arc::new(dir);
    let (cats, dogs) = (pack(1, 4), pack(2, 3));
    [&cats, &dogs].iter().for_each(|p| hub.sync_pack("telegram-1", StickerPack::clone(p)));
    report(&hub, &dir, "telegram-1", &cats, 0..1);
    set(&hub, json!({"stickers": {"import": false}})).await.unwrap();
    // The account says yes and does nothing, which does not make it whole.
    assert_eq!((refusal(fetch(&hub, &cats).await).as_str(), amount(&hub, &cats)), (NOT_WANTED, (1, 4)));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), (PackState::Copied, 1, Some(NOT_WANTED.into())));
    // One that brings what it is asked for all the same did nothing wrong.
    brings(&hub, &telegram, &dir, &dogs, 0..2);
    assert!(matches!(fetch(&hub, &dogs).await, Reply::Ok));
    assert_eq!(amount(&hub, &dogs), (2, 3));

    set(&hub, json!({"stickers": {"import": true}})).await.unwrap();
    brings(&hub, &telegram, &dir, &cats, 0..4);
    assert!(matches!(fetch(&hub, &cats).await, Reply::Ok));
    assert_eq!(amount(&hub, &cats), (4, 4));
}

#[tokio::test]
async fn a_pack_whose_files_went_is_brought_again() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-files-gone");
    let telegram = telegram(&hub, &dir, &[]);
    let dir = Arc::new(dir);
    let cats = pack(1, 5);
    hub.sync_pack("telegram-1", cats.clone());
    // One of them cannot be had.
    brings(&hub, &telegram, &dir, &cats, 0..4);
    fetch(&hub, &cats).await;
    fetch(&hub, &cats).await;
    assert_eq!((amount(&hub, &cats), telegram.asked().len()), ((4, 4), 1));
    // One that the user removed is not brought again,
    let all = hub.sticker_list().unwrap();
    hub.handle(Request::RemoveSticker { sticker: all[0].id.clone() }).await;
    fetch(&hub, &cats).await;
    assert_eq!((amount(&hub, &cats), telegram.asked().len()), ((3, 3), 1));
    // and one whose file went is.
    std::fs::remove_file(&all[1].path).unwrap();
    assert_eq!(amount(&hub, &cats), (2, 3));
    assert!(matches!(fetch(&hub, &cats).await, Reply::Ok));
    assert_eq!((amount(&hub, &cats), telegram.asked().len()), ((3, 3), 2));
}

#[tokio::test]
async fn a_pack_that_grew_is_copied_again() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-grew");
    let cats = pack(1, 1);
    let telegram = telegram(&hub, &dir, std::slice::from_ref(&cats));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    // Its network says that it has two now, and brings none by itself.
    let more = StickerPack { count: 2, ..cats.clone() };
    hub.sync_pack("telegram-1", more.clone());
    brings(&hub, &telegram, &Arc::new(dir), &more, 0..2);
    hub.renew_packs(now_ms() + 2 * DAY);
    all_done(&hub).await;
    assert_eq!((telegram.asked(), on(&hub, &cats, Protocol::Matrix)), (vec!["fetch 1".to_string()], is(PackState::Copied, 2)));
    assert_eq!(matrix.asked(), ["copy telegram:1 with 1", "copy telegram:1 with 2"]);
}

#[tokio::test]
async fn a_renewal_that_is_refused_is_tried_another_day() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-renewal-refused");
    let cats = pack(1, 1);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    let matrix = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    all_done(&hub).await;
    hub.sync_pack("telegram-1", StickerPack { count: 2, ..cats.clone() });
    report(&hub, &dir, "telegram-1", &cats, 1..2);
    matrix.says(Refused("Not now".into()));
    hub.renew_packs(now_ms() + 2 * DAY);
    all_done(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Matrix), (PackState::Copied, 1, Some("Not now".into())));
    // Not on the same day, though.
    hub.renew_packs(now_ms() + DAY / 2);
    all_done(&hub).await;
    assert_eq!(matrix.asked().len(), 2);
    hub.renew_packs(now_ms() + 2 * DAY);
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, Protocol::Matrix), matrix.asked().len()), (is(PackState::Copied, 2), 3));
    hub.renew_packs(now_ms() + 4 * DAY);
    assert_eq!(matrix.asked().len(), 3);
}

#[tokio::test]
async fn a_sticker_of_two_packs_goes_with_their_folder() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-shared");
    let (cats, dogs) = (pack(1, 2), pack(2, 2));
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    hub.sync_pack("telegram-1", dogs.clone());
    report(&hub, &dir, "telegram-1", &dogs, 0..1);
    // The second one of the other pack is the first of this one.
    let info = StickerInfo { pack: Some(dogs.title.clone()), pack_id: Some(dogs.id.clone()), position: 1, ..Default::default() };
    hub.sync_sticker("telegram-1", &dir.join("1-0.png"), info);
    let whatsapp = Arc::new(Fake::with_sets());
    link(&hub, "whatsapp-1", WHATSAPP, Some(whatsapp.clone()));
    tokio::spawn(hub.clone().sync_worker());
    let taken_off = || whatsapp.asked().iter().filter(|asked| *asked == "unmirror").count();
    put_folder(&hub, "installed", WHATSAPP, true).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, WHATSAPP)), (is(PackState::Copied, 2), is(PackState::Copied, 2)));
    // With one of the packs it stays, for the other one.
    put(&hub, &cats, WHATSAPP, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, WHATSAPP)), (is(PackState::Excluded, 1), is(PackState::Copied, 2)));
    assert_eq!(taken_off(), 1);
    put(&hub, &cats, WHATSAPP, true).await;
    all_done(&hub).await;
    put_folder(&hub, "installed", WHATSAPP, false).await;
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, WHATSAPP), on(&hub, &dogs, WHATSAPP)), (is(PackState::Excluded, 0), is(PackState::Excluded, 0)));
    assert_eq!(taken_off(), 4);
}

#[tokio::test]
async fn an_account_removed_during_a_copy_leaves_nothing() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-account-gone");
    let (cats, dogs) = (pack(1, 1), StickerPack { folder: packs::LOOSE.into(), ..pack(2, 1) });
    telegram(&hub, &dir, &[cats.clone(), dogs.clone()]);
    let slow = |cap: &str| {
        let fake = Fake::slow(Duration::from_millis(150));
        *lock(&fake.caps) = vec![cap.into()];
        Arc::new(fake)
    };
    let (matrix, second) = (slow(cap::PACKS_OWN), slow(cap::PACKS));
    link(&hub, "matrix-1", Protocol::Matrix, Some(matrix.clone()));
    put(&hub, &cats, Protocol::Matrix, true).await;
    until("the copy to begin", || !matrix.asked().is_empty()).await;
    hub.remove_account("matrix-1").await.unwrap();
    // Another one has its id before the first one has answered.
    let next = with_packs();
    link(&hub, "matrix-1", Protocol::Matrix, Some(next.clone()));
    until("the answer", || lock(&hub.packs.at_work).is_empty()).await;
    hub.work_on_packs();
    all_done(&hub).await;
    assert_eq!((on(&hub, &cats, Protocol::Matrix), next.asked().len()), (is(PackState::Absent, 0), 0));
    assert!(lock(&hub.store).packs_on(None).unwrap().is_empty());

    // The same of one that is installed.
    hub.remove_account("telegram-1").await.unwrap();
    link(&hub, "telegram-1", TELEGRAM, Some(second.clone()));
    put(&hub, &dogs, TELEGRAM, true).await;
    until("the change to begin", || !second.asked().is_empty()).await;
    hub.remove_account("telegram-1").await.unwrap();
    until("the answer", || lock(&hub.packs.at_work).is_empty()).await;
    assert!(lock(&hub.store).pack_accounts(None).unwrap().is_empty() && lock(&hub.store).packs_on(None).unwrap().is_empty());
}

#[tokio::test]
async fn an_account_that_is_linked_is_news_of_packs() {
    let _guard = lock(&ENV);
    let (hub, dir) = hub("packs-linked");
    let cats = pack(1, 1);
    telegram(&hub, &dir, std::slice::from_ref(&cats));
    tokio::time::sleep(3 * TELL).await;
    let mut events = hub.subscribe();
    crate::hub::tests::login(&hub).await;
    assert_eq!(on(&hub, &cats, Protocol::Demo), is(PackState::Absent, 0));
    let is_news = |e| matches!(e, Event::StickerPacks | Event::Account { .. }).then(|| matches!(e, Event::StickerPacks));
    let news = told(&mut events, is_news);
    let linked = news.iter().position(|is_packs| *is_packs);
    assert!(linked.is_some_and(|at| at > 0), "{news:?}");
}
