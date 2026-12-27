//! An account that is linked again. Linking always makes a new account, as
//! whose it is shows only once it is linked. When that is one that was here
//! already and had lost its session, the two are one: the old account goes
//! on, with its id, its history, its files and its switches, and takes the
//! session and whatever the new one brought.
use super::*;
use std::path::Path;

/// Moves the files of a folder into another, over those of the same name.
fn move_files(from: &Path, into: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else { return };
    if let Err(e) = std::fs::create_dir_all(into) {
        log::warn!("[hub] making {}: {e}", into.display());
        return;
    }
    for entry in entries.flatten() {
        let target = into.join(entry.file_name());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            move_files(&entry.path(), &target);
        } else if let Err(e) = std::fs::rename(entry.path(), &target) {
            log::warn!("[hub] moving {}: {e}", entry.path().display());
        }
    }
}

/// A folder as the rows of the store name it.
fn named(dir: &Path) -> String {
    format!("{}/", dir.to_string_lossy())
}

impl Hub {
    /// An account that needs to be linked again and one that is online as the
    /// same person, on the same network: the one that goes on, and the one
    /// that was linked in its place.
    fn twins(&self) -> Option<(String, String)> {
        let accounts = lock(&self.accounts);
        // Until its network says whose it is, an account is called by its id.
        let known = |e: &&Entry| !e.provisional && !e.account.label.is_empty() && e.account.label != e.account.id;
        accounts.iter().filter(known).filter(|e| e.account.state == AccountState::NeedsLogin).find_map(|old| {
            let same = |new: &&Entry| {
                new.account.id != old.account.id
                    && new.account.protocol == old.account.protocol
                    && new.account.label == old.account.label
                    && new.account.state == AccountState::Online
            };
            accounts.iter().filter(known).find(same).map(|new| (old.account.id.clone(), new.account.id.clone()))
        })
    }

    /// After an account came online, lost its session or said whose it is.
    pub(super) fn look_for_twins(&self) {
        if self.twins().is_some()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(self.arc().join_twins());
        }
    }

    /// Makes one account of two. Nothing of either is connected meanwhile.
    pub(super) async fn join_twins(self: Arc<Hub>) {
        // One at a time, and not while the connection of WhatsApp changes.
        let _turn = self.mode_turn.lock().await;
        let Some((old, new)) = self.twins() else { return };
        // Not in the middle of a call: the next time one of them says how it is.
        if lock(&self.calls).values().any(|call| call.account == new) {
            return;
        }
        let _pending = self.is_pending();
        let links: Vec<(String, Arc<Link>)> = lock(&self.accounts)
            .iter_mut()
            .filter(|e| e.account.id == old || e.account.id == new)
            .map(|e| {
                e.let_go();
                (e.account.id.clone(), e.link.clone())
            })
            .collect();
        let link_of = |id: &str| links.iter().find(|(of, _)| of == id).map(|(_, link)| link.clone());
        let (Some(old_link), Some(new_link)) = (link_of(&old), link_of(&new)) else { return };
        let turns = (old_link.turn.lock().await, new_link.turn.lock().await);
        for (id, link) in &links {
            link.parting.store(true, Ordering::Relaxed);
            let left = std::mem::take(&mut *lock(&link.left));
            for backend in left {
                let _ = tokio::time::timeout(GOODBYE, backend.disconnect()).await;
            }
            self.end_calls_of(id);
            link.parting.store(false, Ordering::Relaxed);
        }
        self.drop_transfers_of_account(&new).await;

        // The session first: without it nothing else is done.
        let sessions = paths::data_dir().join("accounts");
        let (dead, live, aside) = (sessions.join(&old), sessions.join(&new), sessions.join(format!("{old}.replaced")));
        let moved = live.is_dir();
        let put_back = || {
            if moved {
                let _ = std::fs::rename(&dead, &live);
                let _ = std::fs::rename(&aside, &dead);
            }
        };
        if moved {
            let _ = std::fs::remove_dir_all(&aside);
            let swapped = (if dead.exists() { std::fs::rename(&dead, &aside) } else { Ok(()) })
                .and_then(|()| std::fs::rename(&live, &dead).inspect_err(|_| drop(std::fs::rename(&aside, &dead))));
            if let Err(e) = swapped {
                log::error!("[hub] {old} could not take the session of {new}: {e}");
                drop(turns);
                tokio::spawn(self.clone().settle(new, new_link));
                return;
            }
        }
        let files = paths::cache_dir().join("media");
        let joined = lock(&self.store).join_account(&new, &old, (&named(&files.join(&new)), &named(&files.join(&old))));
        if let Err(e) = joined {
            log::error!("[hub] joining {new} to {old}: {e:#}");
            put_back();
            drop(turns);
            tokio::spawn(self.clone().settle(new, new_link));
            return;
        }
        let _ = std::fs::remove_dir_all(&aside);
        move_files(&files.join(&new), &files.join(&old));
        self.hand_stickers_over(&new, &old);

        let protocol = {
            let mut accounts = lock(&self.accounts);
            let gone = accounts.iter().position(|e| e.account.id == new).map(|at| accounts.remove(at));
            gone.map(|e| e.account.protocol)
        };
        self.forget_switches(&new).await;
        if let Some(protocol) = protocol {
            self.forget_packs_of(&new, protocol);
        }
        self.drop_account_data(&new);
        {
            let mut focus = lock(&self.focus);
            if focus.as_ref().is_some_and(|(account, _)| *account == new) {
                *focus = None;
            }
        }
        log::info!("[hub] {new} was linked in place of {old}, which goes on with both histories");
        self.emit(Event::AccountRemoved { account: new });
        for chat in lock(&self.store).chats(Some(&old)).unwrap_or_default() {
            self.emit(Event::Chat { chat });
        }
        self.set_state(&old, AccountState::Connecting);
        self.sync_kick.notify_one();
        drop(turns);
        tokio::spawn(self.clone().settle(old, old_link));
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;
    use crate::hub::tests::{Fake, fresh, hub, link, text, told};
    use crate::stickers::tests::ENV;

    fn named_as(hub: &Hub, id: &str, label: &str) {
        lock(&hub.accounts).iter_mut().find(|e| e.account.id == id).unwrap().account.label = label.into();
    }

    fn said(account: &str, chat: &str, id: &str) -> Message {
        Message { account: account.into(), chat: chat.into(), ..fresh(id, text(id)) }
    }

    fn ids(hub: &Hub) -> Vec<String> {
        lock(&hub.accounts).iter().map(|e| e.account.id.clone()).collect()
    }

    #[tokio::test]
    async fn an_account_linked_again_goes_on_as_the_one_it_was() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("twins");
        let (dead, live) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
        link(&hub, "telegram-1", Protocol::Telegram, Some(dead.clone()));
        link(&hub, "telegram-2", Protocol::Telegram, Some(live.clone()));
        link(&hub, "telegram-3", Protocol::Telegram, None);
        for (id, label) in [("telegram-1", "+1"), ("telegram-2", "+1"), ("telegram-3", "+2")] {
            named_as(&hub, id, label);
            lock(&hub.store).save_account(&hub.account(id).unwrap()).unwrap();
        }
        for (account, chat) in [("telegram-1", "both"), ("telegram-1", "old"), ("telegram-2", "both"), ("telegram-2", "new")] {
            hub.upsert_chat(Chat { account: account.into(), id: chat.into(), ..Default::default() });
        }
        let files = paths::cache_dir().join("media");
        let file = |account: &str, name: &str| files.join(account).join(name).to_string_lossy().into_owned();
        let with_file = |m: Message, path: String| match m.content {
            Content::Text { .. } => Message { content: Content::Media(Media { path: Some(path), ..Default::default() }), ..m },
            _ => m,
        };
        for (account, name) in [("telegram-1", "kept.jpg"), ("telegram-2", "new.jpg")] {
            std::fs::create_dir_all(files.join(account)).unwrap();
            std::fs::write(files.join(account).join(name), b"x").unwrap();
        }
        for m in [
            with_file(said("telegram-1", "both", "kept"), file("telegram-1", "kept.jpg")),
            said("telegram-1", "old", "only-old"),
            said("telegram-2", "both", "kept"),
            with_file(said("telegram-2", "new", "only-new"), file("telegram-2", "new.jpg")),
        ] {
            hub.upsert_message(m, false);
        }
        let sessions = paths::data_dir().join("accounts");
        for (id, session) in [("telegram-1", "dead"), ("telegram-2", "live")] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            std::fs::write(sessions.join(id).join("session"), session).unwrap();
        }

        // Nothing while both work, nor for another person.
        hub.clone().join_twins().await;
        assert_eq!(ids(&hub), ["telegram-1", "telegram-2", "telegram-3"]);
        let mut events = hub.subscribe();
        crate::hub::tests::set_state(&hub, "telegram-1", AccountState::NeedsLogin);
        crate::hub::tests::set_state(&hub, "telegram-3", AccountState::NeedsLogin);
        hub.clone().join_twins().await;

        assert_eq!(ids(&hub), ["telegram-1", "telegram-3"]);
        assert_eq!(dead.asked(), ["disconnect"]);
        assert_eq!(live.asked(), ["disconnect"]);
        let removed = told(&mut events, |e| match e {
            Event::AccountRemoved { account } => Some(account),
            _ => None,
        });
        assert_eq!(removed, ["telegram-2"]);
        let store = lock(&hub.store);
        assert_eq!(store.accounts().unwrap().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["telegram-1", "telegram-3"]);
        let mut chats: Vec<String> = store.chats(None).unwrap().into_iter().map(|c| format!("{}/{}", c.account, c.id)).collect();
        chats.sort();
        assert_eq!(chats, ["telegram-1/both", "telegram-1/new", "telegram-1/old"]);
        drop(store);
        // The file the old account had fetched stays with its message.
        let kept = hub.get_message("telegram-1", "both", "kept").unwrap();
        assert!(matches!(&kept.content, Content::Media(Media { path: Some(path), .. }) if *path == file("telegram-1", "kept.jpg")));
        assert!(hub.get_message("telegram-1", "old", "only-old").is_some());
        // What only the new one had is the old one's now, where its file is.
        let brought = hub.get_message("telegram-1", "new", "only-new").unwrap();
        assert_eq!(brought.account, "telegram-1");
        assert!(matches!(&brought.content, Content::Media(Media { path: Some(path), .. }) if *path == file("telegram-1", "new.jpg")));
        assert!(files.join("telegram-1").join("new.jpg").is_file() && !files.join("telegram-2").exists());
        assert!(hub.get_message("telegram-2", "new", "only-new").is_none());
        // And the session that works.
        assert_eq!(std::fs::read_to_string(sessions.join("telegram-1").join("session")).unwrap(), "live");
        assert!(!sessions.join("telegram-2").exists() && !sessions.join("telegram-1.replaced").exists());
    }
}
