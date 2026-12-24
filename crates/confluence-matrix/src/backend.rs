//! The account's session and the operations the daemon asks for.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use matrix_sdk::attachment::AttachmentConfig;
use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::encryption::recovery::{RecoveryError, RecoveryState};
use matrix_sdk::encryption::secret_storage::SecretStorageError;
use matrix_sdk::media::MediaFormat;
use matrix_sdk::notification_settings::NotificationSettings;
use matrix_sdk::room::Receipts;
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::ruma::events::reaction::ReactionEventContent;
use matrix_sdk::ruma::events::relation::Annotation;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{
    AddMentions, Relation, RoomMessageEventContent, RoomMessageEventContentWithoutRelation, TextMessageEventContent,
};
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedUserId, RoomId};
use matrix_sdk::{Client, Room, SharedObservable, TransmissionProgress};
use serde_json::Value;
use confluence_core::backend::{Backend, BackendRef, HostRef, MediaGone};
use confluence_core::model::{AccountState, Content, Features, MediaKind, OutgoingMedia, Settings};
use tokio::sync::{Notify, OnceCell, Semaphore};
use tokio::task::{JoinHandle, JoinSet};

use crate::links::{Links, ReactionRow};
use crate::mapping::{self, Bridge, Mapped};
use crate::packs::Kept;
use crate::timeline::Batch;
use crate::{beeper, caps, errors, media, say};

/// Avatars and previews fetched at the same time.
const BACKGROUND_DOWNLOADS: usize = 4;
/// Requests one `load_older` may spend on pages without messages.
const EMPTY_PAGES: u32 = 12;
/// Pages it may read from the local store, which cost no traffic.
const LOCAL_PAGES: u32 = 500;
/// Time a stop gives a sync response that is being handed to the daemon. The
/// daemon allows a few seconds for the whole disconnection.
const HAND_OVER: Duration = Duration::from_secs(3);
/// Set when a recovery key brought the identity in and then failed on the key
/// backup, so that the same key is still worth entering.
const KEY_UNFINISHED: &str = "recovery-unfinished";

/// State shared by the backend and its background tasks.
pub struct Session {
    pub host: HostRef,
    pub account: String,
    pub client: Client,
    pub me: OwnedUserId,
    /// The account is one of Beeper, whose rooms are bridged by its own bots.
    pub beeper: bool,
    pub links: Links,
    pub downloads: Semaphore,
    /// Cuts short the wait before the next connection attempt.
    pub wake: Notify,
    /// Has the sticker packs looked at again.
    pub pack_wake: Notify,
    /// Has the holes left by limited syncs filled.
    pub gap_wake: Notify,
    /// Has the need for the recovery key worked out again.
    pub recovery_wake: Notify,
    /// Has the networks of a Beeper account asked for again.
    pub bridge_wake: Notify,
    /// Whether the last sync succeeded.
    pub online: AtomicBool,
    /// Whether the stickers of the account are brought into the library, as
    /// the last change of the settings left it.
    importing: AtomicBool,
    /// Held while a sync response is handed to the daemon.
    pub handing: tokio::sync::Mutex<()>,
    /// Held while the user's sticker pack is compared or changed.
    pub pack_edit: tokio::sync::Mutex<()>,
    bridges: Mutex<HashMap<String, Bridge>>,
    attempts: Mutex<HashSet<String>>,
    /// Rooms whose cached events were compared with the stored messages.
    checked: Mutex<HashSet<String>>,
    settings: OnceCell<NotificationSettings>,
    tasks: Mutex<JoinSet<()>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    pub fn bridges(&self) -> MutexGuard<'_, HashMap<String, Bridge>> {
        lock(&self.bridges)
    }

    /// Whether this download has not been tried since the start.
    pub fn first_attempt(&self, what: &str) -> bool {
        lock(&self.attempts).insert(what.to_string())
    }

    /// Runs a task that ends with the connection.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = lock(&self.tasks);
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }

    pub async fn notification_settings(&self) -> &NotificationSettings {
        self.settings.get_or_init(|| self.client.notification_settings()).await
    }

    fn room(&self, chat: &str) -> Result<Room> {
        let id = <&RoomId>::try_from(chat).map_err(|_| anyhow!("invalid room id"))?;
        self.client.get_room(id).context("the account is not in this chat")
    }

    pub fn batch<'a>(&'a self, chat: &'a str) -> Batch<'a> {
        Batch::new(&*self.host, &self.links, &self.account, chat, self.me.as_str())
    }

    /// Tells the daemon how far the transfer of a message is.
    fn reporter<'a>(&'a self, chat: &'a str, message: Option<&'a str>) -> impl FnMut(u64, Option<u64>) + 'a {
        move |done, total| {
            if let Some(message) = message {
                self.host.transfer_progress(&self.account, chat, message, done, total);
            }
        }
    }

    pub async fn event_cache(&self, room: &Room) -> Result<matrix_sdk::event_cache::RoomEventCache> {
        let cache = self.client.event_cache().context("the event cache is off")?;
        Ok(cache.room(room.room_id()).await?.0)
    }

    /// Moves the account's read marker to the newest event of a chat, with the
    /// receipt that `add` puts beside it.
    async fn read_up(&self, chat: &str, add: impl FnOnce(Receipts, OwnedEventId) -> Receipts) -> Result<()> {
        let room = self.room(chat)?;
        let events = self.event_cache(&room).await?.events().await?;
        let Some(latest) = events.iter().rev().find_map(|event| event.event_id()) else { return Ok(()) };
        let receipts = add(Receipts::new().fully_read_marker(latest.to_owned()), latest.to_owned());
        room.send_multiple_receipts(receipts).await.map_err(errors::refused).context(say::NOT_MARKED_READ)
    }

    /// Stores older events, given oldest first. Returns how many are new.
    async fn ingest_history(self: &Arc<Self>, room: &Room, events: &[TimelineEvent]) -> usize {
        let direct = self.is_direct(room);
        self.ingest(room, direct, events, true, |_| false).await
    }

    /// Whether the private keys of the account's identity are on this device.
    async fn has_identity(&self) -> bool {
        self.client.encryption().cross_signing_status().await.is_some_and(|status| status.is_complete())
    }

    /// Reports whether the account still needs its recovery key. False when
    /// that could not be found out, to be asked again.
    pub async fn verification_changed(&self) -> bool {
        let encryption = self.client.encryption();
        let unlocked = self.has_identity().await && !self.links.flag(KEY_UNFINISHED);
        let needed = match key_needed(encryption.recovery().state(), unlocked) {
            Some(needed) => needed,
            // The SDK asks the server once, when the session starts. Without
            // network at that moment it never learns the answer.
            None => match encryption.secret_storage().is_enabled().await {
                Ok(enabled) => enabled,
                Err(e) => {
                    log::debug!("[matrix] secret storage of {}: {e}", self.account);
                    return false;
                }
            },
        };
        self.host.account_needs_verification(&self.account, needed);
        true
    }
}

/// Whether the recovery key is still of use, or nothing when only the server
/// can tell. `unlocked` says that the key already gave this device the
/// account's identity.
fn key_needed(state: RecoveryState, unlocked: bool) -> Option<bool> {
    match state {
        // Without secret storage there is no recovery key that could help.
        RecoveryState::Enabled | RecoveryState::Disabled => Some(false),
        // Also the state of an account without a key backup, or with one made
        // with another key: entering the key again would change nothing.
        RecoveryState::Incomplete => Some(!unlocked),
        RecoveryState::Unknown if unlocked => Some(false),
        RecoveryState::Unknown => None,
    }
}

pub struct MatrixBackend {
    session: Arc<Session>,
    running: tokio::sync::Mutex<Vec<JoinHandle<()>>>,
}

impl MatrixBackend {
    pub fn create(host: HostRef, account: String, client: Client) -> Result<BackendRef> {
        let me = client.user_id().context(say::NO_SESSION)?.to_owned();
        let links = Links::open(&host.data_dir(&account).join("links.db")).context(say::INDEX_CLOSED)?;
        let session = Session {
            importing: AtomicBool::new(host.settings().stickers.import),
            host,
            account,
            client,
            beeper: me.server_name() == beeper::SERVER,
            me,
            links,
            downloads: Semaphore::new(BACKGROUND_DOWNLOADS),
            wake: Notify::new(),
            pack_wake: Notify::new(),
            gap_wake: Notify::new(),
            recovery_wake: Notify::new(),
            bridge_wake: Notify::new(),
            online: AtomicBool::new(false),
            handing: tokio::sync::Mutex::default(),
            pack_edit: tokio::sync::Mutex::default(),
            bridges: Mutex::default(),
            attempts: Mutex::default(),
            checked: Mutex::default(),
            settings: OnceCell::new(),
            tasks: Mutex::default(),
        };
        Ok(Arc::new(Self { session: Arc::new(session), running: tokio::sync::Mutex::default() }))
    }

    async fn stop(&self) {
        let mut running = self.running.lock().await;
        // A response the SDK has stored is not sent again, so the round that
        // is handing one over gets a moment to finish.
        let _handing = tokio::time::timeout(HAND_OVER, self.session.handing.lock()).await;
        for task in running.iter() {
            task.abort();
        }
        for task in running.drain(..) {
            let _ = task.await;
        }
        self.session.online.store(false, Ordering::Relaxed);
        let mut background = std::mem::take(&mut *lock(&self.session.tasks));
        background.shutdown().await;
    }

    async fn reply(
        &self,
        room: &Room,
        text: RoomMessageEventContentWithoutRelation,
        to: &str,
    ) -> Result<RoomMessageEventContent> {
        room.make_reply_event(text, reply_to(to)?).await.context("could not find the message to reply to")
    }
}

impl MatrixBackend {
    /// `Room::send_attachment` only makes `m.room.message` events, which
    /// bridges deliver as pictures.
    async fn send_sticker(
        &self,
        chat: &str,
        room: &Room,
        upload: media::Upload,
        media: &OutgoingMedia,
    ) -> Result<String> {
        let relation = match &media.reply_to {
            // The SDK makes replies out of texts only; the relation is the same.
            Some(target) => {
                let text = RoomMessageEventContentWithoutRelation::text_plain("");
                self.reply(room, text, target).await?.relates_to
            }
            None => None,
        };
        let encrypted = room.latest_encryption_state().await.context("could not check the chat's encryption")?;
        let client = &self.session.client;
        let report = self.session.reporter(chat, media.local_id.as_deref());
        let progress = SharedObservable::new(TransmissionProgress::default());
        let (watcher, size) = (progress.subscribe(), Some(upload.data.len()));
        let source = if encrypted.is_encrypted() {
            let mut data = Cursor::new(upload.data.clone());
            let request = client.upload_encrypted_file(&mut data).with_send_progress_observable(progress);
            let file = media::watched(request, watcher, size, report).await;
            MediaSource::Encrypted(Box::new(file.context("could not upload the sticker")?))
        } else {
            let request = client.media().upload(&upload.mime, upload.data.clone(), None);
            let request = request.with_send_progress_observable(progress);
            let file = media::watched(request, watcher, size, report).await;
            MediaSource::Plain(file.context("could not upload the sticker")?.content_uri)
        };
        let mut content = media::sticker_content(&upload, media.caption.as_deref(), source);
        content.relates_to = match relation {
            Some(Relation::Reply(reply)) => Some(Relation::Reply(reply)),
            Some(Relation::Thread(thread)) => Some(Relation::Thread(thread)),
            _ => None,
        };
        let sent = room.send(content).await.context("could not send the sticker")?;
        Ok(sent.response.event_id.to_string())
    }
}

impl Drop for MatrixBackend {
    fn drop(&mut self) {
        // The tasks hold the session, so they would outlive the account.
        for task in self.running.get_mut().iter() {
            task.abort();
        }
        lock(&self.session.tasks).abort_all();
    }
}

fn reply_to(event: &str) -> Result<Reply> {
    Ok(Reply {
        event_id: event_id(event)?,
        enforce_thread: EnforceThread::MaybeThreaded,
        add_mentions: AddMentions::Yes,
    })
}

fn event_id(id: &str) -> Result<OwnedEventId> {
    EventId::parse(id).map_err(|_| anyhow!("invalid message id"))
}

/// The new text of a message, of the kind the message was sent as. Nothing for
/// what is only shown as text, such as a place, an emote or a poll: the edit
/// would turn it into plain text for everybody.
fn replacement_text(original: &Value, body: &str) -> Option<RoomMessageEventContentWithoutRelation> {
    if original["type"] != "m.room.message" {
        return None;
    }
    match original["content"]["msgtype"].as_str()? {
        "m.text" => Some(RoomMessageEventContentWithoutRelation::text_plain(body)),
        "m.notice" => Some(RoomMessageEventContentWithoutRelation::notice_plain(body)),
        _ => None,
    }
}

#[async_trait]
impl Backend for MatrixBackend {
    async fn connect(&self) -> Result<()> {
        let mut running = self.running.lock().await;
        if running.first().is_some_and(|sync| !sync.is_finished()) {
            self.session.wake.notify_one();
            return Ok(());
        }
        for task in running.drain(..) {
            task.abort();
        }
        self.session.host.account_state(&self.session.account, AccountState::Connecting);
        running.push(tokio::spawn(self.session.clone().sync_loop()));
        running.push(tokio::spawn(self.session.clone().watch_keys()));
        running.push(tokio::spawn(self.session.clone().watch_recovery()));
        running.push(tokio::spawn(self.session.clone().pack_loop()));
        running.push(tokio::spawn(self.session.clone().gap_loop()));
        if self.session.beeper {
            running.push(tokio::spawn(self.session.clone().bridge_loop()));
        }
        Ok(())
    }

    async fn disconnect(&self) {
        self.stop().await;
        self.session.host.account_state(&self.session.account, AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        self.stop().await;
        match self.session.client.logout().await {
            Err(e) if crate::sync::session_ended(&e) => Ok(()),
            result => result.context("could not close the session on the server"),
        }
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let room = self.session.room(chat)?;
        let content = match reply_to {
            Some(target) => {
                let text = RoomMessageEventContentWithoutRelation::text_plain(body);
                self.reply(&room, text, target).await?
            }
            None => RoomMessageEventContent::text_plain(body),
        };
        let sent = room.send(content).await.context("could not send the message")?;
        Ok(sent.response.event_id.to_string())
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let session = &self.session;
        let room = session.room(chat)?;
        let network = session.host.get_chat(&session.account, chat).and_then(|chat| chat.network);
        let upload = media::prepare(&media, network.as_deref()).await?;
        if media.kind == MediaKind::Sticker {
            return self.send_sticker(chat, &room, upload, &media).await;
        }
        let caption = media.caption.as_ref().filter(|c| !c.trim().is_empty()).map(TextMessageEventContent::plain);
        let reply = media.reply_to.as_deref().map(reply_to).transpose()?;
        let config = AttachmentConfig::new().info(upload.info).caption(caption).reply(reply);
        let report = session.reporter(chat, media.local_id.as_deref());
        let progress = SharedObservable::new(TransmissionProgress::default());
        let (watcher, size) = (progress.subscribe(), Some(upload.data.len()));
        let request = room
            .send_attachment(upload.file_name, &upload.mime, upload.data, config)
            .with_send_progress_observable(progress);
        let sent = media::watched(request, watcher, size, report).await.context("could not send the file")?;
        Ok(sent.event_id.to_string())
    }

    fn features(&self) -> Features {
        caps::features()
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        let session = &self.session;
        let room = session.room(chat)?;
        let stored = session.host.get_message(&session.account, chat, message).context("unknown message")?;
        if !stored.outgoing {
            bail!("Only your own messages can be edited");
        }
        // The new text would take the place of a file.
        if !matches!(stored.content, Content::Text { .. }) {
            bail!("Only text messages can be edited");
        }
        let target = event_id(message)?;
        let original = room.load_or_fetch_event(&target, None).await.context("could not edit the message")?;
        if original.kind.is_utd() {
            bail!("could not edit the message");
        }
        let original: Value = original.raw().deserialize_as_unchecked()?;
        let text = replacement_text(&original, body).context("Only text messages can be edited")?;
        let edit = room.make_edit_event(&target, EditedContent::RoomMessage(text)).await;
        let edit = edit.context("could not edit the message")?;
        room.send(edit).await.context("could not edit the message")?;
        let mut batch = session.batch(chat);
        batch.show_edit(message, Content::Text { body: body.to_string() });
        batch.finish(false);
        Ok(())
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        let session = &self.session;
        let room = session.room(chat)?;
        room.redact(&event_id(message)?, None, None).await.context("could not delete the message")?;
        let mut batch = session.batch(chat);
        batch.apply(Mapped::Redaction { target: message.to_string() }, None, false);
        batch.finish(false);
        Ok(())
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let session = &self.session;
        let room = session.room(chat)?;
        let target = event_id(message)?;
        let own = session.links.reactions_by(chat, message, session.me.as_str());
        if emoji.is_empty() {
            for (id, _) in own {
                room.redact(&event_id(&id)?, None, None).await.context("could not remove the reaction")?;
                session.links.remove_reaction(&id);
            }
        } else if own.iter().all(|(_, key)| key != emoji) {
            let content = ReactionEventContent::new(Annotation::new(target, emoji.to_string()));
            let sent = room.send(content).await.context("could not send the reaction")?;
            let row = ReactionRow {
                id: sent.response.event_id.to_string(),
                target: message.to_string(),
                sender: session.me.to_string(),
                key: emoji.to_string(),
            };
            session.links.add_reaction(chat, &row);
        }
        let mut batch = session.batch(chat);
        batch.refresh_reactions(message);
        batch.finish(false);
        Ok(())
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        self.session.read_up(chat, |receipts, latest| receipts.public_read_receipt(latest)).await
    }

    async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
        self.session.read_up(chat, |receipts, latest| receipts.private_read_receipt(latest)).await
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        // The SDK leaves out repeated notices.
        self.session.room(chat)?.typing_notice(active).await?;
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let session = &self.session;
        let room = session.room(chat)?;
        let cache = session.event_cache(&room).await?;
        let mut found = 0;
        if lock(&session.checked).insert(chat.to_string()) {
            // Events the SDK stored but the daemon did not, because the program
            // ended in between. Pagination starts before them.
            found += session.ingest_history(&room, &cache.events().await?).await;
        }

        let wanted = limit.max(1) as usize;
        let page = limit.clamp(20, 100) as u16;
        let (mut requests, mut local) = (0, 0);
        loop {
            // Reads the local store first and then the server, and fills the
            // gaps left by limited syncs.
            let outcome = cache.pagination().run_backwards_once(page).await.context("could not load older messages")?;
            let events: Vec<TimelineEvent> = outcome.events.into_iter().rev().collect();
            found += session.ingest_history(&room, &events).await;
            if outcome.reached_start {
                return Ok(false);
            }
            if outcome.from_network {
                requests += 1
            } else {
                local += 1
            }
            if found >= wanted || requests >= EMPTY_PAGES || local >= LOCAL_PAGES {
                return Ok(true);
            }
        }
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        let session = &self.session;
        let stored = session.host.get_message(&session.account, chat, message).context("unknown message")?;
        let Content::Media(media) = &stored.content else { bail!("the message has no file") };
        if let Some(path) = media.path.as_ref().filter(|path| Path::new(path).exists()) {
            return Ok(path.clone());
        }
        let room = session.room(chat)?;
        let event = room
            .load_or_fetch_event(&event_id(message)?, None)
            .await
            .context("could not find the message on the server")?;
        if event.kind.is_utd() {
            bail!("the file is encrypted and its key is missing");
        }
        let json: Value = event.raw().deserialize_as_unchecked()?;
        let source = mapping::sources(&json).context("the message has no file")?.file;
        // A sticker's name is a description, not a file name.
        let file_name = media.file_name.as_deref().filter(|_| media.kind != MediaKind::Sticker);
        let name = format!("{}.{}", media::file_stem(message), media::extension(file_name, &media.mime));
        let path = session.host.media_dir(&session.account).join(name);
        let report = session.reporter(chat, Some(message));
        if let Err(e) = media::download(&session.client, source, MediaFormat::File, &path, report).await {
            if media::is_gone(&e) {
                log::info!("[matrix] the server has no file for {message}: {e:#}");
                return Err(MediaGone.into());
            }
            return Err(e);
        }
        let path = path.to_str().context("the media directory has an unusable name")?.to_string();

        // Read again: a reaction or an edit may have arrived meanwhile.
        let mut current = session.host.get_message(&session.account, chat, message).unwrap_or(stored);
        if let Content::Media(media) = &mut current.content {
            media.path = Some(path.clone());
            session.host.upsert_message(current, false);
        }
        Ok(path)
    }

    fn settings_changed(&self, settings: &Settings) {
        let import = settings.stickers.import;
        // Any other change of the settings is no reason to look at the packs.
        if !self.session.importing.swap(import, Ordering::Relaxed) && import {
            self.session.pack_wake.notify_one();
        }
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.session.keep_sticker(file, Kept::Favorite, favorite).await
    }

    async fn mirror_sticker(&self, file: &Path, _keywords: &[String]) -> Result<()> {
        self.session.keep_sticker(file, Kept::Mirror, true).await
    }

    async fn unmirror_sticker(&self, file: &Path) -> Result<()> {
        self.session.keep_sticker(file, Kept::Mirror, false).await
    }

    async fn verify(&self, recovery_key: &str) -> Result<()> {
        let session = &self.session;
        let encryption = session.client.encryption();
        let had_identity = session.has_identity().await;
        let recovered = encryption.recovery().recover(recovery_key.trim()).await;
        let has_identity = session.has_identity().await;
        match recovered {
            Ok(()) => session.links.clear_flag(KEY_UNFINISHED),
            // The identity is in and this device is signed with it. The key
            // will never open that backup, however often it is entered.
            Err(RecoveryError::SecretStorage(SecretStorageError::InconsistentBackupDecryptionKey)) if has_identity => {
                log::warn!("[matrix] the key backup of {} was made with another key", session.account);
                session.links.clear_flag(KEY_UNFINISHED);
            }
            Err(e) => {
                log::warn!("[matrix] recovery failed");
                if has_identity && !had_identity {
                    session.links.set_flag(KEY_UNFINISHED);
                }
                return Err(anyhow!(e).context("could not unlock the encrypted history"));
            }
        }
        // The backup needs a moment to become active after its key arrives.
        let _ = tokio::time::timeout(Duration::from_secs(20), encryption.backups().wait_for_steady_state()).await;
        session.verification_changed().await;
        session.retry_undecrypted();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_needed_for_the_identity() {
        assert_eq!(key_needed(RecoveryState::Incomplete, false), Some(true));
        // No backup that the key could open: it has done all it can.
        assert_eq!(key_needed(RecoveryState::Incomplete, true), Some(false));
        assert_eq!(key_needed(RecoveryState::Enabled, false), Some(false));
        assert_eq!(key_needed(RecoveryState::Disabled, false), Some(false));
        // Started without network: the server has to be asked.
        assert_eq!(key_needed(RecoveryState::Unknown, false), None);
        assert_eq!(key_needed(RecoveryState::Unknown, true), Some(false));
    }
}
