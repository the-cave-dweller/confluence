//! Pinned messages and what became of a message.

use super::entering::refused;
use super::pages::{GROUP, LUIS, bridged_group, plain_group, said};
use super::*;

fn pinned(id: &str, ids: Value) -> Value {
    let mut event = said("m.room.pinned_events", "@zoe:test", 9000, json!({"pinned": ids}));
    event["event_id"] = json!(id);
    event
}

fn receipt(event: &str, user: &str, ts: i64) -> Value {
    json!({event: {"m.read": {user: {"ts": ts}}}})
}

impl Session {
    fn is_pinned(&self, chat: &str, id: &str) -> bool {
        self.host.get_message(ACCOUNT, chat, id).is_some_and(|message| message.pinned)
    }

    /// Receipts of a chat arrive.
    fn read(&self, chat: &str, content: Value) {
        let events = json!({"events": [{"type": "m.receipt", "content": content}]});
        self.script.updates.lock().unwrap().push(json!({chat: {"ephemeral": events}}));
    }
}

fn users(receipts: &Option<Vec<Receipt>>) -> Vec<(&str, Option<i64>)> {
    receipts.iter().flatten().map(|receipt| (receipt.user.as_str(), receipt.ts)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_marks_the_message() {
    let session = Session::ready(plain_group(50, &[])).await;
    let talk = [message("$a:p", "@ana:test", 6000, "one"), message("$b:p", "@ana:test", 6100, "two")];
    session.update(GROUP, json!(talk));
    session.message(GROUP, "$b:p", |_| true).await;

    session.backend.pin_message(GROUP, "$a:p", true, Some(86_400), true, false).await.unwrap();
    // It is marked before the server sends it back.
    assert!(session.is_pinned(GROUP, "$a:p") && !session.is_pinned(GROUP, "$b:p"));
    let put = session.requests("/state/m.room.pinned_events").into_iter().find(|(method, ..)| method == "PUT");
    assert_eq!(put.unwrap().2, json!({"pinned": ["$a:p"]}));

    // Another program pins the other one, and then takes the first one down.
    session.update(GROUP, json!([pinned("$pin1:p", json!(["$a:p", "$b:p"]))]));
    session.message(GROUP, "$b:p", |message| message.pinned).await;
    assert_eq!(session.chat(GROUP).unwrap().pinned_message.as_deref(), Some("$b:p"));
    let info = session.backend.chat_info(GROUP).await.unwrap();
    assert_eq!(info.pinned, ["$b:p", "$a:p"]);
    session.update(GROUP, json!([pinned("$pin2:p", json!(["$b:p"]))]));
    session.message(GROUP, "$a:p", |message| !message.pinned).await;
    // What is written again keeps the mark.
    let edit = json!({"type": "m.room.message", "event_id": "$edit:p", "sender": "@ana:test", "origin_server_ts": 6200,
        "content": {"msgtype": "m.text", "body": "* three", "m.new_content": {"msgtype": "m.text", "body": "three"},
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$b:p"}}});
    session.update(GROUP, json!([edit]));
    session.message(GROUP, "$b:p", |message| message.edited && message.pinned).await;

    let mine = session.backend.pin_message(GROUP, "$a:p", true, None, false, true).await;
    assert_eq!(refused(mine), "You cannot do this in this chat");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unpinning_all_writes_an_empty_list() {
    let session = Session::ready(plain_group(50, &[pinned("$pin:p", json!(["$a:p", "$b:p"]))])).await;
    session.update(GROUP, json!([message("$a:p", "@ana:test", 6000, "one")]));
    session.message(GROUP, "$a:p", |message| message.pinned).await;
    // One was added meanwhile, which only the server knows.
    session.script.reply("GET", "/state/m.room.pinned_events", 200, json!({"pinned": ["$a:p", "$b:p", "$c:p"]}));
    let written = || {
        let asked = session.requests("/state/m.room.pinned_events").into_iter();
        asked.filter(|(method, ..)| method == "PUT").map(|(_, _, body)| body).collect::<Vec<_>>()
    };
    session.backend.pin_message(GROUP, "$b:p", false, None, false, false).await.unwrap();
    assert_eq!(written(), [json!({"pinned": ["$a:p", "$c:p"]})]);
    session.backend.pin_message(GROUP, "", false, None, false, false).await.unwrap();
    assert_eq!(written()[1], json!({"pinned": []}));
    assert!(!session.is_pinned(GROUP, "$a:p"));
    session.backend.disconnect().await;

    let session = Session::ready(plain_group(0, &[])).await;
    let refusal = refused(session.backend.pin_message(GROUP, "$a:p", true, None, false, false).await);
    assert_eq!(refusal, "You cannot do this in this chat");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_pin_is_fetched() {
    let script = plain_group(0, &[pinned("$pin:p", json!(["$none:p", "$old:p"]))]);
    let mut old = message("$old:p", "@ana:test", 10, "the rules");
    old["room_id"] = json!(GROUP);
    script.events.lock().unwrap().insert("$old:p", old);
    let session = Session::ready(script).await;
    assert!(session.host.get_message(ACCOUNT, GROUP, "$old:p").is_none());
    session.backend.chat_info(GROUP).await.unwrap();
    let message = session.message(GROUP, "$old:p", |message| message.pinned).await;
    assert_eq!(message.ts, 10);
    // It is no news, and its page of the history comes when somebody goes there.
    assert!(!session.host.notified.lock().unwrap().contains(&message.id));
    session.backend.disconnect().await;
}

/// One that the server could not give is asked for again, and one that it does
/// not have is not.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_pin_that_failed_is_fetched_later() {
    let script = plain_group(0, &[pinned("$pin:p", json!(["$none:p", "$old:p"]))]);
    let mut old = message("$old:p", "@ana:test", 10, "the rules");
    old["room_id"] = json!(GROUP);
    script.events.lock().unwrap().insert("$old:p", old);
    script.reply("GET", "/event/$old:p", 400, json!({"errcode": "M_UNKNOWN", "error": "not now"}));
    script.reply("GET", "/event/$none:p", 404, json!({"errcode": "M_NOT_FOUND", "error": "not here"}));
    let session = Session::ready(script).await;
    let asked = |id: &str| session.requests(&format!("/event/{id}")).len();
    session.backend.chat_info(GROUP).await.unwrap();
    wait_for("the questions", || asked("$old:p") == 1 && asked("$none:p") == 1).await;
    session.script.replies.lock().unwrap().remove(0);
    tokio::time::sleep(Duration::from_millis(400)).await;
    session.backend.chat_info(GROUP).await.unwrap();
    session.message(GROUP, "$old:p", |message| message.pinned).await;
    assert_eq!(asked("$none:p"), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_later_receipt_covers_earlier_messages() {
    let session = Session::ready(plain_group(50, &[])).await;
    let talk = [
        message("$a:p", "@me:test", 6000, "one"),
        message("$b:p", "@ana:test", 6100, "two"),
        message("$c:p", "@me:test", 6200, "three"),
    ];
    session.update(GROUP, json!(talk));
    session.message(GROUP, "$c:p", |_| true).await;
    session.read(GROUP, receipt("$b:p", "@ana:test", 6150));
    session.read(GROUP, receipt("$c:p", "@luis:test", 6300));
    // One of a thread and one that the server repeats.
    session.read(GROUP, json!({"$c:p": {"m.read": {"@zoe:test": {"ts": 6400, "thread_id": "$a:p"}}}}));
    session.read(GROUP, receipt("$a:p", "@luis:test", 6050));
    session.settled().await;

    let info = session.backend.message_info(GROUP, "$a:p").await.unwrap();
    assert_eq!(users(&info.read), [("@ana:test", Some(6150)), ("@luis:test", Some(6300))]);
    assert_eq!(info.read.unwrap()[0].name, "Ana");
    assert_eq!((info.sent, info.remaining, info.delivered), (Some(6000), Some(1), None));
    let info = session.backend.message_info(GROUP, "$c:p").await.unwrap();
    assert_eq!((users(&info.read), info.remaining), (vec![("@luis:test", Some(6300))], Some(2)));
    assert_eq!((info.views, info.forwards, info.played, info.author), (None, None, None, None));
    let none = session.backend.message_info(GROUP, "$none:p").await.unwrap_err();
    assert_eq!(format!("{none}"), "could not find the message on the server");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bots_never_read() {
    let session = Session::ready(bridged_group(0, None, &[])).await;
    session.update(GROUP, json!([message("$a:p", MINE, 6000, "one")]));
    session.message(GROUP, "$a:p", |_| true).await;
    session.read(GROUP, json!({"$a:p": {"m.read": {BRIDGE: {"ts": 6100}, MINE: {"ts": 6000}, ANA: {"ts": 6200}}}}));
    session.settled().await;
    let info = session.backend.message_info(GROUP, "$a:p").await.unwrap();
    assert_eq!((users(&info.read), info.remaining), (vec![(ANA, Some(6200))], Some(1)));
    // This network does not tell whom it reached.
    assert_eq!(info.delivered, None);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delivery_comes_from_the_bridge() {
    let now = crate::sync::now();
    let session = Session::ready(bridged_group(0, None, &[])).await;
    let status = |id: &str, target: &str, reached: Value| {
        let content = json!({"network": "whatsapp", "status": "SUCCESS", "delivered_to_users": reached});
        let mut event = bridge_status(id, target, content);
        event["sender"] = json!(BRIDGE);
        event
    };
    let talk = [
        message("$a:p", MINE, now - 9000, "one"),
        message("$b:p", MINE, now - 8000, "two"),
        status("$s1:p", "$a:p", json!([])),
        status("$s2:p", "$a:p", json!([ANA, BRIDGE])),
        status("$s3:p", "$a:p", json!([ANA, LUIS])),
    ];
    session.update(GROUP, json!(talk));
    session.message(GROUP, "$a:p", |message| message.status == Delivery::Delivered).await;
    session.settled().await;
    let info = session.backend.message_info(GROUP, "$a:p").await.unwrap();
    assert_eq!(users(&info.delivered), [(ANA, None), (LUIS, None)]);
    assert_eq!((info.read, info.remaining), (Some(Vec::new()), Some(0)));
    // The network tells it, but of this one it did not.
    let info = session.backend.message_info(GROUP, "$b:p").await.unwrap();
    assert_eq!((info.delivered, info.remaining), (Some(Vec::new()), Some(2)));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_received_message_tells_only_its_reactions() {
    let session = Session::ready(plain_group(50, &[])).await;
    let reaction = |id: &str, user: &str, ts: i64, key: &str| {
        json!({"type": "m.reaction", "event_id": id, "sender": user, "origin_server_ts": ts,
            "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$a:p", "key": key}}})
    };
    let edit = json!({"type": "m.room.message", "event_id": "$edit:p", "sender": "@ana:test", "origin_server_ts": 6500,
        "content": {"msgtype": "m.text", "body": "* two", "m.new_content": {"msgtype": "m.text", "body": "two"},
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$a:p"}}});
    let talk = [
        message("$a:p", "@ana:test", 6000, "one"),
        reaction("$r1:p", "@luis:test", 6100, "+"),
        reaction("$r2:p", "@me:test", 6200, "mxc://test/wave"),
        edit,
    ];
    session.update(GROUP, json!(talk));
    session.message(GROUP, "$a:p", |message| message.edited && message.reactions.len() == 2).await;
    session.read(GROUP, receipt("$a:p", "@luis:test", 6050));
    session.settled().await;
    let info = session.backend.message_info(GROUP, "$a:p").await.unwrap();
    let reactions: Vec<_> =
        info.reactions.iter().map(|one| (one.name.as_str(), one.emoji.as_deref().unwrap(), one.ts)).collect();
    assert_eq!(reactions, [("Luis", "+", Some(6100)), ("Me", "emoji:mxc://test/wave", Some(6200))]);
    assert_eq!((info.sent, info.edited), (Some(6000), Some(6500)));
    assert_eq!((info.read, info.delivered, info.remaining), (None, None, None));
    session.backend.disconnect().await;
}
