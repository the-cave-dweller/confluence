//! What the daemon asks of a Telegram account.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use confluence_core::backend::{Backend, HostRef};
use confluence_core::model::*;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::link::{Link, explain, random_id};
use crate::peers;
use crate::session::{Session, log_out};
use crate::shared::{Shared, chat_id, check, message_id, now_ms};
use crate::store::{Entry, SideStore};
use crate::{background, convert, dialogs, media, mirror, stickers, updates};

pub struct Telegram {
    shared: Arc<Shared>,
    session: Session,
    lanes: [JoinHandle<()>; 2],
}

/// What came out of sending something.
struct Sent {
    id: i32,
    /// The message as the server stored it, unless it only gave its number.
    message: Option<tl::enums::Message>,
    date: i32,
}

/// Finds the message sent with `random` among the changes it caused.
fn find_sent(answer: &tl::enums::Updates, random: i64) -> Option<Sent> {
    use tl::enums::{Update as U, Updates as A};
    let updates = match answer {
        A::UpdateShortSentMessage(s) => return Some(Sent { id: s.id, message: None, date: s.date }),
        A::Updates(u) => &u.updates,
        A::Combined(u) => &u.updates,
        _ => return None,
    };
    let id = updates.iter().find_map(|u| match u {
        U::MessageId(u) if u.random_id == random => Some(u.id),
        _ => None,
    })?;
    let message = updates.iter().find_map(|u| {
        let message = match u {
            U::NewMessage(u) => &u.message,
            U::NewChannelMessage(u) => &u.message,
            _ => return None,
        };
        matches!(message, tl::enums::Message::Message(m) if m.id == id).then(|| message.clone())
    });
    Some(Sent { id, message, date: 0 })
}

impl Telegram {
    pub fn new(host: HostRef, account: &str) -> Result<Self> {
        let dir = host.data_dir(account);
        std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
        let store = SideStore::open(&dir.join("telegram.db")).context("opening the Telegram session")?;
        let (errands, todo) = mpsc::unbounded_channel();
        let (sticker_errands, sticker_todo) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(host, account, store, errands, sticker_errands));
        let lanes = [
            tokio::spawn(background::run(shared.clone(), todo)),
            tokio::spawn(stickers::run(shared.clone(), sticker_todo)),
        ];
        Ok(Telegram { session: Session::new(shared.clone()), shared, lanes })
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    fn reply(id: Option<&str>) -> Result<Option<tl::enums::InputReplyTo>> {
        let Some(id) = id else { return Ok(None) };
        let reply = tl::types::InputReplyToMessage {
            reply_to_msg_id: message_id(id)?,
            top_msg_id: None,
            reply_to_peer_id: None,
            quote_text: None,
            quote_entities: None,
            quote_offset: None,
            monoforum_peer_id: None,
            todo_item_id: None,
            poll_option: None,
            quote_rich: None,
        };
        Ok(Some(reply.into()))
    }

    async fn send_file(
        &self,
        link: &Link,
        peer: &tl::enums::InputPeer,
        media: tl::enums::InputMedia,
        caption: &str,
    ) -> Result<(tl::enums::Updates, i64), InvocationError> {
        let random = random_id();
        let request = tl::functions::messages::SendMedia {
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: peer.clone(),
            reply_to: None,
            media,
            message: caption.to_string(),
            random_id: random,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        Ok((link.call(&request).await?, random))
    }

    /// Learns the people an answer mentions and finds the sent message in it.
    fn settle(&self, answer: &tl::enums::Updates, random: i64) -> Result<Sent> {
        match answer {
            tl::enums::Updates::Updates(u) => self.shared.learn(&u.users, &u.chats),
            tl::enums::Updates::Combined(u) => self.shared.learn(&u.users, &u.chats),
            _ => {}
        }
        find_sent(answer, random).context("Telegram did not confirm the message")
    }

    /// Stores a text the server only gave a number to.
    fn keep_short(&self, chat: i64, sent: &Sent, body: &str, reply_to: Option<&str>) {
        let shared = &self.shared;
        let me = shared.me();
        let entry = Entry { chat, id: sent.id, out: true, media: None };
        check("saving a message", shared.store.add(&[entry]));
        let read = chat == me || sent.id <= check("reading a chat", shared.store.chat(chat)).read_out;
        shared.update_chat(chat, |_| {});
        shared.host.upsert_message(
            Message {
                account: shared.account.clone(),
                chat: chat.to_string(),
                id: sent.id.to_string(),
                sender: me.to_string(),
                sender_name: shared.peer(me).map(|p| p.name).unwrap_or_default(),
                outgoing: true,
                ts: if sent.date > 0 { i64::from(sent.date) * 1000 } else { now_ms() },
                content: Content::Text { body: body.to_string() },
                reply_to: reply_to.map(str::to_string),
                reactions: Vec::new(),
                status: if read { Delivery::Read } else { Delivery::Sent },
                edited: false,
                played: false,
                error: None,
                mention: false,
                order: 0,
                replaces: None,
                ..Default::default()
            },
            false,
        );
    }
}

impl Drop for Telegram {
    fn drop(&mut self) {
        self.lanes.iter().for_each(JoinHandle::abort);
    }
}

#[async_trait]
impl Backend for Telegram {
    async fn connect(&self) -> Result<()> {
        self.session.start().await
    }

    async fn disconnect(&self) {
        self.session.stop().await;
        self.shared.state(AccountState::Offline);
    }

    async fn logout(&self) -> Result<()> {
        let link = self.shared.online()?;
        let result = log_out(&self.shared, &link).await;
        self.session.stop().await;
        result
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let id = chat_id(chat)?;
        let link = self.shared.online()?;
        let random = random_id();
        let request = tl::functions::messages::SendMessage {
            no_webpage: false,
            silent: false,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: self.shared.input(id)?,
            reply_to: Self::reply(reply_to)?,
            message: body.to_string(),
            random_id: random,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: None,
        };
        let answer = link.call(&request).await.map_err(explain)?;
        let sent = self.settle(&answer, random)?;
        match &sent.message {
            Some(message) => updates::keep_sent(&self.shared, message, None),
            None => self.keep_short(id, &sent, body, reply_to),
        }
        Ok(sent.id.to_string())
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let id = chat_id(chat)?;
        let link = self.shared.online()?;
        let peer = self.shared.input(id)?;
        let caption = media.caption.as_deref().unwrap_or_default();
        let mut sticker = None;
        let (answer, random) = if media.kind == MediaKind::Sticker {
            let mut outgoing = stickers::outgoing(&self.shared, &link, &media.path, true).await?;
            let mut result = self.send_file(&link, &peer, outgoing.media.clone(), "").await;
            if let (Err(e), Some(doc)) = (&result, outgoing.doc)
                && (e.is("FILE_REFERENCE_*") || e.is("MEDIA_EMPTY"))
            {
                outgoing = stickers::outgoing_again(&self.shared, &link, &media.path, doc).await?;
                result = self.send_file(&link, &peer, outgoing.media.clone(), "").await;
            }
            sticker = Some(outgoing);
            result
        } else {
            let file = media::outgoing(&link, &media).await?;
            self.send_file(&link, &peer, file, caption).await
        }
        .map_err(explain)?;

        let sent = self.settle(&answer, random)?;
        let Some(message) = &sent.message else { bail!("Telegram did not confirm the message") };
        if let (Some(sticker), tl::enums::Message::Message(m)) = (&sticker, message) {
            let kept = stickers::sent(&self.shared, sticker, m.media.as_ref(), &media.path);
            check("saving a sticker", kept);
        }
        updates::keep_sent(&self.shared, message, Some(media.path.clone()));
        Ok(sent.id.to_string())
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let request = tl::functions::messages::SendReaction {
            big: false,
            add_to_recent: false,
            peer: self.shared.input(chat_id(chat)?)?,
            msg_id: message_id(message)?,
            reaction: Some(convert::reaction(emoji)),
        };
        let answer = self.shared.online()?.call(&request).await.map_err(explain)?;
        // Shown right away; the same news also comes with the others.
        if let tl::enums::Updates::Updates(u) = &answer {
            self.shared.learn(&u.users, &u.chats);
            let reactions = u.updates.iter().filter(|u| matches!(u, tl::enums::Update::MessageReactions(_)));
            reactions.for_each(|u| updates::handle(&self.shared, u));
        }
        Ok(())
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        let id = chat_id(chat)?;
        self.shared.store.owe_read(id)?;
        // Without network it goes out with the next connection.
        let Ok(link) = self.shared.online() else { return Ok(()) };
        let told = match dialogs::flush_reads(&self.shared, &link).await {
            Ok(()) => dialogs::unmark(&self.shared, &link, id).await,
            failed => failed,
        };
        if let Err(e) = told {
            log::info!("[telegram] marking a chat as read has to wait: {e:#}");
        }
        Ok(())
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        use tl::enums::SendMessageAction as A;
        let id = chat_id(chat)?;
        let Ok(link) = self.shared.online() else { return Ok(()) };
        if id == self.shared.me() || self.shared.peer(id).is_some_and(|p| p.kind == peers::Kind::Channel) {
            return Ok(());
        }
        let action = if active { A::SendMessageTypingAction } else { A::SendMessageCancelAction };
        let peer = self.shared.input(id)?;
        link.call(&tl::functions::messages::SetTyping { peer, top_msg_id: None, action }).await.map_err(explain)?;
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let link = self.shared.online()?;
        dialogs::older(&self.shared, &link, chat_id(chat)?, limit).await
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        media::fetch(&self.shared, chat_id(chat)?, message_id(message)?).await
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.shared.star_sticker(file, favorite).await
    }

    async fn mirror_sticker(&self, file: &Path, keywords: &[String]) -> Result<()> {
        mirror::add(&self.shared, &*self.shared.online()?, file, keywords).await
    }

    async fn unmirror_sticker(&self, file: &Path) -> Result<()> {
        mirror::remove(&self.shared, &*self.shared.online()?, file).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::text;

    #[test]
    fn the_sent_message_is_found_in_the_answer() {
        let new = |id| tl::types::UpdateNewMessage { message: text(id, 5, "x").into(), pts: 1, pts_count: 1 }.into();
        let number = |id, random_id| tl::types::UpdateMessageId { id, random_id }.into();
        let answer = tl::types::Updates {
            updates: vec![number(7, 1), number(8, 2), new(7), new(8)],
            users: Vec::new(),
            chats: Vec::new(),
            date: 0,
            seq: 0,
        }
        .into();
        let sent = find_sent(&answer, 2).unwrap();
        assert!(matches!(sent.message, Some(tl::enums::Message::Message(m)) if m.id == 8));
        assert!(find_sent(&answer, 3).is_none());
    }
}
