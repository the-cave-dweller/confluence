//! Contacts, new chats and groups, and addresses.

use confluence_core::model::ChatSettings;

use super::entering::{member, refused};
use super::pages::{GROUP, LUIS, levels, plain_group};
use super::people::group;
use super::*;

const SOON: &str = "!soon:beeper.local";
const EVA: &str = "@whatsapp_34600000000:beeper.local";
const TELEGRAM: &str = "telegram/_matrix/provision/v3/";
const WHATSAPP: &str = "whatsapp/_matrix/provision/v3/";

/// An account of Beeper with a WhatsApp and a Telegram that are connected, and
/// what their bridges can do.
async fn two_networks(more: Vec<(&'static str, Value)>) -> Session {
    let bridge = |login: &str| {
        let login = json!({login: {"state_event": "CONNECTED", "remote_id": login}});
        json!({"bridgeState": {"stateEvent": "RUNNING"}, "remoteState": login})
    };
    let mut script = beeper_script(&[]);
    script.more_rooms.extend(more);
    let bridges = json!({"whatsapp": bridge("+521"), "telegram": bridge("20")});
    *script.whoami.lock().unwrap() = json!({"user": {"bridges": bridges}});
    // Nobody else asks the bridges anything, as the packs of the account would.
    let mut settings = Settings::default();
    settings.stickers.import = false;
    let session = Session::ready_with(script, settings).await;
    let everything = json!({
        "resolve_identifier": {"create_dm": true, "contact_list": true, "search": true, "lookup_phone": true,
            "lookup_username": true},
        "group_creation": {"channel": {}, "group": {"disappear": {"settings": {"types": ["after_read"]}}}},
    });
    session.script.reply("GET", "whatsapp/_matrix/provision/v3/capabilities", 200, everything);
    let some = json!({"resolve_identifier": {"contact_list": true, "lookup_username": true}});
    session.script.reply("GET", "telegram/_matrix/provision/v3/capabilities", 200, some);
    let contacts = json!({"contacts": [
        {"id": "5215500000000", "name": "Ana", "identifiers": ["tel:+5215500000000"], "mxid": ANA,
            "dm_room_mxid": CHAT},
        {"id": "34600000000", "name": "Eva", "identifiers": ["tel:+34600000000"], "mxid": EVA},
        {"id": "34700000000", "name": {"text": "Max"}, "identifiers": ["tel:+34700000000"]},
    ]});
    session.script.reply("GET", "whatsapp/_matrix/provision/v3/contacts", 200, contacts);
    let contacts = json!({"contacts": [{"id": "77", "name": "Eva", "identifiers": ["telegram:eva"]}]});
    session.script.reply("GET", "telegram/_matrix/provision/v3/contacts", 200, contacts);
    session.script.reply("POST", "/search_users", 200, json!({"results": []}));
    session.script.reply("POST", "/user_directory/search", 200, json!({"limited": false, "results": []}));
    session
}

fn shown(contacts: &[Contact]) -> Vec<(&str, &str, Option<&str>)> {
    contacts.iter().map(|one| (one.name.as_str(), one.detail.as_deref().unwrap(), one.chat.as_deref())).collect()
}

fn no_such_thing() -> Value {
    json!({"errcode": "M_NOT_FOUND", "error": "nobody"})
}

impl Session {
    /// The group a bridge made comes in the next sync.
    fn arrives(&self, room: &str, content: Value) {
        self.script.updates.lock().unwrap().push(json!({room: content}));
    }

    /// Waits until the server was asked for something.
    async fn asked_for(&self, what: &str) {
        wait_for(what, || !self.requests(what).is_empty()).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn contacts_of_two_networks_are_merged() {
    let session = two_networks(Vec::new()).await;
    let all = session.backend.contacts(None).await.unwrap();
    let expected = [
        ("Ana", "WhatsApp · +5215500000000", Some(CHAT)),
        ("Eva", "Telegram · @eva", None),
        ("Eva", "WhatsApp · +34600000000", None),
        ("Max", "WhatsApp · +34700000000", None),
    ];
    let mut found = shown(&all);
    found.sort();
    assert_eq!(found, expected);
    let ids: BTreeSet<&str> = all.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids, BTreeSet::from([ANA, EVA, "net:telegram:20:77", "net:whatsapp:+521:34700000000"]));
    assert!(all.iter().all(|one| one.account == ACCOUNT));
    // The account is named as it is, whatever its number has in it.
    let asked = session.requests("whatsapp/_matrix/provision/v3/contacts").remove(0).1;
    assert!(asked.contains("user_id=@me:beeper.com") && asked.contains("login_id=+521"), "{asked}");
    // Without a query nobody is looked up, and the list is kept.
    assert_eq!(shown(&session.backend.contacts(Some("max")).await.unwrap()), [expected[3]]);
    assert_eq!(session.requests("/v3/contacts").len(), 2);
    assert_eq!(session.requests("/capabilities").len(), 2);
    assert_eq!(session.requests("/user_directory/").len(), 1);
    assert!(session.requests("/resolve_identifier/").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_number_is_looked_up_on_the_network() {
    let session = two_networks(Vec::new()).await;
    let bob = json!({"id": "34999999999", "name": "Bob", "identifiers": ["tel:+34999999999"]});
    session.script.reply("GET", "/resolve_identifier/+34999999999", 200, bob);
    let found = session.backend.contacts(Some("+34 999-999-999")).await.unwrap();
    assert_eq!(shown(&found), [("Bob", "WhatsApp · +34999999999", None)]);
    assert_eq!(session.bodies("/search_users"), [json!({"query": "+34 999-999-999"})]);
    // Only the network that finds people by their number was asked.
    let asked = |what: &str| session.requests(&format!("{what}resolve_identifier/")).len();
    assert_eq!((asked(WHATSAPP), asked(TELEGRAM)), (1, 0));

    // By a name both can be, and one knows nobody.
    let leo = json!({"id": "88", "name": "Leo", "identifiers": ["telegram:leo"]});
    session.script.reply("GET", "whatsapp/_matrix/provision/v3/resolve_identifier/leo", 404, no_such_thing());
    session.script.reply("GET", "telegram/_matrix/provision/v3/resolve_identifier/leo", 200, leo);
    let found = session.backend.contacts(Some("@leo")).await.unwrap();
    assert_eq!(shown(&found), [("Leo", "Telegram · @leo", None)]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_without_the_path_is_left_out() {
    let session = two_networks(Vec::new()).await;
    session.script.reply("GET", "whatsapp/_matrix/provision/v3/capabilities", 404, no_such_thing());
    for _ in 0..2 {
        let all = session.backend.contacts(None).await.unwrap();
        assert_eq!(all.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["Ana", "Eva"]);
    }
    // It is not asked twice what is not there.
    assert_eq!(session.requests("whatsapp/_matrix/provision/v3/capabilities").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn starting_a_bridged_chat_returns_its_room() {
    let session = two_networks(Vec::new()).await;
    // The one there is needs nobody.
    assert_eq!(session.backend.start_chat(ANA).await.unwrap(), CHAT);
    assert!(session.requests("/create_dm/").is_empty());

    session.backend.contacts(None).await.unwrap();
    let answer = json!({"id": "34700000000", "name": "Max", "dm_room_mxid": SOON});
    session.script.reply("POST", "/create_dm/34700000000", 200, answer);
    let (started, ()) = tokio::join!(session.backend.start_chat("net:whatsapp:+521:34700000000"), async {
        session.asked_for("/join").await;
        // It is not there until the server sends it.
        assert!(session.chat(SOON).is_none());
        session.arrives(SOON, beeper_room(&[], &talk()));
    });
    assert_eq!(started.unwrap(), SOON);
    assert_eq!(session.chat(SOON).unwrap().network.as_deref(), Some("whatsapp"));

    // Somebody from a chat is named by what is in their id.
    let refusal = json!({"errcode": "M_FORBIDDEN", "error": "they do not want"});
    session.script.reply("POST", "/create_dm/5215500000001", 403, refusal);
    assert_eq!(refused(session.backend.start_chat(LUIS).await), "The network refused it");
    assert_eq!(refused(session.backend.start_chat("net:signal:1:2").await), "The network refused it");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_of_the_network() {
    let session = two_networks(Vec::new()).await;
    session.backend.contacts(None).await.unwrap();
    let failed = json!({"34700000000": {"reason": "not in the contacts"}});
    let answer = json!({"id": "120363", "mxid": SOON, "failed_participants": failed});
    session.script.reply("POST", "/create_group/group", 200, answer);
    let members = [EVA.to_string(), "net:whatsapp:+521:34700000000".to_string()];
    let settings = ChatSettings { disappearing: Some(86_400), ..Default::default() };
    let bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    let (made, ()) = tokio::join!(
        session.backend.new_chat("group", " Trip ", Some("In May"), None, &members, &settings, None),
        async {
            session.asked_for("/create_group/").await;
            session.arrives(SOON, group(&[(EVA, "Eva"), (BRIDGE, "Bot")], &[bridge]));
        }
    );
    assert_eq!(made.unwrap(), SOON);
    let body = session.bodies("/create_group/").remove(0);
    assert_eq!(body, json!({"type": "group", "participants": ["34600000000", "34700000000"], "name": {"name": "Trip"},
        "topic": {"topic": "In May"}, "disappear": {"type": "after_read", "timer": 86_400_000}}));
    let line = stored(&session.host, &format!("missing:{SOON}")).unwrap();
    let Content::Service(line) = line.content else { panic!("no line") };
    assert_eq!((line.text.as_str(), line.targets), ("Some people could not be added", vec!["Max".to_string()]));

    // What the other network decides is not promised.
    let settings = ChatSettings { approval: Some(true), ..Default::default() };
    let refusal = refused(session.backend.new_chat("group", "Trip", None, None, &members, &settings, None).await);
    assert_eq!(refusal, "You cannot do this in this chat");
    // One that makes no groups.
    let of_telegram = session.backend.create_group("Trip", &["net:telegram:20:77".to_string()]).await;
    assert_eq!(refused(of_telegram), "The network refused it");
    assert_eq!(session.requests("/create_group/").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_networks_in_one_group_are_refused() {
    let session = two_networks(Vec::new()).await;
    session.backend.contacts(None).await.unwrap();
    for other in ["net:telegram:20:77", "@friend:beeper.com"] {
        let made = session.backend.create_group("Trip", &[EVA.to_string(), other.to_string()]).await;
        assert_eq!(refused(made), "A group cannot mix networks", "{other}");
    }
    assert!(session.requests("/create_group/").is_empty() && session.requests("/createRoom").is_empty());
    session.backend.disconnect().await;
}

/// What a bridge can do and whom it knows are kept for a while, but not when
/// its answer could not be read.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_answer_of_a_bridge_is_not_kept() {
    let session = two_networks(Vec::new()).await;
    let names = async || {
        let all = session.backend.contacts(None).await.unwrap();
        all.into_iter().map(|one| one.name).collect::<Vec<_>>()
    };
    *session.script.cut.lock().unwrap() = vec![("GET", "telegram/_matrix/provision/v3/capabilities")];
    assert_eq!(names().await, ["Ana", "Eva", "Max"]);
    *session.script.cut.lock().unwrap() = vec![("GET", "telegram/_matrix/provision/v3/contacts")];
    assert_eq!(names().await, ["Ana", "Eva", "Max"]);
    session.script.cut.lock().unwrap().clear();
    assert_eq!(names().await, ["Ana", "Eva", "Eva", "Max"]);
    session.backend.disconnect().await;
}

/// Not all that is in the id of a network can be in one of Matrix, so what the
/// bridge says in the room counts.
#[tokio::test(flavor = "multi_thread")]
async fn somebody_from_a_chat_has_the_id_of_their_network() {
    let (sam, bot) = ("@slackgo_t01-u02:beeper.local", "@slackgobot:beeper.local");
    let there = json!({"membership": "join", "displayname": "Sam", "com.beeper.bridge.remote_id": "T01-U02",
        "com.beeper.bridge.service": "slackgo"});
    let there = [bridge_event("m.bridge", bot, "slackgo"), member(sam, sam, there)];
    let mut script = beeper_script(&[]);
    script.more_rooms.push((GROUP, group(&[(bot, "Bot")], &there)));
    let login = json!({"T01-U01": {"state_event": "CONNECTED", "remote_id": "T01-U01"}});
    let slack = json!({"bridgeState": {"stateEvent": "RUNNING"}, "remoteState": login});
    *script.whoami.lock().unwrap() = json!({"user": {"bridges": {"slackgo": slack}}});
    let session = Session::ready(script).await;
    session.script.reply("POST", "/create_dm/", 403, json!({"errcode": "M_FORBIDDEN", "error": "no"}));
    for asked in 1..=2 {
        assert_eq!(refused(session.backend.start_chat(sam).await), "The network refused it");
        let requests = session.requests("/create_dm/T01-U02?");
        assert_eq!((requests.len(), session.requests("/create_dm/").len()), (asked, asked));
        // The second time she has been looked at.
        session.backend.members(GROUP, None, MemberFilter::All, None, 50).await.unwrap();
    }
    session.backend.disconnect().await;
}

/// Somebody without an id of Matrix gets one from the bridge.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_is_added_to_a_bridged_group() {
    let bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    let there = group(&[(EVA, "Eva"), (BRIDGE, "Bot")], &[bridge]);
    let session = two_networks(vec![(GROUP, there)]).await;
    let max = "@whatsapp_34700000000:beeper.local";
    let answer = json!({"id": "34700000000", "name": "Max", "mxid": max});
    session.script.reply("GET", "/resolve_identifier/34700000000", 200, answer);
    session.script.reply("GET", "/resolve_identifier/34800000000", 404, no_such_thing());
    let users = ["34700000000", "34800000000"].map(|number| format!("net:whatsapp:+521:{number}"));
    let action = AdminAction::Add { users: users.to_vec(), history: false };
    if !session.has(GROUP, "admin.add") {
        // This bridge does not say what it can do with members.
        assert_eq!(refused(session.backend.administer(GROUP, &action).await), "You cannot do this in this chat");
        let mut features = state("com.beeper.room_features", "", crate::caps::tests::whatsapp_group());
        (features["sender"], features["event_id"]) = (json!(BRIDGE), json!("$features:p"));
        session.update(GROUP, json!([features]));
        wait_for("the option", || session.has(GROUP, "admin.add")).await;
    }
    let result = session.backend.administer(GROUP, &action).await.unwrap();
    assert_eq!(result.refused, [(users[1].clone(), "This person cannot be added here".to_string())]);
    assert_eq!(session.bodies("/invite").remove(0)["user_id"], max);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_chat_and_a_plain_group() {
    let mut script = plain_script();
    script.more_rooms.push(("!eva:test", room_with(&[("@eva:test", "Eva")], &[])));
    let session = Session::ready(script).await;
    let contacts = session.backend.contacts(None).await.unwrap();
    assert!(shown(&contacts).contains(&("Eva", "@eva:test", Some("!eva:test"))), "{contacts:?}");
    let directory = json!({"limited": false, "results": [{"user_id": "@evan:test", "display_name": "Evan"},
        {"user_id": "@me:test", "display_name": "Me"}]});
    session.script.reply("POST", "/user_directory/search", 200, directory);
    assert_eq!(shown(&session.backend.contacts(Some("evan")).await.unwrap()), [("Evan", "@evan:test", None)]);
    // An address of somebody nobody knows is good too.
    session.script.reply("POST", "/user_directory/search", 200, json!({"limited": false, "results": []}));
    let found = session.backend.contacts(Some("@new:test")).await.unwrap();
    assert_eq!((found.len(), found[0].id.as_str(), found[0].name.as_str()), (1, "@new:test", "new"));
    // Also when the directory thinks of others.
    let others = json!({"limited": false, "results": [{"user_id": "@newton:test", "display_name": "Newton"}]});
    session.script.reply("POST", "/user_directory/search", 200, others);
    let found = session.backend.contacts(Some("@new:test")).await.unwrap();
    assert_eq!(shown(&found), [("new", "@new:test", None), ("Newton", "@newton:test", None)]);

    assert_eq!(session.backend.start_chat("@eva:test").await.unwrap(), "!eva:test");
    assert!(session.requests("/createRoom").is_empty());
    session.script.reply("POST", "/createRoom", 200, json!({"room_id": "!made:test"}));
    let (started, ()) = tokio::join!(session.backend.start_chat("@new:test"), async {
        session.asked_for("/createRoom").await;
        session.arrives("!made:test", room_with(&[("@new:test", "New")], &[]));
    });
    assert_eq!(started.unwrap(), "!made:test");
    let body = session.bodies("/createRoom").remove(0);
    assert_eq!((&body["invite"], &body["is_direct"]), (&json!(["@new:test"]), &json!(true)));

    session.script.reply("POST", "/createRoom", 200, json!({"room_id": GROUP}));
    let picture = session.dir.path().join("group.png");
    std::fs::write(&picture, b"stands for a picture").unwrap();
    let settings = ChatSettings {
        approval: Some(true),
        history_for_new: Some(false),
        send: Some(Who::Admins),
        ..Default::default()
    };
    let members = ["@ana:test".to_string(), "@new:test".to_string()];
    let (made, ()) = tokio::join!(
        session.backend.new_chat("group", "Hikes", Some("Every Sunday"), Some(&picture), &members, &settings, None),
        async {
            wait_for("the second room", || session.requests("/createRoom").len() == 2).await;
            session.arrives(GROUP, group(&[("@ana:test", "Ana")], &[levels(json!({"@me:test": 100}))]));
        }
    );
    assert_eq!(made.unwrap(), GROUP);
    let body = session.bodies("/createRoom").remove(1);
    assert_eq!((&body["name"], &body["topic"]), (&json!("Hikes"), &json!("Every Sunday")));
    assert_eq!((&body["preset"], &body["invite"]), (&json!("private_chat"), &json!(members)));
    let initial = body["initial_state"].as_array().unwrap();
    let mut kinds: Vec<&str> = initial.iter().map(|event| event["type"].as_str().unwrap()).collect();
    kinds.sort();
    assert_eq!(kinds, ["m.room.encryption", "m.room.history_visibility", "m.room.join_rules"]);
    assert_eq!(session.requests(&format!("{GROUP}/state/m.room.avatar")).len(), 1);
    let written = session.requests(&format!("{GROUP}/state/m.room.power_levels"));
    assert_eq!(written.iter().find(|(method, ..)| method == "PUT").unwrap().2["events_default"], 50);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_with_a_public_name() {
    let session = Session::ready(plain_script()).await;
    let named = |name: &str| ChatSettings { public_name: Some(name.into()), ..Default::default() };
    let taken = json!({"errcode": "M_ROOM_IN_USE", "error": "there is one"});
    session.script.reply("POST", "/createRoom", 400, taken);
    let make = async |settings: ChatSettings| {
        refused(session.backend.new_chat("group", "Hikes", None, None, &[], &settings, None).await)
    };
    assert_eq!(make(named("#hikes:test")).await, "That name is taken");
    let body = session.bodies("/createRoom").remove(0);
    assert_eq!((&body["room_alias_name"], &body["preset"]), (&json!("hikes"), &json!("public_chat")));
    assert!(body.get("initial_state").is_none());
    // Of another server it cannot be made, and nothing is.
    assert_eq!(make(named("#hikes:other")).await, "The network refused it");
    let slow = ChatSettings { slow_mode: Some(5), ..Default::default() };
    assert_eq!(make(slow).await, "You cannot do this in this chat");
    let refusal = session.backend.new_chat("channel", "News", None, None, &[], &ChatSettings::default(), None).await;
    assert_eq!(refused(refusal), "You cannot do this in this chat");
    let bad = std::path::Path::new("/nowhere/group.png");
    let refusal = session.backend.new_chat("group", "x", None, Some(bad), &[], &ChatSettings::default(), None).await;
    assert_eq!(refused(refusal), "This picture cannot be used");
    assert_eq!(session.requests("/createRoom").len(), 1);
    session.backend.disconnect().await;
}

fn summary(rule: &str) -> Value {
    json!({"room_id": "!club:test", "name": "Club", "topic": "Everybody", "num_joined_members": 12, "join_rule": rule,
        "guest_can_join": false, "world_readable": false, "avatar_url": "mxc://test/club"})
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_is_previewed() {
    let session = Session::ready(plain_script()).await;
    let found = json!({"room_id": "!club:test", "servers": ["test", "other.test"]});
    session.script.reply("GET", "/directory/room/#club:test", 200, found);
    session.script.reply("GET", "summary", 200, summary("knock"));
    let info = session.backend.invite_preview("https://matrix.to/#/%23club:test").await.unwrap();
    assert_eq!((info.name.as_str(), info.about.as_deref(), info.members), ("Club", Some("Everybody"), Some(12)));
    assert_eq!((info.chat.as_str(), info.settings.approval), ("!club:test", Some(true)));
    assert_eq!(info.link.as_deref(), Some("https://matrix.to/#/%23club:test"));
    assert!(info.picture.is_some_and(|path| std::path::Path::new(&path).exists()));
    // Nobody was told that somebody looked.
    let writes = |line: &String| line.starts_with("POST") || line.starts_with("PUT");
    assert!(!session.script.log.lock().unwrap().iter().any(writes));

    // One that is kept to its members, and one that is nowhere.
    session.script.reply("GET", "summary", 404, no_such_thing());
    let info = session.backend.invite_preview("!secret:test").await.unwrap();
    assert_eq!((info.name.as_str(), info.members, info.about), ("!secret:test", None, None));
    assert_eq!(refused(session.backend.invite_preview("#none:test").await), "This address leads nowhere");
    for other in ["https://example.org", "@ana:test", ""] {
        assert_eq!(refused(session.backend.invite_preview(other).await), "This address leads nowhere", "{other}");
    }
    assert!(session.chat("!club:test").is_none());
    session.backend.disconnect().await;
}

/// Only a server that answers can say that a room is kept to its members.
#[tokio::test(flavor = "multi_thread")]
async fn without_an_answer_there_is_no_preview() {
    let session = Session::ready(plain_script()).await;
    session.script.reply("GET", "summary", 500, json!({"errcode": "M_UNKNOWN", "error": "not now"}));
    let failed = session.backend.invite_preview("!club:test").await.unwrap_err();
    assert_eq!(failed.to_string(), "The network did not answer in time");
    // Neither this server nor the one before has another way to tell.
    let unknown = json!({"errcode": "M_UNRECOGNIZED", "error": "what?"});
    session.script.reply("GET", "summary", 400, unknown);
    assert_eq!(session.backend.invite_preview("!club:test").await.unwrap().name, "!club:test");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_with_requests_is_knocked_on() {
    let session = Session::ready(plain_script()).await;
    let club = json!({"room_id": "!club:test", "servers": ["test"]});
    session.script.reply("GET", "/directory/room/#club:test", 200, club.clone());
    session.script.reply("GET", "summary", 200, summary("knock"));
    session.script.reply("POST", "/knock/", 200, club.clone());
    assert_eq!(session.backend.join_chat("#club:test", true).await.unwrap(), "!club:test");
    let asked = session.requests("/knock/");
    assert!(asked.len() == 1 && asked[0].1.contains("via=test"), "{asked:?}");
    assert!(session.requests("/join").is_empty());
    let chat = session.chat("!club:test").unwrap();
    assert_eq!(chat.membership, Membership::Requested);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn joining_by_an_address() {
    let session = Session::ready(plain_script()).await;
    let club = json!({"room_id": "!club:test", "servers": ["test"]});
    session.script.reply("GET", "/directory/room/#club:test", 200, club.clone());
    session.script.reply("GET", "summary", 200, summary("invite"));
    let no = json!({"errcode": "M_FORBIDDEN", "error": "only by invitation"});
    session.script.reply("POST", "/join/", 403, no.clone());
    assert_eq!(refused(session.backend.join_chat("#club:test", true).await), "You need an invitation");
    assert!(session.requests("/knock/").is_empty());

    // Where the server says nothing about the room, asking is tried.
    session.script.reply("GET", "summary", 404, no_such_thing());
    session.script.reply("POST", "/knock/", 403, no);
    assert_eq!(refused(session.backend.join_chat("#club:test", true).await), "You need an invitation");
    assert_eq!(session.requests("/knock/").len(), 1);

    session.script.reply("POST", "/join/", 200, club);
    assert_eq!(session.backend.join_chat("https://matrix.to/#/!club:test?via=test", true).await.unwrap(), "!club:test");
    assert!(session.requests("/join/").last().unwrap().1.contains("via=test"));
    assert_eq!(refused(session.backend.join_chat("https://example.org", true).await), "This address leads nowhere");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_link_makes_no_request_but_the_alias() {
    let session = Session::ready(plain_group(0, &[])).await;
    let hikes = json!({"room_id": GROUP, "servers": ["test"]});
    session.script.reply("GET", "/directory/room/#hikes:test", 200, hikes);
    session.script.reply("GET", "/directory/room/#club:test", 200, json!({"room_id": "!club:test", "servers": []}));
    let opened = session.backend.open_link("matrix:r/hikes:test").await.unwrap();
    assert_eq!((opened.chat.as_str(), opened.message, opened.pack), (GROUP, None, None));
    assert_eq!(session.backend.open_link("https://matrix.to/#/!group:test").await.unwrap().chat, GROUP);
    assert_eq!(refused(session.backend.open_link("#club:test").await), "You are not in this chat");
    assert_eq!(refused(session.backend.open_link("!club:test").await), "You are not in this chat");
    for other in ["https://example.org/#/#hikes:test", "hello"] {
        assert_eq!(refused(session.backend.open_link(other).await), "This address leads nowhere");
    }
    let log = session.script.log.lock().unwrap().clone();
    assert!(log.len() == 2 && log.iter().all(|line| line.contains("/directory/room/")), "{log:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_a_message_names_the_chat_and_the_message() {
    let session = Session::ready(plain_group(0, &[])).await;
    let opened = session.backend.open_link("https://matrix.to/#/!group:test/$some:test?via=test").await.unwrap();
    assert_eq!((opened.chat.as_str(), opened.message.as_deref()), (GROUP, Some("$some:test")));
    // Its own address leads back to it.
    let link = session.backend.message_link(GROUP, "$other:test").await.unwrap();
    assert_eq!(session.backend.open_link(&link).await.unwrap().message.as_deref(), Some("$other:test"));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_a_stranger_does_not_start_a_chat() {
    let session = Session::ready(plain_script()).await;
    let opened = session.backend.open_link("https://matrix.to/#/@ana:test").await.unwrap();
    assert_eq!(opened.chat, ROOMS[0]);
    let stranger = session.backend.open_link("https://matrix.to/#/@new:test").await;
    assert_eq!(refused(stranger), "There is no chat with this person yet");
    assert!(session.script.log.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}
