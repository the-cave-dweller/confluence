//! What administrators do: the requests that reach the server.

use confluence_core::model::{AdminAction, AdminResult, ChatSettings};

use super::entering::{member, refused};
use super::pages::{GROUP, LUIS, bridged_group, levels, plain_group};
use super::people::group;
use super::*;

const EVA: &str = "@whatsapp_5215500000009:beeper.local";

fn whatsapp() -> Option<Value> {
    Some(crate::caps::tests::whatsapp_group())
}

fn users(ids: &[&str]) -> Vec<String> {
    ids.iter().map(ToString::to_string).collect()
}

fn role(user: &str, role: MemberRole) -> AdminAction {
    AdminAction::Role { user: user.into(), role, rights: None, tag: None, password: None }
}

fn settings(settings: ChatSettings) -> AdminAction {
    AdminAction::Settings { settings }
}

impl Session {
    async fn administer(&self, action: AdminAction) -> anyhow::Result<AdminResult> {
        self.backend.administer(GROUP, &action).await
    }

    /// The bodies of what was written to a state event of the group.
    fn written(&self, kind: &str) -> Vec<Value> {
        let place = format!("/rooms/{GROUP}/state/{kind}");
        let puts = self.requests(&place).into_iter().filter(|(method, ..)| method == "PUT");
        puts.map(|(_, _, body)| body).collect()
    }

    /// Whom the server was asked to do something with.
    fn dealt_with(&self, what: &str) -> Vec<String> {
        let asked = self.requests(&format!("/rooms/{GROUP}/{what}")).into_iter();
        asked.map(|(_, _, body)| body["user_id"].as_str().unwrap_or_default().to_string()).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_sets_the_name() {
    let session = Session::ready(plain_group(50, &[])).await;
    session.administer(AdminAction::Rename { name: " Walks ".into() }).await.unwrap();
    session.administer(AdminAction::Describe { text: "Every Sunday".into() }).await.unwrap();
    session.administer(AdminAction::Describe { text: String::new() }).await.unwrap();
    assert_eq!(session.written("m.room.name"), [json!({"name": "Walks"})]);
    let topics: Vec<Value> = session.written("m.room.topic").into_iter().map(|topic| topic["topic"].clone()).collect();
    assert_eq!(topics, [json!("Every Sunday"), json!("")]);
    session.backend.disconnect().await;
}

/// What the chat does not allow never reaches the server.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_right_nothing_is_sent() {
    let session = Session::ready(plain_group(0, &[])).await;
    let ana = || users(&["@ana:test"]);
    let actions = [
        AdminAction::Rename { name: "Walks".into() },
        AdminAction::Remove { users: ana(), delete_messages: false },
        role("@ana:test", MemberRole::Admin),
        AdminAction::Ban { user: "@ana:test".into(), banned: true, rights: None, until: None, delete_messages: false },
        settings(ChatSettings { send: Some(Who::Admins), ..Default::default() }),
        AdminAction::Links,
        AdminAction::Log,
    ];
    for action in actions {
        let refusal = session.administer(action.clone()).await;
        assert_eq!(refused(refusal), "You cannot do this in this chat", "{action:?}");
    }
    // Everybody can add others here, but nothing else was asked.
    session.administer(AdminAction::Add { users: users(&["@new:test"]), history: false }).await.unwrap();
    assert_eq!(session.dealt_with("invite"), ["@new:test"]);
    let written = |line: &String| line.starts_with("PUT ") && line.contains("/state/") || line.contains("/kick");
    assert!(!session.script.log.lock().unwrap().iter().any(written));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_is_uploaded_and_taken_away() {
    let session = Session::ready(plain_group(50, &[])).await;
    let path = session.dir.path().join("group.png");
    std::fs::write(&path, b"stands for a picture").unwrap();
    let picture = |path: &std::path::Path| AdminAction::Picture { path: Some(path.to_str().unwrap().into()) };
    session.administer(picture(&path)).await.unwrap();
    session.administer(AdminAction::Picture { path: None }).await.unwrap();
    let written = session.written("m.room.avatar");
    assert_eq!((written.len(), &written[0]["url"]), (2, &json!("mxc://test/file")));
    assert!(written[1].get("url").is_none_or(Value::is_null));

    // Neither something else nor something too large.
    let other = session.dir.path().join("group.txt");
    std::fs::write(&other, b"text").unwrap();
    let large = session.dir.path().join("large.png");
    std::fs::File::create(&large).unwrap().set_len((5 << 20) + 1).unwrap();
    for path in [other, large, session.dir.path().join("none.png")] {
        assert_eq!(refused(session.administer(picture(&path)).await), "This picture cannot be used");
    }
    assert_eq!(session.written("m.room.avatar").len(), 2);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_of_a_bridged_room_gets_50() {
    let session = Session::ready(bridged_group(95, whatsapp(), &[])).await;
    session.administer(role(ANA, MemberRole::Admin)).await.unwrap();
    session.administer(role(LUIS, MemberRole::Member)).await.unwrap();
    let written = session.written("m.room.power_levels");
    assert_eq!(written[0]["users"], json!({BRIDGE: 100, LUIS: 95, MINE: 95, ANA: 50}));
    assert_eq!(written[1]["users"], json!({BRIDGE: 100, MINE: 95}));
    let owner = session.administer(role(ANA, MemberRole::Owner)).await;
    assert_eq!(refused(owner), "Ownership cannot be handed over here");
    assert_eq!(session.written("m.room.power_levels").len(), 2);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_of_a_plain_room_gets_100_or_less() {
    let session = Session::ready(plain_group(100, &[])).await;
    session.administer(role("@ana:test", MemberRole::Admin)).await.unwrap();
    assert_eq!(session.written("m.room.power_levels")[0]["users"]["@ana:test"], 100);
    session.backend.disconnect().await;

    // Nobody gives more than they have. What the server says now counts, and
    // not what was heard last.
    let session = Session::ready(plain_group(75, &[])).await;
    let now = json!({"users": {"@me:test": 75, "@new:test": 10}, "events_default": 0, "x": "kept"});
    session.script.reply("GET", "/state/m.room.power_levels", 200, now);
    session.administer(role("@ana:test", MemberRole::Admin)).await.unwrap();
    let written = session.written("m.room.power_levels").remove(0);
    assert_eq!(written["users"], json!({"@me:test": 75, "@new:test": 10, "@ana:test": 75}));
    assert_eq!(written["x"], "kept");
    // Who is no administrator already needs no request.
    session.administer(role("@luis:test", MemberRole::Member)).await.unwrap();
    assert_eq!(session.written("m.room.power_levels").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_invitation_is_listed() {
    let session = Session::ready(plain_group(50, &[])).await;
    session.script.reply("POST", "/invite", 403, json!({"errcode": "M_FORBIDDEN", "error": "not that one"}));
    let add = |ids: &[&str]| AdminAction::Add { users: users(ids), history: false };
    let result = session.administer(add(&["@ana:test", "@new:test", "nobody"])).await.unwrap();
    let why = "This person cannot be added here".to_string();
    // Whoever is in the group needs no invitation.
    assert_eq!(result.refused, [("@new:test".to_string(), why.clone()), ("nobody".to_string(), why)]);
    assert_eq!(session.dealt_with("invite"), ["@new:test"]);

    // Without an answer that says something, nothing was done.
    session.script.reply("POST", "/invite", 500, json!({"errcode": "M_UNKNOWN", "error": "not now"}));
    let failed = session.administer(add(&["@new:test"])).await.unwrap_err();
    assert!(failed.downcast_ref::<confluence_core::backend::Refused>().is_none(), "{failed:#}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_cannot_be_added_to_a_bridged_group() {
    let session = Session::ready(bridged_group(0, whatsapp(), &[])).await;
    let strangers = ["@friend:beeper.com", "@telegram_12:beeper.local", BRIDGE];
    let mut all = users(&strangers);
    all.push(EVA.into());
    let result = session.administer(AdminAction::Invite { users: all }).await.unwrap();
    let refused: Vec<&str> = result.refused.iter().map(|(user, _)| user.as_str()).collect();
    assert_eq!(refused, strangers);
    assert!(result.refused.iter().all(|(_, why)| why == "Only people of the same network can be added here"));
    assert_eq!(session.dealt_with("invite"), [EVA]);
    session.backend.disconnect().await;
}

/// A bridge of one's own begins the ids of all it stands in for in its own way.
#[tokio::test(flavor = "multi_thread")]
async fn who_belongs_to_a_bridge_on_a_plain_server() {
    let bot = "@whatsappbot:test";
    let bridge = bridge_event("m.bridge", bot, "whatsapp");
    let mut features = state("com.beeper.room_features", "", whatsapp().unwrap());
    features["sender"] = json!(bot);
    let there = group(&[("@whatsapp_1:test", "Ana"), (bot, "Bot")], &[bridge, features]);
    let session = Session::ready(Script { more_rooms: vec![(GROUP, there)], ..Default::default() }).await;
    let all = ["@whatsapp_2:test", "@whatsappfan:test", "@whatsapp_3:other", "@eva:test", bot];
    let result = session.administer(AdminAction::Add { users: users(&all), history: false }).await.unwrap();
    assert_eq!(result.refused.iter().map(|(user, _)| user.as_str()).collect::<Vec<_>>(), all[1..]);
    assert_eq!(session.dealt_with("invite"), ["@whatsapp_2:test"]);
    session.backend.disconnect().await;
}

fn invited_bob() -> Value {
    member("@bob:test", "@zoe:test", json!({"membership": "invite", "displayname": "Bob"}))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_is_taken_back() {
    let session = Session::ready(plain_group(50, &[invited_bob()])).await;
    let result = session.administer(AdminAction::Uninvite { users: users(&["@bob:test"]) }).await.unwrap();
    assert!(result.refused.is_empty());
    assert_eq!(session.dealt_with("kick"), ["@bob:test"]);
    session.backend.disconnect().await;

    // Who can only invite cannot take it back.
    let session = Session::ready(plain_group(0, &[invited_bob()])).await;
    let result = session.administer(AdminAction::Uninvite { users: users(&["@bob:test"]) }).await.unwrap();
    assert_eq!(result.refused, [("@bob:test".to_string(), "You cannot do this in this chat".to_string())]);
    assert!(session.dealt_with("kick").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_back_an_invitation_never_removes_a_member() {
    let session = Session::ready(plain_group(50, &[invited_bob()])).await;
    let mut there = member("@bob:test", "@bob:test", json!({"membership": "join", "displayname": "Bob"}));
    there["event_id"] = json!("$bobin:test");
    // The list was asked for before he came in.
    session.backend.members(GROUP, None, MemberFilter::All, None, 10).await.unwrap();
    session.update(GROUP, json!([there]));
    session.settled().await;
    let result = session.administer(AdminAction::Uninvite { users: users(&["@bob:test", "@ana:test"]) }).await.unwrap();
    assert!(result.refused.is_empty() && session.dealt_with("kick").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_and_banning() {
    let session = Session::ready(plain_group(50, &[])).await;
    let ana = || users(&["@ana:test"]);
    session.administer(AdminAction::Remove { users: ana(), delete_messages: false }).await.unwrap();
    assert_eq!(session.dealt_with("kick"), ["@ana:test"]);
    let ban = |banned, until| {
        let user = "@luis:test".to_string();
        AdminAction::Ban { user, banned, rights: None, until, delete_messages: false }
    };
    session.administer(ban(true, None)).await.unwrap();
    session.administer(ban(false, None)).await.unwrap();
    assert_eq!(session.dealt_with("ban"), ["@luis:test"]);
    assert_eq!(session.dealt_with("unban"), ["@luis:test"]);
    let refusal = refused(session.administer(ban(true, Some(5000))).await);
    assert_eq!(refusal, "This network has no temporary bans");
    assert_eq!(session.dealt_with("ban").len(), 1);
    session.backend.disconnect().await;
}

/// The levels and the pins are written whole: from an answer that breaks off
/// all that it did not say would be lost.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_written_from_an_unreadable_answer() {
    let session = Session::ready(plain_group(100, &[])).await;
    let now = json!({"users": {"@me:test": 100, "@zoe:test": 100}, "events_default": 0, "ban": 60});
    session.script.reply("GET", "/state/m.room.power_levels", 200, now);
    session.script.reply("GET", "/state/m.room.pinned_events", 200, json!({"pinned": ["$rules:p"]}));
    *session.script.cut.lock().unwrap() = vec![("GET", "/state/")];
    let send = || settings(ChatSettings { send: Some(Who::Admins), ..Default::default() });
    for action in [role("@ana:test", MemberRole::Admin), send()] {
        let failed = session.administer(action).await.unwrap_err();
        assert_eq!(failed.to_string(), "could not change the chat");
    }
    let pin = || session.backend.pin_message(GROUP, "$a:p", true, None, false, false);
    assert_eq!(pin().await.unwrap_err().to_string(), "could not change the chat");
    assert!(session.written("m.room.power_levels").is_empty() && session.written("m.room.pinned_events").is_empty());

    session.script.cut.lock().unwrap().clear();
    session.administer(send()).await.unwrap();
    pin().await.unwrap();
    let levels = json!({"users": {"@me:test": 100, "@zoe:test": 100}, "events_default": 50, "ban": 60});
    assert_eq!(session.written("m.room.power_levels"), [levels]);
    assert_eq!(session.written("m.room.pinned_events"), [json!({"pinned": ["$rules:p", "$a:p"]})]);
    session.backend.disconnect().await;
}

/// What somebody said goes one by one, and nothing else does.
#[tokio::test(flavor = "multi_thread")]
async fn the_messages_of_somebody_removed_are_deleted() {
    let session = Session::ready(plain_group(50, &[])).await;
    let reaction = json!({"type": "m.reaction", "event_id": "$liked:p", "sender": "@ana:test", "origin_server_ts": 7000,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$c:p", "key": "+"}}});
    let mut gone = message("$gone:p", "@ana:test", 6500, "gone");
    gone["content"] = json!({});
    let named = member("@ana:test", "@ana:test", json!({"membership": "join", "displayname": "Ana L"}));
    // She had deleted something herself.
    let deletion = json!({"type": "m.room.redaction", "event_id": "$deletion:p", "sender": "@ana:test",
        "origin_server_ts": 6600, "redacts": "$gone:p", "content": {"redacts": "$gone:p"}});
    let events = [
        message("$a:p", "@ana:test", 6000, "one"),
        gone,
        message("$b:p", "@ana:test", 6100, "two"),
        message("$c:p", "@luis:test", 6200, "his"),
        reaction,
        named,
        deletion,
    ];
    session.update(GROUP, json!(events));
    session.message(GROUP, "$c:p", |message| !message.reactions.is_empty()).await;
    // The server asks to wait once.
    let wait = json!({"errcode": "M_LIMIT_EXCEEDED", "error": "slowly", "retry_after_ms": 100});
    session.script.reply("PUT", "/redact/$b:p", 429, wait);
    let action = AdminAction::Remove { users: users(&["@ana:test"]), delete_messages: true };
    session.administer(action).await.unwrap();
    let deleted = || {
        let ids = session.requests("/redact/").into_iter();
        ids.filter_map(|(_, path, _)| Some(path.split("/redact/").nth(1)?.split('/').next()?.to_string()))
            .collect::<BTreeSet<_>>()
    };
    wait_for("the question", || deleted().contains("$b:p")).await;
    session.script.replies.lock().unwrap().clear();
    let all = BTreeSet::from(["$a:p", "$b:p", "$liked:p"].map(str::to_string));
    wait_for("the last one", || deleted() == all).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(deleted(), all);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_request_for_three_switches() {
    let session = Session::ready(plain_group(50, &[])).await;
    let three = ChatSettings {
        send: Some(Who::Admins),
        edit_info: Some(Who::Everyone),
        add_members: Some(Who::Admins),
        ..Default::default()
    };
    session.administer(settings(three)).await.unwrap();
    let written = session.written("m.room.power_levels");
    assert_eq!(written.len(), 1);
    assert_eq!((&written[0]["events_default"], &written[0]["invite"]), (&json!(50), &json!(50)));
    let of_info = |kind: &str| written[0]["events"][kind].clone();
    assert_eq!(["m.room.name", "m.room.topic", "m.room.avatar"].map(of_info), [json!(0), json!(0), json!(0)]);
    assert_eq!(written[0]["users"]["@zoe:test"], 100);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn who_comes_in_and_what_they_read() {
    let session = Session::ready(plain_group(50, &[])).await;
    let some = ChatSettings { approval: Some(true), history_for_new: Some(false), ..Default::default() };
    session.administer(settings(some)).await.unwrap();
    assert_eq!(session.written("m.room.join_rules"), [json!({"join_rule": "knock"})]);
    assert_eq!(session.written("m.room.history_visibility"), [json!({"history_visibility": "invited"})]);
    // One that Matrix does not have changes nothing, not even the others.
    let mixed = ChatSettings { approval: Some(false), slow_mode: Some(30), ..Default::default() };
    assert_eq!(refused(session.administer(settings(mixed)).await), "You cannot do this in this chat");
    assert_eq!(session.written("m.room.join_rules").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_gets_a_public_name() {
    let session = Session::ready(plain_group(50, &[])).await;
    let name = |name: &str| settings(ChatSettings { public_name: Some(name.into()), ..Default::default() });
    session.script.reply("PUT", "/directory/room/#hikes:test", 200, json!({}));
    session.administer(name("hikes")).await.unwrap();
    assert_eq!(session.requests("/directory/room/").remove(0).2, json!({"room_id": GROUP}));
    assert_eq!(session.written("m.room.canonical_alias")[0]["alias"], "#hikes:test");

    let taken = json!({"errcode": "M_UNKNOWN", "error": "there is one"});
    session.script.reply("PUT", "/directory/room/#walks:test", 409, taken);
    session.script.reply("GET", "/directory/room/#walks:test", 200, json!({"room_id": "!other:test", "servers": []}));
    assert_eq!(refused(session.administer(name("#walks:test")).await), "That name is taken");
    assert_eq!(session.written("m.room.canonical_alias").len(), 1);
    // One that the group had before.
    session.script.reply("GET", "/directory/room/#walks:test", 200, json!({"room_id": GROUP, "servers": []}));
    session.administer(name("walks")).await.unwrap();
    session.administer(name("")).await.unwrap();
    let written = session.written("m.room.canonical_alias");
    assert_eq!((written.len(), &written[1]["alias"]), (3, &json!("#walks:test")));
    assert!(written[2].get("alias").is_none_or(Value::is_null));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timer_is_written_in_milliseconds() {
    let session = Session::ready(bridged_group(0, whatsapp(), &[])).await;
    let timer = |seconds| settings(ChatSettings { disappearing: Some(seconds), ..Default::default() });
    // Whether the level is enough is told by the server.
    session.script.reply("PUT", "/state/com.beeper", 403, json!({"errcode": "M_FORBIDDEN", "error": "too low"}));
    assert_eq!(refused(session.administer(timer(86_400)).await), "The network refused it");
    session.backend.disconnect().await;

    let session = Session::ready(bridged_group(50, whatsapp(), &[])).await;
    assert_eq!(session.backend.chat_info(GROUP).await.unwrap().settings.disappearing, Some(0));
    session.administer(timer(604_800)).await.unwrap();
    let kind = "com.beeper.disappearing_timer";
    assert_eq!(session.written(kind), [json!({"type": "after_send", "timer": 604_800_000u64})]);
    assert_eq!(refused(session.administer(timer(60)).await), "This time is not offered here");
    session.administer(timer(0)).await.unwrap();
    assert_eq!(session.written(kind)[1], json!({"type": "", "timer": 0}));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_the_timer_off_writes_an_empty_object() {
    let mut features = whatsapp().unwrap();
    features["disappearing_timer"]["omit_empty_timer"] = json!(true);
    let mut on = state("com.beeper.disappearing_timer", "", json!({"type": "after_send", "timer": 86_400_000}));
    on["sender"] = json!(BRIDGE);
    let session = Session::ready(bridged_group(50, Some(features), &[on])).await;
    assert_eq!(session.backend.chat_info(GROUP).await.unwrap().settings.disappearing, Some(86_400));
    let off = settings(ChatSettings { disappearing: Some(0), ..Default::default() });
    session.administer(off).await.unwrap();
    assert_eq!(session.written("com.beeper.disappearing_timer"), [json!({})]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn approving_someone_who_asked_is_an_invitation() {
    let asks = |user: &str| member(user, user, json!({"membership": "knock"}));
    let more = [
        asks("@eva:test"),
        asks("@bob:test"),
        asks("@max:test"),
        state("m.room.join_rules", "", json!({"join_rule": "knock"})),
    ];
    let session = Session::ready(plain_group(50, &more)).await;
    let answer = |ids: &[&str], approve| AdminAction::Requests { users: users(ids), approve };
    session.administer(answer(&["@eva:test"], true)).await.unwrap();
    assert_eq!(session.dealt_with("invite"), ["@eva:test"]);
    session.administer(answer(&["@bob:test"], false)).await.unwrap();
    assert_eq!(session.dealt_with("kick"), ["@bob:test"]);
    // Whoever does not ask is left alone, and no names means everybody.
    session.administer(answer(&["@ana:test"], false)).await.unwrap();
    assert_eq!(session.dealt_with("kick").len(), 1);
    session.administer(answer(&[], true)).await.unwrap();
    let invited: BTreeSet<String> = session.dealt_with("invite").into_iter().collect();
    assert_eq!(invited, BTreeSet::from(["@eva:test", "@bob:test", "@max:test"].map(str::to_string)));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_address_of_a_group_cannot_be_revoked() {
    let session = Session::ready(plain_group(50, &[])).await;
    let link = session.administer(AdminAction::MainLink { reset: false }).await.unwrap().link.unwrap();
    assert!(link.main && plain(&link.url).starts_with("https://matrix.to/#/!group:test"), "{link:?}");
    let refusal = refused(session.administer(AdminAction::MainLink { reset: true }).await);
    assert_eq!(refusal, "This address cannot be revoked");
    session.backend.disconnect().await;
}

/// The bridge did not do it: the member is back, and the page says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_who_is_back_reaches_the_page() {
    let session = Session::ready(bridged_group(95, whatsapp(), &[])).await;
    session.backend.watch(Some(GROUP)).await;
    let there = |id: &str, membership: &str| {
        let mut event = member(ANA, BRIDGE, json!({"membership": membership, "displayname": "Ana"}));
        event["event_id"] = json!(id);
        json!([event])
    };
    session.administer(AdminAction::Remove { users: users(&[ANA]), delete_messages: false }).await.unwrap();
    let told = || session.host.pages.lock().unwrap().iter().filter(|chat| *chat == GROUP).count();
    session.update(GROUP, there("$out:p", "leave"));
    wait_for("that she is gone", || told() == 1).await;
    session.update(GROUP, there("$back:p", "join"));
    wait_for("that she is back", || told() == 2).await;
    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert!(info.first_members.unwrap().iter().any(|member| member.id == ANA));
    session.backend.disconnect().await;
}

/// The levels of the group are read, whoever wrote them.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_levels_changes_what_is_offered() {
    let session = Session::ready(plain_group(50, &[])).await;
    assert!(session.has(GROUP, "admin.name") && session.has(GROUP, "admin.roles"));
    let mut lower = levels(json!({"@zoe:test": 100}));
    lower["event_id"] = json!("$lower:p");
    session.update(GROUP, json!([lower]));
    wait_for("the change", || !session.has(GROUP, "admin.name")).await;
    let refusal = refused(session.administer(AdminAction::Rename { name: "x".into() }).await);
    assert_eq!(refusal, "You cannot do this in this chat");
    session.backend.disconnect().await;
}
