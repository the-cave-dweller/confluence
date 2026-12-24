//! What is on screen stays right: posts that were seen are counted, and what
//! the server only tells when it is asked is asked for now and then.
//!
//! Only the chat on screen is asked about, and only its newest messages.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::messages;
use tokio::time::Instant;

use crate::background::Errand;
use crate::ids::MessageRef;
use crate::link::{Link, explain, flood, is_network, is_revoked};
use crate::peers::Kind;
use crate::shared::{Shared, check, lock, now_ms};
use crate::{background, emoji, focus, kinds, updates};

/// As many of the newest messages are on screen when a chat is opened.
const NEWEST: u32 = 30;
/// Posts in one request, and how long they are collected.
const AT_ONCE: usize = 100;
const COLLECTING: Duration = Duration::from_secs(1);
/// How often reactions and votes are asked for.
const REACTIONS: Duration = Duration::from_secs(20);
const POLLS: Duration = Duration::from_secs(30);
/// Same, at most, when the server finds that too often.
const SELDOM: Duration = Duration::from_secs(300);
/// With more members than this the server does not tell every reaction.
const LARGE: i32 = 100;

// Posts that were seen

/// Posts that were on screen since the program started.
#[derive(Default)]
pub struct Viewed {
    all: HashSet<(i64, i32)>,
    /// Those the server was not told of yet.
    waiting: HashMap<i64, Vec<i32>>,
    /// The chats whose posts are about to be told.
    queued: HashSet<i64>,
}

/// The interface was given these messages of a chat. If they are posts and the
/// chat is on screen, they were seen.
pub fn handed(shared: &Shared, chat: i64, shown: &[Message]) {
    if focus::focused(shared) != Some(chat) || shared.peer(chat).is_none_or(|p| p.kind != Kind::Channel) {
        return;
    }
    let posts = shown.iter().filter(|m| m.views.is_some()).filter_map(|m| m.id.parse::<i32>().ok());
    let mut viewed = lock(&shared.viewed);
    let new: Vec<i32> = posts.filter(|id| viewed.all.insert((chat, *id))).collect();
    if !new.is_empty() {
        viewed.waiting.entry(chat).or_default().extend(new);
    }
    // There may be some that could not be told the last time.
    if viewed.waiting.contains_key(&chat) && viewed.queued.insert(chat) {
        shared.errand_after(COLLECTING, Errand::Views(chat));
    }
}

/// Whether an error says nothing about what was asked, so that the same may be
/// asked again.
fn passes(e: &InvocationError) -> bool {
    let trouble = matches!(e, InvocationError::Rpc(r) if !(300..500).contains(&r.code));
    trouble || flood(e).is_some() || is_network(e) || is_revoked(e)
}

/// Tells which posts of a channel were seen, and shows by how many now.
pub async fn tell_views(shared: &Shared, link: &Link, chat: i64) -> Result<()> {
    let ids = {
        let mut viewed = lock(&shared.viewed);
        // What is seen from here on is told the next time.
        viewed.queued.remove(&chat);
        viewed.waiting.remove(&chat).unwrap_or_default()
    };
    let mut left = ids.as_slice();
    while !left.is_empty() {
        let (now, later) = left.split_at(left.len().min(AT_ONCE));
        let request = messages::GetMessagesViews { peer: shared.input(chat)?, id: now.to_vec(), increment: true };
        match link.call_now(&request).await {
            Ok(answer) => take_views(shared, chat, now, answer),
            Err(e) => {
                if passes(&e) {
                    // Not counted. They go with the next try, or with the
                    // next post that is seen.
                    lock(&shared.viewed).waiting.entry(chat).or_default().extend_from_slice(left);
                }
                return Err(explain(e));
            }
        }
        left = later;
    }
    Ok(())
}

/// The answer has the posts in the order they were asked for.
fn take_views(shared: &Shared, chat: i64, ids: &[i32], answer: tl::enums::messages::MessageViews) {
    let tl::enums::messages::MessageViews::Views(answer) = answer;
    shared.learn(&answer.users, &answer.chats);
    for (id, tl::enums::MessageViews::Views(told)) in ids.iter().zip(&answer.views) {
        let count = |n: Option<i32>| n.and_then(|n| u32::try_from(n).ok());
        let replies = told.replies.as_ref().map(|tl::enums::MessageReplies::Replies(r)| r.replies);
        updates::change(shared, chat, *id, |m| {
            m.views = count(told.views).or(m.views);
            m.replies = count(replies).or(m.replies);
        });
        if let Some(forwards) = told.forwards {
            check("saving a message", shared.store.set_forwards(chat, *id, forwards));
        }
    }
}

// Messages somebody paid for

/// Whether its sender wants to know that a message got here.
pub fn wants_a_report(message: &tl::enums::Message) -> bool {
    let tl::enums::Message::Message(m) = message else { return false };
    m.report_delivery_until_date.is_some_and(|until| i64::from(until) * 1000 > now_ms())
}

pub async fn tell_delivery(shared: &Shared, link: &Link, chat: i64, id: i32) -> Result<()> {
    let request = messages::ReportMessagesDelivery { push: false, peer: shared.input(chat)?, id: vec![id] };
    link.call_now(&request).await.map(drop).map_err(explain)
}

// What has to be asked for

/// A message on screen.
#[derive(Clone, Debug, Default)]
struct Seen {
    id: i32,
    reacted: bool,
    /// The state of its poll, if it can still change.
    poll: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Reactions(Vec<i32>),
    Poll { id: i32, hash: i64 },
}

/// The messages of a chat that are on screen when it is opened.
fn seen(shared: &Shared, chat: i64) -> Vec<Seen> {
    let now = now_ms() / 1000;
    let one = |id: MessageRef| {
        let shown = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string())?;
        if matches!(shown.content, Content::Service(_) | Content::Notice { .. } | Content::Call { .. }) {
            return None;
        }
        let poll = kinds::poll(shared, chat, id).and_then(|m| {
            let tl::enums::Poll::Poll(poll) = m.poll;
            let over = poll.closed || poll.close_date.is_some_and(|at| i64::from(at) <= now);
            (!over).then_some(poll.hash)
        });
        Some(Seen { id: id.plain().ok()?, reacted: !shown.reactions.is_empty(), poll })
    };
    let newest = check("reading the messages", shared.store.latest(chat, NEWEST));
    newest.into_iter().filter_map(one).collect()
}

/// What to ask about the reactions to these messages. In a `large` group those
/// that have none may have got some.
fn about_reactions(large: bool, seen: &[Seen]) -> Vec<Ask> {
    let ids: Vec<i32> = seen.iter().filter(|m| large || m.reacted).map(|m| m.id).collect();
    if ids.is_empty() { Vec::new() } else { vec![Ask::Reactions(ids)] }
}

/// Same, about their polls: one each time, in turns.
fn about_polls(turn: usize, seen: &[Seen]) -> Vec<Ask> {
    let open: Vec<Ask> = seen.iter().filter_map(|m| Some(Ask::Poll { id: m.id, hash: m.poll? })).collect();
    if open.is_empty() { Vec::new() } else { vec![open[turn % open.len()].clone()] }
}

async fn ask(shared: &Arc<Shared>, link: &Link, chat: i64, what: Ask) -> Result<(), InvocationError> {
    let Ok(peer) = shared.input(chat) else { return Ok(()) };
    match what {
        Ask::Reactions(id) => {
            let answer = link.call_now(&messages::GetMessagesReactions { peer, id }).await?;
            updates::apply(shared, &answer, |_| true);
        }
        Ask::Poll { id, hash } => {
            let answer = link.call_now(&messages::GetPollResults { peer, msg_id: id, poll_hash: hash }).await?;
            updates::apply(shared, &answer, |_| true);
            // It need not say again which message it is in.
            for update in updates::listed(&answer) {
                if let tl::enums::Update::MessagePoll(news) = update {
                    kinds::poll_changed(shared, chat, id.into(), news);
                }
            }
        }
    }
    Ok(())
}

/// When the next question of a kind is due.
struct Pace {
    every: Duration,
    next: Instant,
}

impl Pace {
    fn new(every: Duration) -> Self {
        Pace { every, next: Instant::now() + every }
    }

    /// Sets the next time, further away when the server wanted a pause of so
    /// many seconds.
    fn asked(&mut self, pause: Option<u32>) {
        if pause.is_some() {
            self.every = (self.every * 2).min(SELDOM);
        }
        let pause = Duration::from_secs(pause.unwrap_or(0).into());
        self.next = Instant::now() + self.every.max(pause);
    }
}

/// Keeps the chat on screen right, for as long as it is there.
pub async fn keep(shared: &Arc<Shared>, chat: i64) {
    opened(shared, chat);
    let (mut reactions, mut polls, mut turn) = (Pace::new(REACTIONS), Pace::new(POLLS), 0);
    loop {
        tokio::time::sleep_until(reactions.next.min(polls.next)).await;
        let link = background::connection(shared).await;
        let of_polls = polls.next <= Instant::now();
        let asks = if of_polls {
            turn += 1;
            about_polls(turn, &seen(shared, chat))
        } else {
            let large = shared.peer(chat).is_some_and(|p| {
                matches!(p.kind, Kind::Group | Kind::Supergroup) && p.members.is_some_and(|n| n > LARGE)
            });
            about_reactions(large, &seen(shared, chat))
        };
        let mut pause = None;
        for what in asks {
            if let Err(e) = ask(shared, &link, chat, what).await {
                log::info!("[telegram] asking what became of the messages on screen: {e}");
                pause = flood(&e);
                break;
            }
        }
        if of_polls { polls.asked(pause) } else { reactions.asked(pause) }
    }
}

/// A chat came on screen, with what is here of it.
fn opened(shared: &Shared, chat: i64) {
    let newest = check("reading the messages", shared.store.latest(chat, NEWEST));
    kinds::complete(shared, chat, &newest);
    let shown = |id: &MessageRef| shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string());
    handed(shared, chat, &newest.iter().filter_map(shown).collect::<Vec<_>>());
    emoji::opened(shared, chat);
}

#[cfg(test)]
mod tests {
    use super::*;

    use tl::{Deserializable, Serializable};

    use crate::link::tests::{is_a, scripted};
    use crate::tests::{ANA, bench, text};

    fn message(id: i32) -> Seen {
        Seen { id, ..Seen::default() }
    }

    #[test]
    fn quiet_chats_ask_nothing() {
        let quiet = [message(3), message(2)];
        assert!(about_reactions(false, &quiet).is_empty() && about_polls(1, &quiet).is_empty());
        assert!(about_reactions(true, &[]).is_empty());
        let one = [message(3), Seen { reacted: true, ..message(2) }];
        assert_eq!(about_reactions(false, &one), [Ask::Reactions(vec![2])]);
        // Nobody tells about those of a large group.
        assert_eq!(about_reactions(true, &quiet), [Ask::Reactions(vec![3, 2])]);
    }

    fn poll(id: i32, hash: i64, closed: bool) -> tl::types::Message {
        let question = tl::types::TextWithEntities { text: "Where?".into(), entities: Vec::new() }.into();
        let poll = tl::types::Poll {
            id: i64::from(id),
            closed,
            question,
            answers: Vec::new(),
            hash,
            ..tl::types::Poll::from_bytes(&no_poll()).unwrap()
        };
        let results = tl::types::PollResults::from_bytes(&[0; 4]).unwrap();
        let media = tl::types::MessageMediaPoll { poll: poll.into(), results: results.into(), attached_media: None };
        tl::types::Message { media: Some(media.into()), ..text(id, ANA, "") }
    }

    /// The bytes of a poll that says nothing.
    fn no_poll() -> Vec<u8> {
        let nothing = tl::enums::TextWithEntities::Entities(tl::types::TextWithEntities {
            text: String::new(),
            entities: Vec::new(),
        });
        let answers: Vec<tl::enums::PollAnswer> = Vec::new();
        [&[0; 12][..], &nothing.to_bytes(), &answers.to_bytes(), &[0; 8]].concat()
    }

    #[tokio::test]
    async fn open_polls_are_asked() {
        let b = bench("polls");
        for m in [poll(10, 7, false), poll(11, 8, true), text(12, ANA, "hi"), poll(13, 9, false)] {
            updates::receive(&b.shared, &m.into(), false);
        }
        let on_screen = seen(&b.shared, ANA);
        let first = Ask::Poll { id: 10, hash: 7 };
        // One each time, in turns.
        assert_eq!(about_polls(0, &on_screen), [Ask::Poll { id: 13, hash: 9 }]);
        assert_eq!(about_polls(1, &on_screen), std::slice::from_ref(&first));

        // Once it is over nobody asks again.
        let link = scripted(|_, request| {
            assert!(is_a::<messages::GetPollResults>(request));
            let tl::enums::MessageMedia::Poll(over) = poll(10, 70, true).media.unwrap() else { panic!() };
            let news = tl::types::UpdateMessagePoll {
                peer: None,
                msg_id: None,
                top_msg_id: None,
                poll_id: 10,
                poll: Some(over.poll),
                results: over.results,
            };
            let updates = vec![news.into()];
            let news = tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 };
            Ok(tl::enums::Updates::Updates(news).to_bytes())
        });
        ask(&b.shared, &link, ANA, first).await.unwrap();
        assert_eq!(about_polls(1, &seen(&b.shared, ANA)), [Ask::Poll { id: 13, hash: 9 }]);
    }

    #[tokio::test]
    async fn a_pause_of_the_server_makes_the_questions_seldom() {
        let mut pace = Pace::new(REACTIONS);
        pace.asked(None);
        assert_eq!(pace.every, REACTIONS);
        pace.asked(Some(100));
        assert!(pace.every == REACTIONS * 2 && pace.next > Instant::now() + Duration::from_secs(90));
        (0..9).for_each(|_| pace.asked(Some(1)));
        assert_eq!(pace.every, SELDOM);
    }
}
