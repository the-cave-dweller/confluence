//! What the devices of an account keep in common: pins, archived chats,
//! favourite stickers and the like. The server holds it in a few collections.
//! A change can only be made on top of all the changes before it, so none
//! leaves until the first sync of its collection is through, and they leave
//! one at a time.

use std::collections::HashSet;
use std::future::Future;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Error, Result};
use confluence_core::backend::RetryAfter;
use confluence_core::model::{ChatKind, Content, Timestamp};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use whatsapp_rust::prelude::*;
use whatsapp_rust::schemas::Collection;
use whatsapp_rust::{AppStateError, AppStateResyncMode, SyncActionMessageRange, WAPatchName, message_range};

use crate::jid::Target;
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::{APP_STATE, Dated, Entry, SideStore};
use crate::{errors, jid, texts};

/// How long a change waits for the first sync before it is given back.
const PATIENCE: Duration = Duration::from_secs(20);
/// When to try again after that.
const LOADING: Duration = Duration::from_secs(60);
/// An account that had its first sync on an earlier connection only catches
/// up with what changed since, which is said nowhere.
const CATCH_UP: Duration = Duration::from_secs(60);
/// So long connected without a word, a new account has nothing to sync.
const NOTHING_TO_SYNC: u32 = 10;

const RETRY_MAX: Duration = Duration::from_secs(3600);
/// Asking for a whole collection again more often than this is not what a
/// client of WhatsApp does.
const SNAPSHOT_EVERY: Duration = Duration::from_secs(24 * 3600);

/// Most messages named in a range.
const RANGE: u32 = 100;

const ALL: [WAPatchName; 5] = [
    WAPatchName::CriticalBlock,
    WAPatchName::CriticalUnblockLow,
    WAPatchName::Regular,
    WAPatchName::RegularHigh,
    WAPatchName::RegularLow,
];

fn name(collection: Collection) -> WAPatchName {
    WAPatchName::from_str(collection.as_str()).unwrap_or(WAPatchName::Unknown)
}

/// The collections whose first full sync is through.
#[derive(Default)]
struct Ready(watch::Sender<HashSet<WAPatchName>>);

impl Ready {
    fn add(&self, names: &[WAPatchName]) {
        self.0.send_if_modified(|ready| {
            let before = ready.len();
            ready.extend(names);
            ready.len() > before
        });
    }

    fn has(&self, name: WAPatchName) -> bool {
        self.0.borrow().contains(&name)
    }

    async fn wait_for(&self, name: WAPatchName, patience: Duration) -> Result<()> {
        let mut ready = self.0.subscribe();
        let answer = tokio::time::timeout(patience, ready.wait_for(|ready| ready.contains(&name))).await;
        match answer {
            Ok(Ok(_)) => Ok(()),
            _ => Err(Error::from(RetryAfter(LOADING)).context(texts::STILL_LOADING)),
        }
    }
}

#[derive(Default)]
pub struct AccountSettings {
    ready: Ready,
    /// Held while a change goes out.
    turn: tokio::sync::Mutex<()>,
    /// Collections being mended.
    mending: Mutex<HashSet<WAPatchName>>,
    /// Counts the time since the connection came up.
    clock: Mutex<Option<JoinHandle<()>>>,
    /// Linked, and not connected since.
    new: AtomicBool,
}

/// The collection an event belongs to, when it is part of a first full sync.
fn synced(event: &Event) -> Option<Collection> {
    use whatsapp_rust::schemas as s;
    let (schema, full) = match event {
        Event::PinUpdate(u) => (&s::PIN, u.from_full_sync),
        Event::MuteUpdate(u) => (&s::MUTE, u.from_full_sync),
        Event::ArchiveUpdate(u) => (&s::ARCHIVE, u.from_full_sync),
        Event::StarUpdate(u) => (&s::STAR, u.from_full_sync),
        Event::MarkChatAsReadUpdate(u) => (&s::MARK_CHAT_AS_READ, u.from_full_sync),
        Event::LockChatUpdate(u) => (&s::LOCK_CHAT, u.from_full_sync),
        Event::DeleteChatUpdate(u) => (&s::DELETE_CHAT, u.from_full_sync),
        Event::ClearChatUpdate(u) => (&s::CLEAR_CHAT, u.from_full_sync),
        Event::DeleteMessageForMeUpdate(u) => (&s::DELETE_MESSAGE_FOR_ME, u.from_full_sync),
        Event::UserStatusMuteUpdate(u) => (&s::USER_STATUS_MUTE, u.from_full_sync),
        Event::ContactUpdate(u) => (&s::CONTACT, u.from_full_sync),
        Event::FavoriteStickerUpdate(u) => (&s::FAVORITE_STICKER, u.from_full_sync),
        Event::RemoveRecentStickerUpdate(u) => (&s::REMOVE_RECENT_STICKER, u.from_full_sync),
        Event::LabelEditUpdate(u) => (&s::LABEL_EDIT, u.from_full_sync),
        Event::QuickReplyUpdate(u) => (&s::QUICK_REPLY, u.from_full_sync),
        _ => return None,
    };
    full.then_some(schema.collection)
}

impl AccountSettings {
    /// Whether a change of this collection would leave right away.
    pub fn is_ready(&self, collection: Collection) -> bool {
        self.ready.has(name(collection))
    }

    /// Looks at everything the client tells, for the first sync and for what
    /// went wrong with it.
    pub fn saw(&self, shared: &Arc<Shared>, event: &Event) {
        if let Some(collection) = synced(event)
            && !self.is_ready(collection)
        {
            self.ready.add(&[name(collection)]);
            check("saving the state of the sync", shared.store.set_done(APP_STATE));
        }
        if let Event::AppStateSyncFailed(failed) = event {
            log::warn!(
                "[whatsapp] {}: settings not synced, refused: {:?}, to try again: {:?}",
                shared.account, failed.fatal, failed.retryable
            );
            self.mend(shared, &failed.retryable, false);
            self.mend(shared, &failed.fatal, true);
        }
    }

    /// The account was linked anew: what it had before says nothing.
    pub fn linked(&self, store: &SideStore) {
        check("saving the state of the sync", store.undo(APP_STATE));
        self.ready.0.send_modify(HashSet::clear);
        self.new.store(true, Ordering::Relaxed);
    }

    /// Whether the connection that came up now only has to catch up. On the
    /// first one of a new account the mark says nothing: the contacts come
    /// before the connection is announced, and set it.
    fn only_catches_up(&self, store: &SideStore) -> bool {
        !self.new.swap(false, Ordering::Relaxed) && check("reading the state of the sync", store.is_done(APP_STATE))
    }

    /// Starts counting for the collections that will not say a word.
    pub fn connected(&self, shared: &Arc<Shared>) {
        let known = self.only_catches_up(&shared.store);
        let weak = Arc::downgrade(shared);
        let clock = shared.runtime.spawn(async move {
            for minutes in 1.. {
                tokio::time::sleep(CATCH_UP).await;
                let Some(shared) = weak.upgrade() else { return };
                if shared.online().is_err() {
                    // The next connection counts from the start.
                    return;
                }
                if shared.settings.count(&shared.store, known, minutes) {
                    return;
                }
            }
        });
        if let Some(before) = lock(&self.clock).replace(clock) {
            before.abort();
        }
    }

    /// So many minutes have passed since the connection came up, of an account
    /// `known` before it. Returns whether there is nothing left to wait for.
    fn count(&self, store: &SideStore, known: bool, minutes: u32) -> bool {
        if minutes >= NOTHING_TO_SYNC {
            check("saving the state of the sync", store.set_done(APP_STATE));
        } else if !known {
            // What one collection said is no word about the others.
            return false;
        }
        self.ready.add(&ALL);
        true
    }

    /// As for an account whose settings came on an earlier connection.
    #[cfg(test)]
    pub fn linked_long_ago(&self, store: &SideStore) {
        store.set_done(APP_STATE).unwrap();
        assert!(self.count(store, self.only_catches_up(store), 1));
    }

    /// Asks again for collections that did not sync, each in its own time.
    fn mend(&self, shared: &Arc<Shared>, names: &[String], refused: bool) {
        for name in names.iter().filter_map(|n| WAPatchName::from_str(n).ok()).filter(|n| *n != WAPatchName::Unknown) {
            if lock(&self.mending).insert(name) {
                let weak = Arc::downgrade(shared);
                shared.runtime.spawn(async move {
                    mend(&weak, name, refused).await;
                    if let Some(shared) = weak.upgrade() {
                        lock(&shared.settings.mending).remove(&name);
                    }
                });
            }
        }
    }
}

/// Wait before the next try of a collection: a second, doubling to an hour.
fn retry_wait(tries: u32) -> Duration {
    Duration::from_secs(1 << tries.min(16)).min(RETRY_MAX)
}

/// Wait before a collection may be asked for as a whole.
fn snapshot_wait(last: Option<Timestamp>, now: Timestamp) -> Duration {
    let since = |last: Timestamp| Duration::from_millis(now.saturating_sub(last).max(0).unsigned_abs());
    last.map_or(Duration::ZERO, |last| SNAPSHOT_EVERY.saturating_sub(since(last)))
}

/// Works on one collection until it synced or the connection is gone; the next
/// connection syncs by itself and says so if it fails again.
async fn mend(shared: &Weak<Shared>, name: WAPatchName, refused: bool) {
    let online = || shared.upgrade().and_then(|s| s.online().ok().map(|client| (s, client)));
    if !refused {
        for tries in 0.. {
            tokio::time::sleep(retry_wait(tries)).await;
            let Some((_, client)) = online() else { return };
            // Never under a timeout: cut short it would leave a half applied state.
            match client.resync_app_state([name], AppStateResyncMode::Incremental).await {
                Ok(report) if report.synced.contains(&name) => return,
                Ok(report) if report.fatal.contains(&name) => break,
                Ok(_) => {}
                Err(e) => log::warn!("[whatsapp] the settings {name:?} did not come: {e}"),
            }
        }
    }
    let what = format!("snapshot of {}", name.as_str());
    let Some(last) = shared.upgrade().map(|s| check("reading a time", s.store.last_time(&what))) else { return };
    tokio::time::sleep(snapshot_wait(last, now_ms())).await;
    let Some((shared, client)) = online() else { return };
    check("saving a time", shared.store.set_last_time(&what, now_ms()));
    match client.resync_app_state([name], AppStateResyncMode::Snapshot).await {
        Ok(report) if report.synced.contains(&name) => return,
        Ok(_) => log::warn!("[whatsapp] the settings {name:?} were refused, asking the phone for them"),
        Err(e) => log::warn!("[whatsapp] the settings {name:?} did not come, asking the phone for them: {e}"),
    }
    if let Err(e) = client.request_syncd_snapshot_recovery(name.as_str()).await {
        log::warn!("[whatsapp] the phone was not asked for the settings {name:?}: {e}");
    }
}

/// Makes a change on the account. `apply` does here what the other devices do
/// when they hear of it: nobody tells the device that made it.
pub async fn write<T, F>(
    shared: &Shared,
    collection: Collection,
    call: impl FnOnce(Arc<Client>) -> F,
    apply: impl FnOnce(T),
) -> Result<()>
where
    F: Future<Output = Result<T, AppStateError>>,
{
    write_raw(shared, collection, call, apply).await.map_err(|e| match e.downcast::<AppStateError>() {
        Ok(e) => errors::refused(e),
        Err(e) => e,
    })
}

/// The same with the library's error as it is, for what runs in the background
/// and has to know what the server said.
pub async fn write_raw<T, F>(
    shared: &Shared,
    collection: Collection,
    call: impl FnOnce(Arc<Client>) -> F,
    apply: impl FnOnce(T),
) -> Result<()>
where
    F: Future<Output = Result<T, AppStateError>>,
{
    shared.online()?;
    shared.settings.ready.wait_for(name(collection), PATIENCE).await?;
    let _turn = shared.settings.turn.lock().await;
    let answer = call(shared.online()?).await?;
    apply(answer);
    Ok(())
}

/// What tells the phone which messages of a chat were known here when it was
/// archived, read or emptied. `None` for a chat without any. The keys are the
/// ones of the wire: the phone compares them letter by letter. Channels have
/// other ids and go without.
pub fn range(shared: &Shared, chat: &str) -> Result<Option<SyncActionMessageRange>> {
    if jid::kind(chat) == ChatKind::Channel {
        return Ok(None);
    }
    let store = &shared.store;
    // Version 0.1.0 filed the service lines of the history like messages. The
    // service knows which they are.
    let is_line = |e: &&Entry| {
        let known = || shared.host.get_message(&shared.account, chat, &e.id);
        e.kind.is_none() && known().is_some_and(|m| matches!(m.content, Content::Notice { .. }))
    };
    let newest = loop {
        let newest = store.newest(chat, RANGE)?;
        let mut lines = newest.iter().filter(is_line).peekable();
        if lines.peek().is_none() {
            break newest;
        }
        for line in lines {
            store.found_line(chat, &line.id)?;
            store.saw_change(chat, Dated::ServiceLine, line.ts)?;
        }
    };
    // What could not be read here is in the chat all the same.
    let unreadable = store.unreadable(chat)?;
    let known = newest.iter().chain(&unreadable);
    // In seconds, like everything the phone compares it with.
    let Some(last) = known.clone().map(|e| e.ts / 1000).max() else { return Ok(None) };
    let targets = known.filter(|e| e.ts / 1000 == last).take(RANGE as usize);
    let targets = targets.map(Target::of).collect::<Result<Vec<_>>>()?;
    let keys = targets.iter().map(|t| Ok((t.listed()?, last))).collect::<Result<Vec<_>>>()?;
    let line = store.chat(chat)?.last_system_ts.map(|ts| ts / 1000).filter(|ts| *ts > last);
    Ok(Some(message_range(last, line, keys)))
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::schemas;
    use whatsapp_rust::test_support::CallFixture;
    use whatsapp_rust::types::events::{AppStateSyncFailed, ContactUpdate, PinUpdate};

    use super::*;
    use crate::tests::bench_in;

    const ANA: &str = "34600111222@s.whatsapp.net";
    const ANA_LID: &str = "99887766@lid";
    const GROUP: &str = "120363000000000001@g.us";

    fn pin(full: bool) -> Event {
        let mut action = wa::sync_action_value::PinAction::default();
        action.pinned = Some(true);
        let update = PinUpdate::builder()
            .jid(ANA.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap())
            .action(Box::new(action))
            .from_full_sync(full);
        Event::PinUpdate(update.build())
    }

    fn entry(chat: &str, wire: &str, id: &str, sender: &str, from_me: bool, ts: i64) -> Entry {
        Entry {
            chat: chat.into(),
            id: id.into(),
            wire_chat: wire.into(),
            sender: sender.into(),
            from_me,
            ts,
            ..Entry::default()
        }
    }

    #[tokio::test]
    async fn writes_wait_for_the_first_sync() {
        let b = bench_in("");
        let settings = &b.shared.settings;
        let late = settings.ready.wait_for(WAPatchName::RegularLow, Duration::from_millis(20)).await.unwrap_err();
        assert_eq!(late.downcast_ref::<RetryAfter>(), Some(&RetryAfter(Duration::from_secs(60))));
        assert_eq!(late.to_string(), "WhatsApp is still loading the account; try again in a moment");

        // Something that changes now says nothing about the first sync.
        b.shared.on_event(&pin(false));
        assert!(!settings.is_ready(schemas::PIN.collection));
        // One that waits goes on as soon as the sync brings something.
        let waiting = settings.ready.wait_for(WAPatchName::RegularLow, Duration::from_secs(5));
        let (waited, ()) = tokio::join!(waiting, async { b.shared.on_event(&pin(true)) });
        waited.unwrap();
        assert!(settings.is_ready(schemas::FAVORITE_STICKER.collection));
        // The others have theirs still to come.
        assert!(!settings.is_ready(schemas::MUTE.collection));
        assert!(b.shared.store.is_done(APP_STATE).unwrap());

        // Linked anew, it begins again.
        settings.linked(&b.shared.store);
        assert!(!settings.is_ready(schemas::PIN.collection) && !b.shared.store.is_done(APP_STATE).unwrap());
    }

    #[tokio::test]
    async fn an_account_known_before_needs_no_first_sync() {
        let b = bench_in("");
        let settings = &b.shared.settings;
        let store = &b.shared.store;
        // A new one waits longer, in case the sync is only slow. Its contacts
        // come before the connection is announced.
        settings.linked(store);
        let contact = ContactUpdate::builder()
            .jid(ANA.parse().unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(1_700_000_000).unwrap())
            .action(Box::default())
            .from_full_sync(true);
        b.shared.on_event(&Event::ContactUpdate(contact.build()));
        let known = settings.only_catches_up(store);
        assert!(!known && settings.is_ready(schemas::CONTACT.collection));
        assert!(!settings.count(store, known, 1));
        // What one collection says is not the word of the others.
        b.shared.on_event(&pin(true));
        assert!(!settings.count(store, known, 9));
        assert!(settings.is_ready(schemas::PIN.collection) && !settings.is_ready(schemas::MUTE.collection));
        assert!(settings.count(store, known, 10) && settings.is_ready(schemas::MUTE.collection));

        // From the next connection on it only catches up.
        assert!(settings.only_catches_up(store));
        let b = bench_in("");
        assert!(!b.shared.settings.only_catches_up(&b.shared.store));
        b.shared.store.set_done(APP_STATE).unwrap();
        assert!(b.shared.settings.count(&b.shared.store, b.shared.settings.only_catches_up(&b.shared.store), 1));
        assert!(b.shared.settings.is_ready(schemas::PIN.collection));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_change_is_made_here_only_when_the_server_took_it() {
        let b = bench_in("");
        let fixture = CallFixture::new().await.unwrap();
        let done = Mutex::new(Vec::new());
        let change = async |answer: Result<u32, AppStateError>| {
            write(&b.shared, schemas::PIN.collection, |_| async { answer }, |n| lock(&done).push(n)).await
        };
        // Without a connection nothing waits.
        assert_eq!(change(Ok(1)).await.unwrap_err().to_string(), texts::NO_CLIENT);
        b.shared.set_client(Some(fixture.client().clone()));
        b.shared.settings.ready.add(&ALL);
        change(Ok(2)).await.unwrap();
        assert!(change(Err(AppStateError::InvalidRequest("no".into()))).await.is_err());
        assert_eq!(*lock(&done), [2]);
        fixture.shutdown().await.unwrap();
    }

    #[test]
    fn failed_collections_are_repaired_with_growing_waits() {
        let waits: Vec<u64> = (0..14).map(|n| retry_wait(n).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 3600, 3600]);
        assert_eq!(retry_wait(u32::MAX), RETRY_MAX);
        // The whole of it once a day, also after starting again.
        let (now, hour) = (1_700_000_000_000, 3_600_000);
        assert_eq!(snapshot_wait(None, now), Duration::ZERO);
        assert_eq!(snapshot_wait(Some(now - hour), now), Duration::from_secs(23 * 3600));
        assert_eq!(snapshot_wait(Some(now - 25 * hour), now), Duration::ZERO);
        // A clock set back does not make it wait longer than that.
        assert_eq!(snapshot_wait(Some(now + 99 * hour), now), SNAPSHOT_EVERY);
    }

    #[tokio::test]
    async fn a_collection_is_mended_by_one_at_a_time() {
        let b = bench_in("");
        let failed = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            let failed = AppStateSyncFailed::builder().fatal(vec![]).retryable(names).skipped(vec![]).connected(true);
            b.shared.on_event(&Event::AppStateSyncFailed(failed.build()));
        };
        failed(&["regular_low", "something new"]);
        failed(&["regular_low", "regular"]);
        let mending = lock(&b.shared.settings.mending).clone();
        assert_eq!(mending, HashSet::from([WAPatchName::RegularLow, WAPatchName::Regular]));
    }

    #[tokio::test]
    async fn range_is_in_seconds() {
        let b = bench_in("");
        let store = &b.shared.store;
        store
            .add(&[
                entry(ANA, ANA_LID, "A1", ANA_LID, false, 1_700_000_100_000),
                entry(ANA, ANA_LID, "A2", ANA_LID, false, 1_700_000_200_000),
                entry(ANA, ANA_LID, "A3", "34999@s.whatsapp.net", true, 1_700_000_200_999),
            ])
            .unwrap();
        let r = range(&b.shared, ANA).unwrap().unwrap();
        assert_eq!((r.last_message_timestamp, r.last_system_message_timestamp), (Some(1_700_000_200), None));
        let keys: Vec<_> = r
            .messages
            .iter()
            .map(|m| {
                let key = m.key.as_option().unwrap();
                (key.id.clone().unwrap(), key.remote_jid.clone().unwrap(), key.from_me, m.timestamp)
            })
            .collect();
        // Both of that second, under the address they came with.
        let key = |id: &str, from_me| (id.to_string(), ANA_LID.to_string(), Some(from_me), Some(1_700_000_200));
        assert_eq!(keys, [key("A3", true), key("A2", false)]);

        // A service line counts only when it is the last thing in the chat.
        store.saw_change(ANA, Dated::ServiceLine, 1_700_000_150_000).unwrap();
        assert_eq!(range(&b.shared, ANA).unwrap().unwrap().last_system_message_timestamp, None);
        store.saw_change(ANA, Dated::ServiceLine, 1_700_000_300_000).unwrap();
        assert_eq!(range(&b.shared, ANA).unwrap().unwrap().last_system_message_timestamp, Some(1_700_000_300));
    }

    #[tokio::test]
    async fn range_names_the_participant_in_groups() {
        let b = bench_in("");
        let ts = 1_700_000_100_000;
        let many: Vec<Entry> = (0..150).map(|n| entry(GROUP, GROUP, &format!("G{n}"), ANA_LID, false, ts)).collect();
        b.shared.store.add(&many).unwrap();
        b.shared.store.add(&[entry(GROUP, GROUP, "M", "34999@s.whatsapp.net", true, ts + 1)]).unwrap();
        let r = range(&b.shared, GROUP).unwrap().unwrap();
        assert_eq!(r.messages.len(), 100);
        let person = |at: usize| r.messages[at].key.as_option().unwrap().participant.clone();
        assert_eq!((person(0), person(1)), (None, Some(ANA_LID.to_string())));
    }

    #[tokio::test]
    async fn an_empty_chat_has_no_range() {
        let b = bench_in("");
        assert!(range(&b.shared, ANA).unwrap().is_none());
        // What could not be read is in it, under the address it came with.
        let waits = entry(ANA, ANA_LID, "U1", ANA_LID, false, 1_700_000_100_000);
        b.shared.store.put_line(&waits).unwrap();
        let r = range(&b.shared, ANA).unwrap().unwrap();
        let key = r.messages[0].key.as_option().unwrap();
        assert_eq!((r.last_message_timestamp, r.messages.len()), (Some(1_700_000_100), 1));
        assert_eq!((key.id.as_deref(), key.remote_jid.as_deref()), (Some("U1"), Some(ANA_LID)));
        // A chat with nothing but service lines is empty too.
        let line = Entry { kind: Some("notice".into()), ..entry(GROUP, GROUP, "N1", GROUP, false, 1_700_000_100_000) };
        b.shared.store.add(&[line]).unwrap();
        assert!(range(&b.shared, GROUP).unwrap().is_none());
    }
}
