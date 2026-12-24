//! What single messages show, and what becomes of them.

use super::*;
use crate::ids::ChatRef;
use crate::link::tests::{is_a, rpc, scripted};
use crate::store::bit;
use crate::{background, kinds, outgoing, replies};

type Asked = grammers_client::InvocationError;

pub const TRIP: i64 = -1_000_000_000_009;

/// The server's answer to a question about messages.
pub fn found(messages: Vec<tl::enums::Message>) -> Result<Vec<u8>, Asked> {
    let found = tl::types::messages::Messages { messages, topics: Vec::new(), chats: Vec::new(), users: Vec::new() };
    Ok(tl::enums::messages::Messages::Messages(found).to_bytes())
}

fn bold(offset: i32, length: i32) -> tl::enums::MessageEntity {
    tl::types::MessageEntityBold { offset, length }.into()
}

fn picture(id: i32, caption: &str) -> tl::types::Message {
    let size = tl::types::PhotoSize { r#type: "y".into(), w: 1280, h: 960, size: 2000 };
    tl::types::Message { media: Some(photo_media(i64::from(id), vec![size.into()])), ..text(id, ANA, caption) }
}

#[tokio::test]
async fn a_message_arrives_with_its_formatting() {
    let b = bench("formatted");
    b.live(tl::types::Message { entities: Some(vec![bold(3, 4)]), ..text(10, ANA, "😺 bold") });
    b.live(tl::types::Message { entities: Some(vec![bold(3, 4)]), ..picture(11, "\n  bold \n") });
    let of = |id| b.message(ANA, id).unwrap().entities;
    let expected = |start| [TextEntity { start, len: 4, kind: "bold".into(), ..Default::default() }];
    assert_eq!((of(10), of(11)), (expected(2).to_vec(), expected(0).to_vec()));
}

// What is answered

fn header(change: impl FnOnce(&mut tl::types::MessageReplyHeader)) -> Option<tl::enums::MessageReplyHeader> {
    let mut h = reply(10);
    change(&mut h);
    Some(h.into())
}

fn answer(id: i32, reply_to: Option<tl::enums::MessageReplyHeader>) -> tl::types::Message {
    tl::types::Message { reply_to, ..text(id, ANA, "answer") }
}

fn forwarded(from_id: Option<tl::enums::Peer>, from_name: Option<&str>) -> tl::types::MessageFwdHeader {
    let mut h = tl::types::MessageFwdHeader::from_bytes(&[0; 8]).unwrap();
    (h.from_id, h.from_name) = (from_id, from_name.map(str::to_string));
    h
}

#[tokio::test]
async fn topics_are_not_replies() {
    let b = bench("topic-reply");
    let to = |change: fn(&mut tl::types::MessageReplyHeader)| {
        b.live(answer(20, header(change)));
        b.message(ANA, 20).unwrap().reply_to
    };
    assert_eq!(to(|_| {}).as_deref(), Some("10"));
    assert_eq!(to(|h| h.forum_topic = true), None);
    assert_eq!(to(|h| (h.forum_topic, h.reply_to_top_id) = (true, Some(3))).as_deref(), Some("10"));
}

#[tokio::test]
async fn a_quoted_part_is_kept() {
    let b = bench("quote");
    b.live(text(10, ANA, "the whole of it"));
    b.live(answer(11, header(|_| {})));
    // The daemon has the original and puts the quote together.
    let plain = b.message(ANA, 11).unwrap();
    assert_eq!((plain.reply_to.as_deref(), plain.reply), (Some("10"), None));
    b.live(answer(12, header(|h| (h.quote, h.quote_text) = (true, Some("whole".into())))));
    let part = b.message(ANA, 12).unwrap().reply.unwrap();
    let expected = ReplyPreview {
        sender_name: "Ana".into(),
        text: "the whole of it".into(),
        quote: Some("whole".into()),
        ..Default::default()
    };
    assert_eq!(part, expected);

    // One line of a checklist.
    let title = |text: &str| tl::types::TextWithEntities { text: text.into(), entities: Vec::new() }.into();
    let line = |id, text| tl::types::TodoItem { id, title: title(text) }.into();
    let todo = tl::types::TodoList {
        others_can_append: false,
        others_can_complete: false,
        title: title("Trip"),
        list: vec![line(1, "tickets"), line(2, "maps")],
    };
    let list = tl::types::MessageMediaToDo { todo: todo.into(), completions: None };
    b.live(tl::types::Message { media: Some(list.into()), ..text(13, ANA, "") });
    b.live(answer(14, header(|h| (h.reply_to_msg_id, h.todo_item_id) = (Some(13), Some(2)))));
    assert_eq!(b.message(ANA, 14).unwrap().reply.unwrap().quote.as_deref(), Some("maps"));
}

#[tokio::test]
async fn a_reply_from_another_chat_names_it() {
    let b = bench("reply-elsewhere");
    let photo = photo_media(5, Vec::new());
    b.live(answer(
        11,
        header(|h| {
            h.reply_to_peer_id = Some(tl::types::PeerChannel { channel_id: 9 }.into());
            h.reply_from = Some(forwarded(Some(peer_user(ANA)), None).into());
            h.reply_media = Some(photo);
            h.quote_text = Some("look at this".into());
        }),
    ));
    let m = b.message(ANA, 11).unwrap();
    let expected = ReplyPreview {
        sender_name: "Ana".into(),
        text: "look at this".into(),
        kind: Some(MediaKind::Image),
        chat: Some(TRIP.to_string()),
        ..Default::default()
    };
    assert_eq!((m.reply_to.as_deref(), m.reply), (Some("10"), Some(expected)));
}

#[tokio::test]
async fn an_unreachable_original_is_gone() {
    let mut b = bench("reply-gone");
    b.live(answer(
        11,
        header(|h| (h.reply_to_msg_id, h.reply_from) = (None, Some(forwarded(None, Some("Somebody")).into()))),
    ));
    let m = b.message(ANA, 11).unwrap();
    let gone = ReplyPreview { sender_name: "Somebody".into(), gone: true, ..Default::default() };
    assert_eq!((m.reply_to, m.reply.unwrap()), (None, gone));

    // One that the server does not have any more.
    while b.errands.try_recv().is_ok() {}
    b.live(answer(12, header(|_| {})));
    assert_eq!(b.errands.recv().await, Some(Errand::Originals(ANA)));
    let link = scripted(|_, _| found(vec![tl::types::MessageEmpty { id: 10, peer_id: None }.into()]));
    replies::fetch(&b.shared, &link, ANA).await.unwrap();
    let m = b.message(ANA, 12).unwrap();
    assert_eq!((m.reply_to.as_deref(), m.reply.unwrap().gone), (Some("10"), true));
    // It stays so when the message comes again, and nobody asks twice.
    updates::keep_history(&b.shared, &[answer(12, header(|_| {})).into()]);
    assert!(b.message(ANA, 12).unwrap().reply.unwrap().gone);
    link.asked();
    replies::fetch(&b.shared, &link, ANA).await.unwrap();
    assert!(link.asked().is_empty());
}

#[tokio::test]
async fn a_story_reply_has_a_preview() {
    let b = bench("reply-story");
    let story = tl::types::MessageReplyStoryHeader { peer: peer_user(ME), story_id: 3 };
    b.live(answer(11, Some(story.into())));
    let m = b.message(ANA, 11).unwrap();
    let expected = ReplyPreview { sender_name: "Me".into(), text: "Story".into(), ..Default::default() };
    assert_eq!((m.reply_to, m.reply), (None, Some(expected)));
}

#[tokio::test]
async fn an_answer_into_another_chat_names_both() {
    let b = bench("answer-elsewhere");
    b.in_channel(in_channel(10, 9, "where to?"));
    let options = SendOptions {
        reply_to: Some("10".into()),
        reply_chat: Some(TRIP.to_string()),
        quote: Some("where".into()),
        ..SendOptions::default()
    };
    let ana = ChatRef::from(ANA);
    let named = |to: &ChatRef| outgoing::reply(&b.shared, to, &options);
    let Some(tl::enums::InputReplyTo::Message(to)) = named(&ana).unwrap() else { panic!("it answers nothing") };
    let there = Some(b.shared.input(TRIP).unwrap());
    assert_eq!((to.reply_to_msg_id, to.reply_to_peer_id, to.top_msg_id), (10, there.clone(), None));
    assert_eq!(to.quote_text.as_deref(), Some("where"));
    // The topic is that of the chat that is written in.
    let topic = ChatRef::parse("-1000000000009/77").unwrap();
    let elsewhere = SendOptions { reply_chat: Some(ANA.to_string()), ..options.clone() };
    let to = outgoing::reply(&b.shared, &topic, &elsewhere).unwrap();
    let Some(tl::enums::InputReplyTo::Message(to)) = to else { panic!("it answers nothing") };
    assert_eq!((to.reply_to_msg_id, to.top_msg_id), (10, Some(77)));
    let shown = replies::of_sent(&b.shared, &ana, &options).unwrap();
    assert_eq!((shown.sender_name.as_str(), shown.text.as_str()), ("Ana", "where to?"));
    assert_eq!((shown.quote.as_deref(), shown.chat), (Some("where"), Some(TRIP.to_string())));

    // Nothing leaves a message or a chat that keeps to itself.
    b.in_channel(tl::types::Message { noforwards: true, ..in_channel(12, 9, "secret") });
    let secret = SendOptions { reply_to: Some("12".into()), ..options.clone() };
    let why = |options| {
        let e = outgoing::reply(&b.shared, &ana, options).unwrap_err();
        e.downcast::<SendFailed>().unwrap().code
    };
    assert_eq!(why(&secret), fail::NOT_ALLOWED);
    b.shared.learn(&[], &[tl::types::Channel { noforwards: true, ..supergroup(9, "Trip") }.into()]);
    assert_eq!(why(&options), fail::NOT_ALLOWED);
}

#[tokio::test]
async fn originals_are_asked_together() {
    let mut b = bench("originals");
    while b.errands.try_recv().is_ok() {}
    for (id, to) in [(20, 1), (21, 2), (22, 3)] {
        b.in_channel(tl::types::Message { reply_to: Some(reply(to).into()), ..in_channel(id, 9, "answer") });
    }
    let mut asked = Vec::new();
    while !asked.contains(&Errand::Originals(TRIP)) {
        asked.push(b.errands.recv().await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!std::iter::from_fn(|| b.errands.try_recv().ok()).any(|e| e == Errand::Originals(TRIP)));
    let link = scripted(|_, _| found(vec![in_channel(2, 9, "two").into(), in_channel(1, 9, "one").into()]));
    replies::fetch(&b.shared, &link, TRIP).await.unwrap();
    let asked = link.asked();
    assert_eq!(asked.len(), 1);
    assert!(is_a::<tl::functions::channels::GetMessages>(&asked[0]));
    let request = tl::functions::channels::GetMessages::from_bytes(&asked[0][4..]).unwrap();
    // It names who answers, not what is answered.
    let mut answers: Vec<i32> = request
        .id
        .iter()
        .map(|id| match id {
            tl::enums::InputMessage::ReplyTo(to) => to.id,
            other => panic!("{other:?}"),
        })
        .collect();
    answers.sort_unstable();
    assert_eq!(answers, [20, 21, 22]);
    let quote = |id| b.message(TRIP, id).unwrap().reply.unwrap();
    assert_eq!((quote(20).text.as_str(), quote(20).sender_name.as_str()), ("one", "Ana"));
    assert_eq!((quote(21).text.as_str(), quote(22).gone), ("two", true));
    // What could not be asked for now goes with the next ones.
    b.in_channel(tl::types::Message { reply_to: Some(reply(4).into()), ..in_channel(23, 9, "answer") });
    let link = scripted(|number, _| if number == 0 { Err(rpc(420, "FLOOD_WAIT_3")) } else { found(Vec::new()) });
    assert!(replies::fetch(&b.shared, &link, TRIP).await.is_err());
    replies::fetch(&b.shared, &link, TRIP).await.unwrap();
    assert!(quote(23).gone);
}

#[tokio::test]
async fn an_original_fetched_for_a_quote_is_not_history() {
    let b = bench("original");
    b.live(answer(20, header(|h| (h.quote, h.quote_text) = (true, Some("old".into())))));
    let long = "o".repeat(300);
    let link = scripted(move |_, _| found(vec![picture(10, &long).into()]));
    let chats = lock(&b.host.chats).len();
    replies::fetch(&b.shared, &link, ANA).await.unwrap();
    let quote = b.message(ANA, 20).unwrap().reply.unwrap();
    assert_eq!((quote.text.len(), quote.kind, quote.quote.as_deref()), (200, Some(MediaKind::Image), Some("old")));
    assert!(b.message(ANA, 10).is_none() && !b.shared.store.has(ANA, 10).unwrap());
    assert_eq!((b.shared.store.oldest(ANA).unwrap(), lock(&b.host.chats).len()), (Some(20), chats));
    // Nor is the server asked for one that came with the same page.
    let last = answer(19, header(|h| h.reply_to_msg_id = Some(18)));
    updates::keep_history(&b.shared, &[last.into(), text(18, ANA, "x").into()]);
    link.asked();
    replies::fetch(&b.shared, &link, ANA).await.unwrap();
    assert!(link.asked().is_empty() && b.message(ANA, 19).unwrap().reply.is_none());
    assert_eq!(b.shared.store.flags(ANA, 20).unwrap() & bit::PROTECTED, 0);
}

// Where it came from

fn from_header(change: impl FnOnce(&mut tl::types::MessageFwdHeader)) -> Option<tl::enums::MessageFwdHeader> {
    let mut h = forwarded(None, None);
    change(&mut h);
    Some(h.into())
}

fn from_channel(channel_id: i64) -> Option<tl::enums::Peer> {
    Some(tl::types::PeerChannel { channel_id }.into())
}

/// A message that was passed on, as it is shown in this chat.
fn passed_on(b: &Bench, chat: i64, change: impl FnOnce(&mut tl::types::MessageFwdHeader)) -> Forwarded {
    b.live(tl::types::Message { fwd_from: from_header(change), ..text(10, chat, "look") });
    b.message(chat, 10).unwrap().forwarded.unwrap()
}

#[tokio::test]
async fn a_forward_names_its_author() {
    let b = bench("forward");
    let ana = passed_on(&b, ANA, |h| h.from_id = Some(peer_user(ANA)));
    assert_eq!(ana, Forwarded { name: Some("Ana".into()), ..Default::default() });
    let post = passed_on(&b, ANA, |h| {
        (h.from_id, h.channel_post, h.post_author) = (from_channel(9), Some(7), Some("Leo".into()));
    });
    let expected = Forwarded {
        name: Some("Trip (Leo)".into()),
        chat: Some(TRIP.to_string()),
        message: Some("7".into()),
        many: false,
    };
    assert_eq!(post, expected);
    // What was brought from another program has a name and no more.
    let imported = passed_on(&b, ANA, |h| {
        (h.imported, h.from_id, h.channel_post) = (true, from_channel(9), Some(7));
    });
    assert_eq!(imported, Forwarded { name: Some("Trip".into()), ..Default::default() });
    assert_eq!(b.shared.store.flags(ANA, 10).unwrap() & bit::FORWARDED, bit::FORWARDED);
}

#[tokio::test]
async fn a_hidden_author_has_a_name_and_no_chat() {
    let b = bench("forward-hidden");
    let hidden = passed_on(&b, ANA, |h| h.from_name = Some("Somebody".into()));
    assert_eq!(hidden, Forwarded { name: Some("Somebody".into()), ..Default::default() });
}

#[tokio::test]
async fn a_saved_message_points_back() {
    let b = bench("saved-origin");
    let back = |h: &mut tl::types::MessageFwdHeader| {
        (h.from_id, h.saved_from_peer, h.saved_from_msg_id) = (Some(peer_user(ANA)), from_channel(9), Some(7));
    };
    let saved = passed_on(&b, ME, back);
    assert_eq!((saved.chat, saved.message.as_deref()), (Some(TRIP.to_string()), Some("7")));
    // Elsewhere that is nobody's business.
    assert_eq!(passed_on(&b, ANA, back).chat, None);

    let of = |peer: i64| {
        b.live(tl::types::Message { saved_peer_id: Some(peer_user(peer)), ..text(11, ME, "note") });
        b.message(ME, 11).unwrap().origin
    };
    assert_eq!((of(ANA).as_deref(), of(2_666_000).as_deref()), (Some("5"), Some("anonymous")));
}

#[tokio::test]
async fn a_public_and_a_private_link() {
    let b = bench("links");
    b.in_channel(in_channel(10, 9, "x"));
    assert_eq!(b.message(TRIP, 10).unwrap().link.as_deref(), Some("https://t.me/c/9/10"));
    let public = tl::types::Channel { username: Some("trips".into()), ..supergroup(9, "Trip") };
    b.shared.learn(&[], &[public.into()]);
    b.in_channel(in_channel(11, 9, "x"));
    assert_eq!(b.message(TRIP, 11).unwrap().link.as_deref(), Some("https://t.me/trips/11"));
}

#[tokio::test]
async fn a_topic_link_has_three_parts() {
    let b = bench("topic-link");
    let link = |header: tl::types::MessageReplyHeader| {
        b.in_channel(tl::types::Message { reply_to: Some(header.into()), ..in_channel(80, 9, "x") });
        b.message(TRIP, 80).unwrap().link.unwrap()
    };
    let direct = tl::types::MessageReplyHeader { forum_topic: true, ..reply(77) };
    let answer = tl::types::MessageReplyHeader { forum_topic: true, reply_to_top_id: Some(77), ..reply(79) };
    assert_eq!((link(direct).as_str(), link(answer).as_str()), ("https://t.me/c/9/77/80", "https://t.me/c/9/77/80"));
    // In a group without topics a thread is no part of the address.
    let thread = tl::types::MessageReplyHeader { reply_to_top_id: Some(77), ..reply(79) };
    assert_eq!(link(thread), "https://t.me/c/9/80");
}

fn answered(replies: i32, comments: bool) -> Option<tl::enums::MessageReplies> {
    let channel_id = comments.then_some(31);
    let r = tl::types::MessageReplies {
        comments,
        replies,
        replies_pts: 0,
        recent_repliers: None,
        channel_id,
        max_id: None,
        read_max_id: None,
    };
    Some(r.into())
}

#[tokio::test]
async fn comments_name_their_chat() {
    let b = bench("comments");
    let news = tl::types::Channel { megagroup: false, broadcast: true, ..supergroup(30, "News") };
    b.shared.learn(&[], &[news.into()]);
    let post = tl::types::Message {
        post: true,
        replies: answered(4, true),
        views: Some(1200),
        post_author: Some("Leo".into()),
        ..in_channel(10, 30, "post")
    };
    b.in_channel(post);
    let news = channel(30);
    let m = b.message(news, 10).unwrap();
    assert_eq!((m.replies, m.views, m.thread), (Some(4), Some(1200), Some(format!("{news}/10"))));
    assert_eq!(m.sender_tag.as_deref(), Some("Leo"));
    assert_eq!(b.shared.store.flags(news, 10).unwrap(), bit::COMMENTS | bit::POST);
    // So do the answers in a group, once there are any.
    let thread = |id, replies| {
        b.in_channel(tl::types::Message { replies: answered(replies, false), ..in_channel(id, 9, "x") });
        b.message(TRIP, id).unwrap().thread
    };
    assert_eq!((thread(10, 2), thread(11, 0)), (Some(format!("{TRIP}/10")), None));
    b.shared.learn(&[], &[tl::types::Channel { forum: true, ..supergroup(9, "Trip") }.into()]);
    assert_eq!(thread(12, 2), None);
}

#[tokio::test]
async fn a_sender_has_a_tag_or_a_bot() {
    let b = bench("tags");
    let bot = tl::types::User { bot: true, username: Some("gifs".into()), ..user(8, "Gifs") };
    b.shared.learn(&[bot.into()], &[]);
    let tag = |from_rank: Option<&str>, via_bot_id| {
        let from_rank = from_rank.map(str::to_string);
        b.in_channel(tl::types::Message { from_rank, via_bot_id, ..in_channel(10, 9, "x") });
        b.message(TRIP, 10).unwrap().sender_tag
    };
    assert_eq!(tag(Some("guide"), Some(8)).as_deref(), Some("guide"));
    assert_eq!((tag(None, Some(8)).as_deref(), tag(None, Some(7)), tag(None, None)), (Some("via @gifs"), None, None));
}

#[tokio::test]
async fn a_disappearing_message_expires() {
    let b = bench("expires");
    b.live(tl::types::Message { ttl_period: Some(60), ..text(10, ANA, "x") });
    b.live(text(11, ANA, "y"));
    let expires = |id| b.message(ANA, id).unwrap().expires;
    assert_eq!((expires(10), expires(11)), (Some(1_700_000_070_000), None));
    // Also one that the server only gave a number to.
    let short = outgoing::Short { ttl_period: Some(60), ..Default::default() };
    let sent = outgoing::Sent { id: 12, message: None, short: Some(short), date: 1_700_000_012, scheduled: false };
    let text = Message { content: Content::Text { body: "mine".into() }, ..Message::default() };
    updates::keep_text(&b.shared, ANA, &sent, text);
    assert_eq!(expires(12), Some(1_700_000_072_000));
}

#[tokio::test]
async fn no_link_for_people() {
    let b = bench("no-link");
    b.live(text(10, ANA, "x"));
    b.shared.learn(&[], &[group(20, "Trip").into()]);
    b.live(in_group(10, 20, "x"));
    assert_eq!((b.message(ANA, 10).unwrap().link, b.message(-20, 10).unwrap().link), (None, None));
}

#[tokio::test]
async fn a_silent_message_says_so() {
    let b = bench("silent");
    b.live(tl::types::Message { silent: true, effect: Some(12), ..text(10, ANA, "x") });
    b.live(text(11, ANA, "y"));
    let (first, second) = (b.message(ANA, 10).unwrap(), b.message(ANA, 11).unwrap());
    assert_eq!((first.silent, first.effect.as_deref()), (true, Some("12")));
    assert_eq!((second.silent, second.effect, second.protected, second.note), (false, None, false, None));
}

#[tokio::test]
async fn media_seen_once_is_not_forwarded() {
    let b = bench("no-forward");
    let mut once = picture(10, "");
    let Some(tl::enums::MessageMedia::Photo(p)) = &mut once.media else { panic!("no picture") };
    p.ttl_seconds = Some(i32::MAX);
    b.live(once);
    b.live(tl::types::Message { noforwards: true, ..picture(11, "") });
    let of = |id| b.message(ANA, id).map(|m| (m.no_forward, m.protected)).unwrap();
    assert_eq!((of(10), of(11)), ((true, false), (false, true)));
    let once = b.shared.store.flags(ANA, 10).unwrap();
    assert_eq!((once & bit::ONCE, once & bit::PROTECTED), (bit::ONCE, 0));
    // What the whole chat forbids holds for each message.
    b.shared.learn(&[], &[tl::types::Channel { noforwards: true, ..supergroup(9, "Trip") }.into()]);
    b.in_channel(in_channel(10, 9, "x"));
    assert!(b.message(TRIP, 10).unwrap().protected);
}

#[tokio::test]
async fn what_the_server_withholds_and_what_it_corrects() {
    let b = bench("withheld");
    let reason = |platform: &str| {
        let (reason, text) = ("terms".into(), "Withheld".into());
        let r = tl::types::RestrictionReason { platform: platform.into(), reason, text };
        Some(vec![r.into()])
    };
    b.live(tl::types::Message { restriction_reason: reason("all"), ..text(10, ANA, "x") });
    b.live(tl::types::Message { restriction_reason: reason("ios"), ..text(11, ANA, "x") });
    let content = |id| b.message(ANA, id).unwrap().content;
    assert_eq!(content(10), Content::Unsupported { description: "Withheld".into() });
    assert_eq!(content(11), Content::Text { body: "x".into() });
    let note = |need_check| {
        let text = tl::types::TextWithEntities { text: "It was not so".into(), entities: Vec::new() };
        let check = tl::types::FactCheck { need_check, country: None, text: Some(text.into()), hash: 1 };
        b.live(tl::types::Message { factcheck: Some(check.into()), ..text_of(12) });
        b.message(ANA, 12).unwrap().note
    };
    assert_eq!((note(true), note(false).as_deref()), (None, Some("It was not so")));
}

fn text_of(id: i32) -> tl::types::Message {
    text(id, ANA, "x")
}

// Pages

fn web_page(title: &str, author: Option<&str>, photo: Option<i64>) -> tl::types::WebPage {
    // Whatever is optional is absent; both addresses are empty.
    let mut page = tl::types::WebPage::from_bytes(&[0; 24]).unwrap();
    page.id = 40;
    page.url = "https://example.org/a".into();
    page.site_name = Some("Example".into());
    page.title = Some(title.to_string());
    page.author = author.map(str::to_string);
    page.description = Some("About it".into());
    page.photo = photo.map(|id| {
        let size = |name: &str, side| tl::types::PhotoSize { r#type: name.into(), w: side, h: side, size: 9 }.into();
        let tl::enums::MessageMedia::Photo(m) = photo_media(id, vec![size("m", 320), size("x", 800), size("y", 1280)])
        else {
            panic!("no photo")
        };
        m.photo.unwrap()
    });
    page
}

fn page_media(webpage: impl Into<tl::enums::WebPage>) -> tl::enums::MessageMedia {
    let webpage = webpage.into();
    let bytes = [&[0; 4][..], &webpage.to_bytes()].concat();
    tl::types::MessageMediaWebPage::from_bytes(&bytes).unwrap().into()
}

fn empty() -> tl::types::WebPageEmpty {
    tl::types::WebPageEmpty { id: 40, url: None }
}

fn pending() -> tl::types::WebPagePending {
    tl::types::WebPagePending { id: 40, url: None, date: 0 }
}

fn linking(id: i32, media: tl::enums::MessageMedia) -> tl::types::Message {
    let date = (now_ms() / 1000) as i32;
    tl::types::Message { media: Some(media), date, ..text(id, ANA, "example.org/a") }
}

#[tokio::test]
async fn a_page_becomes_a_preview() {
    let mut b = bench("page");
    while b.errands.try_recv().is_ok() {}
    b.live(linking(10, page_media(web_page("A title", None, Some(5)))));
    let expected = LinkPreview {
        url: "https://example.org/a".into(),
        site: Some("Example".into()),
        title: Some("A title".into()),
        description: Some("About it".into()),
        image: None,
    };
    let host = b.host.clone();
    let shown = |id: i32| host.get_message("", "5", &id.to_string()).unwrap();
    let body = "example.org/a".into();
    assert_eq!((shown(10).content, shown(10).preview), (Content::Text { body }, Some(expected)));
    // The author stands where there is no title.
    b.live(linking(11, page_media(web_page(" ", Some("Leo"), None))));
    assert_eq!(shown(11).preview.unwrap().title.as_deref(), Some("Leo"));

    // The picture comes in the size that is shown, once.
    let link = scripted(|_, request| {
        assert!(is_a::<tl::functions::upload::GetFile>(request));
        let kind = tl::enums::storage::FileType::FileJpeg;
        let file = tl::types::upload::File { r#type: kind, mtime: 0, bytes: vec![1; 9] };
        Ok(tl::enums::upload::File::File(file).to_bytes())
    });
    let errand = Errand::Preview { chat: ANA, id: 10.into() };
    let queued: Vec<Errand> = std::iter::from_fn(|| b.errands.try_recv().ok()).collect();
    assert!(queued.contains(&errand) && !queued.contains(&Errand::Preview { chat: ANA, id: 11.into() }));
    kinds::fetch_picture(&b.shared, &link, ANA, 10.into()).await.unwrap();
    let asked = link.asked();
    let request = tl::functions::upload::GetFile::from_bytes(&asked[0][4..]).unwrap();
    let tl::enums::InputFileLocation::InputPhotoFileLocation(at) = request.location else { panic!("no photo") };
    assert_eq!((asked.len(), at.id, at.thumb_size.as_str()), (1, 5, "x"));
    let image = shown(10).preview.unwrap().image.unwrap();
    assert!(image.ends_with("/thumb-page-5.jpg") && Path::new(&image).exists());
    // It is there when the message comes again.
    b.live(linking(10, page_media(web_page("A title", None, Some(5)))));
    assert_eq!(shown(10).preview.unwrap().image, Some(image));

    // Far back it waits until somebody looks.
    let old = tl::types::Message { date: 1_600_000_000, ..linking(3, page_media(web_page("Old", None, Some(6)))) };
    while b.errands.try_recv().is_ok() {}
    updates::keep_history(&b.shared, &[old.into()]);
    assert!(b.errands.try_recv().is_err());
    kinds::complete(&b.shared, ANA, &[3.into(), 10.into(), 11.into()]);
    assert_eq!(b.errands.try_recv().ok(), Some(Errand::Preview { chat: ANA, id: 3.into() }));
    assert!(b.errands.try_recv().is_err());
}

#[tokio::test]
async fn a_pending_page_arrives_later() {
    let b = bench("page-pending");
    b.live(linking(10, page_media(pending())));
    b.in_channel(tl::types::Message { media: Some(page_media(pending())), ..in_channel(10, 9, "x") });
    let title = |chat| b.message(chat, 10).unwrap().preview.and_then(|p| p.title);
    assert_eq!((title(ANA), title(TRIP)), (None, None));
    b.update(tl::types::UpdateWebPage { webpage: web_page("A title", None, None).into(), pts: 0, pts_count: 0 });
    assert_eq!((title(ANA).as_deref(), title(TRIP).as_deref()), (Some("A title"), Some("A title")));
    assert!(b.shared.store.awaiting_page(40).unwrap().is_empty());

    // A text of my own that only got a number waits for its page as well.
    let short = outgoing::Short { media: Some(page_media(pending())), ..Default::default() };
    let sent = outgoing::Sent { id: 12, message: None, short: Some(short), date: 0, scheduled: false };
    let content = Content::Text { body: "x".into() };
    updates::keep_text(&b.shared, ANA, &sent, Message { content, ..Message::default() });
    let page = web_page("Mine", None, None).into();
    b.update(tl::types::UpdateChannelWebPage { channel_id: 9, webpage: page, pts: 0, pts_count: 0 });
    assert_eq!(b.message(ANA, 12).unwrap().preview.unwrap().title.as_deref(), Some("Mine"));
    // The others are done with it.
    assert_eq!(title(ANA).as_deref(), Some("A title"));
}

#[tokio::test]
async fn an_empty_page_clears() {
    let b = bench("page-empty");
    b.live(linking(10, page_media(pending())));
    b.update(tl::types::UpdateWebPage { webpage: empty().into(), pts: 0, pts_count: 0 });
    assert!(b.shared.store.awaiting_page(40).unwrap().is_empty());
    assert_eq!(b.message(ANA, 10).unwrap().preview, None);
    // An edit takes the page away too.
    b.live(linking(11, page_media(web_page("A title", None, None))));
    assert!(b.message(ANA, 11).unwrap().preview.is_some());
    let without = tl::types::Message { media: None, ..linking(11, page_media(empty())) };
    b.update(tl::types::UpdateEditMessage { message: without.into(), pts: 0, pts_count: 0 });
    assert_eq!(b.message(ANA, 11).unwrap().preview, None);
}

// Flags of files

fn video(attributes: Vec<tl::enums::DocumentAttribute>) -> tl::types::Document {
    let shape = tl::types::DocumentAttributeVideo {
        round_message: false,
        supports_streaming: true,
        nosound: false,
        duration: 3.0,
        w: 640,
        h: 360,
        preload_prefix_size: None,
        video_start_ts: None,
        video_codec: None,
    };
    doc(4, "video/mp4", [vec![shape.into()], attributes].concat())
}

/// What becomes of a file with these marks.
fn file_shown(media: tl::enums::MessageMedia) -> Media {
    match crate::convert::body("words", Some(&media)).content {
        Content::Media(m) => m,
        other => panic!("{other:?}"),
    }
}

fn document(d: tl::types::Document, change: fn(&mut tl::types::MessageMediaDocument)) -> tl::enums::MessageMedia {
    let tl::enums::MessageMedia::Document(mut m) = document_media(d) else { panic!("no document") };
    change(&mut m);
    m.into()
}

fn photo(sides: (i32, i32), change: impl FnOnce(&mut tl::types::MessageMediaPhoto)) -> tl::enums::MessageMedia {
    let size = tl::types::PhotoSize { r#type: "y".into(), w: sides.0, h: sides.1, size: 2000 };
    let tl::enums::MessageMedia::Photo(mut m) = photo_media(5, vec![size.into()]) else { panic!("no photo") };
    change(&mut m);
    m.into()
}

#[test]
fn each_flag_arrives() {
    let plain = file_shown(document(video(Vec::new()), |_| {}));
    assert!(!plain.gif && !plain.round && !plain.spoiler && !plain.view_once && !plain.has_stickers);
    let animated = || video(vec![tl::enums::DocumentAttribute::Animated]);
    let gif = file_shown(document(animated(), |_| {}));
    assert_eq!((gif.gif, gif.kind), (true, MediaKind::Video));
    assert!(file_shown(document(video(Vec::new()), |m| m.round = true)).round);
    assert!(file_shown(document(video(Vec::new()), |m| m.spoiler = true)).spoiler);
    let once = file_shown(document(video(Vec::new()), |m| m.ttl_seconds = Some(i32::MAX)));
    assert_eq!((once.view_once, once.state, once.caption.as_deref()), (true, MediaState::Remote, Some("words")));
    assert!(file_shown(document(video(vec![tl::enums::DocumentAttribute::HasStickers]), |_| {})).has_stickers);
    let sticker = file_shown(document_media(sticker_doc(4, "image/webp")));
    assert_eq!((sticker.pack.as_deref(), sticker.gif), (Some("telegram:77"), false));
    let mut named = sticker_doc(4, "image/webp");
    let set = tl::types::InputStickerSetShortName { short_name: "cats".into() }.into();
    let Some(tl::enums::DocumentAttribute::Sticker(s)) = named.attributes.get_mut(1) else { panic!("no sticker") };
    s.stickerset = set;
    assert_eq!(file_shown(document_media(named)).pack.as_deref(), Some("telegram:name:cats"));

    let seen = file_shown(photo((1280, 960), |m| m.spoiler = true));
    assert_eq!((seen.spoiler, seen.view_once, seen.quality), (true, false, MediaQuality::Standard));
    // Any time to live is one look.
    assert!(file_shown(photo((1280, 960), |m| m.ttl_seconds = Some(5))).view_once);
    assert_eq!(file_shown(photo((960, 1281), |_| {})).quality, MediaQuality::Hd);
}

#[tokio::test]
async fn an_opened_view_once_is_gone() {
    let b = bench("once-gone");
    let opened = photo((1, 1), |m| (m.photo, m.ttl_seconds) = (None, Some(i32::MAX)));
    b.live(tl::types::Message { media: Some(opened), ..text(10, ANA, "") });
    let of = |id| match b.message(ANA, id).unwrap() {
        Message { content: Content::Media(m), played, .. } => (m.kind, m.view_once, m.state, played),
        other => panic!("{other:?}"),
    };
    assert_eq!(of(10), (MediaKind::Image, true, MediaState::Gone, true));
    assert_eq!(b.shared.store.media(ANA, 10).unwrap(), None);
    let gone = |m: &mut tl::types::MessageMediaDocument| {
        (m.document, m.voice, m.ttl_seconds) = (None, true, Some(i32::MAX));
    };
    let mut heard = document(video(Vec::new()), gone);
    b.live(tl::types::Message { media: Some(heard), ..text(11, ANA, "") });
    assert_eq!(of(11).0, MediaKind::Voice);
    heard = document(video(Vec::new()), |m| (m.document, m.round, m.ttl_seconds) = (None, true, Some(i32::MAX)));
    b.live(tl::types::Message { media: Some(heard), media_unread: true, ..text(12, ANA, "") });
    assert_eq!(of(12), (MediaKind::Video, true, MediaState::Gone, false));
}

/// A photo that moves for a moment.
fn live_photo() -> tl::enums::MessageMedia {
    photo((1280, 960), |m| (m.live_photo, m.video) = (true, Some(video(Vec::new()).into())))
}

fn file_part(bytes: usize) -> Result<Vec<u8>, Asked> {
    let kind = tl::enums::storage::FileType::FileMp4;
    let file = tl::types::upload::File { r#type: kind, mtime: 0, bytes: vec![1; bytes] };
    Ok(tl::enums::upload::File::File(file).to_bytes())
}

#[tokio::test]
async fn a_live_photo_has_a_moving_part() {
    let b = bench("live-photo");
    b.live(tl::types::Message { media: Some(live_photo()), ..text(10, ANA, "") });
    let media = |id| match b.message(ANA, id).unwrap().content {
        Content::Media(m) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!((media(10).kind, media(10).motion, media(10).motion_path), (MediaKind::Image, true, None));
    b.live(picture(11, ""));
    assert!(!media(11).motion && b.shared.store.body(ANA, 11).unwrap().is_none());
    // The photo is still the file of the message.
    let stored = b.shared.store.media(ANA, 10).unwrap().unwrap();
    assert_eq!(crate::convert::file_id(&stored), Some(5));
}

#[tokio::test]
async fn the_film_is_fetched_only_when_asked() {
    let mut b = bench("film");
    b.live(tl::types::Message { media: Some(live_photo()), ..text(10, ANA, "") });
    let queued: Vec<Errand> = std::iter::from_fn(|| b.errands.try_recv().ok()).collect();
    assert!(queued.iter().all(|e| matches!(e, Errand::Fill(_) | Errand::Avatar(_))), "{queued:?}");
    // The permit has run out: the message brings a new one.
    let link = Arc::new(scripted(|number, request| match number {
        0 => Err(rpc(400, "FILE_REFERENCE_EXPIRED")),
        1 => {
            assert!(is_a::<tl::functions::messages::GetMessages>(request));
            found(vec![tl::types::Message { media: Some(live_photo()), ..text(10, ANA, "") }.into()])
        }
        _ => file_part(9),
    }));
    b.shared.set_link(Some(link.clone()));
    let path = crate::media::fetch_film(&b.shared, ANA, 10.into()).await.unwrap();
    assert!(path.ends_with("/5-10-film.mp4") && Path::new(&path).exists());
    let asked = link.asked();
    let request = tl::functions::upload::GetFile::from_bytes(&asked[2][4..]).unwrap();
    assert!(matches!(request.location, tl::enums::InputFileLocation::InputDocumentFileLocation(d) if d.id == 4));
    // It stays, for the next time and when the message comes again.
    assert_eq!(crate::media::fetch_film(&b.shared, ANA, 10.into()).await.unwrap(), path);
    assert!(link.asked().is_empty());
    b.live(tl::types::Message { media: Some(live_photo()), ..text(10, ANA, "") });
    let Content::Media(m) = b.message(ANA, 10).unwrap().content else { panic!("no photo") };
    assert_eq!((m.motion_path, m.path), (Some(path), None));
}

#[tokio::test]
async fn what_is_seen_once_comes_only_when_it_is_opened() {
    let b = bench("once-asked");
    b.live(tl::types::Message { media: Some(photo((9, 9), |m| m.ttl_seconds = Some(5))), ..text(10, ANA, "") });
    let link = Arc::new(scripted(|_, _| file_part(9)));
    b.shared.set_link(Some(link.clone()));
    b.host.by_itself.store(true, Ordering::Relaxed);
    assert!(crate::media::fetch(&b.shared, ANA, 10.into()).await.is_err());
    assert!(link.asked().is_empty());
    b.host.by_itself.store(false, Ordering::Relaxed);
    assert!(crate::media::fetch(&b.shared, ANA, 10.into()).await.is_ok());
}

/// Does what is queued by now.
async fn work_off(b: &mut Bench) {
    let (tell, todo) = mpsc::unbounded_channel();
    while let Ok(errand) = b.errands.try_recv() {
        tell.send(errand).unwrap();
    }
    drop(tell);
    background::run(b.shared.clone(), todo).await;
}

#[tokio::test]
async fn whoever_opens_what_is_seen_once_tells_so() {
    use tl::functions::{messages::ReadMessageContents, upload::GetFile};
    let mut b = bench("once-told");
    let once = |id, out| {
        let media = Some(photo((9, 9), |m| m.ttl_seconds = Some(i32::MAX)));
        tl::types::Message { media, media_unread: true, out, ..text(id, ANA, "") }
    };
    let mut heard = voice(12, ANA, true);
    let Some(tl::enums::MessageMedia::Document(m)) = &mut heard.media else { panic!("no voice") };
    m.ttl_seconds = Some(i32::MAX);
    [once(10, false), once(11, true), heard].into_iter().for_each(|m| b.live(m));
    while b.errands.try_recv().is_ok() {}
    let server = |told: fn() -> Result<Vec<u8>, Asked>| {
        Arc::new(scripted(move |_, request| if is_a::<GetFile>(request) { file_part(9) } else { told() }))
    };
    let state = |b: &Bench| {
        let closed = b.shared.store.flags(ANA, 10).unwrap() & bit::UNOPENED != 0;
        (b.message(ANA, 10).unwrap().played, closed)
    };

    // The file is here, whatever the server says to the news.
    let link = server(|| Err(rpc(400, "MSG_ID_INVALID")));
    b.shared.set_link(Some(link.clone()));
    crate::media::fetch(&b.shared, ANA, 10.into()).await.unwrap();
    work_off(&mut b).await;
    let asked = link.asked();
    assert!(asked.len() == 2 && is_a::<GetFile>(&asked[0]) && is_a::<ReadMessageContents>(&asked[1]));
    assert_eq!(state(&b), (false, true));

    // Opened again, it is told again until that works.
    let link = server(|| {
        let answer = tl::types::messages::AffectedMessages { pts: 1, pts_count: 1 };
        Ok(tl::enums::messages::AffectedMessages::Messages(answer).to_bytes())
    });
    b.shared.set_link(Some(link.clone()));
    crate::media::fetch(&b.shared, ANA, 10.into()).await.unwrap();
    work_off(&mut b).await;
    let asked = link.asked();
    assert!(asked.len() == 1 && is_a::<ReadMessageContents>(&asked[0]));
    assert_eq!(state(&b), (true, false));
    crate::media::fetch(&b.shared, ANA, 10.into()).await.unwrap();
    work_off(&mut b).await;
    assert!(link.asked().is_empty());

    // Not what I sent, nor what is still to be listened to.
    for id in [11, 12] {
        crate::media::fetch(&b.shared, ANA, id.into()).await.unwrap();
        work_off(&mut b).await;
        assert!(link.asked().iter().all(|r| is_a::<GetFile>(r)), "{id}");
    }
}
