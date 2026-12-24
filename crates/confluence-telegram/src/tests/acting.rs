//! What the user does to messages that are there.

use confluence_core::backend::{Backend, Refused};
use tl::functions::{channels, messages as api};

use anyhow::Result;

use super::messages::{TRIP, found};
use super::*;
use crate::ids::ChatRef;
use crate::link::Link;
use crate::link::tests::{is_a, rpc, scripted};
use crate::messages::{self as acts, Pin};
use crate::store::{Entry, bit};
use crate::{backend::Telegram, convert, words};

type Asked = grammers_client::InvocationError;

fn read<R: Deserializable>(request: &[u8]) -> R {
    R::from_bytes(&request[4..]).unwrap()
}

/// The one thing that was asked.
fn only<R: Deserializable>(link: &Link) -> R {
    let asked = link.asked();
    assert_eq!(asked.len(), 1);
    read(&asked[0])
}

fn news(updates: Vec<tl::enums::Update>) -> tl::enums::Updates {
    tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 }.into()
}

fn nothing_new() -> Result<Vec<u8>, Asked> {
    Ok(news(Vec::new()).to_bytes())
}

fn affected() -> Result<Vec<u8>, Asked> {
    Ok(tl::enums::messages::AffectedMessages::Messages(tl::types::messages::AffectedMessages { pts: 1, pts_count: 1 })
        .to_bytes())
}

fn refused<T: std::fmt::Debug>(result: Result<T>) -> String {
    result.unwrap_err().downcast_ref::<Refused>().expect("a refusal").0.clone()
}

/// The seconds of now, less these.
fn ago(seconds: i64) -> i32 {
    (now_ms() / 1000 - seconds) as i32
}

fn premium(b: &Bench) {
    let mut me = user(ME, "Me");
    (me.is_self, me.premium) = (true, true);
    b.shared.signed_in_as(&me.into()).unwrap();
}

// Reactions

/// The way a red heart is shown; the server has it without its colour.
const HEART: &str = "❤\u{fe0f}";

/// Answers a reaction the way the server does, with all own ones in the order
/// they were sent.
fn reacting() -> Link {
    scripted(|_, request| {
        let sent = read::<api::SendReaction>(request);
        let own = sent.reaction.unwrap_or_default().into_iter().zip(1..);
        let count = |(reaction, order)| {
            tl::types::ReactionCount { chosen_order: Some(order), reaction, count: 1 }.into()
        };
        let reactions = reaction_list(false, own.map(count).collect());
        let told = tl::types::UpdateMessageReactions {
            peer: peer_user(ANA),
            msg_id: sent.msg_id,
            top_msg_id: None,
            saved_peer_id: None,
            reactions,
        };
        Ok(news(vec![told.into()]).to_bytes())
    })
}

/// Presses these one after the other, and returns what is left at the end and
/// what was sent last.
async fn press(b: &Bench, pressed: &[&str]) -> (Vec<String>, Vec<String>) {
    let link = reacting();
    if b.message(ANA, 10).is_none() {
        b.live(text(10, ANA, "hi"));
    }
    let mut last = Vec::new();
    for one in pressed {
        acts::react(&b.shared, &link, ANA, 10, one).await.unwrap();
        let sent = only::<api::SendReaction>(&link);
        last = sent.reaction.unwrap().iter().filter_map(convert::emoji).collect();
    }
    let shown = b.message(ANA, 10).unwrap().reactions;
    (shown.into_iter().filter(|r| r.mine).map(|r| r.emoji).collect(), last)
}

#[tokio::test]
async fn a_second_reaction_replaces_without_premium() {
    let b = bench("react-one");
    assert_eq!(press(&b, &["👍", "❤"]).await, (vec![HEART.to_string()], vec![HEART.to_string()]));
    // Pressed again it goes away, however its colours are told.
    assert_eq!(press(&b, &[HEART]).await, (Vec::new(), Vec::new()));
}

#[tokio::test]
async fn three_reactions_with_premium() {
    let b = bench("react-three");
    premium(&b);
    let three = ["👍", HEART, "emoji:77"].map(str::to_string).to_vec();
    assert_eq!(press(&b, &["👍", "❤", "emoji:77"]).await, (three.clone(), three));
    // The oldest makes room.
    assert_eq!(press(&b, &["🔥"]).await.1, [HEART, "emoji:77", "🔥"]);
    assert_eq!(press(&b, &[""]).await.1, [""; 0]);
}

#[tokio::test]
async fn removing_one_keeps_the_others() {
    let b = bench("react-off");
    premium(&b);
    assert_eq!(press(&b, &["👍", "❤", "👍"]).await.1, [HEART]);
    // One that was read before the order of them was kept.
    let reactions = Some(reaction_list(false, vec![reaction_count("🔥", 2, true), reaction_count("👍", 1, false)]));
    b.live(tl::types::Message { reactions, ..text(11, ANA, "yo") });
    b.shared.store.add(&[Entry { chat: ANA, id: 12, ..Entry::default() }]).unwrap();
    let link = reacting();
    acts::react(&b.shared, &link, ANA, 11, "❤").await.unwrap();
    assert_eq!(only::<api::SendReaction>(&link).reaction.unwrap().len(), 2);
}

#[tokio::test]
async fn a_reaction_that_costs_something_is_never_sent() {
    let b = bench("react-paid");
    let link = reacting();
    b.live(text(10, ANA, "hi"));
    let told = refused(acts::react(&b.shared, &link, ANA, 10, convert::PAID_REACTION).await);
    assert_eq!((told.as_str(), link.asked().len()), (words::NOT_THIS_REACTION, 0));
}

// Who has seen it

/// An own message to Ana from so many seconds ago.
fn mine(id: i32, seconds: i64) -> tl::types::Message {
    tl::types::Message { date: ago(seconds), ..own(id, "hi") }
}

/// A group with this many people, and an own message in it.
fn in_a_group(b: &Bench, members: i32, m: tl::types::Message) {
    let trip = tl::types::Channel { participants_count: Some(members), ..supergroup(9, "Trip") };
    b.shared.learn(&[], &[trip.into()]);
    b.in_channel(tl::types::Message {
        out: true,
        peer_id: tl::types::PeerChannel { channel_id: 9 }.into(),
        from_id: Some(peer_user(ME)),
        ..m
    });
}

async fn info_of(b: &Bench, link: &Link, chat: i64, id: i32) -> MessageInfo {
    acts::info(&b.shared, link, chat.into(), id.into()).await.unwrap()
}

#[tokio::test]
async fn an_unread_message_asks_nothing() {
    let b = bench("info-unread");
    let link = scripted(|_, _| Ok(tl::enums::OutboxReadDate::Date(tl::types::OutboxReadDate { date: 77 }).to_bytes()));
    b.live(mine(10, 60));
    b.live(mine(11, 50));
    b.shared.store.read_out(ANA, 10).unwrap();
    let info = info_of(&b, &link, ANA, 11).await;
    assert_eq!((info.read, link.asked().len()), (Some(Vec::new()), 0));
    assert_eq!((info.delivered, info.remaining, info.played), (None, None, None));
    // The one that was read says when.
    let read = info_of(&b, &link, ANA, 10).await.read.unwrap();
    assert_eq!((read[0].user.as_str(), read[0].name.as_str(), read[0].ts), ("5", "Ana", Some(77_000)));
    assert_eq!(only::<api::GetOutboxReadDate>(&link).msg_id, 10);
}

#[tokio::test]
async fn hidden_read_time_is_none() {
    let b = bench("info-hidden");
    b.live(mine(10, 60));
    b.shared.store.read_out(ANA, 10).unwrap();
    for (answer, expected) in [
        ("USER_PRIVACY_RESTRICTED", None),
        ("YOUR_PRIVACY_RESTRICTED", None),
        ("MESSAGE_TOO_OLD", None),
        ("MESSAGE_NOT_READ_YET", Some(Vec::new())),
    ] {
        let link = scripted(move |_, _| Err(rpc(403, answer)));
        assert_eq!(info_of(&b, &link, ANA, 10).await.read, expected, "{answer}");
    }
}

#[tokio::test]
async fn a_large_group_has_no_readers() {
    let b = bench("info-large");
    let link = scripted(|_, _| panic!("nothing is asked"));
    in_a_group(&b, 101, mine(10, 60));
    assert_eq!(info_of(&b, &link, TRIP, 10).await.read, None);
    // Nor has a small one, of what was said long ago.
    in_a_group(&b, 5, mine(11, 8 * 24 * 3600));
    assert_eq!(info_of(&b, &link, TRIP, 11).await.read, None);
}

fn readers() -> Result<Vec<u8>, Asked> {
    let one = tl::enums::ReadParticipantDate::Date(tl::types::ReadParticipantDate { user_id: ANA, date: 90 });
    Ok(vec![one].to_bytes())
}

#[tokio::test]
async fn voice_readers_are_listeners() {
    let b = bench("info-heard");
    let link = scripted(|_, _| readers());
    in_a_group(&b, 5, mine(10, 60));
    in_a_group(&b, 5, tl::types::Message { date: ago(50), ..voice(11, ANA, true) });
    let (text, voice) = (info_of(&b, &link, TRIP, 10).await, info_of(&b, &link, TRIP, 11).await);
    let ana = |all: Option<Vec<Receipt>>| all.map(|all| (all[0].name.clone(), all[0].ts));
    let heard = Some(("Ana".to_string(), Some(90_000)));
    assert_eq!((ana(text.read), text.played), (heard.clone(), None));
    assert_eq!((ana(voice.read), ana(voice.played)), (heard.clone(), heard));
}

fn listed(count: tl::enums::ReactionCount) -> Option<tl::enums::MessageReactions> {
    let tl::enums::MessageReactions::Reactions(all) = reaction_list(false, vec![count]);
    Some(tl::types::MessageReactions { can_see_list: true, ..all }.into())
}

fn who_reacted(next: Option<&str>) -> Result<Vec<u8>, Asked> {
    let reaction = tl::types::ReactionEmoji { emoticon: "👍".into() }.into();
    let one = tl::types::MessagePeerReaction {
        big: false,
        unread: false,
        my: false,
        peer_id: peer_user(ANA),
        date: 80,
        reaction,
    };
    let list = tl::types::messages::MessageReactionsList {
        count: 2,
        reactions: vec![one.into()],
        chats: Vec::new(),
        users: Vec::new(),
        next_offset: next.map(str::to_string),
    };
    Ok(tl::enums::messages::MessageReactionsList::List(list).to_bytes())
}

#[tokio::test]
async fn reactions_become_receipts() {
    let b = bench("info-reactions");
    let m = tl::types::Message { reactions: listed(reaction_count("👍", 2, false)), ..mine(10, 60) };
    in_a_group(&b, 101, tl::types::Message { edit_date: Some(1_800_000_000), views: Some(7), forwards: Some(3), ..m });
    // It comes in two pages.
    let link = scripted(|n, _| who_reacted((n == 0).then_some("more")));
    let info = info_of(&b, &link, TRIP, 10).await;
    let emoji = Some("👍".to_string());
    let receipt = Receipt { user: "5".into(), name: "Ana".into(), avatar: None, ts: Some(80_000), emoji };
    assert_eq!(info.reactions, [receipt.clone(), receipt]);
    assert_eq!((info.edited, info.views, info.forwards), (Some(1_800_000_000_000), Some(7), Some(3)));
    let asked = link.asked();
    assert_eq!(read::<api::GetMessageReactionsList>(&asked[1]).offset.as_deref(), Some("more"));

    // Between two people nobody has to be asked.
    let reactions = Some(reaction_list(false, vec![reaction_count("❤", 2, true)]));
    b.live(tl::types::Message { reactions, ..mine(11, 60) });
    let info = info_of(&b, &link, ANA, 11).await;
    let who: Vec<_> = info.reactions.iter().map(|r| r.user.as_str()).collect();
    assert_eq!((who, link.asked().len()), (vec!["1", "5"], 0));
}

#[tokio::test]
async fn a_message_of_others_has_only_reactions() {
    let b = bench("info-theirs");
    let trip = tl::types::Channel { participants_count: Some(5), ..supergroup(9, "Trip") };
    b.shared.learn(&[], &[trip.into()]);
    let reactions = listed(reaction_count("👍", 1, false));
    b.in_channel(tl::types::Message { reactions, date: ago(60), ..in_channel(10, 9, "hi") });
    b.live(text(11, ANA, "hi"));
    let link = scripted(|_, _| who_reacted(None));
    let info = info_of(&b, &link, TRIP, 10).await;
    assert_eq!((info.read, info.played, info.reactions.len()), (None, None, 1));
    assert_eq!(only::<api::GetMessageReactionsList>(&link).limit, 50);
    let info = info_of(&b, &link, ANA, 11).await;
    assert_eq!((info.read, info.reactions.len(), link.asked().len()), (None, 0, 0));
}

// Opening

#[tokio::test]
async fn opening_a_round_video_marks_it() {
    let b = bench("round-opened");
    let round = |id: i32, out: bool| {
        let shape = tl::types::DocumentAttributeVideo::from_bytes(&[0; 20]).unwrap();
        let media = document_media(doc(i64::from(id), "video/mp4", vec![shape.into()]));
        let tl::enums::MessageMedia::Document(mut film) = media else { panic!() };
        film.round = true;
        tl::types::Message { media: Some(film.into()), media_unread: true, out, ..text(id, ANA, "") }
    };
    b.live(round(10, false));
    b.live(round(11, true));
    let played = |id| b.message(ANA, id).unwrap().played;
    let closed = |id: i32| b.shared.store.flags(ANA, id).unwrap() & bit::UNOPENED != 0;
    assert_eq!((played(10), closed(10)), (false, true));
    let link = scripted(|_, _| affected());
    acts::open(&b.shared, &link, ANA.into(), 10.into()).await.unwrap();
    assert_eq!(only::<api::ReadMessageContents>(&link).id, [10]);
    assert_eq!((played(10), closed(10)), (true, false));
    // Ana has looked at the other one.
    b.update(tl::types::UpdateReadMessagesContents { messages: vec![11], pts: 0, pts_count: 0, date: None });
    assert_eq!((played(11), closed(11)), (true, false));

    let link = scripted(|_, _| Ok(true.to_bytes()));
    acts::open(&b.shared, &link, TRIP.into(), 12.into()).await.unwrap();
    assert_eq!(only::<channels::ReadMessageContents>(&link).id, [12]);
}

// Deleting

async fn delete(b: &Bench, link: &Link, chat: &str, ids: &[&str], for_everyone: bool) -> Result<()> {
    let ids: Vec<_> = ids.iter().map(|id| MessageRef::parse(id).unwrap()).collect();
    acts::delete(&b.shared, link, ChatRef::parse(chat).unwrap(), &ids, for_everyone).await
}

#[tokio::test]
async fn between_people_and_in_small_groups_it_goes_for_me_or_for_everyone() {
    let b = bench("delete-common");
    b.shared.learn(&[], &[group(20, "Trip").into()]);
    let link = scripted(|_, _| affected());
    for chat in ["5", "1", "-20"] {
        for for_everyone in [false, true] {
            delete(&b, &link, chat, &["10", "11"], for_everyone).await.unwrap();
            let asked = only::<api::DeleteMessages>(&link);
            assert_eq!((asked.id, asked.revoke), (vec![10, 11], for_everyone), "{chat}");
        }
    }
}

#[tokio::test]
async fn in_a_supergroup_it_goes_for_everyone_only() {
    let b = bench("delete-channel");
    let link = scripted(|_, _| affected());
    for chat in [TRIP.to_string(), format!("{TRIP}/7")] {
        let told = refused(delete(&b, &link, &chat, &["10"], false).await);
        assert_eq!((told.as_str(), link.asked().len()), (words::ONLY_FOR_EVERYONE, 0));
        delete(&b, &link, &chat, &["10"], true).await.unwrap();
        assert_eq!(only::<channels::DeleteMessages>(&link).id, [10]);
    }
}

#[tokio::test]
async fn what_waits_for_its_hour_is_called_off() {
    let b = bench("delete-scheduled");
    let waiting = Message { account: "tg-1".into(), chat: "5".into(), id: "s12".into(), ..Message::default() };
    b.host.upsert_message(waiting, false);
    let link = scripted(|_, _| nothing_new());
    delete(&b, &link, "5", &["s12"], true).await.unwrap();
    assert_eq!(only::<api::DeleteScheduledMessages>(&link).id, [12]);
    assert!(b.host.get_message("", "5", "s12").is_none());
}

#[tokio::test]
async fn what_was_said_in_the_group_before_goes_there() {
    let b = bench("delete-old");
    b.keep_identity(true);
    migrate(&b);
    let link = scripted(|_, _| affected());
    delete(&b, &link, &TRIP.to_string(), &["g10", "10"], true).await.unwrap();
    let asked = link.asked();
    assert_eq!(read::<channels::DeleteMessages>(&asked[0]).id, [10]);
    let old = read::<api::DeleteMessages>(&asked[1]);
    assert_eq!((old.id, old.revoke), (vec![10], true));
    let shown = |id: &str| b.shown(TRIP).iter().any(|name| name == id);
    assert!(!shown("10") && !shown("g10") && shown("g2"));
}

#[tokio::test]
async fn the_first_message_of_a_supergroup_is_refused() {
    let b = bench("delete-first");
    b.in_channel(in_channel(1, 9, "made"));
    b.in_channel(in_channel(2, 9, "hi"));
    let link = scripted(|_, _| affected());
    refused(delete(&b, &link, &TRIP.to_string(), &["1", "2"], true).await);
    // The others go all the same.
    assert_eq!(only::<channels::DeleteMessages>(&link).id, [2]);
    assert_eq!(b.shown(TRIP), ["1"]);
}

#[tokio::test]
async fn deleted_messages_leave_the_store() {
    let b = bench("delete-store");
    for id in [10, 11, 12] {
        b.live(text(id, ANA, "hi"));
    }
    let link = scripted(|_, _| affected());
    delete(&b, &link, "5", &["10", "11"], false).await.unwrap();
    assert_eq!(b.shown(ANA), ["12"]);
    assert!(!b.shared.store.has(ANA, 10).unwrap() && b.shared.store.has(ANA, 12).unwrap());
    // Too late, and then not there at all.
    let link = scripted(|_, _| Err(rpc(403, "MESSAGE_DELETE_FORBIDDEN")));
    assert_eq!(refused(delete(&b, &link, "5", &["12"], true).await), words::TOO_LATE_TO_DELETE);
    assert_eq!(b.shown(ANA), ["12"]);
    let link = scripted(|_, _| Err(rpc(400, "MESSAGE_ID_INVALID")));
    delete(&b, &link, "5", &["12"], true).await.unwrap();
    assert!(b.shown(ANA).is_empty());
}

#[tokio::test]
async fn a_hundred_and_one_ids_are_two_requests() {
    let b = bench("delete-many");
    let names: Vec<String> = (1..=101).map(|id| id.to_string()).collect();
    let link = scripted(|_, _| affected());
    delete(&b, &link, "5", &names.iter().map(String::as_str).collect::<Vec<_>>(), true).await.unwrap();
    let counts: Vec<_> = link.asked().iter().map(|r| read::<api::DeleteMessages>(r).id.len()).collect();
    assert_eq!(counts, [100, 1]);
}

#[tokio::test]
async fn the_unread_count_follows() {
    let b = bench("delete-unread");
    for id in [10, 11, 12] {
        b.live(text(id, ANA, "hi"));
    }
    assert_eq!(b.chat(ANA).unwrap().unread, 3);
    let link = scripted(|_, _| affected());
    delete(&b, &link, "5", &["11"], false).await.unwrap();
    assert_eq!(b.chat(ANA).unwrap().unread, 2);
}

// Editing

fn bolds(all: &[TextEntity]) -> Vec<(u32, u32)> {
    all.iter().filter(|e| e.kind == "bold").map(|e| (e.start, e.len)).collect()
}

fn part(start: u32, len: u32) -> TextEntity {
    TextEntity { start, len, kind: "bold".into(), ..TextEntity::default() }
}

fn sent_bolds(request: &api::EditMessage) -> Vec<(i32, i32)> {
    let one = |e: &tl::enums::MessageEntity| match e {
        tl::enums::MessageEntity::Bold(b) => Some((b.offset, b.length)),
        _ => None,
    };
    request.entities.iter().flatten().filter_map(one).collect()
}

async fn edit(b: &Bench, link: &Link, id: &str, body: &str, entities: Option<&[TextEntity]>) -> Result<()> {
    acts::edit(&b.shared, link, ANA.into(), MessageRef::parse(id).unwrap(), body, entities).await
}

#[tokio::test]
async fn an_edit_carries_its_formatting() {
    let b = bench("edit-bold");
    b.live(own(10, "hi"));
    let link = scripted(|_, _| nothing_new());
    // The server counts in halves of the wide signs.
    edit(&b, &link, "10", "😺 hello", Some(&[part(2, 5)])).await.unwrap();
    let asked = only::<api::EditMessage>(&link);
    assert_eq!((asked.message.as_deref(), sent_bolds(&asked)), (Some("😺 hello"), vec![(3, 5)]));
    assert!(!asked.no_webpage && asked.schedule_date.is_none() && asked.media.is_none());
    let shown = b.message(ANA, 10).unwrap();
    assert_eq!((shown.edited, bolds(&shown.entities)), (true, vec![(2, 5)]));
    // An empty list takes it away.
    edit(&b, &link, "10", "😺 hello", Some(&[])).await.unwrap();
    assert!(sent_bolds(&only(&link)).is_empty() && b.message(ANA, 10).unwrap().entities.is_empty());
}

#[tokio::test]
async fn an_edit_whose_formatting_is_refused_goes_without() {
    let b = bench("edit-bounds");
    b.live(own(10, "hi"));
    let link = scripted(|_, request| match read::<api::EditMessage>(request).entities {
        Some(_) => Err(rpc(400, "ENTITY_BOUNDS_INVALID")),
        None => nothing_new(),
    });
    edit(&b, &link, "10", "hello", Some(&[part(0, 5)])).await.unwrap();
    let asked: Vec<api::EditMessage> = link.asked().iter().map(|r| read(r)).collect();
    assert_eq!((asked.len(), sent_bolds(&asked[0])), (2, vec![(0, 5)]));
    assert_eq!(asked[1], api::EditMessage { entities: None, ..asked[0].clone() });
    let shown = b.message(ANA, 10).unwrap();
    assert_eq!((shown.content, shown.entities), (Content::Text { body: "hello".into() }, Vec::new()));
    // Once, and not at all for what has none.
    let link = scripted(|_, _| Err(rpc(400, "ENTITY_BOUNDS_INVALID")));
    edit(&b, &link, "10", "ho", Some(&[part(0, 2)])).await.unwrap_err();
    assert_eq!(link.asked().len(), 2);
    edit(&b, &link, "10", "ho", Some(&[])).await.unwrap_err();
    assert_eq!(link.asked().len(), 1);
}

#[tokio::test]
async fn a_plain_edit_keeps_bold_at_both_ends() {
    let b = bench("edit-plain");
    b.live(own(10, "one two three"));
    let link = scripted(|_, _| nothing_new());
    edit(&b, &link, "10", "one two three", Some(&[part(0, 3), part(4, 3), part(8, 5)])).await.unwrap();
    link.asked();
    edit(&b, &link, "10", "one twenty-two three", None).await.unwrap();
    // The word in the middle has changed.
    assert_eq!(sent_bolds(&only(&link)), [(0, 3), (15, 5)]);
    assert_eq!(bolds(&b.message(ANA, 10).unwrap().entities), [(0, 3), (15, 5)]);
}

#[tokio::test]
async fn a_caption_is_edited() {
    let b = bench("edit-caption");
    let photo = tl::types::Message { media: Some(photo_media(10, Vec::new())), ..own(10, "a cat") };
    b.live(photo);
    let link = scripted(|_, _| nothing_new());
    edit(&b, &link, "10", "two cats", None).await.unwrap();
    let asked = only::<api::EditMessage>(&link);
    assert_eq!((asked.message.as_deref(), asked.media), (Some("two cats"), None));
    let Content::Media(m) = b.message(ANA, 10).unwrap().content else { panic!() };
    assert_eq!((m.kind, m.caption.as_deref()), (MediaKind::Image, Some("two cats")));
}

#[tokio::test]
async fn not_modified_is_success() {
    let b = bench("edit-same");
    b.live(own(10, "hi"));
    let after = |name: &'static str| scripted(move |_, _| Err(rpc(400, name)));
    edit(&b, &after("MESSAGE_NOT_MODIFIED"), "10", "hi", None).await.unwrap();
    assert!(!b.message(ANA, 10).unwrap().edited);
    let late = edit(&b, &after("MESSAGE_EDIT_TIME_EXPIRED"), "10", "ho", None).await;
    assert_eq!(refused(late), words::TOO_LATE_TO_EDIT);
    assert_eq!(refused(edit(&b, &after("MESSAGE_EMPTY"), "10", "", None).await), words::EMPTY_MESSAGE);
    refused(edit(&b, &after("MESSAGE_AUTHOR_REQUIRED"), "10", "ho", None).await);
    assert_eq!(b.message(ANA, 10).unwrap().content, Content::Text { body: "hi".into() });
}

#[tokio::test]
async fn editing_a_scheduled_message_keeps_its_time() {
    let b = bench("edit-scheduled");
    let link = scripted(|_, _| nothing_new());
    let waiting = |id: &str| Message {
        account: "tg-1".into(),
        chat: "5".into(),
        id: id.into(),
        ts: 1_900_000_000_000,
        content: Content::Text { body: "later".into() },
        ..Message::default()
    };
    b.host.upsert_message(waiting("s12"), false);
    edit(&b, &link, "s12", "much later", None).await.unwrap();
    let asked = only::<api::EditMessage>(&link);
    assert_eq!((asked.id, asked.schedule_date), (12, Some(1_900_000_000)));
    assert!(!b.host.get_message("", "5", "s12").unwrap().edited);
    // Sent from here, the hour is known from that.
    b.shared.store.token("local-1", 0, "5", Some(1_950_000_000_000), now_ms()).unwrap();
    b.shared.store.settle("local-1", 0, "s13").unwrap();
    edit(&b, &link, "s13", "much later", None).await.unwrap();
    assert_eq!(only::<api::EditMessage>(&link).schedule_date, Some(1_950_000_000));
}

// Pinned messages

fn pins(ids: &[i32], pinned: bool) -> tl::enums::Update {
    let messages = ids.to_vec();
    tl::types::UpdatePinnedMessages { pinned, peer: peer_user(ANA), messages, pts: 0, pts_count: 0 }.into()
}

fn above(b: &Bench, chat: i64) -> Option<String> {
    b.chat(chat).unwrap().pinned_message
}

#[tokio::test]
async fn a_pin_update_marks_message_and_chat() {
    let b = bench("pin");
    for id in [10, 11] {
        b.live(text(id, ANA, "hi"));
        b.in_channel(in_channel(id, 9, "hi"));
    }
    b.update(pins(&[10], true));
    assert!(b.message(ANA, 10).unwrap().pinned && !b.message(ANA, 11).unwrap().pinned);
    assert_eq!(above(&b, ANA).as_deref(), Some("10"));
    b.update(tl::types::UpdatePinnedChannelMessages {
        pinned: true,
        channel_id: 9,
        messages: vec![11, 10],
        pts: 0,
        pts_count: 0,
    });
    assert!(b.message(TRIP, 10).unwrap().pinned && b.message(TRIP, 11).unwrap().pinned);
    assert_eq!(above(&b, TRIP).as_deref(), Some("11"));
    // An older one does not take its place.
    b.update(pins(&[11], true));
    b.update(pins(&[10], true));
    assert_eq!(above(&b, ANA).as_deref(), Some("11"));
}

#[tokio::test]
async fn an_unpin_shows_the_one_before() {
    let mut b = bench("unpin");
    for id in [10, 11, 12] {
        b.live(text(id, ANA, "hi"));
    }
    b.update(pins(&[10, 11, 12], true));
    b.update(pins(&[12], false));
    assert_eq!((above(&b, ANA).as_deref(), b.message(ANA, 12).unwrap().pinned), (Some("11"), false));
    // Whether there is one that is not here has to be asked for.
    let mut asked = Vec::new();
    while let Ok(errand) = b.errands.try_recv() {
        asked.push(errand);
    }
    assert!(asked.contains(&Errand::Pinned(ANA)));
    // The same when it is deleted.
    updates::deleted(&b.shared, None, &[11]);
    assert_eq!(above(&b, ANA).as_deref(), Some("10"));
    b.update(pins(&[10], false));
    assert_eq!(above(&b, ANA), None);
}

#[tokio::test]
async fn unpin_all_repeats() {
    let b = bench("unpin-all");
    for id in [10, 11] {
        b.live(text(id, ANA, "hi"));
    }
    b.update(pins(&[10, 11], true));
    let link = scripted(|n, _| {
        let offset = if n < 2 { 5 } else { 0 };
        let answer = tl::types::messages::AffectedHistory { pts: 1, pts_count: 1, offset };
        Ok(tl::enums::messages::AffectedHistory::History(answer).to_bytes())
    });
    acts::unpin_all(&b.shared, &link, ANA.into()).await.unwrap();
    let asked = link.asked();
    assert!(asked.len() == 3 && asked.iter().all(|r| is_a::<api::UnpinAllMessages>(r)));
    assert!(!b.message(ANA, 10).unwrap().pinned && !b.message(ANA, 11).unwrap().pinned);
    assert_eq!(above(&b, ANA), None);
    acts::unpin_all(&b.shared, &link, ChatRef::parse("-1000000000009/7").unwrap()).await.unwrap();
    assert_eq!(read::<api::UnpinAllMessages>(&link.asked()[0]).top_msg_id, Some(7));
}

/// Everything that was queued since the last look.
fn queued(b: &mut Bench) -> Vec<Errand> {
    std::iter::from_fn(|| b.errands.try_recv().ok()).collect()
}

fn all_taken_off() -> Link {
    scripted(|_, _| {
        let answer = tl::types::messages::AffectedHistory { pts: 1, pts_count: 1, offset: 0 };
        Ok(tl::enums::messages::AffectedHistory::History(answer).to_bytes())
    })
}

#[tokio::test]
async fn unpin_all_takes_off_what_is_not_here() {
    let mut b = bench("unpin-unseen");
    b.live(text(20, ANA, "hi"));
    b.live(text(10, ANA, "hi"));
    // A message that never came to this device.
    b.update(pins(&[3], true));
    assert_eq!((above(&b, ANA).as_deref(), b.message(ANA, 3)), (Some("3"), None));
    queued(&mut b);
    acts::unpin_all(&b.shared, &all_taken_off(), ANA.into()).await.unwrap();
    assert_eq!(above(&b, ANA), None);
    // Somebody may have pinned another one meanwhile.
    assert!(queued(&mut b).contains(&Errand::Pinned(ANA)));

    // One that only the information about the chat names, beside another one.
    b.update(pins(&[10], true));
    let full = tl::types::UserFull { pinned_msg_id: Some(20), ..user_full(ANA) };
    info::keep(&b.shared, ANA, &Full::User(Box::new(full))).unwrap();
    assert_eq!((above(&b, ANA).as_deref(), b.message(ANA, 20).unwrap().pinned), (Some("20"), false));
    acts::unpin_all(&b.shared, &all_taken_off(), ANA.into()).await.unwrap();
    assert_eq!((above(&b, ANA), b.message(ANA, 10).unwrap().pinned), (None, false));
    // That information is not believed any more.
    assert!(info::kept(&b.shared, ANA).unwrap().1);
    b.live(text(21, ANA, "hi"));
    assert_eq!(above(&b, ANA), None);
}

#[tokio::test]
async fn the_group_before_keeps_its_pins() {
    let b = bench("unpin-grown");
    b.keep_identity(true);
    migrate(&b);
    let peer = tl::types::PeerChat { chat_id: 20 }.into();
    b.update(tl::types::UpdatePinnedMessages { pinned: true, peer, messages: vec![2], pts: 0, pts_count: 0 });
    assert_eq!(above(&b, TRIP).as_deref(), Some("g2"));
    acts::unpin_all(&b.shared, &all_taken_off(), TRIP.into()).await.unwrap();
    assert_eq!(above(&b, TRIP).as_deref(), Some("g2"));
    assert!(b.host.get_message("", &TRIP.to_string(), "g2").unwrap().pinned);
    // Nor does the server name it when it is asked about the supergroup.
    crate::pages::find_pinned(&b.shared, &scripted(|_, _| found(Vec::new())), TRIP).await.unwrap();
    info::keep(&b.shared, TRIP, &Full::Channel(Box::new(channel_full(9)))).unwrap();
    assert_eq!(above(&b, TRIP).as_deref(), Some("g2"));
}

#[tokio::test]
async fn a_pin_for_me_stays_mine() {
    let b = bench("pin-mine");
    b.live(text(10, ANA, "hi"));
    b.in_channel(in_channel(10, 9, "hi"));
    let link = scripted(|_, _| nothing_new());
    let pin = |pinned, notify, only_me| Pin { id: 10.into(), pinned, notify, only_me };
    acts::pin(&b.shared, &link, ANA.into(), pin(true, false, true)).await.unwrap();
    let asked = only::<api::UpdatePinnedMessage>(&link);
    assert!(asked.pm_oneside && asked.silent && !asked.unpin && asked.id == 10);
    assert_eq!((b.message(ANA, 10).unwrap().pinned, above(&b, ANA).as_deref()), (true, Some("10")));
    // There are no two sides in a group.
    acts::pin(&b.shared, &link, TRIP.into(), pin(true, true, true)).await.unwrap();
    let asked = only::<api::UpdatePinnedMessage>(&link);
    assert!(!asked.pm_oneside && !asked.silent);
    // It is so already, or may not be.
    let link = scripted(|_, _| Err(rpc(400, "CHAT_NOT_MODIFIED")));
    acts::pin(&b.shared, &link, ANA.into(), pin(false, false, false)).await.unwrap();
    assert!(only::<api::UpdatePinnedMessage>(&link).unpin && !b.message(ANA, 10).unwrap().pinned);
    let link = scripted(|_, _| Err(rpc(403, "PIN_RESTRICTED")));
    assert_eq!(refused(acts::pin(&b.shared, &link, ANA.into(), pin(true, true, false)).await), words::NOT_PINNED_HERE);
}

// What is told is served

/// An account that is signed in, whose server says these are its answers.
pub fn served(
    name: &str,
    answer: impl Fn(&[u8]) -> Result<Vec<u8>, Asked> + Send + Sync + 'static,
) -> (Scratch, Telegram, Arc<Link>) {
    let dir = scratch(name);
    let telegram = Telegram::new(Daemon::at(&dir), "tg-1").unwrap();
    telegram.shared().signed_in_as(&user(ME, "Me").into()).unwrap();
    telegram.shared().learn(&[user(ANA, "Ana").into()], &[supergroup(9, "Trip").into()]);
    updates::receive(telegram.shared(), &own(10, "hi").into(), false);
    let link = Arc::new(scripted(move |_, request| answer(request)));
    telegram.shared().set_link(Some(link.clone()));
    (dir, telegram, link)
}

#[tokio::test]
async fn reacting_is_served() {
    let (_dir, telegram, link) = served("served-react", |_| nothing_new());
    telegram.react("5", "10", "👍").await.unwrap();
    telegram.react("5", "10", "emoji:77").await.unwrap();
    assert!(link.asked().iter().all(|r| is_a::<api::SendReaction>(r)));
}

#[tokio::test]
async fn editing_is_served() {
    let (_dir, telegram, link) = served("served-edit", |_| nothing_new());
    telegram.edit_text("5", "10", "ho").await.unwrap();
    telegram.edit_message("5", "10", "hey", Some(&[part(0, 3)])).await.unwrap();
    let asked = link.asked();
    assert!(asked.len() == 2 && asked.iter().all(|r| is_a::<api::EditMessage>(r)));
}

#[tokio::test]
async fn deleting_is_served() {
    let (_dir, telegram, link) = served("served-delete", |_| affected());
    telegram.delete_message("5", "10").await.unwrap();
    assert!(only::<api::DeleteMessages>(&link).revoke);
    telegram.delete_messages("5", &["10".into()], false).await.unwrap();
    assert!(!only::<api::DeleteMessages>(&link).revoke);
}

#[tokio::test]
async fn pinning_is_served() {
    let (_dir, telegram, link) = served("served-pin", |request| {
        if !is_a::<api::UnpinAllMessages>(request) {
            return nothing_new();
        }
        let answer = tl::types::messages::AffectedHistory { pts: 1, pts_count: 1, offset: 0 };
        Ok(tl::enums::messages::AffectedHistory::History(answer).to_bytes())
    });
    telegram.pin_message("5", "10", true, Some(3600), true, true).await.unwrap();
    assert!(only::<api::UpdatePinnedMessage>(&link).pm_oneside);
    telegram.pin_message("5", "", false, None, false, false).await.unwrap();
    only::<api::UnpinAllMessages>(&link);
}

#[tokio::test]
async fn information_is_served() {
    let (_dir, telegram, link) = served("served-info", |_| Err(rpc(400, "MESSAGE_TOO_OLD")));
    let info = telegram.message_info("5", "10").await.unwrap();
    assert_eq!((info.account.as_str(), info.chat.as_str(), info.message.as_str()), ("tg-1", "5", "10"));
    assert_eq!((info.sent, info.read, link.asked().len()), (Some(1_700_000_010_000), Some(Vec::new()), 0));
    assert!(telegram.message_info("5", "99").await.is_err());
}

#[tokio::test]
async fn looking_around_is_served() {
    let (_dir, telegram, link) = served("served-around", |_| found(vec![text(10, ANA, "hi").into()]));
    assert!(telegram.load_around("5", "10", 20).await.unwrap());
    assert!(is_a::<api::GetHistory>(&link.asked()[0]));
}

#[tokio::test]
async fn reporting_is_served() {
    let (_dir, telegram, link) = served("served-report", |_| Err(rpc(400, "OPTION_INVALID")));
    assert!(telegram.report("5", &["10".into()], None, None).await.is_err());
    assert!(is_a::<api::Report>(&link.asked()[0]));
}

#[tokio::test]
async fn forwarding_is_served() {
    let (_dir, telegram, link) = served("served-forward", |_| Err(rpc(400, "CHAT_FORWARDS_RESTRICTED")));
    for with_author in [true, false] {
        let local = [format!("local-{with_author}")];
        assert!(telegram.forward("5", &["10".into()], "5", with_author, true, &local).await.is_err());
        assert_eq!(only::<api::ForwardMessages>(&link).drop_author, !with_author);
    }
}

/// Something of this kind to send, and how.
fn sample(dir: &Scratch, name: &str) -> (Outgoing, SendOptions) {
    let file = |kind, name: &str, bytes: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        OutgoingMedia { kind, path: path.to_string_lossy().into_owned(), ..OutgoingMedia::default() }
    };
    let mut still = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(1600, 1200).write_to(&mut still, image::ImageFormat::Jpeg).unwrap();
    let photo = file(MediaKind::Image, "a.jpg", still.get_ref());
    let film = file(MediaKind::Video, "a.mp4", b"film");
    let words = |entities| Outgoing::Text { body: "hi Ana".into(), entities };
    let plain = SendOptions::default;
    let answer = || SendOptions { reply_to: Some("10".into()), ..SendOptions::default() };
    let media = |m: OutgoingMedia| (Outgoing::Media(m), plain());
    match name {
        cap::SEND_TEXT => (words(Vec::new()), plain()),
        cap::SEND_FORMAT => (words(vec![part(0, 2)]), plain()),
        cap::SEND_MENTION => {
            let ana = TextEntity { start: 3, kind: "mention".into(), value: Some("5".into()), ..part(0, 3) };
            (words(vec![ana]), plain())
        }
        cap::SEND_CUSTOM_EMOJI => {
            let cat = TextEntity { kind: "emoji".into(), emoji: Some("emoji:900".into()), ..part(0, 2) };
            (words(vec![cat]), plain())
        }
        cap::SEND_REPLY => (words(Vec::new()), answer()),
        cap::SEND_QUOTE => (words(Vec::new()), SendOptions { quote: Some("hi".into()), ..answer() }),
        cap::SEND_REPLY_CHAT => (words(Vec::new()), SendOptions { reply_chat: Some(TRIP.to_string()), ..answer() }),
        cap::SEND_SILENT => (words(Vec::new()), SendOptions { silent: true, ..plain() }),
        cap::SEND_PREVIEW => {
            let page = LinkPreview { url: "https://example.org".into(), ..LinkPreview::default() };
            (words(Vec::new()), SendOptions { preview: Some(page), ..plain() })
        }
        cap::SEND_PHOTO => media(photo),
        cap::SEND_HD => media(OutgoingMedia { quality: MediaQuality::Hd, ..photo }),
        cap::SEND_SPOILER => media(OutgoingMedia { spoiler: true, ..photo }),
        cap::SEND_VIEW_ONCE => media(OutgoingMedia { view_once: true, ..photo }),
        cap::SEND_VIDEO => media(film),
        cap::SEND_ROUND => media(OutgoingMedia { round: true, ..film }),
        cap::SEND_GIF => media(OutgoingMedia { gif: true, ..film }),
        cap::SEND_FILE => media(file(MediaKind::File, "a.pdf", b"file")),
        cap::SEND_AUDIO => media(file(MediaKind::Audio, "a.mp3", b"song")),
        cap::SEND_VOICE => media(file(MediaKind::Voice, "a.ogg", b"word")),
        cap::SEND_STICKER => media(file(MediaKind::Sticker, "a.webp", &webp(512, 512))),
        cap::SEND_ALBUM => (Outgoing::Album { items: vec![photo, film] }, plain()),
        other => panic!("nothing is sent for {other}"),
    }
}

/// Whether a request is what this kind asks for.
fn carries(name: &str, request: &[u8]) -> bool {
    use tl::enums::{DocumentAttribute as A, InputMedia as M, InputReplyTo, MessageEntity as E};
    if is_a::<api::SendMultiMedia>(request) {
        return name == cap::SEND_ALBUM && read::<api::SendMultiMedia>(request).multi_media.len() == 2;
    }
    if is_a::<api::SendMessage>(request) {
        let sent = read::<api::SendMessage>(request);
        let reply = match sent.reply_to {
            Some(InputReplyTo::Message(reply)) => Some(reply),
            _ => None,
        };
        let entities = sent.entities.unwrap_or_default();
        return match name {
            cap::SEND_TEXT => sent.message == "hi Ana" && reply.is_none() && !sent.silent,
            cap::SEND_FORMAT => matches!(entities[0], E::Bold(_)),
            cap::SEND_MENTION => matches!(entities[0], E::InputMessageEntityMentionName(_)),
            cap::SEND_CUSTOM_EMOJI => matches!(&entities[0], E::CustomEmoji(e) if e.document_id == 900),
            cap::SEND_SILENT => sent.silent,
            cap::SEND_REPLY => reply.is_some_and(|r| r.reply_to_msg_id == 10),
            cap::SEND_QUOTE => reply.is_some_and(|r| r.quote_text.as_deref() == Some("hi")),
            cap::SEND_REPLY_CHAT => reply.is_some_and(|r| r.reply_to_peer_id.is_some()),
            _ => false,
        };
    }
    match read::<api::SendMedia>(request).media {
        M::WebPage(_) => name == cap::SEND_PREVIEW,
        M::UploadedPhoto(photo) => match name {
            cap::SEND_PHOTO | cap::SEND_HD => !photo.spoiler && photo.ttl_seconds.is_none(),
            cap::SEND_SPOILER => photo.spoiler,
            cap::SEND_VIEW_ONCE => photo.ttl_seconds.is_some(),
            _ => false,
        },
        M::UploadedDocument(d) => d.attributes.iter().any(|a| match a {
            A::Video(v) if name == cap::SEND_ROUND => v.round_message,
            A::Video(_) => name == cap::SEND_VIDEO,
            A::Animated => name == cap::SEND_GIF,
            A::Audio(a) => name == if a.voice { cap::SEND_VOICE } else { cap::SEND_AUDIO },
            A::Sticker(_) => name == cap::SEND_STICKER,
            A::Filename(_) => name == cap::SEND_FILE && d.attributes.len() == 1,
            _ => false,
        }),
        _ => false,
    }
}

#[tokio::test]
async fn every_listed_send_kind_builds_a_request() {
    let (dir, telegram, link) = served("served-send", |request| {
        if is_a::<tl::functions::upload::SaveFilePart>(request) {
            Ok(true.to_bytes())
        } else if is_a::<api::UploadMedia>(request) {
            Ok(document_media(doc(44, "video/mp4", Vec::new())).to_bytes())
        } else {
            Err(rpc(400, "PEER_ID_INVALID"))
        }
    });
    // Custom emoji take a subscription.
    let mut me = user(ME, "Me");
    (me.is_self, me.premium) = (true, true);
    telegram.shared().signed_in_as(&me.into()).unwrap();
    let listed: Vec<&str> = crate::caps::BUILT.iter().copied().filter(|name| name.starts_with("send.")).collect();
    assert_eq!(listed.len(), 21);
    for name in listed {
        let (item, options) = sample(&dir, name);
        let _ = telegram.send("5", &item, &options).await;
        let asked = link.asked();
        assert!(asked.last().is_some_and(|request| carries(name, request)), "{name}");
    }
}
