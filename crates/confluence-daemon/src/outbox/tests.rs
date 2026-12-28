// See the tests of the hub about the lock.
#![allow(clippy::await_holding_lock)]

use confluence_core::ipc::{ChosenFile, Reply, Request};

use super::*;
use crate::hub::tests::{Fake, all_sent, echo, file_of, hub_on, kept, link, plain, say, seed, told, told_messages, until};
use crate::stickers::tests::{ENV, Folder, scratch};

const MINUTE: Timestamp = 60_000;

/// Waits that a test can see the end of. What waits longer than a test does so
/// for minutes.
fn quick() -> Timing {
    Timing {
        retry: [60, 60, 60, 60],
        then: 60,
        offline: 60,
        rate: MINUTE,
        margin: 5,
        stall: 10 * MINUTE,
        parts: 200,
        ..Timing::default()
    }
}

/// A hub with one account, whose every message is sent when the test says so.
/// `token`: the network knows a message that it is given twice.
fn queue_with(name: &str, token: bool, timing: Timing) -> (Arc<Hub>, Arc<Fake>, Folder) {
    let dir = scratch(name);
    let hub = hub_on(Store::in_memory(), &dir, timing);
    let fake = connected(&hub, token);
    (hub, fake, dir)
}

fn connected(hub: &Hub, token: bool) -> Arc<Fake> {
    let fake = Arc::new(Fake::that_waits());
    lock(&fake.features).delete = true;
    if token {
        lock(&fake.caps).push(cap::SEND_TOKEN.into());
    }
    link(hub, "demo-1", Protocol::Demo, Some(fake.clone()));
    fake
}

/// Has the chat `ana` say that of itself.
fn ana(hub: &Hub, change: impl FnOnce(&mut Chat)) {
    let mut chat = hub.get_chat("demo-1", "ana").unwrap_or(Chat {
        account: "demo-1".into(),
        id: "ana".into(),
        name: "Ana".into(),
        ..Chat::default()
    });
    change(&mut chat);
    hub.upsert_chat(chat);
}

fn failure(code: &'static str) -> anyhow::Error {
    SendFailed { code, detail: Some(format!("because of {code}")), retry_at: None }.into()
}

fn now_of(hub: &Hub, m: &Message) -> Message {
    hub.get_message("demo-1", &m.chat, &m.id).expect("the message")
}

/// How a message is being sent, and why it does not go.
fn phase(hub: &Hub, m: &Message) -> (SendPhase, String) {
    let send = now_of(hub, m).send.expect("it is not sent");
    (send.phase, send.code)
}

fn waits(code: &str) -> (SendPhase, String) {
    (SendPhase::Waiting, code.to_string())
}

fn queued() -> (SendPhase, String) {
    (SendPhase::Queued, String::new())
}

fn row_of(hub: &Hub, m: &Message) -> Option<Row> {
    lock(&hub.store).outbox_row("demo-1", &m.chat, &m.id).unwrap()
}

/// The ids by which the network knows what it was given, in that order.
fn tokens(fake: &Fake) -> Vec<String> {
    lock(&fake.given).iter().map(|(_, options)| options.local_id.clone().unwrap()).collect()
}

async fn is_given(fake: &Fake, m: &Message) {
    until("the network to be given it", || fake.sending() == [m.id.clone()]).await;
}

async fn is_failed(hub: &Hub, m: &Message) -> Message {
    until("the message to fail", || now_of(hub, m).status == Delivery::Failed).await;
    now_of(hub, m)
}

async fn is_sent(hub: &Hub, m: &Message) {
    until("the message to be sent", || now_of(hub, m).send.is_none()).await;
    assert_eq!(now_of(hub, m).status, Delivery::Sent);
}

/// Long enough for whatever would happen.
async fn nothing_more() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

fn photo_in(dir: &Path, name: &str) -> OutgoingMedia {
    let path = dir.join(name);
    std::fs::write(&path, name).unwrap();
    OutgoingMedia { kind: MediaKind::Image, path: path.to_string_lossy().into_owned(), mime: Some("image/jpeg".into()), ..Default::default() }
}

fn send(hub: &Hub, item: Outgoing) -> Message {
    hub.send("demo-1", "ana", item, SendOptions::default(), true).unwrap()
}

fn outgoing_of(hub: &Hub, m: &Message, name: &str) -> PathBuf {
    hub.media_dir("demo-1").join(storage::OUTGOING).join(&m.id).join(name)
}

fn a_row(chat: &str, id: &str) -> Row {
    Row::new("demo-1", chat, id, plain(id), SendOptions::default(), 1_000)
}

fn put(store: &Store, rows: &mut [Row]) {
    let messages: Vec<Message> =
        rows.iter().map(|row| echo(&row.chat, &row.local_id, Content::Text { body: row.local_id.clone() }, None)).collect();
    store.outbox_push(rows, &messages).unwrap();
}

// ---- What is written down --------------------------------------------------

#[test]
fn a_row_round_trips() {
    let store = Store::in_memory();
    let part = |local: &str, remote: Option<&str>| Part { local: local.into(), remote: remote.map(str::to_string) };
    let file = OutgoingMedia { path: "/a.jpg".into(), spoiler: true, ..Default::default() };
    let options = SendOptions { reply_to: Some("m".into()), quote: Some("part of it".into()), silent: true, at: Some(9), ..Default::default() };
    let whole = Row {
        item: Some(Outgoing::Album { items: vec![file.clone(), file] }),
        parts: vec![part("local-1", None), part("local-2", Some("m2"))],
        origin: Some(vec![Some("/b.jpg".into()), None]),
        phase: SendPhase::Waiting,
        code: fail::RATE.into(),
        detail: Some("not yet".into()),
        retry: true,
        attempts: 3,
        at: Some(70),
        remote: Some("m1".into()),
        done: Some(80),
        forward: Some("{}".into()),
        again: true,
        ..Row::new("demo-1", "c", "local-1", plain("x"), options, 5)
    };
    let mut rows = [whole, Row { item: None, ..a_row("c", "local-3") }];
    put(&store, &mut rows);
    for row in &rows {
        assert_eq!(store.outbox_row("demo-1", "c", &row.local_id).unwrap().as_ref(), Some(row));
    }
    assert_eq!(rows[0].options.local_id.as_deref(), Some("local-1"));
}

#[test]
fn next_skips_failed_scheduled_and_done() {
    let store = Store::in_memory();
    let of = |id: &str, phase, done| Row { phase, done, ..a_row("c", id) };
    let mut rows = [
        of("local-1", SendPhase::Failed, None),
        of("local-2", SendPhase::Scheduled, None),
        of("local-3", SendPhase::Sending, Some(5)),
        of("local-4", SendPhase::Waiting, None),
        of("local-5", SendPhase::Queued, None),
    ];
    put(&store, &mut rows);
    let next = || store.outbox_next("demo-1", "c").unwrap().map(|row| row.local_id);
    assert_eq!(next().as_deref(), Some("local-4"));
    store.outbox_remove("demo-1", "c", "local-4").unwrap();
    assert_eq!(next().as_deref(), Some("local-5"));
    store.outbox_remove("demo-1", "c", "local-5").unwrap();
    assert_eq!(next(), None);
}

#[test]
fn seq_is_one_series_over_all_chats() {
    let store = Store::in_memory();
    let mut seqs = Vec::new();
    for (chat, id) in [("a", "local-1"), ("b", "local-2"), ("a", "local-3")] {
        let mut rows = [a_row(chat, id)];
        put(&store, &mut rows);
        seqs.push(rows[0].seq);
    }
    let mut two = [a_row("b", "local-4"), a_row("b", "local-5")];
    put(&store, &mut two);
    seqs.extend(two.map(|row| row.seq));
    assert_eq!(seqs, [1, 2, 3, 4, 5]);
    // Before all that waits, in whatever chat.
    assert_eq!(store.outbox_front().unwrap(), 0);
}

#[test]
fn a_part_of_an_album_finds_its_row() {
    let store = Store::in_memory();
    let parts = ["local-1", "local-2"].map(|local| Part { local: local.into(), remote: Some(format!("of {local}")) }).to_vec();
    put(&store, &mut [Row { parts, ..a_row("c", "local-1") }, a_row("c", "local-3")]);
    for id in ["local-1", "of local-1", "local-2", "of local-2"] {
        assert_eq!(store.outbox_row("demo-1", "c", id).unwrap().unwrap().local_id, "local-1", "{id}");
    }
    assert_eq!(store.outbox_row("demo-1", "c", "of local-3").unwrap(), None);
    assert_eq!(store.outbox_row("demo-1", "d", "local-2").unwrap(), None);
}

#[tokio::test]
async fn the_copy_keeps_the_file_name() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-copy", true, quick());
    let photo = photo_in(&dir, "Sunset at sea.jpg");
    let sent = send(&hub, Outgoing::Media(photo.clone()));
    is_given(&fake, &sent).await;
    let copy = outgoing_of(&hub, &sent, "Sunset at sea.jpg");
    let Outgoing::Media(given) = lock(&fake.given)[0].0.clone() else { panic!() };
    assert_eq!((Path::new(&given.path), file_of(&now_of(&hub, &sent)).path.as_deref()), (copy.as_path(), copy.to_str()));
    assert_eq!(std::fs::read(&copy).unwrap(), b"Sunset at sea.jpg");
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&copy), mode(copy.parent().unwrap())), (0o600, 0o700));
    assert!(Path::new(&photo.path).is_file());

    // What was made to be sent is not there twice.
    let made = photo_in(&hub.media_dir("demo-1").join(storage::OUTGOING), "made here.jpg");
    let next = send(&hub, Outgoing::Media(made.clone()));
    let copy = outgoing_of(&hub, &next, "made here.jpg");
    until("the file to be moved", || copy.is_file()).await;
    assert!(!Path::new(&made.path).exists());
}

/// Two messages that were sent with a photo each, whose rows are over.
async fn two_photos(name: &str) -> (Arc<Hub>, Folder, [(Message, PathBuf); 2]) {
    let (hub, fake, dir) = queue_with(name, true, quick());
    let mut sent = Vec::new();
    for name in ["one.jpg", "two.jpg"] {
        let photo = photo_in(&dir, name);
        let m = send(&hub, Outgoing::Media(photo.clone()));
        is_given(&fake, &m).await;
        fake.answer(&m.id, Ok(format!("sent {name}")));
        is_sent(&hub, &m).await;
        sent.push((m, PathBuf::from(photo.path)));
    }
    all_sent(&hub).await;
    (hub, dir, sent.try_into().unwrap())
}

fn path_of(hub: &Hub, m: &Message) -> PathBuf {
    PathBuf::from(file_of(&now_of(hub, m)).path.clone().unwrap())
}

#[tokio::test]
async fn the_copy_goes_when_the_original_is_still_there() {
    let _guard = lock(&ENV);
    let (hub, _dir, sent) = two_photos("queue-copy-goes").await;
    let copies = [path_of(&hub, &sent[0].0), path_of(&hub, &sent[1].0)];
    assert!(copies.iter().all(|copy| copy.is_file()));
    // The other original is another file by now.
    std::fs::write(&sent[1].1, "something else, and longer").unwrap();
    hub.forget_sent(now_ms() + quick().settle + MINUTE);
    until("the copy to go", || !copies[0].exists()).await;
    assert!(path_of(&hub, &sent[0].0) == sent[0].1 && !copies[0].parent().unwrap().exists());
    assert!(path_of(&hub, &sent[1].0) == copies[1] && copies[1].is_file());
}

/// Sends a sticker of the library to the chat, which that network's bridge
/// brought, and says what its account was given of it.
async fn over_to(hub: &Hub, fake: &Fake, network: &str, sticker: &Sticker) -> (Message, OutgoingMedia) {
    ana(hub, |chat| chat.network = Some(network.into()));
    let request = Request::SendSticker { account: "demo-1".into(), chat: "ana".into(), sticker: sticker.id.clone(), reply_to: None };
    let Reply::Sent { message } = hub.arc().handle(request).await else { panic!() };
    is_given(fake, &message).await;
    let given = lock(&fake.given).last().cloned();
    let Some((Outgoing::Media(file), _)) = given else { panic!("{given:?}") };
    (message, file)
}

#[tokio::test]
async fn a_sticker_becomes_what_is_taken_behind_the_bridge() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-sticker", true, quick());
    crate::hub::tests::set(&hub, serde_json::json!({"accounts":{"whatsapp":"matrix"}})).await.unwrap();
    let sides = |path: &str| image::image_dimensions(path).unwrap();
    let small = crate::stickers::tests::webp_of(100, 40);
    let (small, _) = crate::stickers::add_bytes(&hub.store, &small, false, 0, None).unwrap();
    let (sent, given) = over_to(&hub, &fake, "whatsapp", &small).await;
    assert_eq!((sides(&given.path), given.mime.as_deref()), ((512, 512), Some("image/webp")));
    // What is shown is what left, and the library has its own still.
    assert_eq!(path_of(&hub, &sent), Path::new(&given.path));
    assert_eq!(sides(&small.path), (100, 40));
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
    // Matrix itself takes it as it is.
    let (sent, given) = over_to(&hub, &fake, "matrix", &small).await;
    assert_eq!(sides(&given.path), (100, 40));
    fake.answer(&sent.id, Ok("m2".into()));
    is_sent(&hub, &sent).await;

    if !outgoing::tests::makes_videos() {
        return;
    }
    let moving = outgoing::tests::noisy(128, 3);
    let (moving, _) = crate::stickers::add_bytes(&hub.store, &moving, false, 0, None).unwrap();
    let (sent, given) = over_to(&hub, &fake, "telegram", &moving).await;
    assert_eq!(given.mime.as_deref(), Some("video/webm"));
    let shows = |m: &Message| {
        let m = now_of(&hub, m);
        let media = file_of(&m);
        (media.path.clone().unwrap(), media.mime.clone(), media.size)
    };
    let webp = (moving.path.clone(), "image/webp".to_string(), std::fs::metadata(&moving.path).ok().map(|about| about.len()));
    assert_eq!(shows(&sent), webp);
    // As long as it waits its video stays, however old it is.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86_400);
    std::fs::File::open(&given.path).unwrap().set_modified(old).unwrap();
    storage::pass(&hub.store, &storage::Roots::of_this_user(), &StorageSettings::default()).unwrap();
    assert!(Path::new(&given.path).is_file());
    // Its network tells of the video, and the picture goes on being shown.
    let told = Media { kind: MediaKind::Sticker, mime: "video/webm".into(), size: Some(9), ..Media::default() };
    hub.upsert_message(echo("ana", "m3", Content::Media(told), Some(&sent)), false);
    fake.answer(&sent.id, Ok("m3".into()));
    is_sent(&hub, &sent).await;
    assert_eq!(shows(&sent), webp);
    hub.forget_sent(now_ms() + quick().settle + MINUTE);
    until("the video to go", || !Path::new(&given.path).exists()).await;
    assert_eq!(shows(&sent), webp);
}

#[tokio::test]
async fn the_copy_stays_when_the_original_is_gone() {
    let _guard = lock(&ENV);
    let (hub, _dir, sent) = two_photos("queue-copy-stays").await;
    let copy = path_of(&hub, &sent[0].0);
    std::fs::remove_file(&sent[0].1).unwrap();
    hub.forget_sent(now_ms() + quick().settle + MINUTE);
    until("the row to be forgotten", || row_of(&hub, &sent[0].0).is_none()).await;
    nothing_more().await;
    assert!(copy.is_file() && path_of(&hub, &sent[0].0) == copy);
}

#[tokio::test]
async fn a_shared_copy_is_not_deleted() {
    let _guard = lock(&ENV);
    let (hub, _dir, sent) = two_photos("queue-copy-shared").await;
    let copy = path_of(&hub, &sent[0].0);
    // It goes on to another chat, with the same file.
    let forward = Request::Forward {
        account: "demo-1".into(),
        chat: "ana".into(),
        message: sent[0].0.id.clone(),
        to_account: "demo-1".into(),
        to_chat: "luis".into(),
    };
    let Reply::Sent { message: again } = hub.handle(forward).await else { panic!() };
    assert_eq!(path_of(&hub, &again), copy);
    hub.forget_sent(now_ms() + quick().settle + MINUTE);
    nothing_more().await;
    assert!(copy.is_file() && path_of(&hub, &sent[0].0) == sent[0].1);
}

#[tokio::test]
async fn a_late_failure_of_a_deleted_message_sends_nothing() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-late-deleted", true, quick());
    for (n, taken_back) in [true, false].into_iter().enumerate() {
        let (sent, id) = (say(&hub, "ana", "hello"), format!("m{n}"));
        is_given(&fake, &sent).await;
        fake.answer(&sent.id, Ok(id.clone()));
        is_sent(&hub, &sent).await;
        match taken_back {
            true => hub.upsert_message(Message { content: Content::Deleted, ..now_of(&hub, &sent) }, false),
            false => hub.remove_message("demo-1", "ana", &id),
        }
        assert_eq!(row_of(&hub, &sent), None);
        let failed = || SendFailed { code: fail::UNCONFIRMED, detail: None, retry_at: None };
        hub.send_outcome("demo-1", "ana", &sent.id, None, Some(failed()));
        hub.send_outcome("demo-1", "ana", &sent.id, Some(&id), Some(failed()));
        nothing_more().await;
        assert_eq!(tokens(&fake).len(), n + 1);
        let left = hub.get_message("demo-1", "ana", &id);
        assert!(left.is_none_or(|m| m.content == Content::Deleted && m.send.is_none() && m.error.is_none()));
    }
}

// ---- The lines ---------------------------------------------------------------

#[tokio::test]
async fn rows_leave_in_order() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-order", true, quick());
    let sent: Vec<Message> = ["a", "b", "c", "d"].iter().map(|body| say(&hub, "ana", body)).collect();
    for m in &sent {
        is_given(&fake, m).await;
        fake.answer(&m.id, Ok(format!("sent {}", m.id)));
    }
    all_sent(&hub).await;
    let ids: Vec<String> = sent.iter().map(|m| m.id.clone()).collect();
    assert_eq!(tokens(&fake), ids);
    assert_eq!(kept(&hub, "ana"), ids.iter().map(|id| format!("sent {id}")).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_failed_row_does_not_hold_the_next() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-failed", true, quick());
    let (first, second) = (say(&hub, "ana", "a"), say(&hub, "ana", "b"));
    is_given(&fake, &first).await;
    fake.answer(&first.id, Err(failure(fail::NOT_ALLOWED)));
    is_given(&fake, &second).await;
    let failed = now_of(&hub, &first);
    assert_eq!((failed.status, failed.error.as_deref()), (Delivery::Failed, Some(sentence(fail::NOT_ALLOWED))));
    fake.answer(&second.id, Ok("m2".into()));
    all_sent(&hub).await;
    assert_eq!(tokens(&fake), [first.id, second.id]);
}

#[tokio::test]
async fn a_waiting_row_holds_the_next() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-waiting", true, quick());
    let (first, second) = (say(&hub, "ana", "a"), say(&hub, "ana", "b"));
    is_given(&fake, &first).await;
    fake.answer(&first.id, Err(failure(fail::UNCONFIRMED)));
    until("the first to wait", || phase(&hub, &first) == waits(fail::UNCONFIRMED)).await;
    assert_eq!(phase(&hub, &second), queued());
    // It goes by itself, before the other.
    is_given(&fake, &first).await;
    fake.answer(&first.id, Ok("m1".into()));
    is_given(&fake, &second).await;
    assert_eq!(tokens(&fake), [&first.id, &first.id, &second.id].map(String::clone));
}

#[tokio::test]
async fn two_chats_do_not_wait_for_each_other() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-two", true, quick());
    let (one, other) = (say(&hub, "ana", "a"), say(&hub, "luis", "b"));
    until("both to be given", || fake.sending().len() == 2).await;
    fake.answer(&other.id, Ok("m2".into()));
    is_sent(&hub, &other).await;
    assert_eq!(phase(&hub, &one).0, SendPhase::Sending);
}

#[tokio::test]
async fn offline_waits_and_goes_when_online() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-offline", false, quick());
    hub.account_state("demo-1", AccountState::Offline);
    let sent: Vec<Message> = ["a", "b", "c"].iter().map(|body| say(&hub, "ana", body)).collect();
    until("the first to wait", || phase(&hub, &sent[0]) == waits(fail::OFFLINE)).await;
    nothing_more().await;
    // One says what it waits for, and the others wait for that one.
    assert_eq!((phase(&hub, &sent[1]), phase(&hub, &sent[2])), (queued(), queued()));
    assert!(fake.sending().is_empty() && sent.iter().all(|m| now_of(&hub, m).status == Delivery::Pending));
    hub.account_state("demo-1", AccountState::Online);
    for m in &sent {
        is_given(&fake, m).await;
        fake.answer(&m.id, Ok(format!("sent {}", m.id)));
    }
    all_sent(&hub).await;
    assert_eq!(tokens(&fake), sent.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_row_pushed_while_the_line_ends_is_sent() {
    const MANY: usize = 1000;
    let _guard = lock(&ENV);
    let dir = scratch("queue-race");
    let hub = hub_on(Store::in_memory(), &dir, quick());
    let fake = Arc::new(Fake::default());
    link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
    let (pushing, network) = (hub.clone(), fake.clone());
    let pushed = tokio::spawn(async move {
        for n in 0..MANY {
            say(&pushing, "ana", &n.to_string());
            // The line is about to end when the next one comes.
            let start = Instant::now();
            while lock(&network.given).len() <= n && start.elapsed() < Duration::from_secs(2) {
                tokio::task::yield_now().await;
            }
        }
    });
    pushed.await.unwrap();
    all_sent(&hub).await;
    let bodies: Vec<String> = lock(&fake.given)
        .iter()
        .map(|(item, _)| match item {
            Outgoing::Text { body, .. } => body.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(bodies, (0..MANY).map(|n| n.to_string()).collect::<Vec<_>>());
    assert!(lock(&hub.store).outbox_open().unwrap().is_empty());
}

#[tokio::test]
async fn a_moving_upload_is_not_cut() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-moving", true, Timing { stall: 300, ..quick() });
    let sent = send(&hub, Outgoing::Media(photo_in(&dir, "photo.jpg")));
    is_given(&fake, &sent).await;
    for done in 1..=8 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.transfer_progress("demo-1", "ana", &sent.id, done, Some(8));
        let expected = if done < 8 { SendPhase::Uploading } else { SendPhase::Sending };
        assert_eq!(phase(&hub, &sent).0, expected);
    }
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
    assert_eq!(tokens(&fake).len(), 1);
}

#[tokio::test]
async fn a_stalled_send_is_given_up() {
    let _guard = lock(&ENV);
    for token in [true, false] {
        let (hub, fake, _dir) = queue_with("queue-stalled", token, Timing { stall: 150, ..quick() });
        let sent = say(&hub, "ana", "hello");
        is_given(&fake, &sent).await;
        if token {
            // It is taken away from the network, and given once more.
            until("the second try", || tokens(&fake).len() == 2).await;
            assert_eq!(fake.sending(), std::slice::from_ref(&sent.id));
            fake.answer(&sent.id, Ok("m1".into()));
        } else {
            let failed = is_failed(&hub, &sent).await;
            let send = failed.send.unwrap();
            assert_eq!((send.code.as_str(), send.retry), (fail::UNCONFIRMED, true));
            let next = say(&hub, "ana", "and more");
            until("the next one", || fake.sending().contains(&next.id)).await;
            fake.answer(&next.id, Ok("m2".into()));
            is_sent(&hub, &next).await;
            // It had arrived, which is known in the end.
            assert_eq!(tokens(&fake).len(), 2);
            fake.answer(&sent.id, Ok("m1".into()));
        }
        is_sent(&hub, &sent).await;
        all_sent(&hub).await;
        assert_eq!(now_of(&hub, &sent).id, "m1");
    }
}

#[test]
fn gate_has_a_reason_for_each_case() {
    const NOW: Timestamp = 10 * 86_400_000;
    let timing = Timing::default();
    let account = |state| Account {
        state,
        ..serde_json::from_value(serde_json::json!({
            "id": "demo-1", "protocol": "demo", "label": "", "display_name": null, "state": {"state": "online"},
        }))
        .unwrap()
    };
    let online = account(AccountState::Online);
    let bridges = |connected| vec![BridgeState { network: "whatsapp".into(), connected, ..Default::default() }];
    let closed = |reason: &str| Chat { closed: Some(Closed { reason: reason.into(), until: None, remedy: None }), ..Default::default() };
    let row = Row { created: NOW, ..a_row("c", "local-1") };
    let hold = |code, at| Gate::Hold { code, at };
    let refused = |code, retry| Gate::Fail { code, detail: None, retry };
    let gone = Outgoing::Media(OutgoingMedia { path: "/nowhere/at/all".into(), ..Default::default() });
    let bridged = Chat { network: Some("whatsapp".into()), ..Default::default() };
    let slow = |next_send| Chat { limits: Some(ChatLimits { next_send, ..Default::default() }), ..Default::default() };
    let was_down = Row { phase: SendPhase::Waiting, code: fail::BRIDGE_DOWN.into(), ..row.clone() };
    let later = Row { phase: SendPhase::Waiting, code: fail::UNCONFIRMED.into(), at: Some(NOW + 9), ..row.clone() };
    let margin = timing.margin;

    type Case = (&'static str, Row, Option<Account>, Chat, bool, Gate);
    let cases: Vec<Case> = vec![
        ("nothing against it", row.clone(), Some(online.clone()), Chat::default(), false, Gate::Go),
        ("no account", row.clone(), None, Chat::default(), false, Gate::End),
        (
            "too old",
            Row { created: NOW - timing.expire, ..row.clone() },
            Some(account(AccountState::Offline)),
            Chat::default(),
            false,
            refused(fail::EXPIRED, true),
        ),
        ("paused", row.clone(), Some(online.clone()), Chat::default(), true, hold(fail::OFFLINE, None)),
        ("connecting", row.clone(), Some(account(AccountState::Connecting)), closed("blocked"), false, hold(fail::OFFLINE, None)),
        ("offline", row.clone(), Some(account(AccountState::Offline)), Chat::default(), false, hold(fail::OFFLINE, None)),
        (
            "an error",
            row.clone(),
            Some(account(AccountState::Error { message: "x".into() })),
            Chat::default(),
            false,
            hold(fail::OFFLINE, None),
        ),
        ("to be linked", row.clone(), Some(account(AccountState::NeedsLogin)), Chat::default(), false, hold(fail::ACCOUNT, None)),
        ("no bridge", row.clone(), Some(online.clone()), closed("bridge"), false, hold(fail::BRIDGE_DOWN, None)),
        (
            "for the phone",
            row.clone(),
            Some(online.clone()),
            closed("phone_only"),
            false,
            Gate::Fail { code: fail::NOT_ALLOWED, detail: Some(say::PHONE_ONLY), retry: true },
        ),
        ("not a member", row.clone(), Some(online.clone()), closed("not_member"), false, refused(fail::NOT_MEMBER, true)),
        (
            "left",
            row.clone(),
            Some(online.clone()),
            Chat { membership: Membership::Left, ..Default::default() },
            false,
            refused(fail::NOT_MEMBER, true),
        ),
        ("blocked", row.clone(), Some(online.clone()), closed("blocked"), false, refused(fail::BLOCKED, true)),
        ("nobody there", row.clone(), Some(online.clone()), closed("deleted_account"), false, refused(fail::CHAT_GONE, false)),
        ("to be paid", row.clone(), Some(online.clone()), closed("needs_plan"), false, refused(fail::NEEDS_PLAN, false)),
        ("for administrators", row.clone(), Some(online.clone()), closed("admins_only"), false, refused(fail::NOT_ALLOWED, true)),
        ("a bot that waits", row.clone(), Some(online.clone()), closed("bot_not_started"), false, refused(fail::NOT_ALLOWED, true)),
        (
            "what starts it",
            Row { item: Some(plain("/start x")), ..row.clone() },
            Some(online.clone()),
            closed("bot_not_started"),
            false,
            Gate::Go,
        ),
        (
            "closed until a moment ago",
            row.clone(),
            Some(online.clone()),
            Chat { closed: Some(Closed { reason: "admins_only".into(), until: Some(NOW), remedy: None }), ..Default::default() },
            false,
            Gate::Go,
        ),
        (
            "the account waits",
            row.clone(),
            Some(Account { send_wait: Some(NOW + 5), ..online.clone() }),
            slow(Some(NOW + 7)),
            false,
            hold(fail::RATE, Some(NOW + 5 + margin)),
        ),
        ("the chat waits", later.clone(), Some(online.clone()), slow(Some(NOW + 7)), false, hold(fail::SLOW_MODE, Some(NOW + 7 + margin))),
        ("it waited", row.clone(), Some(Account { send_wait: Some(NOW), ..online.clone() }), slow(Some(NOW)), false, Gate::Go),
        ("the next try", later.clone(), Some(online.clone()), Chat::default(), false, hold(fail::UNCONFIRMED, Some(NOW + 9))),
        ("the time for it", Row { at: Some(NOW), ..later }, Some(online.clone()), Chat::default(), false, Gate::Go),
        (
            "the bridge is still away",
            was_down.clone(),
            Some(Account { bridges: bridges(false), ..online.clone() }),
            bridged.clone(),
            false,
            hold(fail::BRIDGE_DOWN, None),
        ),
        (
            "still away, and no connection",
            was_down.clone(),
            Some(account(AccountState::Offline)),
            bridged.clone(),
            false,
            hold(fail::BRIDGE_DOWN, None),
        ),
        ("the bridge is back", was_down, Some(Account { bridges: bridges(true), ..online.clone() }), bridged.clone(), false, Gate::Go),
        (
            "nothing is known of the bridge yet",
            row.clone(),
            Some(Account { bridges: bridges(false), ..online.clone() }),
            bridged,
            false,
            Gate::Go,
        ),
        ("what is not known", Row { item: None, ..row.clone() }, Some(online.clone()), Chat::default(), false, refused(fail::OTHER, false)),
        ("no file", Row { item: Some(gone), ..row }, Some(online), Chat::default(), false, refused(fail::FILE_MISSING, true)),
    ];
    for (what, row, account, chat, paused, expected) in cases {
        assert_eq!(gate(&row, account.as_ref(), Some(&chat), paused, NOW, &timing), expected, "{what}");
    }
}

#[tokio::test]
async fn prepare_runs_two_ahead_and_never_twice() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-ahead");
    let hub = hub_on(Store::in_memory(), &dir, quick());
    let mut fake = Fake::that_waits();
    fake.prepares = true;
    let fake = Arc::new(fake);
    link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
    let first = say(&hub, "ana", "first");
    // They are written while it is being sent.
    is_given(&fake, &first).await;
    let photos: Vec<Message> =
        ["1.jpg", "2.jpg", "3.jpg"].iter().map(|name| send(&hub, Outgoing::Media(photo_in(&dir, name)))).collect();
    let ahead = |m: &Message| format!("ahead of {}", m.id);
    until("two files to go up", || fake.sending().len() == 3).await;
    nothing_more().await;
    let going = fake.sending();
    assert!(going.len() == 3 && [first.id.clone(), ahead(&photos[0]), ahead(&photos[1])].iter().all(|id| going.contains(id)), "{going:?}");
    // It is said to go up once something is known of it.
    assert_eq!(phase(&hub, &photos[0]), queued());
    hub.transfer_progress("demo-1", "ana", &photos[0].id, 1, Some(5));
    assert_eq!(phase(&hub, &photos[0]).0, SendPhase::Uploading);
    fake.answer(&ahead(&photos[0]), Ok(String::new()));
    until("that to be over", || phase(&hub, &photos[0]) == queued()).await;
    // One that does not go up ahead goes in its turn.
    fake.answer(&ahead(&photos[1]), Err(anyhow!("not now")));
    fake.answer(&first.id, Ok("m1".into()));
    until("the third", || fake.sending().contains(&ahead(&photos[2]))).await;
    fake.answer(&ahead(&photos[2]), Ok(String::new()));
    for m in &photos {
        is_given(&fake, m).await;
        fake.answer(&m.id, Ok(format!("sent {}", m.id)));
    }
    all_sent(&hub).await;
    let mut prepared = fake.asked().into_iter().filter(|asked| asked.starts_with("prepare")).collect::<Vec<_>>();
    prepared.sort();
    assert_eq!(prepared, photos.iter().map(|m| format!("prepare {}", m.id)).collect::<Vec<_>>());
}

#[tokio::test]
async fn the_line_goes_when_the_chat_is_empty() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-empty", false, quick());
    let (sent, refused) = (say(&hub, "ana", "a"), say(&hub, "luis", "b"));
    assert_eq!(lock(&hub.outbox.lines).len(), 2);
    until("both", || fake.sending().len() == 2).await;
    fake.answer(&sent.id, Ok("m1".into()));
    fake.answer(&refused.id, Err(failure(fail::NOT_ALLOWED)));
    until("the lines to go", || lock(&hub.outbox.lines).is_empty()).await;
    assert!(lock(&hub.outbox.flights).is_empty() && lock(&hub.outbox.readying).is_empty());
    assert_eq!(phase(&hub, &refused).0, SendPhase::Failed);
}

// ---- A start -------------------------------------------------------------------

/// What a run of the service left behind: a store with an account, which says
/// whether it knows messages by their tokens.
fn left_behind(dir: &Folder, token: bool) -> Store {
    let store = Store::open(&dir.join("test.db")).unwrap();
    let account: Account = serde_json::from_value(serde_json::json!({
        "id": "demo-1", "protocol": "demo", "label": "", "display_name": null, "state": {"state": "offline"},
    }))
    .unwrap();
    store.save_account(&account).unwrap();
    let caps: Vec<String> = token.then(|| cap::SEND_TOKEN.to_string()).into_iter().collect();
    store.save_account_caps("demo-1", &caps, &AccountLimits::default(), None).unwrap();
    store
}

#[tokio::test]
async fn a_restart_keeps_order_and_ids() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-restart");
    let hub = hub_on(left_behind(&dir, true), &dir, quick());
    let before = connected(&hub, true);
    let sent: Vec<Message> = ["a", "b", "c"].iter().map(|body| say(&hub, "ana", body)).collect();
    is_given(&before, &sent[0]).await;

    let hub = hub_on(left_behind(&dir, true), &dir, quick());
    hub.resume_outbox();
    // Nothing is sent before the account is connected.
    nothing_more().await;
    assert_eq!(phase(&hub, &sent[1]), queued());
    let fake = connected(&hub, true);
    hub.kick_account(None);
    for m in &sent {
        is_given(&fake, m).await;
        fake.answer(&m.id, Ok(format!("sent {}", m.id)));
    }
    all_sent(&hub).await;
    assert_eq!(tokens(&fake), sent.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
    assert_eq!(kept(&hub, "ana"), sent.iter().map(|m| format!("sent {}", m.id)).collect::<Vec<_>>());
}

/// A row that was being sent when the service ended, and its message.
fn was_sending(store: &Store) -> Message {
    let mut row = a_row("ana", "local-1-1");
    row.created = now_ms();
    row.go(SendPhase::Sending);
    let of_row = Message { send: Some(row.state()), status: Delivery::Pending, ..echo("ana", "local-1-1", Content::Deleted, None) };
    let m = Message { content: Content::Text { body: "local-1-1".into() }, ..of_row };
    store.outbox_push(&mut [row], std::slice::from_ref(&m)).unwrap();
    m
}

#[tokio::test]
async fn sending_at_a_restart_is_tried_again_with_the_same_id() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-restart-token");
    let store = left_behind(&dir, true);
    let m = was_sending(&store);
    let hub = hub_on(store, &dir, quick());
    hub.resume_outbox();
    assert_eq!(phase(&hub, &m), waits(fail::UNCONFIRMED));
    let fake = connected(&hub, true);
    hub.kick_account(None);
    is_given(&fake, &m).await;
    assert_eq!(tokens(&fake), ["local-1-1"]);
}

#[tokio::test]
async fn sending_at_a_restart_without_a_token_fails_and_can_be_retried() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-restart-plain");
    let store = left_behind(&dir, false);
    let m = was_sending(&store);
    let hub = hub_on(store, &dir, quick());
    hub.resume_outbox();
    let failed = now_of(&hub, &m);
    assert_eq!((failed.status, failed.error.as_deref()), (Delivery::Failed, Some(sentence(fail::UNCONFIRMED))));
    let fake = connected(&hub, false);
    hub.kick_account(None);
    nothing_more().await;
    assert!(fake.sending().is_empty() && failed.send.unwrap().retry);
    hub.retry("demo-1", "ana", &m.id).unwrap();
    is_given(&fake, &m).await;
}

#[tokio::test]
async fn old_pending_rows_become_failed_with_retry() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-restart-old");
    let store = left_behind(&dir, true);
    let old = |id: &str, content| Message { status: Delivery::Pending, ts: 1_000, ..echo("ana", id, content, None) };
    let text = old("local-1-1", Content::Text { body: "from an earlier version".into() });
    let lost = old("local-1-2", Content::Media(Media { path: Some("/nowhere/at/all.jpg".into()), ..Default::default() }));
    // One that its network has, and says so itself.
    let theirs = old("m1", Content::Text { body: "x".into() });
    store.save_messages(&[text.clone(), lost.clone(), theirs.clone()]).unwrap();
    let hub = hub_on(store, &dir, quick());
    hub.resume_outbox();
    let send = |m: &Message| now_of(&hub, m).send.map(|send| (send.phase, send.code, send.retry));
    assert_eq!(send(&text), Some((SendPhase::Failed, fail::UNCONFIRMED.to_string(), true)));
    assert_eq!(send(&lost), Some((SendPhase::Failed, fail::OTHER.to_string(), false)));
    assert_eq!((send(&theirs), now_of(&hub, &theirs).status), (None, Delivery::Pending));
    // None goes by itself.
    let fake = connected(&hub, true);
    hub.kick_account(None);
    nothing_more().await;
    assert!(fake.sending().is_empty());
    hub.retry("demo-1", "ana", &text.id).unwrap();
    is_given(&fake, &text).await;
}

#[tokio::test]
async fn a_far_wait_does_not_hold_the_service() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-idle", true, quick());
    let is_busy = || hub.is_busy(Duration::ZERO);
    assert!(!is_busy());
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    assert!(is_busy());
    let wait = |minutes| SendFailed { code: fail::RATE, detail: None, retry_at: Some(now_ms() + minutes * MINUTE) };
    fake.answer(&sent.id, Err(wait(60).into()));
    until("it to wait", || phase(&hub, &sent) == waits(fail::RATE)).await;
    assert!(!is_busy());
    // One that goes in a moment is waited for.
    hub.send_wait("demo-1", None);
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Err(wait(1).into()));
    until("it to wait", || phase(&hub, &sent) == waits(fail::RATE)).await;
    assert!(is_busy());
    // Without a connection nobody knows when.
    hub.send_wait("demo-1", None);
    hub.account_state("demo-1", AccountState::Offline);
    until("it to wait", || phase(&hub, &sent) == waits(fail::OFFLINE)).await;
    assert!(!is_busy());
}

// ---- What became of it ----------------------------------------------------------

#[test]
fn every_code_has_a_verdict_and_a_sentence() {
    use Verdict::*;
    const NOW: Timestamp = 1_000_000;
    let timing = Timing::default();
    let known = Known { attempts: 2, online: true, token: true, again: false };
    let mut sentences = HashSet::new();
    for code in CODES {
        assert!(!sentence(code).is_empty() && sentences.insert(sentence(code)), "{code}");
        let failed = SendFailed { code, detail: None, retry_at: None };
        let told = SendFailed { retry_at: Some(NOW + 7), ..failed.clone() };
        let verdict = |failed: &SendFailed, known| verdict(failed, known, NOW, &timing);
        let next = Wait { at: Some(NOW + timing.retry[1]), counts: true };
        let for_good = Fail { retry: true };
        // With a token, and without.
        let (expected, plain) = match code {
            fail::OFFLINE => [Wait { at: Some(NOW + timing.offline), counts: false }; 2].into(),
            fail::RATE | fail::SLOW_MODE => {
                assert_eq!(verdict(&told, known), Wait { at: Some(NOW + 7 + timing.margin), counts: false });
                [Wait { at: Some(NOW + timing.rate + timing.margin), counts: false }; 2].into()
            }
            fail::UNCONFIRMED | fail::ENCRYPTION | fail::UPLOAD => (next, for_good),
            fail::BRIDGE_DOWN => {
                assert_eq!(verdict(&failed, Known { again: true, ..known }), for_good);
                [Wait { at: None, counts: true }; 2].into()
            }
            fail::CHAT_GONE | fail::ACCOUNT | fail::NEEDS_PLAN => [Fail { retry: false }; 2].into(),
            _ => [for_good; 2].into(),
        };
        assert_eq!(verdict(&failed, known), expected, "{code}");
        assert_eq!(verdict(&failed, Known { token: false, ..known }), plain, "{code}");
    }
    let offline = SendFailed { code: fail::OFFLINE, detail: None, retry_at: None };
    assert_eq!(verdict(&offline, Known { online: false, ..known }, NOW, &timing), Wait { at: None, counts: false });
    // Each further try comes later, up to a point.
    let after = |attempts| timing.next_try(attempts, 0);
    assert_eq!([1, 2, 3, 4, 5, 500].map(after), [2_000, 5_000, 15_000, 60_000, 300_000, 300_000]);
}

#[test]
fn an_error_is_told_apart() {
    let of = |error: anyhow::Error, online| {
        let failed = reason(&error, online);
        (failed.code, failed.detail.unwrap_or_default(), failed.retry_at.is_some())
    };
    assert_eq!(of(anyhow!("x"), true), (fail::UNCONFIRMED, "x".into(), false));
    assert_eq!(of(anyhow!("x"), false), (fail::OFFLINE, "x".into(), false));
    // One with a name of its own is what it says, whatever is around it.
    assert_eq!(of(failure(fail::TOO_LONG).context("sending"), false).0, fail::TOO_LONG);
    assert_eq!(of(Refused("not here".into()).into(), true).0, fail::NOT_ALLOWED);
    let wait = reason(&RetryAfter(Duration::from_secs(60)).into(), true);
    assert_eq!(wait.code, fail::RATE);
    assert!((55_000..=60_000).contains(&(wait.retry_at.unwrap() - now_ms())));
    assert!(of(RetryAfter(Duration::MAX).into(), true).2);
}

#[tokio::test]
async fn an_untyped_error_while_offline_waits() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-untyped", false, quick());
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    hub.account_state("demo-1", AccountState::Offline);
    fake.answer(&sent.id, Err(anyhow!("broken pipe")));
    until("it to wait", || phase(&hub, &sent) == waits(fail::OFFLINE)).await;
    let now = now_of(&hub, &sent);
    assert_eq!((now.status, now.error, now.send.unwrap().at), (Delivery::Pending, None, None));
    hub.account_state("demo-1", AccountState::Online);
    is_given(&fake, &sent).await;
}

#[tokio::test]
async fn a_wait_of_the_account_holds_every_chat() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-rate", false, quick());
    let first = say(&hub, "ana", "a");
    is_given(&fake, &first).await;
    let until_then = now_ms() + 5 * MINUTE;
    fake.answer(&first.id, Err(SendFailed { code: fail::RATE, detail: None, retry_at: Some(until_then) }.into()));
    until("it to wait", || phase(&hub, &first) == waits(fail::RATE)).await;
    let wait = || hub.account("demo-1").unwrap().send_wait;
    until("the account to wait", || wait() == Some(until_then)).await;
    let other = say(&hub, "luis", "b");
    until("the other to wait", || phase(&hub, &other) == waits(fail::RATE)).await;
    assert_eq!(now_of(&hub, &other).send.unwrap().at, Some(until_then + quick().margin));
    nothing_more().await;
    assert!(fake.sending().is_empty());
    let mut events = hub.subscribe();
    hub.send_wait("demo-1", None);
    let told = told(&mut events, |e| if let Event::Account { account } = e { Some(account.send_wait) } else { None });
    assert_eq!((told, wait()), (vec![None], None));
    until("both to go", || fake.sending().len() == 2).await;
}

#[tokio::test]
async fn slow_mode_moves_next_send() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-slow", false, quick());
    ana(&hub, |chat| chat.limits = Some(ChatLimits { slow_mode: Some(300), ..Default::default() }));
    let next_send = || hub.get_chat("demo-1", "ana").unwrap().limits.unwrap().next_send;
    let first = say(&hub, "ana", "a");
    is_given(&fake, &first).await;
    assert_eq!(next_send(), None);
    let start = now_ms();
    fake.answer(&first.id, Ok("m1".into()));
    until("the chat to be slow", || next_send().is_some()).await;
    let next = next_send().unwrap();
    assert!((start + 5 * MINUTE..=now_ms() + 5 * MINUTE).contains(&next));
    let second = say(&hub, "ana", "b");
    until("the second to wait", || phase(&hub, &second) == waits(fail::SLOW_MODE)).await;
    assert_eq!(now_of(&hub, &second).send.unwrap().at, Some(next + quick().margin));
    // The network lets it go before that.
    ana(&hub, |chat| chat.limits = Some(ChatLimits { slow_mode: Some(300), next_send: Some(1), ..Default::default() }));
    is_given(&fake, &second).await;
    // And knows better how long it is.
    let theirs = now_ms() + 9 * MINUTE;
    fake.answer(&second.id, Err(SendFailed { code: fail::SLOW_MODE, detail: None, retry_at: Some(theirs) }.into()));
    until("the chat to be slow", || next_send() == Some(theirs)).await;
    assert_eq!(phase(&hub, &second), waits(fail::SLOW_MODE));
}

#[tokio::test]
async fn the_echo_before_the_return_leaves_one_row() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-echo", true, quick());
    let sent = say(&hub, "ana", "hello");
    is_given(&fake, &sent).await;
    let mut events = hub.subscribe();
    hub.upsert_message(echo("ana", "m1", Content::Text { body: "hello".into() }, Some(&sent)), false);
    assert!(row_of(&hub, &sent).unwrap().done.is_some());
    fake.answer(&sent.id, Ok("m1".into()));
    all_sent(&hub).await;
    assert_eq!((kept(&hub, "ana"), tokens(&fake).len()), (vec!["m1".to_string()], 1));
    assert_eq!(told_messages(&mut events), [format!("m1 for {}", sent.id), format!("no {}", sent.id)]);
    is_sent(&hub, &sent).await;
}

/// An album of two pictures, and the messages that stand for it.
async fn an_album(hub: &Hub, fake: &Fake, dir: &Folder) -> [Message; 2] {
    let items = ["1.jpg", "2.jpg"].map(|name| photo_in(dir, name)).to_vec();
    let first = send(hub, Outgoing::Album { items });
    is_given(fake, &first).await;
    let parts = lock(&hub.store).messages("demo-1", "ana", None, 50).unwrap().0;
    parts.try_into().unwrap()
}

fn with_albums(name: &str, timing: Timing) -> (Arc<Hub>, Arc<Fake>, Folder) {
    let (hub, fake, dir) = queue_with(name, true, timing);
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_PHOTO.into(), cap::SEND_ALBUM.into(), cap::SEND_FILE.into()]));
    (hub, fake, dir)
}

#[tokio::test]
async fn an_album_is_done_when_all_parts_are() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = with_albums("queue-album", quick());
    let [first, second] = an_album(&hub, &fake, &dir).await;
    assert_eq!((first.album.as_ref(), second.album.as_ref()), (Some(&first.id), Some(&first.id)));
    let Outgoing::Album { items } = lock(&fake.given)[0].0.clone() else { panic!() };
    assert_eq!(items.iter().map(|file| file.local_id.clone().unwrap()).collect::<Vec<_>>(), [first.id.clone(), second.id.clone()]);
    fake.answer(&first.id, Ok("a1".into()));
    is_sent(&hub, &first).await;
    assert!(row_of(&hub, &first).unwrap().done.is_none() && now_of(&hub, &second).send.is_some());
    hub.send_outcome("demo-1", "ana", &second.id, Some("a2"), None);
    all_sent(&hub).await;
    assert!(row_of(&hub, &first).unwrap().done.is_some());
    assert_eq!((kept(&hub, "ana"), tokens(&fake).len()), (vec!["a1".to_string(), "a2".into()], 1));
    is_sent(&hub, &second).await;
}

#[tokio::test]
async fn a_missing_part_can_be_retried_with_the_same_ids() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = with_albums("queue-album-part", quick());
    let [first, second] = an_album(&hub, &fake, &dir).await;
    fake.answer(&first.id, Ok("a1".into()));
    let failed = is_failed(&hub, &second).await.send.unwrap();
    assert_eq!((failed.code.as_str(), failed.retry), (fail::UNCONFIRMED, true));
    is_sent(&hub, &first).await;
    hub.retry("demo-1", "ana", &second.id).unwrap();
    is_given(&fake, &first).await;
    let given = lock(&fake.given).clone();
    assert_eq!((given.len(), &given[0]), (2, &given[1]));
    // What had arrived is the same one still.
    is_sent(&hub, &first).await;
    fake.answer(&first.id, Ok("a1".into()));
    hub.upsert_message(Message { content: second.content.clone(), ..echo("ana", "a2", Content::Deleted, Some(&second)) }, false);
    all_sent(&hub).await;
    is_sent(&hub, &second).await;
    assert_eq!(kept(&hub, "ana"), ["a1", "a2"]);
}

/// A message that was sent, and that its network refuses after all.
async fn refused_late(name: &str, token: bool) -> (Arc<Hub>, Arc<Fake>, Folder, Message) {
    let (hub, fake, dir) = queue_with(name, token, quick());
    let sent = say(&hub, "ana", "hello");
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
    all_sent(&hub).await;
    let failed = SendFailed { code: fail::NOT_ALLOWED, detail: None, retry_at: None };
    hub.send_outcome("demo-1", "ana", &sent.id, Some("m1"), Some(failed));
    (hub, fake, dir, sent)
}

#[tokio::test]
async fn a_late_failure_reopens_the_row() {
    let _guard = lock(&ENV);
    let (hub, _fake, _dir, sent) = refused_late("queue-late", true).await;
    let now = now_of(&hub, &sent);
    assert_eq!((now.id.as_str(), now.status, now.error.as_deref()), ("m1", Delivery::Failed, Some(sentence(fail::NOT_ALLOWED))));
    let row = row_of(&hub, &sent).unwrap();
    assert_eq!((row.phase, row.done, row.retry), (SendPhase::Failed, None, true));
    // Said twice it is no news.
    let mut events = hub.subscribe();
    let again = SendFailed { code: fail::NOT_ALLOWED, detail: None, retry_at: None };
    hub.send_outcome("demo-1", "ana", &sent.id, Some("m1"), Some(again));
    assert!(told_messages(&mut events).is_empty());
}

#[tokio::test]
async fn its_retry_moves_the_message_to_the_new_id() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir, sent) = refused_late("queue-late-retry", true).await;
    hub.retry("demo-1", "ana", "m1").unwrap();
    is_given(&fake, &sent).await;
    assert_eq!(kept(&hub, "ana"), ["m1"]);
    fake.answer(&sent.id, Ok("m2".into()));
    all_sent(&hub).await;
    assert_eq!((kept(&hub, "ana"), tokens(&fake)), (vec!["m2".to_string()], vec![sent.id.clone(); 2]));
    // Whoever knows it by its first id finds it.
    assert_eq!(hub.get_message("demo-1", "ana", "m1").unwrap().id, "m2");
    is_sent(&hub, &sent).await;
}

fn scheduled(hub: &Hub, at: Timestamp) -> Message {
    ana(hub, |chat| chat.caps = Some(vec![cap::SEND_TEXT.into(), cap::SEND_SCHEDULE.into()]));
    hub.send("demo-1", "ana", plain("later"), SendOptions { at: Some(at), ..Default::default() }, false).unwrap()
}

#[tokio::test]
async fn a_scheduled_send_keeps_waiting_under_its_new_id() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-schedule", true, quick());
    let at = now_ms() + 60 * MINUTE;
    let sent = scheduled(&hub, at);
    is_given(&fake, &sent).await;
    assert_eq!(lock(&fake.given)[0].1.at, Some(at));
    fake.answer(&sent.id, Ok("s1".into()));
    until("the network to hold it", || kept(&hub, "ana") == ["s1"]).await;
    let held = now_of(&hub, &sent);
    let send = held.send.clone().unwrap();
    assert_eq!((held.status, send.phase, send.at, held.error), (Delivery::Pending, SendPhase::Scheduled, Some(at), None));
    assert_eq!(row_of(&hub, &sent).unwrap().done, None);
    // It holds nothing back.
    let next = say(&hub, "ana", "now");
    is_given(&fake, &next).await;
}

#[tokio::test]
async fn done_rows_go_after_a_day() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-forget", true, quick());
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
    hub.forget_sent(now_ms() + quick().settle - MINUTE);
    assert!(row_of(&hub, &sent).is_some());
    hub.forget_sent(now_ms() + quick().settle + MINUTE);
    assert!(row_of(&hub, &sent).is_none() && kept(&hub, "ana") == ["m1"]);
    assert_eq!(Timing::default().settle, 24 * 60 * MINUTE);
    // Then only its message can say that it failed.
    let failed = SendFailed { code: fail::NOT_ALLOWED, detail: None, retry_at: None };
    hub.send_outcome("demo-1", "ana", &sent.id, Some("m1"), Some(failed));
    assert_eq!(phase(&hub, &sent), (SendPhase::Failed, fail::NOT_ALLOWED.to_string()));
}

#[tokio::test]
async fn offline_while_the_state_is_online_is_tried_again() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-online", false, quick());
    let sent = say(&hub, "ana", "a");
    for _ in 0..2 {
        is_given(&fake, &sent).await;
        // The connection breaks before its account says so.
        fake.answer(&sent.id, Err(failure(fail::OFFLINE)));
        until("it to wait", || phase(&hub, &sent) == waits(fail::OFFLINE)).await;
        let send = now_of(&hub, &sent).send.unwrap();
        assert!(send.at.is_some() && send.attempts == 0);
    }
    is_given(&fake, &sent).await;
    assert_eq!(now_of(&hub, &sent).send.unwrap().attempts, 1);
}

/// A chat behind a bridge, which goes away while a message is sent. `after`:
/// what is answered once it is back.
async fn over_a_bridge(name: &str) -> (Arc<Hub>, Arc<Fake>, Folder, Message) {
    let (hub, fake, dir) = queue_with(name, true, quick());
    crate::hub::tests::set(&hub, serde_json::json!({"accounts":{"whatsapp":"matrix"}})).await.unwrap();
    ana(&hub, |chat| chat.network = Some("whatsapp".into()));
    bridge(&hub, true);
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    bridge(&hub, false);
    fake.answer(&sent.id, Err(failure(fail::BRIDGE_DOWN)));
    until("it to wait", || phase(&hub, &sent) == waits(fail::BRIDGE_DOWN)).await;
    (hub, fake, dir, sent)
}

fn bridge(hub: &Hub, connected: bool) {
    hub.account_bridges("demo-1", vec![BridgeState { network: "whatsapp".into(), connected, ..Default::default() }]);
}

#[tokio::test]
async fn a_waiting_portal_message_can_only_leave_on_its_original_route() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir, sent) = over_a_bridge("queue-inactive").await;
    let choose = |mode: &str| crate::hub::tests::set(&hub, serde_json::json!({"accounts": {"whatsapp": mode}}));
    choose("bridge").await.unwrap();
    bridge(&hub, true);
    nothing_more().await;
    assert!(fake.sending().is_empty());
    assert_eq!(tokens(&fake), [sent.id.clone()]);
    choose("matrix").await.unwrap();
    is_given(&fake, &sent).await;
    // The user cannot switch again while the network is still sending.
    assert!(choose("arton").await.is_err());
    assert_eq!(hub.whatsapp_mode(), WhatsappMode::Matrix);
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
    assert_eq!(tokens(&fake), [sent.id.clone(), sent.id.clone()]);
}

#[tokio::test]
async fn a_bridge_that_is_back_gets_one_more_try() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir, sent) = over_a_bridge("queue-bridge").await;
    nothing_more().await;
    assert_eq!((fake.sending().len(), tokens(&fake).len()), (0, 1));
    bridge(&hub, true);
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
}

#[tokio::test]
async fn the_second_one_fails() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir, sent) = over_a_bridge("queue-bridge-again").await;
    bridge(&hub, true);
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Err(failure(fail::BRIDGE_DOWN)));
    let failed = is_failed(&hub, &sent).await;
    assert_eq!((failed.error.as_deref(), failed.send.unwrap().retry), (Some(sentence(fail::BRIDGE_DOWN)), true));
    // The user begins anew.
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Err(failure(fail::BRIDGE_DOWN)));
    is_given(&fake, &sent).await;
    assert_eq!(tokens(&fake).len(), 4);
}

#[tokio::test]
async fn a_refusal_of_the_other_network_is_final() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-bridge-refused", true, quick());
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Err(failure(fail::BRIDGE_REFUSED)));
    let failed = is_failed(&hub, &sent).await;
    // In the words of the bridge.
    assert_eq!((failed.error.as_deref(), failed.send.unwrap().retry), (Some("because of bridge_refused"), true));
    nothing_more().await;
    assert_eq!(tokens(&fake).len(), 1);
}

#[tokio::test]
async fn two_ids_for_one_row_are_two_messages() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-two-ids", true, quick());
    let sent = say(&hub, "ana", "hello");
    is_given(&fake, &sent).await;
    hub.upsert_message(echo("ana", "m1", Content::Text { body: "hello".into() }, Some(&sent)), false);
    fake.answer(&sent.id, Ok("m2".into()));
    all_sent(&hub).await;
    until("both messages", || kept(&hub, "ana").len() == 2).await;
    for id in ["m1", "m2"] {
        let m = hub.get_message("demo-1", "ana", id).unwrap();
        assert_eq!((m.id.as_str(), m.content.preview().as_str(), m.status, m.send), (id, "hello", Delivery::Sent, None));
    }
}

// ---- What the user does about it ----------------------------------------------------

#[tokio::test]
async fn retry_goes_to_the_head_with_the_same_id() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-retry", true, quick());
    let (first, second, third) = (say(&hub, "ana", "a"), say(&hub, "ana", "b"), say(&hub, "ana", "c"));
    is_given(&fake, &first).await;
    fake.answer(&first.id, Err(failure(fail::NOT_ALLOWED)));
    is_given(&fake, &second).await;
    let again = hub.retry("demo-1", "ana", &first.id).unwrap();
    assert_eq!((again.id, again.status, again.error, again.send.unwrap().phase), (first.id.clone(), Delivery::Pending, None, SendPhase::Queued));
    // One that is on its way stays that.
    hub.retry("demo-1", "ana", &second.id).unwrap();
    fake.answer(&second.id, Ok("m2".into()));
    is_given(&fake, &first).await;
    fake.answer(&first.id, Ok("m1".into()));
    is_given(&fake, &third).await;
    assert_eq!(tokens(&fake), [&first, &second, &first, &third].map(|m| m.id.clone()));
    let refused = hub.retry("demo-1", "ana", "m1").unwrap_err();
    assert_eq!(refused.to_string(), say::ALREADY_SENT);
}

#[tokio::test]
async fn retry_does_not_jump_slow_mode() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-retry-slow", true, quick());
    let next_send = now_ms() + 5 * MINUTE;
    ana(&hub, |chat| chat.limits = Some(ChatLimits { slow_mode: Some(300), next_send: Some(next_send), ..Default::default() }));
    let sent = say(&hub, "ana", "a");
    until("it to wait", || phase(&hub, &sent) == waits(fail::SLOW_MODE)).await;
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    until("it to wait again", || phase(&hub, &sent) == waits(fail::SLOW_MODE)).await;
    assert!(tokens(&fake).is_empty());
}

#[tokio::test]
async fn an_old_failed_row_can_be_retried() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-retry-old", true, quick());
    let old = Message {
        status: Delivery::Failed,
        error: Some("x".into()),
        reply_to: Some("m0".into()),
        ts: 1_000,
        ..echo("ana", "local-9-9", Content::Text { body: "years ago".into() }, None)
    };
    seed(&hub, old.clone());
    assert_eq!(row_of(&hub, &old), None);
    let again = hub.handle(Request::RetrySend { account: "demo-1".into(), chat: "ana".into(), message: old.id.clone() }).await;
    assert!(matches!(again, Reply::Sent { message } if message.id == old.id && message.error.is_none()));
    is_given(&fake, &old).await;
    let (item, options) = lock(&fake.given)[0].clone();
    assert_eq!((item, options.local_id, options.reply_to), (plain("years ago"), Some(old.id.clone()), Some("m0".into())));
    fake.answer(&old.id, Ok("m1".into()));
    is_sent(&hub, &old).await;
    assert_eq!(kept(&hub, "ana"), ["m1"]);
}

#[tokio::test]
async fn send_now_uses_the_same_local_id() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-send-now", true, quick());
    let sent = scheduled(&hub, now_ms() + 60 * MINUTE);
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Ok("s1".into()));
    until("the network to hold it", || kept(&hub, "ana") == ["s1"]).await;
    hub.retry("demo-1", "ana", "s1").unwrap();
    is_given(&fake, &sent).await;
    assert_eq!((tokens(&fake), lock(&fake.given)[1].1.at), (vec![sent.id.clone(); 2], None));
    fake.answer(&sent.id, Ok("m1".into()));
    all_sent(&hub).await;
    assert_eq!(kept(&hub, "ana"), ["m1"]);
    is_sent(&hub, &sent).await;

    // One that was scheduled elsewhere is known by the id its network gave it.
    let send = SendState { phase: SendPhase::Scheduled, at: Some(now_ms() + 60 * MINUTE), ..Default::default() };
    let theirs = Message { status: Delivery::Pending, send: Some(send), ..echo("ana", "s2", Content::Text { body: "from the phone".into() }, None) };
    hub.upsert_message(theirs, false);
    hub.retry("demo-1", "ana", "s2").unwrap();
    until("the network to be given it", || fake.sending() == ["s2"]).await;
    fake.answer("s2", Ok("m2".into()));
    all_sent(&hub).await;
    assert_eq!(kept(&hub, "ana"), ["m1", "m2"]);
}

#[tokio::test]
async fn trying_again_keeps_the_time_that_was_chosen() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-retry-later", true, quick());
    let at = now_ms() + 60 * MINUTE;
    // One that waits here, and that no network holds yet.
    hub.account_state("demo-1", AccountState::Offline);
    let sent = scheduled(&hub, at);
    until("it to wait", || phase(&hub, &sent) == waits(fail::OFFLINE)).await;
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    hub.account_state("demo-1", AccountState::Online);
    is_given(&fake, &sent).await;
    // One that failed.
    fake.answer(&sent.id, Err(failure(fail::OTHER)));
    is_failed(&hub, &sent).await;
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    is_given(&fake, &sent).await;
    let times = || lock(&fake.given).iter().map(|(_, options)| options.at).collect::<Vec<_>>();
    assert_eq!((tokens(&fake), times()), (vec![sent.id.clone(); 2], vec![Some(at); 2]));

    // When the time has passed there is nothing left to wait for.
    fake.answer(&sent.id, Err(failure(fail::OTHER)));
    is_failed(&hub, &sent).await;
    let mut row = row_of(&hub, &sent).unwrap();
    row.options.at = Some(now_ms() - 1);
    lock(&hub.store).outbox_save(&row).unwrap();
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    is_given(&fake, &sent).await;
    assert_eq!(times().last(), Some(&None));
}

async fn delete(hub: &Hub, id: &str, for_everyone: bool) -> Result<(), String> {
    let request = Request::DeleteMessage { account: "demo-1".into(), chat: "ana".into(), message: id.into(), for_everyone };
    match hub.handle(request).await {
        Reply::Ok => Ok(()),
        Reply::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn discard_removes_row_message_and_file() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = with_albums("queue-discard", quick());
    hub.account_state("demo-1", AccountState::Offline);
    let photo = photo_in(&dir, "photo.jpg");
    let sent = send(&hub, Outgoing::Media(photo.clone()));
    let copy = outgoing_of(&hub, &sent, "photo.jpg");
    until("the copy", || copy.is_file()).await;
    let mut events = hub.subscribe();
    delete(&hub, &sent.id, true).await.unwrap();
    assert_eq!(told_messages(&mut events), [format!("no {}", sent.id)]);
    assert!(row_of(&hub, &sent).is_none() && kept(&hub, "ana").is_empty());
    assert!(!copy.exists() && !copy.parent().unwrap().exists() && Path::new(&photo.path).is_file());

    // An album goes as a whole, whichever of its parts that is asked of.
    let items = ["1.jpg", "2.jpg"].map(|name| photo_in(&dir, name)).to_vec();
    send(&hub, Outgoing::Album { items });
    let parts = kept(&hub, "ana");
    assert_eq!(parts.len(), 2);
    delete(&hub, &parts[1], false).await.unwrap();
    assert!(kept(&hub, "ana").is_empty() && lock(&hub.store).outbox_open().unwrap().is_empty());
    hub.account_state("demo-1", AccountState::Online);
    nothing_more().await;
    assert!(fake.sending().is_empty());
}

#[tokio::test]
async fn an_id_is_free_again_once_its_upload_was_stopped() {
    let _guard = lock(&ENV);
    let dir = scratch("queue-discard-upload");
    let hub = hub_on(Store::in_memory(), &dir, quick());
    let mut fake = Fake::that_waits();
    fake.prepares = true;
    let fake = Arc::new(fake);
    link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
    ana(&hub, |_| {});
    let photo = photo_in(&dir, "photo.jpg");
    let first = say(&hub, "ana", "first");
    let ahead = "ahead of local-mine".to_string();
    for _ in 0..2 {
        // It goes up ahead each time, and is taken back meanwhile.
        ask(&hub, Outgoing::Media(photo.clone()), named("local-mine")).await.unwrap();
        until("the file to go up", || fake.sending().contains(&ahead)).await;
        delete(&hub, "local-mine", true).await.unwrap();
        until("that to be over", || lock(&hub.outbox.flights).len() == 1).await;
        assert!(!fake.sending().contains(&ahead));
    }
    // The same when it is its turn, as long as not all of it left.
    fake.answer(&first.id, Ok("m1".into()));
    all_sent(&hub).await;
    let sent = ask(&hub, Outgoing::Media(photo.clone()), named("local-mine")).await.unwrap();
    until("the network to be given it", || fake.sending().contains(&sent.id)).await;
    hub.transfer_progress("demo-1", "ana", &sent.id, 1, Some(5));
    delete(&hub, "local-mine", true).await.unwrap();
    assert_eq!(kept(&hub, "ana"), ["m1"]);
    ask(&hub, plain("another"), named("local-mine")).await.unwrap();
}

#[tokio::test]
async fn discard_is_refused_while_sending() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-discard-sending", true, quick());
    let sent = say(&hub, "ana", "a");
    is_given(&fake, &sent).await;
    assert_eq!(delete(&hub, &sent.id, true).await.unwrap_err(), BEING_SENT);
    assert_eq!(kept(&hub, "ana"), std::slice::from_ref(&sent.id));
    fake.answer(&sent.id, Ok("m1".into()));
    is_sent(&hub, &sent).await;
}

#[tokio::test]
async fn discard_of_a_scheduled_message_asks_the_network() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-discard-later", true, quick());
    let sent = scheduled(&hub, now_ms() + 60 * MINUTE);
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Ok("s1".into()));
    until("the network to hold it", || kept(&hub, "ana") == ["s1"]).await;
    *lock(&fake.fails) = Some("take back");
    assert_eq!(delete(&hub, "s1", false).await.unwrap_err(), "not now");
    assert_eq!(kept(&hub, "ana"), ["s1"]);
    *lock(&fake.fails) = None;
    delete(&hub, "s1", false).await.unwrap();
    assert!(kept(&hub, "ana").is_empty() && row_of(&hub, &sent).is_none());
    assert_eq!(fake.asked().iter().filter(|asked| *asked == "take back ana/s1 false").count(), 2);
}

#[tokio::test]
async fn as_file_is_a_new_message() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-as-file", true, quick());
    let photo = OutgoingMedia { caption: Some("Sunset".into()), ..photo_in(&dir, "photo.jpg") };
    let sent = send(&hub, Outgoing::Media(photo));
    is_given(&fake, &sent).await;
    fake.answer(&sent.id, Err(failure(fail::BAD_MEDIA)));
    is_failed(&hub, &sent).await;
    let resend = Request::Resend { account: "demo-1".into(), chat: "ana".into(), message: sent.id.clone(), as_file: true };
    let Reply::Sent { message: again } = hub.handle(resend).await else { panic!() };
    assert_ne!(again.id, sent.id);
    assert_eq!(kept(&hub, "ana"), std::slice::from_ref(&again.id));
    assert!(row_of(&hub, &sent).is_none());
    is_given(&fake, &again).await;
    let Outgoing::Media(file) = lock(&fake.given)[1].0.clone() else { panic!() };
    assert_eq!((file.kind, file.quality, file.caption.as_deref()), (MediaKind::File, MediaQuality::Original, Some("Sunset")));
    assert!(Path::new(&file.path).is_file() && file.path.ends_with("/photo.jpg"));
}

#[tokio::test]
async fn retry_after_expiry_gets_a_new_day() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-expiry", true, Timing { expire: 200, ..quick() });
    hub.account_state("demo-1", AccountState::Offline);
    let sent = say(&hub, "ana", "a");
    until("it to wait", || phase(&hub, &sent) == waits(fail::OFFLINE)).await;
    tokio::time::sleep(Duration::from_millis(220)).await;
    // It is not sent any more by itself, whatever comes back.
    hub.account_state("demo-1", AccountState::Online);
    let failed = is_failed(&hub, &sent).await;
    assert_eq!(failed.error.as_deref(), Some(sentence(fail::EXPIRED)));
    let created = row_of(&hub, &sent).unwrap().created;
    hub.retry("demo-1", "ana", &sent.id).unwrap();
    is_given(&fake, &sent).await;
    assert!(row_of(&hub, &sent).unwrap().created >= created + 200);
    assert_eq!(Timing::default().expire, 24 * 60 * MINUTE);
}

#[tokio::test]
async fn retry_without_a_token_finds_the_delivered_twin() {
    let _guard = lock(&ENV);
    for token in [false, true] {
        let (hub, fake, _dir) = queue_with("queue-twin", token, Timing { retry: [MINUTE; 4], ..quick() });
        let sent = say(&hub, "ana", "hello");
        is_given(&fake, &sent).await;
        fake.answer(&sent.id, Err(failure(if token { fail::OTHER } else { fail::UNCONFIRMED })));
        is_failed(&hub, &sent).await;
        // It had arrived, which the network says much later.
        hub.outbox.age();
        hub.upsert_message(echo("ana", "m1", Content::Text { body: "hello".into() }, None), false);
        assert_eq!(kept(&hub, "ana").len(), 2);
        let again = hub.retry("demo-1", "ana", &sent.id).unwrap();
        if token {
            // There the network finds out by itself.
            is_given(&fake, &sent).await;
            assert_eq!(again.id, sent.id);
        } else {
            nothing_more().await;
            assert_eq!((again.id.as_str(), kept(&hub, "ana"), tokens(&fake).len()), ("m1", vec!["m1".to_string()], 1));
        }
    }
}

#[tokio::test]
async fn leaving_fails_the_unsent() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-leave", true, quick());
    let group = |hub: &Hub, membership| {
        ana(hub, |chat| (chat.kind, chat.caps, chat.membership) = (ChatKind::Group, Some(vec![cap::CHAT_LEAVE.into(), cap::SEND_TEXT.into()]), membership));
    };
    group(&hub, Membership::Member);
    let (sending, waiting) = (say(&hub, "ana", "a"), say(&hub, "ana", "b"));
    is_given(&fake, &sending).await;
    let leaving = async {
        until("the network to be asked", || fake.asked().iter().any(|asked| asked == "leave ana false")).await;
        group(&hub, Membership::Left);
    };
    let leave = Request::LeaveChat { account: "demo-1".into(), chat: "ana".into(), delete: false };
    let (reply, ()) = tokio::join!(hub.handle(leave), leaving);
    assert!(matches!(reply, Reply::Ok));
    assert_eq!(is_failed(&hub, &waiting).await.error.as_deref(), Some(sentence(fail::NOT_MEMBER)));
    // What had left already may have arrived.
    assert_eq!(phase(&hub, &sending).0, SendPhase::Sending);
    fake.answer(&sending.id, Ok("m1".into()));
    is_sent(&hub, &sending).await;
    assert_eq!(tokens(&fake).len(), 1);
}

// ---- One door for everything ---------------------------------------------------------

async fn ask(hub: &Hub, item: Outgoing, options: SendOptions) -> Result<Message, String> {
    match hub.handle(Request::Send { account: "demo-1".into(), chat: "ana".into(), item, options }).await {
        Reply::Sent { message } => Ok(message),
        Reply::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

fn named(id: &str) -> SendOptions {
    SendOptions { local_id: Some(id.into()), ..Default::default() }
}

#[tokio::test]
async fn the_same_local_id_queues_once() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-once", true, quick());
    assert_eq!(ask(&hub, plain("a"), named("local-mine-1")).await.unwrap_err(), NO_CHAT);
    ana(&hub, |_| {});
    let sent = ask(&hub, plain("a"), named("local-mine-1")).await.unwrap();
    assert_eq!(sent.id, "local-mine-1");
    is_given(&fake, &sent).await;
    // Asked for again after a connection that broke, before it is sent and
    // after that.
    assert_eq!(ask(&hub, plain("a"), named("local-mine-1")).await.unwrap().id, sent.id);
    fake.answer(&sent.id, Ok("m1".into()));
    all_sent(&hub).await;
    assert_eq!(ask(&hub, plain("a"), named("local-mine-1")).await.unwrap().id, "m1");
    all_sent(&hub).await;
    assert_eq!((kept(&hub, "ana"), tokens(&fake)), (vec!["m1".to_string()], vec![sent.id]));
}

#[tokio::test]
async fn a_bad_local_id_is_refused() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-bad-id", true, quick());
    ana(&hub, |_| {});
    let long = format!("local-{}", "x".repeat(59));
    for bad in ["", "m1", "local-", "local-a b", "local-ñ", "local-a/../b", &long] {
        assert_eq!(ask(&hub, plain("a"), named(bad)).await.unwrap_err(), BAD_REQUEST, "{bad}");
    }
    assert!(kept(&hub, "ana").is_empty() && fake.sending().is_empty());
    ask(&hub, plain("a"), named(&long[..64])).await.unwrap();
}

fn cut(body: &str, limit: u32) -> Vec<String> {
    split_text(body, &[], limit).into_iter().map(|(piece, _)| piece).collect()
}

#[test]
fn split_text_leaves_what_fits() {
    for (body, limit) in [("", 5), ("hello", 5), ("  a  ", 5), ("🙂🙂", 4), ("a\n\nb", 4)] {
        assert_eq!(cut(body, limit), [body], "{body:?}");
    }
}

#[test]
fn split_text_at_a_paragraph() {
    // Before the end of a line, and that before a word.
    assert_eq!(cut("one two\n\nthree four\nfive six", 22), ["one two", "three four\nfive six"]);
    assert_eq!(cut("three four\nfive six seven", 18), ["three four", "five six seven"]);
}

#[test]
fn split_text_at_a_word() {
    assert_eq!(cut("one two three four", 9), ["one two", "three", "four"]);
    assert_eq!(cut("one two three", 7), ["one two", "three"]);
    assert_eq!(cut("one    two", 5), ["one", "two"]);
}

#[test]
fn split_text_of_a_word_longer_than_the_limit() {
    assert_eq!(cut("abcdefgh", 3), ["abc", "def", "gh"]);
    assert_eq!(cut("a bcdefgh", 4), ["a", "bcde", "fgh"]);
}

#[test]
fn split_text_keeps_an_emoji_whole() {
    // A family of three, a flag, a hand with its colour, and an accent of its
    // own: each is several characters.
    let family = "👨\u{200d}👩\u{200d}👧";
    assert_eq!(cut(&format!("ab{family}cd"), 9), ["ab", &format!("{family}c"), "d"]);
    assert_eq!(cut("a🇲🇽🇪🇸", 6), ["a🇲🇽", "🇪🇸"]);
    assert_eq!(cut("abc👍🏽", 5), ["abc", "👍🏽"]);
    assert_eq!(cut("abe\u{301}x", 3), ["ab", "e\u{301}x"]);
    // It counts as a network counts: two for each of these.
    assert_eq!(cut("🙂🙂🙂", 4), ["🙂🙂", "🙂"]);
}

#[test]
fn split_text_cuts_an_entity_that_spans_the_cut() {
    let entity = |start, len, kind: &str| TextEntity { start, len, kind: kind.into(), ..Default::default() };
    let entities = [entity(0, 3, "bold"), entity(4, 9, "italic"), entity(14, 4, "code"), entity(7, 1, "strike")];
    let pieces = split_text("one two three four", &entities, 9);
    let expected = [
        ("one two", vec![entity(0, 3, "bold"), entity(4, 3, "italic")]),
        ("three", vec![entity(0, 5, "italic")]),
        ("four", vec![entity(0, 4, "code")]),
    ];
    assert_eq!(pieces, expected.map(|(piece, entities)| (piece.to_string(), entities)));
}

#[tokio::test]
async fn a_text_that_is_too_long_leaves_as_several() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-long", true, quick());
    ana(&hub, |chat| chat.limits = Some(ChatLimits { text: Some(9), ..Default::default() }));
    let options = SendOptions { reply_to: Some("m0".into()), ..named("local-long") };
    let first = ask(&hub, plain("one two three four"), options).await.unwrap();
    assert_eq!((first.id.as_str(), first.content.preview().as_str()), ("local-long", "one two"));
    let ids = kept(&hub, "ana");
    for id in &ids {
        until("the next piece", || fake.sending() == [id.clone()]).await;
        fake.answer(id, Ok(format!("sent {id}")));
    }
    all_sent(&hub).await;
    let given: Vec<_> = lock(&fake.given).iter().map(|(item, options)| (item.clone(), options.reply_to.clone())).collect();
    assert_eq!(given, [(plain("one two"), Some("m0".to_string())), (plain("three"), None), (plain("four"), None)]);
}

#[tokio::test]
async fn no_lock_is_left_for_a_file_already_gone() {
    let _guard = lock(&ENV);
    let (hub, _fake, _dir) = queue_with("queue-clears-lock", true, quick());
    let gone = ("demo-1".into(), "ana".into(), "local-gone".into());
    assert!(hub.ready(&gone).await);
    assert!(lock(&hub.outbox.readying).is_empty());
}

fn selection_of(dir: &Path, count: usize) -> FileSelection {
    let files = (0..count).map(|i| {
        let photo = photo_in(dir, &format!("{i}.jpg"));
        ChosenFile { path: photo.path, kind: photo.kind, mime: photo.mime }
    }).collect();
    FileSelection {
        local_id: "local-selection".into(), files, caption: "All".into(), reply_to: None,
        as_files: false, as_voice: false,
    }
}

async fn offer(hub: &Hub, selection: FileSelection) -> Result<Message, String> {
    match hub.handle(Request::SendFiles { account: "demo-1".into(), chat: "ana".into(), selection }).await {
        Reply::Sent { message } => Ok(message),
        Reply::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_selection_uses_current_permissions_and_is_queued_atomically() {
    let _guard = lock(&ENV);
    let (hub, _fake, dir) = queue_with("queue-selection", true, quick());
    hub.account_state("demo-1", AccountState::Offline);
    let mut selection = selection_of(&dir, 11);
    selection.reply_to = Some("answer".into());
    ana(&hub, |chat| {
        chat.caps = Some(vec![cap::SEND_PHOTO.into(), cap::SEND_ALBUM.into(), cap::SEND_REPLY.into()]);
        chat.limits = Some(ChatLimits { album: Some(10), ..Default::default() });
    });
    // A file in the final group can veto the entire operation.
    let mut mixed = selection.clone();
    mixed.files[10].kind = MediaKind::File;
    assert_eq!(offer(&hub, mixed).await.unwrap_err(), say::NOT_THIS_KIND);
    assert!(kept(&hub, "ana").is_empty());
    let last = &selection.files[10].path;
    std::fs::remove_file(last).unwrap();
    assert_eq!(offer(&hub, selection.clone()).await.unwrap_err(), sentence(fail::FILE_MISSING));
    assert!(kept(&hub, "ana").is_empty());
    std::fs::write(last, "last").unwrap();
    // The limits may have changed since the picker opened.
    ana(&hub, |chat| chat.limits.as_mut().unwrap().album = Some(4));
    let first = offer(&hub, selection.clone()).await.unwrap();
    assert_eq!(offer(&hub, selection).await.unwrap().id, first.id);
    let ids = kept(&hub, "ana");
    assert_eq!(ids.len(), 11);
    assert_eq!(first.id, ids[0]);
    for (n, group) in ids.chunks(4).enumerate() {
        let m = hub.get_message("demo-1", "ana", &group[0]).unwrap();
        let row = row_of(&hub, &m).unwrap();
        assert_eq!(row.options.reply_to.as_deref(), (n == 0).then_some("answer"));
        let Some(Outgoing::Album { items }) = row.item else { panic!() };
        assert_eq!(items.len(), group.len());
        for (i, f) in items.iter().enumerate() {
            assert_eq!(f.caption.as_deref(), (n + i == 0).then_some("All"));
        }
    }
    until("all copies", || ids.chunks(4).all(|group| {
        lock(&hub.store).outbox_row("demo-1", "ana", &group[0]).unwrap().unwrap().origin.is_some()
    })).await;
}

#[tokio::test]
async fn a_selection_replayed_after_confirmation_does_not_send_twice() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-files-replay", true, quick());
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_PHOTO.into()]));
    let files = selection_of(&dir, 2);
    let first = offer(&hub, files.clone()).await.unwrap();
    let ids = kept(&hub, "ana");
    for (id, name) in ids.iter().zip(["m1", "m2"]) {
        until("a file", || fake.sending() == [id.clone()]).await;
        fake.answer(id, Ok(name.into()));
    }
    all_sent(&hub).await;
    assert_eq!(first.id, files.local_id);
    assert_eq!(offer(&hub, files).await.unwrap().id, "m1");
    assert_eq!(kept(&hub, "ana"), ["m1", "m2"]);
    assert_eq!(tokens(&fake).len(), 2);
}

#[tokio::test]
async fn a_selection_retries_only_the_rejected_message() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-files-retry", true, quick());
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_PHOTO.into()]));
    let first = offer(&hub, selection_of(&dir, 2)).await.unwrap();
    let second = hub.get_message("demo-1", "ana", &kept(&hub, "ana")[1]).unwrap();
    is_given(&fake, &first).await;
    fake.answer(&first.id, Ok("m1".into()));
    is_given(&fake, &second).await;
    fake.answer(&second.id, Err(failure(fail::BRIDGE_REFUSED)));
    assert!(is_failed(&hub, &second).await.send.unwrap().retry);
    hub.retry("demo-1", "ana", &second.id).unwrap();
    is_given(&fake, &second).await;
    fake.answer(&second.id, Ok("m2".into()));
    all_sent(&hub).await;
    assert_eq!(tokens(&fake), [first.id, second.id.clone(), second.id]);
    assert_eq!(kept(&hub, "ana"), ["m1", "m2"]);
}

#[tokio::test]
async fn a_hundred_photos_without_albums_stay_in_order() {
    let _guard = lock(&ENV);
    let (hub, _fake, dir) = queue_with("queue-a-hundred", true, quick());
    hub.account_state("demo-1", AccountState::Offline);
    ana(&hub, |chat| {
        chat.caps = Some(vec![cap::SEND_PHOTO.into()]);
        chat.limits = Some(ChatLimits { album: Some(100), ..Default::default() });
    });
    let first = offer(&hub, selection_of(&dir, 100)).await.unwrap();
    let ids = kept(&hub, "ana");
    assert_eq!(ids.len(), 100);
    assert_eq!(ids[0], first.id);
    let start = row_of(&hub, &first).unwrap().seq;
    for (i, id) in ids.iter().enumerate() {
        let photo = hub.get_message("demo-1", "ana", id).unwrap();
        assert!(photo.album.is_none());
        let row = row_of(&hub, &photo).unwrap();
        assert_eq!(row.seq, start + i as i64);
        let Some(Outgoing::Media(file)) = row.item else { panic!() };
        assert!(file.path.ends_with(&format!("/{i}.jpg")));
        assert_eq!(file.caption.as_deref(), (i == 0).then_some("All"));
    }
    until("all copies", || ids.iter().all(|id| {
        lock(&hub.store).outbox_row("demo-1", "ana", id).unwrap().unwrap().origin.is_some()
    })).await;
    assert!(lock(&hub.outbox.readying).is_empty());
}

#[tokio::test]
async fn an_album_without_the_capability_is_sent_one_by_one() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-no-album", true, quick());
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_PHOTO.into()]));
    let items = ["1.jpg", "2.jpg"].map(|name| photo_in(&dir, name)).to_vec();
    let first = ask(&hub, Outgoing::Album { items }, named("local-album")).await.unwrap();
    assert_eq!((first.id.as_str(), first.album), ("local-album", None));
    let ids = kept(&hub, "ana");
    assert_eq!(ids.len(), 2);
    for (id, name) in ids.iter().zip(["1.jpg", "2.jpg"]) {
        until("the next picture", || fake.sending() == [id.clone()]).await;
        let Some((Outgoing::Media(file), _)) = lock(&fake.given).last().cloned() else { panic!() };
        assert!(file.path.ends_with(name) && file.local_id.as_ref() == Some(id));
        fake.answer(id, Ok(format!("sent {name}")));
    }
}

#[tokio::test]
async fn a_contact_becomes_a_file_where_cards_do_not_exist() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-cards", true, quick());
    let contacts = || Outgoing::Contacts {
        contacts: vec![
            SharedContact { name: "Ana; the one".into(), phones: vec!["+34 600".into()], ..Default::default() },
            SharedContact { name: "Luis".into(), vcard: Some("BEGIN:VCARD\r\nFN:Luis\r\nEND:VCARD".into()), ..Default::default() },
        ],
    };
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_FILE.into()]));
    let sent = ask(&hub, contacts(), SendOptions::default()).await.unwrap();
    is_given(&fake, &sent).await;
    let Outgoing::Media(file) = lock(&fake.given)[0].0.clone() else { panic!() };
    assert_eq!((file.kind, file.mime.as_deref()), (MediaKind::File, Some("text/vcard")));
    let written = std::fs::read_to_string(&file.path).unwrap();
    assert!(file.path.ends_with(&format!("{}/contacts.vcf", sent.id)));
    assert!(written.contains("FN:Ana\\; the one\r\nTEL:+34 600\r\n") && written.ends_with("FN:Luis\r\nEND:VCARD\r\n"), "{written}");
    assert_eq!(written.matches("BEGIN:VCARD").count(), 2);
    fake.answer(&sent.id, Ok("m1".into()));
    // Where there are cards they are that.
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_FILE.into(), cap::SEND_CONTACT.into()]));
    let sent = ask(&hub, contacts(), SendOptions::default()).await.unwrap();
    is_given(&fake, &sent).await;
    assert_eq!(lock(&fake.given)[1].0, contacts());
    // And where there is neither, nothing goes.
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_TEXT.into()]));
    assert_eq!(ask(&hub, contacts(), SendOptions::default()).await.unwrap_err(), say::NOT_THIS_KIND);
}

#[tokio::test]
async fn contacts_that_are_refused_leave_no_file() {
    let _guard = lock(&ENV);
    let (hub, _fake, _dir) = queue_with("queue-cards-refused", true, quick());
    let contacts = || Outgoing::Contacts { contacts: vec![SharedContact { name: "Ana".into(), phones: vec!["+34 600".into()], ..Default::default() }] };
    let made = hub.media_dir("demo-1").join(storage::OUTGOING);
    let left = || std::fs::read_dir(&made).map_or(0, |found| found.count());
    ana(&hub, |chat| chat.caps = Some(vec![cap::SEND_FILE.into()]));
    let later = SendOptions { at: Some(now_ms() + 60 * MINUTE), ..Default::default() };
    assert_eq!(ask(&hub, contacts(), later).await.unwrap_err(), say::NO_SCHEDULING);
    assert_eq!(left(), 0);
    // What is known only once it is written.
    ana(&hub, |chat| chat.limits = Some(ChatLimits { file: Some(10), ..Default::default() }));
    assert_eq!(ask(&hub, contacts(), SendOptions::default()).await.unwrap_err(), say::TOO_LARGE);
    assert_eq!(left(), 0);
    // And one that goes has its own.
    ana(&hub, |chat| chat.limits = None);
    ask(&hub, contacts(), SendOptions::default()).await.unwrap();
    assert_eq!(left(), 1);
}

#[tokio::test]
async fn start_is_allowed_when_the_bot_waits() {
    let _guard = lock(&ENV);
    let (hub, fake, _dir) = queue_with("queue-bot", true, quick());
    let close = |reason: &str| ana(&hub, |chat| chat.closed = Some(Closed { reason: reason.into(), until: None, remedy: None }));
    close("bot_not_started");
    assert_eq!(ask(&hub, plain("hello"), SendOptions::default()).await.unwrap_err(), say::START_FIRST);
    let sent = ask(&hub, plain("/start"), SendOptions::default()).await.unwrap();
    is_given(&fake, &sent).await;
    close("admins_only");
    assert_eq!(ask(&hub, plain("/start"), SendOptions::default()).await.unwrap_err(), say::ADMINS_ONLY);
}

#[tokio::test]
async fn sending_clears_the_draft_and_the_mark() {
    let _guard = lock(&ENV);
    let (hub, _fake, dir) = queue_with("queue-draft", true, quick());
    let write = |text: &str| {
        ana(&hub, |chat| chat.marked_unread = true);
        hub.set_draft("demo-1", "ana", Some(text.into())).unwrap();
        hub.amend_chat("demo-1", "ana", |chat| chat.marked_unread = true);
    };
    let now = || hub.get_chat("demo-1", "ana").map(|chat| (chat.draft, chat.marked_unread)).unwrap();
    write("hel");
    assert_eq!(now(), (Some("hel".into()), true));
    ask(&hub, plain("hello"), named("local-1")).await.unwrap();
    assert_eq!(now(), (None, false));
    // Asked for once more, what is written by now is something else.
    write("next");
    ask(&hub, plain("hello"), named("local-1")).await.unwrap();
    assert_eq!(now().0.as_deref(), Some("next"));
    // A file without a word does not say it either.
    ask(&hub, Outgoing::Media(photo_in(&dir, "photo.jpg")), SendOptions::default()).await.unwrap();
    assert_eq!(now(), (Some("next".into()), false));
}

#[tokio::test]
async fn old_requests_go_through_the_queue() {
    let _guard = lock(&ENV);
    let (hub, fake, dir) = queue_with("queue-old", true, quick());
    let (sticker, _) = crate::stickers::add_bytes(&hub.store, &sticker_file(), false, 0, None).unwrap();
    let (account, chat) = (|| "demo-1".to_string(), || "ana".to_string());
    let media = photo_in(&dir, "photo.jpg");
    let requests = [
        Request::SendText { account: account(), chat: chat(), body: "hello".into(), reply_to: Some("m0".into()) },
        Request::SendMedia { account: account(), chat: chat(), media },
        Request::SendSticker { account: account(), chat: chat(), sticker: sticker.id.clone(), reply_to: None },
    ];
    let mut sent = Vec::new();
    for request in requests {
        let Reply::Sent { message } = hub.handle(request).await else { panic!() };
        assert!(row_of(&hub, &message).is_some_and(|row| row.local_id == message.id && row.done.is_none()));
        sent.push(message);
    }
    for m in &sent {
        is_given(&fake, m).await;
        fake.answer(&m.id, Ok(format!("sent {}", m.id)));
    }
    all_sent(&hub).await;
    let kinds: Vec<_> = lock(&fake.given)
        .iter()
        .map(|(item, options)| match item {
            Outgoing::Text { body, .. } => format!("{body} to {}", options.reply_to.as_deref().unwrap_or_default()),
            Outgoing::Media(file) => format!("{:?}", file.kind),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["hello to m0", "Image", "Sticker"]);
}

fn sticker_file() -> Vec<u8> {
    crate::stickers::face([200, 100, 50]).unwrap()
}
