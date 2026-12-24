//! What the daemon asks of a Telegram account.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use async_trait::async_trait;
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
use crate::{background, convert, dialogs, errors, media, mirror, stickers, updates};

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

/// The message that carries a file.
fn media_request(
    peer: tl::enums::InputPeer,
    media: tl::enums::InputMedia,
    caption: &str,
    reply_to: Option<tl::enums::InputReplyTo>,
) -> tl::functions::messages::SendMedia {
    tl::functions::messages::SendMedia {
        silent: false,
        background: false,
        clear_draft: false,
        noforwards: false,
        update_stickersets_order: false,
        invert_media: false,
        allow_paid_floodskip: false,
        peer,
        reply_to,
        media,
        message: caption.to_string(),
        random_id: random_id(),
        reply_markup: None,
        entities: None,
        schedule_date: None,
        schedule_repeat_period: None,
        send_as: None,
        quick_reply_shortcut: None,
        effect: None,
        allow_paid_stars: None,
        suggested_post: None,
    }
}

fn edit_request(peer: tl::enums::InputPeer, id: i32, body: &str) -> tl::functions::messages::EditMessage {
    tl::functions::messages::EditMessage {
        no_webpage: false,
        invert_media: false,
        peer,
        id,
        message: Some(body.to_string()),
        media: None,
        reply_markup: None,
        entities: None,
        schedule_date: None,
        schedule_repeat_period: None,
        quick_reply_shortcut_id: None,
        rich_message: None,
    }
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

    /// The connection a send needs, or word of when there may be one.
    fn link(&self) -> Result<Arc<Link>> {
        self.shared.online().map_err(|_| errors::no_connection(self.shared.next_attempt()))
    }

    async fn text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let id = chat_id(chat)?;
        let link = self.link()?;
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
        let answer = link.call_now(&request).await?;
        let sent = self.settle(&answer, random)?;
        match &sent.message {
            Some(message) => updates::keep_sent(&self.shared, message, None),
            None => self.keep_short(id, &sent, body, reply_to),
        }
        Ok(sent.id.to_string())
    }

    async fn media(&self, chat: &str, media: &OutgoingMedia) -> Result<String> {
        let id = chat_id(chat)?;
        let link = self.link()?;
        let peer = self.shared.input(id)?;
        let reply_to = Self::reply(media.reply_to.as_deref())?;
        // What fails before the message leaves cannot make it arrive twice.
        let unsent = |e| errors::of_upload(e, now_ms());
        let mut sticker = None;
        let (answer, random) = if media.kind == MediaKind::Sticker {
            let carry = |file| media_request(peer.clone(), file, "", reply_to.clone());
            let bound = media.local_id.as_deref().map(|local| (id, local));
            let mut outgoing =
                stickers::outgoing(&self.shared, &link, &media.path, true, bound).await.map_err(unsent)?;
            let mut request = carry(outgoing.media.clone());
            let mut result = link.call_now(&request).await;
            if let (Err(e), Some(doc)) = (&result, outgoing.doc)
                && (e.is("FILE_REFERENCE_*") || e.is("MEDIA_EMPTY"))
            {
                outgoing =
                    stickers::outgoing_again(&self.shared, &link, &media.path, doc, bound).await.map_err(unsent)?;
                request = carry(outgoing.media.clone());
                result = link.call_now(&request).await;
            }
            sticker = Some(outgoing);
            (result?, request.random_id)
        } else {
            let file = media::outgoing(&self.shared, &link, id, media).await.map_err(unsent)?;
            let request = media_request(peer, file, media.caption.as_deref().unwrap_or_default(), reply_to);
            (link.call_now(&request).await?, request.random_id)
        };

        let sent = self.settle(&answer, random)?;
        let message = sent.message.as_ref().ok_or_else(errors::unconfirmed)?;
        if let (Some(sticker), tl::enums::Message::Message(m)) = (&sticker, message) {
            let kept = stickers::sent(&self.shared, sticker, m.media.as_ref(), &media.path);
            check("saving a sticker", kept);
        }
        updates::keep_sent(&self.shared, message, Some(media.path.clone()));
        Ok(sent.id.to_string())
    }

    /// Tells a chat what the user is doing there. One that comes late is
    /// wrong, so it does not wait for the server.
    async fn act(&self, chat: &str, action: tl::enums::SendMessageAction) -> Result<()> {
        let id = chat_id(chat)?;
        let Ok(link) = self.shared.online() else { return Ok(()) };
        if id == self.shared.me() || self.shared.peer(id).is_some_and(|p| p.kind == peers::Kind::Channel) {
            return Ok(());
        }
        let peer = self.shared.input(id)?;
        link.call_now(&tl::functions::messages::SetTyping { peer, top_msg_id: None, action }).await.map_err(explain)?;
        Ok(())
    }

    /// Learns the people an answer mentions and finds the sent message in it.
    fn settle(&self, answer: &tl::enums::Updates, random: i64) -> Result<Sent> {
        self.shared.learn_from(answer);
        find_sent(answer, random).ok_or_else(errors::unconfirmed)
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
                order: i64::from(sent.id),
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

    fn features(&self) -> Features {
        Features {
            played: true,
            reply_media: true,
            edit: true,
            delete: true,
            recording: true,
            download_progress: true,
            upload_progress: true,
            copies_apart: true,
            ..Features::default()
        }
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        self.text(chat, body, reply_to).await.map_err(|e| errors::of_send(e, now_ms()))
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        self.media(chat, &media).await.map_err(|e| errors::of_send(e, now_ms()))
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        let (chat, id) = (chat_id(chat)?, message_id(message)?);
        let request = edit_request(self.shared.input(chat)?, id, body);
        match self.shared.online()?.call(&request).await {
            Ok(answer) => updates::keep_edit(&self.shared, chat, id, body, &answer),
            // It says so already.
            Err(e) if e.is("MESSAGE_NOT_MODIFIED") => {}
            Err(e) => return Err(explain(e)),
        }
        Ok(())
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        let (chat, id) = (chat_id(chat)?, message_id(message)?);
        let link = self.shared.online()?;
        let result = match self.shared.input_channel(chat)? {
            Some(channel) => link.call(&tl::functions::channels::DeleteMessages { channel, id: vec![id] }).await,
            None => link.call(&tl::functions::messages::DeleteMessages { revoke: true, id: vec![id] }).await,
        };
        result.map_err(explain)?;
        // Who asks for it gets no news of it.
        updates::deleted(&self.shared, Some(chat), &[id]);
        Ok(())
    }

    async fn mark_played(&self, chat: &str, message: &str) -> Result<()> {
        let (chat, id) = (chat_id(chat)?, message_id(message)?);
        let link = self.shared.online()?;
        let result = match self.shared.input_channel(chat)? {
            Some(channel) => {
                link.call(&tl::functions::channels::ReadMessageContents { channel, id: vec![id] }).await.map(|_| ())
            }
            None => link.call(&tl::functions::messages::ReadMessageContents { id: vec![id] }).await.map(|_| ()),
        };
        result.map_err(explain)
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
        updates::apply(&self.shared, &answer, |u| matches!(u, tl::enums::Update::MessageReactions(_)));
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
        self.act(chat, if active { A::SendMessageTypingAction } else { A::SendMessageCancelAction }).await
    }

    async fn set_recording(&self, chat: &str, active: bool) -> Result<()> {
        use tl::enums::SendMessageAction as A;
        self.act(chat, if active { A::SendMessageRecordAudioAction } else { A::SendMessageCancelAction }).await
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let link = self.shared.online()?;
        dialogs::older(&self.shared, &link, chat_id(chat)?, limit).await
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        media::fetch(&self.shared, chat_id(chat)?, message_id(message)?).await.map_err(errors::or_wait)
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.shared.star_sticker(file, favorite).await
    }

    async fn mirror_sticker(&self, file: &Path, keywords: &[String]) -> Result<()> {
        mirror::add(&self.shared, &*self.shared.online()?, file, keywords).await.map_err(errors::or_wait)
    }

    async fn unmirror_sticker(&self, file: &Path) -> Result<()> {
        mirror::remove(&self.shared, &*self.shared.online()?, file).await.map_err(errors::or_wait)
    }
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::{Host, SendFailed};

    use super::*;
    use crate::tests::{Daemon, doc, document_media, reaction_list, scratch, supergroup, text, user};

    /// The backend of an account that is signed in and has no connection.
    fn offline(name: &str) -> (crate::tests::Scratch, Arc<Daemon>, Telegram) {
        let dir = scratch(name);
        let host = Daemon::at(&dir);
        let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
        telegram.shared.signed_in_as(&user(1, "Me").into()).unwrap();
        telegram.shared.learn(&[user(5, "Ana").into()], &[supergroup(9, "Trip").into()]);
        (dir, host, telegram)
    }

    #[tokio::test]
    async fn the_account_tells_what_it_can_do() {
        let (_dir, _host, telegram) = offline("features");
        let expected = Features {
            played: true,
            reply_media: true,
            edit: true,
            delete: true,
            recording: true,
            download_progress: true,
            upload_progress: true,
            copies_apart: true,
            ..Features::default()
        };
        assert_eq!(telegram.features(), expected);
        assert!(!telegram.features().mute && !telegram.features().details);
    }

    #[tokio::test]
    async fn a_send_without_connection_says_when_the_next_try_is() {
        let (_dir, _host, telegram) = offline("no-connection");
        let failed = |e: anyhow::Error| {
            let failed = e.downcast_ref::<SendFailed>().unwrap().clone();
            (failed.code, failed.retry_at, failed.detail.unwrap())
        };
        let told = |at| (fail::OFFLINE, at, "Telegram is offline".to_string());
        // Nothing is planned while the first one is being opened.
        assert_eq!(failed(telegram.send_text("5", "hi", None).await.unwrap_err()), told(None));
        telegram.shared.set_next_attempt(Some(1_700_000_000_000));
        let file = OutgoingMedia {
            kind: MediaKind::File,
            path: "/nowhere".into(),
            mime: None,
            caption: None,
            duration_ms: None,
            waveform: Vec::new(),
            reply_to: None,
            local_id: None,
            entities: Vec::new(),
            motion_path: None,
            quality: Default::default(),
            gif: false,
            round: false,
            view_once: false,
            spoiler: false,
        };
        assert_eq!(failed(telegram.send_text("5", "hi", None).await.unwrap_err()), told(Some(1_700_000_000_000)));
        assert_eq!(failed(telegram.send_media("5", file).await.unwrap_err()), told(Some(1_700_000_000_000)));
        // What will never work does not wait for a connection.
        assert_eq!(failed(telegram.send_text("0", "hi", None).await.unwrap_err()).0, fail::OTHER);
        // Notices are worth nothing later.
        telegram.set_recording("5", true).await.unwrap();
        assert!(telegram.edit_text("5", "10", "hi").await.is_err());
        assert!(telegram.delete_message("5", "10").await.is_err());
        assert!(telegram.mark_played("5", "10").await.is_err());
    }

    #[tokio::test]
    async fn a_text_confirmed_by_its_number_alone_keeps_its_place() {
        let (_dir, host, telegram) = offline("short");
        let answer = tl::types::UpdateShortSentMessage {
            out: true,
            id: 12,
            pts: 1,
            pts_count: 1,
            date: 1_700_000_000,
            media: None,
            entities: None,
            ttl_period: None,
        };
        let sent = telegram.settle(&answer.into(), 1).unwrap();
        telegram.keep_short(5, &sent, "hi", Some("10"));
        let kept = host.get_message("", "5", "12").unwrap();
        assert_eq!((kept.order, kept.reply_to.as_deref(), kept.status), (12, Some("10"), Delivery::Sent));
        // Taken, but nobody knows as what.
        let e = telegram.settle(&tl::enums::Updates::TooLong, 1).err().unwrap();
        assert_eq!(e.downcast_ref::<SendFailed>().unwrap().code, fail::UNCONFIRMED);
    }

    #[test]
    fn reply_reaches_send_file() {
        let request = |reply_to: Option<&str>| {
            let reply_to = Telegram::reply(reply_to).unwrap();
            media_request(tl::enums::InputPeer::PeerSelf, tl::enums::InputMedia::Empty, "look", reply_to)
        };
        let Some(tl::enums::InputReplyTo::Message(to)) = request(Some("10")).reply_to else { panic!() };
        assert_eq!(to.reply_to_msg_id, 10);
        let plain = request(None);
        assert!(plain.reply_to.is_none() && plain.message == "look");
        assert_ne!(plain.random_id, request(None).random_id);
        assert!(Telegram::reply(Some("local-1")).is_err());
    }

    #[tokio::test]
    async fn an_edit_shows_what_the_server_made_of_it() {
        let (_dir, host, telegram) = offline("edit");
        let shared = &telegram.shared;
        let mut own = text(10, 5, "helo");
        own.out = true;
        updates::keep_sent(shared, &own.clone().into(), None);
        let request = edit_request(shared.input(5).unwrap(), 10, "hello");
        assert_eq!((request.id, request.message.as_deref(), request.media), (10, Some("hello"), None));

        own.message = "hello".into();
        own.edit_date = Some(1_700_000_100);
        let edit = tl::types::UpdateEditMessage { message: own.into(), pts: 1, pts_count: 1 };
        let answer = |updates| {
            tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 }.into()
        };
        updates::keep_edit(shared, 5, 10, "ignored", &answer(vec![edit.into()]));
        let shown = || host.get_message("", "5", "10").unwrap();
        assert_eq!((shown().content, shown().edited), (Content::Text { body: "hello".into() }, true));
        // An answer that speaks of something else.
        let other = tl::types::UpdateMessageReactions {
            peer: tl::types::PeerUser { user_id: 5 }.into(),
            msg_id: 10,
            top_msg_id: None,
            saved_peer_id: None,
            reactions: reaction_list(false, Vec::new()),
        };
        updates::keep_edit(shared, 5, 10, "hello!", &answer(vec![other.into()]));
        assert_eq!(shown().content, Content::Text { body: "hello!".into() });
        // Under a file the text is its caption, and the file stays.
        let mut film = text(11, 5, "old");
        film.media = Some(document_media(doc(4, "video/mp4", Vec::new())));
        updates::keep_sent(shared, &film.into(), None);
        updates::keep_edit(shared, 5, 11, "new", &answer(Vec::new()));
        let Content::Media(info) = host.get_message("", "5", "11").unwrap().content else { panic!() };
        assert_eq!((info.caption.as_deref(), info.mime.as_str()), (Some("new"), "video/mp4"));
    }

    #[tokio::test]
    async fn channels_are_asked_in_their_own_way() {
        let (_dir, _host, telegram) = offline("channels");
        let shared = &telegram.shared;
        for id in [5, 1, -7] {
            assert!(shared.input_channel(id).unwrap().is_none(), "{id}");
        }
        let Some(tl::enums::InputChannel::Channel(c)) = shared.input_channel(peers::channel(9)).unwrap() else {
            panic!()
        };
        assert_eq!((c.channel_id, c.access_hash), (9, 90));
        // One nobody told about must not be taken for another kind of chat,
        // where the same number is another message.
        assert!(shared.input_channel(peers::channel(8)).is_err());
    }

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
