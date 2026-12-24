//! What was written in a chat and not sent yet, the same on every device.
//!
//! The server keeps one draft for each chat and topic, and tells the others
//! about it. A draft that comes back late would replace what is being typed, so
//! one is not taken while a save from here is on its way, nor when it is older
//! than the last one that went out. The same goes for the answer to a save that
//! something newer from here has overtaken.

use std::sync::Arc;

use anyhow::Result;
use confluence_core::model::{SendOptions, Timestamp};
use grammers_tl_types as tl;

use crate::ids::{ChatRef, Thread};
use crate::link::{Link, explain};
use crate::shared::{Shared, check, lock, now_ms};
use crate::{errors, manage, outgoing, peers, updates};

/// How much the server's clock may be behind.
const MARGIN: i64 = 2000;
/// Row of the store's `state`: whether the drafts were read after signing in.
pub const READ: &str = "drafts";

/// What was done from here to the draft of a chat.
#[derive(Debug, Clone, Copy, Default)]
pub struct Own {
    /// Saves on their way.
    under_way: u32,
    /// When the last one got there.
    saved: Timestamp,
    /// Goes up with each of them, and with each message that took one along.
    turn: u64,
    /// The server may have a draft that is not shown here: of a save it has not
    /// answered.
    unsure: bool,
}

/// A save on its way, for as long as this lives.
struct Saving<'a> {
    shared: &'a Shared,
    chat: ChatRef,
    turn: u64,
}

impl<'a> Saving<'a> {
    fn start(shared: &'a Shared, chat: ChatRef) -> Self {
        let mut drafts = lock(&shared.drafts);
        let own = drafts.entry(chat).or_default();
        (own.under_way, own.turn, own.unsure) = (own.under_way + 1, own.turn + 1, true);
        Saving { shared, chat, turn: own.turn }
    }

    /// The server has it. Returns whether it is still the last word from here.
    fn is_there(&self) -> bool {
        let mut drafts = lock(&self.shared.drafts);
        let own = drafts.entry(self.chat).or_default();
        own.unsure = own.turn != self.turn;
        !own.unsure
    }
}

impl Drop for Saving<'_> {
    fn drop(&mut self) {
        lock(&self.shared.drafts).entry(self.chat).or_default().under_way -= 1;
    }
}

/// The text of a draft, unless there is none, and when it was written.
fn read(draft: &tl::enums::DraftMessage) -> (Option<&str>, Option<Timestamp>) {
    let ms = |date: i32| i64::from(date) * 1000;
    match draft {
        tl::enums::DraftMessage::Empty(d) => (None, d.date.map(ms)),
        tl::enums::DraftMessage::Message(d) => (Some(d.message.as_str()).filter(|t| !t.is_empty()), Some(ms(d.date))),
    }
}

/// Whether what was done here is newer than a draft from that time.
fn is_late(shared: &Shared, chat: ChatRef, at: Timestamp) -> bool {
    let own = lock(&shared.drafts).get(&chat).copied().unwrap_or_default();
    // Before the program was started. Of topics nothing is kept.
    let before = chat.thread.is_none().then(|| check("reading a chat", shared.store.draft_saved(chat.peer)));
    let saved = own.saved.max(before.flatten().unwrap_or(0));
    own.under_way > 0 || (saved > 0 && at < saved + MARGIN)
}

fn show(shared: &Shared, chat: ChatRef, text: Option<&str>, at: Timestamp, saved: bool) {
    if chat.thread.is_some() {
        return shared.update_part(chat, |c| c.draft = text.map(str::to_string));
    }
    check("saving a draft", shared.store.set_draft(chat.peer, text, at, saved));
    shared.update_known_chat(chat.peer, |_| {});
}

/// Takes over a draft from another device.
pub fn arrived(shared: &Shared, u: &tl::types::UpdateDraftMessage) {
    let thread = match (&u.saved_peer_id, u.top_msg_id) {
        (Some(person), _) => Some(Thread::Person(peers::of(person))),
        (None, root) => root.map(Thread::Message),
    };
    let chat = ChatRef { peer: peers::of(&u.peer), thread };
    let (text, at) = read(&u.draft);
    let at = at.unwrap_or_else(now_ms);
    if !is_late(shared, chat, at) {
        show(shared, chat, text, at, false);
    }
}

/// Same, one that came with the chat list, before the chat is shown.
pub fn listed(shared: &Shared, chat: i64, draft: Option<&tl::enums::DraftMessage>) {
    let (text, at) = draft.map(read).unwrap_or_default();
    // Nothing is there now, whenever that began.
    let at = at.unwrap_or_else(now_ms);
    if !is_late(shared, chat.into(), at) {
        check("saving a draft", shared.store.set_draft(chat, text, at, false));
    }
}

/// `text` empty takes the draft away.
fn request(shared: &Shared, chat: ChatRef, text: &str) -> Result<tl::functions::messages::SaveDraft> {
    Ok(tl::functions::messages::SaveDraft {
        no_webpage: false,
        invert_media: false,
        // Which topic it is for goes where a message says what it answers.
        reply_to: outgoing::reply(shared, &chat, &SendOptions::default())?,
        peer: shared.input(chat.peer)?,
        message: text.to_string(),
        entities: None,
        media: None,
        effect: None,
        suggested_post: None,
        rich_message: None,
    })
}

/// The draft from here is the one that counts now.
fn saved(shared: &Shared, chat: ChatRef, text: &str) {
    let now = now_ms();
    lock(&shared.drafts).entry(chat).or_default().saved = now;
    show(shared, chat, Some(text).filter(|t| !t.is_empty()), now, true);
}

pub async fn save(shared: &Shared, link: &Link, chat: ChatRef, text: Option<&str>) -> Result<()> {
    let text = text.filter(|t| !t.trim().is_empty()).unwrap_or_default();
    let request = request(shared, chat, text)?;
    if text.is_empty() && chat.thread.is_none() && !may_be_there(shared, chat)? {
        // A message that was sent has taken it along.
        return Ok(());
    }
    let saving = Saving::start(shared, chat);
    manage::agreed(link.call(&request).await.map_err(errors::refused)?)?;
    if saving.is_there() {
        saved(shared, chat, text);
    }
    Ok(())
}

/// Whether the server has a draft of this chat, as far as known here.
fn may_be_there(shared: &Shared, chat: ChatRef) -> Result<bool> {
    let unsure = lock(&shared.drafts).get(&chat).is_some_and(|own| own.unsure);
    Ok(unsure || shared.store.listed(chat.peer)?.draft.is_some())
}

/// Where the drafts of a chat are, for `sent`.
pub fn turn(shared: &Shared, chat: ChatRef) -> u64 {
    lock(&shared.drafts).get(&chat).map_or(0, |own| own.turn)
}

/// Something was sent to a chat, which takes away on the server the draft that
/// was there. `turn`: as it was when the message left, for what was written
/// after that is no part of it.
pub fn sent(shared: &Shared, chat: ChatRef, turn: u64) {
    let own = {
        let mut drafts = lock(&shared.drafts);
        match drafts.get_mut(&chat) {
            Some(own) if own.turn != turn => return,
            Some(own) => {
                // What is still on its way may get there after the message.
                let before = std::mem::replace(own, Own { turn: turn + 1, unsure: own.under_way > 0, ..*own });
                before.unsure
            }
            None => false,
        }
    };
    let shown = || shared.host.get_chat(&shared.account, &chat.to_string()).is_some_and(|c| c.draft.is_some());
    if own || shown() {
        saved(shared, chat, "");
    }
}

/// Reads the drafts of all chats, once after signing in. Later ones come by
/// themselves.
pub async fn fetch(shared: &Arc<Shared>, link: &Link) -> Result<()> {
    if shared.store.number(READ)?.is_some() {
        return Ok(());
    }
    let answer = link.call(&tl::functions::messages::GetAllDrafts {}).await.map_err(explain)?;
    updates::apply(shared, &answer, |u| matches!(u, tl::enums::Update::DraftMessage(_)));
    shared.store.set_number(READ, 1)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use confluence_core::backend::Host;
    use confluence_core::model::Chat;

    use super::*;
    use crate::link::tests::silent_link;
    use crate::peers::channel;
    use crate::tests::{ANA, bench, draft};
    use crate::updates::handle;

    fn update(chat: i64, top_msg_id: Option<i32>, draft: tl::enums::DraftMessage) -> tl::enums::Update {
        let peer = peers::testing::peer(chat);
        tl::types::UpdateDraftMessage { peer, top_msg_id, saved_peer_id: None, draft }.into()
    }

    #[tokio::test]
    async fn an_incoming_draft_reaches_the_chat() {
        let b = bench("draft-in");
        let forum = channel(9);
        b.shared.update_chat(ANA, |_| {});
        b.shared.update_chat(forum, |_| {});
        let topic = ChatRef { peer: forum, thread: Some(Thread::Message(77)) }.to_string();
        b.host.upsert_chat(Chat { id: topic.clone(), ..Chat::default() });
        let of = |chat: &str| b.host.get_chat("", chat).unwrap().draft;
        handle(&b.shared, &update(ANA, None, draft("see you", 1_700_000_000)));
        assert_eq!(of("5").as_deref(), Some("see you"));
        handle(&b.shared, &update(forum, Some(77), draft("in the topic", 1_700_000_000)));
        assert_eq!((of(&topic).as_deref(), of(&forum.to_string())), (Some("in the topic"), None));
        // One of a topic that is no chat here is not taken for the forum's.
        handle(&b.shared, &update(forum, Some(78), draft("elsewhere", 1_700_000_000)));
        assert_eq!(of(&forum.to_string()), None);
        // Taken away there: with a date or without.
        for date in [Some(1_700_000_001), None] {
            handle(&b.shared, &update(ANA, None, draft("again", 1_700_000_000)));
            assert!(of("5").is_some());
            handle(&b.shared, &update(ANA, None, tl::types::DraftMessageEmpty { date }.into()));
            assert_eq!(of("5"), None);
        }
    }

    #[tokio::test]
    async fn an_old_draft_does_not_replace_a_newer_own_one() {
        let b = bench("draft-own");
        b.shared.update_chat(ANA, |_| {});
        let of = || b.shared.host.get_chat("", "5").unwrap().draft;
        let chat = ChatRef::from(ANA);
        let now = (now_ms() / 1000) as i32;
        saved(&b.shared, chat, "mine");
        handle(&b.shared, &update(ANA, None, draft("before", now - 1)));
        assert_eq!(of().as_deref(), Some("mine"));
        // Also when the program was started again since.
        lock(&b.shared.drafts).clear();
        handle(&b.shared, &update(ANA, None, draft("before", now - 1)));
        assert_eq!(of().as_deref(), Some("mine"));
        handle(&b.shared, &update(ANA, None, draft("after", now + 10)));
        assert_eq!(of().as_deref(), Some("after"));
        // While one is on its way nothing else counts.
        let saving = Saving::start(&b.shared, chat);
        handle(&b.shared, &update(ANA, None, draft("meanwhile", now + 20)));
        assert_eq!(of().as_deref(), Some("after"));
        drop(saving);
        handle(&b.shared, &update(ANA, None, draft("later", now + 20)));
        assert_eq!(of().as_deref(), Some("later"));
    }

    #[tokio::test]
    async fn an_empty_text_clears() {
        let b = bench("draft-clear");
        b.shared.update_chat(ANA, |_| {});
        let of = || b.shared.host.get_chat("", "5").unwrap().draft;
        let ask = |chat, text| request(&b.shared, chat, text).unwrap();
        let topic = ChatRef { peer: channel(9), thread: Some(Thread::Message(77)) };
        assert_eq!((ask(ANA.into(), "").message.as_str(), ask(ANA.into(), "hi").reply_to), ("", None));
        let Some(tl::enums::InputReplyTo::Message(to)) = ask(topic, "hi").reply_to else { panic!("no topic") };
        assert_eq!((to.reply_to_msg_id, to.top_msg_id), (77, Some(77)));
        saved(&b.shared, ANA.into(), "hi");
        assert_eq!(of().as_deref(), Some("hi"));
        saved(&b.shared, ANA.into(), "");
        assert_eq!(of(), None);
        // So does a message that is sent, and only where there was one.
        saved(&b.shared, ANA.into(), "hi");
        sent(&b.shared, ANA.into(), 0);
        assert_eq!(of(), None);
        sent(&b.shared, topic, 0);
        assert!(!lock(&b.shared.drafts).contains_key(&topic));
    }

    #[tokio::test]
    async fn what_was_cleared_does_not_come_back_with_a_late_answer() {
        let b = bench("draft-late");
        b.shared.update_chat(ANA, |_| {});
        let chat = ChatRef::from(ANA);
        let (link, _pool) = silent_link();
        // Whether the server is asked. It says nothing, and the wait is given up.
        let asks = async |text| {
            let mut saving = Box::pin(save(&b.shared, &link, chat, text));
            tokio::time::timeout(Duration::from_millis(50), saving.as_mut()).await.is_err() && link.outstanding() == 1
        };
        // There is nothing to take away.
        assert!(!asks(None).await);
        // One is on its way.
        let first = Saving::start(&b.shared, chat);
        assert!(asks(None).await);
        // The answer to it says nothing any more, and nobody knows whether what
        // came after got there.
        assert!(!first.is_there());
        drop(first);
        assert!(asks(None).await);
        // Once the last word is there, nothing has to be said again.
        let last = Saving::start(&b.shared, chat);
        assert!(last.is_there());
        drop(last);
        assert!(!asks(Some("  ")).await);
        assert_eq!(lock(&b.shared.drafts)[&chat].under_way, 0);
    }

    #[tokio::test]
    async fn a_message_takes_along_what_was_written_before_it_left() {
        let b = bench("draft-sent");
        b.shared.update_chat(ANA, |_| {});
        let of = || b.shared.host.get_chat("", "5").unwrap().draft;
        let chat = ChatRef::from(ANA);
        // A save the message overtakes: neither its answer nor late news of it
        // bring the text back.
        let saving = Saving::start(&b.shared, chat);
        sent(&b.shared, chat, turn(&b.shared, chat));
        assert!(!saving.is_there());
        drop(saving);
        handle(&b.shared, &update(ANA, None, draft("hello", (now_ms() / 1000) as i32 - 1)));
        assert_eq!(of(), None);
        // It may have got there after the message, which is made sure of.
        assert!(may_be_there(&b.shared, chat).unwrap());
        // One that begins once the message has left is the next message's.
        let left = turn(&b.shared, chat);
        let next = Saving::start(&b.shared, chat);
        assert!(next.is_there());
        saved(&b.shared, chat, "and another thing");
        drop(next);
        sent(&b.shared, chat, left);
        assert_eq!(of().as_deref(), Some("and another thing"));
        sent(&b.shared, chat, turn(&b.shared, chat));
        assert!(of().is_none() && !may_be_there(&b.shared, chat).unwrap());
    }
}
