//! The WhatsApp that runs in ARTON as an account. ARTON reads the chats of the
//! application and has the application itself send what is written here: this
//! is not another linked device, and nothing of its session is here.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use async_trait::async_trait;
use confluence_core::backend::{Backend, BackendRef, HostRef, SendFailed};
use confluence_core::model::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::timeout;

use crate::hub::{Hub, lock};

pub const ACCOUNT: &str = NATIVE_WHATSAPP;

const ANSWER: Duration = Duration::from_secs(20);
/// Opening the chat, writing, sending and seeing it in the application's store.
const SENT: Duration = Duration::from_secs(90);
const CLOSES: Duration = Duration::from_secs(4);
const PAGE: u32 = 50;
/// Pages that are read to meet what is here already.
const PAGES: usize = 6;

const UNREGISTERED: &str = "Open WhatsApp in ARTON and register your number";
const ELSEWHERE: &str = "WhatsApp is open in ARTON. Close it there to use it here";
const NO_ACCESS: &str = "ARTON does not give access to the chats of WhatsApp";
const CLOSED: &str = "WhatsApp is not running";
const NOT_CONFIRMED: &str = "WhatsApp did not confirm it. Look at the chat before you send it again";
const NOT_TAKEN: &str = "WhatsApp did not accept the message in this chat";
const NOT_HERE_YET: &str = "WhatsApp has not downloaded this file. Open the chat in WhatsApp";
const TEXT_ONLY: &str = "Only text can be sent from here. Share the rest in WhatsApp";

/// The pipe to ARTON while it is open.
pub struct Line {
    out: mpsc::UnboundedSender<String>,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    last: AtomicUsize,
}

impl Line {
    async fn ask(&self, mut request: Value, patience: Duration) -> Result<Value> {
        let id = self.last.fetch_add(1, Ordering::Relaxed) as u64 + 1;
        request["id"] = json!(id);
        let (tell, told) = oneshot::channel();
        lock(&self.waiting).insert(id, tell);
        let answer = async {
            self.out.send(request.to_string()).map_err(|_| anyhow!(CLOSED))?;
            told.await.map_err(|_| anyhow!(CLOSED))
        };
        let answer = timeout(patience, answer).await;
        lock(&self.waiting).remove(&id);
        let answer = answer.map_err(|_| anyhow!(NOT_CONFIRMED))??;
        if answer["ok"] != true {
            return Err(anyhow::Error::msg(match answer["error"].as_str() {
                Some("closed" | "busy") => CLOSED,
                Some("refused" | "closed_chat") => NOT_TAKEN,
                _ => NOT_CONFIRMED,
            }));
        }
        Ok(answer)
    }
}

/// How the views of the application and its hidden session take turns.
#[derive(Default)]
pub struct Control {
    line: Mutex<Option<Arc<Line>>>,
    views: AtomicUsize,
}

pub struct Held(Arc<Hub>);

impl Drop for Held {
    fn drop(&mut self) {
        if self.0.native.views.fetch_sub(1, Ordering::AcqRel) == 1
            && let Some(line) = self.0.native.line()
        {
            let _ = line.out.send(json!({"id": 0, "op": "resume"}).to_string());
        }
    }
}

impl Control {
    fn line(&self) -> Option<Arc<Line>> {
        lock(&self.line).clone()
    }
}

/// Has the hidden session make room for a view until this is dropped.
pub async fn hold(hub: &Arc<Hub>) -> Held {
    hub.native.views.fetch_add(1, Ordering::AcqRel);
    let held = Held(hub.clone());
    if let Some(line) = hub.native.line()
        && let Err(e) = line.ask(json!({"op": "yield"}), ANSWER).await
    {
        log::warn!("[native] WhatsApp did not make room: {e}");
    }
    held
}

pub struct Native {
    host: HostRef,
    hub: Weak<Hub>,
    running: Mutex<Option<tokio::task::JoinHandle<()>>>,
    over: AtomicBool,
    stop: Notify,
    /// What was sent, by its token: asking again sends nothing again.
    sent: Mutex<HashMap<String, String>>,
    /// Chats that were read here without telling anybody, and until when.
    quiet: Mutex<HashMap<String, Timestamp>>,
    me: Weak<Native>,
}

pub fn open(host: HostRef, hub: Weak<Hub>) -> BackendRef {
    Arc::new_cyclic(|me| Native {
        host,
        hub,
        running: Mutex::default(),
        over: AtomicBool::new(false),
        stop: Notify::new(),
        sent: Mutex::default(),
        quiet: Mutex::default(),
        me: me.clone(),
    })
}

fn failed(code: &'static str, detail: &str) -> anyhow::Error {
    SendFailed { code, detail: Some(detail.to_string()), retry_at: None }.into()
}

fn number(value: &Value) -> Option<u32> {
    value.as_u64().filter(|n| *n > 0).and_then(|n| u32::try_from(n).ok())
}

fn words(value: &Value) -> Option<String> {
    value.as_str().filter(|text| !text.is_empty()).map(str::to_owned)
}

fn chat_of(doc: &Value, known: Option<Chat>, quiet: Option<Timestamp>) -> Option<Chat> {
    let (id, name, ts) = (words(&doc["id"])?, doc["name"].as_str()?, doc["ts"].as_i64().unwrap_or(0));
    let marked = u32::from(doc["marked"] == true);
    let unread = (doc["unread"].as_u64().unwrap_or(0) as u32).max(marked);
    Some(Chat {
        account: ACCOUNT.into(),
        name: name.into(),
        kind: if doc["group"] == true { ChatKind::Group } else { ChatKind::Direct },
        unread: if quiet.is_some_and(|until| ts <= until) { 0 } else { unread },
        archived: doc["archived"] == true,
        last_ts: ts,
        // The rest of what other accounts offer is done in the application.
        caps: Some(vec![cap::SEND_TEXT.into()]),
        id,
        ..known.unwrap_or_default()
    })
}

fn media_of(doc: &Value, kind: MediaKind, known: Option<&Message>) -> Media {
    let old = match known.map(|m| &m.content) {
        Some(Content::Media(old)) => Some(old),
        _ => None,
    };
    let here = doc["here"] == true;
    let state = match old.map(|m| m.state) {
        // It arrived in the application since.
        Some(MediaState::Declined) | None => if here { MediaState::Remote } else { MediaState::Declined },
        Some(state) => state,
    };
    Media {
        kind,
        mime: doc["mime"].as_str().unwrap_or("").into(),
        file_name: words(&doc["file"]),
        size: doc["size"].as_u64().filter(|n| *n > 0),
        caption: words(&doc["text"]),
        duration_ms: number(&doc["seconds"]).map(|s| u64::from(s) * 1000),
        width: number(&doc["width"]),
        height: number(&doc["height"]),
        gif: doc["kind"] == "gif",
        path: old.and_then(|m| m.path.clone()),
        thumbnail: old.and_then(|m| m.thumbnail.clone()),
        state,
        ..Default::default()
    }
}

fn message_of(doc: &Value, known: Option<&Message>) -> Option<Message> {
    let media = |kind| Content::Media(media_of(doc, kind, known));
    let other = |what: &str| Content::Unsupported { description: what.into() };
    let content = match doc["kind"].as_str()? {
        "text" => Content::Text { body: doc["text"].as_str()?.into() },
        "image" => media(MediaKind::Image),
        "video" | "gif" => media(MediaKind::Video),
        "audio" => media(MediaKind::Audio),
        "voice" => media(MediaKind::Voice),
        "file" => media(MediaKind::File),
        "sticker" => media(MediaKind::Sticker),
        "deleted" => Content::Deleted,
        // Its pictures are messages of their own.
        "album" => return None,
        "once" => other("View once message"),
        "call" => other("Call"),
        "contact" => other("Contact"),
        "location" => other("Location"),
        "poll" => other("Poll"),
        "event" => other("Event"),
        _ => other("Open WhatsApp to see this message"),
    };
    let mine = doc["mine"] == true;
    let reactions = doc["reactions"].as_array().into_iter().flatten().filter_map(|r| {
        Some(Reaction { emoji: words(&r[0])?, count: number(&r[1])?, mine: r[2] == true, picture: None })
    });
    Some(Message {
        account: ACCOUNT.into(),
        chat: words(&doc["chat"])?,
        id: words(&doc["id"])?,
        sender: if mine { "me".into() } else { doc["sender"].as_str().unwrap_or("").into() },
        sender_name: doc["name"].as_str().unwrap_or("").into(),
        outgoing: mine,
        ts: doc["ts"].as_i64()?,
        content,
        reply_to: words(&doc["reply"]),
        reactions: reactions.collect(),
        // One that waits in the application is its to send, not ours.
        status: match doc["status"].as_str() {
            Some("read") => Delivery::Read,
            Some("delivered") => Delivery::Delivered,
            _ => Delivery::Sent,
        },
        edited: doc["edited"] == true,
        played: known.is_some_and(|m| m.played),
        ..Default::default()
    })
}

impl Native {
    fn line(&self) -> Option<Arc<Line>> {
        self.hub.upgrade()?.native.line()
    }

    async fn ask(&self, request: Value, patience: Duration) -> Result<Value> {
        self.line().ok_or_else(|| anyhow!(CLOSED))?.ask(request, patience).await
    }

    fn known(&self, doc: &Value) -> Option<Message> {
        self.host.get_message(ACCOUNT, doc["chat"].as_str()?, doc["id"].as_str()?)
    }

    fn take_chats(&self, docs: &[Value]) {
        for doc in docs {
            let id = doc["id"].as_str().unwrap_or("");
            let quiet = lock(&self.quiet).get(id).copied();
            if let Some(chat) = chat_of(doc, self.host.get_chat(ACCOUNT, id), quiet) {
                self.host.upsert_chat(chat);
            }
        }
    }

    /// Stores a page of history. Returns the place of its oldest message, how
    /// many there were and how many were here already.
    fn take_page(&self, docs: &[Value]) -> (Option<i64>, usize, usize) {
        let (mut messages, mut here) = (Vec::new(), 0);
        // They come newest first.
        for doc in docs.iter().rev() {
            let known = self.known(doc);
            here += usize::from(known.is_some());
            messages.extend(message_of(doc, known.as_ref()));
        }
        self.host.upsert_messages(messages);
        (docs.iter().filter_map(|m| m["place"].as_i64()).min(), docs.len(), here)
    }

    async fn page(&self, chat: &str, before: Option<i64>, limit: u32) -> Result<(Vec<Value>, bool)> {
        let limit = limit.clamp(1, PAGE);
        let mut page = self.ask(json!({"op": "messages", "chat": chat, "before": before, "limit": limit}), ANSWER).await?;
        let messages = page["messages"].as_array_mut().map(std::mem::take).context("no messages")?;
        Ok((messages, page["more"] == true))
    }

    fn oldest(&self, chat: &str) -> Option<i64> {
        self.host.load_secret(ACCOUNT, &format!("oldest:{chat}"))?.parse().ok()
    }

    fn reached(&self, chat: &str, place: i64) {
        self.host.save_secret(ACCOUNT, &format!("oldest:{chat}"), &place.to_string());
    }

    /// Reads what was written while nobody looked, back to what is here.
    async fn catch_up(&self, chat: &str) -> Result<()> {
        let mut before = None;
        for _ in 0..PAGES {
            let (docs, more) = self.page(chat, before, PAGE).await?;
            let (oldest, _, here) = self.take_page(&docs);
            before = oldest.or(before);
            if here > 0 {
                return Ok(());
            }
            if !more {
                break;
            }
            // One that is new here is read further back when it is opened.
            if self.oldest(chat).is_none() {
                break;
            }
        }
        if let Some(place) = before {
            // What lies between this and older history is asked for later.
            self.reached(chat, place);
        }
        Ok(())
    }

    /// How things are when the pipe opens: chats that are not to be seen any
    /// more leave, and those that went on are read.
    async fn begin(&self) -> Result<()> {
        let answer = self.ask(json!({"op": "chats"}), ANSWER).await?;
        let docs = answer["chats"].as_array().context("no chats")?;
        let hub = self.hub.upgrade().context("over")?;
        let before = lock(&hub.store).chats(Some(ACCOUNT))?;
        for gone in before.iter().filter(|c| !docs.iter().any(|d| d["id"] == c.id.as_str())) {
            self.host.remove_chat(ACCOUNT, &gone.id);
        }
        self.take_chats(docs);
        for doc in docs {
            let id = doc["id"].as_str().unwrap_or("");
            let old = before.iter().find(|c| c.id == id).map(|c| c.last_ts);
            if old.is_none_or(|ts| ts < doc["ts"].as_i64().unwrap_or(0) || self.oldest(id).is_none()) {
                self.catch_up(id).await?;
            }
        }
        Ok(())
    }

    fn news(&self, event: &Value) {
        match event["event"].as_str() {
            Some("state") => {
                let state = if event["registered"] != true {
                    AccountState::Error { message: UNREGISTERED.into() }
                } else if event["running"] == true {
                    AccountState::Online
                } else if event["held"] != true && event["reason"] == "open" {
                    AccountState::Error { message: ELSEWHERE.into() }
                } else {
                    AccountState::Connecting
                };
                self.host.account_state(ACCOUNT, state);
            }
            Some("chats") => self.take_chats(event["chats"].as_array().map_or(&[], Vec::as_slice)),
            Some("messages") => {
                for doc in event["messages"].as_array().into_iter().flatten() {
                    let known = self.known(doc);
                    let Some(message) = message_of(doc, known.as_ref()) else { continue };
                    let notify = known.is_none() && !message.outgoing && message.content != Content::Deleted;
                    self.host.upsert_message(message, notify);
                }
            }
            Some("gone") => {
                for id in event["chats"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    self.host.remove_chat(ACCOUNT, id);
                }
            }
            _ => {}
        }
    }

    /// One pipe from its opening to its end. Says why it could not be used.
    async fn session(&self) -> Result<()> {
        let hub = self.hub.upgrade().context("over")?;
        let mut child = crate::official::command("chats")?.stdin(Stdio::piped()).spawn().context("Could not start ARTON")?;
        let (mut stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (out, mut requests) = mpsc::unbounded_channel::<String>();
        let line = Arc::new(Line { out, waiting: Mutex::default(), last: AtomicUsize::new(0) });
        *lock(&hub.native.line) = Some(line.clone());
        if hub.native.views.load(Ordering::Acquire) > 0 {
            let _ = line.out.send(json!({"id": 0, "op": "yield"}).to_string());
        }
        let (tell, mut told) = mpsc::unbounded_channel::<Value>();
        let write = async {
            while let Some(request) = requests.recv().await {
                stdin.write_all(format!("{request}\n").as_bytes()).await?;
            }
            anyhow::Ok(())
        };
        let read = async {
            let (mut lines, mut any) = (BufReader::new(stdout).lines(), false);
            while let Some(text) = lines.next_line().await? {
                let doc: Value = serde_json::from_str(&text)?;
                ensure!(doc["v"] == 1, "not understood");
                if let Some(id) = doc["id"].as_u64() {
                    if let Some(tell) = lock(&line.waiting).remove(&id) {
                        let _ = tell.send(doc);
                    }
                } else if doc["event"].is_string() {
                    let _ = tell.send(doc);
                } else {
                    bail!(NO_ACCESS);
                }
                any = true;
            }
            ensure!(any, NO_ACCESS);
            anyhow::Ok(())
        };
        let work = async {
            // An older service of it does not answer, and the reader says so.
            if let Err(e) = self.begin().await {
                log::warn!("[native] reading the chats: {e:#}");
            }
            while let Some(event) = told.recv().await {
                self.news(&event);
            }
        };
        let result = tokio::select! {
            result = read => result,
            result = write => result,
            () = work => Ok(()),
            () = self.stop.notified() => Ok(()),
        };
        {
            let mut now = lock(&hub.native.line);
            if now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &line)) {
                *now = None;
            }
        }
        lock(&line.waiting).clear();
        // Its end is what tells ARTON to close the application.
        drop(stdin);
        if timeout(CLOSES, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        result
    }

    async fn run(self: Arc<Self>) {
        let mut pause = Duration::from_secs(5);
        while !self.over.load(Ordering::Acquire) {
            let begun = Instant::now();
            let result = self.session().await;
            if self.over.load(Ordering::Acquire) {
                return;
            }
            let state = match result {
                Ok(()) => AccountState::Connecting,
                Err(e) => {
                    log::warn!("[native] {e:#}");
                    AccountState::Error { message: e.to_string() }
                }
            };
            self.host.account_state(ACCOUNT, state);
            pause = if begun.elapsed() > Duration::from_secs(120) { Duration::from_secs(5) } else { (pause * 2).min(Duration::from_secs(300)) };
            let _ = timeout(pause, self.stop.notified()).await;
        }
    }
}

/// Puts a file of the application where the media of the account are.
fn bring(from: &Path, dir: &Path, name: &str) -> Result<PathBuf> {
    let meta = from.symlink_metadata()?;
    ensure!(meta.is_file(), "not a file");
    std::fs::create_dir_all(dir)?;
    let extension = from.extension().and_then(|e| e.to_str()).filter(|e| e.len() < 9 && e.bytes().all(|b| b.is_ascii_alphanumeric()));
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let target = dir.join(format!("{safe}.{}", extension.unwrap_or("bin")));
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let part = dir.join(format!("{safe}-{stamp}.part"));
    let done = std::fs::copy(from, &part).and_then(|_| std::fs::rename(&part, &target));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&part);
        return Err(e.into());
    }
    Ok(target)
}

#[async_trait]
impl Backend for Native {
    async fn connect(&self) -> Result<()> {
        let me = self.me.upgrade().context("over")?;
        let mut running = lock(&self.running);
        if running.is_none() && !self.over.load(Ordering::Acquire) {
            self.host.account_profile(ACCOUNT, "ARTON", Some("WhatsApp"));
            self.host.account_state(ACCOUNT, AccountState::Connecting);
            *running = Some(tokio::spawn(me.run()));
        }
        Ok(())
    }

    async fn disconnect(&self) {
        self.over.store(true, Ordering::Release);
        self.stop.notify_one();
        let running = lock(&self.running).take();
        if let Some(task) = running {
            let _ = task.await;
        }
    }

    /// The application stays registered: only what is here goes.
    async fn logout(&self) -> Result<()> {
        Ok(())
    }

    async fn send_text(&self, chat: &str, body: &str, _reply_to: Option<&str>) -> Result<String> {
        let answer = self.ask(json!({"op": "send", "chat": chat, "text": body}), SENT).await;
        match answer {
            Ok(answer) => words(&answer["message"]).ok_or_else(|| failed(fail::OTHER, NOT_CONFIRMED)),
            Err(e) => Err(match e.to_string().as_str() {
                CLOSED => failed(fail::OFFLINE, CLOSED),
                NOT_TAKEN => failed(fail::NOT_ALLOWED, NOT_TAKEN),
                _ => failed(fail::OTHER, NOT_CONFIRMED),
            }),
        }
    }

    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        let Outgoing::Text { body, .. } = item else { return Err(failed(fail::KIND_NOT_ALLOWED, TEXT_ONLY)) };
        let token = options.local_id.clone().unwrap_or_default();
        if let Some(id) = lock(&self.sent).get(&token) {
            return Ok(id.clone());
        }
        let id = self.send_text(chat, body, None).await?;
        if !token.is_empty() {
            lock(&self.sent).insert(token, id.clone());
        }
        Ok(id)
    }

    async fn send_media(&self, _chat: &str, _media: OutgoingMedia) -> Result<String> {
        Err(failed(fail::KIND_NOT_ALLOWED, TEXT_ONLY))
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        lock(&self.quiet).remove(chat);
        self.ask(json!({"op": "read", "chat": chat}), SENT).await.map(|_| ())
    }

    async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
        let until = self.host.get_chat(ACCOUNT, chat).map_or(0, |c| c.last_ts);
        lock(&self.quiet).insert(chat.to_string(), until);
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        for _ in 0..PAGES {
            let (docs, more) = self.page(chat, self.oldest(chat), limit).await?;
            let (oldest, count, here) = self.take_page(&docs);
            if let Some(place) = oldest {
                self.reached(chat, place);
            }
            if !more || oldest.is_none() || here < count {
                return Ok(more && oldest.is_some());
            }
        }
        Ok(true)
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        let answer = self.ask(json!({"op": "media", "chat": chat, "message": message}), ANSWER).await?;
        let from = PathBuf::from(answer["path"].as_str().ok_or_else(|| anyhow!(NOT_HERE_YET))?);
        let (dir, name) = (self.host.media_dir(ACCOUNT), message.to_string());
        let path = tokio::task::spawn_blocking(move || bring(&from, &dir, &name)).await??;
        let path = path.to_string_lossy().into_owned();
        if let Some(mut stored) = self.host.get_message(ACCOUNT, chat, message)
            && let Content::Media(media) = &mut stored.content
        {
            media.path = Some(path.clone());
            self.host.upsert_message(stored, false);
        }
        Ok(path)
    }

    fn caps(&self) -> Vec<String> {
        vec![cap::SEND_TEXT.into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_told_with_what_can_be_done_in_it() {
        let doc = json!({"id": "1@g.us", "name": "Hikers", "group": true, "archived": true, "unread": 3, "marked": false, "ts": 40});
        let old = Chat { pinned: true, avatar: Some("/a".into()), ..Chat::default() };
        let chat = chat_of(&doc, Some(old), None).unwrap();
        assert_eq!((chat.id.as_str(), chat.kind, chat.unread, chat.archived, chat.pinned), ("1@g.us", ChatKind::Group, 3, true, true));
        assert_eq!(chat.caps, Some(vec![cap::SEND_TEXT.to_string()]));
        // Read here without telling, until somebody writes again.
        assert_eq!(chat_of(&doc, None, Some(40)).unwrap().unread, 0);
        assert_eq!(chat_of(&doc, None, Some(39)).unwrap().unread, 3);
        assert!(chat_of(&json!({"name": "x"}), None, None).is_none());
    }

    #[test]
    fn a_message_is_told_as_the_application_has_it() {
        let doc = |more: Value| {
            let mut doc = json!({"id": "m", "chat": "c", "mine": false, "sender": "s", "name": "Ana", "ts": 5, "kind": "text", "text": "hi",
                "reply": "", "reactions": [["👍", 2, true], ["", 1, false]], "edited": true});
            doc.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            message_of(&doc, None)
        };
        let text = doc(json!({})).unwrap();
        assert!(text.edited && !text.outgoing && text.reply_to.is_none());
        assert_eq!((text.reactions.len(), text.reactions[0].count), (1, 2));
        // Never one of ours that is still to be sent.
        assert_eq!(doc(json!({"mine": true, "status": "pending"})).unwrap().status, Delivery::Sent);
        assert!(matches!(doc(json!({"kind": "once"})).unwrap().content, Content::Unsupported { .. }));
        assert!(doc(json!({"kind": "album"})).is_none());
        let image = doc(json!({"kind": "image", "here": false, "size": 9})).unwrap();
        let state = |m: &Message| match &m.content { Content::Media(m) => (m.state, m.path.clone()), _ => panic!() };
        assert_eq!(state(&image), (MediaState::Declined, None));
        let now = json!({"id": "m", "chat": "c", "ts": 5, "kind": "image", "here": true});
        assert_eq!(state(&message_of(&now, Some(&image)).unwrap()), (MediaState::Remote, None));
        let mut kept = image;
        if let Content::Media(media) = &mut kept.content { (media.path, media.state) = (Some("/p".into()), MediaState::Remote); }
        assert_eq!(state(&message_of(&now, Some(&kept)).unwrap()), (MediaState::Remote, Some("/p".into())));
    }

    #[test]
    fn a_file_is_brought_under_a_name_of_its_own() {
        let dir = crate::stickers::tests::folder("native-media");
        let from = dir.join("a.jpg");
        std::fs::write(&from, b"abc").unwrap();
        let path = bring(&from, &dir.join("media"), "../3E/B0").unwrap();
        assert_eq!(path, dir.join("media/___3E_B0.jpg"));
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        std::os::unix::fs::symlink(&from, dir.join("link")).unwrap();
        assert!(bring(&dir.join("link"), &dir, "x").is_err());
    }
}
