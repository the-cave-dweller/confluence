//! The history around a message and around a date.

use super::*;

const FAR: &str = "$far:test";

/// A message in a form that can be read as encrypted, with no key to open it.
const SECRET: &str = concat!(
    "AwgAEoABzL1JYhqhjW9jXrlT3M6H8mJ4qffYtOQOnPuAPNxsuG20oiD/Fnpv6jnQGhU6YbV9pNM+1mRnTvxW3CbWOPjLKqCWTJTc",
    "7Q0vDEVtYePg38ncXNcwMmfhgnNAoW9S7vNs8C003x3yUl6NeZ8bH+ci870BZL+kWM/lMl10tn6U7snNmSjnE3ckvRdO+11/R4//",
    "5VzFQpZdf4j036lNSls/WIiI67Fk9iFpinz9xdRVWJFVdrAiPFwb8L5xRZ8aX+e2JDMlc1eW8gk",
);

fn text(id: &str, ts: i64) -> Value {
    message(id, "@bob:test", ts, "said")
}

/// What the server has around a message, the way it gives it.
fn context(before: &[Value], event: Value, after: &[Value], next: Option<&str>) -> Value {
    let bob = json!({"type": "m.room.member", "state_key": "@bob:test", "event_id": "$bob:test", "sender": "@bob:test",
        "origin_server_ts": 1, "room_id": ROOM, "content": {"membership": "join", "displayname": "Bob"}});
    let mut answer = json!({"event": event, "events_before": before, "events_after": after, "state": [bob],
        "start": "c0"});
    if let Some(next) = next {
        answer["end"] = json!(next);
    }
    answer
}

fn mention(id: &str, ts: i64) -> Value {
    let mut event = text(id, ts);
    event["content"]["m.mentions"] = json!({"user_ids": ["@me:test"]});
    event
}

#[tokio::test(flavor = "multi_thread")]
async fn context_is_stored_oldest_first() {
    // Three of one second: only their order tells them apart.
    let around = context(&[text("$b:test", 700), text("$a:test", 700)], text(FAR, 700), &[text("$c:test", 800)], None);
    let session = Session::ready(Script { contexts: HashMap::from([(FAR, around)]), ..Default::default() }).await;
    assert!(session.has(ROOM, "msg.around"));
    assert!(session.backend.load_around(ROOM, FAR, 4).await.unwrap());
    let asked = session.requests("/context/");
    assert!(asked[0].1.contains("limit=4") && asked[0].1.contains("lazy_load_members"), "{asked:?}");
    let place = |id: &str| {
        let message = stored(&session.host, id).unwrap();
        (message.ts, message.order)
    };
    let places = ["$a:test", "$b:test", FAR, "$c:test", "$new:test"].map(place);
    assert!(places.is_sorted(), "{places:?}");
    // The names come with them, and nothing of it is news.
    assert_eq!(stored(&session.host, FAR).unwrap().sender_name, "Bob");
    assert_eq!(*session.host.notified.lock().unwrap(), ["$new:test"]);
    assert_eq!(links(&session.host).window(ROOM).len(), 4);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_here_is_not_asked_for() {
    let session = Session::ready(Script::default()).await;
    assert!(session.backend.load_around(ROOM, "$new:test", 2).await.unwrap());
    assert!(session.requests("/context/").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_event_is_gone() {
    let session = Session::ready(Script::default()).await;
    assert!(!session.backend.load_around(ROOM, "$gone:test", 20).await.unwrap());
    assert_eq!(session.requests("/context/").len(), 1);
    // One that only this device has is not asked for.
    assert!(!session.backend.load_around(ROOM, "local-1", 20).await.unwrap());
    assert_eq!(session.requests("/context/").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_neighbour_becomes_a_placeholder() {
    let secret = json!({"type": "m.room.encrypted", "event_id": "$secret:test", "sender": "@bob:test",
        "origin_server_ts": 650, "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": SECRET,
            "device_id": "D", "sender_key": "A".repeat(43), "session_id": "lost"}});
    let around = context(&[secret], text(FAR, 700), &[], None);
    let contexts = HashMap::from([(FAR, around)]);
    let session = Session::ready(Script { contexts, encrypted: true, ..Default::default() }).await;
    assert!(session.backend.load_around(ROOM, FAR, 2).await.unwrap());
    let shown = stored(&session.host, "$secret:test").unwrap();
    assert!(matches!(shown.content, Content::Unsupported { .. }), "{shown:?}");
    // It waits for its key.
    assert_eq!(links(&session.host).waiting_for(ROOM, "lost"), ["$secret:test"]);
    session.backend.disconnect().await;
}

fn dated(id: &str) -> Option<(u16, Value)> {
    Some((200, json!({"event_id": id, "origin_server_ts": 700})))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_date_finds_the_next_event() {
    // The event of that time is a reaction, which is not shown by itself.
    let mut reaction = text(FAR, 700);
    reaction["type"] = json!("m.reaction");
    reaction["content"] = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$a:test", "key": "👍"}});
    let around = context(&[text("$a:test", 600)], reaction, &[text("$c:test", 800)], None);
    let contexts = HashMap::from([(FAR, around)]);
    let session = Session::ready(Script { contexts, dated: dated(FAR), ..Default::default() }).await;
    let found = session.backend.load_at(ROOM, &Anchor::Time(650), 20).await.unwrap();
    assert_eq!(found.as_deref(), Some("$c:test"));
    let asked = session.requests("/timestamp_to_event");
    assert!(asked[0].1.contains("ts=650") && asked[0].1.contains("dir=f"), "{asked:?}");
    let found = session.backend.load_at(ROOM, &Anchor::Message("$new:test".into()), 2).await.unwrap();
    assert_eq!(found.as_deref(), Some("$new:test"));
    let found = session.backend.load_at(ROOM, &Anchor::Message(FAR.into()), 20).await.unwrap();
    assert_eq!(found, None);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_left_nothing_is_gone() {
    // Deleted in such a way that not even a line stays, and deleted as usual.
    let left = |id: &str, ts: i64, content: Value| {
        let mut event = text(id, ts);
        event["content"] = json!({});
        let mut because = redaction("$x:test", id);
        content.as_object().unwrap().iter().for_each(|(key, value)| because["content"][key] = value.clone());
        event["unsigned"] = json!({"redacted_because": because});
        event
    };
    let whole = left(FAR, 700, json!({"com.beeper.dont_render_redacted_placeholder": true}));
    let contexts = HashMap::from([
        (FAR, context(&[text("$a:test", 600)], whole, &[], None)),
        ("$line:test", context(&[], left("$line:test", 710, json!({})), &[], None)),
    ]);
    let session = Session::ready(Script { contexts, ..Default::default() }).await;
    assert!(!session.backend.load_around(ROOM, FAR, 20).await.unwrap());
    assert_eq!(session.backend.load_at(ROOM, &Anchor::Message(FAR.into()), 20).await.unwrap(), None);
    // What is around it is there all the same.
    assert!(stored(&session.host, "$a:test").is_some() && stored(&session.host, FAR).is_none());
    assert!(session.backend.load_around(ROOM, "$line:test", 20).await.unwrap());
    assert_eq!(stored(&session.host, "$line:test").unwrap().content, Content::Deleted);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_dates_says_no() {
    let unknown = Some((404, json!({"errcode": "M_UNRECOGNIZED", "error": "no"})));
    let session = Session::ready(Script { dated: unknown, ..Default::default() }).await;
    assert_eq!(session.backend.load_at(ROOM, &Anchor::Time(650), 20).await.unwrap(), None);
    assert_eq!(session.requests("/timestamp_to_event").len(), 1);
    session.backend.disconnect().await;

    // With nothing after a date, what was before it is asked for.
    let session = Session::ready(Script::default()).await;
    assert_eq!(session.backend.load_at(ROOM, &Anchor::Time(650), 20).await.unwrap(), None);
    let asked: Vec<String> = session.requests("/timestamp_to_event").into_iter().map(|(_, path, _)| path).collect();
    assert!(asked.len() == 2 && asked[0].contains("dir=f") && asked[1].contains("dir=b"), "{asked:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_mention_is_found_two_pages_on() {
    let own = |id: &str, ts: i64| {
        let mut event = mention(id, ts);
        event["sender"] = json!("@me:test");
        event
    };
    let around = context(&[], text(FAR, 700), &[own("$own1:test", 710)], Some("n1"));
    let newer = HashMap::from([
        ("n1", json!({"start": "n1", "end": "n2", "chunk": [text("$d:test", 720), own("$own2:test", 730)]})),
        ("n2", json!({"start": "n2", "end": "n3", "chunk": [text("$e:test", 740), mention("$me:test", 750)]})),
    ]);
    let script = Script { contexts: HashMap::from([(FAR, around)]), newer, ..Default::default() };
    script.room_data.lock().unwrap().insert(
        ROOM.into(),
        BTreeMap::from([("m.fully_read".into(), json!({"event_id": FAR}))]),
    );
    let session = Session::ready(script).await;
    let next = Anchor::NextMention { after: None };
    assert_eq!(session.backend.load_at(ROOM, &next, 20).await.unwrap().as_deref(), Some("$me:test"));
    assert!(["$d:test", "$own2:test", "$e:test"].iter().all(|id| stored(&session.host, id).is_some()));
    // The first message that was not read is one of the account itself.
    let found = session.backend.load_at(ROOM, &Anchor::FirstUnread, 20).await.unwrap();
    assert_eq!(found.as_deref(), Some("$own1:test"));
    let reaction = Anchor::NextReaction { after: None };
    assert_eq!(session.backend.load_at(ROOM, &reaction, 20).await.unwrap(), None);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_search_for_a_mention_ends() {
    const TOKENS: [&str; 13] = ["n0", "n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9", "n10", "n11", "n12"];
    let newer = TOKENS.windows(2).zip(1..).map(|(pair, i)| {
        let chunk = [text(&format!("$p{i}:test"), 700 + i)];
        (pair[0], json!({"start": pair[0], "end": pair[1], "chunk": chunk}))
    });
    let around = context(&[], text(FAR, 700), &[], Some("n0"));
    let script = Script { contexts: HashMap::from([(FAR, around)]), newer: newer.collect(), ..Default::default() };
    let session = Session::ready(script).await;
    session.script.pages.lock().unwrap().clear();
    let next = Anchor::NextMention { after: Some(FAR.into()) };
    assert_eq!(session.backend.load_at(ROOM, &next, 20).await.unwrap(), None);
    assert_eq!(*session.script.pages.lock().unwrap(), TOKENS[..10]);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_shows_what_it_answers() {
    let events = HashMap::from([("$lost:test", message("$lost:test", "@bob:test", 100, "long ago"))]);
    let session = Session::ready(Script { events: Mutex::new(events), ..Default::default() }).await;
    let answer = |id: &str, to: &str| {
        let mut event = message(id, "@ana:test", 5000, "yes");
        event["content"]["m.relates_to"] = json!({"m.in_reply_to": {"event_id": to}});
        event
    };
    let shown = |id: &str| stored(&session.host, id).and_then(|message| message.reply);
    session.update(ROOM, json!([answer("$r1:test", "$old:test"), answer("$r2:test", "$lost:test")]));
    wait_for("the answers", || shown("$r2:test").is_some()).await;
    let quoted = shown("$r1:test").unwrap();
    assert_eq!((quoted.sender_name.as_str(), quoted.text.as_str()), ("Ana", "old"));
    assert_eq!(shown("$r2:test"), Some(ReplyPreview::default()));
    // Only for the chat that is looked at the server is asked.
    session.backend.watch(Some(ROOM)).await;
    session.update(ROOM, json!([answer("$r3:test", "$lost:test")]));
    wait_for("the quoted message", || shown("$r3:test").is_some_and(|quoted| quoted.text == "long ago")).await;
    session.backend.disconnect().await;
}
