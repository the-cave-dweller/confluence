//! What the daemon asks of a WhatsApp account.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use confluence_core::backend::{Backend, HostRef};
use confluence_core::model::*;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whatsapp_rust::DeregistrationOutcome;
use whatsapp_rust::prelude::{SendOptions, *};
use whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info;
use whatsapp_rust::waproto::codec;

use crate::convert::{self, Action};
use crate::session::{Session, flush_receipts};
use crate::shared::{Shared, check, now_ms};
use crate::store::{Entry, ME, SideStore};
use crate::worker::{self, Job};
use crate::{background, jid, media, stickers};

/// How long the phone gets to answer a request for older messages.
const HISTORY_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Whatsapp {
    shared: Arc<Shared>,
    session: Session,
    errands: JoinHandle<()>,
}

impl Whatsapp {
    pub fn new(host: HostRef, account: &str) -> Result<Self> {
        let dir = host.data_dir(account);
        std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
        let store = SideStore::open(&dir.join("confluence-index.db")).context("opening the message index")?;
        let (jobs, work) = async_channel::unbounded();
        let (errands, todo) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(host, account, store, jobs, errands));
        worker::start(shared.clone(), work).context("starting the event thread")?;
        let errands = tokio::spawn(background::run(Arc::downgrade(&shared), todo));
        Ok(Whatsapp { session: Session::new(shared.clone()), shared, errands })
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    fn chat_jid(chat: &str) -> Result<Jid> {
        jid::parse(chat).with_context(|| format!("not a WhatsApp chat: {chat}"))
    }

    /// Sends a message and files it as the account's own.
    async fn send(&self, chat: &str, message: wa::Message, path: Option<String>) -> Result<String> {
        let to = Self::chat_jid(chat)?;
        let client = self.shared.online()?;
        self.session.user_active();
        let id = client.generate_message_id();
        let mut options = SendOptions::default().with_message_id(id);
        let timer = self.shared.store.timer(chat)?;
        if timer > 0 {
            options = options.with_ephemeral_expiration(timer);
        }
        let sent = client.send(SendRequest::new(&to, message).with_options(options)).await?;
        let id = sent.message_id.to_string();

        let Action::Show(mut body) = convert::action(&sent.message) else { return Ok(id) };
        if let Content::Media(m) = &mut body.content {
            m.path = path;
        }
        let entry = Entry {
            chat: chat.to_string(),
            id: id.clone(),
            wire_chat: jid::bare(&to),
            sender: self.shared.me().pn.unwrap_or_default(),
            from_me: true,
            ts: now_ms(),
            unread: false,
            proto: body.proto.clone(),
        };
        self.shared.store.add(std::slice::from_ref(&entry))?;
        // A receipt can overtake the answer to the send.
        let status = self.shared.store.delivery(chat, &id, self.shared.recipients(chat))?;
        self.shared.update_chat(chat, |_| {});
        self.shared.host.upsert_message(self.shared.compose(&entry, *body, status), false);
        Ok(id)
    }

    /// Keeps the keys of a sticker sent from here: starring it needs them.
    async fn remember_sent_sticker(&self, chat: &str, id: &str, path: &str) {
        let entry = check("reading a message", self.shared.store.entry(chat, id));
        let message = entry.and_then(|e| codec::message_decode(&e.proto?).ok());
        let Some(mut record) = message.and_then(|m| stickers::from_message(&m, now_ms())) else { return };
        // A converted picture is not the file that was sent.
        let same = tokio::fs::read(path).await.is_ok_and(|bytes| stickers::file_hash(&bytes) == record.hash);
        record.path = same.then(|| path.to_string());
        // The daemon counts this use itself.
        check("saving a sticker", self.shared.store.note_sticker(&record));
    }

    /// Context that makes a message a reply to `id`.
    fn quote(&self, chat: &str, id: &str) -> Result<Option<wa::ContextInfo>> {
        let Some(entry) = self.shared.store.entry(chat, id)? else { return Ok(None) };
        let quoted = match (&entry.proto, self.shared.host.get_message(&self.shared.account, chat, id)) {
            (Some(proto), _) => codec::message_decode(proto).map_err(|e| anyhow::anyhow!("stored message: {e}"))?,
            (None, Some(m)) => wa::Message::text(match m.content {
                Content::Text { body } => body,
                other => other.preview(),
            }),
            (None, None) => return Ok(None),
        };
        let to = Self::chat_jid(chat)?;
        let sender = Self::chat_jid(&entry.sender)?;
        Ok(Some(build_quote_context_with_info(id, &sender, &to, &to, &quoted)))
    }
}

impl Drop for Whatsapp {
    fn drop(&mut self) {
        // The worker holds the shared state, so closing the channel by
        // dropping it would never happen.
        let _ = self.shared.jobs.try_send(Job::Stop);
        self.errands.abort();
    }
}

#[async_trait]
impl Backend for Whatsapp {
    async fn connect(&self) -> Result<()> {
        self.session.start(false, None).await
    }

    async fn disconnect(&self) {
        self.shared.calls.hang_up_all(&self.shared).await;
        self.session.stop().await;
        self.shared.state(AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        self.shared.calls.hang_up_all(&self.shared).await;
        let report = self.shared.online()?.logout().await;
        self.session.stop().await;
        match report.deregistration {
            DeregistrationOutcome::Confirmed => Ok(()),
            DeregistrationOutcome::Failed { source } => {
                bail!("WhatsApp did not confirm the logout, unlink the device on the phone: {source}")
            }
            _ => bail!("could not log out, unlink the device on the phone"),
        }
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let context = match reply_to {
            Some(id) => self.quote(chat, id)?,
            None => None,
        };
        let message = match context {
            Some(c) => wa::Message::text_with_context(body, c),
            None => wa::Message::text(body),
        };
        self.send(chat, message, None).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let client = self.shared.online()?;
        let message = media::outgoing(&client, &media).await?;
        let id = self.send(chat, message, Some(media.path.clone())).await?;
        if media.kind == MediaKind::Sticker {
            self.remember_sent_sticker(chat, &id, &media.path).await;
        }
        Ok(id)
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let entry = self.shared.store.entry(chat, message)?.context("no such message")?;
        let wire = Self::chat_jid(&entry.wire_chat)?;
        let sender = jid::parse(&entry.sender);
        let client = self.shared.online()?;
        self.session.user_active();
        let target = MessageRef::new(&wire, MessageId::new(message)?, sender.as_ref(), entry.from_me)?;
        client.send_reaction(&target, emoji).await?;
        self.shared.reaction(chat, message, ME, emoji);
        Ok(())
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        self.shared.store.mark_read(chat, Timestamp::MAX, true)?;
        self.session.user_active();
        // Without network they go out with the next connection.
        flush_receipts(&self.shared).await;
        Ok(())
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        let to = Self::chat_jid(chat)?;
        let Ok(client) = self.shared.online() else { return Ok(()) };
        self.session.user_active();
        if active {
            client.chatstate().send_composing(&to).await?;
        } else {
            client.chatstate().send_paused(&to).await?;
        }
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let Some(oldest) = self.shared.store.oldest(chat)? else { return Ok(false) };
        let wire = Self::chat_jid(&oldest.wire_chat)?;
        let client = self.shared.online()?;
        let request = client.generate_message_id();
        // Registered first: the phone may answer before the call returns.
        let answer = self.shared.await_history(request.as_str());
        let asked = client
            .fetch_message_history_with_id(
                &wire,
                &oldest.id,
                oldest.from_me,
                // Despite the parameter's name the phone expects seconds.
                oldest.ts / 1000,
                limit.clamp(1, 200) as i32,
                &request,
            )
            .await;
        if let Err(e) = asked {
            self.shared.forget_history(request.as_str());
            return Err(e.into());
        }
        match tokio::time::timeout(HISTORY_TIMEOUT, answer).await {
            Ok(Ok(more)) => Ok(more),
            _ => {
                self.shared.forget_history(request.as_str());
                bail!("the phone did not answer; it has to be online to send older messages")
            }
        }
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        media::fetch(&self.shared, chat, message).await
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.shared.star_sticker(file, favorite).await
    }

    async fn call(&self, action: CallAction) -> Result<Option<String>> {
        self.session.user_active();
        self.shared.calls.clone().act(&self.shared, action).await
    }
}
