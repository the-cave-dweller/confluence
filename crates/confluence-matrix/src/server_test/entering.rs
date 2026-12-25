//! Coming into a chat and out of it: invitations, requests, leaving, deleting,
//! blocking and reporting.

use super::*;

const NEW: &str = "!new:test";
const EVA: &str = "@eva:test";
const LINE: &str = "invite:!new:test";

pub fn member(user: &str, sender: &str, content: Value) -> Value {
    let mut event = state("m.room.member", user, content);
    event["sender"] = json!(sender);
    event["event_id"] = json!(format!("$member-{user}-{}", event["content"]["membership"].as_str().unwrap()));
    event["origin_server_ts"] = json!(8000);
    event
}

/// What a server tells of a room before the account is in it.
fn waiting(place: &str, own: Value, more: &[Value]) -> Value {
    let mut events = vec![
        state("m.room.create", "", json!({"creator": EVA, "room_version": "10"})),
        member(EVA, EVA, json!({"membership": "join", "displayname": "Eva"})),
        own,
    ];
    events.extend_from_slice(more);
    let (kind, state) = if place == "invite" { ("invite", "invite_state") } else { ("knock", "knock_state") };
    json!({kind: {NEW: {state: {"events": events}}}})
}

fn invitation(direct: bool, more: &[Value]) -> Value {
    let own = json!({"membership": "invite", "displayname": "Me", "is_direct": direct});
    waiting("invite", member("@me:test", EVA, own), more)
}

fn gone(room: &str, sender: &str, membership: &str) -> Value {
    let own = member("@me:test", sender, json!({"membership": membership, "displayname": "Me"}));
    json!({"leave": {room: {"state": {"events": []}, "timeline": {"limited": false, "events": [own]}}}})
}

impl Session {
    pub fn told(&self, rooms: Value) {
        self.script.rooms.lock().unwrap().push_back(rooms);
    }

    pub async fn shown(&self, chat: &str, what: &str, right: impl Fn(&Chat) -> bool) {
        wait_for(what, || self.chat(chat).is_some_and(|chat| right(&chat))).await;
    }

    pub async fn vanished(&self, chat: &str) {
        wait_for("the end of the chat", || self.chat(chat).is_none()).await;
    }

    /// The bridge answers the next event of a kind.
    pub async fn bridge_answers(&self, chat: &str, kind: &str, content: Value) {
        wait_for("the request", || !self.requests(&format!("/send/{kind}/")).is_empty()).await;
        let mut status = bridge_status("$status:test", "$sent:test", content);
        if chat == CHAT {
            status["sender"] = json!(BRIDGE);
        }
        self.update(chat, json!([status]));
    }
}

fn why(chat: &Chat) -> Option<(&str, Option<&str>)> {
    chat.closed.as_ref().map(|closed| (closed.reason.as_str(), closed.remedy.as_deref()))
}

pub fn refused<T: std::fmt::Debug>(result: anyhow::Result<T>) -> String {
    result.unwrap_err().downcast::<Refused>().expect("a refusal").0
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_is_a_chat_with_accept() {
    let session = Session::ready(Script::default()).await;
    session.told(invitation(true, &[]));
    session.shown(NEW, "the invitation", |_| true).await;
    wait_for("its line", || stored(&session.host, LINE).is_some()).await;
    let chat = session.chat(NEW).unwrap();
    assert_eq!((chat.name.as_str(), chat.kind, chat.unread), ("Eva", ChatKind::Direct, 1));
    assert_eq!((chat.membership, why(&chat)), (Membership::Invited, Some(("request", Some("accept")))));
    let caps = ["chat.delete", "info.page", "chat.block", "chat.report"];
    assert_eq!(chat.caps.as_deref(), Some(&caps.map(String::from)[..]));
    let Content::Service(line) = stored(&session.host, LINE).unwrap().content else { panic!("no line") };
    assert_eq!((line.kind.as_str(), line.text.as_str()), ("added", "You were invited to this chat"));
    assert_eq!((line.actor_name.as_deref(), line.targets), (Some("Eva"), vec!["Me".to_string()]));
    // Reading it tells nobody anything.
    session.backend.mark_read(NEW).await.unwrap();
    assert!(session.requests("/read_markers").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_to_a_space_is_a_community() {
    let session = Session::ready(Script::default()).await;
    let mut rooms = invitation(false, &[state("m.room.name", "", json!({"name": "The\nclub"}))]);
    rooms["invite"][NEW]["invite_state"]["events"][0]["content"]["type"] = json!("m.space");
    session.told(rooms);
    session.shown(NEW, "the invitation", |_| true).await;
    let chat = session.chat(NEW).unwrap();
    assert_eq!((chat.name.as_str(), chat.shape.as_str()), ("The club", shape::COMMUNITY));
    // It is no conversation, so nothing is left once it is accepted.
    assert_eq!(session.backend.join_chat(NEW, true).await.unwrap(), NEW);
    session.vanished(NEW).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_joins() {
    let session = Session::ready(Script::default()).await;
    session.told(invitation(false, &[state("m.room.name", "", json!({"name": "Trip"}))]));
    session.shown(NEW, "the invitation", |chat| chat.name == "Trip" && chat.kind == ChatKind::Group).await;
    assert_eq!(session.backend.join_chat(NEW, true).await.unwrap(), NEW);
    assert_eq!(session.requests("/join").len(), 1);
    let chat = session.chat(NEW).unwrap();
    assert_eq!((chat.membership, chat.closed), (Membership::Member, None));

    // The server sends the room itself afterwards. What was said before is not
    // announced.
    let named = state("m.room.name", "", json!({"name": "Trip"}));
    let mut room = room_with(&[(EVA, "Eva"), ("@bob:test", "Bob")], &[named]);
    room["timeline"] = json!({"limited": true, "prev_batch": "p9", "events": [
        message("$before:test", EVA, 7000, "before"), member("@me:test", "@me:test", json!({"membership": "join"})),
    ]});
    session.told(json!({"join": {NEW: room}}));
    wait_for("the history", || stored(&session.host, "$before:test").is_some()).await;
    assert!(session.has(NEW, "send.text") && session.has(NEW, "chat.leave"));
    assert!(!session.host.notified.lock().unwrap().contains(&"$before:test".to_string()));
    assert!(links(&session.host).gaps().is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_leaves_and_removes_it() {
    let session = Session::ready(Script::default()).await;
    session.told(invitation(true, &[]));
    session.shown(NEW, "the invitation", |_| true).await;
    session.backend.join_chat(NEW, false).await.unwrap();
    assert!(session.chat(NEW).is_none());
    assert_eq!(session.requests(&format!("{NEW}/leave")).len(), 1);
    session.told(gone(NEW, "@me:test", "leave"));
    session.settled().await;
    assert!(session.chat(NEW).is_none());

    // One that is withdrawn is not one the account was removed from.
    session.told(invitation(true, &[]));
    session.shown(NEW, "the second invitation", |_| true).await;
    session.told(gone(NEW, EVA, "leave"));
    session.vanished(NEW).await;
    // Neither deleting nor leaving it is anything else than declining.
    for delete in [true, false] {
        session.told(invitation(true, &[]));
        session.shown(NEW, "another invitation", |_| true).await;
        let answered = if delete {
            session.backend.delete_chat(NEW).await
        } else {
            session.backend.leave_chat(NEW, false).await
        };
        answered.unwrap();
        assert!(session.chat(NEW).is_none());
        session.told(gone(NEW, "@me:test", "leave"));
        session.settled().await;
    }
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_is_announced_once() {
    let session = Session::ready(Script::default()).await;
    session.told(invitation(true, &[]));
    let announced = || session.host.notified.lock().unwrap().iter().filter(|id| *id == LINE).count();
    wait_for("the announcement", || announced() == 1).await;
    let ts = stored(&session.host, LINE).unwrap().ts;
    session.told(invitation(true, &[]));
    session.settled().await;
    let backend = restart(&session.host, session.backend.clone()).await;
    wait_for("the restored session", || session.host.states.lock().unwrap().contains(&AccountState::Online)).await;
    session.settled().await;
    assert_eq!((announced(), session.chat(NEW).unwrap().unread), (1, 1));
    assert_eq!(stored(&session.host, LINE).unwrap().ts, ts);
    backend.disconnect().await;
}

/// A chat of a Beeper account that its owner has not accepted yet.
fn request(features: Value) -> Script {
    let mut bridge = bridge_event("m.bridge", BRIDGE, "instagram");
    bridge["content"]["com.beeper.room_type"] = json!("dm");
    bridge["content"]["channel"] = json!({"id": "1", "com.beeper.message_request": true});
    let mut said = state("com.beeper.room_features", "", features);
    said["sender"] = json!(BRIDGE);
    let ana = "@instagram_1:beeper.local";
    let mut room = room_with(&[(ana, "Ana"), (BRIDGE, "Instagram bridge bot")], &[bridge, said]);
    room["timeline"]["events"] = json!([message("$hers:test", ana, 5000, "hello")]);
    Script { beeper: true, more_rooms: vec![(CHAT, room)], ..Default::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridged_request_is_accepted_with_the_button() {
    let button = json!({"delete_chat": true, "message_request": {"accept_with_message": 1, "accept_with_button": 2}});
    let session = Session::ready(request(button)).await;
    session.shown(CHAT, "the request", |chat| why(chat) == Some(("request", Some("accept")))).await;
    let answer = session.bridge_answers(CHAT, "com.beeper.accept_message_request", json!({"status": "SUCCESS"}));
    let (accepted, ()) = tokio::join!(session.backend.join_chat(CHAT, true), answer);
    assert_eq!(accepted.unwrap(), CHAT);
    // Open once the bridge says so.
    assert!(session.chat(CHAT).unwrap().closed.is_some());
    let mut bridge = bridge_event("m.bridge", BRIDGE, "instagram");
    bridge["content"]["com.beeper.room_type"] = json!("dm");
    session.update(CHAT, json!([bridge]));
    session.shown(CHAT, "the open chat", |chat| chat.closed.is_none()).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_request_is_deleted_through_the_bridge() {
    let button = json!({"delete_chat": true, "message_request": {"accept_with_button": 2}});
    let session = Session::ready(request(button)).await;
    session.shown(CHAT, "the request", |chat| chat.closed.is_some()).await;
    let answer = session.bridge_answers(CHAT, "com.beeper.delete_chat", json!({"status": "SUCCESS"}));
    let (declined, ()) = tokio::join!(session.backend.join_chat(CHAT, false), answer);
    declined.unwrap();
    let sent = session.bodies("/send/com.beeper.delete_chat/");
    assert_eq!(sent, [json!({"delete_for_everyone": false, "from_message_request": true})]);
    assert!(session.chat(CHAT).is_none());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_accepted_by_writing_stays_open() {
    let session = Session::ready(request(json!({"message_request": {"accept_with_message": 2}}))).await;
    session.shown(CHAT, "the chat", |chat| chat.network.is_some()).await;
    assert_eq!(session.chat(CHAT).unwrap().closed, None);
    session.backend.join_chat(CHAT, true).await.unwrap();
    assert!(session.requests("/send/").is_empty());
    session.text(CHAT, "hi", "local-1").await.unwrap();
    session.backend.disconnect().await;
}

fn knocking() -> Value {
    let own = member("@me:test", "@me:test", json!({"membership": "knock", "displayname": "Me"}));
    waiting("knock", own, &[state("m.room.name", "", json!({"name": "Club"}))])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_knock_waits_and_then_opens() {
    let session = Session::ready(Script::default()).await;
    session.told(knocking());
    let line = "knock:!new:test";
    wait_for("the line", || stored(&session.host, line).is_some()).await;
    let chat = session.chat(NEW).unwrap();
    assert_eq!((chat.name.as_str(), chat.membership), ("Club", Membership::Requested));
    assert_eq!((why(&chat), chat.caps.clone()), (Some(("not_member", None)), Some(Vec::new())));
    let Content::Service(said) = stored(&session.host, line).unwrap().content else { panic!("no line") };
    assert_eq!((said.kind.as_str(), said.text.as_str()), ("other", "You asked to join"));

    let mut room = room_with(&[(EVA, "Eva"), ("@bob:test", "Bob")], &[]);
    room["timeline"]["events"] = json!([message("$welcome:test", EVA, 7000, "welcome")]);
    session.told(json!({"join": {NEW: room}}));
    session.shown(NEW, "the open room", |chat| chat.membership == Membership::Member && chat.closed.is_none()).await;
    assert!(stored(&session.host, line).is_none() && session.has(NEW, "send.text"));
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_a_knock_back_removes_the_chat() {
    let session = Session::ready(Script::default()).await;
    for answer in [true, false] {
        session.told(knocking());
        session.shown(NEW, "the request", |chat| chat.membership == Membership::Requested).await;
        let taken = if answer {
            session.backend.join_chat(NEW, false).await.map(drop)
        } else {
            session.backend.leave_chat(NEW, false).await
        };
        taken.unwrap();
        assert!(session.chat(NEW).is_none());
        session.told(gone(NEW, "@me:test", "leave"));
        session.settled().await;
        assert!(session.chat(NEW).is_none());
    }
    assert_eq!(session.requests(&format!("{NEW}/leave")).len(), 2);
    session.backend.disconnect().await;
}

const GROUP: &str = "!group:test";

fn group() -> Script {
    let named = state("m.room.name", "", json!({"name": "Trip"}));
    let mut room = room_with(&[("@ana:test", "Ana"), (EVA, "Eva")], &[named]);
    room["timeline"]["events"] = json!([message("$said:test", "@ana:test", 5000, "said")]);
    Script { more_rooms: vec![(GROUP, room)], ..Default::default() }
}

#[tokio::test(flavor = "multi_thread")]
async fn being_removed_keeps_the_history() {
    for (membership, expected) in [("leave", Membership::Removed), ("ban", Membership::Banned)] {
        let session = Session::ready(group()).await;
        let mut rooms = gone(GROUP, EVA, membership);
        let own = &mut rooms["leave"][GROUP]["timeline"]["events"][0];
        own["unsigned"] = json!({"prev_content": {"membership": "join", "displayname": "Me"}});
        let id = own["event_id"].as_str().unwrap().to_string();
        session.told(rooms);
        session.shown(GROUP, "the end", |chat| chat.membership == expected).await;
        let chat = session.chat(GROUP).unwrap();
        assert_eq!((chat.name.as_str(), why(&chat)), ("Trip", Some(("not_member", None))));
        assert!(session.has(GROUP, "chat.delete") && !session.has(GROUP, "send.text"));
        assert!(stored(&session.host, "$said:test").is_some());
        let Content::Service(line) = stored(&session.host, &id).unwrap().content else { panic!("no line") };
        assert_eq!((line.kind.as_str(), line.actor_name.as_deref()), ("removed", Some("Eva")));
        assert_eq!(line.targets, ["Me"]);
        // It stays like that when everything is looked at again.
        let backend = restart(&session.host, session.backend.clone()).await;
        wait_for("the restored session", || session.host.states.lock().unwrap().contains(&AccountState::Online)).await;
        session.settled().await;
        assert_eq!(session.chat(GROUP).unwrap().membership, expected);

        // Invited again and declining, it is as before.
        let mut rooms = invitation(false, &[]);
        rooms["invite"][GROUP] = rooms["invite"][NEW].take();
        rooms["invite"].as_object_mut().unwrap().remove(NEW);
        session.told(rooms);
        session.shown(GROUP, "the invitation", |chat| chat.membership == Membership::Invited).await;
        backend.join_chat(GROUP, false).await.unwrap();
        assert_eq!(session.chat(GROUP).unwrap().membership, expected);
        backend.delete_chat(GROUP).await.unwrap();
        assert!(session.chat(GROUP).is_none());
        backend.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_keeps_the_messages() {
    let session = Session::ready(group()).await;
    session.backend.leave_chat(GROUP, false).await.unwrap();
    let left = |chat: &Chat| chat.membership == Membership::Left && why(chat) == Some(("not_member", None));
    assert!(left(&session.chat(GROUP).unwrap()));
    assert_eq!(session.requests(&format!("{GROUP}/leave")).len(), 1);
    session.told(gone(GROUP, "@me:test", "leave"));
    session.settled().await;
    assert!(left(&session.chat(GROUP).unwrap()) && stored(&session.host, "$said:test").is_some());
    assert_eq!(links(&session.host).note("leaving:!group:test"), None);
    // Left on another device, it goes as before.
    session.told(gone("!room:test", "@me:test", "leave"));
    session.vanished(ROOM).await;
    session.backend.disconnect().await;
}

/// Back in a chat that was kept, what was said meanwhile is not left out.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_missed_outside_is_fetched() {
    // Accepted here, or on another device.
    for here in [true, false] {
        let mut script = Script { hole: 60, ..group() };
        script.more_rooms[0].1["timeline"]["events"][0]["origin_server_ts"] = json!(3500);
        let session = Session::ready(script).await;
        session.backend.leave_chat(GROUP, false).await.unwrap();
        session.told(gone(GROUP, "@me:test", "leave"));
        session.settled().await;

        // The invitation has the time of today, which is no message's.
        let mut rooms = invitation(false, &[]);
        rooms["invite"] = json!({GROUP: rooms["invite"][NEW].take()});
        session.told(rooms);
        session.shown(GROUP, "the invitation", |chat| chat.membership == Membership::Invited).await;
        session.script.pages.lock().unwrap().clear();
        if here {
            session.backend.join_chat(GROUP, true).await.unwrap();
        }
        let named = state("m.room.name", "", json!({"name": "Trip"}));
        let mut room = room_with(&[("@ana:test", "Ana"), (EVA, "Eva")], &[named]);
        room["timeline"] = json!({"limited": true, "prev_batch": "g0",
            "events": [message("$back:test", "@ana:test", 9000, "back")]});
        session.told(json!({"join": {GROUP: room}}));
        wait_for("the oldest message of the hole", || stored(&session.host, "$h0:test").is_some()).await;
        wait_for("the end of the hole", || links(&session.host).gaps().is_empty()).await;
        assert!((0..60).all(|i| stored(&session.host, &format!("$h{i}:test")).is_some()));
        assert_eq!(*session.script.pages.lock().unwrap(), ["g0", "g1"]);
        assert_eq!(session.chat(GROUP).unwrap().membership, Membership::Member);
        assert_eq!(links(&session.host).note("outside:!group:test"), None);
        assert_eq!(*session.host.notified.lock().unwrap(), ["$new:test", "invite:!group:test"]);
        session.backend.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn leaving_and_deleting_forgets_the_room() {
    let session = Session::ready(group()).await;
    session.backend.leave_chat(GROUP, true).await.unwrap();
    assert!(session.chat(GROUP).is_none());
    assert_eq!(["leave", "forget"].map(|verb| session.requests(&format!("{GROUP}/{verb}")).len()), [1, 1]);
    session.told(gone(GROUP, "@me:test", "leave"));
    session.settled().await;
    assert!(session.chat(GROUP).is_none() && links(&session.host).note("leaving:!group:test").is_none());
    // One the program knows nothing of only goes from the list.
    session.backend.delete_chat("!unknown:test").await.unwrap();
    session.backend.disconnect().await;
}

/// A bridged chat whose bridge deletes chats, and more if it is said.
fn deletable(more: Value) -> Script {
    let mut features = json!({"delete_chat": true, "delete_max_age": 60});
    more.as_object().unwrap().iter().for_each(|(key, value)| features[key] = value.clone());
    let mut said = state("com.beeper.room_features", "", features);
    said["sender"] = json!(BRIDGE);
    beeper_script(&[said])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridged_chat_is_deleted_through_the_bridge() {
    let session = Session::ready(deletable(json!({}))).await;
    let answer = async {
        session.bridge_answers(CHAT, "com.beeper.delete_chat", json!({"status": "SUCCESS"})).await;
        // The bridge takes the account out of the room.
        session.settled().await;
        let mut left = gone(CHAT, BRIDGE, "leave");
        left["leave"][CHAT]["timeline"]["events"][0]["state_key"] = json!(MINE);
        session.told(left);
    };
    let (deleted, ()) = tokio::join!(session.backend.delete_chat(CHAT), answer);
    deleted.unwrap();
    assert_eq!(session.bodies("/send/com.beeper.delete_chat/"), [json!({"delete_for_everyone": false})]);
    session.settled().await;
    assert!(session.chat(CHAT).is_none());
    session.backend.disconnect().await;
}

/// The account is out of the room as soon as the bridge is done, which may be
/// before its answer is seen, or all that is.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_is_gone_is_a_yes() {
    let taken_away = |status: Option<Value>| {
        let mut left = gone(CHAT, BRIDGE, "leave");
        let events = left["leave"][CHAT]["timeline"]["events"].as_array_mut().unwrap();
        events[0]["state_key"] = json!(MINE);
        if let Some(content) = status {
            let mut status = bridge_status("$status:test", "$sent:test", content);
            status["sender"] = json!(BRIDGE);
            events.insert(0, status);
        }
        left
    };
    let success = json!({"status": "SUCCESS"});
    let no = json!({"status": "FAIL_PERMANENT", "reason": "com.beeper.unsupported_event"});
    let said = [(false, Some(&success)), (true, Some(&success)), (false, None), (true, None), (true, Some(&no))];
    for (all, status) in said {
        let session = Session::ready(deletable(json!({"delete_chat_for_everyone": true}))).await;
        let answer = async {
            wait_for("the request", || !session.requests("/send/com.beeper.delete_chat/").is_empty()).await;
            session.told(taken_away(status.cloned()));
        };
        let delete = async {
            if all {
                session.backend.delete_chat_for_everyone(CHAT).await
            } else {
                session.backend.delete_chat(CHAT).await
            }
        };
        let (deleted, ()) = tokio::join!(delete, answer);
        if status == Some(&no) {
            // It is gone from here, and was not deleted for the others.
            assert_eq!(refused(deleted), "The network did not delete this chat for everyone");
        } else {
            deleted.unwrap();
        }
        assert!(session.chat(CHAT).is_none() && session.requests("/leave").is_empty());
        assert_eq!(links(&session.host).note("leaving:!chat:beeper.local"), None);
        session.backend.disconnect().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_permission_it_leaves() {
    // Neither may the account send there, nor would the bridge know what it is.
    let forbidden = (403, json!({"errcode": "M_FORBIDDEN", "error": "no"}));
    let session = Session::ready(deletable(json!({}))).await;
    *session.script.refusal.lock().unwrap() = Some(forbidden);
    session.backend.delete_chat(CHAT).await.unwrap();
    assert_eq!(session.requests(&format!("{CHAT}/leave")).len(), 1);
    assert!(session.chat(CHAT).is_none());
    session.backend.disconnect().await;

    let session = Session::ready(deletable(json!({}))).await;
    let unknown = json!({"status": "FAIL_PERMANENT", "reason": "com.beeper.unsupported_event"});
    let answer = session.bridge_answers(CHAT, "com.beeper.delete_chat", unknown);
    let (deleted, ()) = tokio::join!(session.backend.delete_chat(CHAT), answer);
    deleted.unwrap();
    assert_eq!(session.requests(&format!("{CHAT}/leave")).len(), 1);
    assert!(session.chat(CHAT).is_none());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_for_everyone_never_falls_back() {
    let sentence = "The network did not delete this chat for everyone";
    let session = Session::ready(deletable(json!({}))).await;
    // The bridge does not offer it.
    assert!(!session.has(CHAT, "chat.delete_all"));
    assert_eq!(refused(session.backend.delete_chat_for_everyone(CHAT).await), sentence);
    assert!(session.requests("/send/").is_empty());
    session.backend.disconnect().await;

    let session = Session::ready(deletable(json!({"delete_chat_for_everyone": true}))).await;
    assert!(session.has(CHAT, "chat.delete_all"));
    let no = json!({"status": "FAIL_PERMANENT", "reason": "com.beeper.unsupported_event", "message": "secret words"});
    let answer = session.bridge_answers(CHAT, "com.beeper.delete_chat", no);
    let (deleted, ()) = tokio::join!(session.backend.delete_chat_for_everyone(CHAT), answer);
    assert_eq!(refused(deleted), sentence);
    assert_eq!(session.bodies("/send/com.beeper.delete_chat/"), [json!({"delete_for_everyone": true})]);
    assert!(session.requests("/leave").is_empty() && session.chat(CHAT).is_some());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_bridge_is_reported() {
    let session = Session::ready(deletable(json!({}))).await;
    let sentence = "The network did not answer in time";
    assert_eq!(refused(session.backend.delete_chat(CHAT).await), sentence);
    assert!(session.requests("/leave").is_empty() && session.chat(CHAT).is_some());
    assert_eq!(links(&session.host).note("leaving:!chat:beeper.local"), None);

    // One that says that it is at it gets more time.
    session.script.log.lock().unwrap().clear();
    let answer = async {
        session.bridge_answers(CHAT, "com.beeper.delete_chat", json!({"status": "PENDING"})).await;
        tokio::time::sleep(Duration::from_millis(1700)).await;
        session.bridge_answers(CHAT, "com.beeper.delete_chat", json!({"status": "SUCCESS"})).await;
    };
    let (deleted, ()) = tokio::join!(session.backend.delete_chat(CHAT), answer);
    deleted.unwrap();
    assert!(session.chat(CHAT).is_none());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_bridged_person_asks_the_bridge() {
    let session = Session::ready(deletable(json!({"block_user": true, "no_unblock": true}))).await;
    assert!(session.has(CHAT, "chat.block"));
    let answer = session.bridge_answers(CHAT, "com.beeper.block_user", json!({"status": "SUCCESS"}));
    let (blocked, ()) = tokio::join!(session.backend.set_blocked(ANA, true), answer);
    blocked.unwrap();
    assert_eq!(session.bodies("/send/com.beeper.block_user/"), [json!({"block": true})]);
    let chat = session.chat(CHAT).unwrap();
    assert_eq!((chat.blocked, why(&chat)), (true, Some(("blocked", None))));
    let sentence = "This network does not allow unblocking from here";
    assert_eq!(refused(session.backend.set_blocked(CHAT, false).await), sentence);
    // Somebody of a bridge without a chat is not put into the list of Matrix.
    let other = session.backend.set_blocked("@whatsapp_521:beeper.local", true).await;
    assert_eq!(refused(other), "The network refused it");
    assert!(session.requests("/account_data/m.ignored_user_list").is_empty());
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_a_matrix_user_keeps_the_rest_of_the_list() {
    let ignored = |users: &[&str]| {
        let users: serde_json::Map<String, Value> = users.iter().map(|user| (user.to_string(), json!({}))).collect();
        json!({"ignored_users": users})
    };
    let mut script = Script { more_rooms: vec![(NEW, room_with(&[(EVA, "Eva")], &[]))], ..Default::default() };
    script.account_data.get_mut().unwrap().insert("m.ignored_user_list".into(), ignored(&["@bad:test"]));
    let session = Session::ready(script).await;
    assert!(session.has(NEW, "chat.block"));
    session.backend.set_blocked(EVA, true).await.unwrap();
    assert_eq!(session.bodies("/m.ignored_user_list"), [ignored(&["@bad:test", EVA])]);
    let blocked = |chat: &Chat| chat.blocked && why(chat) == Some(("blocked", Some("unblock")));
    session.shown(NEW, "the blocked chat", blocked).await;
    // The chat with them stands for them.
    session.backend.set_blocked(NEW, false).await.unwrap();
    assert_eq!(session.bodies("/m.ignored_user_list")[1], ignored(&["@bad:test"]));
    session.shown(NEW, "the open chat", |chat| !chat.blocked && chat.closed.is_none()).await;
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn report_goes_message_by_message() {
    let session = Session::ready(group()).await;
    let ids = ["$said:test", "$other:test"].map(String::from);
    let done = session.backend.report(GROUP, &ids, None, Some(" spam ")).await.unwrap();
    assert!(done.done);
    let asked = |what: &str| session.requests(what).into_iter().map(|(_, path, body)| (path, body)).collect::<Vec<_>>();
    let to = |id: &str| (format!("/_matrix/client/v3/rooms/{GROUP}/report/{id}"), json!({"reason": "spam"}));
    assert_eq!(asked("/report/"), ids.each_ref().map(|id| to(id)));
    // Without messages it is about the room.
    assert!(session.backend.report(GROUP, &[], None, None).await.unwrap().done);
    let last = asked("/report").pop().unwrap();
    assert!(last.0.ends_with(&format!("/rooms/{GROUP}/report")), "{last:?}");
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_takes_a_report_with_a_block() {
    let session = Session::ready(deletable(json!({"block_user": true, "report_spam": true}))).await;
    assert!(session.has(CHAT, "chat.report"));
    let step = session.backend.report(CHAT, &[], None, None).await.unwrap();
    let options = [("report", "Report"), ("block", "Report and block")].map(|(id, text)| (id.into(), text.into()));
    assert_eq!((step.done, step.options), (false, options.to_vec()));
    assert!(session.requests("/send/").is_empty());
    let sent = [("report", json!({"report_spam": true})), ("block", json!({"report_spam": true, "block": true}))];
    for (option, body) in sent {
        session.script.log.lock().unwrap().clear();
        let answer = session.bridge_answers(CHAT, "com.beeper.block_user", json!({"status": "SUCCESS"}));
        let (step, ()) = tokio::join!(session.backend.report(CHAT, &[], Some(option), None), answer);
        assert!(step.unwrap().done);
        assert_eq!(session.bodies("/send/com.beeper.block_user/"), [body]);
        assert_eq!(session.chat(CHAT).unwrap().blocked, option == "block");
    }
    session.backend.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_server_without_reports_says_so() {
    let unknown = (404, json!({"errcode": "M_UNRECOGNIZED", "error": "no"}));
    let session = Session::ready(Script { unreported: Some(unknown), ..group() }).await;
    let sentence = "This server does not take reports";
    let messages = ["$said:test".to_string()];
    assert_eq!(refused(session.backend.report(GROUP, &messages, None, None).await), sentence);
    assert_eq!(refused(session.backend.report(GROUP, &[], None, None).await), sentence);
    session.backend.disconnect().await;
}
