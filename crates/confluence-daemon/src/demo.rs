//! Offline fake account: a few chats that answer back. It exercises the whole
//! path from backend to screen without a network, for UI work and tests.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use confluence_convert::voice::{self, Inspection};
use confluence_core::backend::{Backend, BackendRef, HostRef, LoginContext, MediaGone};
use confluence_core::model::*;

use crate::hub::now_ms;
use crate::samples::{self, Sample};

/// The conversation with a file of each kind. Only there does the other side
/// say what it was sent, and do what it is told with `/voice` and `/played`.
const MEDIA: &str = "media";
/// What the ids of the voice notes that `/voice` brings begin with.
const RECORDED: &str = "demo-voice-";
/// Where the id of the last voice note sent to `MEDIA` is kept.
const LAST_NOTE: &str = "demo-last-voice-note";

struct Demo {
    host: HostRef,
    account: String,
    next: AtomicU64,
    /// The report has failed to arrive once.
    failed: AtomicBool,
}

/// A file that is being written, under a name that says so. Unless it is
/// finished it goes when this does.
struct Part {
    path: PathBuf,
    file: File,
}

impl Part {
    fn new(path: PathBuf) -> io::Result<Self> {
        Ok(Part { file: File::create(&path)?, path })
    }

    fn finish(mut self, path: &Path) -> io::Result<()> {
        std::fs::rename(&self.path, path)?;
        self.path = PathBuf::new();
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Every wait of the demo goes through here, in milliseconds. Tests have
/// shorter ones.
fn ms(count: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { count / 10 } else { count })
}

/// In how many steps a file of that size goes over the demo's network, and
/// how long each takes: a large one long enough to be watched, and stopped.
fn pace(size: u64) -> (usize, Duration) {
    if size > 1 << 20 { (samples::FILM_PARTS, ms(250)) } else { (4, ms(100)) }
}

/// Whole seconds, rounded.
fn seconds(duration_ms: u64) -> u64 {
    (duration_ms + 500) / 1000
}

pub async fn login(ctx: LoginContext) -> Result<BackendRef> {
    ctx.working("Preparing the demo account");
    tokio::time::sleep(ms(300)).await;
    ctx.host.account_profile(&ctx.account, "demo@localhost", Some("Demo"));
    restore(ctx.host.clone(), &ctx.account).await
}

pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    Ok(Arc::new(Demo { host, account: account.to_string(), next: AtomicU64::new(1), failed: AtomicBool::new(false) }))
}

impl Demo {
    fn id(&self) -> String {
        format!("demo-{}-{}", now_ms(), self.next.fetch_add(1, Ordering::Relaxed))
    }

    fn message(&self, chat: &str, sender: &str, outgoing: bool, ts: Timestamp, content: Content) -> Message {
        Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: self.id(),
            sender: if outgoing { "demo@localhost".into() } else { sender.to_lowercase() },
            sender_name: if outgoing { "Demo".into() } else { sender.to_string() },
            outgoing,
            ts,
            content,
            reply_to: None,
            reactions: Vec::new(),
            status: if outgoing { Delivery::Read } else { Delivery::Sent },
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        }
    }

    fn seed(&self) {
        let now = now_ms();
        let minute = 60_000;
        let text = |body: &str| Content::Text { body: body.to_string() };
        let chats = [
            ("ana", "Ana", ChatKind::Direct, 0),
            ("family", "Family", ChatKind::Group, 3),
            ("luis", "Luis", ChatKind::Direct, 0),
        ];
        for (id, name, kind, unread) in chats {
            self.host.upsert_chat(Chat {
                account: self.account.clone(),
                id: id.to_string(),
                name: name.to_string(),
                kind,
                unread,
                ..Chat::default()
            });
        }
        let voice = Content::Media(Sample::VoiceA.described());
        let sticker = Content::Media(Sample::Sticker.described());
        self.host.upsert_messages(vec![
            self.message("ana", "Ana", false, now - 50 * minute, text("Are you coming on Saturday?")),
            self.message("ana", "Ana", true, now - 48 * minute, text("Yes! What should I bring?")),
            self.message("ana", "Ana", false, now - 47 * minute, voice),
            self.message("ana", "Ana", false, now - 46 * minute, text("Listen to that when you can 🙂")),
            self.message("family", "Mum", false, now - 30 * minute, text("Dinner at eight")),
            self.message("family", "Carlos", false, now - 29 * minute, text("I'll be late, start without me")),
            self.message("family", "Mum", false, now - 28 * minute, Content::Notice { body: "Mum changed the group name".into() }),
            self.message("family", "Mum", false, now - 20 * minute, text("Who is bringing dessert?")),
            Message { id: "demo-sticker".into(), ..self.message("family", "Carlos", false, now - 19 * minute, sticker) },
            self.message("luis", "Luis", true, now - 300 * minute, text("Sent you the file")),
            self.message("luis", "Luis", false, now - 290 * minute, Content::Call { video: true, missed: true, duration_ms: None, result: None }),
        ]);
    }

    /// Makes the conversation with the files. It is older than the others, and
    /// accounts linked before there was one get it too.
    async fn seed_media(&self) -> Result<()> {
        let name = "Media samples";
        let others = ["ana", "family", "luis"].into_iter().filter_map(|chat| self.host.get_chat(&self.account, chat));
        let start = others.map(|chat| chat.last_ts).filter(|ts| *ts > 0).min().unwrap_or_else(now_ms) - 3_600_000;
        let dir = self.host.media_dir(&self.account);
        let (photo, clip) = tokio::task::spawn_blocking(move || samples::thumbnails(&dir)).await??;
        let shown_by = |thumbnail: &Path, media| Media { thumbnail: Some(thumbnail.to_string_lossy().into_owned()), ..media };
        let caption = Some("Sunset from the roof".into());
        let gone = Media {
            kind: MediaKind::Image,
            mime: "image/jpeg".into(),
            size: Some(300_000),
            width: Some(1200),
            height: Some(900),
            ..Default::default()
        };
        let messages = [
            ("m-photo", Media { caption, ..shown_by(&photo, Sample::Photo.described()) }),
            ("m-voice-1", Sample::VoiceA.described()),
            ("m-voice-2", Sample::VoiceB.described()),
            ("m-video", shown_by(&clip, Sample::Clip.described())),
            ("m-song", Sample::Tone.described()),
            ("m-doc", Sample::Notes.described()),
            ("m-gone", gone),
            ("m-flaky", Sample::Report.described()),
            ("m-big", shown_by(&clip, Sample::Film.described())),
        ];
        self.host.upsert_chat(Chat {
            account: self.account.clone(),
            id: MEDIA.into(),
            name: name.into(),
            network: Some("whatsapp".into()),
            ..Chat::default()
        });
        let messages = messages.into_iter().zip(0..).map(|((id, media), n)| {
            Message { id: id.into(), ..self.message(MEDIA, name, false, start + n * 60_000, Content::Media(media)) }
        });
        self.host.upsert_messages(messages.collect());
        Ok(())
    }

    /// The file behind a message, if the demo has it: it keeps no copy of what
    /// it was sent.
    fn sample_of(chat: &str, message: &Message, media: &Media) -> Option<Sample> {
        if message.outgoing {
            return None;
        }
        match (chat, message.id.as_str()) {
            (MEDIA, "m-photo") => Some(Sample::Photo),
            (MEDIA, "m-voice-1") => Some(Sample::VoiceA),
            (MEDIA, "m-voice-2") => Some(Sample::VoiceB),
            (MEDIA, "m-video") => Some(Sample::Clip),
            (MEDIA, "m-song") => Some(Sample::Tone),
            (MEDIA, "m-doc") => Some(Sample::Notes),
            (MEDIA, "m-flaky") => Some(Sample::Report),
            (MEDIA, "m-big") => Some(Sample::Film),
            (MEDIA, id) => id.starts_with(RECORDED).then_some(Sample::VoiceB),
            _ => match media.kind {
                MediaKind::Voice => Some(Sample::VoiceA),
                MediaKind::Sticker => Some(Sample::Sticker),
                _ => None,
            },
        }
    }

    /// Brings a file step by step, as a network would. Whatever ends it before
    /// it is whole leaves nothing behind.
    async fn deliver(&self, message: &Message, sample: Sample) -> Result<PathBuf> {
        let dir = self.host.media_dir(&self.account);
        let (path, number) = (dir.join(sample.file_name()), self.next.fetch_add(1, Ordering::Relaxed));
        let bytes = tokio::task::spawn_blocking(move || sample.bytes()).await??;
        let total = sample.described().size.unwrap_or(bytes.len() as u64);
        let (steps, pause) = pace(total);
        let mut part = Part::new(dir.join(format!("{}-{number}.part", sample.file_name())))?;
        let mut done = 0;
        for step in 0..steps {
            tokio::time::sleep(pause).await;
            if sample == Sample::Report && step == steps / 2 && !self.failed.swap(true, Ordering::Relaxed) {
                bail!("Connection lost");
            }
            let bytes = sample.part(&bytes, step, steps);
            part.file.write_all(&bytes)?;
            done += bytes.len() as u64;
            self.host.transfer_progress(&self.account, &message.chat, &message.id, done, Some(total));
        }
        part.finish(&path)?;
        Ok(path)
    }

    /// Something happens in a conversation a moment later.
    fn later(&self, wait: u64, what: impl FnOnce(&HostRef) + Send + 'static) {
        let host = self.host.clone();
        tokio::spawn(async move {
            tokio::time::sleep(ms(wait)).await;
            what(&host);
        });
    }

    /// The other side records a voice note and sends it.
    fn answer_with_voice(&self) {
        let (account, name) = (self.account.clone(), self.name_of(MEDIA));
        let note = Message {
            id: format!("{RECORDED}{}", self.id()),
            ..self.message(MEDIA, &name, false, 0, Content::Media(Sample::VoiceB.described()))
        };
        self.later(400, move |host| host.recording(&account, MEDIA, vec![name]));
        let account = self.account.clone();
        self.later(1900, move |host| {
            host.recording(&account, MEDIA, Vec::new());
            host.upsert_message(Message { ts: now_ms(), ..note }, true);
        });
    }

    fn name_of(&self, chat: &str) -> String {
        self.host.get_chat(&self.account, chat).map(|c| c.name).unwrap_or_else(|| chat.to_string())
    }
}

/// What the other side says of a file it was sent, after looking at what
/// really arrived.
async fn seen(media: &OutgoingMedia) -> Option<String> {
    let path = PathBuf::from(&media.path);
    match media.kind {
        MediaKind::Voice => {
            let look = tokio::task::spawn_blocking(move || voice::inspect(&path)).await.ok()?;
            Some(match look {
                Ok(Inspection::Voice { duration_ms }) => {
                    let length = seconds(duration_ms.or(media.duration_ms).unwrap_or(0));
                    format!("Voice message received: Ogg/Opus mono, {length} s")
                }
                Ok(Inspection::Other { reason }) => format!("NOT a voice message: {reason}"),
                Err(e) => format!("NOT a voice message: {e}"),
            })
        }
        MediaKind::Audio => Some(format!("Audio received: {}", media.mime.as_deref().unwrap_or("no type"))),
        MediaKind::File => {
            Some(format!("File received: {}", path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default()))
        }
        _ => None,
    }
}

#[async_trait]
impl Backend for Demo {
    async fn connect(&self) -> Result<()> {
        // Before it is said to be connected: whoever waits for that finds
        // the chats in place.
        if self.host.get_chat(&self.account, "ana").is_none() {
            self.seed();
        }
        if self.host.get_chat(&self.account, MEDIA).is_none() {
            self.seed_media().await?;
        }
        self.host.account_state(&self.account, AccountState::Online);
        Ok(())
    }

    async fn disconnect(&self) {
        self.host.account_state(&self.account, AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        Ok(())
    }

    async fn send_text(&self, chat: &str, body: &str, _reply_to: Option<&str>) -> Result<String> {
        tokio::time::sleep(ms(250)).await;
        if body.contains("/fail") {
            bail!("the demo was asked to fail");
        }
        match body.trim() {
            "/voice" if chat == MEDIA => {
                self.answer_with_voice();
                return Ok(self.id());
            }
            "/played" if chat == MEDIA => {
                if let Some(note) = self.host.load_secret(&self.account, LAST_NOTE) {
                    let account = self.account.clone();
                    self.later(300, move |host| host.message_played(&account, MEDIA, &note));
                }
                return Ok(self.id());
            }
            _ => {}
        }
        // Answer like a contact would: typing first, then an echo.
        let (host, account, chat_id) = (self.host.clone(), self.account.clone(), chat.to_string());
        let name = self.name_of(chat);
        let reply = self.message(chat, &name, false, 0, Content::Text { body: format!("You said: {body}") });
        tokio::spawn(async move {
            tokio::time::sleep(ms(700)).await;
            host.typing(&account, &chat_id, vec![name]);
            tokio::time::sleep(ms(1500)).await;
            host.typing(&account, &chat_id, Vec::new());
            host.upsert_message(Message { ts: now_ms(), ..reply }, true);
        });
        Ok(self.id())
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let total = std::fs::metadata(&media.path).map(|about| about.len()).unwrap_or(0);
        let (steps, pause) = pace(total);
        for step in 0..=steps {
            if step > 0 {
                tokio::time::sleep(pause).await;
            }
            if let Some(message) = &media.local_id {
                let done = total * step as u64 / steps as u64;
                self.host.transfer_progress(&self.account, chat, message, done, Some(total));
            }
        }
        // It has all of it, and now it says so.
        tokio::time::sleep(ms(100)).await;
        let id = self.id();
        if chat == MEDIA {
            if media.kind == MediaKind::Voice {
                self.host.save_secret(&self.account, LAST_NOTE, &id);
            }
            if let Some(body) = seen(&media).await {
                let notice = self.message(MEDIA, &self.name_of(MEDIA), false, 0, Content::Notice { body });
                self.later(300, move |host| host.upsert_message(Message { ts: now_ms(), ..notice }, false));
            }
        }
        Ok(id)
    }

    fn features(&self) -> Features {
        Features { played: true, download_progress: true, upload_progress: true, ..Features::default() }
    }

    async fn mark_played(&self, _chat: &str, _message: &str) -> Result<()> {
        Ok(())
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let Some(mut m) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        m.reactions.retain(|r| !r.mine);
        if !emoji.is_empty() {
            m.reactions.push(Reaction { emoji: emoji.to_string(), count: 1, mine: true, ..Default::default() });
        }
        self.host.upsert_message(m, false);
        Ok(())
    }

    async fn mark_read(&self, _chat: &str) -> Result<()> {
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        // History ends after a few pages so the UI's "no more" path runs too.
        static PAGES: AtomicU64 = AtomicU64::new(0);
        if PAGES.fetch_add(1, Ordering::Relaxed) >= 3 {
            return Ok(false);
        }
        let name = self.host.get_chat(&self.account, chat).map(|c| c.name).unwrap_or_default();
        let base = now_ms() - 86_400_000 * (PAGES.load(Ordering::Relaxed) as i64);
        let batch = (0..limit.min(20) as i64)
            .map(|i| {
                let body = format!("Older message {}", i + 1);
                self.message(chat, &name, i % 3 == 0, base - i * 60_000, Content::Text { body })
            })
            .collect();
        self.host.upsert_messages(batch);
        Ok(true)
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        let Some(stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        let Content::Media(media) = &stored.content else { bail!("nothing to download") };
        let Some(sample) = Demo::sample_of(chat, &stored, media) else {
            tokio::time::sleep(ms(100)).await;
            return Err(MediaGone.into());
        };
        let path = self.deliver(&stored, sample).await?.to_string_lossy().into_owned();
        // As it is by now: it may have changed on the way.
        let Some(mut stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        if let Content::Media(media) = &mut stored.content {
            media.path = Some(path.clone());
        }
        self.host.upsert_message(stored, false);
        Ok(path)
    }

    async fn call(&self, action: CallAction) -> Result<Option<String>> {
        match action {
            CallAction::Start { chat, video } => {
                let id = self.id();
                let info = CallInfo {
                    id: id.clone(),
                    account: self.account.clone(),
                    peer_name: self.host.get_chat(&self.account, &chat).map(|c| c.name).unwrap_or_default(),
                    chat,
                    video,
                    outgoing: true,
                    state: CallState::Dialing,
                    started_ts: now_ms(),
                    muted: false,
                    camera_on: video,
                    video_socket: None,
                    ..Default::default()
                };
                self.host.call(info.clone());
                let host = self.host.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(ms(2000)).await;
                    host.call(CallInfo { state: CallState::Active, started_ts: now_ms(), ..info });
                });
                Ok(Some(id))
            }
            CallAction::Hangup { call } | CallAction::Reject { call } => {
                self.host.call(CallInfo {
                    id: call,
                    account: self.account.clone(),
                    chat: String::new(),
                    peer_name: String::new(),
                    video: false,
                    outgoing: true,
                    state: CallState::Ended { reason: "hangup".into() },
                    started_ts: 0,
                    muted: false,
                    camera_on: false,
                    video_socket: None,
                    ..Default::default()
                });
                Ok(None)
            }
            CallAction::Accept { .. } | CallAction::Mute { .. } | CallAction::Camera { .. } => Ok(None),
            _ => bail!("not supported here"),
        }
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use confluence_core::backend::Host;
    use confluence_core::ipc::{Event, Reply, Request};
    use tokio::sync::broadcast;

    use super::*;
    use crate::hub::tests::{hub, told, until};
    use crate::hub::{Hub, lock};
    use crate::stickers::tests::{ENV, Folder};

    const ACCOUNT: &str = "demo-1";

    /// The demo account, connected to a hub that has nothing else.
    async fn demo(name: &str) -> (Arc<Hub>, BackendRef, Folder) {
        let (hub, dir) = hub(name);
        let backend = restore(hub.clone(), ACCOUNT).await.unwrap();
        backend.connect().await.unwrap();
        (hub, backend, dir)
    }

    fn stored(hub: &Hub, id: &str) -> Message {
        hub.get_message(ACCOUNT, MEDIA, id).expect(id)
    }

    fn media(hub: &Hub, id: &str) -> Media {
        let Content::Media(media) = stored(hub, id).content else { panic!("{id}") };
        media
    }

    /// The names in the account's folder.
    fn files(hub: &Hub) -> Vec<String> {
        let dir = std::fs::read_dir(hub.media_dir(ACCOUNT)).unwrap();
        let mut names: Vec<_> = dir.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// The first notice that arrives in the conversation.
    async fn notice(events: &mut broadcast::Receiver<Event>) -> String {
        let look = async {
            loop {
                let Event::Messages { messages, .. } = events.recv().await.unwrap() else { continue };
                for message in messages {
                    if let Content::Notice { body } = message.content {
                        return body;
                    }
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), look).await.expect("a notice")
    }

    #[tokio::test]
    async fn media_chat_is_seeded_when_missing() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-seed").await;
        let list = async || {
            let Reply::Chats { chats, .. } = hub.handle(Request::ListChats { account: None }).await else { panic!() };
            chats.into_iter().map(|c| c.id).collect::<Vec<_>>()
        };
        assert_eq!(list().await, ["family", "ana", "luis", MEDIA]);
        let chat = hub.get_chat(ACCOUNT, MEDIA).unwrap();
        assert_eq!((chat.name.as_str(), chat.kind, chat.network.as_deref()), ("Media samples", ChatKind::Direct, Some("whatsapp")));
        let ids = ["m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song", "m-doc", "m-gone", "m-flaky", "m-big"];
        let messages = async || {
            let request = Request::GetMessages { account: ACCOUNT.into(), chat: MEDIA.into(), before: None, limit: 100 };
            let Reply::Messages { messages, .. } = hub.handle(request).await else { panic!() };
            messages
        };
        let seeded = messages().await;
        assert_eq!(seeded.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ids);
        assert!(seeded.iter().all(|m| !m.outgoing && !m.played));
        use MediaKind::*;
        for (id, kind) in ids.into_iter().zip([Image, Voice, Voice, Video, Audio, File, Image, File, Video]) {
            let media = media(&hub, id);
            assert!(media.kind == kind && media.path.is_none() && media.size.is_some(), "{media:?}");
            assert_eq!(media.thumbnail.is_some(), ["m-photo", "m-video", "m-big"].contains(&id), "{media:?}");
        }
        assert_eq!(media(&hub, "m-photo").caption.as_deref(), Some("Sunset from the roof"));

        // An account linked before there was such a conversation gets it, and
        // nothing else a second time.
        hub.message_played(ACCOUNT, MEDIA, "m-voice-1");
        backend.connect().await.unwrap();
        assert!(stored(&hub, "m-voice-1").played);
        hub.remove_chat(ACCOUNT, MEDIA);
        let before = hub.get_chat(ACCOUNT, "ana").unwrap();
        backend.connect().await.unwrap();
        assert_eq!(list().await, ["family", "ana", "luis", MEDIA]);
        assert_eq!(messages().await.len(), ids.len());
        assert_eq!(hub.get_chat(ACCOUNT, "ana").unwrap(), before);
    }

    #[tokio::test]
    async fn gone_sample_returns_media_gone() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-gone").await;
        let error = backend.fetch_media(MEDIA, "m-gone").await.unwrap_err();
        assert!(error.downcast_ref::<MediaGone>().is_some(), "{error:#}");
        // The same for what the demo was sent.
        let mine = Message { outgoing: true, id: "mine".into(), ..stored(&hub, "m-voice-1") };
        hub.upsert_message(mine, false);
        let error = backend.fetch_media(MEDIA, "mine").await.unwrap_err();
        assert!(error.downcast_ref::<MediaGone>().is_some(), "{error:#}");
    }

    #[tokio::test]
    async fn flaky_sample_fails_once() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-flaky").await;
        assert_eq!(backend.fetch_media(MEDIA, "m-flaky").await.unwrap_err().to_string(), "Connection lost");
        assert_eq!(files(&hub), ["thumb-clip.jpg", "thumb-photo.jpg"]);
        for _ in 0..2 {
            let path = backend.fetch_media(MEDIA, "m-flaky").await.unwrap();
            assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF"));
            assert_eq!(media(&hub, "m-flaky").path, Some(path));
        }
    }

    #[tokio::test]
    async fn every_sample_arrives_and_there_is_one_copy_of_it() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-files").await;
        for _ in 0..2 {
            for id in ["m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song", "m-doc"] {
                let path = backend.fetch_media(MEDIA, id).await.unwrap();
                assert_eq!(std::fs::metadata(&path).unwrap().len(), media(&hub, id).size.unwrap(), "{id}");
                assert_eq!(media(&hub, id).path, Some(path));
            }
            let fetched = ["Notes.txt", "Tone.wav", "clip.webm", "photo.jpg"];
            let rest = ["thumb-clip.jpg", "thumb-photo.jpg", "voice-a.ogg", "voice-b.ogg"];
            assert_eq!(files(&hub), [fetched, rest].concat());
        }
        // The voice note and the sticker of the other conversations come too.
        let Reply::Messages { messages, .. } =
            hub.handle(Request::GetMessages { account: ACCOUNT.into(), chat: "ana".into(), before: None, limit: 100 }).await
        else {
            panic!()
        };
        let note = messages.iter().find(|m| matches!(m.content, Content::Media(_))).unwrap();
        assert!(backend.fetch_media("ana", &note.id).await.unwrap().ends_with("voice-a.ogg"));
        assert!(backend.fetch_media("family", "demo-sticker").await.unwrap().ends_with("sticker.webp"));
    }

    #[tokio::test]
    async fn a_download_that_is_dropped_leaves_nothing() {
        let _guard = lock(&ENV);
        let (hub, backend, _dir) = demo("demo-dropped").await;
        let work = tokio::spawn(async move { backend.fetch_media(MEDIA, "m-big").await });
        until("some of the film", || files(&hub).iter().any(|name| name.ends_with(".part"))).await;
        work.abort();
        let _ = work.await;
        assert_eq!(files(&hub), ["thumb-clip.jpg", "thumb-photo.jpg"]);
    }

    #[tokio::test]
    async fn the_other_side_says_what_it_was_sent() {
        let _guard = lock(&ENV);
        let (hub, backend, dir) = demo("demo-seen").await;
        let mut events = hub.subscribe();
        let file = |name: &str, bytes: &[u8], kind| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            OutgoingMedia { kind, path: path.to_string_lossy().into_owned(), mime: Some("audio/mpeg".into()), ..Default::default() }
        };
        let voice = Sample::VoiceA.bytes().unwrap();
        for (media, answer) in [
            (file("a.ogg", &voice, MediaKind::Voice), "Voice message received: Ogg/Opus mono, 7 s"),
            (file("Tone.wav", &samples::tone(), MediaKind::Voice), "NOT a voice message: not an Ogg file"),
            (file("song.mp3", b"ID3", MediaKind::Audio), "Audio received: audio/mpeg"),
            (file("Tone.wav", &samples::tone(), MediaKind::File), "File received: Tone.wav"),
        ] {
            backend.send_media(MEDIA, media).await.unwrap();
            assert_eq!(notice(&mut events).await, answer);
        }
        // Not in the other conversations.
        backend.send_media("ana", file("a.ogg", &voice, MediaKind::Voice)).await.unwrap();
        tokio::time::sleep(ms(2000)).await;
        assert!(told(&mut events, |e| matches!(e, Event::Messages { .. }).then_some(())).is_empty());
    }

    #[tokio::test]
    async fn the_other_side_records_and_listens_when_it_is_told_to() {
        let _guard = lock(&ENV);
        let (hub, backend, dir) = demo("demo-commands").await;
        let mut events = hub.subscribe();
        backend.send_text(MEDIA, "/voice", None).await.unwrap();
        let arrived = || {
            let page = lock(&hub.store).messages(ACCOUNT, MEDIA, None, 1).unwrap().0;
            page.into_iter().find(|m| m.id.starts_with(RECORDED))
        };
        until("the voice note", || arrived().is_some()).await;
        let note = arrived().unwrap();
        assert!(!note.outgoing && !note.played);
        assert!(backend.fetch_media(MEDIA, &note.id).await.unwrap().ends_with("voice-b.ogg"));

        let path = dir.join("mine.ogg");
        std::fs::write(&path, Sample::VoiceB.bytes().unwrap()).unwrap();
        let mine = OutgoingMedia { kind: MediaKind::Voice, path: path.to_string_lossy().into_owned(), ..Default::default() };
        let mut ids = Vec::new();
        for _ in 0..2 {
            let id = backend.send_media(MEDIA, mine.clone()).await.unwrap();
            hub.upsert_message(Message { outgoing: true, id: id.clone(), ts: now_ms(), ..stored(&hub, "m-voice-2") }, false);
            ids.push(id);
        }
        backend.send_text(MEDIA, "/played", None).await.unwrap();
        until("the note to be listened to", || stored(&hub, &ids[1]).played).await;
        assert!(!stored(&hub, &ids[0]).played);

        // Anywhere else they are words like any other.
        told(&mut events, Some);
        backend.send_text("ana", "/played", None).await.unwrap();
        until("the echo", || hub.get_chat(ACCOUNT, "ana").unwrap().preview == "You said: /played").await;
    }
}
