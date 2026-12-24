//! Passing messages on.
//!
//! What holds for a message that is sent (see `outgoing`) holds for each of
//! them: it has the number that follows from the name of its row, a second try
//! leaves out those that arrived, and one that arrived without a word is found
//! again by what its original says.

use anyhow::{Error, Result, bail, ensure};
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::messages::ForwardMessages;

use crate::backend::{Carried, Telegram};
use crate::ids::{ChatRef, MessageRef, Thread};
use crate::link::Link;
use crate::messages::AT_ONCE;
use crate::outgoing::{self, Said};
use crate::shared::{Sending, Shared, check, lock, now_ms};
use crate::store::{Token, bit};
use crate::{caps, errors, messages, words};

/// What to pass on.
pub struct Wanted<'a> {
    pub chat: &'a str,
    pub messages: &'a [String],
    pub to: &'a str,
    pub with_author: bool,
    pub with_captions: bool,
    /// The names of the rows that wait, one for each message.
    pub local_ids: &'a [String],
}

/// One message on its way.
#[derive(Clone, Debug)]
struct Item {
    /// Its place in what was asked for.
    place: usize,
    /// The chat of Telegram's that has it, and its number there.
    from: i64,
    id: i32,
    /// From the group its chat was before, which came first.
    old: bool,
    album: Option<String>,
    token: Token,
    said: Said,
}

/// How a message will be known that says this.
fn said(content: &Content, with_captions: bool) -> Said {
    let caption = |m: &Media| m.caption.clone().filter(|_| with_captions).unwrap_or_default();
    match content {
        Content::Text { body } => Said::Text(body.clone()),
        Content::Media(m) => match (m.kind, m.size) {
            (MediaKind::Image, _) => Said::Photo { caption: caption(m) },
            (MediaKind::Sticker, Some(size)) => Said::Sticker { size: i64::try_from(size).unwrap_or(i64::MAX) },
            (_, Some(size)) => Said::File { caption: caption(m), size },
            _ => Said::Else,
        },
        _ => Said::Else,
    }
}

/// Cuts messages into requests, by chat and in the order they were written. An
/// album goes in one, or it would arrive as two.
fn requests(mut items: Vec<Item>, most: usize) -> Vec<Vec<Item>> {
    items.sort_by_key(|item| (!item.old, item.id));
    let mut all: Vec<Vec<Item>> = Vec::new();
    let together = |a: &Item, b: &Item| a.from == b.from && a.album.is_some() && a.album == b.album;
    for group in items.chunk_by(together) {
        let fits = |request: &&mut Vec<Item>| request[0].from == group[0].from && request.len() + group.len() <= most;
        match all.last_mut().filter(fits) {
            Some(request) => request.extend_from_slice(group),
            None => all.extend(group.chunks(most).map(<[Item]>::to_vec)),
        }
    }
    all
}

fn request(shared: &Shared, to: ChatRef, wanted: &Wanted<'_>, items: &[Item]) -> Result<ForwardMessages> {
    let top_msg_id = match to.thread {
        None => None,
        Some(Thread::Message(root)) => Some(root),
        Some(Thread::Person(_)) => bail!(words::NOT_FOR_THIS_KIND),
    };
    Ok(ForwardMessages {
        silent: false,
        background: false,
        with_my_score: false,
        // What goes without its words says nothing of who wrote them either.
        drop_author: !wanted.with_author || !wanted.with_captions,
        drop_media_captions: !wanted.with_captions,
        noforwards: false,
        allow_paid_floodskip: false,
        from_ephemeral: false,
        from_peer: shared.input(items[0].from)?,
        id: items.iter().map(|item| item.id).collect(),
        random_id: items.iter().map(|item| item.token.random_id).collect(),
        to_peer: shared.input(to.peer)?,
        top_msg_id,
        reply_to: None,
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        video_timestamp: None,
        allow_paid_stars: None,
        suggested_post: None,
    })
}

/// What became of the messages of one request, by their places. The error is
/// that of the first that did not go.
type Became = (Vec<(usize, String)>, Option<Error>);

/// Finds what each message became in the answer.
fn take(telegram: &Telegram, items: &[Item], answer: &tl::enums::Updates) -> Became {
    let (mut arrived, mut failed) = (Vec::new(), None);
    telegram.shared().learn_from(answer);
    for item in items {
        let carried = Carried { said: item.said.clone(), path: None, sticker: None };
        let id = match outgoing::sent_with(answer, &item.token).filter(|sent| sent.message.is_some()) {
            Some(sent) => Ok(telegram.sent(&item.token, &carried, &sent)),
            None => telegram.settled_meanwhile(&item.token, None).and_then(|id| id.ok_or_else(errors::unconfirmed)),
        };
        match id {
            Ok(id) => arrived.push((item.place, id)),
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    (arrived, failed)
}

fn why(e: InvocationError) -> Error {
    if e.is("MESSAGE_IDS_EMPTY") || e.is("MESSAGE_ID_INVALID") {
        return errors::not_sent(fail::OTHER, words::MESSAGES_GONE);
    }
    e.into()
}

/// Passes on the messages of one request.
async fn pass(telegram: &Telegram, link: &Link, to: ChatRef, wanted: &Wanted<'_>, items: &[Item]) -> Result<Became> {
    let shared = telegram.shared();
    let request = request(shared, to, wanted, items)?;
    for item in items {
        shared.store.mark_left(&item.token.local_id)?;
    }
    // Unlike a message that was written, this leaves the draft of the chat.
    let e = match link.call_now(&request).await {
        Ok(answer) => {
            shared.sent_to(to.peer, now_ms());
            shared.got_through(link.last_success());
            return Ok(take(telegram, items, &answer));
        }
        Err(e) => e,
    };
    if !e.is("RANDOM_ID_DUPLICATE") {
        return Err(why(e));
    }
    // An earlier try arrived, or a part of it.
    let (mut arrived, mut failed) = (Vec::new(), None);
    for item in items {
        let one = match telegram.settled_meanwhile(&item.token, None)? {
            Some(id) => Ok(id),
            None if items.len() == 1 => {
                let carried = Carried { said: item.said.clone(), path: None, sticker: None };
                telegram.find_again(link, to, &item.token, &carried).await
            }
            None => {
                let single = Box::pin(pass(telegram, link, to, wanted, std::slice::from_ref(item))).await;
                single.and_then(|(mut arrived, failed)| match (arrived.pop(), failed) {
                    (Some((_, id)), _) => Ok(id),
                    (None, failed) => Err(failed.unwrap_or_else(errors::unconfirmed)),
                })
            }
        };
        match one {
            Ok(id) => arrived.push((item.place, id)),
            // The one that is lost says nothing about those behind it; any
            // other error does.
            Err(e) => {
                let goes_on = errors::is_lost_sight(&e);
                failed = failed.or(Some(e));
                if !goes_on {
                    break;
                }
            }
        }
    }
    Ok((arrived, failed))
}

/// Adds what the server has said of the others meanwhile. From here on that is
/// told to the daemon as it comes.
fn catch_up(
    shared: &Shared,
    names: &mut [Option<String>],
    local_ids: &[String],
    waiting: &mut Vec<Sending<'_>>,
) -> Result<()> {
    let _guard = lock(&shared.messages);
    waiting.clear();
    for (name, local_id) in names.iter_mut().zip(local_ids).filter(|(name, _)| name.is_none()) {
        *name = shared.store.known_token(local_id)?.and_then(|token| token.sent_id);
    }
    Ok(())
}

/// Passes messages of one chat on to another, and returns the names they have
/// there in the order they were asked for.
pub async fn send(telegram: &Telegram, wanted: &Wanted<'_>) -> Result<Vec<String>> {
    let shared = telegram.shared();
    let Wanted { messages, local_ids, .. } = *wanted;
    ensure!(messages.len() == local_ids.len(), errors::not_sent(fail::OTHER, words::NOT_FOR_THIS_KIND));
    let (from, to) = (ChatRef::parse(wanted.chat)?, ChatRef::parse(wanted.to)?);
    let mut names: Vec<Option<String>> = vec![None; messages.len()];
    let mut items = Vec::new();
    let mut waiting = Vec::new();
    for (place, (message, local_id)) in messages.iter().zip(local_ids).enumerate() {
        let id = MessageRef::parse(message)?;
        let flags = check("reading a message", shared.store.flags(from.peer, id));
        if caps::is_protected(shared, from.peer) || flags & bit::PROTECTED != 0 {
            return Err(errors::not_sent(fail::NOT_ALLOWED, words::NO_FORWARDING));
        }
        if let Some(sent) = shared.store.known_token(local_id)?.and_then(|token| token.sent_id) {
            names[place] = Some(sent);
            continue;
        }
        let original = shared.host.get_message(&shared.account, &from.peer.to_string(), message);
        let old = matches!(id, MessageRef::Old(_));
        let (peer, id) = messages::place(shared, from, id)?;
        items.push(Item {
            place,
            from: peer,
            id,
            old,
            album: original.as_ref().and_then(|m| m.album.clone()),
            token: Token { local_id: local_id.clone(), ..Token::default() },
            said: original.map_or(Said::Else, |m| said(&m.content, wanted.with_captions)),
        });
    }
    if !items.is_empty() {
        let link = telegram.link()?;
        for item in &mut items {
            let name = std::mem::take(&mut item.token.local_id);
            item.token = shared.store.token(&name, 0, &to.to_string(), None, now_ms())?;
            waiting.push(shared.sending(&local_ids[item.place]));
        }
        let most = AT_ONCE.min(shared.config().pick(shared.is_premium()).forwarded.max(1) as usize);
        for items in requests(items, most) {
            let (arrived, failed) = match pass(telegram, &link, to, wanted, &items).await {
                Ok(became) => became,
                Err(e) => (Vec::new(), Some(e)),
            };
            for (place, name) in arrived {
                names[place] = Some(name);
            }
            if let Some(e) = failed {
                catch_up(shared, &mut names, local_ids, &mut waiting)?;
                if names.iter().all(Option::is_some) {
                    break;
                }
                // They must not go a second time because of the others.
                for (name, local_id) in names.iter().zip(local_ids) {
                    if let Some(name) = name {
                        shared.host.send_outcome(&shared.account, wanted.to, local_id, Some(name), None);
                    }
                }
                return Err(e);
            }
        }
    }
    drop(waiting);
    names.into_iter().map(|name| name.ok_or_else(errors::unconfirmed)).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use confluence_core::backend::{Backend, Host, SendFailed};
    use tl::{Deserializable, Serializable};

    use super::*;
    use crate::link::tests::{is_a, rpc, scripted};
    use crate::tests::{Daemon, GROUP, Scratch, group, scratch, supergroup, text, user};
    use crate::updates;

    type Asked = InvocationError;

    fn item(place: usize, id: i32, album: Option<&str>) -> Item {
        let album = album.map(str::to_string);
        Item { place, from: 5, id, old: false, album, token: Token::default(), said: Said::Else }
    }

    fn ids(requests: &[Vec<Item>]) -> Vec<Vec<i32>> {
        requests.iter().map(|items| items.iter().map(|item| item.id).collect()).collect()
    }

    #[test]
    fn an_album_is_not_cut() {
        let album = |id| item(0, id, Some("77"));
        let single = |id| item(0, id, None);
        let cut = |items: Vec<Item>| ids(&requests(items, 4));
        assert_eq!(cut(vec![single(1), single(2), album(3), album(4), album(5)]), [vec![1, 2], vec![3, 4, 5]]);
        // In the order they were written.
        assert_eq!(cut(vec![album(4), single(1), album(3)]), [[1, 3, 4]]);
        assert_eq!(cut((1..=5).map(single).collect()), [vec![1, 2, 3, 4], vec![5]]);
        // What was said before the group grew comes first, whatever the numbers.
        let trip = crate::peers::channel(9);
        let (before, after) = (Item { from: GROUP, old: true, ..single(9) }, Item { from: trip, ..single(1) });
        assert_eq!(cut(vec![after, before]), [[9], [1]]);
    }

    /// An account that is signed in, with messages of Ana's to pass on.
    fn account(name: &str) -> (Scratch, Arc<Daemon>, Telegram) {
        let dir = scratch(name);
        let host = Daemon::at(&dir);
        let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
        let shared = telegram.shared();
        shared.signed_in_as(&user(1, "Me").into()).unwrap();
        let people = [user(5, "Ana").into(), user(6, "Bea").into()];
        shared.learn(&people, &[supergroup(9, "Trip").into(), group(20, "Old").into()]);
        for id in [10, 11, 12] {
            updates::receive(shared, &text(id, 5, &format!("m{id}")).into(), false);
        }
        (dir, host, telegram)
    }

    fn asked_for(request: &[u8]) -> ForwardMessages {
        ForwardMessages::from_bytes(&request[4..]).unwrap()
    }

    /// The copies of these in the chat with Bea, numbered from 100 up, without
    /// the one of `missing`.
    fn copies(request: &ForwardMessages, missing: Option<i32>) -> Result<Vec<u8>, Asked> {
        let mut updates = Vec::new();
        let (mut numbers, mut messages) = (Vec::new(), Vec::new());
        for (id, random_id) in request.id.iter().zip(&request.random_id).filter(|(id, _)| Some(**id) != missing) {
            numbers.push(tl::types::UpdateMessageId { id: id + 90, random_id: *random_id }.into());
            let message = tl::types::Message { out: true, ..text(id + 90, 6, &format!("m{id}")) }.into();
            messages.push(tl::types::UpdateNewMessage { message, pts: 1, pts_count: 1 }.into());
        }
        // The server names them in whatever order.
        numbers.reverse();
        updates.append(&mut numbers);
        updates.append(&mut messages);
        let answer = tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 };
        Ok(tl::enums::Updates::Updates(answer).to_bytes())
    }

    fn server(answer: impl Fn(usize, &ForwardMessages) -> Result<Vec<u8>, Asked> + Send + Sync + 'static) -> Arc<Link> {
        Arc::new(scripted(move |n, request| match is_a::<ForwardMessages>(request) {
            true => answer(n, &asked_for(request)),
            false => Err(rpc(400, "PEER_ID_INVALID")),
        }))
    }

    fn names(all: &[&str]) -> Vec<String> {
        all.iter().map(|name| name.to_string()).collect()
    }

    async fn pass_on(telegram: &Telegram, ids: &[&str], local: &[&str]) -> Result<Vec<String>> {
        telegram.forward("5", &names(ids), "6", true, true, &names(local)).await
    }

    fn failure(e: &Error) -> SendFailed {
        e.downcast_ref::<SendFailed>().expect("a failed send").clone()
    }

    #[tokio::test]
    async fn captions_go_only_without_the_author() {
        let (_dir, _host, telegram) = account("forward-flags");
        let shared = telegram.shared();
        let (ids, local) = (names(&["10"]), names(&["local-1"]));
        let asks = |to: &str, with_author, with_captions| {
            let wanted = Wanted { chat: "5", messages: &ids, to: "6", with_author, with_captions, local_ids: &local };
            let r = request(shared, ChatRef::parse(to).unwrap(), &wanted, &[item(0, 10, None)]).unwrap();
            (r.drop_author, r.drop_media_captions, r.top_msg_id)
        };
        assert_eq!(asks("6", true, true), (false, false, None));
        assert_eq!(asks("6", false, true), (true, false, None));
        assert_eq!(asks("6", true, false), (true, true, None));
        assert_eq!(asks("-1000000000009/7", true, true), (false, false, Some(7)));
    }

    #[tokio::test]
    async fn ids_come_back_in_order() {
        let (_dir, host, telegram) = account("forward-order");
        let link = server(|_, request| copies(request, None));
        telegram.shared().set_link(Some(link.clone()));
        let sent = pass_on(&telegram, &["12", "10", "11"], &["local-c", "local-a", "local-b"]).await.unwrap();
        assert_eq!(sent, ["102", "100", "101"]);
        assert_eq!(asked_for(&link.asked()[0]).id, [10, 11, 12]);
        // Each takes the place of its row.
        for (id, local) in [("100", "local-a"), ("101", "local-b"), ("102", "local-c")] {
            let shown = host.get_message("", "6", id).unwrap();
            assert_eq!((shown.replaces.as_deref(), shown.outgoing), (Some(local), true));
        }
    }

    #[tokio::test]
    async fn each_message_has_the_token_of_its_row() {
        let (_dir, _host, telegram) = account("forward-tokens");
        let link = server(|_, _| Err(rpc(400, "MESSAGE_ID_INVALID")));
        telegram.shared().set_link(Some(link.clone()));
        let e = pass_on(&telegram, &["11", "10"], &["local-b", "local-a"]).await.unwrap_err();
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), (fail::OTHER, Some(words::MESSAGES_GONE)));
        let known = |id: &str| telegram.shared().store.known_token(id).unwrap().unwrap();
        let asked = asked_for(&link.asked()[0]);
        assert_eq!(asked.random_id, [known("local-a").random_id, known("local-b").random_id]);
        assert!(known("local-a").left && known("local-a").chat == "6" && asked.random_id[0] != asked.random_id[1]);
    }

    #[tokio::test]
    async fn a_second_try_has_the_same_tokens() {
        let (_dir, _host, telegram) = account("forward-again");
        // The first answer is lost, and one of them has arrived by then.
        let link = server(|n, request| match n {
            0 => Err(Asked::Dropped("x")),
            _ => copies(request, None),
        });
        telegram.shared().set_link(Some(link.clone()));
        let e = pass_on(&telegram, &["10", "11"], &["local-a", "local-b"]).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::UNCONFIRMED);
        let first = asked_for(&link.asked()[0]);
        let number = tl::types::UpdateMessageId { id: 100, random_id: first.random_id[0] };
        updates::handle(telegram.shared(), &number.into());
        link.asked();
        let link = server(|_, request| copies(request, None));
        telegram.shared().set_link(Some(link.clone()));
        let sent = pass_on(&telegram, &["10", "11"], &["local-a", "local-b"]).await.unwrap();
        assert_eq!(sent, ["100", "101"]);
        let second = asked_for(&link.asked()[0]);
        assert_eq!((second.id, second.random_id), (vec![11], vec![first.random_id[1]]));
        // And nothing at all for what is done.
        assert_eq!(pass_on(&telegram, &["10", "11"], &["local-a", "local-b"]).await.unwrap(), sent);
        assert!(link.asked().is_empty());
    }

    #[tokio::test]
    async fn those_the_server_has_are_told_apart() {
        let (_dir, host, telegram) = account("forward-duplicate");
        // An earlier try brought the first of them, and nobody heard of it.
        let shared = telegram.shared();
        let date = (now_ms() / 1000) as i32;
        updates::receive(shared, &tl::types::Message { out: true, date, ..text(100, 6, "m10") }.into(), false);
        let link = server(|_, request| match request.id.contains(&10) {
            true => Err(rpc(500, "RANDOM_ID_DUPLICATE")),
            false => copies(request, None),
        });
        shared.set_link(Some(link.clone()));
        assert_eq!(pass_on(&telegram, &["10", "11"], &["local-a", "local-b"]).await.unwrap(), ["100", "101"]);
        let asked: Vec<_> = link.asked().iter().map(|r| asked_for(r).id).collect();
        assert_eq!(asked, [vec![10, 11], vec![10], vec![11]]);
        assert!(host.get_message("", "6", "101").is_some());
    }

    #[tokio::test]
    async fn forwarding_the_same_message_again_on_purpose_has_new_ones() {
        let (_dir, _host, telegram) = account("forward-twice");
        let link = server(|_, request| copies(request, None));
        telegram.shared().set_link(Some(link.clone()));
        pass_on(&telegram, &["10"], &["local-1"]).await.unwrap();
        pass_on(&telegram, &["10"], &["local-2"]).await.unwrap();
        let numbers: Vec<_> = link.asked().iter().map(|r| asked_for(r).random_id[0]).collect();
        assert!(numbers.len() == 2 && numbers[0] != numbers[1]);
    }

    #[tokio::test]
    async fn what_arrived_is_told_before_the_error() {
        let (_dir, host, telegram) = account("forward-partly");
        let many: Vec<String> = (1..=101).map(|id| id.to_string()).collect();
        let local: Vec<String> = (1..=101).map(|id| format!("local-{id}")).collect();
        let link = server(|n, request| if n == 0 { copies(request, None) } else { Err(rpc(420, "FLOOD_WAIT_30")) });
        telegram.shared().set_link(Some(link.clone()));
        let e = telegram.forward("5", &many, "6", true, true, &local).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::RATE);
        let told = host.outcomes();
        assert_eq!((told.len(), told[0].clone()), (100, ("6".into(), "local-1".into(), Some("91".into()))));
        let lengths: Vec<_> = link.asked().iter().map(|r| asked_for(r).id.len()).collect();
        assert_eq!(lengths, [100, 1]);

        // One that is missing in the answer.
        let link = server(|_, request| copies(request, Some(11)));
        telegram.shared().set_link(Some(link));
        let e = pass_on(&telegram, &["10", "11"], &["local-a", "local-b"]).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::UNCONFIRMED);
        assert_eq!(host.outcomes(), [("6".to_string(), "local-a".to_string(), Some("100".to_string()))]);
    }

    #[tokio::test]
    async fn lists_of_two_lengths_are_refused() {
        let (_dir, _host, telegram) = account("forward-lengths");
        let link = server(|_, request| copies(request, None));
        telegram.shared().set_link(Some(link.clone()));
        assert!(pass_on(&telegram, &["10", "11"], &["local-a"]).await.is_err());
        assert!(link.asked().is_empty() && telegram.shared().store.known_token("local-a").unwrap().is_none());
    }

    #[tokio::test]
    async fn what_may_not_be_passed_on_stays() {
        let (_dir, _host, telegram) = account("forward-protected");
        let shared = telegram.shared();
        let link = server(|_, _| Err(rpc(400, "CHAT_FORWARDS_RESTRICTED")));
        shared.set_link(Some(link.clone()));
        updates::receive(shared, &tl::types::Message { noforwards: true, ..text(13, 5, "secret") }.into(), false);
        let e = pass_on(&telegram, &["13"], &["local-1"]).await.unwrap_err();
        let refused = (fail::NOT_ALLOWED, Some(words::NO_FORWARDING));
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), refused);
        assert!(link.asked().is_empty());
        // Nobody knew about this one.
        let e = pass_on(&telegram, &["10"], &["local-2"]).await.unwrap_err();
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), refused);
    }

    #[tokio::test]
    async fn what_was_said_in_the_group_before_comes_from_there() {
        let (_dir, _host, telegram) = account("forward-old");
        let shared = telegram.shared();
        let trip = crate::peers::channel(9);
        shared.store.note_origin(trip, crate::store::Origin { peer: GROUP, last: Some(40) }).unwrap();
        let link = server(|_, request| copies(request, None));
        shared.set_link(Some(link.clone()));
        let (ids, local) = (names(&["30", "g30"]), names(&["local-a", "local-b"]));
        telegram.forward(&trip.to_string(), &ids, "6", true, true, &local).await.unwrap();
        let from: Vec<_> = link.asked().iter().map(|r| asked_for(r).from_peer).collect();
        // In the order they were written.
        assert_eq!(from, [shared.input(GROUP).unwrap(), shared.input(trip).unwrap()]);
    }
}
