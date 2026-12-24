//! Editing, deleting and reacting within what a network takes.

use super::*;

const SECOND: Timestamp = 1000;

/// A session whose first room takes what is said, with a message of the
/// account that was sent some seconds ago.
async fn with(features: Value, ago: i64) -> Session {
    let session = Session::ready(Script { features: Some(features), ..Default::default() }).await;
    let ts = crate::sync::now() - ago * SECOND;
    session.update(ROOM, json!([message("$own:test", "@me:test", ts, "a")]));
    wait_for("the own message", || stored(&session.host, "$own:test").is_some()).await;
    session
}

fn refused(result: anyhow::Result<()>) -> String {
    result.unwrap_err().downcast::<Refused>().expect("a refusal").0
}

fn edit(id: &str, sender: &str, ts: i64, target: &str, body: &str) -> Value {
    let mut event = message(id, sender, ts, &format!("* {body}"));
    event["content"]["m.new_content"] = json!({"msgtype": "m.text", "body": body});
    event["content"]["m.relates_to"] = json!({"rel_type": "m.replace", "event_id": target});
    event
}

fn took_back(id: &str, target: &str, sender: &str) -> Value {
    let mut event = redaction(id, target);
    event["sender"] = json!(sender);
    event
}

fn text_of(session: &Session, id: &str) -> (String, bool) {
    match stored(&session.host, id).unwrap() {
        Message { content: Content::Text { body }, edited, .. } => (body, edited),
        other => panic!("no text: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_placeholder_flag_is_sent_when_asked() {
    let session = with(json!({"delete": 2, "delete_hide_placeholder": true}), 5).await;
    session.backend.delete_messages(ROOM, &["$own:test".into()], true).await.unwrap();
    let asked = session.requests("/redact/");
    assert!(asked[0].1.contains("/rooms/!room:test/redact/$own:test/"), "{asked:?}");
    assert_eq!(asked[0].2, json!({"com.beeper.dont_render_redacted_placeholder": true}));
    assert!(stored(&session.host, "$own:test").is_none());
    session.backend.disconnect().await;

    let session = with(json!({"delete": 2}), 5).await;
    session.backend.delete_messages(ROOM, &["$own:test".into()], true).await.unwrap();
    assert_eq!(session.bodies("/redact/"), [json!({})]);
    assert_eq!(stored(&session.host, "$own:test").unwrap().content, Content::Deleted);
    // Nothing here deletes for this account only.
    assert!(session.backend.delete_messages(ROOM, &["$old:test".into()], false).await.is_err());
    assert_eq!(session.requests("/redact/").len(), 1);
    assert!(!session.has(ROOM, "msg.delete_me"));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flagged_redaction_removes_the_row() {
    let session = Session::ready(Script::default()).await;
    let mut flagged = took_back("$x:test", "$old:test", "@ana:test");
    flagged["content"]["com.beeper.dont_render_redacted_placeholder"] = json!(true);
    session.update(ROOM, json!([flagged.clone()]));
    wait_for("the end of the message", || stored(&session.host, "$old:test").is_none()).await;
    // Read again from the history, it is nothing to show either.
    let mut left = message("$new:test", "@ana:test", 3000, "");
    left["content"] = json!({});
    left["unsigned"] = json!({"redacted_because": flagged});
    session.update(ROOM, json!([left]));
    wait_for("the end of the other", || stored(&session.host, "$new:test").is_none()).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn too_old_to_delete_is_refused_here() {
    let session = with(json!({"delete": 2, "delete_max_age": 60}), 90).await;
    let messages = ["$own:test".to_string()];
    let sentence = "It can no longer be deleted for everyone";
    assert_eq!(refused(session.backend.delete_messages(ROOM, &messages, true).await), sentence);
    assert!(session.requests("/redact/").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caption_is_edited() {
    let session = with(json!({"edit": 2, "file": {"m.image": {"max_caption_length": 9}}}), 5).await;
    let mut photo = picture("$photo:test", "cat");
    photo["sender"] = json!("@me:test");
    photo["origin_server_ts"] = json!(crate::sync::now());
    photo["content"]["filename"] = json!("a.png");
    photo["content"]["body"] = json!("the cat");
    session.update(ROOM, json!([photo]));
    wait_for("the photo", || stored(&session.host, "$photo:test").is_some()).await;
    session.backend.edit_text(ROOM, "$photo:test", "the dog").await.unwrap();
    let sent = session.bodies("/send/m.room.message/").pop().unwrap();
    let new = &sent["m.new_content"];
    assert_eq!((&new["msgtype"], &new["body"]), (&json!("m.image"), &json!("the dog")));
    assert_eq!(new["filename"], "a.png");
    assert_eq!(new["url"], "mxc://test/cat");
    let shown = stored(&session.host, "$photo:test").unwrap();
    let Content::Media(media) = &shown.content else { panic!("no longer a photo") };
    assert_eq!((media.caption.as_deref(), shown.edited), (Some("the dog"), true));
    assert_eq!(refused(session.backend.edit_text(ROOM, "$photo:test", "a long one").await), "The text is too long");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_eleventh_edit_is_refused() {
    let session = with(crate::caps::tests::whatsapp_group(), 60).await;
    let own = |i: i64| edit(&format!("$e{i}:test"), "@me:test", crate::sync::now() - 1000 + i, "$own:test", "more");
    session.update(ROOM, json!((0..9).map(own).collect::<Vec<_>>()));
    wait_for("the edits", || links(&session.host).edits_of(ROOM, "$own:test", "@me:test").len() == 9).await;
    session.backend.edit_text(ROOM, "$own:test", "the tenth").await.unwrap();
    session.update(ROOM, json!([own(10)]));
    wait_for("the tenth", || links(&session.host).edits_of(ROOM, "$own:test", "@me:test").len() == 10).await;
    let sentence = "It can no longer be edited";
    assert_eq!(refused(session.backend.edit_text(ROOM, "$own:test", "again").await), sentence);
    // Nor one that is too old, or somebody else's.
    let ts = crate::sync::now() - 901 * SECOND;
    session.update(ROOM, json!([message("$long:test", "@me:test", ts, "a")]));
    wait_for("the old one", || stored(&session.host, "$long:test").is_some()).await;
    assert_eq!(refused(session.backend.edit_text(ROOM, "$long:test", "b").await), sentence);
    let theirs = session.backend.edit_text(ROOM, "$new:test", "b").await;
    assert_eq!(refused(theirs), "Only your own messages can be edited");
    assert_eq!(session.requests("/send/").len(), 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_edit_leaves_no_mark() {
    let session = Session::ready(Script::default()).await;
    let mut quiet = edit("$e:test", "@ana:test", 4000, "$old:test", "clean");
    quiet["content"]["com.beeper.dont_render_edited"] = json!(true);
    session.update(ROOM, json!([quiet]));
    wait_for("the edit", || text_of(&session, "$old:test") == ("clean".into(), false)).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn correcting_a_letter_keeps_the_bold() {
    let session = with(json!({"edit": 2}), 5).await;
    let bold = |len: u32| vec![TextEntity { start: 3, len, kind: "bold".into(), ..Default::default() }];
    let formatted = |body: &str, len: u32| {
        let mut message = stored(&session.host, "$own:test").unwrap();
        message.content = Content::Text { body: body.into() };
        message.entities = bold(len);
        message
    };
    session.host.upsert_message(formatted("so helo", 4), false);
    session.backend.edit_text(ROOM, "$own:test", "so hello").await.unwrap();
    let sent = session.bodies("/send/m.room.message/").pop().unwrap();
    assert_eq!(sent["m.new_content"]["body"], "so hello");
    assert_eq!(sent["m.new_content"]["formatted_body"], "so <strong>hello</strong>");
    assert_eq!(stored(&session.host, "$own:test").unwrap().entities, bold(5));
    // Said to have none, it has none.
    session.backend.edit_message(ROOM, "$own:test", "so hello", Some(&[])).await.unwrap();
    let sent = session.bodies("/send/m.room.message/").pop().unwrap();
    assert_eq!(sent["m.new_content"].get("formatted_body"), None);
    assert!(stored(&session.host, "$own:test").unwrap().entities.is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn redacted_edit_restores_text() {
    let original = message("$old:test", "@ana:test", 1000, "a");
    let script = Script { events: Mutex::new(HashMap::from([("$old:test", original)])), ..Default::default() };
    let session = Session::ready(script).await;
    session.update(ROOM, json!([edit("$e1:test", "@ana:test", 4000, "$old:test", "b")]));
    wait_for("the edit", || text_of(&session, "$old:test") == ("b".into(), true)).await;
    session.update(ROOM, json!([edit("$e2:test", "@ana:test", 5000, "$old:test", "c")]));
    wait_for("the second edit", || text_of(&session, "$old:test") == ("c".into(), true)).await;
    // The one before is known, the first text only by the server.
    session.update(ROOM, json!([took_back("$x2:test", "$e2:test", "@ana:test")]));
    wait_for("the edit before", || text_of(&session, "$old:test") == ("b".into(), true)).await;
    session.update(ROOM, json!([took_back("$x1:test", "$e1:test", "@ana:test")]));
    wait_for("the first text", || text_of(&session, "$old:test") == ("a".into(), false)).await;
    // What is left of an edit is no message.
    let mut left = edit("$e1:test", "@ana:test", 4000, "$old:test", "");
    left["content"] = json!({});
    left["unsigned"] = json!({"redacted_because": took_back("$x1:test", "$e1:test", "@ana:test")});
    session.update(ROOM, json!([left, message("$last:test", "@ana:test", 6000, "last")]));
    wait_for("the last message", || stored(&session.host, "$last:test").is_some()).await;
    assert!(stored(&session.host, "$e1:test").is_none());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_reaction_replaces_the_other_in_order() {
    let session = with(json!({"reaction": 2, "reaction_count": 1, "allowed_reactions": ["👍", "❤", "😂"]}), 5).await;
    *session.script.event_ids.lock().unwrap() = VecDeque::from(["$r1:test", "$r2:test"]);
    let shown = || stored(&session.host, "$old:test").unwrap().reactions;
    session.backend.react(ROOM, "$old:test", "👍").await.unwrap();
    assert_eq!(shown().iter().map(|reaction| reaction.emoji.as_str()).collect::<Vec<_>>(), ["👍"]);
    // The network writes it without the selector, the picker with it.
    session.backend.react(ROOM, "$old:test", "❤\u{fe0f}").await.unwrap();
    let asked: Vec<String> = session.requests("/rooms/").into_iter().map(|(_, path, _)| path).collect();
    let place = |what: &str| asked.iter().position(|path| path.contains(what)).unwrap();
    assert!(asked[0].contains("/send/m.reaction/") && asked[2].contains("/send/m.reaction/"), "{asked:?}");
    assert_eq!(place("/redact/$r1:test/"), 1);
    assert_eq!(session.bodies("/send/m.reaction/")[1]["m.relates_to"]["key"], "❤");
    assert_eq!(shown().iter().map(|reaction| reaction.emoji.as_str()).collect::<Vec<_>>(), ["❤"]);
    // The same one again is nothing to send.
    session.backend.react(ROOM, "$old:test", "❤\u{fe0f}").await.unwrap();
    assert_eq!(session.requests("/rooms/").len(), 3);
    assert_eq!(refused(session.backend.react(ROOM, "$old:test", "🦊").await), "This reaction is not allowed here");
    let picture = session.backend.react(ROOM, "$old:test", "emoji:mxc://test/frog").await;
    assert_eq!(refused(picture), "This reaction is not allowed here");
    session.backend.react(ROOM, "$old:test", "").await.unwrap();
    assert!(shown().is_empty() && session.requests("/redact/$r2:test/").len() == 1);
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_reaction_has_a_picture_and_no_text() {
    let pack = json!({"images": {"frog": {"url": "mxc://test/frog"}}});
    let mut script = plain_script();
    script.account_data.get_mut().unwrap().insert("im.ponies.user_emotes".into(), pack);
    script.media = HashMap::from([("cat", png(9))]);
    let session = Session::ready(script).await;
    let reaction = json!({"type": "m.reaction", "event_id": "$r1:test", "sender": "@ana:test", "origin_server_ts": 5001,
        "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$hi:test", "key": "mxc://test/cat"}}});
    session.update("!a:test", json!([message("$hi:test", "@ana:test", 5000, "hi"), reaction]));
    let shown = || stored(&session.host, "$hi:test").map(|message| message.reactions).unwrap_or_default();
    wait_for("the picture", || shown().first().is_some_and(|reaction| reaction.picture.is_some())).await;
    assert_eq!(shown()[0].emoji, "emoji:mxc://test/cat");
    let file = shown()[0].picture.clone().unwrap();
    let file = std::path::Path::new(&file);
    // The service deletes what has another name when it makes room.
    assert!(file.exists() && file.file_name().unwrap().to_str().unwrap().starts_with("thumb-"), "{file:?}");

    session.backend.react("!a:test", "$hi:test", "emoji:mxc://test/frog").await.unwrap();
    let sent = session.bodies("/send/m.reaction/").pop().unwrap();
    assert_eq!(sent["m.relates_to"]["key"], "mxc://test/frog");
    assert_eq!(sent["com.beeper.reaction.shortcode"], "frog");
    assert!(shown().iter().any(|reaction| reaction.mine && reaction.emoji == "emoji:mxc://test/frog"));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_through_a_beeper_bridge_carries_what_it_answers() {
    let mut bridge = bridge_event("m.bridge", BRIDGE, "whatsapp");
    bridge["content"]["com.beeper.room_type"] = json!("dm");
    let session = Session::ready(beeper_script(&[bridge])).await;
    let options = SendOptions { reply_to: Some("$hers:test".into()), ..Default::default() };
    let text = Outgoing::Text { body: "yes".into(), entities: Vec::new() };
    session.backend.send(CHAT, &text, &options).await.unwrap();
    let sent = session.bodies("/send/m.room.message/").pop().unwrap();
    assert_eq!(sent["com.beeper.quote"], json!({"msgtype": "m.text", "body": "hello"}));
    let mut brief = stored(&session.host, "$hers:test").unwrap();
    brief.expires = Some(crate::sync::now() + 60 * SECOND);
    session.host.upsert_message(brief, false);
    session.backend.send(CHAT, &text, &options).await.unwrap();
    let sent = session.bodies("/send/m.room.message/").pop().unwrap();
    assert_eq!(sent.get("com.beeper.quote"), None);
    session.backend.disconnect().await;
}
