//! Older messages. The phone has them and gives a page when it is asked; what
//! the user wants to jump to is looked for a few pages back.
//!
//! The phone is asked only while somebody waits for the answer.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::model::*;
use whatsapp_rust::prelude::*;

use crate::shared::{Shared, check, lock};
use crate::store::{Entry, HistoryEnd};
use crate::{errors, jid, texts};

/// Messages of one page.
const PAGE: u32 = 50;
/// How long the phone gets to answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// After so many pages in a row that did not come, none is asked for so long.
const FAILURES: u32 = 10;
const PAUSE: Duration = Duration::from_secs(2 * 3600);
/// Pages that are asked for to find one message.
const PAGES: usize = 5;

/// How the phone has been answering.
#[derive(Default)]
pub struct Pager {
    failures: u32,
    paused: Option<Instant>,
}

impl Pager {
    fn may_ask(&mut self, now: Instant) -> bool {
        if self.paused.is_some_and(|since| now.duration_since(since) >= PAUSE) {
            *self = Pager::default();
        }
        self.paused.is_none()
    }

    fn answered(&mut self, came: bool, now: Instant) {
        self.failures = if came { 0 } else { self.failures + 1 };
        self.paused = (self.failures >= FAILURES).then_some(now);
    }
}

/// What the phone is asked: the messages before one it knows.
#[derive(Debug, PartialEq)]
struct Request {
    chat: Jid,
    before: String,
    from_me: bool,
    /// In milliseconds, like everything the phone keeps of a message.
    ts: Timestamp,
    count: i32,
}

/// The page before the oldest message that is here.
fn request(shared: &Shared, chat: &str, oldest: &Entry, limit: u32) -> Result<Request> {
    let known = shared.store.chat(chat)?.history_jid;
    let address = known.as_deref().and_then(jid::parse).or_else(|| jid::parse(&oldest.wire_chat));
    Ok(Request {
        chat: address.context("not a WhatsApp chat")?,
        before: oldest.id.clone(),
        from_me: oldest.from_me,
        ts: oldest.ts,
        count: limit.clamp(1, PAGE) as i32,
    })
}

/// Asks for pages until what is looked for is here, a few at the most.
/// `page`: whether there are more.
async fn page_until<T, F>(mut here: impl FnMut() -> Result<Option<T>>, mut page: impl FnMut() -> F) -> Result<Option<T>>
where
    F: Future<Output = Result<bool>>,
{
    for _ in 0..PAGES {
        if let Some(found) = here()? {
            return Ok(Some(found));
        }
        if !page().await? {
            break;
        }
    }
    here()
}

impl Shared {
    /// Whether the phone may still have older messages of a chat. `None`: it
    /// is to be asked. A refusal says that it keeps them to itself.
    fn known_end(&self, chat: &str, oldest: &Entry) -> Result<Option<bool>> {
        let row = self.store.chat(chat)?;
        // The rest was taken out.
        if row.cleared_ts.is_some_and(|cleared| oldest.ts <= cleared) {
            return Ok(Some(false));
        }
        match row.history_end {
            Some(HistoryEnd::Nothing) => Ok(Some(false)),
            Some(HistoryEnd::NoAccess) => Err(Refused(texts::NO_ACCESS.into()).into()),
            Some(HistoryEnd::More) | None => Ok(None),
        }
    }

    /// Asks the phone for a page of older messages and waits until they are
    /// here. Returns whether there may be more.
    pub async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        self.may_reach(chat)?;
        if jid::kind(chat) == ChatKind::Channel {
            return Ok(false);
        }
        let Some(before) = self.store.oldest(chat)? else { return Ok(false) };
        let _turn = self.turn(&format!("older {chat}")).await;
        let Some(oldest) = self.store.oldest(chat)? else { return Ok(false) };
        if let Some(more) = self.known_end(chat, &oldest)? {
            return Ok(more);
        }
        if oldest.id != before.id {
            // A page came for somebody else meanwhile.
            return Ok(true);
        }
        let client = self.online()?;
        if !lock(&self.pager).may_ask(Instant::now()) {
            return Err(anyhow!(texts::NO_OLDER));
        }
        let ask = request(self, chat, &oldest, limit)?;
        let name = client.generate_message_id();
        // Registered first: the phone may answer before the call returns.
        let answer = self.await_history(name.as_str());
        let (from, count) = (ask.from_me, ask.count);
        if let Err(e) = client.fetch_message_history_with_id(&ask.chat, &ask.before, from, ask.ts, count, &name).await {
            self.forget_history(name.as_str());
            return Err(errors::refused(e));
        }
        let answer = tokio::time::timeout(ANSWER_WITHIN, answer).await;
        lock(&self.pager).answered(matches!(answer, Ok(Ok(_))), Instant::now());
        match answer {
            Ok(Ok(more)) => {
                // Without any message, the reason is what there is to say.
                match self.known_end(chat, &oldest) {
                    Ok(end) => Ok(end.unwrap_or(more)),
                    Err(_) if more => Ok(true),
                    Err(e) => Err(e),
                }
            }
            _ => {
                self.forget_history(name.as_str());
                Err(anyhow!(texts::NO_OLDER))
            }
        }
    }

    /// Brings a message that is not here, with those around it. Returns
    /// whether it is here now.
    pub async fn load_around(&self, chat: &str, message: &str) -> Result<bool> {
        let here = || Ok(self.store.has(chat, message)?.then_some(()));
        Ok(page_until(here, || self.load_older(chat, PAGE)).await?.is_some())
    }

    /// The message a jump leads to, brought if it has to be.
    pub async fn load_at(&self, chat: &str, anchor: &Anchor) -> Result<Option<String>> {
        match anchor {
            Anchor::Message(id) => Ok(self.load_around(chat, id).await?.then(|| id.clone())),
            Anchor::Time(ts) => self.first_at(chat, *ts, || self.load_older(chat, PAGE)).await,
            Anchor::FirstUnread => Ok(self.store.unread(chat)?.into_iter().next().map(|e| e.id)),
            Anchor::NextMention { after } => self.next_mention(chat, after.as_deref()),
            Anchor::NextReaction { after } => self.next_reaction(chat, after.as_deref()),
        }
    }

    /// The first message of a chat at a time or after it. It counts only when
    /// nothing between the two can be missing.
    async fn first_at<F>(&self, chat: &str, ts: Timestamp, page: impl FnMut() -> F) -> Result<Option<String>>
    where
        F: Future<Output = Result<bool>>,
    {
        let reached = || -> Result<Option<()>> {
            let Some(oldest) = self.store.oldest(chat)? else { return Ok(Some(())) };
            let all = oldest.ts <= ts || self.known_end(chat, &oldest).unwrap_or(Some(false)) == Some(false);
            Ok(all.then_some(()))
        };
        match page_until(reached, page).await? {
            Some(()) => self.store.first_since(chat, ts),
            None => Ok(None),
        }
    }

    /// Whether a message mentions me or answers one of mine.
    fn is_for_me(&self, entry: &Entry) -> bool {
        let Some(m) = self.host.get_message(&self.account, &entry.chat, &entry.id) else { return false };
        let mine = |id: &String| check("reading a message", self.store.entry(&entry.chat, id)).is_some_and(|e| e.from_me);
        m.mention || m.reply_to.as_ref().is_some_and(mine)
    }

    fn next_mention(&self, chat: &str, after: Option<&str>) -> Result<Option<String>> {
        let after = self.place_of(chat, after)?;
        let mut unread = self.store.unread(chat)?.into_iter().filter(|e| Some((e.ts, e.order)) > after);
        Ok(unread.find(|e| self.is_for_me(e)).map(|e| e.id))
    }

    fn next_reaction(&self, chat: &str, after: Option<&str>) -> Result<Option<String>> {
        let after = self.place_of(chat, after)?;
        let since = self.store.chat(chat)?.seen_ts.unwrap_or(0);
        for id in self.store.reacted_since(chat, since)? {
            if self.place_of(chat, Some(&id))? > after {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Where in its chat a message is.
    fn place_of(&self, chat: &str, id: Option<&str>) -> Result<Option<(Timestamp, i64)>> {
        let Some(id) = id else { return Ok(None) };
        Ok(self.store.entry(chat, id)?.map(|e| (e.ts, e.order)))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use whatsapp_rust::waproto::whatsapp::conversation::EndOfHistoryTransferType as End;

    use super::*;
    use crate::tests::{ANA, ANA_LID, Bench, GROUP, bench, conversation, envelope, stored};

    fn text(id: &str, ts: Timestamp) -> Entry {
        Entry {
            chat: ANA.into(),
            id: id.into(),
            wire_chat: ANA.into(),
            sender: ANA.into(),
            ts,
            kind: Some("text".into()),
            ..Entry::default()
        }
    }

    #[tokio::test]
    async fn history_request_is_in_milliseconds() {
        let b = bench();
        let oldest = Entry { from_me: true, ..text("1", 1_700_000_000_123) };
        let asked = request(&b.shared, ANA, &oldest, 200).unwrap();
        let chat: Jid = ANA.parse().unwrap();
        assert_eq!(asked, Request { chat, before: "1".into(), from_me: true, ts: 1_700_000_000_123, count: 50 });
        // The phone may know the chat by the other address of the person.
        b.shared.store.saw_history_jid(ANA, ANA_LID).unwrap();
        let asked = request(&b.shared, ANA, &oldest, 20).unwrap();
        assert_eq!((asked.chat.to_string().as_str(), asked.count), (ANA_LID, 20));
    }

    #[tokio::test]
    async fn a_call_line_is_no_anchor() {
        let b = bench();
        let line = |id: &str, ts| Entry { kind: Some("notice".into()), ..text(id, ts) };
        b.shared.store.add(&[line("call-3EB0", 1000), line("3EB0AA", 2000), text("1", 3000), text("2", 4000)]).unwrap();
        assert_eq!(b.shared.store.oldest(ANA).unwrap().unwrap().id, "1");
    }

    #[test]
    fn ten_failures_pause() {
        let start = Instant::now();
        let mut pager = Pager::default();
        for _ in 0..9 {
            pager.answered(false, start);
        }
        assert!(pager.may_ask(start));
        // One answer and it is counted anew.
        pager.answered(true, start);
        for _ in 0..9 {
            pager.answered(false, start);
        }
        assert!(pager.may_ask(start));
        pager.answered(false, start);
        assert!(!pager.may_ask(start) && !pager.may_ask(start + PAUSE - Duration::from_secs(1)));
        assert!(pager.may_ask(start + PAUSE));
        pager.answered(false, start + PAUSE);
        assert!(pager.may_ask(start + PAUSE));
    }

    /// Files a page of the phone that ends this way.
    fn page(b: &Bench, end: End, messages: &[(&str, u64)]) {
        let messages = messages.iter().map(|(id, ts)| stored(id, false, *ts, Some(wa::Message::text("old")))).collect();
        let mut c = conversation(ANA, messages);
        c.end_of_history_transfer_type = Some(end);
        b.shared.on_conversation(&c, true);
    }

    #[tokio::test]
    async fn end_marks_stop_asking() {
        let b = bench();
        // Nothing of this has a client: whoever asks says so.
        let asks = async || b.shared.load_older(ANA, 50).await.map_err(|e| e.to_string());
        page(&b, End::COMPLETE_ON_DEMAND_SYNC_BUT_MORE_MSG_REMAIN_ON_PRIMARY, &[("3", 1_600_000_300)]);
        assert_eq!(asks().await.unwrap_err(), texts::NO_CLIENT);
        page(&b, End::COMPLETE_ON_DEMAND_SYNC_WITH_MORE_MSG_ON_PRIMARY_BUT_NO_ACCESS, &[("2", 1_600_000_200)]);
        let e = b.shared.load_older(ANA, 50).await.unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>().map(|r| r.0.as_str()), Some(texts::NO_ACCESS));
        page(&b, End::COMPLETE_AND_NO_MORE_MESSAGE_REMAIN_ON_PRIMARY, &[("1", 1_600_000_100)]);
        assert_eq!(asks().await, Ok(false));
        // Nor is a jump worth a question then.
        assert!(!b.shared.load_around(ANA, "0").await.unwrap());
        assert_eq!(b.shared.load_at(ANA, &Anchor::Time(0)).await.unwrap().as_deref(), Some("1"));
        // Left to the phone, it says so instead.
        b.shared.store.close_chat(ANA);
        assert_eq!(asks().await.unwrap_err(), texts::PHONE_ONLY);
    }

    #[tokio::test]
    async fn around_stops_when_found() {
        let pages = Cell::new(0);
        let here = || Ok((pages.get() >= 3).then_some("found"));
        let page = async || {
            pages.set(pages.get() + 1);
            Ok(true)
        };
        assert_eq!(page_until(here, page).await.unwrap(), Some("found"));
        assert_eq!(pages.get(), 3);
        // What is here already costs nothing.
        assert_eq!(page_until(here, page).await.unwrap(), Some("found"));
        assert_eq!(pages.get(), 3);
    }

    #[tokio::test]
    async fn around_gives_up_after_five() {
        let pages = Cell::new(0);
        let last = Cell::new(u32::MAX);
        let page = async || {
            pages.set(pages.get() + 1);
            Ok(pages.get() < last.get())
        };
        assert_eq!(page_until(|| Ok(None::<()>), page).await.unwrap(), None);
        assert_eq!(pages.get(), 5);
        // And where the phone has nothing more, at once.
        pages.set(0);
        last.set(2);
        assert_eq!(page_until(|| Ok(None::<()>), page).await.unwrap(), None);
        assert_eq!(pages.get(), 2);
        // A phone that does not answer is told as it is.
        let silent = page_until(|| Ok(None::<()>), async || Err(anyhow!(texts::NO_OLDER))).await;
        assert_eq!(silent.unwrap_err().to_string(), texts::NO_OLDER);
    }

    #[tokio::test]
    async fn a_date_needs_no_exact_message() {
        let b = bench();
        let store = &b.shared.store;
        store.add(&[text("9", 90_000), text("8", 80_000)]).unwrap();
        let pages = Cell::new(0);
        let page = async || {
            let ts = 70_000 - pages.get() * 10_000;
            pages.set(pages.get() + 1);
            store.add(&[text(&format!("{}", ts / 10_000), ts)])?;
            Ok(true)
        };
        // Nothing was sent then: the next one is what the date shows.
        assert_eq!(b.shared.first_at(ANA, 55_000, page).await.unwrap().as_deref(), Some("6"));
        assert_eq!(pages.get(), 3);
        // Nothing is asked for a time that is here.
        assert_eq!(b.shared.first_at(ANA, 80_000, page).await.unwrap().as_deref(), Some("8"));
        assert_eq!(b.shared.first_at(ANA, 95_000, page).await.unwrap(), None);
        assert_eq!(pages.get(), 3);
        // Too far back, the oldest one here would be a wrong answer.
        assert_eq!(b.shared.first_at(ANA, -50_000, page).await.unwrap(), None);
        assert_eq!(pages.get(), 8);
    }

    /// A text of the group that mentions somebody.
    fn mentions(who: &str, answering: Option<&str>) -> wa::Message {
        let mut m = wa::Message::text("@x look");
        m.extended_text_message.get_or_insert_default().text = Some("@x look".into());
        m.conversation = None;
        let mut context = wa::ContextInfo::default();
        context.mentioned_jid = vec![who.into()];
        context.stanza_id = answering.map(str::to_string);
        m.set_context_info(context);
        m
    }

    #[tokio::test]
    async fn the_next_mention_is_the_oldest_unread_one() {
        let b = bench();
        let at = |id: &str, message: &wa::Message, seconds: i64| {
            let mut info = envelope(id, GROUP, ANA, None);
            info.timestamp = whatsapp_rust::wacore::time::from_secs(1_700_000_000 + seconds).unwrap();
            b.shared.on_message(message, &info, None);
        };
        let mention = mentions("5555@lid", None);
        at("1", &mention, 1);
        b.shared.store.mark_read(GROUP, Timestamp::MAX, false).unwrap();
        at("2", &wa::Message::text("hi"), 2);
        at("3", &mention, 3);
        at("4", &mentions(ANA, None), 4);
        at("5", &mention, 5);
        let next = async |anchor: Anchor| b.shared.load_at(GROUP, &anchor).await.unwrap();
        let after = |id: &str| Anchor::NextMention { after: Some(id.into()) };
        assert_eq!(next(Anchor::FirstUnread).await.as_deref(), Some("2"));
        assert_eq!(next(Anchor::NextMention { after: None }).await.as_deref(), Some("3"));
        assert_eq!((next(after("3")).await.as_deref(), next(after("5")).await), (Some("5"), None));

        // An answer to me counts as well.
        let mut info = envelope("6", GROUP, "34999@s.whatsapp.net", None);
        info.timestamp = whatsapp_rust::wacore::time::from_secs(1_700_000_006).unwrap();
        b.shared.on_message(&wa::Message::text("mine"), &info, None);
        at("7", &mentions(ANA, Some("6")), 7);
        assert_eq!(next(after("5")).await.as_deref(), Some("7"));

        // Reactions since the user was last here.
        b.shared.store.seen(GROUP, 1_700_000_010_000).unwrap();
        b.shared.reaction(GROUP, "6", ANA, "👍", 1_700_000_009_000);
        assert_eq!(next(Anchor::NextReaction { after: None }).await, None);
        b.shared.reaction(GROUP, "6", ANA, "❤️", 1_700_000_011_000);
        assert_eq!(next(Anchor::NextReaction { after: None }).await.as_deref(), Some("6"));
        assert_eq!(next(Anchor::NextReaction { after: Some("6".into()) }).await, None);
        // Those to what others wrote are not for me.
        b.shared.reaction(GROUP, "7", ANA, "👍", 1_700_000_011_000);
        assert_eq!(next(Anchor::NextReaction { after: Some("6".into()) }).await, None);
    }
}
