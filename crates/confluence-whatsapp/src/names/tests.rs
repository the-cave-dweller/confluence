//! What people are called, and the address book.

use confluence_core::backend::Host;
use whatsapp_rust::NodeBuilder;
use whatsapp_rust::types::events::ContactRemoved;
use whatsapp_rust::waproto::whatsapp::sync_action_value::ContactAction;
use whatsapp_rust::wacore_binary::Node;
use whatsapp_rust::wacore_binary::node::NodeContent;

use super::*;
use crate::backend::tests::{attr, sent};
use crate::manage::tests::{LUIS, THEN, account, later, moment, patch, result, why};
use crate::shared::lock;
use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, envelope};

/// A text of somebody who goes by `name`.
fn from(b: &Bench, id: &str, chat: &str, sender: &str, name: &str) {
    let mut info = envelope(id, chat, sender, None);
    info.push_name = name.into();
    b.shared.on_message(&wa::Message::text(id), &info, None);
}

fn saved(address: &str, whole: &str, first: &str) -> Event {
    let mut did = ContactAction::default();
    (did.full_name, did.first_name) = (Some(whole.into()), Some(first.into()));
    let u = ContactUpdate::builder().jid(address.parse().unwrap()).timestamp(moment(THEN)).action(Box::new(did));
    Event::ContactUpdate(u.from_full_sync(false).build())
}

fn gone(address: &str) -> Event {
    let u = ContactRemoved::builder().jid(address.parse().unwrap()).timestamp(moment(THEN)).from_full_sync(false);
    Event::ContactRemoved(u.build())
}

#[tokio::test]
async fn a_bare_number_takes_the_name_when_it_comes() {
    let b = bench();
    from(&b, "A1", ANA, ANA, "");
    from(&b, "G1", GROUP, ANA, "");
    let names = || (b.chat(ANA).name, b.message(ANA, "A1").sender_name, b.message(GROUP, "G1").sender_name);
    let all = |name: &str| (name.to_string(), name.to_string(), name.to_string());
    assert_eq!(names(), all("+34600111222"));
    // By what they call themselves, and then by the address book.
    from(&b, "A2", ANA, ANA, "Ana");
    assert_eq!(names(), all("~Ana"));
    let notified = lock(&b.host.notified).len();
    b.shared.on_event(&saved(ANA, "Ana Ruiz", "Ana"));
    assert_eq!(names(), all("Ana Ruiz"));
    // Nobody is told of a message for that.
    assert_eq!(lock(&b.host.notified).len(), notified);
    // The same again is nothing new.
    lock(&b.host.told).clear();
    b.shared.on_event(&saved(ANA, "Ana Ruiz", "Ana"));
    assert!(lock(&b.host.told).is_empty());
}

#[tokio::test]
async fn removing_a_contact_falls_back() {
    let b = bench();
    from(&b, "A1", ANA, ANA, "Anita");
    b.shared.on_event(&saved(ANA, "Ana Ruiz", "Ana"));
    b.shared.on_event(&gone(ANA));
    assert_eq!((b.chat(ANA).name.as_str(), b.message(ANA, "A1").sender_name.as_str()), ("~Anita", "~Anita"));
    // Somebody who never said a name is a number again.
    b.shared.on_event(&saved(LUIS, "Luis", "Luis"));
    assert_eq!(b.shared.person(LUIS), "Luis");
    b.shared.on_event(&gone(LUIS));
    assert_eq!(b.shared.person(LUIS), "+34600999888");
}

fn vouched_for(name: &str, level: VerifiedLevel) -> VerifiedName {
    VerifiedName { name: Some(name.into()), serial: None, issuer: None, verified_level: Some(level), certificate: None }
}

#[tokio::test]
async fn business_name_beats_push_name() {
    let b = bench();
    let mut info = envelope("B1", LUIS, LUIS, None);
    info.push_name = "luis".into();
    info.verified_name = Some(Box::new(vouched_for("Luis Tiles", VerifiedLevel::High)));
    b.shared.on_message(&wa::Message::text("hi"), &info, None);
    let chat = b.chat(LUIS);
    assert_eq!((chat.name.as_str(), chat.verified), ("Luis Tiles", true));
    // The address book is above it.
    b.shared.on_event(&saved(LUIS, "Luis", "Luis"));
    assert_eq!(b.chat(LUIS).name, "Luis");
    b.shared.on_event(&gone(LUIS));
    // It is no business any more.
    let ended = BusinessStatusUpdate::builder().jid(LUIS.parse().unwrap()).timestamp(moment(THEN));
    let ended = ended.update_type(BusinessUpdateType::RemovedAsBusiness).product_ids(Vec::new());
    let ended = ended.collection_ids(Vec::new()).subscriptions(Vec::new()).build();
    b.shared.on_event(&Event::BusinessStatusUpdate(ended));
    let chat = b.chat(LUIS);
    assert_eq!((chat.name.as_str(), chat.verified), ("~luis", false));
}

#[tokio::test]
async fn lid_only_person_shows_no_invented_number() {
    let b = bench();
    from(&b, "H1", GROUP, ANA_LID, "");
    let name = b.message(GROUP, "H1").sender_name;
    assert!(!name.contains('+') && !name.contains("99887766"), "{name}");
    let contact = b.shared.contact(ANA_LID);
    assert_eq!((contact.name, contact.detail), (name, None));
    b.shared.learn_business(ANA_LID, None, Some("ana.r"));
    let contact = b.shared.contact(ANA_LID);
    assert_eq!((contact.name.as_str(), contact.detail.as_deref()), ("@ana.r", Some("@ana.r")));
    assert_eq!(b.message(GROUP, "H1").sender_name, "@ana.r");
    // The number is shown once it is known.
    b.shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    let contact = b.shared.contact(ANA);
    assert_eq!((contact.name.as_str(), contact.detail.as_deref()), ("@ana.r", Some("+34600111222")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_contact_renames_its_chat() {
    let (_dir, host, wa, fixture) = account("contact-saved", |_| None).await;
    later(wa.shared(), "A1", ANA, ANA, 0, &wa::Message::text("hi"));
    let edit = ContactEdit {
        user: Some(ANA.into()),
        first: " Ana".into(),
        last: Some("Ruiz ".into()),
        ..ContactEdit::default()
    };
    assert_eq!(wa.shared().save_contact(&edit).await.unwrap(), ANA);
    let shown = || (host.get_chat("", ANA).unwrap().name, host.get_message("", ANA, "A1").unwrap().sender_name);
    assert_eq!(shown(), ("Ana Ruiz".into(), "Ana Ruiz".into()));
    let names = wa.shared().store.names(ANA).unwrap();
    assert_eq!((names.first.as_deref(), names.push.as_deref()), (Some("Ana"), Some("Ana")));
    // One without a chat has one from then on.
    let edit = ContactEdit { user: Some(LUIS.into()), first: "Luis".into(), ..ContactEdit::default() };
    assert_eq!(wa.shared().save_contact(&edit).await.unwrap(), LUIS);
    assert_eq!(host.get_chat("", LUIS).unwrap().name, "Luis");
    wa.shared().remove_contact(ANA).await.unwrap();
    assert_eq!(shown(), ("~Ana".into(), "~Ana".into()));
    // Each change went out by itself.
    assert_eq!(sent(&fixture, "iq").iter().filter(|iq| patch(iq).is_some()).count(), 3);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_lid_cannot_be_saved() {
    let b = bench();
    let save = async |user: Option<&str>, first: &str| {
        let edit = ContactEdit { user: user.map(Into::into), first: first.into(), ..ContactEdit::default() };
        why(b.shared.save_contact(&edit).await.unwrap_err())
    };
    assert_eq!(save(Some(ANA_LID), "Ana").await, texts::NO_NUMBER);
    assert_eq!(save(None, "Ana").await, texts::NO_NUMBER);
    assert_eq!(save(Some(ANA), "  ").await, texts::NAME_EMPTY);
    assert_eq!(why(b.shared.remove_contact(ANA_LID).await.unwrap_err()), texts::NO_NUMBER);
    // Known by a number, the same address is somebody who can.
    b.shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    let edit = ContactEdit { user: Some(ANA_LID.into()), first: "Ana".into(), ..ContactEdit::default() };
    assert_eq!(b.shared.save_contact(&edit).await.unwrap_err().to_string(), "WhatsApp is not connected");
}

#[tokio::test]
async fn a_username_lookup_never_guesses() {
    let b = bench();
    b.shared.learn_business(ANA, None, Some("ana.r"));
    let find = async |query: &str| {
        let found = b.shared.find_people(Some(query)).await.unwrap();
        found.into_iter().map(|c| c.id).collect::<Vec<_>>()
    };
    // Only the whole name is that person.
    assert_eq!(find("@Ana.R").await, [ANA]);
    assert!(find("@ana").await.is_empty());
    let none = b.shared.username_apply("ana", &UsernameLookup::NotFound);
    assert_eq!(none, Ok(None));
    let key = b.shared.username_apply("ana", &UsernameLookup::KeyRequired { username: None });
    assert_eq!(key, Err(texts::KEY_NEEDED));
}

/// The answer to a question about people.
pub fn people(users: Vec<Node>) -> NodeBuilder {
    let list = NodeBuilder::new("list").children(users).build();
    result().children([NodeBuilder::new("usync").children([list]).build()])
}

/// Whom a question about people is about.
fn about(iq: &Node) -> Vec<Node> {
    let usync = iq.children().and_then(|c| c.iter().find(|n| n.tag == "usync"));
    let list = usync.and_then(|n| n.children()).and_then(|c| c.iter().find(|n| n.tag == "list").cloned());
    list.and_then(|list| list.children().map(<[Node]>::to_vec)).unwrap_or_default()
}

/// The number a question about somebody has.
fn number(user: &Node) -> Option<String> {
    match &user.children()?.iter().find(|n| n.tag == "contact")?.content {
        Some(NodeContent::Bytes(bytes)) => String::from_utf8(bytes.to_vec()).ok(),
        Some(NodeContent::String(text)) => Some(text.to_string()),
        _ => None,
    }
}

fn asked(fixture: &whatsapp_rust::test_support::CallFixture) -> usize {
    sent(fixture, "iq").iter().filter(|iq| about(iq).first().and_then(number).is_some()).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_number_is_one_contact() {
    let (_dir, host, wa, fixture) = account("typed", |iq| {
        // One of the two numbers is on WhatsApp.
        let there = number(about(iq).first()?)?.contains("34600999888");
        let contact = NodeBuilder::new("contact").attr("type", if there { "in" } else { "out" });
        let user = NodeBuilder::new("user").attr("jid", if there { LUIS } else { "34600555444@s.whatsapp.net" });
        Some(people(vec![user.children([contact.build()]).build()]))
    })
    .await;
    let find = async |query: &str| wa.shared().find_people(Some(query)).await.unwrap();
    let found = find("+34 600 999 888").await;
    let found: Vec<_> = found.iter().map(|c| (c.id.as_str(), c.name.as_str(), c.detail.as_deref())).collect();
    assert_eq!(found, [(LUIS, "+34600999888", Some("+34600999888"))]);
    assert!(find("34600555444").await.is_empty());
    assert_eq!(asked(&fixture), 2);
    // Neither is asked about again, and a part of a number never is.
    find("34600999888").await;
    find("34600555444").await;
    find("60099").await;
    assert_eq!(asked(&fixture), 2);

    // A chat is started by that number.
    assert!(host.get_chat("", LUIS).is_none());
    assert_eq!(wa.shared().start_chat("+34 600 999 888").await.unwrap(), LUIS);
    assert_eq!(host.get_chat("", LUIS).unwrap().name, "+34600999888");
    assert_eq!(why(wa.shared().start_chat("34600555444").await.unwrap_err()), texts::NOT_ON_WHATSAPP);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_searches_are_overtaken() {
    let (_dir, _, wa, fixture) = account("overtaken", |iq| {
        let digits: String = number(about(iq).first()?)?.chars().filter(char::is_ascii_digit).collect();
        let contact = NodeBuilder::new("contact").attr("type", "in").build();
        let user = NodeBuilder::new("user").attr("jid", format!("{digits}@s.whatsapp.net")).children([contact]);
        Some(people(vec![user.build()]))
    })
    .await;
    let shared = wa.shared();
    let find = async |query: &str| {
        let found = shared.find_people(Some(query)).await.unwrap();
        found.into_iter().map(|c| c.id).collect::<Vec<_>>()
    };
    // They all wait for the one before them.
    let before = shared.looked_up.lock().await;
    let go = async { drop(before) };
    let (chat, first, last, ()) =
        tokio::join!(shared.start_chat("+34600111333"), find("34600555444"), find("34600999888"), go);
    // Whoever starts a chat is never told that nobody has a number nobody was
    // asked about.
    assert_eq!(chat.unwrap(), "34600111333@s.whatsapp.net");
    assert_eq!((first, last), (vec![], vec![LUIS.to_string()]));
    assert_eq!(asked(&fixture), 2);
    fixture.shutdown().await.unwrap();
}

/// The public names a question about somebody has.
fn names_asked(fixture: &whatsapp_rust::test_support::CallFixture) -> Vec<String> {
    let name = |iq: &Node| attr(about(iq).first()?.children()?.iter().find(|n| n.tag == "contact")?, "username");
    sent(fixture, "iq").iter().filter_map(name).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_name_is_asked_for_once() {
    let (_dir, _, wa, fixture) = account("public-name", |iq| {
        let name = attr(about(iq).first()?.children()?.iter().find(|n| n.tag == "contact")?, "username")?;
        let contact = NodeBuilder::new("contact").attr("type", if name == "luis" { "out" } else { "in" }).build();
        let user = NodeBuilder::new("user");
        let user = if name == "eva.k" { user } else { user.attr("jid", ANA_LID) };
        Some(people(vec![user.children([contact]).build()]))
    })
    .await;
    let shared = wa.shared();
    let find = async |query: &str| {
        let found = shared.find_people(Some(query)).await;
        found.map(|found| found.into_iter().map(|c| c.id).collect::<Vec<_>>()).map_err(why)
    };
    assert_eq!(find("@ana.r").await.unwrap(), [ANA_LID]);
    assert_eq!(find("@luis").await.unwrap(), [""; 0]);
    assert_eq!(find("@eva.k").await.unwrap_err(), texts::KEY_NEEDED);
    // What was said of each holds for a while, whoever they are by then.
    shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    assert_eq!(find("@Ana.R").await.unwrap(), [ANA]);
    assert_eq!(find("@luis").await.unwrap(), [""; 0]);
    assert_eq!(find("@eva.k").await.unwrap_err(), texts::KEY_NEEDED);
    assert_eq!(names_asked(&fixture), ["ana.r", "luis", "eva.k"]);
    // Of those that are written meanwhile only the last one is looked up.
    let before = shared.looked_up.lock().await;
    let go = async { drop(before) };
    let (.., last, ()) = tokio::join!(find("@mar"), find("@mart"), find("@marta"), go);
    assert_eq!(last.unwrap(), [ANA]);
    assert_eq!(names_asked(&fixture)[3..], ["marta"]);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn people_are_found_by_name_and_number() {
    let b = bench();
    from(&b, "G1", GROUP, "34600777666@s.whatsapp.net", "Eva");
    from(&b, "A1", ANA, ANA, "ana");
    b.shared.on_event(&saved(LUIS, "Ángel Núñez", "Ángel"));
    let names = |found: Vec<Contact>| found.into_iter().map(|c| c.name).collect::<Vec<_>>();
    // Whoever only wrote in a group is no contact, but can be found.
    assert_eq!(names(b.shared.find_people(None).await.unwrap()), ["Ángel Núñez", "~ana"]);
    let find = async |query: &str| names(b.shared.find_people(Some(query)).await.unwrap());
    assert_eq!(find("angel nu").await, ["Ángel Núñez"]);
    assert_eq!(find("eva").await, ["~Eva"]);
    assert_eq!(find("600 77").await, ["~Eva"]);
    assert_eq!(find("34999").await, [""; 0]);
    let contact = b.shared.contact(ANA);
    assert_eq!((contact.chat.as_deref(), b.shared.contact(LUIS).chat), (Some(ANA), None));
}

#[test]
fn a_quota_that_is_over_refuses() {
    let mut quota = NewChatMessageCapping::default();
    quota.cycle_end_timestamp = Some(2000);
    assert!(used_up(&quota, 1_000_000).is_none());
    quota.capping_status = Some(CappingStatus::Capped);
    let why = used_up(&quota, 1_000_000).unwrap();
    assert_eq!((why.retry_at, why.sentence.as_str()), (Some(2_000_000), texts::RESTRICTED));
    assert!(used_up(&quota, 3_000_000).is_none());
}
