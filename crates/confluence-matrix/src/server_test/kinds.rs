//! Formatted text, and the kinds of message that are neither a text nor a file.

use super::entering::refused;
use super::*;

const HER: &str = "<a href=\"https://matrix.to/#/@ana:test\">";

fn entity(kind: &str, start: u32, len: u32, value: Option<&str>) -> TextEntity {
    TextEntity { start, len, kind: kind.into(), value: value.map(str::to_string), emoji: None }
}

fn formatted(id: &str, ts: i64, body: &str, html: &str) -> Value {
    let mut event = message(id, "@ana:test", ts, body);
    event["content"]["format"] = json!("org.matrix.custom.html");
    event["content"]["formatted_body"] = json!(html);
    event
}

impl Session {
    async fn words(&self, chat: &str, body: &str, entities: Vec<TextEntity>, options: SendOptions) -> Value {
        self.script.log.lock().unwrap().clear();
        let options = SendOptions { local_id: Some(format!("local-{body}")), ..options };
        self.backend.send(chat, &Outgoing::Text { body: body.into(), entities }, &options).await.unwrap();
        self.bodies("/send/").remove(0)
    }

    async fn arrived(&self, room: &str, event: Value) -> Message {
        let id = event["event_id"].as_str().unwrap().to_string();
        self.update(room, json!([event]));
        wait_for(&id, || stored(&self.host, &id).is_some()).await;
        stored(&self.host, &id).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mention_notifies_only_its_person() {
    let session = Session::ready(Script::default()).await;
    let ana = || vec![entity("mention", 3, 4, Some("@ana:test"))];
    let sent = session.words(ROOM, "hi @Ana, look", ana(), SendOptions::default()).await;
    assert_eq!(sent["m.mentions"], json!({"user_ids": ["@ana:test"]}));
    assert_eq!(sent["body"], "hi @Ana, look");
    assert_eq!(sent["formatted_body"], format!("hi {HER}@Ana</a>, look"));
    // Nobody is called by a text that names nobody.
    let sent = session.words(ROOM, "hi all", Vec::new(), SendOptions::default()).await;
    assert!(sent.get("m.mentions").is_none() && sent.get("format").is_none(), "{sent}");
    // An answer calls whoever it answers, besides.
    let answer = SendOptions { reply_to: Some("$old:test".into()), ..Default::default() };
    let bot = vec![entity("mention", 0, 4, Some("@bot:test"))];
    let sent = session.words(ROOM, "@Bot see", bot, answer).await;
    assert_eq!(sent["m.mentions"], json!({"user_ids": ["@ana:test", "@bot:test"]}));
    assert_eq!(sent["m.relates_to"]["m.in_reply_to"]["event_id"], "$old:test");
    // The new text of a message calls the same people.
    let mine = message("$own:test", "@me:test", crate::sync::now(), "a");
    session.arrived(ROOM, mine).await;
    session.backend.edit_message(ROOM, "$own:test", "hi @Ana", Some(&ana())).await.unwrap();
    let new = session.bodies("/send/").pop().unwrap()["m.new_content"].take();
    assert_eq!(new["m.mentions"], json!({"user_ids": ["@ana:test"]}));
    assert_eq!(new["formatted_body"], format!("hi {HER}@Ana</a>"));
    assert_eq!(stored(&session.host, "$own:test").unwrap().entities, ana());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn everybody_is_called_by_whoever_may() {
    let session = Session::ready(Script::default()).await;
    let sent = session.words(ROOM, "@room look", Vec::new(), SendOptions::default()).await;
    // The room says nothing of levels, and there this takes one of 50.
    assert!(sent.get("m.mentions").is_none(), "{sent}");
    let mut levels = state("m.room.power_levels", "", json!({"users": {"@me:test": 50}}));
    levels["event_id"] = json!("$levels:test");
    session.update(ROOM, json!([levels, message("$after:test", "@ana:test", 4000, "a")]));
    wait_for("the levels", || stored(&session.host, "$after:test").is_some()).await;
    let sent = session.words(ROOM, "@room, look", Vec::new(), SendOptions::default()).await;
    assert_eq!(sent["m.mentions"], json!({"room": true}));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_is_sent_the_formatting_it_takes() {
    let features = json!({"formatting": {"bold": 2, "inline_link": -1, "custom_emoji": -1}, "max_text_length": 30});
    let session = Session::ready(Script { features: Some(features), ..Default::default() }).await;
    let emoji = TextEntity { emoji: Some("emoji:mxc://test/cat".into()), ..entity("emoji", 9, 5, None) };
    let all = vec![entity("bold", 0, 3, None), entity("link", 4, 4, Some("https://x.org")), emoji.clone()];
    let sent = session.words(ROOM, "see this :cat:", all, SendOptions::default()).await;
    assert_eq!(sent["body"], "see this (https://x.org) :cat:");
    assert_eq!(sent["formatted_body"], "<strong>see</strong> this (https://x.org) :cat:");
    // What is sent is what is counted.
    let link = vec![entity("link", 0, 4, Some("https://x.org/long"))];
    let text = Outgoing::Text { body: "here are words".into(), entities: link };
    let options = SendOptions { local_id: Some("long".into()), ..Default::default() };
    let failed = failure(session.backend.send(ROOM, &text, &options).await);
    assert_eq!((failed.code, failed.detail.as_deref()), (fail::TOO_LONG, Some("30")));
    session.backend.disconnect().await;

    // Without a bridge nothing is taken off.
    let room = room_with(&[("@ana:test", "Ana")], &[]);
    let plain = Script { more_rooms: vec![("!plain:test", room)], ..Default::default() };
    let session = Session::ready(plain).await;
    let sent = session.words("!plain:test", "see this :cat:", vec![emoji], SendOptions::default()).await;
    assert!(sent["formatted_body"].as_str().unwrap().contains("src=\"mxc://test/cat\""), "{sent}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caption_goes_with_its_formatting() {
    let session = Session::ready(Script::default()).await;
    let media = || OutgoingMedia {
        kind: MediaKind::Image,
        caption: Some("for @Ana".into()),
        entities: vec![entity("bold", 0, 3, None), entity("mention", 4, 4, Some("@ana:test"))],
        ..Default::default()
    };
    let sent = session.send_file(ROOM, "a.png", &png(9), media()).await;
    assert_eq!((&sent["filename"], &sent["body"]), (&json!("a.png"), &json!("for @Ana")));
    assert_eq!(sent["formatted_body"], format!("<strong>for</strong> {HER}@Ana</a>"));
    assert_eq!(sent["m.mentions"], json!({"user_ids": ["@ana:test"]}));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gif_is_a_video_that_says_so() {
    let session = Session::ready(Script::default()).await;
    let media = OutgoingMedia {
        kind: MediaKind::Video,
        mime: Some("video/mp4".into()),
        caption: Some("ha".into()),
        duration_ms: Some(1500),
        gif: true,
        reply_to: Some("$old:test".into()),
        ..Default::default()
    };
    let sent = session.send_file(ROOM, "a.mp4", b"....ftypisom", media.clone()).await;
    assert_eq!((&sent["msgtype"], &sent["url"]), (&json!("m.video"), &json!("mxc://test/file")));
    assert_eq!((&sent["filename"], &sent["body"]), (&json!("a.mp4"), &json!("ha")));
    assert_eq!(sent["m.relates_to"]["m.in_reply_to"]["event_id"], "$old:test");
    let info = &sent["info"];
    assert_eq!((&info["mimetype"], &info["duration"], &info["size"]), (&json!("video/mp4"), &json!(1500), &json!(12)));
    for mark in ["gif", "loop", "autoplay", "hide_controls", "no_audio"] {
        assert_eq!(info[format!("fi.mau.{mark}")], true, "{mark}");
    }
    let sent = session.send_file(ROOM, "a.mp4", b"....ftypisom", OutgoingMedia { gif: false, ..media }).await;
    assert!(sent["info"].get("fi.mau.gif").is_none(), "{sent}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_preview_sends_an_empty_list() {
    let session = Session::ready(beeper_script(&[])).await;
    let without = SendOptions { no_preview: true, ..Default::default() };
    let sent = session.words(CHAT, "https://x.org/a", Vec::new(), without).await;
    assert_eq!(sent["com.beeper.linkpreviews"], json!([]));
    let sent = session.words(CHAT, "https://x.org/b", Vec::new(), SendOptions::default()).await;
    assert!(sent.get("com.beeper.linkpreviews").is_none(), "{sent}");

    let picture = session.dir.path().join("preview.png");
    std::fs::write(&picture, png(9)).unwrap();
    let preview = LinkPreview {
        url: "https://x.org/c".into(),
        title: Some("Title".into()),
        image: Some(picture.to_str().unwrap().into()),
        ..Default::default()
    };
    let with = SendOptions { preview: Some(preview), ..Default::default() };
    let sent = session.words(CHAT, "https://x.org/c", Vec::new(), with).await;
    let told = &sent["com.beeper.linkpreviews"][0];
    assert_eq!((&told["matched_url"], &told["og:title"]), (&json!("https://x.org/c"), &json!("Title")));
    assert_eq!(told["og:image"], "mxc://test/file");
    assert_eq!(told["matrix:image:size"], png(9).len());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timer_after_reading_starts_at_reading() {
    let session = Session::ready(Script::default()).await;
    let timed = |id: &str, sender: &str, ts: i64, kind: &str| {
        let mut event = message(id, sender, ts, "a");
        event["content"]["com.beeper.disappearing_timer"] = json!({"type": kind, "timer": 3_600_000});
        event
    };
    let start = crate::sync::now() - 60_000;
    // From when it was sent.
    let sent = session.arrived(ROOM, timed("$sent1:test", "@ana:test", start, "after_send")).await;
    assert_eq!(sent.expires, Some(start + 3_600_000));
    // From when the account reads it.
    let hers = session.arrived(ROOM, timed("$hers:test", "@ana:test", start + 1, "after_read")).await;
    assert_eq!(hers.expires, None);
    let before = crate::sync::now();
    session.backend.mark_read(ROOM).await.unwrap();
    let expires = || stored(&session.host, "$hers:test").unwrap().expires;
    wait_for("the end of hers", || expires().is_some()).await;
    assert!((before + 3_600_000..=crate::sync::now() + 3_600_000).contains(&expires().unwrap()));
    // From when the other reads what the account wrote.
    let mine = session.arrived(ROOM, timed("$mine2:test", "@me:test", start + 2, "after_read")).await;
    assert_eq!(mine.expires, None);
    let receipt = json!({"$mine2:test": {"m.read": {"@ana:test": {"ts": start + 9000}}}});
    let receipt = json!({ROOM: {"ephemeral": {"events": [{"type": "m.receipt", "content": receipt}]}}});
    session.script.updates.lock().unwrap().push(receipt);
    let expires = || stored(&session.host, "$mine2:test").unwrap().expires;
    wait_for("the end of the own one", || expires().is_some()).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reason_of_a_missing_key_is_told() {
    let session = Session::ready(Script::default()).await;
    let locked = |id: &str, ts: i64| {
        json!({"type": "m.room.encrypted", "event_id": id, "sender": "@ana:test", "origin_server_ts": ts,
            "content": {"algorithm": "m.megolm.v1.aes-sha2", "session_id": id, "device_id": "HERS",
                "sender_key": "c3RhbmRzIGZvciBhIGtleSBvZiAzMiBieXRlcyBoZXI",
                "ciphertext": "AwgAEnACgAkLmt6qF84IK++J7UDH2Za1YVchHyprqTqsg2yyOwAtHaZTwyNg37afzg8f3r9IsN9r4RNFg7MaZencUJe4qvELiDiopUjy5wYVDAtqdBzer5bWRD9ldxp1FLgbQvBcjkkywYjCsmsq6+hArILd9oAQZnGKn/qLsK+5uNX3PaWzDRC9wZPQvWYYPCTov3jCwXKTPsLKIiTrcCXDqMvnn8m+T3zF/I2zqxg158tnUwWWIw51UO"}})
    };
    let shown = |message: Message| match message.content {
        Content::Unsupported { description } => description,
        other => panic!("it can be read: {other:?}"),
    };
    let before = session.arrived(ROOM, locked("$before:test", 1000)).await;
    assert_eq!(shown(before), crate::say::BEFORE_DEVICE);
    let after = session.arrived(ROOM, locked("$soon:test", crate::sync::now() + 60_000)).await;
    assert_eq!(shown(after), crate::say::KEY_AWAITED);
    session.backend.disconnect().await;
}

fn call_notice(id: &str, sender: &str, ts: i64) -> Value {
    let mut event = message(id, sender, ts, "Incoming call");
    event["content"]["msgtype"] = json!("m.notice");
    event["content"]["com.beeper.action_message"] = json!({"type": "call", "call_type": "video"});
    event
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_call_notice_does_not_notify() {
    let session = Session::ready(Script::default()).await;
    let now = crate::sync::now();
    let told = |id: &str| session.host.notified.lock().unwrap().iter().any(|seen| seen == id);
    let old = session.arrived(ROOM, call_notice("$old-call:test", "@ana:test", now - 40_000)).await;
    assert!(matches!(old.content, Content::Call { video: true, missed: false, result: None, .. }), "{old:?}");
    session.arrived(ROOM, call_notice("$own-call:test", "@me:test", now)).await;
    session.arrived(ROOM, call_notice("$new-call:test", "@ana:test", now)).await;
    wait_for("the notification", || told("$new-call:test")).await;
    assert!(!told("$old-call:test") && !told("$own-call:test"));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_sends_the_right_event_for_each_kind() {
    let people = [("@ana:test", "Ana")];
    let rooms = vec![("!plain:test", room_with(&people, &[]))];
    let session = Session::ready(Script { more_rooms: rooms, ..Default::default() }).await;
    let now = crate::sync::now();
    let invite = |id: &str, call: &str, version: Value| {
        let mut event = message(id, "@ana:test", now, "");
        event["type"] = json!("m.call.invite");
        event["content"] = json!({"call_id": call, "party_id": "HERS", "version": version, "lifetime": 60_000,
            "offer": {"type": "offer", "sdp": "v=0"}});
        event
    };
    let mut ring = message("$ring:test", "@ana:test", now, "");
    ring["type"] = json!("org.matrix.msc4075.rtc.notification");
    ring["content"] = json!({"sender_ts": now, "lifetime": 30_000, "notification_type": "ring",
        "m.mentions": {"user_ids": ["@me:test"]},
        "m.relates_to": {"rel_type": "m.reference", "event_id": "$member:test"}});
    let calls = [
        (invite("$new-one:test", "c1", json!("1")), "m.call.reject"),
        (invite("$old-one:test", "c0", json!(0)), "m.call.hangup"),
        (ring, "rtc.decline"),
    ];
    for (event, expected) in calls {
        let id = event["event_id"].as_str().unwrap().to_string();
        let shown = session.arrived("!plain:test", event.clone()).await;
        assert_eq!(shown.buttons[0][0].label, "Decline", "{id}");
        session.script.log.lock().unwrap().clear();
        session.backend.press_button("!plain:test", &id, "decline", None).await.unwrap();
        let sent = session.requests("/send/").remove(0);
        assert!(sent.1.contains(expected), "{}", sent.1);
        match event["content"].get("call_id") {
            Some(call) => assert_eq!(&sent.2["call_id"], call),
            None => assert_eq!(sent.2["m.relates_to"], json!({"rel_type": "m.reference", "event_id": "$ring:test"})),
        }
        let shown = stored(&session.host, &id).unwrap();
        assert!(shown.buttons.is_empty(), "{id}");
        assert!(matches!(&shown.content, Content::Call { result: Some(result), .. } if result == "declined"));
        // It is over, so there is nothing to decline.
        let again = session.backend.press_button("!plain:test", &id, "decline", None).await;
        assert_eq!(again.unwrap_err().downcast::<Refused>().unwrap().0, crate::say::CALL_OVER);
        assert_eq!(session.requests("/send/").len(), 1);
    }
    // The bridge has no way to pass it on.
    let bridged = session.arrived(ROOM, invite("$bridged:test", "c3", json!("1"))).await;
    assert!(bridged.buttons.is_empty());
    session.backend.disconnect().await;
}

const RESOLVE: &str = "whatsapp/_matrix/provision/v3/resolve_media";
const OPEN: &str = "whatsapp/_matrix/provision/v3/view_limited_media/$once:test";

#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_is_asked_for_a_file_it_holds() {
    let mut script = beeper_script(&[]);
    script.media = HashMap::from([("held", png(7)), ("once", png(8)), ("plain", png(9))]);
    let login = json!({"+521": {"state_event": "CONNECTED", "remote_id": "+521"}});
    let bridge = json!({"bridgeState": {"stateEvent": "RUNNING"}, "remoteState": login});
    *script.whoami.lock().unwrap() = json!({"user": {"bridges": {"whatsapp": bridge}}});
    let session = Session::ready(script).await;
    let theirs = |id: &str, more: Value| {
        let mut event = picture(id, "plain");
        event["sender"] = json!(ANA);
        event["content"].as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        event
    };
    let read = |path: String| std::fs::read(path).unwrap();
    let ask = json!({"id": "x", "n": 1});
    let mut held = theirs("$held:test", json!({"com.beeper.unresolved_media": ask}));
    held["content"].as_object_mut().unwrap().remove("url");
    let shown = session.arrived(CHAT, held).await;
    assert!(matches!(shown.content, Content::Media(Media { path: None, .. })), "{shown:?}");
    // One it cannot give.
    session.script.reply("POST", RESOLVE, 404, json!({"errcode": "M_NOT_FOUND", "error": "gone"}));
    let error = session.backend.fetch_media(CHAT, "$held:test").await;
    assert_eq!(refused(error), "Open this on your phone");
    session.script.reply("POST", RESOLVE, 200, json!({"url": "mxc://test/held"}));
    let path = session.backend.fetch_media(CHAT, "$held:test").await.unwrap();
    assert_eq!(read(path), png(7));
    let asked = session.requests(RESOLVE).pop().unwrap();
    assert_eq!(asked.2, json!({"com.beeper.unresolved_media": ask}));
    assert!(asked.1.contains("login_id=+521"), "{}", asked.1);

    let once = theirs("$once:test", json!({"com.beeper.view_limited": {"type": "count", "count": 1},
        "info": {"mimetype": "image/png", "thumbnail_url": "mxc://test/small"}}));
    let shown = session.arrived(CHAT, once).await;
    assert!(matches!(shown.content, Content::Media(Media { view_once: true, .. })), "{shown:?}");
    session.script.reply("POST", OPEN, 200, json!({"url": "mxc://test/once"}));
    let path = session.backend.fetch_media(CHAT, "$once:test").await.unwrap();
    assert_eq!(read(path.clone()), png(8));
    // It was opened: nothing of it stays here.
    let mut seen = message("$seen:test", ANA, 5000, "");
    seen["type"] = json!("com.beeper.view_limited_update");
    seen["content"] = json!({"m.relates_to": {"rel_type": "m.reference", "event_id": "$once:test"},
        "com.beeper.view_limited": {"remaining_count": 0}});
    session.update(CHAT, json!([seen]));
    let kept = || match stored(&session.host, "$once:test").unwrap().content {
        Content::Media(media) => (media.path, media.thumbnail),
        other => panic!("{other:?}"),
    };
    wait_for("the end of the file", || kept() == (None, None)).await;
    assert!(!std::path::Path::new(&path).exists());
    assert!(!session.script.downloads.lock().unwrap().contains(&"small".to_string()));
    // Nobody is asked for a file like any other.
    session.arrived(CHAT, theirs("$plain:test", json!({}))).await;
    session.script.log.lock().unwrap().clear();
    let path = session.backend.fetch_media(CHAT, "$plain:test").await.unwrap();
    assert_eq!(read(path), png(9));
    assert!(session.requests("/provision/").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_small_picture_of_an_address_is_fetched() {
    let media = HashMap::from([("huge", vec![7; 20 << 20]), ("untold", png(1)), ("small", png(2))]);
    let session = Session::ready(Script { media, ..Default::default() }).await;
    let shown = async |file: &str, size: Value| {
        let mut event = message(&format!("${file}:test"), "@ana:test", 9000, "https://example.org/a");
        event["content"]["com.beeper.linkpreviews"] = json!([{"matched_url": "https://example.org/a",
            "og:title": "Title", "og:image": format!("mxc://test/{file}"), "matrix:image:size": size}]);
        assert!(session.arrived(ROOM, event).await.preview.is_some(), "{file}");
    };
    let image = |file: &str| stored(&session.host, &format!("${file}:test")).unwrap().preview.unwrap().image;
    // One is much larger than it is said to be, and of the other nothing is said.
    shown("huge", json!(1000)).await;
    shown("untold", json!(null)).await;
    shown("small", json!(1000)).await;
    wait_for("the picture", || image("small").is_some()).await;
    // It stops as soon as that is seen.
    let stopped = || session.script.broken_off.lock().unwrap().iter().any(|target| target.contains("/huge"));
    wait_for("the end of the other one", stopped).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(image("huge").is_none() && image("untold").is_none());
    assert!(!session.script.downloads.lock().unwrap().contains(&"untold".to_string()));
    let files = std::fs::read_dir(session.dir.path().join("media")).unwrap().flatten();
    let names: Vec<String> = files.map(|file| file.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.contains(&"_small_test-link-preview".to_string()), "{names:?}");
    assert!(!names.iter().any(|name| name.contains("huge")), "{names:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_of_notices_is_only_read() {
    let rooms = vec![("!notices:test", room_with(&[("@server:test", "Notices")], &[]))];
    let script = Script { more_rooms: rooms, ..Default::default() };
    script.set_room_data("!notices:test", "m.tag", json!({"tags": {"m.server_notice": {}}}));
    let session = Session::ready(script).await;
    let chat = || session.chat("!notices:test").unwrap();
    wait_for("the tag", || chat().shape == shape::SERVICE).await;
    assert_eq!(chat().closed.unwrap().reason, "channel");
    assert!(!session.has("!notices:test", "send.text"));
    let mut notice = message("$notice:test", "@server:test", 9000, "Read the terms");
    notice["content"]["msgtype"] = json!("m.server_notice");
    let shown = session.arrived("!notices:test", notice).await;
    assert_eq!(shown.content, Content::Text { body: "Read the terms".into() });
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn formatting_is_read_and_its_emoji_fetched() {
    let script = Script { media: HashMap::from([("cat", png(5))]), ..Default::default() };
    let session = Session::ready(script).await;
    let html = "<b>hi</b> <img data-mx-emoticon src=\"mxc://test/cat\" alt=\":cat:\">";
    let shown = session.arrived(ROOM, formatted("$html:test", 4000, "hi :cat:", html)).await;
    assert_eq!(shown.content, Content::Text { body: "hi :cat:".into() });
    assert_eq!(shown.entities[0], entity("bold", 0, 2, None));
    assert_eq!(shown.entities[1].emoji.as_deref(), Some("emoji:mxc://test/cat"));
    // Its picture comes with somebody who looks.
    session.backend.watch(Some(ROOM)).await;
    let file = || stored(&session.host, "$html:test").unwrap().entities[1].value.clone();
    wait_for("the picture of the emoji", || file().is_some()).await;
    assert_eq!(std::fs::read(file().unwrap()).unwrap(), png(5));
    session.backend.disconnect().await;
}
