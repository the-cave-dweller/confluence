//! Rooms that were replaced.

use std::sync::atomic::Ordering;

use super::entering::member;
use super::*;

const OLD: &str = "!old:test";
const NEXT: &str = "!next:test";
const LAST: &str = "!last:test";

fn tombstone(next: &str) -> Value {
    let mut event = state("m.room.tombstone", "", json!({"body": "moved", "replacement_room": next}));
    event["sender"] = json!("@admin:far.test");
    event["event_id"] = json!(format!("$moved-to-{next}"));
    event
}

/// A group, with what it says of the rooms before and after it.
fn upgraded(before: Option<&str>, next: Option<&str>, said: &str, ts: i64) -> Value {
    let named = state("m.room.name", "", json!({"name": "Trip"}));
    let mut events = vec![named];
    events.extend(next.map(tombstone));
    let mut room = room_with(&[("@ana:test", "Ana"), ("@bob:test", "Bob")], &events);
    if let Some(before) = before {
        room["state"]["events"][0]["content"]["predecessor"] = json!({"room_id": before});
    }
    room["timeline"]["events"] = json!([message(said, "@ana:test", ts, "said")]);
    room["timeline"]["prev_batch"] = json!("p1");
    room
}

fn pair() -> Script {
    let more_rooms = vec![
        (OLD, upgraded(None, Some(NEXT), "$one:test", 4000)),
        (NEXT, upgraded(Some(OLD), None, "$two:test", 5000)),
    ];
    Script { more_rooms, ..Default::default() }
}

/// A session whose service lets a chat become another one.
async fn keeping(script: Script) -> Session {
    let session = Session::ready(script).await;
    session.host.identity.store(true, Ordering::Relaxed);
    session
}

/// Has everything looked at again, as at a new connection.
async fn again(session: &mut Session) {
    session.backend = restart(&session.host, session.backend.clone()).await;
    wait_for("the restored session", || session.host.states.lock().unwrap().contains(&AccountState::Online)).await;
}

fn chat_of(session: &Session, id: &str) -> (String, bool) {
    let message = stored(&session.host, id).unwrap();
    (message.chat, message.frozen)
}

#[tokio::test(flavor = "multi_thread")]
async fn upgraded_room_is_one_chat() {
    let mut session = keeping(pair()).await;
    again(&mut session).await;
    session.vanished(OLD).await;
    assert_eq!(*session.host.renames.lock().unwrap(), [(OLD.to_string(), NEXT.to_string())]);
    assert_eq!(chat_of(&session, "$one:test"), (NEXT.into(), true));
    assert_eq!(chat_of(&session, "$two:test"), (NEXT.into(), false));

    // The history goes on in the old room.
    session.script.log.lock().unwrap().clear();
    assert!(!session.backend.load_older(NEXT, 20).await.unwrap());
    assert_eq!(chat_of(&session, "$older:test"), (NEXT.into(), true));
    // What still comes for a message there is shown on it, and brings no chat.
    let reaction = json!({"type": "m.reaction", "event_id": "$r9:test", "sender": "@bob:test", "origin_server_ts": 6000,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$one:test", "key": "👍"}}});
    session.update(OLD, json!([reaction]));
    wait_for("the reaction", || stored(&session.host, "$one:test").unwrap().reactions.len() == 1).await;
    assert!(session.chat(OLD).is_none());

    // Nothing is left to do the next time.
    again(&mut session).await;
    session.settled().await;
    assert!(session.chat(OLD).is_none() && session.host.renames.lock().unwrap().len() == 1);
    // Both are left together.
    session.backend.leave_chat(NEXT, true).await.unwrap();
    assert_eq!(session.requests("/leave").len(), 2);
    assert!(session.chat(NEXT).is_none());
    session.backend.disconnect().await;
}

/// The addresses of the old room lead to the chat that goes on, and what was
/// pinned there only stays so when it is pinned in the new one.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_address_leads_to_the_chat_that_goes_on() {
    let mut script = pair();
    let pins = state("m.room.pinned_events", "", json!({"pinned": ["$one:test"]}));
    script.more_rooms[0].1["state"]["events"].as_array_mut().unwrap().push(pins);
    let mut session = keeping(script).await;
    assert!(stored(&session.host, "$one:test").unwrap().pinned);
    again(&mut session).await;
    session.vanished(OLD).await;
    assert!(!stored(&session.host, "$one:test").unwrap().pinned);
    let opened = session.backend.open_link("https://matrix.to/#/!old:test/$one:test").await.unwrap();
    assert_eq!((opened.chat.as_str(), opened.message.as_deref()), (NEXT, Some("$one:test")));
    // The new room does not have it.
    let link = session.backend.message_link(NEXT, "$one:test").await.unwrap();
    assert!(plain(&link).contains("/!old:test/"), "{link}");
    let info = session.backend.message_info(NEXT, "$one:test").await.unwrap();
    assert_eq!(info.sent, Some(4000));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_goes_to_the_room_of_the_message() {
    let mut session = keeping(pair()).await;
    again(&mut session).await;
    session.vanished(OLD).await;
    session.script.log.lock().unwrap().clear();
    let ids = ["$one:test", "$two:test"].map(String::from);
    assert!(session.backend.report(NEXT, &ids, None, None).await.unwrap().done);
    let asked: Vec<String> = session.requests("/report/").into_iter().map(|(_, path, _)| path).collect();
    let to = |room: &str, id: &str| format!("/_matrix/client/v3/rooms/{room}/report/{id}");
    assert_eq!(asked, [to(OLD, "$one:test"), to(NEXT, "$two:test")]);
    // One that is in neither says nothing about the server.
    let lost = session.backend.report(NEXT, &["$lost:test".to_string()], None, None).await.unwrap_err();
    assert_eq!(lost.to_string(), "could not find the message on the server");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_rename_without_identity() {
    let mut session = Session::ready(pair()).await;
    again(&mut session).await;
    session.settled().await;
    assert!(session.chat(OLD).is_some() && session.chat(NEXT).is_some());
    assert!(session.host.renames.lock().unwrap().is_empty());
    assert_eq!(chat_of(&session, "$one:test"), (OLD.into(), false));
    // It is made up for as soon as it is possible.
    session.host.identity.store(true, Ordering::Relaxed);
    again(&mut session).await;
    session.vanished(OLD).await;
    assert_eq!(chat_of(&session, "$one:test"), (NEXT.into(), true));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_only_claims_to_follow_is_another_chat() {
    let more_rooms = vec![
        (OLD, upgraded(None, None, "$one:test", 4000)),
        (NEXT, upgraded(Some(OLD), None, "$two:test", 5000)),
    ];
    let mut session = keeping(Script { more_rooms, ..Default::default() }).await;
    again(&mut session).await;
    session.settled().await;
    assert!(session.chat(OLD).is_some() && session.host.renames.lock().unwrap().is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn joining_the_new_room_from_the_old_chat() {
    let more_rooms = vec![(OLD, upgraded(None, Some(NEXT), "$one:test", 4000))];
    let session = keeping(Script { more_rooms, ..Default::default() }).await;
    let closed = session.chat(OLD).unwrap().closed.unwrap();
    assert_eq!((closed.reason.as_str(), closed.remedy.as_deref()), ("not_member", Some("join")));
    assert_eq!(session.backend.join_chat(OLD, true).await.unwrap(), NEXT);
    let asked = session.requests("/join/!next:test");
    assert_eq!(asked.len(), 1);
    assert!(asked[0].1.contains("far.test"), "{asked:?}");
    // The server sends the room, and both become one.
    let mut room = upgraded(Some(OLD), None, "$two:test", 5000);
    let own = member("@me:test", "@me:test", json!({"membership": "join", "displayname": "Me"}));
    room["timeline"]["events"].as_array_mut().unwrap().push(own);
    session.told(json!({"join": {NEXT: room}}));
    session.vanished(OLD).await;
    assert_eq!(chat_of(&session, "$one:test"), (NEXT.into(), true));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pin_goes_along() {
    let mut script = pair();
    let pinned = json!({"tags": {"m.favourite": {"order": 0.5}}});
    script.room_data.get_mut().unwrap().insert(OLD.into(), BTreeMap::from([("m.tag".into(), pinned)]));
    let mut session = keeping(script).await;
    session.shown(OLD, "the pin", |chat| chat.pinned).await;
    session.script.log.lock().unwrap().clear();
    again(&mut session).await;
    session.vanished(OLD).await;
    assert_eq!(session.requests(&format!("{NEXT}/tags/m.favourite")).len(), 1);
    session.shown(NEXT, "the pin of the new one", |chat| chat.pinned && chat.pin_order == Some(0)).await;
    assert!(session.requests("/leave").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chain_of_three_rooms_is_one_chat() {
    let more_rooms = vec![
        (OLD, upgraded(None, Some(NEXT), "$one:test", 4000)),
        (NEXT, upgraded(Some(OLD), Some(LAST), "$two:test", 5000)),
        (LAST, upgraded(Some(NEXT), None, "$three:test", 6000)),
    ];
    let mut session = keeping(Script { more_rooms, ..Default::default() }).await;
    again(&mut session).await;
    session.vanished(OLD).await;
    session.vanished(NEXT).await;
    let mut renames = session.host.renames.lock().unwrap().clone();
    renames.sort();
    assert_eq!(renames, [NEXT, OLD].map(|old| (old.to_string(), LAST.to_string())));
    for (id, frozen) in [("$one:test", true), ("$two:test", true), ("$three:test", false)] {
        assert_eq!(chat_of(&session, id), (LAST.into(), frozen), "{id}");
    }
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_the_new_room_keeps_both_histories() {
    let session = Session::ready(pair()).await;
    session.backend.leave_chat(NEXT, false).await.unwrap();
    assert_eq!(session.requests("/leave").len(), 2);
    let own = |room: &str| {
        let own = member("@me:test", "@me:test", json!({"membership": "leave"}));
        json!({"leave": {room: {"timeline": {"limited": false, "events": [own]}}}})
    };
    session.told(own(OLD));
    session.told(own(NEXT));
    session.shown(OLD, "the end of the old one", |chat| chat.membership == Membership::Left).await;
    session.settled().await;
    assert_eq!(session.chat(NEXT).unwrap().membership, Membership::Left);
    assert!(["$one:test", "$two:test"].iter().all(|id| stored(&session.host, id).is_some()));
    session.backend.disconnect().await;
}
