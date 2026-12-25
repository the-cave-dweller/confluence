//! The sticker packs of the account: which there are, and changing them.

use super::entering::refused;
use super::*;
use crate::links::FavoriteState;

const NEW: &str = "m.image_pack";
const OLD: &str = "im.ponies.user_emotes";
const PACK: &str = "m.room.image_pack";
const ENABLED: &str = "m.image_pack.rooms";
const SHELF: &str = "!shelf:test";

/// An answer that a request is not taken.
fn no() -> Value {
    json!({"errcode": "M_UNKNOWN", "error": "no"})
}

fn image(id: &str) -> Value {
    json!({"url": format!("mxc://test/{id}"), "info": {"mimetype": "image/png"}})
}

fn enabled(room: &str, keys: &[&str]) -> Value {
    let keys: serde_json::Map<String, Value> = keys.iter().map(|key| (key.to_string(), json!({}))).collect();
    json!({"rooms": {room: keys}})
}

/// A part of a pack that a bridge brought.
fn brought(title: &str, code: &str, id: &str, combined: Option<(&str, u32)>) -> Value {
    let mut content = json!({
        "pack": {"display_name": title, "fi.mau.bridged_pack":
            {"network": "telegram", "url": "https://t.me/addstickers/Frogs"}},
        "images": {code: image(id)}});
    if let Some((key, index)) = combined {
        content["fi.mau.combined_pack_key"] = json!(key);
        content["fi.mau.combined_pack_index"] = json!(index);
        content["fi.mau.combined_pack_count"] = json!(2);
    }
    content
}

fn sticker_event(id: &str, address: &str, more: Value) -> Value {
    let mut event = json!({"type": "m.sticker", "event_id": id, "sender": "@ana:test", "origin_server_ts": 4000,
        "content": {"body": "v1.smile", "url": address, "info": {"mimetype": "image/png"}}});
    event["content"]["info"].as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    event
}

impl Session {
    /// A session whose first look at the packs is over.
    async fn with_packs(script: Script) -> Self {
        *script.changed.lock().unwrap() = false;
        Self::ready(script).await
    }

    /// The same account after the program was closed and opened again.
    async fn restarted(self) -> Self {
        let Self { dir, host, script, backend } = self;
        host.filed.lock().unwrap().clear();
        script.log.lock().unwrap().clear();
        let backend = restart(&host, backend).await;
        Self { dir, host, script, backend }
    }

    fn data(&self, kind: &str) -> Value {
        self.script.account_data.lock().unwrap().get(kind).cloned().unwrap_or_default()
    }

    fn pack(&self, id: &str) -> Option<StickerPack> {
        self.host.packs.lock().unwrap().get(id).cloned()
    }

    fn filed(&self) -> Vec<String> {
        self.host.filed.lock().unwrap().clone()
    }

    /// Words of the stickers with their pack, in the order they came.
    fn library_told(&self) -> Vec<(String, String, u32)> {
        let stickers = self.host.stickers.lock().unwrap();
        let pack = |info: &StickerInfo| info.pack_id.clone().unwrap_or_default();
        stickers.iter().map(|(_, info)| (info.keywords.join(" "), pack(info), info.position)).collect()
    }

    /// Files of the library, as the daemon gives them for a copy.
    fn library(&self, count: usize, words: &str) -> Vec<Sticker> {
        let stickers = (0..count).map(|i| {
            let mut data = webp_file(false, 512, 512);
            data.extend(u32::try_from(i).unwrap().to_le_bytes());
            let path = self.dir.path().join(format!("library-{i}.webp"));
            std::fs::write(&path, &data).unwrap();
            Sticker {
                id: hex(&data),
                path: path.to_str().unwrap().into(),
                favorite: false,
                last_used: 0,
                pack: None,
                animated: false,
                keywords: vec![words.to_string()],
                networks: Vec::new(),
                mirrored: Vec::new(),
                excluded: Vec::new(),
                accounts: Vec::new(),
                mirrored_accounts: Vec::new(),
                pack_id: None,
                position: 0,
            }
        });
        stickers.collect()
    }
}

/// A room with packs, of which some are enabled everywhere, and their files.
fn with_room(key_and_packs: &[(&str, &str, Value)], keys: &[&str]) -> Script {
    let script = Script {
        more_rooms: vec![(SHELF, pack_room(false, 9, key_and_packs))],
        media: HashMap::from([("one", png(1)), ("two", png(2)), ("three", png(3)), ("ten", png(4))]),
        ..Default::default()
    };
    script.set_account_data(ENABLED, enabled(SHELF, keys));
    script
}

#[tokio::test(flavor = "multi_thread")]
async fn both_own_packs_are_read() {
    let script = Script {
        media: HashMap::from([("one", png(1)), ("two", png(2)), ("three", png(3)), ("four", png(4))]),
        ..Default::default()
    };
    let new = json!({"pack": {"display_name": "Mine"}, "images": {"a": image("one"), "b": image("two")}});
    script.set_account_data(NEW, new);
    let old = json!({"pack": {"display_name": "Old"}, "images": {"b": image("four"), "c": image("three")}});
    script.set_account_data(OLD, old.clone());
    let session = Session::with_packs(script).await;
    wait_for("the stickers", || session.library_told().len() == 3).await;
    let own = |word: &str, position| (word.to_string(), "matrix:user".to_string(), position);
    assert_eq!(session.library_told(), [own("a", 0), own("b", 1), own("c", 2)]);
    wait_for("the whole pack", || session.pack("matrix:user").is_some_and(|pack| pack.have == 3)).await;
    let pack = session.pack("matrix:user").unwrap();
    assert_eq!((pack.title.as_str(), pack.folder.as_str(), pack.count, pack.owned), ("Mine", "mine", 3, true));
    // The newer name counts where both have an entry, and nothing is written.
    assert!(!session.script.downloads.lock().unwrap().contains(&"four".to_string()));
    assert_eq!(session.data(OLD), old);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_favourite_is_written_under_both_names() {
    let script = Script { media: HashMap::from([("star", png(1))]), ..Default::default() };
    // One made here before the newer name was known, and one of another program.
    let star = format!("sticker-{}", &hex(&png(1))[..16]);
    script.set_account_data(OLD, json!({"images": {&star: image("star"), "theirs": image("missing")}}));
    let session = Session::with_packs(script).await;
    wait_for("the older entry", || session.data(NEW)["images"].get(&star).is_some()).await;
    assert!(session.data(NEW)["images"].get("theirs").is_none());
    wait_for("the favourite", || session.library_told().len() == 1).await;
    session.settled().await;

    let file = session.library(1, "x").remove(0).path;
    let code = format!("sticker-{}", &hex(&std::fs::read(&file).unwrap())[..16]);
    let file = std::path::Path::new(&file);
    session.backend.sticker_favorite(file, true).await.unwrap();
    for name in [NEW, OLD] {
        assert_eq!(session.data(name)["images"][&code]["url"], "mxc://test/file", "{name}");
        assert_eq!(session.data(name)["images"][&star]["url"], "mxc://test/star", "{name}");
    }
    session.settled().await;

    // The second name cannot be written: the change is made, and the next
    // round finds it.
    session.script.reply("PUT", "/account_data/im.ponies.user_emotes", 400, no());
    session.backend.sticker_favorite(file, false).await.unwrap();
    assert!(session.data(NEW)["images"].get(&code).is_none() && session.data(OLD)["images"].get(&code).is_some());
    session.script.replies.lock().unwrap().clear();
    session.settled().await;
    // As when the program is told that the connection is back.
    session.script.set_account_data("m.direct", json!({}));
    session.script.set_account_data(ENABLED, json!({"rooms": {}}));
    wait_for("the older name", || session.data(OLD)["images"].get(&code).is_none()).await;
    assert!(session.data(OLD)["images"].get("theirs").is_some());
    assert!(session.host.unstarred.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}

/// An older version of the program on another device knows only the older name.
#[tokio::test(flavor = "multi_thread")]
async fn a_repair_leaves_the_favourites_of_an_older_version() {
    let media = HashMap::from([("theirs", png(2)), ("both", png(3))]);
    let [theirs, both] = [2, 3].map(|n| format!("sticker-{}", &hex(&png(n))[..16]));
    let script = Script { media, ..Default::default() };
    script.set_account_data(OLD, json!({"images": {&both: image("both")}}));
    let session = Session::with_packs(script).await;
    wait_for("the newer name", || session.data(NEW)["images"].get(&both).is_some()).await;
    session.settled().await;
    session.script.set_account_data(OLD, json!({"images": {&both: image("both"), &theirs: image("theirs")}}));
    wait_for("the favourites", || session.library_told().len() == 2).await;
    session.settled().await;

    // One is added here and another taken away, and the older name hears of
    // neither.
    let file = session.library(1, "x").remove(0).path;
    let code = format!("sticker-{}", &hex(&std::fs::read(&file).unwrap())[..16]);
    let gone = session.dir.path().join("both.png");
    std::fs::write(&gone, png(3)).unwrap();
    session.script.reply("PUT", "/account_data/im.ponies.user_emotes", 400, no());
    session.backend.sticker_favorite(std::path::Path::new(&file), true).await.unwrap();
    session.backend.sticker_favorite(&gone, false).await.unwrap();
    let has = |name: &str, code: &str| session.data(name)["images"].get(code).is_some();
    assert!(has(NEW, &code) && !has(NEW, &both) && !has(OLD, &code) && has(OLD, &both));
    session.script.replies.lock().unwrap().clear();
    session.settled().await;
    session.script.set_account_data(ENABLED, json!({"rooms": {}}));
    wait_for("the older name", || has(OLD, &code) && !has(OLD, &both)).await;
    session.settled().await;
    assert!(has(OLD, &theirs) && !has(NEW, &theirs));
    assert!(session.host.unstarred.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_are_joined_by_key_and_index() {
    let packs = [
        (PACK, "b", brought("Frogs (part 2)", "f_1", "three", Some(("frogs", 1)))),
        (PACK, "a", brought("Frogs", "f_10", "ten", Some(("frogs", 0)))),
    ];
    let session = Session::with_packs(with_room(&packs, &["a", "b"])).await;
    let id = format!("matrix:{SHELF}/frogs");
    wait_for("the pack", || session.pack(&id).is_some_and(|pack| pack.have == 2)).await;
    let place = |word: &str, position| (word.to_string(), id.clone(), position);
    assert_eq!(session.library_told(), [place("f_10", 0), place("f_1", 1)]);
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.title.as_str(), pack.short_name.as_deref()), ("Frogs", Some("Frogs")));
    assert_eq!((pack.count, pack.position, pack.folder.as_str()), (2, 0, "installed"));
    assert_eq!(pack.origin, Some(Protocol::Matrix));
    assert!(std::path::Path::new(&pack.icon.unwrap()).exists());
    assert_eq!(session.host.packs.lock().unwrap().len(), 1);

    // One that is only in one of its events is the same pack.
    session.backend.install_pack(&id, false).await.unwrap();
    assert_eq!(session.data(ENABLED), json!({"rooms": {}}));
    let emptied = session.requests("/state/m.room.image_pack/");
    assert_eq!(emptied.len(), 2);
    assert!(emptied.iter().all(|(_, _, content)| *content == json!({})), "{emptied:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_without_a_key_are_joined_by_title() {
    let packs = [
        (PACK, "x", brought("Frogs (part 2)", "a", "two", None)),
        (PACK, "y", brought("Frogs", "b", "one", None)),
        // Alone, that is its name.
        (PACK, "z", brought("Cats (part 7)", "c", "three", None)),
        // Two that are only called the same.
        (PACK, "v", brought("Dogs", "d", "ten", None)),
        (PACK, "w", brought("Dogs", "e", "ten", None)),
    ];
    let session = Session::with_packs(with_room(&packs, &["v", "w", "x", "y", "z"])).await;
    let id = |key: &str| format!("matrix:{SHELF}/{key}");
    wait_for("the packs", || session.host.packs.lock().unwrap().len() == 4).await;
    wait_for("the stickers", || session.library_told().len() == 5).await;
    let title = |key: &str| session.pack(&id(key)).unwrap().title;
    assert_eq!((title("y"), title("z")), ("Frogs".into(), "Cats (part 7)".into()));
    assert_eq!((title("v"), title("w")), ("Dogs".into(), "Dogs".into()));
    let told = session.library_told();
    assert!(told.contains(&("b".into(), id("y"), 0)) && told.contains(&("a".into(), id("y"), 1)), "{told:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pack_is_reported_before_its_stickers() {
    let cats = json!({"pack": {"display_name": "Cats"}, "images": {"a": image("one"), "b": image("two")}});
    let session = Session::with_packs(with_room(&[(PACK, "k", cats)], &["k"])).await;
    let id = format!("matrix:{SHELF}/k");
    wait_for("the whole pack", || session.pack(&id).is_some_and(|pack| pack.have == 2)).await;
    // First without anything in it, and at the end with everything.
    assert_eq!(session.filed(), [id.clone(), format!("+{id}"), format!("+{id}"), id]);
    session.backend.disconnect().await;
}

/// A pack may have the same picture twice, each with its place.
#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_comes_back_is_told() {
    let pack = |one: &str, two: &str| json!({"images": {one: image("one"), two: image("two"), "x": image("again")}});
    let mut script = with_room(&[(PACK, "k", pack("a", "b"))], &["k"]);
    script.media.insert("again", png(1));
    let session = Session::with_packs(script).await;
    let id = format!("matrix:{SHELF}/k");
    let place = |word: &str, position| (word.to_string(), id.clone(), position);
    wait_for("the stickers", || session.library_told().len() == 3).await;
    assert_eq!(session.library_told(), [place("a", 0), place("b", 1), place("x", 2)]);
    for (i, (one, two)) in [("d", "c"), ("a", "b")].into_iter().enumerate() {
        let mut event = state(PACK, "k", pack(one, two));
        event["event_id"] = json!(format!("$order{i}:test"));
        session.update(SHELF, json!([event]));
        wait_for("the other order", || session.library_told().len() == 5 + 2 * i).await;
    }
    assert_eq!(session.library_told()[3..], [place("c", 0), place("d", 1), place("a", 0), place("b", 1)]);
    // With nothing new, nothing is asked for.
    session.settled().await;
    let asked = session.script.downloads.lock().unwrap().len();
    session.script.set_account_data("im.ponies.emote_rooms", json!({"rooms": {}}));
    session.settled().await;
    assert_eq!((session.library_told().len(), session.script.downloads.lock().unwrap().len()), (7, asked));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_pack_is_dropped() {
    let pack = |id: &str| json!({"pack": {"display_name": id}, "images": {"a": image(id)}});
    let packs = [(PACK, "k", pack("one")), (PACK, "l", pack("two"))];
    let session = Session::with_packs(with_room(&packs, &["k", "l"])).await;
    let id = |key: &str| format!("matrix:{SHELF}/{key}");
    wait_for("the packs", || session.library_told().len() == 2).await;
    session.settled().await;
    session.script.set_account_data(ENABLED, enabled(SHELF, &["l"]));
    wait_for("the end of one", || session.filed().contains(&format!("-{}", id("k")))).await;
    assert_eq!(session.pack(&id("l")).unwrap().position, 0);

    // One that was there when the program was closed.
    let Session { dir: _dir, host, script: _script, backend } = session;
    links(&host).save_pack("!gone:test/m", 1, "{}");
    host.filed.lock().unwrap().clear();
    let backend = restart(&host, backend).await;
    wait_for("the end of the other", || host.filed.lock().unwrap().len() == 2).await;
    assert_eq!(*host.filed.lock().unwrap(), [id("l"), "-matrix:!gone:test/m".to_string()]);
    assert_eq!(links(&host).known_packs(), [format!("{SHELF}/l")]);
    backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_is_enabled_for_every_part() {
    let packs = [
        (PACK, "a", brought("Frogs", "a", "one", Some(("frogs", 0)))),
        (PACK, "b", brought("Frogs (part 2)", "b", "two", Some(("frogs", 1)))),
    ];
    let script = with_room(&packs, &["other"]);
    script.set_account_data("im.ponies.emote_rooms", json!({"rooms": {"!old:test": {"": {}}}, "x": 1}));
    let session = Session::with_packs(script).await;
    let id = format!("matrix:{SHELF}/frogs");
    // It is in a room of the account, and nobody enabled it.
    assert!(session.pack(&id).is_none());
    session.backend.install_pack(&id, true).await.unwrap();
    assert_eq!(session.data(ENABLED), enabled(SHELF, &["a", "b", "other"]));
    // Whoever has the older list has both.
    let old = json!({"rooms": {"!old:test": {"": {}}, SHELF: {"a": {}, "b": {}}}, "x": 1});
    assert_eq!(session.data("im.ponies.emote_rooms"), old);
    wait_for("the pack", || session.pack(&id).is_some_and(|pack| pack.have == 2)).await;
    let nowhere = session.backend.install_pack("matrix:!no:test/k", true).await;
    assert_eq!(refused(nowhere), "This pack cannot be found");
    session.backend.disconnect().await;
}

/// A favourite that another program renamed was only under the older name when
/// this one learned the newer, which takes nothing away.
#[tokio::test(flavor = "multi_thread")]
async fn a_favourite_of_the_older_name_stays() {
    let script = Script { media: HashMap::from([("star", png(1))]), ..Default::default() };
    let old = json!({"images": {"renamed": image("star")}});
    script.set_account_data(OLD, old.clone());
    let session = Session::with_packs(script).await;
    session.settled().await;
    let Session { dir: _dir, host, script, backend } = session;
    let links = links(&host);
    links.set_favorite("mxc://test/star", &hex(&png(1)), FavoriteState::Seen);
    links.clear_flag("packs-carried");
    let backend = restart(&host, backend).await;
    wait_for("the end of the round", || links.flag("packs-carried")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(host.unstarred.lock().unwrap().is_empty());
    assert_eq!(script.account_data.lock().unwrap()[OLD], old);
    assert!(links.favorites()[0].state == FavoriteState::Half);
    backend.disconnect().await;
}

/// The room of the packs as it is made, for the server to tell of.
fn shelf(state_events: &[Value]) -> Value {
    let mut room = pack_room(false, 1, &[]);
    room["state"]["events"].as_array_mut().unwrap().extend_from_slice(state_events);
    room["account_data"] = json!({"events": [{"type": "app.confluence.packs", "content": {}}]});
    room
}

fn frogs() -> StickerPack {
    StickerPack { id: "local:frogs".into(), title: "Frogs".into(), kind: "stickers".into(), ..Default::default() }
}

/// The events that a session wrote for its packs, by their key.
fn written(session: &Session) -> BTreeMap<String, Value> {
    let requests = session.requests("/state/m.room.image_pack/").into_iter();
    requests.map(|(_, path, content)| (path.rsplit('/').next().unwrap().to_string(), content)).collect()
}

fn as_state(written: &BTreeMap<String, Value>) -> Vec<Value> {
    let events = written.iter().enumerate().map(|(i, (key, content))| {
        let mut event = state(PACK, key, content.clone());
        event["event_id"] = json!(format!("$copy{i}:test"));
        event["sender"] = json!("@me:test");
        event
    });
    events.collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_own_pack_is_written_in_pieces() {
    let session = Session::with_packs(Script { numbered: true, ..Default::default() }).await;
    session.script.reply("POST", "/createRoom", 200, json!({"room_id": SHELF}));
    let stickers = session.library(400, &"a long description ".repeat(20));
    let remote = session.backend.mirror_pack(&frogs(), &stickers).await.unwrap();
    assert_eq!(remote, format!("{SHELF}/confluence-local-frogs"));

    let made = session.bodies("/createRoom").remove(0);
    assert_eq!((&made["preset"], &made["name"]), (&json!("private_chat"), &json!("Stickers")));
    assert!(made.get("initial_state").is_none_or(|state| state == &json!([])), "{made}");
    let data = |kind: &str| session.requests(&format!("/rooms/{SHELF}/{kind}"));
    assert_eq!(data("account_data/app.confluence.packs")[0].2, json!({}));
    assert_eq!(data("tags/m.lowpriority").len(), 1);
    assert!(!session.requests("/pushrules/").is_empty());
    assert_eq!(session.requests("/upload").len(), 400);

    let events = written(&session);
    assert!(events.len() > 1);
    let mut images = BTreeSet::new();
    for (key, content) in &events {
        assert!(content.to_string().len() <= 60_000, "{key}: {}", content.to_string().len());
        assert_eq!(content["fi.mau.combined_pack_key"], "confluence-local-frogs");
        assert_eq!(content["fi.mau.combined_pack_count"], events.len());
        assert_eq!(content["pack"]["usage"], json!(["sticker"]));
        images.extend(content["images"].as_object().unwrap().keys().cloned());
    }
    assert_eq!(images.len(), 400);
    let first = &events["confluence-local-frogs"];
    assert_eq!((&first["fi.mau.combined_pack_index"], &first["pack"]["display_name"]), (&json!(0), &json!("Frogs")));
    let image = &first["images"]["local-frogs-1"];
    assert_eq!((&image["info"]["w"], &image["info"]["mimetype"]), (&json!(512), &json!("image/webp")));
    assert_eq!(image["body"].as_str().unwrap().chars().count(), 200);
    let second = &events["confluence-local-frogs-2"];
    assert_eq!(second["fi.mau.combined_pack_index"], 1);
    assert_eq!(second["pack"]["display_name"], "Frogs (part 2)");
    let keys: Vec<&str> = events.keys().map(String::as_str).collect();
    assert_eq!(session.data(ENABLED), enabled(SHELF, &keys));

    // The room comes with what was written: it is no chat, and its packs are
    // those of the library.
    session.script.updates.lock().unwrap().push(json!({SHELF: shelf(&as_state(&events))}));
    session.settled().await;
    assert!(session.chat(SHELF).is_none());
    assert!(session.host.packs.lock().unwrap().is_empty() && session.library_told().is_empty());

    // With fewer stickers it takes one event, and the others go.
    session.script.log.lock().unwrap().clear();
    assert_eq!(session.backend.mirror_pack(&frogs(), &stickers[..3]).await.unwrap(), remote);
    let events = written(&session);
    assert_eq!(events["confluence-local-frogs"]["images"].as_object().unwrap().len(), 3);
    assert!(events["confluence-local-frogs"].get("fi.mau.combined_pack_key").is_none());
    let mut others = events.iter().filter(|(key, _)| *key != "confluence-local-frogs");
    assert!(others.all(|(_, content)| *content == json!({})));
    assert_eq!(events.len(), keys.len());
    assert_eq!(session.data(ENABLED), enabled(SHELF, &["confluence-local-frogs"]));
    assert!(session.requests("/upload").is_empty() && session.requests("/createRoom").is_empty());

    session.script.log.lock().unwrap().clear();
    let mut room = json!({"timeline": {"limited": false, "events": as_state(&events)}});
    for (i, event) in room["timeline"]["events"].as_array_mut().unwrap().iter_mut().enumerate() {
        event["event_id"] = json!(format!("$again{i}:test"));
    }
    session.script.updates.lock().unwrap().push(json!({SHELF: room}));
    session.settled().await;
    session.backend.unmirror_pack(&remote).await.unwrap();
    assert_eq!(written(&session), BTreeMap::from([("confluence-local-frogs".to_string(), json!({}))]));
    assert_eq!(session.data(ENABLED), json!({"rooms": {}}));
    // Nothing else is taken for a copy.
    let other = session.backend.unmirror_pack("!room:test/cats").await;
    assert_eq!(refused(other), "This pack cannot be found");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mirroring_twice_writes_nothing() {
    let session = Session::with_packs(Script { numbered: true, ..Default::default() }).await;
    session.script.reply("POST", "/createRoom", 200, json!({"room_id": SHELF}));
    let stickers = session.library(3, "🐸");
    let remote = session.backend.mirror_pack(&frogs(), &stickers).await.unwrap();
    let events = written(&session);
    assert_eq!(events["confluence-local-frogs"]["images"]["local-frogs-2"]["body"], "🐸");
    let changes = || {
        let log = session.script.log.lock().unwrap();
        log.iter().filter(|line| !line.contains("/account_data/im.ponies.user_emotes")).cloned().collect::<Vec<_>>()
    };
    // Before the server tells of it and after.
    for told in [false, true] {
        if told {
            session.script.updates.lock().unwrap().push(json!({SHELF: shelf(&as_state(&events))}));
            session.settled().await;
        }
        session.script.log.lock().unwrap().clear();
        assert_eq!(session.backend.mirror_pack(&frogs(), &stickers).await.unwrap(), remote);
        assert_eq!(changes(), Vec::<String>::new(), "{told}");
    }
    // What failed at the end is done the next time.
    session.script.reply("PUT", "/account_data/m.image_pack.rooms", 400, no());
    let newts = StickerPack { id: "local:newts".into(), ..frogs() };
    assert!(session.backend.mirror_pack(&newts, &stickers).await.is_err());
    session.script.replies.lock().unwrap().retain(|(method, ..)| *method != "PUT");
    session.backend.mirror_pack(&newts, &stickers).await.unwrap();
    let keys = ["confluence-local-frogs", "confluence-local-newts"];
    assert_eq!(session.data(ENABLED), enabled(SHELF, &keys));

    // A sticker of a copy is one of the pack that it was copied from.
    let address = events["confluence-local-frogs"]["images"]["local-frogs-1"]["url"].as_str().unwrap();
    session.update(ROOM, json!([sticker_event("$copied:test", address, json!({}))]));
    wait_for("the sticker", || stored(&session.host, "$copied:test").is_some()).await;
    let Content::Media(media) = stored(&session.host, "$copied:test").unwrap().content else { panic!("no sticker") };
    assert_eq!(media.pack.as_deref(), Some("local:frogs"));

    // A pack of emoji says so, and is another one.
    let emoji = StickerPack { id: "local:toads".into(), kind: "emoji".into(), ..frogs() };
    session.backend.mirror_pack(&emoji, &stickers).await.unwrap();
    assert_eq!(written(&session)["confluence-local-toads"]["pack"]["usage"], json!(["emoticon"]));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_device_finds_the_pack_room() {
    let copy = json!({"pack": {"display_name": "Frogs", "usage": ["sticker"]},
        "images": {"local-frogs-1": image("one")}});
    let mut event = state(PACK, "confluence-local-frogs", copy);
    event["event_id"] = json!("$copy:test");
    let script = Script {
        more_rooms: vec![(SHELF, shelf(&[event]))],
        media: HashMap::from([("one", png(1))]),
        ..Default::default()
    };
    script.set_account_data(ENABLED, enabled(SHELF, &["confluence-local-frogs"]));
    let session = Session::with_packs(script).await;
    // It is a pack of the user, and its room is no chat.
    let id = format!("matrix:{SHELF}/confluence-local-frogs");
    wait_for("the pack", || session.pack(&id).is_some_and(|pack| pack.have == 1)).await;
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.folder.as_str(), pack.owned), ("mine", true));
    assert!(session.chat(SHELF).is_none());

    let toads = StickerPack { id: "local:toads".into(), title: "Toads".into(), ..frogs() };
    let remote = session.backend.mirror_pack(&toads, &session.library(1, "x")).await.unwrap();
    assert_eq!(remote, format!("{SHELF}/confluence-local-toads"));
    assert!(session.requests("/createRoom").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_without_rooms_keeps_no_packs() {
    let session = Session::with_packs(Script::default()).await;
    let caps = |name: &str| session.backend.caps().iter().any(|cap| cap == name);
    assert!(caps("packs") && caps("packs.own"));
    session.script.reply("POST", "/createRoom", 403, json!({"errcode": "M_FORBIDDEN", "error": "no"}));
    session.host.states.lock().unwrap().clear();
    for _ in 0..2 {
        let copied = session.backend.mirror_pack(&frogs(), &session.library(1, "x")).await;
        assert_eq!(refused(copied), "This account cannot keep packs of its own");
    }
    assert_eq!(session.requests("/createRoom").len(), 1);
    assert!(session.requests("/upload").is_empty());
    assert!(caps("packs") && !caps("packs.own"));
    // Which the daemon asks for again when it is told so.
    assert_eq!(*session.host.states.lock().unwrap(), [AccountState::Online]);
    // The next connection tries again.
    session.backend.disconnect().await;
    session.backend.connect().await.unwrap();
    assert!(session.backend.caps().iter().any(|cap| cap == "packs.own"));
    session.backend.disconnect().await;
}

const FROGS: &str = "https://t.me/addstickers/Frogs";
const TOADS: &str = "https://t.me/addstickers/Toads";

/// An account of Beeper with a Telegram that brings packs and a WhatsApp that
/// does not.
async fn networks() -> Session {
    let bridge = |login: &str| {
        let login = json!({login: {"state_event": "CONNECTED", "remote_id": login}});
        json!({"bridgeState": {"stateEvent": "RUNNING"}, "remoteState": login})
    };
    let mut script = beeper_script(&[]);
    script.media = HashMap::from([("one", png(1)), ("two", png(2))]);
    *script.whoami.lock().unwrap() =
        json!({"user": {"bridges": {"whatsapp": bridge("+521"), "telegram": bridge("20")}}});
    script.reply("GET", "whatsapp/_matrix/provision/v3/capabilities", 200, json!({"resolve_identifier": {}}));
    script.reply("GET", "telegram/_matrix/provision/v3/capabilities", 200, json!({"image_pack_import": true}));
    let list = json!({"packs": [{"url": TOADS, "title": "Toads!", "count": 7}, {"pack_url": FROGS}]});
    script.reply("GET", LIST, 200, list);
    Session::with_packs(script).await
}

const LIST: &str = "telegram/_matrix/provision/v3/image_pack/list";

#[tokio::test(flavor = "multi_thread")]
async fn the_packs_of_a_network_stay_until_it_says_otherwise() {
    let session = networks().await;
    let [frogs, toads] = [FROGS, TOADS].map(|url| format!("matrix:url:{url}"));
    let there = |session: &Session| session.pack(&frogs).is_some() && session.pack(&toads).is_some();
    // Nobody has to open one for the rest to be known.
    wait_for("the packs", || there(&session)).await;
    assert_eq!(session.pack(&toads).unwrap().title, "Toads!");
    session.settled().await;
    // More rounds of the same connection do not ask again.
    session.script.log.lock().unwrap().clear();
    session.script.set_account_data(ENABLED, json!({"rooms": {}}));
    session.settled().await;
    assert!(session.requests("image_pack/list").is_empty());

    let whoami = session.script.whoami.lock().unwrap().clone();
    let mut away = whoami.clone();
    away["user"]["bridges"]["telegram"]["remoteState"]["20"]["state_event"] = json!("TRANSIENT_DISCONNECT");
    let mut signed_out = whoami.clone();
    signed_out["user"]["bridges"]["telegram"]["remoteState"] = json!({});
    // The bridge does not answer, neither does whoever knows the bridges, or
    // the network is not connected.
    let mut session = session;
    let failing = json!({"errcode": "M_UNKNOWN", "error": "later"});
    session.script.reply("GET", LIST, 502, failing);
    for (what, answer) in [("list", whoami.clone()), ("bridges", Value::Null), ("network", away)] {
        *session.script.whoami.lock().unwrap() = answer;
        session = session.restarted().await;
        wait_for("the packs again", || [&frogs, &toads].iter().all(|id| session.filed().contains(id))).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(session.requests("image_pack/list").len(), usize::from(what == "list"), "{what}");
        assert!(!session.filed().iter().any(|id| id.starts_with('-')), "{what}: {:?}", session.filed());
        assert!(there(&session), "{what}");
    }
    // An answer without one of them takes it away, and so does the end of the
    // account in that network.
    *session.script.whoami.lock().unwrap() = whoami;
    session.script.reply("GET", LIST, 200, json!({"packs": [TOADS]}));
    session = session.restarted().await;
    wait_for("the end of one", || session.pack(&frogs).is_none()).await;
    assert!(session.pack(&toads).is_some());
    *session.script.whoami.lock().unwrap() = signed_out;
    session = session.restarted().await;
    wait_for("the end of the other", || session.pack(&toads).is_none()).await;
    session.backend.disconnect().await;
}

/// The packs of the account stay there with the import off, except for the one
/// that somebody opens.
#[tokio::test(flavor = "multi_thread")]
async fn a_pack_is_opened_with_the_import_off() {
    let packs = [
        (PACK, "k", json!({"pack": {"display_name": "Cats"}, "images": {"a": image("one")}})),
        (PACK, "l", json!({"images": {"b": image("two")}})),
    ];
    let mut settings = Settings::default();
    settings.stickers.import = false;
    let script = with_room(&packs, &["k", "l"]);
    *script.changed.lock().unwrap() = false;
    let session = Session::ready_with(script, settings).await;
    session.settled().await;
    assert!(session.filed().is_empty());
    let id = format!("matrix:{SHELF}/k");
    session.backend.fetch_pack(&id).await.unwrap();
    assert_eq!(session.library_told(), [("a".into(), id.clone(), 0)]);
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.title.as_str(), pack.have), ("Cats", 1));
    for nowhere in ["matrix:!nowhere:test/k", "name:Nobody"] {
        assert_eq!(refused(session.backend.fetch_pack(nowhere).await), "This pack cannot be found");
    }
    assert_eq!(session.filed(), [id.clone(), format!("+{id}"), id]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn importing_through_the_bridge() {
    let session = networks().await;
    let path = "telegram/_matrix/provision/v3/image_pack/import";
    session.script.reply("GET", path, 200, brought("The frogs", "f_1", "one", None));
    session.script.reply("POST", path, 200, json!({"room_id": SHELF, "state_keys": ["k"]}));

    // Looked at before it is installed, by its address or its name.
    session.backend.fetch_pack(&format!("url:{FROGS}")).await.unwrap();
    let id = format!("matrix:url:{FROGS}");
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.title.as_str(), pack.folder.as_str()), ("The frogs", "loose"));
    assert_eq!((pack.count, pack.have, pack.short_name.as_deref()), (1, 1, Some("Frogs")));
    assert_eq!(session.library_told(), [("f_1".into(), id.clone(), 0)]);
    session.backend.fetch_pack("matrix:name:Frogs").await.unwrap();
    assert_eq!(session.library_told().len(), 2);
    assert_eq!(refused(session.backend.fetch_pack("name:Nobody").await), "This pack cannot be found");
    // The rest of what the network has is told, without anything in it.
    let toads = format!("matrix:url:{TOADS}");
    wait_for("the other pack", || session.pack(&toads).is_some()).await;
    let pack = session.pack(&toads).unwrap();
    assert_eq!((pack.title.as_str(), pack.count, pack.have), ("Toads!", 7, 0));

    // Which does not take away what is known of the one that was looked at.
    assert_eq!(session.pack(&id).unwrap().count, 1);

    for (pack, address) in [(&id, FROGS), (&format!("{id}?a=1&b=2#c"), "https://t.me/addstickers/Frogs?a=1%26b=2#c")] {
        session.backend.install_pack(pack, true).await.unwrap();
        let asked = session.requests(path);
        let (method, asked, _) = asked.last().unwrap();
        assert_eq!(method, "POST");
        let query = asked.split_once('?').unwrap().1.replace("%3F", "?").replace("%3D", "=");
        assert_eq!(query, format!("user_id=@me:beeper.com&login_id=20&pack_url={address}"));
    }
    // No bridge of the network of this one brings packs.
    let nobody = session.backend.install_pack("url:https://wa.me/stickerpack/x?a=1&b=2", true).await;
    assert_eq!(refused(nobody), "This pack cannot be found");
    assert!(session.requests("whatsapp/_matrix/provision/v3/image_pack").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_is_told_when_sending() {
    let packs = [(PACK, "k", json!({"images": {"other": image("two"), "wave": image("sent")}}))];
    let mut script = with_room(&packs, &["k"]);
    let data = webp_file(false, 512, 512);
    script.media.insert("sent", data.clone());
    let session = Session::with_packs(script).await;
    wait_for("the stickers", || session.library_told().len() == 2).await;
    let sticker = || OutgoingMedia { kind: MediaKind::Sticker, ..Default::default() };
    let sent = session.send_file(ROOM, "a.webp", &data, sticker()).await;
    let source = json!({"room_id": SHELF, "state_key": "k", "shortcode": "wave"});
    assert_eq!(sent["com.beeper.msc4459.image_source_packs"], json!({"mxc://test/file": source}));
    let sent = session.send_file(ROOM, "b.webp", &webp_file(false, 512, 100), sticker()).await;
    assert!(sent.get("com.beeper.msc4459.image_source_packs").is_none(), "{sent}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_of_emoji_is_no_sticker_pack() {
    let emoji = json!({"pack": {"display_name": "Little", "usage": ["emoticon"], "avatar_url": "mxc://test/two"},
        "images": {"a": image("one"), "b": image("three")}});
    let session = Session::with_packs(with_room(&[(PACK, "k", emoji)], &["k"])).await;
    let id = format!("matrix:{SHELF}/k");
    wait_for("its picture", || session.pack(&id).is_some_and(|pack| pack.icon.is_some())).await;
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.kind.as_str(), pack.folder.as_str()), ("emoji", "emoji"));
    assert_eq!((pack.count, pack.have), (2, 0));
    // Only its picture was downloaded, until somebody opens it.
    assert_eq!(*session.script.downloads.lock().unwrap(), ["two"]);
    assert!(session.library_told().is_empty());
    session.backend.fetch_pack(&id).await.unwrap();
    assert_eq!(session.library_told(), [("a".into(), id.clone(), 0), ("b".into(), id.clone(), 1)]);
    assert_eq!(session.pack(&id).unwrap().have, 2);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_received_sticker_names_its_pack() {
    let pack = |code: &str, id: &str| json!({"images": {code: image(id)}});
    let packs = [(PACK, "k", pack("a", "one")), (PACK, "off", pack("b", "two"))];
    let session = Session::with_packs(with_room(&packs, &["k"])).await;
    let names = async |event: Value| {
        let id = event["event_id"].as_str().unwrap().to_string();
        session.update(ROOM, json!([event]));
        wait_for(&id, || stored(&session.host, &id).is_some()).await;
        let Content::Media(media) = stored(&session.host, &id).unwrap().content else { panic!("no sticker") };
        media.pack
    };
    let nothing = json!({});
    let known = names(sticker_event("$1:test", "mxc://test/one", nothing.clone())).await;
    assert_eq!(known, Some(format!("matrix:{SHELF}/k")));
    assert_eq!(names(sticker_event("$2:test", "mxc://test/unknown", nothing.clone())).await, None);
    // The message says it, also of a pack that is not switched on.
    let mut told = sticker_event("$3:test", "mxc://test/copy", nothing);
    let source = json!({"room_id": SHELF, "state_key": "off", "shortcode": "b"});
    told["content"]["com.beeper.msc4459.image_source_packs"] = json!({"mxc://test/copy": source});
    assert_eq!(names(told).await, Some(format!("matrix:{SHELF}/off")));
    session.backend.fetch_pack(&format!("matrix:{SHELF}/off")).await.unwrap();
    assert_eq!(session.pack(&format!("matrix:{SHELF}/off")).unwrap().have, 1);

    // Of another network it has the address, and the pack is offered.
    let bridged = json!({"fi.mau.bridged_sticker": {"network": "telegram", "id": "1", "pack_url": FROGS}});
    let id = format!("matrix:url:{FROGS}");
    assert_eq!(names(sticker_event("$4:test", "mxc://test/frog", bridged)).await, Some(id.clone()));
    wait_for("the pack", || session.pack(&id).is_some()).await;
    let pack = session.pack(&id).unwrap();
    assert_eq!((pack.title.as_str(), pack.folder.as_str(), pack.have), ("Frogs", "loose", 0));
    // Who does not want it any more has it taken away.
    session.backend.install_pack(&id, false).await.unwrap();
    wait_for("the end of the pack", || session.pack(&id).is_none()).await;
    session.backend.disconnect().await;
}

/// A pack that went to another network and came back with its bridge.
#[tokio::test(flavor = "multi_thread")]
async fn a_pack_that_comes_back_is_no_new_one() {
    let mut returned = image("two");
    returned["info"]["fi.mau.bridged_sticker"] = json!({"network": "telegram", "id": "1"});
    let packs = [
        (PACK, "k", json!({"images": {"a": image("one")}})),
        (PACK, "l", json!({"images": {"b": returned, "c": image("three")}})),
    ];
    let mut script = with_room(&packs, &["k", "l"]);
    script.media.insert("two", png(1));
    let session = Session::with_packs(script).await;
    let id = |key: &str| format!("matrix:{SHELF}/{key}");
    wait_for("the packs", || session.pack(&id("l")).is_some_and(|pack| pack.have == 2)).await;
    assert_eq!(session.library_told(), [("a".into(), id("k"), 0), ("c".into(), id("l"), 1)]);
    session.backend.disconnect().await;
}
