//! What is asked and told about the chat on screen.

use tl::functions::messages as api;

use super::messages::{TRIP, found};
use super::*;
use crate::ids::ChatRef;
use crate::link::Link;
use crate::link::tests::{is_a, rpc, scripted};
use crate::screen;

fn post(id: i32) -> tl::types::Message {
    tl::types::Message { post: true, from_id: None, views: Some(1), forwards: Some(0), ..in_channel(id, 9, "news") }
}

/// A channel with these posts.
fn channel_with(b: &Bench, ids: &[i32]) {
    let news = tl::types::Channel { broadcast: true, megagroup: false, ..supergroup(9, "News") };
    b.shared.learn(&[], &[news.into()]);
    ids.iter().for_each(|id| b.in_channel(post(*id)));
}

/// Counts every post as seen by so many people.
fn counting() -> Link {
    scripted(|_, request| {
        let asked = api::GetMessagesViews::from_bytes(&request[4..]).unwrap();
        let replies = tl::types::MessageReplies {
            comments: true,
            replies: 4,
            replies_pts: 0,
            recent_repliers: None,
            channel_id: Some(20),
            max_id: None,
            read_max_id: None,
        };
        let replies = Some(replies.into());
        let one = |_: &i32| {
            tl::types::MessageViews { views: Some(100), forwards: Some(2), replies: replies.clone() }.into()
        };
        let views = asked.id.iter().map(one).collect();
        let answer = tl::types::messages::MessageViews { views, chats: Vec::new(), users: Vec::new() };
        Ok(tl::enums::messages::MessageViews::Views(answer).to_bytes())
    })
}

/// The posts that are told as seen now, in the order of their numbers.
async fn told(b: &Bench) -> Vec<i32> {
    let link = counting();
    screen::tell_views(&b.shared, &link, TRIP).await.unwrap();
    let of = |r: &Vec<u8>| {
        let asked = api::GetMessagesViews::from_bytes(&r[4..]).unwrap();
        assert!(asked.increment);
        asked.id
    };
    let mut ids: Vec<i32> = link.asked().iter().flat_map(of).collect();
    ids.sort_unstable();
    ids
}

/// Has a chat on screen, and what follows from that done.
async fn look_at(b: &Bench, chat: Option<ChatRef>) {
    focus::watch(&b.shared, chat);
    tokio::time::sleep(Duration::from_millis(20)).await;
}

#[tokio::test]
async fn views_are_counted_once() {
    let mut b = bench("views");
    channel_with(&b, &[10, 11]);
    assert!(told(&b).await.is_empty());
    while b.errands.try_recv().is_ok() {}
    look_at(&b, Some(TRIP.into())).await;
    b.in_channel(post(12));
    b.in_channel(post(12));
    assert_eq!(told(&b).await, [10, 11, 12]);
    let m = b.message(TRIP, 12).unwrap();
    assert_eq!((m.views, m.replies), (Some(100), Some(4)));
    assert_eq!(b.shared.store.facts(TRIP, 12).unwrap().1, Some(2));
    // Neither while it stays nor when it comes back.
    look_at(&b, None).await;
    look_at(&b, Some(TRIP.into())).await;
    assert!(told(&b).await.is_empty());
    // They are told together a moment later.
    let due = async {
        while b.errands.recv().await != Some(Errand::Views(TRIP)) {}
    };
    tokio::time::timeout(Duration::from_secs(5), due).await.unwrap();
    look_at(&b, None).await;
}

#[tokio::test]
async fn a_pause_of_the_server_loses_no_view() {
    let b = bench("views-pause");
    channel_with(&b, &[10]);
    look_at(&b, Some(TRIP.into())).await;
    let link = scripted(|_, _| Err(rpc(420, "FLOOD_WAIT_3")));
    assert!(screen::tell_views(&b.shared, &link, TRIP).await.is_err());
    assert_eq!(told(&b).await, [10]);
    look_at(&b, None).await;
}

/// Whether what was seen is to be told within a moment.
async fn is_due(b: &mut Bench) -> bool {
    let due = async { while b.errands.recv().await != Some(Errand::Views(TRIP)) {} };
    tokio::time::timeout(Duration::from_secs(3), due).await.is_ok()
}

#[tokio::test]
async fn what_could_not_be_told_goes_with_the_next_post() {
    let mut b = bench("views-later");
    channel_with(&b, &[10]);
    let fails = async |b: &Bench, error: fn() -> grammers_client::InvocationError| {
        let link = scripted(move |_, _| Err(error()));
        screen::tell_views(&b.shared, &link, TRIP).await.unwrap_err();
    };
    look_at(&b, Some(TRIP.into())).await;
    assert!(is_due(&mut b).await);
    // Longer than anybody waits here, so this was the only try.
    fails(&b, || rpc(420, "FLOOD_WAIT_9999")).await;
    b.in_channel(post(11));
    assert!(is_due(&mut b).await);
    fails(&b, || rpc(420, "FLOOD_WAIT_9999")).await;
    // Or when the channel is looked at again.
    look_at(&b, None).await;
    look_at(&b, Some(TRIP.into())).await;
    assert!(is_due(&mut b).await);
    // Neither a lost connection nor trouble at the server is about the posts.
    fails(&b, || grammers_client::InvocationError::Dropped("x")).await;
    fails(&b, || rpc(500, "INTERDC_CALL_ERROR")).await;
    assert_eq!(told(&b).await, [10, 11]);
    // A refusal is.
    b.in_channel(post(12));
    fails(&b, || rpc(400, "CHANNEL_INVALID")).await;
    assert!(told(&b).await.is_empty());
    look_at(&b, None).await;
}

#[tokio::test]
async fn a_view_update_changes_the_post() {
    let b = bench("views-update");
    channel_with(&b, &[10]);
    b.update(tl::types::UpdateChannelMessageViews { channel_id: 9, id: 10, views: 55 });
    b.update(tl::types::UpdateChannelMessageForwards { channel_id: 9, id: 10, forwards: 6 });
    assert_eq!(b.message(TRIP, 10).unwrap().views, Some(55));
    assert_eq!(b.shared.store.facts(TRIP, 10).unwrap().1, Some(6));
}

#[tokio::test]
async fn reading_from_a_notification_counts_no_view() {
    let b = bench("views-unseen");
    channel_with(&b, &[10, 11]);
    b.shared.store.owe_read(TRIP).unwrap();
    let link = scripted(|_, _| Ok(true.to_bytes()));
    let _ = dialogs::flush_reads(&b.shared, &link).await;
    assert!(!link.asked().iter().any(|r| is_a::<api::GetMessagesViews>(r)));
    assert!(told(&b).await.is_empty());
    // What a search finds was not on screen either.
    look_at(&b, Some(ANA.into())).await;
    updates::keep_found(&b.shared, &[post(5).into()], false);
    b.in_channel(post(12));
    assert!(told(&b).await.is_empty());
    look_at(&b, None).await;
}

#[tokio::test]
async fn a_page_loaded_in_the_focus_counts() {
    let b = bench("views-page");
    channel_with(&b, &[40]);
    let link = scripted(|_, _| found(vec![post(31).into(), post(30).into()]));
    look_at(&b, Some(TRIP.into())).await;
    assert_eq!(told(&b).await, [40]);
    dialogs::older(&b.shared, &link, TRIP, 20).await.unwrap();
    assert_eq!(told(&b).await, [30, 31]);
    let link = scripted(|_, _| found(vec![post(7).into(), post(6).into()]));
    dialogs::around(&b.shared, &link, TRIP.into(), 7.into(), 20).await.unwrap();
    assert_eq!(told(&b).await, [6, 7]);
    look_at(&b, None).await;
    dialogs::older(&b.shared, &scripted(|_, _| found(vec![post(3).into()])), TRIP, 20).await.unwrap();
    assert!(told(&b).await.is_empty());
}

#[tokio::test]
async fn a_message_somebody_paid_for_is_reported_once() {
    let mut b = bench("delivered");
    let until = |id: i32, seconds: i64| tl::types::Message {
        report_delivery_until_date: Some((now_ms() / 1000 + seconds) as i32),
        ..text(id, ANA, "your code")
    };
    b.live(until(10, 600));
    b.live(until(10, 600));
    b.live(until(11, -600));
    let mut asked = Vec::new();
    while let Ok(errand) = b.errands.try_recv() {
        asked.push(errand);
    }
    asked.retain(|errand| matches!(errand, Errand::Delivered { .. }));
    assert_eq!(asked, [Errand::Delivered { chat: ANA, id: 10 }]);
    let link = scripted(|_, _| Ok(true.to_bytes()));
    screen::tell_delivery(&b.shared, &link, ANA, 10).await.unwrap();
    assert_eq!(api::ReportMessagesDelivery::from_bytes(&link.asked()[0][4..]).unwrap().id, [10]);
}
