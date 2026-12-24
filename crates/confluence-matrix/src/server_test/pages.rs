//! The page of a chat, its members and its earlier pictures.

use super::entering::{member, refused};
use super::people::group;
use super::*;

pub const GROUP: &str = "!group:test";

/// A state event with a time and somebody who sent it.
pub fn said(kind: &str, sender: &str, ts: i64, content: Value) -> Value {
    let mut event = state(kind, "", content);
    event["sender"] = json!(sender);
    event["origin_server_ts"] = json!(ts);
    event
}

pub fn levels(users: Value) -> Value {
    state("m.room.power_levels", "", json!({"users": users, "users_default": 0, "events_default": 0, "invite": 0}))
}

impl Session {
    /// Waits until a message is as it should be.
    pub async fn message(&self, chat: &str, id: &str, right: impl Fn(&Message) -> bool) -> Message {
        let message = || self.host.get_message(ACCOUNT, chat, id);
        wait_for(id, || message().is_some_and(|message| right(&message))).await;
        message().unwrap()
    }
}

/// A plain group in which the account can do what `own` allows.
pub fn plain_group(own: i64, more: &[Value]) -> Script {
    let people = [("@luis:test", "Luis"), ("@ana:test", "Ana"), ("@zoe:test", "Zoe"), ("@me:test", "Me")];
    let mut all = vec![levels(json!({"@zoe:test": 100, "@luis:test": 50, "@me:test": own}))];
    all.extend_from_slice(more);
    let mut room = group(&people, &all);
    room["summary"]["m.joined_member_count"] = json!(people.len());
    Script { more_rooms: vec![(GROUP, room)], ..Default::default() }
}

/// A group of a bridged network. `features` is what its bridge declares.
pub fn bridged_group(own: i64, features: Option<Value>, more: &[Value]) -> Script {
    let bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    let people = [(ANA, "Ana"), (BRIDGE, "WhatsApp bridge bot"), (LUIS, "Luis"), (MINE, "Me")];
    let mut all = vec![bridge, levels(json!({BRIDGE: 100, LUIS: 95, MINE: own}))];
    all.extend(features.map(|features| {
        let mut event = state("com.beeper.room_features", "", features);
        event["sender"] = json!(BRIDGE);
        event
    }));
    all.extend_from_slice(more);
    let mut room = group(&people, &all);
    room["summary"]["m.joined_member_count"] = json!(people.len());
    Script { beeper: true, more_rooms: vec![(GROUP, room)], ..Default::default() }
}

pub const LUIS: &str = "@whatsapp_5215500000001:beeper.local";

fn names(members: &[Member]) -> Vec<&str> {
    members.iter().map(|member| member.name.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn info_of_a_plain_group() {
    let script = plain_group(
        50,
        &[
            said("m.room.topic", "@ana:test", 7000, json!({"topic": "Every Sunday"})),
            state("m.room.canonical_alias", "", json!({"alias": "#hikes:test"})),
            state("m.room.join_rules", "", json!({"join_rule": "public"})),
        ],
    );
    let session = Session::ready(script).await;
    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert_eq!((info.name.as_str(), info.about.as_deref()), ("Hikes", Some("Every Sunday")));
    assert_eq!((info.about_by.as_deref(), info.about_ts), (Some("Ana"), Some(7000)));
    assert_eq!((info.members, info.admins, info.requests), (Some(4), Some(3), None));
    assert_eq!(names(&info.first_members.unwrap()), ["Me", "Zoe", "Luis", "Ana"]);
    assert_eq!(info.link.as_deref(), Some("https://matrix.to/#/%23hikes:test"));
    assert_eq!(info.main_link.map(|link| (link.url, link.main)), Some((info.link.unwrap(), true)));
    assert_eq!(info.created, Some(1));
    assert_eq!(info.my_role, MemberRole::Admin);
    assert_eq!(info.my_rights, ["change_info", "delete_messages", "ban", "invite", "pin", "add_admins"]);
    assert_eq!(info.encryption.unwrap().kind, "none");
    assert_eq!((info.bridge, info.presence, info.phone), (None, None, None));
    assert_eq!(info.settings.send, Some(Who::Everyone));
    assert_eq!((info.settings.edit_info, info.settings.add_members), (Some(Who::Admins), Some(Who::Everyone)));
    assert_eq!((info.settings.approval, info.settings.history_for_new), (Some(false), Some(true)));
    assert_eq!(info.settings.public_name.as_deref(), Some("#hikes:test"));
    // The server was asked for the members once.
    session.backend.chat_info(GROUP).await.unwrap();

    let details = session.backend.chat_details(GROUP).await.unwrap();
    assert_eq!((details.topic.as_deref(), details.member_count), (Some("Every Sunday"), Some(4)));
    assert_eq!(names(&details.members), ["Me", "Zoe", "Luis", "Ana"]);
    let roles: Vec<MemberRole> = details.members.iter().map(|member| member.role).collect();
    assert_eq!(roles, [MemberRole::Admin, MemberRole::Owner, MemberRole::Admin, MemberRole::Member]);
    session.backend.disconnect().await;
}

/// What a bridge writes of its people is read, and of anybody else's not.
#[tokio::test(flavor = "multi_thread")]
async fn info_of_a_bridged_direct_chat_has_the_number() {
    let mut ana = state("m.room.member", ANA, json!({"membership": "join", "displayname": "Ana",
        "com.beeper.bridge.identifiers": ["tel:+34600000000", "whatsapp:anita"],
        "com.beeper.bridge.service": "whatsapp"}));
    ana["event_id"] = json!("$ana:test");
    let mut script = beeper_script(&[ana]);
    script.more_rooms.push((GROUP, group(&[(ANA, "Ana"), (BRIDGE, "WhatsApp bridge bot")], &[])));
    let session = Session::ready(script).await;
    let info = session.backend.chat_info(CHAT).await.unwrap();
    assert_eq!((info.name.as_str(), info.own_name), ("Ana", None));
    assert_eq!((info.phone.as_deref(), info.username.as_deref()), (Some("+34600000000"), Some("@anita")));
    assert_eq!(info.encryption.unwrap(), Encryption { kind: "bridge".into(), ..Default::default() });
    assert_eq!((info.members, info.first_members, info.my_role), (None, None, MemberRole::Member));
    assert_eq!((info.common, info.common_count), (vec![GROUP.to_string()], Some(1)));
    let details = session.backend.chat_details(CHAT).await.unwrap();
    assert_eq!((details.address.as_deref(), details.online), (Some("+34600000000"), None));
    // Nobody was asked for what the room already says.
    assert!(session.requests("/profile/").is_empty() && session.requests("/presence/").is_empty());
    session.backend.disconnect().await;
}

/// The profile of somebody the room says nothing about, asked for once.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_is_asked_for_once() {
    let session = Session::ready(beeper_script(&[])).await;
    let profile = json!({"displayname": "Ana", "com.beeper.bridge.identifiers": ["tel:+34600000000"]});
    session.script.reply("GET", "/profile/", 200, profile);
    for _ in 0..2 {
        let info = session.backend.chat_info(CHAT).await.unwrap();
        assert_eq!(info.phone.as_deref(), Some("+34600000000"));
    }
    assert_eq!(session.requests("/profile/").len(), 1);
    let Session { dir: _dir, host, script, backend } = session;
    let backend = restart(&host, backend).await;
    wait_for("the session", || host.states.lock().unwrap().contains(&AccountState::Online)).await;
    assert_eq!(backend.chat_info(CHAT).await.unwrap().phone.as_deref(), Some("+34600000000"));
    let asked = script.log.lock().unwrap().iter().filter(|line| line.contains("/profile/@whatsapp")).count();
    assert_eq!(asked, 1);
    backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn info_of_a_plain_direct_chat() {
    let mut script = plain_script();
    let encryption = state("m.room.encryption", "", json!({"algorithm": "m.megolm.v1.aes-sha2"}));
    script.more_rooms.push(("!secret:test", room_with(&[("@eva:test", "Eva")], &[encryption])));
    let session = Session::ready(script).await;
    session.script.reply("GET", "/presence/", 200, json!({"presence": "online", "last_active_ago": 10}));
    let info = session.backend.chat_info(ROOMS[0]).await.unwrap();
    assert_eq!((info.username.as_deref(), info.phone), (Some("@ana:test"), None));
    assert_eq!(info.presence.unwrap().online, Some(true));
    assert_eq!(info.encryption.unwrap().kind, "none");
    assert_eq!(session.backend.chat_details(ROOMS[0]).await.unwrap().online, Some(true));
    let info = session.backend.chat_info("!secret:test").await.unwrap();
    assert_eq!(info.encryption.unwrap().kind, "end_to_end");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn creation_date_is_not_shown_for_a_bridge() {
    let topic = said("m.room.topic", BRIDGE, 7000, json!({"topic": "Every Sunday"}));
    let session = Session::ready(bridged_group(0, None, &[topic])).await;
    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert_eq!((info.created, info.created_by, info.link, info.main_link), (None, None, None, None));
    // The bot wrote it for somebody it does not name.
    assert_eq!((info.about.as_deref(), info.about_by, info.about_ts), (Some("Every Sunday"), None, None));
    assert_eq!((info.members, info.admins), (Some(3), Some(1)));
    assert_eq!(info.first_members.unwrap()[1].role, MemberRole::Owner);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_topic_change_reaches_the_open_page() {
    let session = Session::ready(plain_group(50, &[])).await;
    let told = || session.host.pages.lock().unwrap().iter().filter(|chat| *chat == GROUP).count();
    let topic = |ts: i64| {
        let mut event = said("m.room.topic", "@ana:test", ts, json!({"topic": format!("{ts}")}));
        event["event_id"] = json!(format!("$topic{ts}:test"));
        json!([event])
    };
    session.update(GROUP, topic(7000));
    session.settled().await;
    // Nobody looks at it.
    assert_eq!(told(), 0);
    session.backend.watch(Some(GROUP)).await;
    session.update(GROUP, topic(7001));
    wait_for("the word", || told() == 1).await;
    assert_eq!(session.backend.chat_info(GROUP).await.unwrap().about.as_deref(), Some("7001"));
    // Many changes in a second are told once.
    for ts in 7002..7006 {
        session.update(GROUP, topic(ts));
    }
    session.settled().await;
    wait_for("the last word", || told() >= 2).await;
    assert!(told() <= 3, "{}", told());
    session.backend.disconnect().await;
}

/// A change that was about to be told when the connection ended does not keep
/// the later ones from being told.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_told_of_on_the_next_connection() {
    let session = Session::ready(plain_group(50, &[])).await;
    let told = || session.host.pages.lock().unwrap().iter().filter(|chat| *chat == GROUP).count();
    let topic = |ts: i64| {
        let mut event = said("m.room.topic", "@ana:test", ts, json!({"topic": format!("{ts}")}));
        event["event_id"] = json!(format!("$topic{ts}:test"));
        json!([event])
    };
    session.backend.watch(Some(GROUP)).await;
    session.update(GROUP, topic(7001));
    wait_for("the word", || told() == 1).await;
    // The second one waits for its second to pass.
    session.update(GROUP, topic(7002));
    wait_for("the second topic", || session.script.updates.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    session.backend.disconnect().await;
    let before = told();
    session.backend.connect().await.unwrap();
    session.update(GROUP, topic(7003));
    wait_for("the third word", || told() > before).await;
    session.backend.disconnect().await;
}

/// What could not be fetched is tried again when the page is opened later, and
/// what the server does not have is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_picture_that_failed_is_fetched_later() {
    let picture = |id: &str, ts: i64| {
        let mut event = said("m.room.avatar", "@ana:test", ts, json!({"url": format!("mxc://test/{id}")}));
        event["event_id"] = json!(format!("${id}:p"));
        event
    };
    let face = json!({"membership": "join", "displayname": "Ana", "avatar_url": "mxc://test/face"});
    let there = [picture("now", 9000), member("@ana:test", "@ana:test", face)];
    let session = Session::ready(plain_group(50, &there)).await;
    let seen = async || {
        let info = session.backend.chat_info(GROUP).await.unwrap();
        let ana = info.first_members.unwrap().into_iter().find(|member| member.name == "Ana").unwrap();
        (info.picture.is_some(), ana.avatar.is_some())
    };
    let asked = || session.requests("/media/").len();
    session.script.reply("GET", "/media/", 400, json!({"errcode": "M_UNKNOWN", "error": "not now"}));
    assert_eq!(seen().await, (false, false));
    // The picture, and the face in two sizes.
    wait_for("the questions", || asked() == 3).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Not at once.
    assert_eq!((seen().await, asked()), ((false, false), 3));
    session.script.replies.lock().unwrap().clear();
    tokio::time::sleep(Duration::from_millis(300)).await;
    seen().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(seen().await, (true, true));

    session.script.reply("GET", "/media/", 404, json!({"errcode": "M_NOT_FOUND", "error": "gone"}));
    session.update(GROUP, json!([picture("gone", 9100)]));
    session.settled().await;
    assert_eq!(seen().await, (false, true));
    tokio::time::sleep(Duration::from_millis(400)).await;
    let before = asked();
    assert!(before > 3);
    seen().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(asked(), before);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn earlier_pictures_come_from_the_history_of_the_room() {
    let picture = |id: &str, url: &str, ts: i64| {
        let mut event = said("m.room.avatar", "@ana:test", ts, json!({"url": format!("mxc://test/{url}")}));
        event["event_id"] = json!(id);
        event
    };
    let mut script = plain_group(50, &[picture("$new:p", "now", 9000)]);
    let bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    let there = json!({"membership": "join", "displayname": "Ana", "avatar_url": "mxc://test/ana"});
    let bridged = group(&[(BRIDGE, "Bot")], &[bridge, member(ANA, ANA, there)]);
    script.more_rooms.push((CHAT, bridged));
    let session = Session::ready(script).await;
    let page = |events: Value, end: Value| json!({"start": "a", "end": end, "chunk": events});
    let first = [picture("$new:p", "now", 9000), picture("$b:p", "before", 8000), picture("$c:p", "now", 7000)];
    session.script.reply("GET", "/messages", 200, page(json!(first), json!("t1")));
    let (pictures, next) = session.backend.pictures(GROUP, None).await.unwrap();
    let place = |id: &str| session.dir.path().join("media").join(format!("avatar-full-test_{id}"));
    assert_eq!(pictures, ["now", "before"].map(|id| place(id).to_str().unwrap().to_string()));
    assert!(place("before").exists() && next.as_deref() == Some("t1"));
    let asked = session.requests("/messages").remove(0).1;
    assert!(asked.contains("dir=b") && asked.contains("m.room.avatar"), "{asked}");

    session.script.reply("GET", "/messages", 200, page(json!([picture("$d:p", "first", 100)]), json!("t2")));
    let (pictures, next) = session.backend.pictures(GROUP, Some("t1")).await.unwrap();
    assert_eq!((pictures.len(), next.as_deref()), (1, Some("t2")));
    assert!(session.requests("/messages").last().unwrap().1.contains("from=t1"));
    session.script.reply("GET", "/messages", 200, page(json!([]), json!("t3")));
    assert_eq!(session.backend.pictures(GROUP, Some("t2")).await.unwrap(), (Vec::new(), None));

    // Of somebody it is their member events in the chat with them.
    let ana = |id: &str, url: &str| {
        let content = json!({"membership": "join", "displayname": "Ana", "avatar_url": format!("mxc://test/{url}")});
        let mut event = member("@ana:test", "@ana:test", content);
        event["event_id"] = json!(id);
        event
    };
    let mut script = plain_script();
    script.more_rooms[0].1["state"]["events"].as_array_mut().unwrap().push(ana("$now:p", "face"));
    let session = Session { dir: session.dir, ..Session::ready(script).await };
    let faces = json!([ana("$now:p", "face"), ana("$b:p", "old")]);
    session.script.reply("GET", "/messages", 200, page(faces, json!(null)));
    let (pictures, next) = session.backend.pictures(ROOMS[0], None).await.unwrap();
    assert_eq!((pictures.len(), next), (2, None));
    let asked = session.requests("/messages").remove(0).1;
    assert!(asked.contains("m.room.member") && asked.contains("@ana:test"), "{asked}");
    session.backend.disconnect().await;
}

/// The bridge writes the profile somebody has now, which is no history.
#[tokio::test(flavor = "multi_thread")]
async fn of_a_bridged_person_there_is_one_picture() {
    let there = json!({"membership": "join", "displayname": "Ana", "avatar_url": "mxc://test/ana"});
    let mut script = beeper_script(&[]);
    script.more_rooms = vec![(CHAT, beeper_room(&[member(ANA, ANA, there)], &talk()))];
    let session = Session::ready(script).await;
    let (pictures, next) = session.backend.pictures(CHAT, None).await.unwrap();
    assert_eq!((pictures.len(), next), (1, None));
    assert_eq!(session.backend.pictures(ANA, None).await.unwrap().0, pictures);
    assert!(session.script.pages.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_address_names_the_room_and_the_event() {
    let mut script = plain_group(0, &[]);
    script.more_rooms.push((CHAT, beeper_room(&[], &talk())));
    let session = Session::ready(script).await;
    let link = session.backend.message_link(GROUP, "$some:test").await.unwrap();
    let link = plain(&link);
    assert!(link.starts_with("https://matrix.to/#/!group:test/$some:test?via=test"), "{link}");
    // On another network it leads nowhere.
    assert_eq!(refused(session.backend.message_link(CHAT, "$hers:test").await), "You cannot do this in this chat");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn members_come_in_pages_with_admins_first() {
    let session = Session::ready(plain_group(0, &[])).await;
    let page = |cursor: Option<&'static str>| session.backend.members(GROUP, None, MemberFilter::All, cursor, 3);
    let first = page(None).await.unwrap();
    assert_eq!(names(&first.members), ["Me", "Zoe", "Luis"]);
    assert_eq!((first.next.as_deref(), first.total), (Some("3"), Some(4)));
    assert!(first.members[0].me && !first.members[0].admin && first.members[1].admin);
    let last = page(Some("3")).await.unwrap();
    assert_eq!((names(&last.members), last.next, last.total), (vec!["Ana"], None, Some(4)));
    // The other side of the first chat of all is another Ana, with a bridge.
    assert_eq!((last.members[0].detail.as_deref(), last.members[0].role), (Some("@ana:test"), MemberRole::Member));

    let admins = session.backend.members(GROUP, None, MemberFilter::Admins, None, 50).await.unwrap();
    assert_eq!((names(&admins.members), admins.total), (vec!["Zoe", "Luis"], Some(2)));
    let none = session.backend.members(GROUP, None, MemberFilter::Restricted, None, 50).await.unwrap();
    assert_eq!((none.members.len(), none.total), (0, Some(0)));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_bot_is_not_a_member() {
    let session = Session::ready(bridged_group(0, None, &[])).await;
    let all = session.backend.members(GROUP, None, MemberFilter::All, None, 50).await.unwrap();
    assert_eq!((names(&all.members), all.total), (vec!["Me", "Luis", "Ana"], Some(3)));
    let details: Vec<Option<&str>> = all.members.iter().map(|member| member.detail.as_deref()).collect();
    assert_eq!(details, [None, Some("+5215500000001"), Some("+5215500000000")]);
    assert_eq!(all.members[1].role, MemberRole::Owner);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn searching_by_number() {
    let session = Session::ready(bridged_group(0, None, &[])).await;
    let found = async |query: &str| {
        let page = session.backend.members(GROUP, Some(query), MemberFilter::All, None, 50).await.unwrap();
        page.members.into_iter().map(|member| member.name).collect::<Vec<_>>()
    };
    assert_eq!(found("+52 1 55 0000-0001").await, ["Luis"]);
    assert_eq!(found("LUÍS").await, ["Luis"]);
    assert_eq!(found("00000").await, ["Luis", "Ana"]);
    assert!(found("nobody").await.is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pending_people_are_listed_apart() {
    let more = [
        member("@eva:test", "@eva:test", json!({"membership": "knock", "displayname": "Eva"})),
        member("@bob:test", "@zoe:test", json!({"membership": "invite", "displayname": "Bob"})),
        member("@spam:test", "@zoe:test", json!({"membership": "ban", "displayname": "Spam"})),
        state("m.room.join_rules", "", json!({"join_rule": "knock"})),
    ];
    let session = Session::ready(plain_group(50, &more)).await;
    let list = async |filter| {
        let page = session.backend.members(GROUP, None, filter, None, 50).await.unwrap();
        page.members.into_iter().map(|member| (member.name, member.role)).collect::<Vec<_>>()
    };
    assert_eq!(list(MemberFilter::Requested).await, [("Eva".to_string(), MemberRole::Requested)]);
    assert_eq!(list(MemberFilter::Banned).await, [("Spam".to_string(), MemberRole::Banned)]);
    assert!(list(MemberFilter::All).await.contains(&("Bob".to_string(), MemberRole::Invited)));
    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert_eq!((info.requests, info.settings.approval), (Some(1), Some(true)));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn past_members_come_with_their_day() {
    let gone = |user: &str, name: &str, ts: i64, before: &str| {
        let mut event = member(user, user, json!({"membership": "leave", "displayname": name}));
        event["origin_server_ts"] = json!(ts);
        event["unsigned"] = json!({"prev_content": {"membership": before}});
        event
    };
    let more = [
        gone("@bob:test", "Bob", 5000, "join"),
        gone("@eva:test", "Eva", 9000, "join"),
        // Never came in.
        gone("@max:test", "Max", 8000, "invite"),
    ];
    let session = Session::ready(plain_group(0, &more)).await;
    let past = session.backend.members(GROUP, None, MemberFilter::Past, None, 50).await.unwrap().members;
    let shown: Vec<_> = past.iter().map(|member| (member.name.as_str(), member.role, member.when)).collect();
    assert_eq!(shown, [("Eva", MemberRole::Left, Some(9000)), ("Bob", MemberRole::Left, Some(5000))]);
    session.backend.disconnect().await;
}

/// Of a room with too many people not all are asked for, but who runs it is
/// known all the same.
#[tokio::test(flavor = "multi_thread")]
async fn the_admins_of_a_large_room_are_listed() {
    let gone = member("@gone:test", "@gone:test", json!({"membership": "leave", "displayname": "Gone"}));
    let all = json!({"@zoe:test": 100, "@boss:test": 100, "@mod:test": 50, "@gone:test": 100, "@ana:test": 10});
    let mut script = plain_group(0, &[levels(all), gone]);
    script.more_rooms[0].1["summary"]["m.joined_member_count"] = json!(6000);
    let session = Session::ready(script).await;
    let admins = session.backend.members(GROUP, None, MemberFilter::Admins, None, 2).await.unwrap();
    assert_eq!((names(&admins.members), admins.total), (vec!["boss", "Zoe"], Some(3)));
    let boss = &admins.members[0];
    assert_eq!((boss.id.as_str(), boss.detail.as_deref()), ("@boss:test", Some("@boss:test")));
    assert_eq!((boss.role, boss.admin, boss.me), (MemberRole::Owner, true, false));
    let rest = session.backend.members(GROUP, None, MemberFilter::Admins, admins.next.as_deref(), 2).await.unwrap();
    assert_eq!((names(&rest.members), rest.members[0].role, rest.next), (vec!["mod"], MemberRole::Admin, None));
    let found = session.backend.members(GROUP, Some("BOS"), MemberFilter::All, None, 50).await.unwrap();
    assert_eq!((names(&found.members), found.total), (vec!["boss"], Some(1)));

    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert_eq!((info.members, info.admins), (Some(6000), Some(3)));
    assert_eq!(names(&info.first_members.unwrap()), ["Me", "boss", "Zoe", "mod", "Ana", "Luis"]);
    assert!(session.requests("/members").is_empty());
    session.backend.disconnect().await;
}

/// The list is asked for once and stays the same from page to page.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_list_is_loaded_once() {
    let session = Session::ready(plain_group(0, &[])).await;
    let somebody = |i: u32| {
        let user = format!("@user{i:04}:test");
        let mut event = member(&user, &user, json!({"membership": "join", "displayname": format!("User {i:04}")}));
        event["event_id"] = json!(format!("$user{i}:test"));
        event["room_id"] = json!(GROUP);
        event
    };
    let everybody: Vec<Value> = (0..1000).map(somebody).collect();
    session.script.reply("GET", "/members", 200, json!({"chunk": everybody}));
    let (mut seen, mut cursor, mut pages) = (BTreeSet::new(), None::<String>, 0);
    loop {
        let page = session.backend.members(GROUP, None, MemberFilter::All, cursor.as_deref(), 200).await.unwrap();
        assert!(page.total.is_some_and(|total| total >= 1000));
        seen.extend(page.members.into_iter().map(|member| member.id));
        pages += 1;
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(seen.len() >= 1000 && pages == 6, "{} in {pages}", seen.len());
    assert_eq!(session.requests("/members").len(), 1);
    session.backend.disconnect().await;
}
