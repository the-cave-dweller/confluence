//! Groups, told by the network and changed from here.

use std::sync::atomic::{AtomicU32, Ordering};

use confluence_core::backend::{Host, RetryAfter, SendFailed};
use whatsapp_rust::NodeBuilder;
use whatsapp_rust::test_support::CallFixture;
use whatsapp_rust::wacore_binary::Node;
use whatsapp_rust::wacore_binary::node::NodeContent;
use whatsapp_rust::waproto::whatsapp::group_participant::Rank;

use super::*;
use crate::backend::tests::{attr, sent};
use crate::manage::tests::{EVA, LUIS, ME_PN, THEN, account, in_group, later, person, refusal, result, text, why};
use crate::shared::lock;
use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, conversation};

const LUIS_LID: &str = "77665544@lid";
const ME_LID: &str = "5555@lid";

pub fn one(address: &str, number: Option<&str>, kind: ParticipantType) -> GroupParticipant {
    let mut p = GroupParticipant::new(address.parse().unwrap());
    p.phone_number = number.map(|n| n.parse().unwrap());
    p.participant_type = kind;
    p
}

/// A group I made, with Ana and Luis, that names people by their hidden
/// addresses.
pub fn metadata() -> GroupMetadata {
    let mut meta = GroupMetadata::new(GROUP.parse().unwrap());
    meta.subject = Some("Trip".into());
    meta.addressing_mode = AddressingMode::Lid;
    meta.participants = vec![
        one(ANA_LID, Some(ANA), ParticipantType::Member),
        one(ME_LID, Some(ME_PN), ParticipantType::SuperAdmin),
        one(LUIS_LID, Some(LUIS), ParticipantType::Admin),
    ];
    meta
}

fn list(b: &Shared) -> Vec<(String, MemberRole)> {
    b.store.members(GROUP).unwrap().into_iter().map(|m| (m.user, m.role)).collect()
}

fn members(of: &[(&str, MemberRole)]) -> Vec<(String, MemberRole)> {
    let mut all: Vec<_> = of.iter().map(|(user, role)| (user.to_string(), *role)).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

fn sorted(mut of: Vec<(String, MemberRole)>) -> Vec<(String, MemberRole)> {
    of.sort_by(|a, b| a.0.cmp(&b.0));
    of
}

#[tokio::test]
async fn metadata_replaces_the_list() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    b.shared.metadata_apply(&metadata()).unwrap();
    let all = [(ANA, MemberRole::Member), (ME_PN, MemberRole::Owner), (LUIS, MemberRole::Admin)];
    assert_eq!(sorted(list(&b.shared)), members(&all));
    assert_eq!((b.chat(GROUP).name.as_str(), b.shared.facts(GROUP).size), ("Trip", Some(3)));
    // Whoever is not in the next one is gone.
    let mut next = metadata();
    next.participants.remove(0);
    b.shared.metadata_apply(&next).unwrap();
    assert_eq!(sorted(list(&b.shared)), members(&all[1..]));
    // One that does not name everybody takes nobody away.
    next.participants = vec![one(EVA, None, ParticipantType::Member)];
    next.has_missing_participant_identification = true;
    b.shared.metadata_apply(&next).unwrap();
    let more = [all[1], all[2], (EVA, MemberRole::Member)];
    assert_eq!(sorted(list(&b.shared)), members(&more));
}

#[tokio::test]
async fn notices_keep_it_current() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    b.shared.metadata_apply(&metadata()).unwrap();
    let mut n = 0;
    let mut notice = |did: Did| {
        n += 1;
        b.shared.on_event(&in_group(&format!("N{n}"), ME_PN, did));
    };
    let add = || Did::add().participants(vec![person(EVA)]).build();
    notice(add());
    let role = |user: &str| b.shared.store.member(GROUP, user).unwrap().map(|m| m.role);
    assert_eq!((role(EVA), b.shared.facts(GROUP).size), (Some(MemberRole::Member), Some(4)));
    // Told again, it is nobody new.
    notice(add());
    assert_eq!(b.shared.facts(GROUP).size, Some(4));
    notice(Did::promote().participants(vec![person(EVA)]).build());
    assert_eq!(role(EVA), Some(MemberRole::Admin));
    notice(Did::demote().participants(vec![person(LUIS_LID)]).build());
    // The group's address of Luis is learned with the list, by the worker.
    b.shared.learn_pair(&LUIS_LID.parse().unwrap(), &LUIS.parse().unwrap());
    notice(Did::demote().participants(vec![person(LUIS_LID)]).build());
    assert_eq!(role(LUIS), Some(MemberRole::Member));
    notice(Did::remove().participants(vec![person(EVA)]).build());
    assert_eq!((role(EVA), b.shared.facts(GROUP).size), (None, Some(3)));
    b.shared.on_event(&in_group("L1", ANA, Did::remove().participants(vec![person(ANA)]).build()));
    let past = b.shared.store.past_members(GROUP);
    assert_eq!(past, [(ANA.to_string(), "left".to_string()), (EVA.to_string(), "removed".to_string())]);
    notice(Did::subject().subject("Trip 2".into()).build());
    assert_eq!(b.chat(GROUP).name, "Trip 2");
}

#[tokio::test]
async fn members_teach_addresses() {
    let b = bench();
    let (jobs, learned) = async_channel::unbounded();
    let (errands, _keep) = tokio::sync::mpsc::unbounded_channel();
    let store = crate::store::SideStore::in_memory();
    let shared = Shared::new(b.host.clone(), "wa-1", store, jobs, errands);
    shared.metadata_apply(&metadata()).unwrap();
    let Ok(Job::Learned(pairs)) = learned.try_recv() else { panic!("nothing was learned") };
    assert!(pairs.contains(&(ANA_LID.to_string(), ANA.to_string())));
    assert!(pairs.contains(&(LUIS_LID.to_string(), LUIS.to_string())));
    // History tells who is in a group as well.
    let member = |address: &str, rank: Rank, label: &str| {
        let mut p = wa::GroupParticipant::default();
        (p.user_jid, p.rank) = (address.into(), Some(rank));
        let mut said = wa::MemberLabel::default();
        said.label = Some(label.into());
        p.member_label = MessageField::some(said);
        p
    };
    let mut c = conversation(GROUP, Vec::new());
    c.participant = vec![member(ANA, Rank::ADMIN, "Treasurer"), member(LUIS, Rank::REGULAR, "")];
    b.shared.on_conversation(&c, false);
    let ana = b.shared.store.member(GROUP, ANA).unwrap().unwrap();
    assert_eq!((ana.role, ana.tag.as_deref()), (MemberRole::Admin, Some("Treasurer")));
    assert_eq!(b.shared.store.member(GROUP, LUIS).unwrap().unwrap().tag, None);
}

#[tokio::test]
async fn metadata_reaches_the_store() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    let mut meta = metadata();
    (meta.description, meta.description_id) = (Some("Rules\nof the trip".into()), Some("D1".into()));
    (meta.description_owner, meta.description_time) = (Some(ANA.parse().unwrap()), Some(THEN as u64));
    (meta.creator, meta.creation_time) = (Some(ME_PN.parse().unwrap()), Some(THEN as u64 - 10));
    (meta.is_locked, meta.is_announcement, meta.no_frequently_forwarded) = (true, true, true);
    meta.member_link_mode = Some(MemberLinkMode::AllMemberLink);
    meta.has_group_history = true;
    b.shared.metadata_apply(&meta).unwrap();
    let group = b.shared.store.group_row(GROUP).unwrap();
    assert_eq!((group.description.as_deref(), group.description_id.as_deref()), (Some("Rules\nof the trip"), Some("D1")));
    assert_eq!((group.description_by.as_deref(), group.description_ts), (Some(ANA), Some(THEN * 1000)));
    assert_eq!((group.creator.as_deref(), group.created), (Some(ME_PN), Some((THEN - 10) * 1000)));
    assert_eq!((group.standing, group.role), (Some(Membership::Member), Some(MemberRole::Owner)));
    let settings = b.shared.facts(GROUP).settings;
    assert_eq!((settings.send, settings.edit_info), (Some(Who::Admins), Some(Who::Admins)));
    assert_eq!((settings.invite_link, settings.share_history), (Some(Who::Everyone), Some(Who::Admins)));
    assert_eq!((settings.forwarded_many, settings.history_for_new), (Some(false), Some(true)));
    // The same day there is no need to ask again.
    assert!(!b.shared.freshen(GROUP).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn groups_unknown_to_history_appear() {
    let known = "120363000000000005@g.us";
    let (community, dropped) = ("120363000000000006@g.us", "120363000000000007@g.us");
    let (_dir, host, wa, fixture) = account("overview", move |iq| {
        iq.children()?.iter().find(|n| n.tag == "participating")?;
        let group = |id: &str, subject: &str, size: u32| {
            let group = NodeBuilder::new("group").attr("id", id.to_string());
            group.attr("subject", subject.to_string()).attr("size", size.to_string())
        };
        let parent = group(community, "Town", 1).children([NodeBuilder::new("parent").build()]).build();
        let all = [group(GROUP, "Trip", 3).build(), group(known, "Work", 9).build(), parent, group(dropped, "Old", 2).build()];
        Some(result().children([NodeBuilder::new("groups").children(all).build()]))
    })
    .await;
    later(wa.shared(), "W1", known, ANA, 0, &wa::Message::text("hi"));
    later(wa.shared(), "O1", dropped, ANA, 0, &wa::Message::text("hi"));
    wa.shared().store.set_cleared(dropped, THEN * 1000, false).unwrap();
    host.remove_chat("", dropped);
    wa.shared().overview_apply(&fixture.client().groups().list_participating().await.unwrap());
    let name = |id: &str| host.get_chat("", id).map(|chat| chat.name);
    assert_eq!((name(GROUP).as_deref(), name(known).as_deref()), (Some("Trip"), Some("Work")));
    assert_eq!(wa.shared().facts(GROUP).size, Some(3));
    // A community is no conversation, and a chat the user deleted stays away.
    assert_eq!((name(community), name(dropped)), (None, None));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_tells_that_i_was_let_in() {
    let (_dir, _, _wa, fixture) = account("let-in", |iq| {
        iq.children()?.iter().find(|n| n.tag == "participating")?;
        let group = NodeBuilder::new("group").attr("id", GROUP).attr("subject", "Trip").attr("size", "3").build();
        Some(result().children([NodeBuilder::new("groups").children([group]).build()]))
    })
    .await;
    let list = fixture.client().groups().list_participating().await.unwrap();
    let mut b = bench();
    b.shared.store.change_group(GROUP, |group| group.standing = Some(Membership::Requested)).unwrap();
    text(&b, GROUP, "A1", 0);
    let allows = |b: &Bench| b.chat(GROUP).caps.unwrap().iter().any(|c| c == cap::SEND_TEXT);
    assert!(!allows(&b));
    let looked = |b: &mut Bench| {
        std::iter::from_fn(|| b.errands.try_recv().ok()).filter(|e| matches!(e, Errand::Group(id) if id == GROUP)).count()
    };
    looked(&mut b);
    b.shared.overview_apply(&list);
    assert_eq!(looked(&mut b), 1);
    // Nobody but the group itself says what I am in it.
    assert_eq!(b.chat(GROUP).membership, Membership::Requested);
    b.shared.metadata_apply(&metadata()).unwrap();
    assert_eq!((b.chat(GROUP).membership, allows(&b)), (Membership::Member, true));
    b.shared.overview_apply(&list);
    assert_eq!(looked(&mut b), 0);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn changed_settings_change_the_capabilities() {
    let b = bench();
    text(&b, GROUP, "A1", 0);
    let mut meta = metadata();
    meta.participants[1].participant_type = ParticipantType::Member;
    let allows = |c: &str| b.chat(GROUP).caps.unwrap().iter().any(|has| has == c);
    b.shared.metadata_apply(&meta).unwrap();
    assert!(allows(cap::ADMIN_NAME) && allows(cap::ADMIN_MY_TAG) && allows(cap::INFO_MEMBERS));
    assert!(!allows(cap::ADMIN_ROLES) && !allows(cap::ADMIN_LINK) && !allows(cap::ADMIN_ADD));
    meta.is_locked = true;
    meta.member_add_mode = Some(MemberAddMode::AllMemberAdd);
    b.shared.metadata_apply(&meta).unwrap();
    assert!(!allows(cap::ADMIN_NAME) && allows(cap::ADMIN_ADD));
    b.shared.on_event(&in_group("P1", LUIS, Did::promote().participants(vec![person(ME_PN)]).build()));
    assert!(allows(cap::ADMIN_NAME) && allows(cap::ADMIN_ROLES) && allows(cap::ADMIN_LINK));
}

// What is done from here

/// The request of one kind in a question to the server, with its people.
pub fn wants(iq: &Node, tag: &str) -> Option<Vec<String>> {
    let request = iq.children()?.iter().find(|n| n.tag == tag)?;
    let people = request.children().unwrap_or_default().iter();
    Some(people.filter(|n| n.tag == "participant").filter_map(|n| attr(n, "jid")).collect())
}

/// Answers a change of people: `code` for those it did not work with.
pub fn changed(tag: &'static str, people: &[(&str, Option<&str>)]) -> NodeBuilder {
    let people = people.iter().map(|(jid, code)| {
        let p = NodeBuilder::new("participant").attr("jid", jid.to_string());
        if let Some(code) = code { p.attr("error", code.to_string()).build() } else { p.build() }
    });
    result().children([NodeBuilder::new(tag).children(people.collect::<Vec<_>>()).build()])
}

pub fn requests(fixture: &CallFixture, tag: &str) -> Vec<Vec<String>> {
    sent(fixture, "iq").iter().filter_map(|iq| wants(iq, tag)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_limit_100() {
    let (_dir, host, wa, fixture) = account("rename", |iq| wants(iq, "subject").map(|_| result())).await;
    later(wa.shared(), "A1", GROUP, ANA, 0, &wa::Message::text("hi"));
    let rename = async |name: String| wa.shared().administer(GROUP, &AdminAction::Rename { name }).await;
    rename("ñ".repeat(100)).await.unwrap();
    assert_eq!(host.get_chat("", GROUP).unwrap().name, "ñ".repeat(100));
    assert_eq!(why(rename("x".repeat(101)).await.unwrap_err()), texts::TOO_LONG);
    assert_eq!(why(rename(" ".into()).await.unwrap_err()), texts::NAME_EMPTY);
    assert_eq!((requests(&fixture, "subject").len(), host.get_chat("", GROUP).unwrap().name.chars().count()), (1, 100));
    // Nothing of a chat with a person can be changed like this.
    let wrong = wa.shared().administer(ANA, &AdminAction::Rename { name: "Ana".into() }).await;
    assert!(wrong.is_err());
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn description_conflict_retries_once() {
    let tries = Arc::new(AtomicU32::new(0));
    let counted = tries.clone();
    let (_dir, _, wa, fixture) = account("describe", move |iq| {
        if iq.children()?.iter().any(|n| n.tag == "query") {
            let text = NodeBuilder::new("body").string_content("theirs").build();
            let text = NodeBuilder::new("description").attr("id", "D9").children([text]).build();
            let group = NodeBuilder::new("group").attr("id", "120363000000000001").attr("subject", "Trip");
            return Some(result().children([group.children([text]).build()]));
        }
        iq.children()?.iter().find(|n| n.tag == "description")?;
        let first = counted.fetch_add(1, Ordering::Relaxed) == 0;
        Some(if first { refusal("409") } else { result() })
    })
    .await;
    wa.shared().store.change_group(GROUP, |group| group.description_id = Some("D1".into())).unwrap();
    wa.shared().administer(GROUP, &AdminAction::Describe { text: "ours".into() }).await.unwrap();
    assert_eq!(tries.load(Ordering::Relaxed), 2);
    let before: Vec<_> = sent(&fixture, "iq")
        .iter()
        .filter_map(|iq| attr(iq.children()?.iter().find(|n| n.tag == "description")?, "prev"))
        .collect();
    assert_eq!(before, ["D1", "D9"]);
    assert_eq!(wa.shared().store.group_row(GROUP).unwrap().description.as_deref(), Some("ours"));
    let long = wa.shared().administer(GROUP, &AdminAction::Describe { text: "x".repeat(5000) }).await;
    assert_eq!(why(long.unwrap_err()), texts::TOO_LONG);
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn picture_is_square() {
    let is_picture = |iq: &Node| iq.children().and_then(|c| c.iter().find(|n| n.tag == "picture").cloned());
    let (dir, _, wa, fixture) = account("picture", move |iq| {
        is_picture(iq).map(|_| result().children([NodeBuilder::new("picture").attr("id", "P2").build()]))
    })
    .await;
    let file = dir.path().join("wide.png");
    image::RgbImage::from_fn(900, 300, |x, _| image::Rgb([if x < 300 { 255 } else { 0 }, 0, 0])).save(&file).unwrap();
    let path = |path: &Path| AdminAction::Picture { path: Some(path.to_string_lossy().into_owned()) };
    wa.shared().administer(GROUP, &path(&file)).await.unwrap();
    let went = sent(&fixture, "iq").iter().find_map(is_picture).unwrap();
    let Some(NodeContent::Bytes(jpeg)) = went.content else { panic!("no picture went out") };
    assert_eq!(image::guess_format(&jpeg).unwrap(), image::ImageFormat::Jpeg);
    let picture = image::load_from_memory(&jpeg).unwrap().to_rgb8();
    // The middle of it.
    assert_eq!((picture.dimensions(), picture.get_pixel(20, 320).0[0] < 60), ((640, 640), true));
    let text = dir.path().join("words.txt");
    std::fs::write(&text, "words").unwrap();
    assert_eq!(why(wa.shared().administer(GROUP, &path(&text)).await.unwrap_err()), texts::BAD_MEDIA);
    let none = wa.shared().administer(GROUP, &path(Path::new("/nonexistent.png"))).await;
    assert_eq!(why(none.unwrap_err()), texts::FILE_MISSING);
    fixture.shutdown().await.unwrap();
}

/// Has the group with everybody in it here, as an answer of the server leaves
/// it.
pub fn meet(shared: &Arc<Shared>) {
    later(shared, "A1", GROUP, ANA, 0, &wa::Message::text("hi"));
    let (mut meta, me) = (metadata(), shared.me());
    meta.participants[1] = one(&me.lid.unwrap(), me.pn.as_deref(), ParticipantType::SuperAdmin);
    shared.metadata_apply(&meta).unwrap();
    for (lid, number) in [(ANA_LID, ANA), (LUIS_LID, LUIS)] {
        shared.learn_pair(&lid.parse().unwrap(), &number.parse().unwrap());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn role_changes_follow_the_answer() {
    let (_dir, _, wa, fixture) = account("roles", |iq| {
        if wants(iq, "promote").is_some() {
            return Some(changed("promote", &[(ANA_LID, None)]));
        }
        if wants(iq, "demote").is_some() {
            return Some(changed("demote", &[(LUIS_LID, Some("404"))]));
        }
        wants(iq, "remove").map(|_| changed("remove", &[(ANA_LID, None), (LUIS_LID, Some("429"))]))
    })
    .await;
    let shared = wa.shared();
    meet(shared);
    let role = |user: &str, role| AdminAction::Role {
        user: user.into(),
        role,
        rights: None,
        tag: None,
        password: None,
    };
    let is = |user: &str| shared.store.member(GROUP, user).unwrap().map(|m| m.role);
    assert_eq!(shared.administer(GROUP, &role(ANA, MemberRole::Admin)).await.unwrap(), AdminResult::default());
    assert_eq!(is(ANA), Some(MemberRole::Admin));
    // The group knows her by the address that hides the number.
    assert_eq!(requests(&fixture, "promote"), [[ANA_LID]]);
    // Whoever is refused stays what they were.
    let refused = shared.administer(GROUP, &role(LUIS, MemberRole::Member)).await.unwrap().refused;
    assert_eq!((refused, is(LUIS)), (vec![(LUIS.into(), texts::GROUP_OVER.into())], Some(MemberRole::Admin)));
    let creator = shared.administer(GROUP, &role(ANA, MemberRole::Owner)).await.unwrap_err();
    assert_eq!(why(creator), texts::CREATOR_STAYS);
    let me = shared.me().pn.unwrap();
    let creator = shared.administer(GROUP, &role(&me, MemberRole::Member)).await.unwrap_err();
    assert_eq!(why(creator), texts::CREATOR_STAYS);

    let remove = AdminAction::Remove { users: vec![ANA.into(), LUIS.into()], delete_messages: false };
    let refused = shared.administer(GROUP, &remove).await.unwrap().refused;
    assert_eq!(refused, [(LUIS.to_string(), texts::TRY_LATER.to_string())]);
    assert_eq!((is(ANA), is(LUIS)), (None, Some(MemberRole::Admin)));
    assert_eq!(shared.facts(GROUP).size, Some(2));
    fixture.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn tag_of_thirty() {
    let (_dir, _, wa, fixture) = account("tag", |_| None).await;
    let shared = wa.shared();
    meet(shared);
    let me = shared.me().pn.unwrap();
    let tag = |tag: String| AdminAction::Role {
        user: me.clone(),
        role: MemberRole::Owner,
        rights: None,
        tag: Some(tag),
        password: None,
    };
    assert_eq!(why(shared.administer(GROUP, &tag("x".repeat(31))).await.unwrap_err()), texts::TOO_LONG);
    let mine = || shared.store.member(GROUP, &me).unwrap().unwrap().tag;
    // It goes as a message to the group, which this server has nobody for.
    let done = shared.administer(GROUP, &tag("é".repeat(30))).await;
    assert_eq!(mine(), done.is_ok().then(|| "é".repeat(30)));
    shared.tagged(GROUP, &me, Some("Driver"));
    assert_eq!(mine().as_deref(), Some("Driver"));
    shared.tagged(GROUP, &me, Some(""));
    assert_eq!(mine(), None);
    fixture.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_who_is_out_loses_their_messages() {
    let b = bench();
    meet(&b.shared);
    let users = [LUIS.to_string(), ANA_LID.to_string()];
    b.shared.learn_pair(&ANA_LID.parse().unwrap(), &ANA.parse().unwrap());
    let out = |answer: &AdminResult| b.shared.taken_out(GROUP, &users, answer).unwrap();
    // The network said nothing of either.
    assert_eq!(out(&AdminResult::default()), [""; 0]);
    b.shared.went(GROUP, &[ANA.to_string()], "removed", now_ms(), false);
    assert_eq!(out(&AdminResult::default()), [ANA]);
    let refused = AdminResult { refused: vec![(ANA.into(), texts::REFUSED.into())], ..AdminResult::default() };
    assert_eq!(out(&refused), [""; 0]);
}

#[tokio::test]
async fn what_somebody_wrote_goes_with_them() {
    let b = bench();
    let now = now_ms() / 1000 - THEN;
    text(&b, GROUP, "old", now - 61 * 3600);
    text(&b, GROUP, "A1", now - 300);
    text(&b, GROUP, "A2", now - 200);
    later(&b.shared, "L1", GROUP, LUIS, now - 100, &wa::Message::text("mine"));
    let gone = std::sync::Mutex::new(Vec::new());
    let delete = |id: String| {
        let gone = &gone;
        async move {
            anyhow::ensure!(id != "A1", "it stays");
            lock(gone).push(id);
            Ok(())
        }
    };
    let refused = b.shared.take_back(GROUP, &[ANA.into()], Duration::ZERO, delete).await.unwrap();
    assert_eq!(refused, [(ANA.to_string(), texts::MESSAGES_STAY.to_string())]);
    assert_eq!(*lock(&gone), ["A2"]);
}

#[tokio::test]
async fn asked_too_much_it_takes_nothing_more_back() {
    let b = bench();
    let now = now_ms() / 1000 - THEN;
    for (at, who) in [ANA, ANA, ANA, LUIS, LUIS].into_iter().enumerate() {
        later(&b.shared, &format!("M{at}"), GROUP, who, now - 300 + at as i64, &wa::Message::text("mine"));
    }
    let people = [ANA.to_string(), LUIS.to_string(), EVA.to_string()];
    let limit = |code| SendFailed { code, detail: None, retry_at: None };
    let limits: [fn() -> Error; 2] =
        [|| RetryAfter(Duration::from_secs(60)).into(), || Error::from(RetryAfter(Duration::from_secs(60))).context("why")];
    let limits = limits.map(|e| e()).into_iter().chain([fail::RATE, fail::ACCOUNT].map(|code| limit(code).into()));
    for error in limits {
        let error = std::sync::Mutex::new(Some(error));
        let tries = AtomicU32::new(0);
        // The second one is too much.
        let delete = |_| {
            let first = tries.fetch_add(1, Ordering::Relaxed) == 0;
            let error = if first { None } else { lock(&error).take() };
            async move { error.map_or(Ok(()), Err) }
        };
        let refused = b.shared.take_back(GROUP, &people, Duration::ZERO, delete).await.unwrap();
        assert_eq!(tries.load(Ordering::Relaxed), 2);
        // Eva wrote nothing.
        let stay = |who: &str| (who.to_string(), texts::MESSAGES_STAY.to_string());
        assert_eq!(refused, [stay(ANA), stay(LUIS)]);
    }
}
