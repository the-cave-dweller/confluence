//! Offline fake account: a few chats that answer back. It exercises the whole
//! path from backend to screen without a network, for UI work and tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use confluence_core::backend::{Backend, BackendRef, HostRef, LoginContext, Refused};
use confluence_core::model::*;

use crate::hub::now_ms;

struct Demo {
    host: HostRef,
    account: String,
    next: AtomicU64,
}

pub async fn login(ctx: LoginContext) -> Result<BackendRef> {
    ctx.working("Preparing the demo account");
    tokio::time::sleep(Duration::from_millis(300)).await;
    ctx.host.account_profile(&ctx.account, "demo@localhost", Some("Demo"));
    restore(ctx.host.clone(), &ctx.account).await
}

pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    Ok(Arc::new(Demo { host, account: account.to_string(), next: AtomicU64::new(1) }))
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
        let voice = Content::Media(Media {
            kind: MediaKind::Voice,
            mime: "audio/ogg".into(),
            file_name: None,
            size: Some(18_000),
            caption: None,
            duration_ms: Some(7_000),
            width: None,
            height: None,
            waveform: (0..48).map(|i| ((i * 37) % 90 + 10) as u8).collect(),
            path: None,
            thumbnail: None,
            ..Default::default()
        });
        let sticker = Content::Media(Media {
            kind: MediaKind::Sticker,
            mime: "image/webp".into(),
            file_name: None,
            size: None,
            caption: None,
            duration_ms: None,
            width: Some(512),
            height: Some(512),
            waveform: Vec::new(),
            path: None,
            thumbnail: None,
            ..Default::default()
        });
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
}

#[async_trait]
impl Backend for Demo {
    async fn connect(&self) -> Result<()> {
        // Before it is said to be connected: whoever waits for that finds
        // the chats in place.
        if self.host.get_chat(&self.account, "ana").is_none() {
            self.seed();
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
        tokio::time::sleep(Duration::from_millis(250)).await;
        if body.contains("/fail") {
            bail!("the demo was asked to fail");
        }
        // Answer like a contact would: typing first, then an echo.
        let (host, account, chat_id) = (self.host.clone(), self.account.clone(), chat.to_string());
        let name = self.host.get_chat(&self.account, chat).map(|c| c.name).unwrap_or_else(|| chat.to_string());
        let reply = self.message(chat, &name, false, 0, Content::Text { body: format!("You said: {body}") });
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            host.typing(&account, &chat_id, vec![name]);
            tokio::time::sleep(Duration::from_millis(1500)).await;
            host.typing(&account, &chat_id, Vec::new());
            host.upsert_message(Message { ts: now_ms(), ..reply }, true);
        });
        Ok(self.id())
    }

    async fn send_media(&self, _chat: &str, _media: OutgoingMedia) -> Result<String> {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(self.id())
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
        let Some(mut stored) = self.host.get_message(&self.account, chat, message) else { bail!("no such message") };
        let Content::Media(media) = &mut stored.content else { bail!("nothing to download") };
        if media.kind != MediaKind::Sticker {
            // Not a failure of the moment: it is not to be tried again.
            return Err(Refused("the demo account has no media to download".into()).into());
        }
        // The only download the demo has: its one sticker, drawn here.
        let path = self.host.media_dir(&self.account).join("sticker.webp");
        std::fs::write(&path, crate::stickers::sample()?)?;
        let path = path.to_string_lossy().into_owned();
        media.path = Some(path.clone());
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
                    tokio::time::sleep(Duration::from_secs(2)).await;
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
