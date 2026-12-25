//! What is being downloaded, and from it what a message's media looks like.
//! The daemon keeps the one queue there is; this is its reflection here.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use gtk::glib;
use gtk::prelude::*;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::bubbles;
use crate::client::Client;

/// A message: its account, its chat and its id.
pub type Key = (String, String, String);

pub fn key_of(m: &Message) -> Key {
    (m.account.clone(), m.chat.clone(), m.id.clone())
}

/// What an interface shows of a message's media.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    /// Queued behind others, or waiting for the account or the next try.
    Waiting,
    Downloading { done: u64, total: Option<u64> },
    /// The file is at hand.
    Here,
    /// The server has it no more.
    Gone,
    Failed,
    /// It can be asked for.
    NotHere,
}

impl View {
    /// Whether a tap stops a download instead of asking for one.
    pub fn is_coming(self) -> bool {
        matches!(self, View::Waiting | View::Downloading { .. })
    }

    /// How much has come, when it is known.
    pub fn percent(self) -> Option<u32> {
        match self {
            View::Downloading { done, total } => percent(done, total),
            _ => None,
        }
    }
}

/// `done` of `total` in percent. A server can say less than what comes.
fn percent(done: u64, total: Option<u64>) -> Option<u32> {
    let total = total.filter(|t| *t > 0)?;
    Some((done.min(total) as u128 * 100 / total as u128) as u32)
}

/// What to show, from the transfer of the message if there is one, what the
/// message says and whether the file it names is there. A file that is there is
/// shown also while a better copy of it comes. A download under way says more
/// than the message; an upload says nothing about the file.
pub fn view_of(transfer: Option<&Transfer>, media: &Media, file_exists: bool) -> View {
    if media.path.is_some() && file_exists {
        return View::Here;
    }
    match transfer.filter(|t| !t.upload).map(|t| (t.state, t.done, t.total)) {
        Some((TransferState::Waiting, ..)) => return View::Waiting,
        Some((TransferState::Running, done, total)) => return View::Downloading { done, total },
        _ => {}
    }
    match media.state {
        MediaState::Gone => View::Gone,
        MediaState::Failed => View::Failed,
        // One the user stopped looks like one never asked for.
        MediaState::Remote | MediaState::Declined => View::NotHere,
    }
}

/// Whether a message has a file that is on its way out. One that waits for its
/// turn shows its clock, and what it waits for.
pub fn goes_up(m: &Message) -> bool {
    let sending = |phase| matches!(phase, SendPhase::Queued | SendPhase::Uploading | SendPhase::Sending);
    m.outgoing
        && m.status == Delivery::Pending
        && matches!(m.content, Content::Media(_))
        && m.send.as_ref().is_none_or(|send| sending(send.phase))
}

/// What an interface shows of a file on its way out, and whether a tap may
/// still stop it. `tells` is whether the account says how much has left. Once
/// all of it has, the other side may have it already.
pub fn upload_of(transfer: Option<&Transfer>, tells: bool) -> (View, bool) {
    match transfer.filter(|t| t.upload && tells && t.state == TransferState::Running) {
        Some(Transfer { done, total: Some(total), .. }) if done < total => {
            (View::Downloading { done: *done, total: Some(*total) }, true)
        }
        _ => (View::Waiting, false),
    }
}

type Update = Rc<dyn Fn()>;

struct Listener {
    /// Gone together with the widget the update is for.
    owner: glib::WeakRef<gtk::Widget>,
    update: Update,
}

/// The transfers the daemon has going, by message.
pub struct Transfers {
    client: Client,
    alive: RefCell<HashMap<Key, Transfer>>,
    listeners: RefCell<HashMap<Key, Vec<Listener>>>,
}

/// Whether a transfer is over: the daemon says so once and forgets it.
fn is_over(state: TransferState) -> bool {
    !matches!(state, TransferState::Waiting | TransferState::Running)
}

impl Transfers {
    pub fn new(client: Client) -> Rc<Transfers> {
        Rc::new(Transfers { client, alive: RefCell::new(HashMap::new()), listeners: RefCell::new(HashMap::new()) })
    }

    /// What a message's media looks like right now.
    pub fn view(&self, key: &Key, media: &Media) -> View {
        let exists = media.path.as_deref().is_some_and(|path| std::path::Path::new(path).is_file());
        view_of(self.alive.borrow().get(key), media, exists)
    }

    /// The same of a file on its way out, as `upload_of` has it.
    pub fn upload(&self, key: &Key, tells: bool) -> (View, bool) {
        upload_of(self.alive.borrow().get(key), tells)
    }

    /// Calls `f` with the widget whenever the transfer of a message changes,
    /// for as long as the widget exists.
    pub fn listen<W: IsA<gtk::Widget>>(&self, key: Key, owner: &W, f: impl Fn(&W) + 'static) {
        let mut listeners = self.listeners.borrow_mut();
        listeners.retain(|_, all| {
            all.retain(|l| l.owner.upgrade().is_some());
            !all.is_empty()
        });
        let weak = owner.downgrade();
        let update = Rc::new(move || {
            if let Some(widget) = weak.upgrade() {
                f(&widget);
            }
        });
        listeners.entry(key).or_default().push(Listener { owner: owner.upcast_ref::<gtk::Widget>().downgrade(), update });
    }

    fn tell(&self, key: &Key) {
        // With the list released: a widget may put another one in its place.
        let told: Vec<Update> = self.listeners.borrow().get(key).into_iter().flatten().map(|l| l.update.clone()).collect();
        for update in told {
            update();
        }
    }

    /// Takes over the list of a daemon just connected to. Whatever an
    /// earlier connection told is over.
    pub fn replace(&self, transfers: Vec<Transfer>) {
        let mut changed: Vec<Key> = self.alive.borrow().keys().cloned().collect();
        let fresh: HashMap<Key, Transfer> = transfers
            .into_iter()
            .filter(|t| !is_over(t.state))
            .map(|t| ((t.account.clone(), t.chat.clone(), t.message.clone()), t))
            .collect();
        changed.extend(fresh.keys().filter(|k| !self.alive.borrow().contains_key(*k)).cloned());
        *self.alive.borrow_mut() = fresh;
        for key in changed {
            self.tell(&key);
        }
    }

    /// Takes in what the daemon reported about one transfer.
    pub fn update(&self, transfer: Transfer) {
        let key = (transfer.account.clone(), transfer.chat.clone(), transfer.message.clone());
        if is_over(transfer.state) {
            self.alive.borrow_mut().remove(&key);
        } else {
            self.alive.borrow_mut().insert(key.clone(), transfer);
        }
        self.tell(&key);
    }

    /// The daemon answered that the file of a message is here. That its
    /// download is over is an event, which may come later.
    pub fn arrived(&self, key: &Key) {
        let was = self.alive.borrow_mut().remove(key);
        if was.is_some() {
            self.tell(key);
        }
    }

    /// Stops the download of a message, or its upload.
    pub fn cancel(&self, (account, chat, message): Key) {
        self.client.send(Request::CancelTransfer { account, chat, message });
    }
}

/// Asks for the file of a message because the user wants it now, or says
/// that one that is here is in use: the daemon counts its age from then.
pub fn fetch((account, chat, message): Key) -> Request {
    Request::FetchMedia { account, chat, message, part: MediaPart::Main }
}

/// Asks for the file of a message sent at `ts` and waits until it is here.
/// The message with its file comes as an event, and the daemon sends answers
/// and events in no order: unless `known` says that the message came first,
/// it is taken from the store and returned.
pub async fn bring(client: &Client, key: &Key, ts: Timestamp, known: impl Fn() -> bool) -> Result<Option<Message>> {
    client.request(fetch(key.clone())).await?;
    if known() {
        return Ok(None);
    }
    let (account, chat, id) = key.clone();
    // Messages of one time always share a page, however short it is.
    let page = Request::GetMessages { account, chat, before: Some(ts.saturating_add(1)), limit: 1 };
    let messages = match client.request(page).await? {
        Reply::Messages { messages, .. } => messages,
        _ => Vec::new(),
    };
    let message = messages.into_iter().find(|m| m.id == id && bubbles::has_file(m));
    message.map(Some).ok_or_else(|| anyhow!("Could not download"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{Peer, on_a_loop};

    fn transfer(state: TransferState) -> Transfer {
        Transfer {
            account: "a".into(),
            chat: "c".into(),
            message: "m".into(),
            upload: false,
            state,
            done: 45,
            total: Some(100),
            error: None,
        }
    }

    fn media(path: Option<&str>, state: MediaState) -> Media {
        Media { path: path.map(str::to_string), state, ..Default::default() }
    }

    #[test]
    fn what_is_shown_follows_the_file_then_the_transfer_then_the_message() {
        let remote = media(None, MediaState::Remote);
        // 1: the file is there, whatever its message said before.
        let here = media(Some("/x"), MediaState::Remote);
        assert_eq!(view_of(None, &here, true), View::Here);
        assert_eq!(view_of(None, &media(Some("/x"), MediaState::Failed), true), View::Here);
        // What comes then is a better copy of it.
        assert_eq!(view_of(Some(&transfer(TransferState::Waiting)), &here, true), View::Here);
        assert_eq!(view_of(Some(&transfer(TransferState::Running)), &here, true), View::Here);
        // 2 and 3: a transfer wins over the rest, a path to nothing included.
        for m in [&remote, &here, &media(None, MediaState::Gone), &media(None, MediaState::Failed)] {
            assert_eq!(view_of(Some(&transfer(TransferState::Waiting)), m, false), View::Waiting);
            assert_eq!(view_of(Some(&transfer(TransferState::Running)), m, false), View::Downloading { done: 45, total: Some(100) });
        }
        // 4 and 5.
        assert_eq!(view_of(None, &media(None, MediaState::Gone), false), View::Gone);
        assert_eq!(view_of(None, &media(None, MediaState::Failed), false), View::Failed);
        // 6: never asked for, stopped by the user, or cleaned away.
        assert_eq!(view_of(None, &remote, false), View::NotHere);
        assert_eq!(view_of(None, &media(None, MediaState::Declined), false), View::NotHere);
        assert_eq!(view_of(None, &here, false), View::NotHere);
    }

    #[test]
    fn a_transfer_that_is_over_or_goes_up_says_nothing_about_the_file() {
        let here = media(Some("/x"), MediaState::Remote);
        for state in [TransferState::Done, TransferState::Failed, TransferState::Gone, TransferState::Cancelled] {
            assert_eq!(view_of(Some(&transfer(state)), &here, true), View::Here);
            assert!(is_over(state));
        }
        let up = Transfer { upload: true, ..transfer(TransferState::Running) };
        assert_eq!(view_of(Some(&up), &here, true), View::Here);
    }

    #[test]
    fn an_upload_can_be_stopped_until_all_of_it_has_left() {
        let up = |state, done, total| Transfer { upload: true, done, total, ..transfer(state) };
        let half = up(TransferState::Running, 45, Some(100));
        assert_eq!(upload_of(Some(&half), true), (View::Downloading { done: 45, total: Some(100) }, true));
        // The last byte left: it may have arrived.
        assert_eq!(upload_of(Some(&up(TransferState::Running, 100, Some(100))), true), (View::Waiting, false));
        // Nobody knows how far it is, or the account does not say so.
        assert_eq!(upload_of(Some(&up(TransferState::Running, 45, None)), true), (View::Waiting, false));
        assert_eq!(upload_of(Some(&half), false), (View::Waiting, false));
        assert_eq!(upload_of(Some(&up(TransferState::Waiting, 0, Some(100))), true), (View::Waiting, false));
        assert_eq!(upload_of(None, true), (View::Waiting, false));
        // A download of the same message says nothing about it.
        assert_eq!(upload_of(Some(&transfer(TransferState::Running)), true), (View::Waiting, false));
    }

    #[test]
    fn only_a_file_of_ones_own_that_is_leaving_goes_up() {
        let sent = Message {
            outgoing: true,
            status: Delivery::Pending,
            content: Content::Media(media(Some("/x"), MediaState::Remote)),
            ..Default::default()
        };
        assert!(goes_up(&sent));
        let state = |phase| Some(SendState { phase, ..Default::default() });
        for (phase, goes) in [
            (SendPhase::Queued, true),
            (SendPhase::Uploading, true),
            (SendPhase::Sending, true),
            (SendPhase::Waiting, false),
            (SendPhase::Scheduled, false),
            (SendPhase::Failed, false),
        ] {
            assert_eq!(goes_up(&Message { send: state(phase), ..sent.clone() }), goes, "{phase:?}");
        }
        assert!(!goes_up(&Message { status: Delivery::Sent, ..sent.clone() }));
        assert!(!goes_up(&Message { status: Delivery::Failed, ..sent.clone() }));
        assert!(!goes_up(&Message { content: Content::Text { body: "x".into() }, ..sent.clone() }));
    }

    #[test]
    fn a_file_is_brought_also_when_the_answer_comes_before_the_message() {
        // Any file does.
        let path = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        let told = |id: &str, path: Option<&str>| Message {
            account: "a".into(),
            chat: "c".into(),
            id: id.into(),
            ts: 70,
            content: Content::Media(media(path, MediaState::Remote)),
            ..Default::default()
        };
        let key: Key = ("a".into(), "c".into(), "m".into());
        on_a_loop(async {
            let (client, peer) = Peer::meet(&[]).await;
            let asks = |known: bool| {
                let (client, key) = (client.clone(), key.clone());
                glib::spawn_future_local(async move { bring(&client, &key, 70, move || known).await })
            };
            let fetches = async || {
                let (id, request) = peer.asked().await;
                assert!(matches!(request, Request::FetchMedia { message, .. } if message == "m"));
                id
            };
            let store = async |messages: Vec<Message>| {
                let (id, request) = peer.asked().await;
                assert!(matches!(request, Request::GetMessages { before: Some(71), .. }));
                peer.answer(id, Reply::Messages { messages, more: true });
            };

            // The message came first: there is nothing more to ask for.
            let known = asks(true);
            peer.answer(fetches().await, Reply::Ok);
            assert!(known.await.unwrap().unwrap().is_none());

            // The answer came first.
            let late = asks(false);
            peer.answer(fetches().await, Reply::Ok);
            store(vec![told("other", Some(&path)), told("m", Some(&path))]).await;
            assert_eq!(late.await.unwrap().unwrap(), Some(told("m", Some(&path))));

            // Deleted since, and refused.
            let lost = asks(false);
            peer.answer(fetches().await, Reply::Ok);
            store(vec![told("other", Some(&path)), told("m", None)]).await;
            assert_eq!(lost.await.unwrap().unwrap_err().to_string(), "Could not download");
            let refused = asks(false);
            peer.answer(fetches().await, Reply::Error { message: "Cancelled".into() });
            assert_eq!(refused.await.unwrap().unwrap_err().to_string(), "Cancelled");
        });
    }

    #[test]
    fn percent_is_clamped() {
        assert_eq!(percent(0, Some(200)), Some(0));
        assert_eq!(percent(90, Some(200)), Some(45));
        assert_eq!(percent(300, Some(200)), Some(100));
        assert_eq!(percent(u64::MAX, Some(u64::MAX)), Some(100));
        assert_eq!(percent(5, Some(0)), None);
        assert_eq!(percent(5, None), None);
        assert_eq!(View::Downloading { done: 1, total: Some(4) }.percent(), Some(25));
        assert_eq!(View::Waiting.percent(), None);
    }
}
