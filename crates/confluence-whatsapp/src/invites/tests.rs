//! Adding, inviting, making groups and joining them.

use std::collections::HashMap;

use confluence_core::backend::{Backend, Host};
use whatsapp_rust::NodeBuilder;
use whatsapp_rust::test_support::CallFixture;

use super::*;
use crate::backend::Whatsapp;
use crate::backend::tests::{attr, sent};
use crate::groups::tests::{changed, meet, requests, wants};
use crate::manage::tests::{EVA, LUIS, ME_PN, account, in_group, later, refusal, result, why};
use crate::store::Entry;
use crate::tests::{ANA, ANA_LID, Daemon, GROUP, Scratch, bench, protocol};

fn answer(jid: &str, error: Option<&str>, request: Option<&str>) -> ParticipantChangeResponse {
    let mut p = NodeBuilder::new("participant").attr("jid", jid.to_string());
    if let Some(error) = error {
        p = p.attr("error", error.to_string());
    }
    if let Some(code) = request {
        let request = NodeBuilder::new("add_request").attr("code", code.to_string()).attr("expiration", "4000000000");
        p = p.children([request.build()]);
    }
    ParticipantChangeResponse::try_from_node(&p.build()).unwrap()
}

fn asked(users: &[&str]) -> Vec<(String, Jid)> {
    users.iter().map(|user| (user.to_string(), user.parse().unwrap())).collect()
}

fn users(of: &[Contact]) -> Vec<&str> {
    of.iter().map(|c| c.id.as_str()).collect()
}

// Adding

#[tokio::test]
async fn privacy_refusal_becomes_an_invitation() {
    let b = bench();
    meet(&b.shared);
    let more = asked(&[EVA, "34600555444@s.whatsapp.net", LUIS]);
    let said = [
        answer(EVA, Some("403"), Some("CODE1234")),
        answer("34600555444@s.whatsapp.net", None, None),
        // One who is in it is no news.
        answer(LUIS, Some("409"), None),
    ];
    let result = b.shared.added_apply(GROUP, &more, &said);
    assert_eq!((users(&result.invite), result.refused.len()), (vec![EVA], 0));
    let open = b.shared.store.invitations(GROUP, now_ms()).unwrap();
    assert_eq!(open, [Invitation { user: EVA.into(), code: "CODE1234".into(), expires: 4_000_000_000_000 }]);
    let is_in = |user: &str| b.shared.store.member(GROUP, user).unwrap().is_some();
    assert!(is_in("34600555444@s.whatsapp.net") && !is_in(EVA));
    assert_eq!(b.shared.facts(GROUP).size, Some(4));
    // Whoever comes in needs no invitation any more.
    b.shared.added_apply(GROUP, &more[..1], &[answer(EVA, None, None)]);
    assert!(b.shared.store.invitations(GROUP, now_ms()).unwrap().is_empty());
}

#[tokio::test]
async fn every_code_has_a_sentence() {
    let b = bench();
    meet(&b.shared);
    let sentences = [
        ("401", texts::NOT_ADDED),
        ("402", texts::WAS_REMOVED),
        ("403", texts::ADDS_REFUSED),
        ("404", texts::GROUP_OVER),
        ("408", texts::LEFT_RECENTLY),
        ("417", texts::NOT_TO_COMMUNITY),
        ("419", texts::GROUP_FULL),
        ("421", texts::TO_APPROVE),
        ("429", texts::TRY_LATER),
        ("500", texts::GROUP_FULL),
        ("599", texts::NOT_ADDED),
        ("what", texts::NOT_ADDED),
    ];
    for (code, sentence) in sentences {
        let result = b.shared.added_apply(GROUP, &asked(&[EVA]), &[answer(EVA, Some(code), None)]);
        assert_eq!((result.refused, result.invite.len()), (vec![(EVA.to_string(), sentence.to_string())], 0), "{code}");
    }
    let mut twice = answer(EVA, Some("421"), None);
    twice.status = Some("304".into());
    let result = b.shared.added_apply(GROUP, &asked(&[EVA]), &[twice]);
    assert_eq!(result.refused, [(EVA.to_string(), texts::ASKED_ALREADY.to_string())]);
    assert_eq!(b.shared.facts(GROUP).size, Some(3));
}

fn invited(shared: &Shared, user: &str, code: &str, expires: Timestamp) {
    let invitation = Invitation { user: user.into(), code: code.into(), expires };
    shared.store.set_invitation(GROUP, &invitation).unwrap();
}

/// What the tests wait between two invitations.
const SOON: Duration = Duration::from_millis(40);

/// Hands messages in as if they were sent, one of them badly.
async fn invite(
    shared: &Shared,
    users: &[&str],
    fails: Option<(&str, &'static str)>,
) -> (Vec<(String, GroupInviteMessage)>, Vec<(String, String)>) {
    let sent = Mutex::new(Vec::new());
    let users: Vec<String> = users.iter().map(|user| user.to_string()).collect();
    let send = |user: String, message: wa::Message| {
        let sent = &sent;
        async move {
            if let Some((_, code)) = fails.filter(|(whom, _)| *whom == user) {
                return Err(SendFailed::from(Failure::new(code, texts::RESTRICTED)).into());
            }
            let invite = message.group_invite_message.as_option().unwrap().clone();
            lock(sent).push((user, invite));
            Ok(())
        }
    };
    let result = shared.invite_people(GROUP, &users, SOON, send).await.unwrap();
    (sent.into_inner().unwrap(), result.refused)
}

#[tokio::test]
async fn an_invitation_uses_the_stored_code() {
    let b = bench();
    meet(&b.shared);
    invited(&b.shared, EVA, "CODE1234", 4_000_000_000_000);
    // One that is over is worth nothing.
    invited(&b.shared, LUIS, "OLD", 1000);
    let (sent, refused) = invite(&b.shared, &[EVA, LUIS], None).await;
    assert_eq!(refused, [(LUIS.to_string(), texts::INVITATION_OVER.to_string())]);
    let [(user, message)] = &sent[..] else { panic!("one was sent") };
    assert_eq!((user.as_str(), message.group_jid.as_deref()), (EVA, Some(GROUP)));
    assert_eq!((message.invite_code.as_deref(), message.invite_expiration), (Some("CODE1234"), Some(4_000_000_000)));
    assert_eq!((message.group_name.as_deref(), message.caption.as_deref()), (Some("Trip"), None));
}

#[tokio::test]
async fn invitations_keep_their_pace() {
    let b = bench();
    meet(&b.shared);
    let people = [EVA, LUIS, ANA];
    for user in people {
        invited(&b.shared, user, "CODE1234", 4_000_000_000_000);
    }
    let start = std::time::Instant::now();
    let (sent, refused) = invite(&b.shared, &people, None).await;
    assert_eq!((sent.len(), refused.len()), (3, 0));
    assert!(start.elapsed() >= 2 * SOON && PACE == Duration::from_secs(2));
}

#[tokio::test]
async fn a_rate_error_stops_the_rest() {
    let b = bench();
    meet(&b.shared);
    let people = [EVA, LUIS, ANA];
    for user in people {
        invited(&b.shared, user, "CODE1234", 4_000_000_000_000);
    }
    for code in [fail::RATE, fail::ACCOUNT] {
        let (sent, refused) = invite(&b.shared, &people, Some((LUIS, code))).await;
        let later = |user: &str| (user.to_string(), texts::TRY_LATER.to_string());
        assert_eq!((sent.len(), refused), (1, vec![later(LUIS), later(ANA)]));
    }
    // One person who cannot be written to does not hold the others back.
    let (sent, refused) = invite(&b.shared, &people, Some((LUIS, fail::BLOCKED))).await;
    assert_eq!((sent.len(), refused), (2, vec![(LUIS.to_string(), texts::RESTRICTED.to_string())]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_invitation_loses_its_code() {
    let (_dir, _, wa, fixture) =
        account("uninvite", |iq| wants(iq, "revoke").map(|_| changed("revoke", &[(EVA, None), (LUIS, Some("429"))])))
            .await;
    let shared = wa.shared();
    meet(shared);
    invited(shared, EVA, "CODE1234", 4_000_000_000_000);
    invited(shared, LUIS, "CODE1234", 4_000_000_000_000);
    let users = vec![EVA.to_string(), LUIS.to_string()];
    let result = shared.administer(GROUP, &AdminAction::Uninvite { users }).await.unwrap();
    assert_eq!(result.refused, [(LUIS.to_string(), texts::TRY_LATER.to_string())]);
    let open = shared.store.invitations(GROUP, now_ms()).unwrap();
    assert_eq!(open.into_iter().map(|i| i.user).collect::<Vec<_>>(), [LUIS]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn history_is_plain_text_only() {
    let b = bench();
    meet(&b.shared);
    let mut n = 1;
    let mut say = |id: &str, message: &wa::Message| {
        n += 1;
        later(&b.shared, id, GROUP, ANA, n, message);
    };
    say("T1", &wa::Message::text("first"));
    let mut picture = wa::message::ImageMessage::default();
    picture.media_key = Some(vec![1; 32]);
    let mut file = wa::Message::default();
    file.image_message = MessageField::some(picture);
    say("P1", &file);
    let mut passes = wa::ContextInfo::default();
    passes.expiration = Some(86400);
    say("E1", &wa::Message::text_with_context("not for long", passes));
    say("T2", &wa::Message::text("second"));
    say("R1", &protocol(wa::message::protocol_message::Type::REVOKE, "T1", None));
    later(&b.shared, "M1", GROUP, ME_PN, 20, &wa::Message::text("mine"));
    let words = b.shared.last_words(GROUP).unwrap();
    let said: HashMap<String, _> = words
        .iter()
        .map(|w| {
            let key = w.key.as_option().unwrap();
            assert_eq!(key.remote_jid.as_deref(), Some(GROUP));
            (key.id.clone().unwrap(), (w.message.as_option().unwrap().text_content().unwrap(), key.from_me.unwrap()))
        })
        .collect();
    let expected = [("A1", ("hi", false)), ("T2", ("second", false)), ("M1", ("mine", true))];
    let expected: HashMap<_, _> = expected.into_iter().map(|(id, what)| (id.to_string(), what)).collect();
    assert_eq!(said, expected);
    // Where messages disappear nobody gets those from before.
    b.shared.store.set_timer(GROUP, 86400).unwrap();
    assert!(b.shared.last_words(GROUP).unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn whom_the_server_takes_is_in() {
    let (_dir, _, wa, fixture) =
        account("add", |iq| wants(iq, "add").map(|_| changed("add", &[(EVA, None), (LUIS, Some("408"))]))).await;
    let shared = wa.shared();
    meet(shared);
    let add = AdminAction::Add { users: vec![EVA.into(), LUIS.into()], history: false };
    let result = shared.administer(GROUP, &add).await.unwrap();
    assert_eq!(result.refused, [(LUIS.to_string(), texts::LEFT_RECENTLY.to_string())]);
    assert!(shared.store.member(GROUP, EVA).unwrap().is_some());
    // By their numbers, which is how people are named who are not in it yet.
    assert_eq!(requests(&fixture, "add"), [[EVA, LUIS]]);
    fixture.shutdown().await.unwrap();
}

// The link

#[tokio::test(flavor = "multi_thread")]
async fn reset_replaces_the_link() {
    let (_dir, _, wa, fixture) = account("link", |iq| {
        iq.children()?.iter().find(|n| n.tag == "invite")?;
        let code = if attr(iq, "type").as_deref() == Some("set") { "NEWCODE12345" } else { "OLDCODE12345" };
        Some(result().children([NodeBuilder::new("invite").attr("code", code).build()]))
    })
    .await;
    let shared = wa.shared();
    meet(shared);
    let link = async |reset| {
        let result = shared.administer(GROUP, &AdminAction::MainLink { reset }).await.unwrap();
        result.link.unwrap().url
    };
    assert_eq!(link(false).await, "https://chat.whatsapp.com/OLDCODE12345");
    assert_eq!(link(true).await, "https://chat.whatsapp.com/NEWCODE12345");
    assert_eq!(shared.store.group_row(GROUP).unwrap().link.as_deref(), Some("NEWCODE12345"));
    assert_eq!(shared.page(GROUP).main_link.unwrap().url, "https://chat.whatsapp.com/NEWCODE12345");
    let more = shared.administer(GROUP, &AdminAction::Links).await.unwrap_err();
    assert_eq!(why(more), texts::ONE_LINK);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_phones_reset_clears_ours() {
    use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction as Did;
    let b = bench();
    meet(&b.shared);
    b.shared.link_apply(GROUP, "https://chat.whatsapp.com/OLDCODE12345").unwrap();
    assert!(b.shared.page(GROUP).main_link.is_some());
    b.shared.on_event(&in_group("R1", ANA, Did::RevokeInvite));
    assert!(b.shared.page(GROUP).main_link.is_none());
    // The new one may be told.
    let told = Did::invite().code("NEWCODE12345".to_string()).build();
    b.shared.on_event(&in_group("R2", ANA, told));
    assert_eq!(b.shared.page(GROUP).main_link.unwrap().url, "https://chat.whatsapp.com/NEWCODE12345");
}

// A new group

const NEW: &str = "120363000000000077@g.us";

/// What a new group is told to be: Ana is in it, Eva does not let herself be
/// added.
fn made() -> NodeBuilder {
    let person = |jid: &str| NodeBuilder::new("participant").attr("jid", jid.to_string());
    let request = NodeBuilder::new("add_request").attr("code", "CODE1234").attr("expiration", "4000000000").build();
    let people = [
        person(ME_PN).attr("type", "superadmin").build(),
        person(ANA).build(),
        person(EVA).attr("error", "403").children([request]).build(),
    ];
    let group = NodeBuilder::new("group").attr("id", "120363000000000077").attr("subject", "Trip");
    result().children([group.attr("creation", "1700000000").attr("creator", ME_PN).children(people).build()])
}

/// An account whose server makes that group, and takes its picture or not.
async fn maker(name: &str, picture: bool) -> (Scratch, Arc<Daemon>, Whatsapp, Arc<CallFixture>) {
    let (dir, host, wa, fixture) = account(name, move |iq| {
        let is = |tag: &str| iq.children().is_some_and(|c| c.iter().any(|n| n.tag == tag));
        if is("create") {
            return Some(made());
        }
        if is("picture") {
            let taken = || result().children([NodeBuilder::new("picture").attr("id", "1").build()]);
            return Some(if picture { taken() } else { refusal("406") });
        }
        is("description").then(result)
    })
    .await;
    // The library asks who the people of a new group are, which this server
    // does not know, unless it was told before.
    let pairs = [(ANA_LID, ANA), ("44332211@lid", EVA)];
    for (lid, number) in pairs {
        wa.shared().learn_pair(&lid.parse().unwrap(), &number.parse().unwrap());
    }
    (dir, host, wa, fixture)
}

#[tokio::test(flavor = "multi_thread")]
async fn create_applies_the_metadata() {
    let (_dir, host, wa, fixture) = maker("create", true).await;
    let members = [ANA.to_string(), EVA.to_string(), "12121212@lid".to_string()];
    let settings = ChatSettings { approval: Some(true), disappearing: Some(86400), ..ChatSettings::default() };
    let chat = wa.new_chat("group", " Trip ", Some("Rules"), None, &members, &settings, None).await.unwrap();
    assert_eq!((chat.as_str(), host.get_chat("", NEW).unwrap().name.as_str()), (NEW, "Trip"));
    let role = |user: &str| wa.shared().store.member(NEW, user).unwrap().map(|m| m.role);
    assert_eq!((role(ME_PN), role(ANA), role(EVA)), (Some(MemberRole::Owner), Some(MemberRole::Member), None));
    // Whoever did not get in is named, and may be invited.
    let lines: Vec<ServiceLine> = crate::shared::lock(&host.messages)
        .values()
        .filter_map(|m| if let Content::Service(line) = &m.content { Some(line.clone()) } else { None })
        .collect();
    let [line] = &lines[..] else { panic!("one line, not {lines:?}") };
    assert_eq!((line.kind.as_str(), line.text.as_str()), ("other", texts::SOME_NOT_ADDED));
    let left: Vec<_> = ["12121212@lid", EVA].iter().map(|id| wa.shared().person(id)).collect();
    assert_eq!(line.targets, left);
    let open = wa.shared().store.invitations(NEW, now_ms()).unwrap();
    let [open] = &open[..] else { panic!("one invitation, not {open:?}") };
    assert_eq!((open.user.as_str(), open.code.as_str()), (EVA, "CODE1234"));
    // The one whose number nobody knows was not asked for.
    let asked = requests(&fixture, "create");
    assert_eq!((asked.len(), asked[0].len()), (1, 2));
    let request = sent(&fixture, "iq").into_iter().find(|iq| wants(iq, "create").is_some()).unwrap();
    let written = format!("{request:?}");
    assert!(written.contains("membership_approval_mode") && written.contains("86400"), "{written}");
    assert!(!crate::groups::tests::requests(&fixture, "description").is_empty());

    // Only groups are made, and only those with a name.
    assert!(wa.new_chat("channel", "News", None, None, &[], &settings, None).await.is_err());
    assert!(wa.new_chat("group", "Trip", None, None, &[], &settings, Some(GROUP)).await.is_err());
    assert_eq!(why(wa.create_group(" ", &[]).await.unwrap_err()), texts::NAME_EMPTY);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_picture_does_not_undo_the_group() {
    let (dir, host, wa, fixture) = maker("create-picture", false).await;
    let file = dir.path().join("red.png");
    image::RgbImage::from_pixel(20, 20, image::Rgb([255, 0, 0])).save(&file).unwrap();
    let settings = ChatSettings::default();
    let members = [ANA.to_string()];
    let chat = wa.new_chat("group", "Trip", None, Some(&file), &members, &settings, None).await.unwrap();
    assert!(host.get_chat("", &chat).is_some());
    let pictures = sent(&fixture, "iq").iter().filter(|iq| wants(iq, "picture").is_some()).count();
    assert_eq!(pictures, 1);
    // One that cannot be read is told before there is a group.
    let bad = dir.path().join("none.png");
    let refused = wa.new_chat("group", "Trip", None, Some(&bad), &members, &settings, None).await.unwrap_err();
    assert_eq!((why(refused).as_str(), requests(&fixture, "create").len()), (texts::FILE_MISSING, 1));
    fixture.shutdown().await.unwrap();
}

// Joining

#[test]
fn links_are_parsed() {
    let code = "AbCdEf0123456789-_xyz";
    for link in [
        format!("https://chat.whatsapp.com/{code}"),
        format!("http://chat.whatsapp.com/{code}?mode=wwt"),
        format!("chat.whatsapp.com/{code}"),
        format!("  https://chat.whatsapp.com/invite/{code}/"),
        format!("HTTPS://Chat.WhatsApp.com/{code} come in!"),
        format!("Join us: https://chat.whatsapp.com/{code}."),
        format!("whatsapp://chat/?code={code}"),
        format!("whatsapp://chat?code={code}&x=1"),
        code.to_string(),
    ] {
        assert_eq!(door(&link), Some(Door::Code(code.into())), "{link}");
    }
    for link in [
        "",
        "hello",
        "https://chat.whatsapp.com/",
        "https://example.org/AbCdEf0123456789",
        "https://example.org/chat.whatsapp.com/AbCdEf0123456789",
        "https://evilchat.whatsapp.com/AbCdEf0123456789",
        "https://wa.me/34600111222",
        "AbCdEf0123456789 and more",
    ] {
        assert_eq!(door(link), None, "{link}");
    }
    let card = card_address(ANA, "M1");
    assert_eq!(door(&card), Some(Door::Card(ANA.into(), "M1".into())));
}

/// Answers a link: with who the group is, and with whether it lets me in.
fn doorman(iq: &whatsapp_rust::wacore_binary::Node, open: bool) -> Option<NodeBuilder> {
    iq.children()?.iter().find(|n| n.tag == "invite")?;
    let tag = match (attr(iq, "type").as_deref(), open) {
        (Some("set"), false) => "membership_approval_request",
        _ => "group",
    };
    let group = NodeBuilder::new(tag).attr(if tag == "group" { "id" } else { "jid" }, "120363000000000077@g.us");
    let group = group.attr("jid", NEW).attr("subject", "Trip").attr("size", "12").attr("creation", "1700000000");
    Some(result().children([group.build()]))
}

#[tokio::test(flavor = "multi_thread")]
async fn pending_shows_requested() {
    let (_dir, host, wa, fixture) = account("pending", |iq| doorman(iq, false)).await;
    let link = "https://chat.whatsapp.com/AbCdEf0123456789";
    let before = wa.invite_preview(link).await.unwrap();
    assert_eq!((before.chat.as_str(), before.name.as_str(), before.created), (NEW, "Trip", Some(1_700_000_000_000)));
    // To look is not to join.
    assert!(host.get_chat("", NEW).is_none());
    assert_eq!(wa.join_chat(link, true).await.unwrap(), NEW);
    let chat = host.get_chat("", NEW).unwrap();
    assert_eq!((chat.name.as_str(), chat.membership), ("Trip", Membership::Requested));
    assert!(wa.join_chat(link, false).await.is_err());
    fixture.shutdown().await.unwrap();

    let (_dir, host, wa, fixture) = account("joined", |iq| doorman(iq, true)).await;
    assert_eq!(wa.join_chat(link, true).await.unwrap(), NEW);
    assert_eq!(host.get_chat("", NEW).unwrap().membership, Membership::Member);
    fixture.shutdown().await.unwrap();
}

/// A message that invites to the group.
fn card(b: &Shared, id: &str, end: i64) {
    let mut invite = GroupInviteMessage::default();
    (invite.group_jid, invite.invite_code) = (Some(NEW.into()), Some("CODE1234".into()));
    (invite.group_name, invite.invite_expiration) = (Some("Trip".into()), Some(end));
    let mut message = wa::Message::default();
    message.group_invite_message = MessageField::some(invite);
    let entry = Entry {
        chat: ANA.into(),
        id: id.into(),
        wire_chat: ANA.into(),
        sender: ANA.into(),
        ts: 1,
        proto: Some(whatsapp_rust::waproto::codec::message_to_vec(&message)),
        ..Entry::default()
    };
    b.store.add(&[entry]).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_invitation_is_refused_locally() {
    let (_dir, _, wa, fixture) = account("card", |_| None).await;
    card(wa.shared(), "OLD", 1_700_000_000);
    card(wa.shared(), "NEW", 4_000_000_000);
    for link in [card_address(ANA, "OLD"), card_address(ANA, "NONE"), "nonsense".into()] {
        assert_eq!(why(wa.join_chat(&link, true).await.unwrap_err()), texts::INVITATION_OVER, "{link}");
    }
    let about_groups = || {
        let iqs = sent(&fixture, "iq").into_iter();
        iqs.filter(|iq| attr(iq, "xmlns").as_deref() == Some("w:g2")).collect::<Vec<_>>()
    };
    assert!(about_groups().is_empty());
    let link = card_address(ANA, "NEW");
    assert_eq!(wa.invite_preview(&link).await.unwrap().name, "Trip");
    // One that holds goes out with its own code and who sent it.
    assert!(wa.join_chat(&link, true).await.is_err());
    let [asked] = &about_groups()[..] else { panic!("one request") };
    let written = format!("{asked:?}");
    assert!(written.contains("CODE1234") && written.contains("34600111222"), "{written}");
    fixture.shutdown().await.unwrap();
}
