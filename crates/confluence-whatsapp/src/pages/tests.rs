//! What the pages of chats show.

use confluence_core::backend::Backend;
use whatsapp_rust::{NodeBuilder, ParticipantType};

use super::*;
use crate::backend::tests::{attr, sent, until};
use crate::groups::tests::{meet, metadata, one};
use crate::manage::tests::{EVA, LUIS, ME_PN, account, in_group, later, person, text};
use crate::names::tests::people;
use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, bench_in};

fn asked_about_people(fixture: &whatsapp_rust::test_support::CallFixture) -> usize {
    let asks = |iq: &&whatsapp_rust::wacore_binary::Node| {
        attr(iq, "xmlns").as_deref() == Some("usync") && format!("{iq:?}").contains("\"status\"")
    };
    sent(fixture, "iq").iter().filter(asks).count()
}

#[tokio::test]
async fn page_from_store_works_offline() {
    let dir = crate::tests::Scratch::new("page-offline");
    let b = bench_in(dir.path());
    text(&b, ANA, "A1", 0);
    b.shared.store.set_names(ANA, Some("Ana María Ruiz"), None).unwrap();
    b.shared.know(ANA, |names| {
        names.first = Some("Ana María".into());
        names.about = Some("At the sea".into());
        names.username = Some("ana.r".into());
    });
    b.shared.store.set_timer(ANA, 86400).unwrap();
    let page = b.shared.open_page(ANA);
    assert_eq!((page.name.as_str(), page.own_name.as_deref()), ("Ana María Ruiz", Some("Ana")));
    assert_eq!((page.first_name.as_deref(), page.last_name.as_deref()), (Some("Ana María"), Some("Ruiz")));
    assert_eq!((page.phone.as_deref(), page.username.as_deref()), (Some("+34600111222"), Some("ana.r")));
    assert_eq!((page.about.as_deref(), page.in_contacts), (Some("At the sea"), Some(true)));
    assert_eq!((page.settings.disappearing, page.picture), (Some(86400), None));
    // A picture that is here is shown, the large one before the small one.
    b.shared.store.avatar_checked(ANA, Some("P1"), 1).unwrap();
    for full in [false, true] {
        let file = b.shared.picture_file(ANA, "P1", full);
        std::fs::write(&file, "jpeg").unwrap();
        assert_eq!(b.shared.page(ANA).picture.as_deref(), file.to_str());
    }
    // Somebody nobody wrote to has a page as well.
    let page = b.shared.open_page(EVA);
    assert_eq!((page.name.as_str(), page.in_contacts), ("+34600777666", Some(false)));
    let details = b.shared.details(ANA).await.unwrap();
    assert_eq!((details.topic.as_deref(), details.address.as_deref()), (Some("At the sea"), Some("+34600111222")));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_updates_the_page() {
    let (_dir, host, wa, fixture) = account("page", |iq| {
        iq.children()?.iter().find(|n| n.tag == "usync")?;
        let about = NodeBuilder::new("status").string_content("At the sea").build();
        let username = NodeBuilder::new("username").string_content("ana.r").build();
        Some(people(vec![NodeBuilder::new("user").attr("jid", ANA).children([about, username]).build()]))
    })
    .await;
    later(wa.shared(), "A1", ANA, ANA, 0, &wa::Message::text("hi"));
    // What is known comes at once.
    assert_eq!(wa.chat_info(ANA).await.unwrap().about, None);
    until("the page changed", || !lock(&host.pages).is_empty()).await;
    let page = wa.chat_info(ANA).await.unwrap();
    assert_eq!(page.about.as_deref(), Some("At the sea"));
    // Looking again does not ask again, and nothing changed since.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(asked_about_people(&fixture), 1);
    let told = lock(&host.pages).len();
    wa.chat_info(ANA).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(lock(&host.pages).len(), told);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn lid_only_page() {
    let b = bench();
    b.receive("H1", GROUP, ANA_LID, None, &wa::Message::text("hi"));
    let page = b.shared.open_page(ANA_LID);
    assert_eq!((page.phone, page.username, page.name.as_str()), (None, None, "~Ana"));
    b.shared.learn_business(ANA_LID, None, Some("ana.r"));
    let page = b.shared.page(ANA_LID);
    assert_eq!((page.phone, page.username.as_deref()), (None, Some("ana.r")));
    // The page that is open is told of it.
    assert_eq!(*lock(&b.host.pages), [ANA_LID]);
    assert_eq!(b.shared.details(ANA_LID).await.unwrap().address.as_deref(), Some("@ana.r"));
}

#[tokio::test]
async fn group_page() {
    let b = bench();
    meet(&b.shared);
    let mut meta = metadata();
    (meta.description, meta.description_owner) = (Some("Rules".into()), Some(ANA.parse().unwrap()));
    (meta.creator, meta.creation_time) = (Some(ME_PN.parse().unwrap()), Some(1_700_000_000));
    b.shared.metadata_apply(&meta).unwrap();
    b.shared.tagged(GROUP, ME_PN, Some("Driver"));
    b.shared.link_apply(GROUP, "https://chat.whatsapp.com/ABCDEFGH1234").unwrap();
    let page = b.shared.open_page(GROUP);
    assert_eq!((page.name.as_str(), page.about.as_deref()), ("Trip", Some("Rules")));
    assert_eq!(page.about_by.as_deref(), Some("~Ana"));
    assert_eq!((page.created, page.created_by.as_deref()), (Some(1_700_000_000_000), Some("You")));
    assert_eq!((page.members, page.admins, page.my_role), (Some(3), Some(2), MemberRole::Owner));
    assert_eq!(page.my_tag.as_deref(), Some("Driver"));
    assert_eq!(page.main_link.unwrap().url, "https://chat.whatsapp.com/ABCDEFGH1234");
    let first: Vec<_> = page.first_members.unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(first, [ME_PN, LUIS, ANA]);
    let details = b.shared.details(GROUP).await.unwrap();
    assert_eq!((details.topic.as_deref(), details.member_count, details.members.len()), (Some("Rules"), Some(3), 3));
    assert_eq!(details.members[0].role, MemberRole::Owner);
}

#[tokio::test]
async fn a_plain_member_sees_no_link() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    let mut meta = metadata();
    meta.participants[1].participant_type = ParticipantType::Member;
    b.shared.metadata_apply(&meta).unwrap();
    b.shared.link_apply(GROUP, "https://chat.whatsapp.com/ABCDEFGH1234").unwrap();
    assert!(b.shared.page(GROUP).main_link.is_none());
    let promoted = whatsapp_rust::wacore::stanza::groups::GroupNotificationAction::promote();
    b.shared.on_event(&in_group("P1", LUIS, promoted.participants(vec![person(ME_PN)]).build()));
    assert!(b.shared.page(GROUP).main_link.is_some());
}

#[tokio::test]
async fn left_group_page_is_readable() {
    let b = bench();
    meet(&b.shared);
    let gone = whatsapp_rust::wacore::stanza::groups::GroupNotificationAction::remove();
    b.shared.on_event(&in_group("L1", ME_PN, gone.participants(vec![person(ME_PN)]).build()));
    let page = b.shared.open_page(GROUP);
    assert_eq!((page.name.as_str(), page.members), ("Trip", Some(2)));
    let first: Vec<_> = page.first_members.unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!((first, page.main_link), (vec![LUIS.to_string(), ANA.to_string()], None));
}

/// A group of mine with an admin and some more people, who are named from the
/// address book.
fn crowd(b: &Bench) {
    text(b, GROUP, "A1", 0);
    let mut meta = metadata();
    let number = |n: usize| format!("3460000000{n}@s.whatsapp.net");
    for (n, name) in ["Óscar", "olga", "Zoe", "Bea"].iter().enumerate() {
        meta.participants.push(one(&number(n), None, ParticipantType::Member));
        b.shared.store.set_names(&number(n), Some(name), None).unwrap();
    }
    b.shared.metadata_apply(&meta).unwrap();
}

fn names(page: &MemberPage) -> Vec<&str> {
    page.members.iter().map(|m| m.name.as_str()).collect()
}

#[tokio::test]
async fn order_and_paging() {
    let b = bench();
    crowd(&b);
    let page = b.shared.members(GROUP, None, MemberFilter::All, None, 3).await.unwrap();
    assert_eq!(names(&page), ["You", "+34600999888", "~Ana"]);
    assert_eq!((page.next.as_deref(), page.total), (Some("3"), Some(7)));
    let me = &page.members[0];
    assert_eq!((me.me, me.admin, me.role, me.contact), (true, true, MemberRole::Owner, false));
    let page = b.shared.members(GROUP, None, MemberFilter::All, page.next.as_deref(), 10).await.unwrap();
    assert_eq!((names(&page), page.next.as_deref()), (vec!["Bea", "olga", "Óscar", "Zoe"], None));
    // Those who may still come are last, for an admin.
    let invitation = crate::store::Invitation { user: EVA.into(), code: "CODE".into(), expires: now_ms() + 60_000 };
    b.shared.store.set_invitation(GROUP, &invitation).unwrap();
    let page = b.shared.members(GROUP, None, MemberFilter::All, Some("7"), 10).await.unwrap();
    assert_eq!((names(&page), page.members[0].role), (vec!["+34600777666"], MemberRole::Invited));
    assert!(b.shared.members(GROUP, None, MemberFilter::All, Some("x"), 10).await.is_err());
    assert!(b.shared.details(GROUP).await.unwrap().members.iter().all(|m| m.role != MemberRole::Invited));
}

#[tokio::test]
async fn search_by_number() {
    let b = bench();
    crowd(&b);
    b.shared.tagged(GROUP, ANA, Some("Treasurer"));
    let find = async |query: &str| {
        let page = b.shared.members(GROUP, Some(query), MemberFilter::All, None, 10).await.unwrap();
        page.members.into_iter().map(|m| m.name).collect::<Vec<_>>()
    };
    assert_eq!(find("600 000 002").await, ["Zoe"]);
    assert_eq!(find("999888").await, ["+34600999888"]);
    assert_eq!(find("oscar").await, ["Óscar"]);
    assert_eq!(find("treas").await, ["~Ana"]);
    assert_eq!(find("nobody").await, [""; 0]);
}

#[tokio::test]
async fn filters() {
    let b = bench();
    crowd(&b);
    let list = async |filter| b.shared.members(GROUP, None, filter, None, 50).await.unwrap();
    assert_eq!(names(&list(MemberFilter::Admins).await), ["You", "+34600999888"]);
    assert_eq!(names(&list(MemberFilter::Contacts).await), ["Bea", "olga", "Óscar", "Zoe"]);
    for filter in [MemberFilter::Banned, MemberFilter::Restricted, MemberFilter::Requested, MemberFilter::Bots] {
        let page = list(filter).await;
        assert_eq!((page.members.len(), page.total, page.next), (0, Some(0), None));
    }
}
