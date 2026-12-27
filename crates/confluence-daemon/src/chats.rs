//! What is done with a whole conversation and with the people in it: pinned,
//! put away, marked, emptied, left, deleted, blocked, reported and
//! administered, and what is written there and not sent yet.
//!
//! The network is always asked first, and what it keeps changes when it tells
//! of it. What only this device keeps changes here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use confluence_core::backend::{BackendRef, Host};
use confluence_core::ipc::Event;
use confluence_core::model::*;
use tokio::sync::Notify;

use crate::hub::{Hub, NO_ACCOUNT, NO_CHAT, lock};
use crate::rules::{self, NOT_IN_CHAT, NOT_ON_ACCOUNT, NOT_SERVED};
use crate::storage;

/// Messages that go with a chat are named one by one up to so many. When more
/// go, the chat is said to be gone and to be there again: it is read anew.
const NAMED: usize = 50;
/// Most contacts in one answer.
const MOST_CONTACTS: usize = 500;
/// How long a network that let the account leave a chat has to say that the
/// chat stays in the list.
const STAYS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 2 });
/// How long after the last letter a network is told what was written.
const DRAFT_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 1000 });
/// Longest a network may take to write that down, and all of them together when
/// the service ends.
const DRAFT_PATIENCE: Duration = Duration::from_secs(30);
const LAST_DRAFTS: Duration = Duration::from_secs(2);

pub const BAD_REQUEST: &str = "Bad request";
pub const ONLY_REPORTED: &str = "It was reported, but blocking or leaving failed";

/// What is to be reported of a chat, and what follows once it was.
#[derive(Default)]
pub(crate) struct Report {
    pub messages: Vec<String>,
    pub option: Option<String>,
    pub text: Option<String>,
    pub block: bool,
    pub leave: bool,
}

/// A change of what is written in a chat of which its network does not know.
pub(crate) struct Untold {
    /// When it is told.
    due: Instant,
    /// Which one it is, among all of the chat.
    change: u64,
    /// Somebody sees to it. Nobody does after it failed, until the next one or
    /// until the account is back.
    telling: bool,
    hurry: Arc<Notify>,
}

/// By account and chat.
pub(crate) type Drafts = Mutex<HashMap<(String, String), Untold>>;

fn allowed(account: &Account, chat: &Chat, name: &str) -> Result<()> {
    if !rules::may(account, chat, name) {
        bail!(NOT_IN_CHAT);
    }
    Ok(())
}

/// The names that an administrator needs for something, all of them. Nothing:
/// this service does not do it.
fn needed_for(action: &AdminAction) -> Option<&'static [&'static str]> {
    Some(match action {
        AdminAction::Rename { .. } => &[cap::ADMIN_NAME],
        AdminAction::Describe { .. } => &[cap::ADMIN_DESCRIPTION],
        AdminAction::Add { .. } | AdminAction::Invite { .. } => &[cap::ADMIN_ADD],
        AdminAction::Remove { delete_messages: false, .. } => &[cap::ADMIN_REMOVE],
        AdminAction::Remove { delete_messages: true, .. } => &[cap::ADMIN_REMOVE, cap::MSG_DELETE_OTHERS],
        AdminAction::Role { role: MemberRole::Member | MemberRole::Admin, rights: None, tag: None, .. } => &[cap::ADMIN_ROLES],
        _ => return None,
    })
}

impl Hub {
    fn known(&self, account: &str, chat: &str) -> Result<(Account, Chat)> {
        let about = self.account(account).ok_or_else(|| anyhow!(NO_ACCOUNT))?;
        let chat = self.get_chat(account, chat).ok_or_else(|| anyhow!(NO_CHAT))?;
        Ok((about, chat))
    }

    /// An account that can be asked for something now.
    fn reachable(&self, account: &str) -> Result<(BackendRef, Account)> {
        let about = self.account(account).ok_or_else(|| anyhow!(NO_ACCOUNT))?;
        Ok((self.backend(account)?, about))
    }

    /// The same, about one of its chats.
    fn reach(&self, account: &str, chat: &str) -> Result<(BackendRef, Account, Chat)> {
        let (backend, about) = self.reachable(account)?;
        let chat = self.get_chat(account, chat).ok_or_else(|| anyhow!(NO_CHAT))?;
        Ok((backend, about, chat))
    }

    pub(crate) async fn pin(&self, account: &str, chat: &str, pinned: bool) -> Result<()> {
        let (backend, about, stored) = self.reach(account, chat)?;
        allowed(&about, &stored, cap::CHAT_PIN)?;
        if pinned
            && !stored.pinned
            && let Some(limit) = about.limits.pinned_chats
            && lock(&self.store).pinned_chats(account)? >= limit
        {
            bail!(rules::say::PINS);
        }
        backend.set_pinned(chat, pinned).await?;
        if stored.pinned == pinned {
            // For the network it is no news: whoever asked hears of it.
            self.tell_chat(account, chat);
        }
        Ok(())
    }

    pub(crate) async fn archive(&self, account: &str, chat: &str, archived: bool) -> Result<()> {
        let (backend, about, stored) = self.reach(account, chat)?;
        allowed(&about, &stored, cap::CHAT_ARCHIVE)?;
        backend.set_archived(chat, archived).await?;
        if stored.archived == archived {
            self.tell_chat(account, chat);
        }
        Ok(())
    }

    /// Marks a chat as unread by hand, or takes the mark away, which tells
    /// nobody that anything was read. A network that has no such mark is not
    /// asked, and the mark is of this device.
    pub(crate) async fn set_unread(&self, account: &str, chat: &str, unread: bool) -> Result<()> {
        let (about, stored) = self.known(account, chat)?;
        if rules::may(&about, &stored, cap::CHAT_UNREAD) {
            self.backend(account)?.set_unread(chat, unread).await?;
        }
        if self.amend_chat(account, chat, |c| c.marked_unread = unread).is_none() {
            self.tell_chat(account, chat);
        }
        Ok(())
    }

    /// Whether a chat has such a mark that its network knows of.
    pub(crate) fn is_marked_on_network(&self, account: &str, chat: &str) -> bool {
        self.known(account, chat).is_ok_and(|(about, chat)| chat.marked_unread && rules::may(&about, &chat, cap::CHAT_UNREAD))
    }

    /// Whoever writes in a chat has seen it: the mark goes.
    pub(crate) fn answered_in(&self, account: &str, chat: &str) {
        let marked = self.is_marked_on_network(account, chat);
        self.amend_chat(account, chat, |c| c.marked_unread = false);
        if marked && let Ok(backend) = self.backend(account) {
            let (account, chat) = (account.to_string(), chat.to_string());
            tokio::spawn(async move {
                if let Err(e) = backend.set_unread(&chat, false).await {
                    log::warn!("[chats] telling {account} that a chat is not unread: {e:#}");
                }
            });
        }
    }

    /// Empties a chat, which stays in the list: on its network when that can be
    /// done there, and otherwise on this device alone. What was not sent yet
    /// stays, and so does what comes while this is done.
    pub(crate) async fn clear_chat(&self, account: &str, chat: &str, for_everyone: bool, keep_starred: bool) -> Result<()> {
        let (about, stored) = self.known(account, chat)?;
        if for_everyone {
            allowed(&about, &stored, cap::CHAT_CLEAR_ALL)?;
        }
        let _pending = self.is_pending();
        // The time of the last message, not that of the clock here: the one of
        // the network may be behind it.
        let last = lock(&self.store).newest_message(account, chat)?.map_or(stored.last_ts, |m| m.ts);
        // Its network may take the messages away itself.
        let mut files = self.files_of(account, chat);
        if for_everyone || rules::may(&about, &stored, cap::CHAT_CLEAR) {
            self.backend(account)?.clear_chat(chat, for_everyone, keep_starred).await?;
        }
        self.end_downloads_of_chat(account, chat).await;
        files.extend(self.files_of(account, chat));
        self.empty(account, chat, last, keep_starred)?;
        self.drop_unshown(files).await;
        Ok(())
    }

    /// Takes the messages of a chat until that time off this device, and tells
    /// everybody.
    pub(crate) fn empty(&self, account: &str, chat: &str, until: Timestamp, keep_starred: bool) -> Result<()> {
        {
            let store = lock(&self.store);
            // A history that comes back unasked does not show them again.
            let gone = store.together(|store| {
                store.set_cleared_before(account, chat, until.max(store.cleared_before(account, chat)?))?;
                store.clear_chat(account, chat, until, keep_starred)
            })?;
            Self::follow_newest(&store, account, chat);
            let Some(mut stored) = store.chat(account, chat)? else { return Ok(()) };
            let (left, _) = store.messages(account, chat, None, NAMED as u32)?;
            let came = left.iter().filter(|m| m.ts > until && !m.outgoing).count() as u32;
            (stored.unread, stored.mentions) = (stored.unread.min(came), stored.mentions.min(came));
            store.save_chat(&stored)?;
            // Told with the store at hand: what comes next is told after this.
            let of = || (account.to_string(), chat.to_string());
            if gone.len() > NAMED {
                let (account, chat) = of();
                self.emit(Event::ChatRemoved { account, chat });
            } else {
                for message in gone {
                    let (account, chat) = of();
                    self.emit(Event::MessageRemoved { account, chat, message });
                }
            }
            self.emit(Event::Chat { chat: stored });
        }
        self.withdraw(account, chat);
        Ok(())
    }

    /// The user is back in a chat, which shows its history again.
    fn come_back(&self, account: &str, chat: &str) {
        if let Err(e) = lock(&self.store).reopen(account, chat) {
            log::error!("[chats] showing the history of a chat again: {e:#}");
        }
    }

    /// The files that the messages of a chat have.
    fn files_of(&self, account: &str, chat: &str) -> Vec<String> {
        lock(&self.store).paths_of(account, chat).unwrap_or_else(|e| {
            log::error!("[chats] looking for the files of a chat: {e:#}");
            Vec::new()
        })
    }

    /// Deletes files whose messages have gone. That it fails changes nothing
    /// about those.
    async fn drop_unshown(&self, files: Vec<String>) {
        if files.is_empty() {
            return;
        }
        if let Err(e) = self.delete_files(move |hub, roots| storage::drop_unshown(&hub.store, roots, &files)).await {
            log::error!("[chats] deleting the files of a chat: {e:#}");
        }
    }

    pub(crate) async fn delete_chat(&self, account: &str, chat: &str, for_everyone: bool) -> Result<()> {
        let (backend, about, stored) = self.reach(account, chat)?;
        allowed(&about, &stored, if for_everyone { cap::CHAT_DELETE_ALL } else { cap::CHAT_DELETE })?;
        let _pending = self.is_pending();
        let files = self.files_of(account, chat);
        if for_everyone { backend.delete_chat_for_everyone(chat).await? } else { backend.delete_chat(chat).await? }
        self.forget_chat(account, chat, files).await;
        Ok(())
    }

    /// Takes a chat off this device after its network did, with its messages,
    /// `files` and the others they have, what waits there to be sent, and what
    /// was written.
    async fn forget_chat(&self, account: &str, chat: &str, mut files: Vec<String>) {
        self.take_back_all(account, chat);
        self.end_transfers_of_chat(account, chat).await;
        files.extend(self.files_of(account, chat));
        // Its backend may have done it, and told of it.
        if self.get_chat(account, chat).is_some() {
            self.remove_chat(account, chat);
        }
        self.drop_unshown(files).await;
    }

    pub(crate) async fn leave_chat(&self, account: &str, chat: &str, delete: bool) -> Result<()> {
        let (backend, about, stored) = self.reach(account, chat)?;
        // That one asked to be let in can always be taken back.
        if stored.membership != Membership::Requested {
            allowed(&about, &stored, cap::CHAT_LEAVE)?;
            if delete {
                allowed(&about, &stored, cap::CHAT_DELETE)?;
            }
        }
        let _pending = self.is_pending();
        let files = self.files_of(account, chat);
        backend.leave_chat(chat, delete).await?;
        self.fail_unsent(account, chat, fail::NOT_MEMBER);
        if delete || !self.stays_left(account, chat).await {
            self.forget_chat(account, chat, files).await;
        }
        Ok(())
    }

    /// Whether the network keeps a chat that was left in the list, which it
    /// says by what it tells of it.
    async fn stays_left(&self, account: &str, chat: &str) -> bool {
        let since = Instant::now();
        while let Some(stored) = self.get_chat(account, chat) {
            if matches!(stored.membership, Membership::Left | Membership::Removed | Membership::Banned) {
                return true;
            }
            if since.elapsed() >= STAYS {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    /// Blocks somebody, or lifts that. `user` may be the id of a direct chat.
    pub(crate) async fn set_blocked(&self, account: &str, user: &str, blocked: bool) -> Result<()> {
        let (backend, about) = self.reachable(account)?;
        match self.get_chat(account, user).filter(|chat| chat.kind == ChatKind::Direct) {
            Some(chat) => {
                allowed(&about, &chat, cap::CHAT_BLOCK)?;
                backend.set_blocked(user, blocked).await?;
                if self.amend_chat(account, user, |c| c.blocked = blocked).is_none() {
                    self.tell_chat(account, user);
                }
            }
            // There may be a chat with this person under another id: its
            // backend knows, and tells of it. An account that blocks people
            // names that, or blocking in its chats.
            None if [cap::ACCOUNT_BLOCKED, cap::CHAT_BLOCK].iter().any(|name| rules::may(&about, &Chat::default(), name)) => {
                backend.set_blocked(user, blocked).await?
            }
            None => bail!(NOT_ON_ACCOUNT),
        }
        Ok(())
    }

    /// Reports a chat, or messages of it, or answers what its network asked
    /// about that. What was wanted with it is done once it was reported.
    pub(crate) async fn report(&self, account: &str, chat: &str, report: Report) -> Result<ReportStep> {
        let (backend, about, stored) = self.reach(account, chat)?;
        let Report { messages, option, text, block, leave } = report;
        allowed(&about, &stored, cap::CHAT_REPORT)?;
        if !messages.is_empty() {
            allowed(&about, &stored, cap::MSG_REPORT)?;
        }
        let _pending = self.is_pending();
        // They may be gone afterwards.
        let blocked = if block { self.reported(&stored, &messages) } else { Vec::new() };
        let step = backend.report(chat, &messages, option.as_deref(), text.as_deref()).await?;
        if !step.done {
            return Ok(step);
        }
        // Each is tried, whatever became of those before it.
        let mut failed = Vec::new();
        if block && blocked.is_empty() {
            failed.push(anyhow!("nobody to block"));
        }
        for user in &blocked {
            failed.extend(self.set_blocked(account, user, true).await.err());
        }
        if leave {
            failed.extend(self.leave_chat(account, chat, false).await.err());
        }
        for e in &failed {
            log::warn!("[chats] {account}: after a report: {e:#}");
        }
        if !failed.is_empty() {
            bail!(ONLY_REPORTED);
        }
        Ok(step)
    }

    /// Who is blocked with a report: the other side of a direct chat, and
    /// elsewhere those who wrote the messages.
    fn reported(&self, chat: &Chat, messages: &[String]) -> Vec<String> {
        if chat.kind == ChatKind::Direct {
            return vec![chat.id.clone()];
        }
        let written = messages.iter().filter_map(|id| self.get_message(&chat.account, &chat.id, id));
        let mut senders: Vec<String> = written.filter(|m| !m.outgoing).map(|m| m.sender).collect();
        senders.sort();
        senders.dedup();
        senders
    }

    pub(crate) async fn contacts(&self, account: &str, query: Option<&str>) -> Result<Vec<Contact>> {
        let (backend, about) = self.reachable(account)?;
        if !about.features.contacts {
            bail!(NOT_ON_ACCOUNT);
        }
        let mut found = backend.contacts(query.map(str::trim).filter(|query| !query.is_empty())).await?;
        found.retain(|c| c.chat.as_ref().is_none_or(|id| self.active_chat(account, id)));
        found.truncate(MOST_CONTACTS);
        for contact in &mut found {
            contact.account = account.to_string();
        }
        Ok(found)
    }

    pub(crate) async fn start_chat(&self, account: &str, contact: &str) -> Result<Chat> {
        let (backend, about) = self.reachable(account)?;
        if !about.features.contacts {
            bail!(NOT_ON_ACCOUNT);
        }
        let chat = backend.start_chat(contact).await?;
        self.require_chat(account, &chat)?;
        self.come_back(account, &chat);
        self.get_chat(account, &chat).ok_or_else(|| anyhow!(NO_CHAT))
    }

    pub(crate) async fn create_group(&self, account: &str, name: &str, members: &[String]) -> Result<Chat> {
        let (backend, about) = self.reachable(account)?;
        if !about.features.new_group {
            bail!(NOT_ON_ACCOUNT);
        }
        let name = name.trim();
        if name.is_empty() {
            bail!(BAD_REQUEST);
        }
        let _pending = self.is_pending();
        let chat = backend.create_group(name, members).await?;
        self.require_chat(account, &chat)?;
        self.come_back(account, &chat);
        self.get_chat(account, &chat).ok_or_else(|| anyhow!(NO_CHAT))
    }

    pub(crate) async fn chat_details(&self, account: &str, chat: &str) -> Result<ChatDetails> {
        let (backend, about, stored) = self.reach(account, chat)?;
        // The page of a chat is offered by the flag, whatever the chat lists.
        if !about.features.details {
            allowed(&about, &stored, cap::INFO_PAGE)?;
        }
        let details = backend.chat_details(chat).await?;
        Ok(ChatDetails { account: account.to_string(), chat: chat.to_string(), ..details })
    }

    /// Changes a group, or who is in it. It takes as long as it takes: some
    /// networks do it in several steps, which are not to be cut short.
    pub(crate) async fn administer(&self, account: &str, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        let Some(needed) = needed_for(action) else { bail!(NOT_SERVED) };
        let (backend, about, stored) = self.reach(account, chat)?;
        for name in needed {
            allowed(&about, &stored, name)?;
        }
        match action {
            AdminAction::Rename { name } if name.trim().is_empty() => bail!(BAD_REQUEST),
            AdminAction::Add { users, .. } | AdminAction::Invite { users } | AdminAction::Remove { users, .. } if users.is_empty() => {
                bail!(BAD_REQUEST)
            }
            _ => {}
        }
        let _pending = self.is_pending();
        let result = backend.administer(chat, action).await?;
        // The list of a chat says nothing of who is in it: whoever shows that
        // asks for it anew when the chat is told of.
        self.tell_chat(account, chat);
        Ok(result)
    }

    /// Keeps what is written in a chat and not sent. Its network is told when
    /// no more is written for a moment, and at once when nothing is left.
    pub(crate) fn set_draft(&self, account: &str, chat: &str, text: Option<String>) -> Result<()> {
        let text = text.filter(|text| !text.trim().is_empty());
        let (about, stored) = self.known(account, chat)?;
        if stored.draft == text {
            return Ok(());
        }
        let pause = if text.is_some() { DRAFT_PAUSE } else { Duration::ZERO };
        let shared = rules::may(&about, &stored, cap::CHAT_DRAFT);
        self.amend_chat(account, chat, |c| {
            // Both with the store at hand: whoever sees that there is something
            // to tell finds this text there, and not the one before it, and
            // what the network says from now on is older.
            if shared {
                self.tell_draft((account.to_string(), chat.to_string()), pause);
            }
            c.draft = text;
        });
        Ok(())
    }

    /// What was sent is not a draft any more: a text, whatever had been kept of
    /// it, or a caption that is the draft.
    pub(crate) fn draft_has_left(&self, account: &str, chat: &str, caption: Option<&str>) {
        let draft = self.get_chat(account, chat).and_then(|c| c.draft);
        if draft.is_some_and(|draft| caption.is_none_or(|caption| caption.trim() == draft.trim()))
            && let Err(e) = self.set_draft(account, chat, None)
        {
            log::warn!("[chats] forgetting a draft: {e:#}");
        }
    }

    /// Whether a network does not know yet what is written in a chat. What it
    /// says of it then is older than that.
    pub(crate) fn is_untold(&self, account: &str, chat: &str) -> bool {
        lock(&self.drafts).contains_key(&(account.to_string(), chat.to_string()))
    }

    /// Has the network of a chat told of its draft after that time. One that
    /// changes is told of while the store is held.
    fn tell_draft(&self, of: (String, String), after: Duration) {
        let due = Instant::now() + after;
        let mut drafts = lock(&self.drafts);
        let hurry = Arc::default();
        let untold = drafts.entry(of.clone()).or_insert(Untold { due, change: 0, telling: false, hurry });
        untold.due = due;
        untold.change += 1;
        untold.hurry.notify_one();
        if !std::mem::replace(&mut untold.telling, true) {
            self.transfers.spawn(self.arc().see_to_draft(of, untold.hurry.clone()));
        }
    }

    /// What was written in a chat is in another one now, whose network is told
    /// of it.
    pub(crate) fn draft_moved(&self, account: &str, chat: &str) {
        self.tell_draft((account.to_string(), chat.to_string()), DRAFT_PAUSE);
    }

    /// Does not wait any longer to tell of a draft, if there is one to tell of.
    pub(crate) fn hurry_draft(&self, of: &(String, String)) {
        if let Some(untold) = lock(&self.drafts).get_mut(of).filter(|untold| untold.telling) {
            untold.due = Instant::now();
            untold.hurry.notify_one();
        }
    }

    /// Tells a network what is written in one of its chats once it is time,
    /// and again when that has changed meanwhile.
    async fn see_to_draft(self: Arc<Hub>, of: (String, String), hurry: Arc<Notify>) {
        let _pending = self.is_pending();
        loop {
            let Some((due, change)) = lock(&self.drafts).get(&of).map(|untold| (untold.due, untold.change)) else { return };
            if let Some(wait) = due.checked_duration_since(Instant::now()).filter(|wait| !wait.is_zero()) {
                // It may be put off, or hurried.
                let _ = tokio::time::timeout(wait, hurry.notified()).await;
                continue;
            }
            let told = self.give_draft(&of).await;
            let mut drafts = lock(&self.drafts);
            let Some(untold) = drafts.get_mut(&of) else { return };
            if untold.change == change {
                match told {
                    Ok(()) => drop(drafts.remove(&of)),
                    Err(e) => {
                        log::warn!("[chats] telling {} of a draft: {e:#}", of.0);
                        untold.telling = false;
                    }
                }
                return;
            }
        }
    }

    async fn give_draft(&self, (account, chat): &(String, String)) -> Result<()> {
        let backend = self.backend(account)?;
        self.require_chat(account, chat)?;
        let draft = self.get_chat(account, chat).and_then(|c| c.draft);
        tokio::time::timeout(DRAFT_PATIENCE, backend.set_draft(chat, draft.as_deref())).await?
    }

    /// Tries again with the drafts that an account could not be told of.
    pub(crate) fn tell_failed_drafts(&self, account: &str) {
        let failed: Vec<_> =
            lock(&self.drafts).iter().filter(|((of, _), untold)| of == account && !untold.telling).map(|(of, _)| of.clone()).collect();
        for of in failed {
            self.tell_draft(of, Duration::ZERO);
        }
    }

    /// Tells of every draft before the service ends.
    pub(crate) async fn tell_drafts_now(&self) {
        let waiting: Vec<_> = lock(&self.drafts).keys().cloned().collect();
        for of in &waiting {
            self.hurry_draft(of);
        }
        let since = Instant::now();
        while lock(&self.drafts).values().any(|untold| untold.telling) && since.elapsed() < LAST_DRAFTS {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

// A test keeps to one thread, whatever its runtime has, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use confluence_core::ipc::{Reply, Request};
    use tokio::sync::broadcast;

    use super::*;
    use crate::hub::CAPS;
    use crate::hub::tests::{Fake, hub, link, message, seed, set, told, told_chats, until};
    use crate::stickers::tests::{ENV, Folder};

    fn chat() -> Chat {
        Chat { account: "demo-1".into(), id: "c".into(), name: "Ana".into(), ..Default::default() }
    }

    fn list(caps: &[&str]) -> Vec<String> {
        caps.iter().map(|name| name.to_string()).collect()
    }

    /// An account whose chat allows that, and nothing else.
    fn with(name: &str, caps: &[&str]) -> (Arc<Hub>, Arc<Fake>, Folder) {
        let (hub, dir) = hub(name);
        let fake = Arc::new(Fake::default());
        *lock(&fake.caps) = list(caps);
        link(&hub, "demo-1", Protocol::Demo, Some(fake.clone()));
        hub.upsert_chat(Chat { caps: Some(list(caps)), ..chat() });
        (hub, fake, dir)
    }

    fn text(body: &str) -> Content {
        Content::Text { body: body.into() }
    }

    fn now(hub: &Hub) -> Chat {
        hub.get_chat("demo-1", "c").expect("the chat")
    }

    /// The account and the chat a request is about, and the rest of it.
    fn of(kind: &str, rest: serde_json::Value) -> Request {
        let mut request = serde_json::json!({"method": kind, "account": "demo-1", "chat": "c"});
        request.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        serde_json::from_value(request).unwrap_or_else(|e| panic!("{kind}: {e}"))
    }

    async fn ask(hub: &Arc<Hub>, kind: &str, rest: serde_json::Value) -> std::result::Result<Reply, String> {
        match hub.handle(of(kind, rest)).await {
            Reply::Error { message } => Err(message),
            reply => Ok(reply),
        }
    }

    async fn refused(hub: &Arc<Hub>, kind: &str, rest: serde_json::Value) -> String {
        ask(hub, kind, rest).await.unwrap_err()
    }

    /// The ids of the messages there are.
    fn left(hub: &Hub) -> Vec<String> {
        lock(&hub.store).messages("demo-1", "c", None, 500).unwrap().0.into_iter().map(|m| m.id).collect()
    }

    /// A message with a file in the folder of its account.
    fn with_file(hub: &Hub, id: &str, ts: Timestamp, chat: &str, name: &str) -> std::path::PathBuf {
        let path = hub.media_dir("demo-1").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        let media = Media { path: Some(path.to_string_lossy().into_owned()), ..Default::default() };
        hub.upsert_message(Message { chat: chat.into(), ..message(id, ts, Content::Media(media)) }, false);
        path
    }

    /// Which chats and messages went, in the order in which it was told.
    fn told_gone(events: &mut broadcast::Receiver<Event>) -> Vec<String> {
        told(events, |e| match e {
            Event::ChatRemoved { chat, .. } => Some(format!("chat {chat}")),
            Event::MessageRemoved { message, .. } => Some(message),
            Event::Chat { .. } => Some("told".into()),
            _ => None,
        })
    }

    #[tokio::test]
    async fn caps_name_everything_already_served() {
        use cap::*;
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-caps", CAPS);
        let file = |kind: &str| json!({"media": {"kind": kind, "path": "/nowhere"}});
        let item = |kind: &str, rest: serde_json::Value| {
            let mut item = json!({"type": kind});
            item.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            of("send", json!({"item": item}))
        };
        let photo = |with: &str| item("media", json!({"kind": "image", "path": "/nowhere", with: true}));
        let video = |with: &str| item("media", json!({"kind": "video", "path": "/nowhere", with: true}));
        let entity = |kind: &str| item("text", json!({"body": " ", "entities": [{"start": 0, "len": 1, "kind": kind}]}));
        let chosen = |options: serde_json::Value| of("send", json!({"item": {"type": "text", "body": " "}, "options": options}));
        let later = crate::hub::now_ms() + 3_600_000;
        let action = |kind: &str, rest: serde_json::Value| {
            let mut action = json!({"do": kind});
            action.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            json!({"action": action})
        };
        let served = [
            (of("send_text", json!({"body": " "})), vec![SEND_TEXT]),
            (of("send_text", json!({"body": " ", "reply_to": "m"})), vec![SEND_TEXT, SEND_REPLY]),
            (of("send_media", file("image")), vec![SEND_PHOTO]),
            (of("send_media", file("video")), vec![SEND_VIDEO]),
            (of("send_media", file("file")), vec![SEND_FILE]),
            (of("send_media", file("audio")), vec![SEND_AUDIO]),
            (of("send_media", file("voice")), vec![SEND_VOICE]),
            (of("send_sticker", json!({"sticker": "none"})), vec![SEND_STICKER]),
            (item("sticker", json!({"sticker": "none"})), vec![SEND_STICKER]),
            (entity("bold"), vec![SEND_TEXT, SEND_FORMAT]),
            (entity("mention"), vec![SEND_TEXT, SEND_MENTION]),
            (entity("emoji"), vec![SEND_TEXT, SEND_CUSTOM_EMOJI]),
            (photo("view_once"), vec![SEND_PHOTO, SEND_VIEW_ONCE]),
            (photo("spoiler"), vec![SEND_PHOTO, SEND_SPOILER]),
            (item("media", json!({"kind": "image", "path": "/nowhere", "quality": "hd"})), vec![SEND_PHOTO, SEND_HD]),
            (video("round"), vec![SEND_ROUND]),
            (video("gif"), vec![SEND_GIF]),
            (item("album", json!({"items": []})), vec![SEND_ALBUM]),
            (item("poll", json!({"question": " "})), vec![SEND_POLL]),
            (item("poll", json!({"question": " ", "quiz": true})), vec![SEND_POLL, SEND_QUIZ]),
            (item("location", json!({"latitude": 91_000_000})), vec![SEND_LOCATION]),
            (item("contacts", json!({"contacts": []})), vec![SEND_CONTACT]),
            (item("dice", json!({"emoji": " "})), vec![SEND_DICE]),
            (item("event", json!({"name": " "})), vec![SEND_EVENT]),
            (item("checklist", json!({"title": " "})), vec![SEND_CHECKLIST]),
            (chosen(json!({"silent": true})), vec![SEND_TEXT, SEND_SILENT]),
            (chosen(json!({"at": later})), vec![SEND_TEXT, SEND_SCHEDULE]),
            (chosen(json!({"preview": {"url": "x"}})), vec![SEND_TEXT, SEND_PREVIEW]),
            (chosen(json!({"reply_to": "m", "quote": "x"})), vec![SEND_TEXT, SEND_REPLY, SEND_QUOTE]),
            (of("react", json!({"message": "m", "emoji": "x"})), vec![MSG_REACT, MSG_REACT_ANY]),
            (of("edit_message", json!({"message": "m", "body": "x"})), vec![MSG_EDIT]),
            (of("delete_message", json!({"message": "m", "for_everyone": true})), vec![MSG_DELETE_ALL]),
            (of("forward", json!({"message": "m", "to_account": "demo-1", "to_chat": "c"})), vec![MSG_FORWARD]),
            (of("call", json!({"action": {"action": "start", "chat": "c", "video": false}})), vec![CALL_VOICE]),
            (of("call", json!({"action": {"action": "start", "chat": "c", "video": true}})), vec![CALL_VIDEO]),
            (of("set_chat_muted", json!({})), vec![CHAT_MUTE]),
            (of("set_chat_pinned", json!({"pinned": true})), vec![CHAT_PIN]),
            (of("set_chat_archived", json!({"archived": true})), vec![CHAT_ARCHIVE]),
            (of("set_chat_unread", json!({"unread": true})), vec![CHAT_UNREAD]),
            (of("clear_chat", json!({})), vec![CHAT_CLEAR]),
            (of("clear_chat", json!({"for_everyone": true})), vec![CHAT_CLEAR_ALL]),
            (of("report", json!({"messages": []})), vec![CHAT_REPORT]),
            (of("report", json!({"messages": ["m"]})), vec![CHAT_REPORT, MSG_REPORT]),
            (of("set_draft", json!({"text": "x"})), vec![CHAT_DRAFT]),
            (of("chat_details", json!({})), vec![INFO_PAGE]),
            (of("create_group", json!({"name": "g", "members": []})), vec![NEW_GROUP]),
            (of("administer", action("rename", json!({"name": "x"}))), vec![ADMIN_NAME]),
            (of("administer", action("describe", json!({"text": "x"}))), vec![ADMIN_DESCRIPTION]),
            (of("administer", action("add", json!({"users": ["u"]}))), vec![ADMIN_ADD]),
            (of("administer", action("invite", json!({"users": ["u"]}))), vec![ADMIN_ADD]),
            (of("administer", action("remove", json!({"users": ["u"]}))), vec![ADMIN_REMOVE]),
            (of("administer", action("role", json!({"user": "u", "role": "admin"}))), vec![ADMIN_ROLES]),
            (of("set_blocked", json!({"user": "c", "blocked": true})), vec![CHAT_BLOCK]),
            (of("set_blocked", json!({"user": "u", "blocked": true})), vec![ACCOUNT_BLOCKED]),
            (of("leave_chat", json!({"delete": false})), vec![CHAT_LEAVE]),
            (of("delete_chat", json!({})), vec![CHAT_DELETE]),
            (of("delete_chat", json!({"for_everyone": true})), vec![CHAT_DELETE_ALL]),
            (of("fetch_pack", json!({"pack": "none"})), vec![PACKS]),
            (of("set_pack_network", json!({"pack": "none", "network": "demo", "present": true})), vec![PACKS_OWN]),
        ];
        let mut named = Vec::new();
        for (request, names) in served {
            hub.upsert_chat(Chat { caps: Some(list(CAPS)), ..chat() });
            if let Reply::Error { message } = hub.handle(request).await {
                let refusals = [NOT_SERVED, NOT_IN_CHAT, rules::say::NOT_THIS_KIND, rules::say::NO_REPLIES, rules::say::NO_SCHEDULING];
                assert!(!refusals.contains(&message.as_str()), "{names:?}: {message}");
            }
            for name in &names {
                assert!(CAPS.contains(name), "{name}");
            }
            named.extend(names);
        }
        // And nothing is announced that no request does.
        for name in CAPS {
            assert!(named.contains(name), "{name}");
        }
        assert_eq!(named.iter().collect::<std::collections::HashSet<_>>().len(), CAPS.len());
        // What a chat lists goes through the same names.
        let caps = Some(list(&["never.heard.of", cap::CHAT_PIN, cap::CHAT_PIN]));
        hub.upsert_chat(Chat { caps, ..chat() });
        assert_eq!(now(&hub).caps, Some(list(&[cap::CHAT_PIN])));
    }

    #[tokio::test]
    async fn a_chat_is_pinned_and_archived_by_its_network() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-pin", &[cap::CHAT_PIN]);
        let mut events = hub.subscribe();
        ask(&hub, "set_chat_pinned", json!({"pinned": true})).await.unwrap();
        // It is pinned when the network says so.
        assert!(!now(&hub).pinned && told_chats(&mut events).is_empty());
        assert_eq!(refused(&hub, "set_chat_archived", json!({"archived": true})).await, NOT_IN_CHAT);
        // Whoever asks for what it is already hears of it.
        ask(&hub, "set_chat_pinned", json!({"pinned": false})).await.unwrap();
        assert_eq!(told_chats(&mut events).len(), 1);
        assert_eq!(fake.asked(), ["pin c true", "pin c false"]);
        *lock(&fake.fails) = Some("pin");
        assert_eq!(refused(&hub, "set_chat_pinned", json!({"pinned": true})).await, "not now");

        // A chat without a list follows the flags of its account.
        hub.upsert_chat(Chat { caps: None, ..chat() });
        assert_eq!(refused(&hub, "set_chat_pinned", json!({"pinned": true})).await, NOT_IN_CHAT);
        let able = Arc::new(Fake::default());
        *lock(&able.features) = Features { archive: true, ..Default::default() };
        link(&hub, "demo-2", Protocol::Demo, Some(able.clone()));
        hub.upsert_chat(Chat { account: "demo-2".into(), ..chat() });
        ask(&hub, "set_chat_archived", json!({"account": "demo-2", "archived": true})).await.unwrap();
        assert_eq!(able.asked(), ["archive c true"]);

        assert_eq!(refused(&hub, "set_chat_pinned", json!({"chat": "nobody", "pinned": true})).await, NO_CHAT);
        assert_eq!(refused(&hub, "set_chat_pinned", json!({"account": "nobody", "pinned": true})).await, NO_ACCOUNT);
        set(&hub, json!({"accounts": {"connect": {"demo-2": false}}})).await.unwrap();
        assert_eq!(refused(&hub, "set_chat_archived", json!({"account": "demo-2", "archived": true})).await, crate::hub::PAUSED);
    }

    #[tokio::test]
    async fn deleting_drops_rows_files_and_draft() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, dir) = with("chats-delete", &[cap::CHAT_DELETE, cap::CHAT_DRAFT]);
        let mine = with_file(&hub, "m1", 1, "c", "one.jpg");
        let shared = with_file(&hub, "m2", 2, "c", "two.jpg");
        hub.upsert_chat(Chat { id: "other".into(), ..chat() });
        with_file(&hub, "m3", 3, "other", "two.jpg");
        // What was sent from a folder of the user stays there.
        let own = dir.join("own.jpg");
        std::fs::write(&own, b"x").unwrap();
        let media = Media { path: Some(own.to_string_lossy().into_owned()), ..Default::default() };
        hub.upsert_message(Message { outgoing: true, ..message("m4", 4, Content::Media(media)) }, false);
        ask(&hub, "set_draft", json!({"text": "half a"})).await.unwrap();

        *lock(&fake.fails) = Some("drop");
        assert_eq!(refused(&hub, "delete_chat", json!({})).await, "not now");
        assert!(left(&hub).len() == 3 && mine.exists());
        *lock(&fake.fails) = None;
        assert_eq!(refused(&hub, "delete_chat", json!({"for_everyone": true})).await, NOT_IN_CHAT);

        let mut events = hub.subscribe();
        ask(&hub, "delete_chat", json!({})).await.unwrap();
        assert!(hub.get_chat("demo-1", "c").is_none() && left(&hub).is_empty());
        assert!(!mine.exists() && shared.exists() && own.exists());
        assert_eq!(told_gone(&mut events), ["chat c"]);
        assert!(!hub.is_untold("demo-1", "c"));
        // Nothing comes back with the chat, and nobody is told of its draft.
        hub.upsert_chat(chat());
        assert_eq!(now(&hub).draft, None);
        tokio::time::sleep(DRAFT_PAUSE * 2).await;
        assert!(!fake.asked().iter().any(|asked| asked.starts_with("draft")));
        // The one of the other chat goes with it, now that nothing shows it.
        ask(&hub, "delete_chat", json!({"chat": "other"})).await.unwrap_err();
        hub.upsert_chat(Chat { id: "other".into(), caps: Some(list(&[cap::CHAT_DELETE_ALL])), ..chat() });
        ask(&hub, "delete_chat", json!({"chat": "other", "for_everyone": true})).await.unwrap();
        assert!(!shared.exists());
        assert_eq!(fake.asked().pop().unwrap(), "drop other for everyone");
    }

    #[tokio::test]
    async fn small_pictures_go_with_the_last_that_shows_them() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-small", &[cap::CHAT_DELETE, cap::CHAT_CLEAR]);
        hub.upsert_chat(Chat { id: "other".into(), ..now(&hub) });
        let folder = hub.media_dir("demo-1");
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, b"x").unwrap();
            Some(path.to_string_lossy().into_owned())
        };
        let there = || {
            let names = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            names
        };
        let put = |chat: &str, id: &str, media: Media, reply: Option<ReplyPreview>, image: Option<String>| {
            let preview = image.map(|image| LinkPreview { image: Some(image), ..Default::default() });
            hub.upsert_message(Message { chat: chat.into(), reply, preview, ..message(id, 1, Content::Media(media)) }, false);
        };
        let shows = |name: &str| Some(ReplyPreview { thumbnail: file(name), ..Default::default() });
        let live = Media { path: file("live.jpg"), motion_path: file("live.mp4"), thumbnail: file("thumb-live.jpg"), ..Default::default() };
        put("c", "m1", live, None, file("thumb-page.jpg"));
        put("c", "m2", Media { thumbnail: file("abc-preview"), ..Default::default() }, shows("thumb-reply.jpg"), None);
        put("c", "m3", Media { thumbnail: file("thumb-quoted.jpg"), ..Default::default() }, None, None);
        // Those of a sticker and of a person are not of the message.
        put("c", "m4", Media { path: file("sticker-1.webp"), thumbnail: file("avatar-1"), ..Default::default() }, None, None);
        // An answer in the other chat shows one of them.
        put("other", "m5", Media::default(), shows("thumb-quoted.jpg"), None);

        ask(&hub, "clear_chat", json!({})).await.unwrap();
        assert_eq!(there(), ["avatar-1", "sticker-1.webp", "thumb-quoted.jpg"]);
        ask(&hub, "delete_chat", json!({"chat": "other"})).await.unwrap();
        assert_eq!(there(), ["avatar-1", "sticker-1.webp"]);
    }

    #[tokio::test]
    async fn a_backend_upsert_keeps_the_hubs_mark() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-mark", &[cap::SEND_TEXT]);
        let marked = || now(&hub).marked_unread;
        let mark = async |unread: bool| ask(&hub, "set_chat_unread", json!({"unread": unread})).await.unwrap();
        mark(true).await;
        assert!(marked() && fake.asked().is_empty());
        hub.upsert_chat(Chat { caps: Some(list(&[cap::SEND_TEXT])), unread: 2, ..chat() });
        assert!(marked());
        // Reading takes it away, and so does an answer, and the hand that set it.
        ask(&hub, "mark_read", json!({})).await.unwrap();
        assert!(!marked() && now(&hub).unread == 0);
        mark(true).await;
        ask(&hub, "send_text", json!({"body": "here"})).await.unwrap();
        assert!(!marked());
        mark(true).await;
        mark(false).await;
        assert!(!marked());
        assert!(!fake.asked().iter().any(|asked| asked.starts_with("unread")));

        // A network that has the mark is told, and what it says is what holds.
        let theirs = |marked_unread| Chat { caps: Some(list(&[cap::CHAT_UNREAD, cap::SEND_TEXT])), marked_unread, ..chat() };
        hub.upsert_chat(theirs(false));
        mark(true).await;
        assert!(marked());
        hub.upsert_chat(theirs(false));
        assert!(!marked());
        hub.upsert_chat(theirs(true));
        ask(&hub, "mark_read", json!({})).await.unwrap();
        assert!(!marked());
        mark(true).await;
        ask(&hub, "send_text", json!({"body": "again"})).await.unwrap();
        assert!(!marked());
        let told = || fake.asked().into_iter().filter(|asked| asked.starts_with("unread")).collect::<Vec<_>>();
        until("the network to be told", || told().len() == 4).await;
        assert_eq!(told(), ["unread c true", "unread c false", "unread c true", "unread c false"]);
        *lock(&fake.fails) = Some("unread");
        assert_eq!(refused(&hub, "set_chat_unread", json!({"unread": true})).await, "not now");
        assert!(!marked());
    }

    #[tokio::test]
    async fn equal_chat_upsert_is_silent() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-silent", &[cap::CHAT_PIN]);
        let mut events = hub.subscribe();
        // In whatever order the names come, and with those of another version.
        hub.upsert_chat(Chat { caps: Some(list(&["never.heard.of", cap::CHAT_PIN])), ..chat() });
        assert!(told_chats(&mut events).is_empty());
        hub.upsert_chat(Chat { caps: Some(Vec::new()), ..chat() });
        assert_eq!(told_chats(&mut events).len(), 1);
    }

    #[tokio::test]
    async fn a_chat_is_emptied_and_stays() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-clear", &[cap::CHAT_CLEAR]);
        let file = with_file(&hub, "m1", 1000, "c", "one.jpg");
        hub.upsert_message(Message { starred: true, ..message("m2", 2000, text("kept")) }, false);
        hub.upsert_message(message("m3", 3000, text("gone")), true);
        hub.upsert_chat(Chat { unread: 2, mentions: 1, caps: Some(list(&[cap::CHAT_CLEAR])), ..chat() });
        let unsent = Message { outgoing: true, status: Delivery::Failed, ..message("local-1", 2500, text("unsent")) };
        seed(&hub, unsent);
        assert_eq!(now(&hub).unread, 2);
        let mut events = hub.subscribe();
        assert_eq!(refused(&hub, "clear_chat", json!({"for_everyone": true})).await, NOT_IN_CHAT);
        ask(&hub, "clear_chat", json!({"keep_starred": true})).await.unwrap();
        assert_eq!(fake.asked(), ["clear c false true"]);
        assert_eq!(left(&hub), ["m2", "local-1"]);
        assert!(!file.exists() && now(&hub).preview == "unsent");
        assert_eq!((now(&hub).unread, now(&hub).mentions), (0, 0));
        let mut gone = told_gone(&mut events);
        assert_eq!(gone.pop().unwrap(), "told");
        gone.sort();
        assert_eq!(gone, ["m1", "m3"]);

        // Many go with one event, after which the chat is there anew. Here only:
        // its network cannot, and is not asked.
        hub.upsert_chat(Chat { caps: Some(Vec::new()), ..chat() });
        for n in 0..=NAMED {
            hub.upsert_message(message(&format!("n{n}"), 4000 + n as i64, text("x")), false);
        }
        told_gone(&mut events);
        ask(&hub, "clear_chat", json!({})).await.unwrap();
        assert_eq!(told_gone(&mut events), ["chat c", "told"]);
        assert_eq!((left(&hub), fake.asked().len()), (vec!["local-1".to_string()], 1));

        // Nothing goes when the network says no.
        hub.upsert_chat(Chat { caps: Some(list(&[cap::CHAT_CLEAR])), ..chat() });
        hub.upsert_message(message("m9", 9000, text("x")), false);
        *lock(&fake.fails) = Some("clear");
        assert_eq!(refused(&hub, "clear_chat", json!({})).await, "not now");
        assert_eq!(left(&hub), ["local-1", "m9"]);
    }

    #[tokio::test]
    async fn the_pin_limit_is_enforced() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-pins", &[cap::CHAT_PIN]);
        hub.update_account("demo-1", |about| about.limits.pinned_chats = Some(2), false);
        let pinned = |id: &str, archived| Chat { id: id.into(), pinned: true, archived, caps: Some(list(&[cap::CHAT_PIN])), ..chat() };
        hub.upsert_chat(pinned("one", false));
        // Those that are archived have a list of their own.
        hub.upsert_chat(pinned("away", true));
        ask(&hub, "set_chat_pinned", json!({"pinned": true})).await.unwrap();
        hub.upsert_chat(pinned("two", false));
        assert_eq!(refused(&hub, "set_chat_pinned", json!({"pinned": true})).await, rules::say::PINS);
        // One of them is not one more, and can be taken from there.
        ask(&hub, "set_chat_pinned", json!({"chat": "two", "pinned": true})).await.unwrap();
        ask(&hub, "set_chat_pinned", json!({"chat": "two", "pinned": false})).await.unwrap();
        hub.upsert_chat(Chat { pinned: false, ..pinned("two", false) });
        ask(&hub, "set_chat_pinned", json!({"pinned": true})).await.unwrap();
        assert_eq!(fake.asked(), ["pin c true", "pin two true", "pin two false", "pin c true"]);
    }

    #[tokio::test]
    async fn clear_without_the_capability_stays_here_and_survives_a_resync() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-clear-here", &[cap::SEND_TEXT]);
        let history = || vec![message("m1", 1000, text("one")), message("m2", 2000, text("two"))];
        hub.upsert_messages(history());
        ask(&hub, "clear_chat", json!({})).await.unwrap();
        assert!(left(&hub).is_empty() && fake.asked().is_empty());
        // The network, which knows nothing of it, tells all of it again.
        hub.upsert_messages(history());
        hub.upsert_message(message("m0", 500, text("older still")), false);
        assert!(left(&hub).is_empty() && now(&hub).preview.is_empty());
    }

    #[tokio::test]
    async fn a_message_newer_than_the_last_one_survives_a_clear() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-clear-newer", &[cap::CHAT_CLEAR]);
        hub.upsert_message(message("m1", 1000, text("one")), false);
        ask(&hub, "clear_chat", json!({})).await.unwrap();
        // It was on its way, and its clock is not the one of this device.
        hub.upsert_message(message("m2", 1001, text("two")), true);
        assert_eq!((left(&hub), now(&hub).preview.as_str()), (vec!["m2".to_string()], "two"));
    }

    #[tokio::test]
    async fn reading_clears_unread_mentions_and_mark() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-read", &[cap::CHAT_UNREAD]);
        let caps = || Some(list(&[cap::CHAT_UNREAD]));
        hub.upsert_chat(Chat { unread: 3, mentions: 1, marked_unread: true, caps: caps(), ..chat() });
        let state = || Some(now(&hub)).map(|chat| (chat.unread, chat.mentions, chat.marked_unread)).unwrap();
        assert_eq!(state(), (3, 1, true));
        ask(&hub, "mark_read", json!({})).await.unwrap();
        assert_eq!(state(), (0, 0, false));
    }

    #[tokio::test]
    async fn an_archived_chat_stays_archived_when_a_message_arrives() {
        let _guard = lock(&ENV);
        let (hub, _fake, _dir) = with("chats-archived", &[cap::CHAT_ARCHIVE]);
        hub.upsert_chat(Chat { archived: true, unread: 1, caps: Some(list(&[cap::CHAT_ARCHIVE])), ..chat() });
        hub.upsert_message(message("m1", 1000, text("one")), true);
        hub.upsert_messages(vec![message("m2", 2000, text("two"))]);
        assert!(now(&hub).archived && now(&hub).preview == "two");
        // Its network may say otherwise.
        hub.upsert_chat(Chat { unread: 2, caps: Some(list(&[cap::CHAT_ARCHIVE])), ..chat() });
        assert!(!now(&hub).archived);
    }

    #[tokio::test]
    async fn a_group_that_was_left_stays_when_its_network_keeps_it() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-leave", &[cap::CHAT_LEAVE]);
        let group = |membership| Chat { kind: ChatKind::Group, caps: Some(list(&[cap::CHAT_LEAVE])), membership, ..chat() };
        hub.upsert_chat(group(Membership::Member));
        hub.upsert_message(message("m", 1, text("x")), false);
        // Leaving and deleting is more than leaving.
        assert_eq!(refused(&hub, "leave_chat", json!({"delete": true})).await, NOT_IN_CHAT);
        // The network tells of it a little later.
        let telling = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            hub.upsert_chat(group(Membership::Left));
        };
        let (reply, ()) = tokio::join!(ask(&hub, "leave_chat", json!({"delete": false})), telling);
        reply.unwrap();
        assert!(now(&hub).membership == Membership::Left && left(&hub) == ["m"]);

        // One that says nothing keeps no chat.
        hub.upsert_chat(group(Membership::Member));
        ask(&hub, "leave_chat", json!({"delete": false})).await.unwrap();
        assert!(hub.get_chat("demo-1", "c").is_none() && left(&hub).is_empty());

        // The backend deletes it with the same request.
        hub.upsert_chat(Chat { caps: Some(list(&[cap::CHAT_LEAVE, cap::CHAT_DELETE])), ..group(Membership::Member) });
        let mut events = hub.subscribe();
        ask(&hub, "leave_chat", json!({"delete": true})).await.unwrap();
        assert_eq!(told_gone(&mut events), ["chat c"]);
        assert_eq!(fake.asked(), ["leave c false", "leave c false", "leave c true"]);
        // A request to be let in is taken back, whatever the chat allows.
        hub.upsert_chat(Chat { caps: Some(Vec::new()), ..group(Membership::Requested) });
        ask(&hub, "leave_chat", json!({"delete": true})).await.unwrap();
        assert!(hub.get_chat("demo-1", "c").is_none());
    }

    #[tokio::test]
    async fn somebody_is_blocked_with_their_chat() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-block", &[cap::CHAT_BLOCK]);
        let block = async |user: &str, blocked: bool| ask(&hub, "set_blocked", json!({"user": user, "blocked": blocked})).await;
        block("c", true).await.unwrap();
        assert!(now(&hub).blocked);
        block("c", false).await.unwrap();
        assert!(!now(&hub).blocked);
        // Somebody without a chat, as the account allows it.
        block("u", true).await.unwrap();
        assert_eq!(fake.asked(), ["block c true", "block c false", "block u true"]);
        hub.upsert_chat(Chat { caps: Some(Vec::new()), ..chat() });
        assert_eq!(block("c", true).await.unwrap_err(), NOT_IN_CHAT);
        link(&hub, "demo-2", Protocol::Demo, Some(Arc::default()));
        let elsewhere = json!({"account": "demo-2", "user": "u", "blocked": true});
        assert_eq!(refused(&hub, "set_blocked", elsewhere).await, NOT_ON_ACCOUNT);
    }

    #[tokio::test]
    async fn an_account_blocks_people_by_a_name_of_its_own() {
        use serde_json::json;
        let _guard = lock(&ENV);
        // Only its direct chats list `chat.block`, and the account does not.
        let (hub, fake, _dir) = with("chats-block-people", &[cap::ACCOUNT_BLOCKED]);
        let caps = list(&[cap::CHAT_REPORT, cap::MSG_REPORT]);
        hub.upsert_chat(Chat { kind: ChatKind::Group, caps: Some(caps), ..chat() });
        hub.upsert_message(Message { sender: "v".into(), ..message("m", 1, text("x")) }, false);
        ask(&hub, "set_blocked", json!({"user": "u", "blocked": true})).await.unwrap();
        // A group is nobody, but its network may know better.
        ask(&hub, "report", json!({"messages": ["m"], "block": true})).await.unwrap();
        assert_eq!(fake.asked(), ["block u true", r#"report c ["m"] None"#, "block v true"]);
        // A direct chat is asked for itself, whatever its account can do.
        hub.upsert_chat(Chat { caps: Some(Vec::new()), ..chat() });
        assert_eq!(refused(&hub, "set_blocked", json!({"user": "c", "blocked": true})).await, NOT_IN_CHAT);
    }

    #[tokio::test]
    async fn a_report_blocks_and_leaves_after_it_is_done() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let caps = [cap::CHAT_REPORT, cap::MSG_REPORT, cap::CHAT_BLOCK, cap::CHAT_LEAVE];
        let (hub, fake, _dir) = with("chats-report", &caps);
        hub.upsert_chat(Chat { kind: ChatKind::Group, caps: Some(list(&caps)), ..chat() });
        for (id, sender, outgoing) in [("m1", "u", false), ("m2", "u", false), ("m3", "me", true)] {
            hub.upsert_message(Message { sender: sender.into(), outgoing, ..message(id, 1, text("x")) }, false);
        }
        let options = vec![("spam".to_string(), "Spam".to_string())];
        lock(&fake.steps).push(ReportStep { options: options.clone(), ..Default::default() });
        let mut what = json!({"messages": ["m1", "m2", "m3"], "block": true, "leave": true});
        let Reply::Report { step } = ask(&hub, "report", what.clone()).await.unwrap() else { panic!() };
        // Nothing else happens while the network still asks.
        assert!(!step.done && step.options == options && fake.asked().len() == 1);
        what["option"] = "spam".into();
        let Reply::Report { step } = ask(&hub, "report", what.clone()).await.unwrap() else { panic!() };
        assert!(step.done && hub.get_chat("demo-1", "c").is_none());
        assert_eq!(fake.asked()[1..], [r#"report c ["m1", "m2", "m3"] Some("spam")"#, "block u true", "leave c false"]);

        // It was reported, and the rest did not work.
        hub.upsert_chat(Chat { caps: Some(list(&caps)), ..chat() });
        *lock(&fake.fails) = Some("block");
        assert_eq!(refused(&hub, "report", json!({"messages": [], "block": true})).await, ONLY_REPORTED);
        assert!(!now(&hub).blocked);
        // Those who cannot be blocked do not keep anybody in the chat.
        let group = || hub.upsert_chat(Chat { kind: ChatKind::Group, caps: Some(list(&caps)), ..chat() });
        for messages in [vec!["m4", "m5"], vec![]] {
            group();
            for (id, sender) in [("m4", "u"), ("m5", "v")] {
                hub.upsert_message(Message { sender: sender.into(), ..message(id, 1, text("x")) }, false);
            }
            let before = fake.asked().len();
            let what = json!({"messages": messages, "block": true, "leave": true});
            assert_eq!(refused(&hub, "report", what).await, ONLY_REPORTED);
            assert!(hub.get_chat("demo-1", "c").is_none());
            let asked = fake.asked().split_off(before + 1);
            assert_eq!(asked, if messages.is_empty() { vec!["leave c false"] } else { vec!["block u true", "block v true", "leave c false"] });
        }
        // And the other way round.
        *lock(&fake.fails) = Some("leave");
        group();
        hub.upsert_message(Message { sender: "u".into(), ..message("m4", 1, text("x")) }, false);
        assert_eq!(refused(&hub, "report", json!({"messages": ["m4"], "block": true, "leave": true})).await, ONLY_REPORTED);
        assert_eq!(fake.asked()[fake.asked().len() - 2..], ["block u true", "leave c false"]);
        *lock(&fake.fails) = Some("report");
        assert_eq!(refused(&hub, "report", json!({"messages": [], "block": true})).await, "not now");
        hub.upsert_chat(Chat { caps: Some(list(&[cap::CHAT_REPORT])), ..chat() });
        assert_eq!(refused(&hub, "report", json!({"messages": ["m1"]})).await, NOT_IN_CHAT);
    }

    #[tokio::test]
    async fn people_are_asked_of_the_network() {
        use serde_json::json;
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-people", &[cap::INFO_PAGE, cap::ADMIN_NAME, cap::ADMIN_REMOVE, cap::ADMIN_ROLES]);
        // Nothing of it without the flags.
        for (kind, rest) in [
            ("list_contacts", json!({"query": null})),
            ("start_chat", json!({"contact": "c"})),
            ("create_group", json!({"name": "g", "members": []})),
        ] {
            assert_eq!(refused(&hub, kind, rest).await, NOT_ON_ACCOUNT);
        }
        let able = Arc::new(Fake::default());
        *lock(&able.features) = Features { contacts: true, new_group: true, details: true, ..Default::default() };
        link(&hub, "demo-2", Protocol::Demo, Some(able.clone()));
        let there = |rest: serde_json::Value| {
            let mut of = json!({"account": "demo-2"});
            of.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            of
        };
        let Reply::Contacts { contacts } = ask(&hub, "list_contacts", there(json!({"query": " an "}))).await.unwrap() else { panic!() };
        assert!(contacts.len() == MOST_CONTACTS && contacts.iter().all(|c| c.account == "demo-2"));
        ask(&hub, "list_contacts", there(json!({"query": " "}))).await.unwrap();
        // A chat its backend did not tell of cannot be opened.
        assert_eq!(refused(&hub, "start_chat", there(json!({"contact": "c"}))).await, NO_CHAT);
        hub.upsert_chat(Chat { account: "demo-2".into(), ..chat() });
        let Reply::Chat { chat, .. } = ask(&hub, "start_chat", there(json!({"contact": "c"}))).await.unwrap() else { panic!() };
        assert_eq!((chat.account.as_str(), chat.name.as_str()), ("demo-2", "Ana"));
        let group = there(json!({"name": " Trip ", "members": ["u"]}));
        let Reply::Chat { chat, .. } = ask(&hub, "create_group", group).await.unwrap() else { panic!() };
        assert_eq!(chat.id, "c");
        assert_eq!(refused(&hub, "create_group", there(json!({"name": " ", "members": []}))).await, BAD_REQUEST);
        let Reply::ChatDetails { details } = ask(&hub, "chat_details", there(json!({}))).await.unwrap() else { panic!() };
        assert_eq!((details.account.as_str(), details.chat.as_str(), details.topic.as_deref()), ("demo-2", "c", Some("a topic")));
        let asked = [r#"contacts Some("an")"#, "contacts None", "start c", "start c", r#"group Trip ["u"]"#, "details c"];
        assert_eq!(able.asked(), asked);

        // A group is changed by whom it lets.
        let mut events = hub.subscribe();
        let change = async |action: serde_json::Value| ask(&hub, "administer", json!({"action": action})).await;
        let Reply::Admin { result } = change(json!({"do": "rename", "name": "New"})).await.unwrap() else { panic!() };
        assert_eq!(result.refused, [("u".to_string(), "why".to_string())]);
        // Those who show who is in it look again.
        assert_eq!(told_chats(&mut events).len(), 1);
        for (action, why) in [
            (json!({"do": "rename", "name": " "}), BAD_REQUEST),
            (json!({"do": "remove", "users": []}), BAD_REQUEST),
            (json!({"do": "add", "users": ["u"]}), NOT_IN_CHAT),
            (json!({"do": "describe", "text": "x"}), NOT_IN_CHAT),
            (json!({"do": "remove", "users": ["u"], "delete_messages": true}), NOT_IN_CHAT),
            (json!({"do": "role", "user": "u", "role": "owner"}), NOT_SERVED),
            (json!({"do": "role", "user": "u", "role": "admin", "tag": "x"}), NOT_SERVED),
        ] {
            assert_eq!(change(action.clone()).await.unwrap_err(), why, "{action}");
        }
        assert_eq!(fake.asked(), ["administer c"]);
    }

    /// What a network was told of the draft of the chat.
    fn drafts(fake: &Fake) -> Vec<String> {
        fake.asked().iter().filter_map(|asked| asked.strip_prefix("draft c ").map(str::to_string)).collect()
    }

    async fn write(hub: &Arc<Hub>, text: Option<&str>) {
        ask(hub, "set_draft", serde_json::json!({"text": text})).await.unwrap();
    }

    #[tokio::test]
    async fn a_draft_survives_a_backend_upsert() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft", &[cap::SEND_TEXT]);
        let mut events = hub.subscribe();
        write(&hub, Some("half a sentence")).await;
        write(&hub, Some("half a sentence")).await;
        assert_eq!(told_chats(&mut events).len(), 1);
        hub.upsert_chat(Chat { caps: Some(list(&[cap::SEND_TEXT])), unread: 1, ..chat() });
        assert_eq!(now(&hub).draft.as_deref(), Some("half a sentence"));
        // Nothing but blanks is nothing.
        write(&hub, Some(" \n")).await;
        assert_eq!(now(&hub).draft, None);
        // One that was sent is over, also when it was changed on the way.
        write(&hub, Some("hello")).await;
        ask(&hub, "send_text", serde_json::json!({"body": "hello there"})).await.unwrap();
        assert_eq!(now(&hub).draft, None);
        tokio::time::sleep(DRAFT_PAUSE * 2).await;
        assert!(drafts(&fake).is_empty());
        assert_eq!(refused(&hub, "set_draft", serde_json::json!({"chat": "nobody", "text": "x"})).await, NO_CHAT);
    }

    #[tokio::test]
    async fn a_draft_is_told_once_after_the_pause() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft-pause", &[cap::CHAT_DRAFT]);
        for text in ["h", "he", "hel"] {
            write(&hub, Some(text)).await;
            tokio::time::sleep(DRAFT_PAUSE / 8).await;
        }
        assert!(drafts(&fake).is_empty() && hub.is_untold("demo-1", "c"));
        until("the network to be told", || !drafts(&fake).is_empty()).await;
        tokio::time::sleep(DRAFT_PAUSE * 2).await;
        assert_eq!(drafts(&fake), [r#"Some("hel")"#]);
        assert!(!hub.is_untold("demo-1", "c"));
        // That nothing is left of it is told at once.
        write(&hub, None).await;
        tokio::time::sleep(DRAFT_PAUSE / 4).await;
        assert_eq!(drafts(&fake).last().unwrap(), "None");
    }

    /// The service has several threads, and whoever tells the network may be
    /// on another one than whoever writes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_draft_that_is_gone_is_not_told_again() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft-threads", &[cap::CHAT_DRAFT]);
        let over = Arc::new(AtomicBool::new(false));
        // The store is busy meanwhile, so that everybody waits for it.
        let writer = std::thread::spawn({
            let (hub, over) = (hub.clone(), over.clone());
            move || {
                for n in 0.. {
                    if over.load(Ordering::Relaxed) {
                        break;
                    }
                    hub.upsert_message(Message { chat: "other".into(), ..message(&format!("n{n}"), n, text("x")) }, false);
                }
            }
        });
        let mut kept = Vec::new();
        for n in 0..200 {
            hub.set_draft("demo-1", "c", Some(format!("text {n}"))).unwrap();
            if n % 2 == 0 {
                // By now somebody waits to tell of it.
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            hub.set_draft("demo-1", "c", None).unwrap();
            until("the network to know", || !hub.is_untold("demo-1", "c")).await;
            kept.extend(drafts(&fake).pop().filter(|told| told != "None"));
        }
        over.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        assert!(kept.is_empty(), "{kept:?}");
    }

    #[tokio::test]
    async fn a_draft_is_told_at_once_when_the_focus_leaves() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft-focus", &[cap::CHAT_DRAFT]);
        hub.set_focus(Some(("demo-1".into(), "c".into())));
        write(&hub, Some("hel")).await;
        hub.set_focus(None);
        tokio::time::sleep(DRAFT_PAUSE / 4).await;
        assert_eq!(drafts(&fake), [r#"Some("hel")"#]);
        // And when the service ends.
        write(&hub, Some("hello")).await;
        hub.tell_drafts_now().await;
        assert_eq!(drafts(&fake).last().unwrap(), r#"Some("hello")"#);
    }

    #[tokio::test]
    async fn a_draft_is_told_at_once_when_sent() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft-sent", &[cap::CHAT_DRAFT, cap::SEND_TEXT]);
        write(&hub, Some("hel")).await;
        ask(&hub, "send_text", serde_json::json!({"body": "hello"})).await.unwrap();
        tokio::time::sleep(DRAFT_PAUSE / 4).await;
        assert_eq!(drafts(&fake), ["None"]);
        tokio::time::sleep(DRAFT_PAUSE * 2).await;
        assert_eq!(drafts(&fake).len(), 1);
    }

    #[tokio::test]
    async fn a_network_draft_does_not_overwrite_what_is_being_typed() {
        let _guard = lock(&ENV);
        let (hub, fake, _dir) = with("chats-draft-theirs", &[cap::CHAT_DRAFT]);
        let theirs = |draft: Option<&str>| {
            hub.upsert_chat(Chat { caps: Some(list(&[cap::CHAT_DRAFT])), draft: draft.map(str::to_string), ..chat() });
            now(&hub).draft
        };
        assert_eq!(theirs(Some("from the phone")).as_deref(), Some("from the phone"));
        // It is wrong until the network knows better.
        *lock(&fake.fails) = Some("draft");
        write(&hub, Some("typed here")).await;
        assert_eq!(theirs(Some("from the phone")).as_deref(), Some("typed here"));
        until("the network to refuse", || drafts(&fake).len() == 1).await;
        tokio::time::sleep(DRAFT_PAUSE).await;
        assert_eq!(theirs(None).as_deref(), Some("typed here"));
        // It is tried again when the account is back.
        *lock(&fake.fails) = None;
        hub.tell_failed_drafts("demo-1");
        until("the network to know", || !hub.is_untold("demo-1", "c")).await;
        assert_eq!(drafts(&fake), [r#"Some("typed here")"#; 2]);
        assert_eq!(theirs(None), None);
    }
}
