//! Who is in a chat, who is online and who is writing.

use super::entering::member;
use super::*;

const GROUP: &str = "!group:test";

/// A room with a name of its own.
pub fn group(people: &[(&str, &str)], state_events: &[Value]) -> Value {
    let mut all = vec![state("m.room.name", "", json!({"name": "Hikes"}))];
    all.extend_from_slice(state_events);
    room_with(people, &all)
}

fn offline(more: Value) -> Value {
    let mut answer = json!({"presence": "offline"});
    answer.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    answer
}

impl Session {
    fn headers(&self, chat: &str) -> Vec<Header> {
        let headers = self.host.headers.lock().unwrap();
        headers.iter().filter(|header| header.chat == chat).cloned().collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn presence_is_asked_while_watched() {
    let session = Session::ready(plain_script()).await;
    session.script.reply("GET", "/presence/@ana:test/status", 200, offline(json!({"last_active_ago": 60_000})));
    assert!(!session.has(ROOMS[0], "info.presence"));
    let asked = || session.requests("/presence/").len();

    session.backend.watch(Some(ROOMS[0])).await;
    wait_for("three questions", || asked() >= 3).await;
    // Looking at the same chat again starts nothing new.
    session.backend.watch(Some(ROOMS[0])).await;
    session.backend.watch(None).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = asked();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(asked(), before);

    let headers = session.headers(ROOMS[0]);
    assert!(headers.iter().all(|header| header.members.is_none() && header.online.is_none()), "{headers:?}");
    let presence = headers.last().unwrap().presence.clone().unwrap();
    let ago = crate::sync::now() - presence.last_seen.unwrap();
    assert!(presence.online == Some(false) && (60_000..70_000).contains(&ago), "{presence:?}");
    session.shown(ROOMS[0], "the option", |_| session.has(ROOMS[0], "info.presence")).await;
    // In the chat of a bridge nobody is asked.
    session.backend.watch(Some(ROOM)).await;
    wait_for("the empty header", || !session.headers(ROOM).is_empty()).await;
    assert_eq!(session.headers(ROOM)[0], Header { account: ACCOUNT.into(), chat: ROOM.into(), ..Default::default() });
    assert_eq!(asked(), before);
    session.backend.disconnect().await;
}

/// A chat can be opened before the server has brought it.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_entered_while_it_is_watched_is_attended() {
    let session = Session::ready(plain_script()).await;
    session.script.reply("GET", "/presence/", 200, json!({"presence": "online", "last_active_ago": 10}));
    session.backend.watch(Some("!eva:test")).await;
    session.settled().await;
    assert!(session.requests("/presence/").is_empty() && session.headers("!eva:test").is_empty());
    session.script.updates.lock().unwrap().push(json!({"!eva:test": room_with(&[("@eva:test", "Eva")], &[])}));
    wait_for("two questions", || session.requests("/presence/@eva:test").len() >= 2).await;
    wait_for("who is there", || session.headers("!eva:test").iter().any(|header| header.presence.is_some())).await;
    session.backend.disconnect().await;
}

/// A server that keeps nobody's presence calls everybody offline.
#[tokio::test(flavor = "multi_thread")]
async fn offline_for_everybody_is_no_presence() {
    let session = Session::ready(plain_script()).await;
    session.script.reply("GET", "/presence/", 200, offline(json!({})));
    session.backend.watch(Some(ROOMS[0])).await;
    wait_for("two questions", || session.requests("/presence/").len() >= 2).await;
    assert!(session.headers(ROOMS[0]).iter().all(|header| header.presence.is_none()));
    assert!(!session.has(ROOMS[0], "info.presence"));
    // One that refuses is not asked again.
    session.script.reply("GET", "/presence/", 403, json!({"errcode": "M_FORBIDDEN", "error": "no"}));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asked = session.requests("/presence/").len();
    session.backend.watch(Some(ROOMS[1])).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(session.requests("/presence/").len(), asked);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_member_updates_the_header() {
    let mut script = plain_script();
    script.more_rooms.push((GROUP, group(&[("@ana:test", "Ana"), ("@luis:test", "Luis")], &[])));
    let session = Session::ready(script).await;
    session.backend.watch(Some(GROUP)).await;
    let members = || session.headers(GROUP).last().and_then(|header| header.members);
    wait_for("the header", || members() == Some(3)).await;

    let eva = member("@eva:test", "@eva:test", json!({"membership": "join", "displayname": "Eva"}));
    let events = json!({"limited": false, "events": [eva]});
    let summary = json!({"m.joined_member_count": 4});
    session.script.updates.lock().unwrap().push(json!({GROUP: {"summary": summary, "timeline": events}}));
    wait_for("the new number", || members() == Some(4)).await;
    session.backend.disconnect().await;
}

/// The bot of a bridge is not in the number nor among those who write.
#[tokio::test(flavor = "multi_thread")]
async fn the_bot_of_a_bridge_is_nobody() {
    let mut script = beeper_script(&[]);
    let bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    let people = [(ANA, "Ana"), (BRIDGE, "WhatsApp bridge bot"), ("@whatsapp_5215500000001:beeper.local", "Luis")];
    script.more_rooms.push((GROUP, group(&people, &[bridge])));
    let session = Session::ready(script).await;
    session.backend.watch(Some(GROUP)).await;
    wait_for("the header", || !session.headers(GROUP).is_empty()).await;
    assert_eq!(session.headers(GROUP)[0].members, Some(3));

    let writing = json!([{"type": "m.typing", "content": {"user_ids": [ANA, BRIDGE, MINE]}}]);
    session.script.updates.lock().unwrap().push(json!({GROUP: {"ephemeral": {"events": writing}}}));
    let ana = Activity { user: ANA.into(), name: "Ana".into(), kind: "typing".into() };
    wait_for("who writes", || session.host.activities.lock().unwrap().contains(&vec![ana.clone()])).await;
    assert_eq!(*session.host.typists.lock().unwrap(), ["Ana"]);
    session.backend.disconnect().await;
}

/// A bridge that does not pass on who writes is not told.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_writes_where_the_network_does_not_tell() {
    let features = |typing: bool| {
        let said = json!({"id": "x", "typing_notifications": typing});
        let mut event = state("com.beeper.room_features", "wa", said);
        event["sender"] = json!(BRIDGE);
        event
    };
    let mut script = beeper_script(&[features(false)]);
    script.more_rooms.push(("!other:beeper.local", beeper_room(&[features(true)], &talk())));
    let session = Session::ready(script).await;
    session.backend.set_typing(CHAT, true).await.unwrap();
    session.backend.set_typing("!other:beeper.local", true).await.unwrap();
    let asked: Vec<String> = session.requests("/typing/").into_iter().map(|(_, path, _)| path).collect();
    assert!(asked.len() == 1 && asked[0].contains("!other:beeper.local"), "{asked:?}");
    session.backend.disconnect().await;
}
