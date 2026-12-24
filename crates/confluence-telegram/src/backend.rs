//! What the daemon asks of a Telegram account.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Error, Result};
use async_trait::async_trait;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use grammers_tl_types::functions::messages::SendMedia;
use confluence_core::backend::{Backend, HostRef, MemberPage, SendFailed};
use confluence_core::model::*;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::ids::{ChatRef, MessageRef};
use crate::link::{Link, random_id};
use crate::outgoing::{self, Request, Said, Sent};
use crate::session::{Session, log_out};
use crate::shared::{Sending, Shared, chat_id, check, lock, message_id, now_ms};
use crate::store::{SideStore, Token};
use crate::{
    admin, albums, background, caps, contacts, create, dialogs, drafts, errors, focus, folders, forwards, invites,
    manage, media, members, messages, mirror, mute, packs, pages, replies, stickers, typing, updates, words,
};

/// Own messages asked for to find one whose answer got lost.
const LATEST: i32 = 20;

pub struct Telegram {
    shared: Arc<Shared>,
    session: Session,
    lanes: [JoinHandle<()>; 3],
}

/// A message on its way, as long as its request is under way.
pub struct Leaving<'a> {
    pub link: &'a Link,
    pub to: ChatRef,
    pub token: Token,
    pub options: &'a SendOptions,
    /// Where the drafts of the chat were when it left.
    pub draft: AtomicU64,
}

/// What was sent, for the time after the answer.
pub struct Carried {
    pub said: Said,
    /// The file it was made from.
    pub path: Option<String>,
    pub sticker: Option<stickers::Outgoing>,
}

type Answer = Result<tl::enums::Updates, InvocationError>;

impl Telegram {
    pub fn new(host: HostRef, account: &str) -> Result<Self> {
        let dir = host.data_dir(account);
        std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
        let store = SideStore::open(&dir.join("telegram.db"), account).context(words::SESSION_UNREADABLE)?;
        let (errands, todo) = mpsc::unbounded_channel();
        let (sticker_errands, sticker_todo) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(host, account, store, errands, sticker_errands));
        let lanes = [
            tokio::spawn(background::run(shared.clone(), todo)),
            tokio::spawn(stickers::run(shared.clone(), sticker_todo)),
            tokio::spawn(mute::run(shared.clone())),
        ];
        Ok(Telegram { session: Session::new(shared.clone()), shared, lanes })
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// The connection a send needs, or word of when there may be one.
    pub fn link(&self) -> Result<Arc<Link>> {
        self.shared.online().map_err(|_| errors::no_connection(self.shared.next_attempt()))
    }

    /// Sends one item. See the module `outgoing` for what holds for all of them.
    pub async fn deliver(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        let shared = &self.shared;
        let to = ChatRef::parse(chat)?;
        let of_file = match item {
            Outgoing::Media(media) => media.local_id.as_deref(),
            Outgoing::Text { .. } => None,
            // The daemon sends no other kind here, and has the sentence.
            _ => return Err(SendFailed { code: fail::KIND_NOT_ALLOWED, detail: None, retry_at: None }.into()),
        };
        let local_id = [of_file, options.local_id.as_deref()].into_iter().flatten().find(|id| !id.is_empty());
        // Asked again for something that is done.
        if let Some(id) = local_id
            && let Some(Token { sent_id: Some(sent), .. }) = shared.store.known_token(id)?
        {
            return Ok(sent);
        }
        let link = self.link()?;
        let token = match local_id {
            Some(id) => shared.store.token(id, 0, &to.to_string(), options.at, now_ms())?,
            // Nobody can ask for it again.
            None => Token { random_id: random_id(), chat: chat.into(), at: options.at, ..Token::default() },
        };
        let waiting = local_id.map(|id| shared.sending(id));
        let leaving = Leaving { link: &link, to, token, options, draft: AtomicU64::new(0) };
        let (answer, carried) = match item {
            Outgoing::Media(media) => self.media(&leaving, media).await?,
            Outgoing::Text { body, entities } => {
                let number = leaving.token.random_id;
                let request = outgoing::text(shared, &leaving.to, body, entities, options, number)?;
                let said = Said::Text(body.clone());
                (self.leave(&leaving, request).await, Carried { said, path: None, sticker: None })
            }
            _ => unreachable!("answered above"),
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(e) => return self.unanswered(&leaving, &carried, waiting, e).await,
        };
        // A file is shown as the server has it. The next try finds it there.
        let shown = |s: &Sent| s.message.is_some() || s.scheduled || matches!(item, Outgoing::Text { .. });
        let Some(sent) = self.settle(&answer, &leaving.token).filter(shown) else {
            return self.settled_meanwhile(&leaving.token, waiting)?.ok_or_else(errors::unconfirmed);
        };
        let name = self.sent(&leaving.token, &carried, &sent);
        if !sent.scheduled {
            if sent.message.is_none() {
                self.keep_short(to.peer, &sent, item, options, local_id);
            }
            self.over(&leaving);
        }
        shared.got_through(link.last_success());
        Ok(name)
    }

    /// Notes which message something became, shows it when the server has
    /// given it whole, and returns its name.
    pub fn sent(&self, token: &Token, carried: &Carried, sent: &Sent) -> String {
        let (name, local_id) = (sent.name(), Some(token.local_id.as_str()).filter(|id| !id.is_empty()));
        check("saving a sent message", self.shared.store.settle(&token.local_id, token.part, &name));
        if let Some(id) = local_id {
            media::forget_upload(&self.shared, id);
        }
        // What waits for its hour is no message of the chat yet.
        if let Some(message) = sent.message.as_ref().filter(|_| !sent.scheduled) {
            self.keep(message, carried, local_id);
        }
        name
    }

    /// Something has just gone to its chat.
    pub fn over(&self, leaving: &Leaving<'_>) {
        self.shared.sent_to(leaving.to.peer, now_ms());
        drafts::sent(&self.shared, leaving.to, leaving.draft.load(Ordering::Relaxed));
    }

    /// Lets a message leave. Formatting the server does not take costs the
    /// message its formatting and nothing else.
    pub async fn leave(&self, leaving: &Leaving<'_>, mut request: Request) -> Answer {
        check("saving a message on its way", self.shared.store.mark_left(&leaving.token.local_id));
        leaving.draft.store(drafts::turn(&self.shared, leaving.to), Ordering::Relaxed);
        let answer = request.send(leaving.link).await;
        if matches!(&answer, Err(e) if e.is("ENTITY_BOUNDS_INVALID")) && request.drop_entities() {
            log::warn!("[telegram] the server did not take the formatting of a message, it goes without");
            return request.send(leaving.link).await;
        }
        answer
    }

    async fn media(&self, leaving: &Leaving<'_>, media: &OutgoingMedia) -> Result<(Answer, Carried)> {
        let Leaving { link, to, token, options, .. } = leaving;
        let shared = &self.shared;
        let caption = media.caption.as_deref().filter(|_| media.kind != MediaKind::Sticker).unwrap_or_default();
        // Made before the file goes up: a chat nobody knows, or an answer to
        // what is no message there, must not cost an upload.
        let blank = tl::enums::InputMedia::Empty;
        let message = outgoing::media_request(shared, to, blank, caption, &media.entities, options, token.random_id)?;
        let carry = |file| Request::Media(Box::new(SendMedia { media: file, ..message.clone() }));
        // What fails before the message leaves cannot make it arrive twice.
        let unsent = |e| errors::of_upload(e, now_ms());
        let path = Some(media.path.clone());
        if media.kind == MediaKind::Sticker {
            let bound = (!token.local_id.is_empty()).then_some((*to, token.local_id.as_str()));
            let mut sticker = stickers::outgoing(shared, link, &media.path, true, bound).await.map_err(unsent)?;
            let mut answer = self.leave(leaving, carry(sticker.media.clone())).await;
            if let (Err(e), Some(doc)) = (&answer, sticker.doc)
                && (e.is("FILE_REFERENCE_*") || e.is("MEDIA_EMPTY"))
            {
                sticker = stickers::outgoing_again(shared, link, &media.path, doc, bound).await.map_err(unsent)?;
                answer = self.leave(leaving, carry(sticker.media.clone())).await;
            }
            let said = Said::Sticker { size: sticker.size };
            return Ok((answer, Carried { said, path, sticker: Some(sticker) }));
        }

        let local_id = Some(token.local_id.clone()).filter(|id| !id.is_empty());
        let media = OutgoingMedia { local_id, ..media.clone() };
        loop {
            let file = media::outgoing(shared, link, *to, &media).await.map_err(unsent)?;
            let answer = self.leave(leaving, carry(file.media)).await;
            let lost = matches!(&answer, Err(e) if errors::lost_parts(e));
            if lost {
                media::forget_upload(shared, &token.local_id);
            }
            // The server keeps parts for a while only. Those that have just
            // gone up are not what it misses.
            if !lost || !file.kept {
                return Ok((answer, Carried { said: file.said, path, sticker: None }));
            }
        }
    }

    /// The message that something became, when the updates told it before the
    /// answer did.
    pub fn settled_meanwhile(&self, token: &Token, waiting: Option<Sending<'_>>) -> Result<Option<String>> {
        // From here on they tell the daemon themselves.
        let _guard = lock(&self.shared.messages);
        drop(waiting);
        Ok(self.shared.store.known_token(&token.local_id)?.and_then(|t| t.sent_id))
    }

    /// What became of a message whose request brought no message back.
    async fn unanswered(
        &self,
        leaving: &Leaving<'_>,
        carried: &Carried,
        waiting: Option<Sending<'_>>,
        e: InvocationError,
    ) -> Result<String> {
        let Leaving { link, to, token, .. } = leaving;
        if let Some(id) = self.settled_meanwhile(token, waiting)? {
            return Ok(id);
        }
        if !e.is("RANDOM_ID_DUPLICATE") {
            return Err(e.into());
        }
        self.find_again(link, *to, token, carried).await
    }

    /// Finds the message that an earlier try became, which the server says it
    /// has.
    pub async fn find_again(&self, link: &Link, to: ChatRef, token: &Token, carried: &Carried) -> Result<String> {
        let shared = &self.shared;
        // What waits for its hour is in no history.
        if token.at.is_some() {
            return Err(errors::lost_sight());
        }
        if let Some(id) = outgoing::match_known(shared, to.peer, token, &carried.said) {
            shared.store.settle(&token.local_id, token.part, &id.to_string())?;
            updates::found(shared, to.peer, id, &token.local_id, carried.path.as_deref());
            return Ok(id.to_string());
        }
        let latest = dialogs::latest(shared, link, to.peer, LATEST).await?;
        self.adopt(to.peer, token, carried, &latest)
    }

    /// Takes the message that an earlier try became out of the latest ones of
    /// its chat.
    fn adopt(&self, chat: i64, token: &Token, carried: &Carried, latest: &[tl::enums::Message]) -> Result<String> {
        let messages: Vec<tl::types::Message> = latest
            .iter()
            .filter_map(|m| match m {
                tl::enums::Message::Message(m) => Some(m.clone()),
                _ => None,
            })
            .collect();
        let id = outgoing::match_sent(&self.shared, chat, token, &carried.said, &messages)
            .ok_or_else(errors::lost_sight)?;
        let name = MessageRef::Plain(id).to_string();
        self.shared.store.settle(&token.local_id, token.part, &name)?;
        if let Some(message) = messages.into_iter().find(|m| m.id == id) {
            self.keep(&message.into(), carried, Some(&token.local_id));
        }
        Ok(name)
    }

    /// Shows a message as the server has it, in the place of the one that
    /// waited to be sent.
    fn keep(&self, message: &tl::enums::Message, carried: &Carried, local_id: Option<&str>) {
        if let (Some(sticker), tl::enums::Message::Message(m), Some(path)) = (&carried.sticker, message, &carried.path)
        {
            check("saving a sticker", stickers::sent(&self.shared, sticker, m.media.as_ref(), path));
        }
        updates::keep_sent(&self.shared, message, carried.path.clone(), local_id);
    }

    /// Says why a message was not sent, and tells the daemon how long the
    /// server wants none.
    pub fn failed(&self, chat: &str, e: Error) -> Error {
        let shared = &self.shared;
        let chat = ChatRef::parse(chat).ok().map(|to| to.peer);
        let e = errors::of_send(e, now_ms(), chat.is_some_and(|id| shared.is_private(id)));
        let failed = e.downcast_ref::<SendFailed>().and_then(|f| Some((f.code, f.retry_at?)));
        match (failed, chat) {
            (Some((fail::RATE, until)), _) => shared.wait_to_send(until),
            (Some((fail::SLOW_MODE, until)), Some(chat)) => shared.slowed_down(chat, until),
            _ => {}
        }
        e
    }

    /// Learns the people an answer mentions and finds the sent message in it.
    fn settle(&self, answer: &tl::enums::Updates, token: &Token) -> Option<Sent> {
        self.shared.learn_from(answer);
        outgoing::sent_with(answer, token)
    }

    /// Stores a text the server only gave a number to, with the formatting it
    /// left with where the answer names none.
    fn keep_short(&self, chat: i64, sent: &Sent, item: &Outgoing, options: &SendOptions, local_id: Option<&str>) {
        let Outgoing::Text { body, entities } = item else { return };
        let text = Message {
            content: Content::Text { body: body.clone() },
            entities: entities.clone(),
            reply_to: options.reply_to.clone(),
            reply: replies::of_sent(&self.shared, &chat.into(), options),
            silent: options.silent,
            replaces: local_id.map(str::to_string),
            ..Message::default()
        };
        updates::keep_text(&self.shared, chat, sent, text);
    }
}

impl Drop for Telegram {
    fn drop(&mut self) {
        self.lanes.iter().for_each(JoinHandle::abort);
        focus::stop(&self.shared);
        typing::stop(&self.shared);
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
            mute: true,
            pin: true,
            archive: true,
            delete_chat: true,
            contacts: true,
            new_group: true,
            details: true,
        }
    }

    fn caps(&self) -> Vec<String> {
        caps::of_account(mirror::has_room(&self.shared))
    }

    fn limits(&self) -> AccountLimits {
        let config = self.shared.config();
        // Until the server has said something nothing is known.
        if config.is_known() { config.pick(self.shared.is_premium()).of_account() } else { AccountLimits::default() }
    }

    async fn watch(&self, chat: Option<&str>) {
        focus::watch(&self.shared, chat.and_then(|chat| ChatRef::parse(chat).ok()));
    }

    fn settings_changed(&self, settings: &Settings) {
        self.shared.set_privacy(settings.privacy);
        if !settings.privacy.typing {
            typing::stop(&self.shared);
        }
        let shared = self.shared.clone();
        self.shared.runtime.spawn(async move { focus::tell(&shared).await });
        let import = settings.stickers.import;
        if !self.shared.set_imports_stickers(import) && import {
            // What changed meanwhile was not taken over.
            packs::forget_lists(&self.shared);
            // Without a connection the next one brings them.
            if self.shared.online().is_ok() {
                stickers::resume(&self.shared);
            }
        }
        if !import {
            self.shared.no_more_packs();
        }
    }

    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        if let Ok(to) = ChatRef::parse(chat) {
            typing::over(&self.shared, to);
        }
        let sent = match item {
            Outgoing::Album { items } => albums::send(self, chat, items, options).await,
            item => self.deliver(chat, item, options).await,
        };
        sent.map_err(|e| self.failed(chat, e))
    }

    async fn prepare(&self, chat: &str, media: &OutgoingMedia) -> Result<()> {
        // What cannot be sent does not go up; the send says why.
        let Some(size) = media::to_prepare(media).await else { return Ok(()) };
        let to = ChatRef::parse(chat)?;
        // Nor what has nowhere to go.
        if self.shared.input(to.peer).is_err() {
            return Ok(());
        }
        let up = media::prepare(&self.shared, &*self.link()?, to, media, size).await;
        up.map_err(|e| errors::of_upload(e, now_ms()))
    }

    async fn send_text(&self, chat: &str, body: &str, reply_to: Option<&str>) -> Result<String> {
        let options = SendOptions { reply_to: reply_to.map(str::to_string), ..SendOptions::default() };
        self.send(chat, &Outgoing::Text { body: body.into(), entities: Vec::new() }, &options).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        let options = SendOptions { reply_to: media.reply_to.clone(), ..SendOptions::default() };
        self.send(chat, &Outgoing::Media(media), &options).await
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        self.edit_message(chat, message, body, None).await
    }

    async fn edit_message(
        &self,
        chat: &str,
        message: &str,
        body: &str,
        entities: Option<&[TextEntity]>,
    ) -> Result<()> {
        let (to, id) = (ChatRef::parse(chat)?, MessageRef::parse(message)?);
        messages::edit(&self.shared, &*self.shared.online()?, to, id, body, entities).await
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        self.delete_messages(chat, &[message.to_string()], true).await
    }

    async fn delete_messages(&self, chat: &str, messages: &[String], for_everyone: bool) -> Result<()> {
        let ids = messages.iter().map(|id| MessageRef::parse(id)).collect::<Result<Vec<_>>>()?;
        messages::delete(&self.shared, &*self.shared.online()?, ChatRef::parse(chat)?, &ids, for_everyone).await
    }

    async fn pin_message(
        &self,
        chat: &str,
        message: &str,
        pinned: bool,
        _duration: Option<u32>,
        notify: bool,
        only_me: bool,
    ) -> Result<()> {
        let (to, link) = (ChatRef::parse(chat)?, self.shared.online()?);
        if message.is_empty() && !pinned {
            return messages::unpin_all(&self.shared, &link, to).await;
        }
        let pin = messages::Pin { id: MessageRef::parse(message)?, pinned, notify, only_me };
        messages::pin(&self.shared, &link, to, pin).await
    }

    async fn message_info(&self, chat: &str, message: &str) -> Result<MessageInfo> {
        let (to, id) = (ChatRef::parse(chat)?, MessageRef::parse(message)?);
        messages::info(&self.shared, &*self.shared.online()?, to, id).await
    }

    async fn forward(
        &self,
        chat: &str,
        messages: &[String],
        to: &str,
        with_author: bool,
        with_captions: bool,
        local_ids: &[String],
    ) -> Result<Vec<String>> {
        let wanted = forwards::Wanted { chat, messages, to, with_author, with_captions, local_ids };
        forwards::send(self, &wanted).await.map_err(|e| self.failed(to, e))
    }

    async fn mark_played(&self, chat: &str, message: &str) -> Result<()> {
        let (to, id) = (ChatRef::parse(chat)?, MessageRef::parse(message)?);
        messages::open(&self.shared, &*self.shared.online()?, to, id).await
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let (to, id) = (ChatRef::parse(chat)?, message_id(message)?);
        messages::react(&self.shared, &*self.shared.online()?, to.peer, id, emoji).await
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        let id = chat_id(chat)?;
        self.shared.store.owe_read(id)?;
        // The mark set by hand and what waited to be seen are gone as well.
        self.shared.update_known_chat(id, |_| {});
        // Without network it goes out with the next connection.
        let Ok(link) = self.shared.online() else { return Ok(()) };
        if let Err(e) = dialogs::flush_reads(&self.shared, &link).await {
            log::info!("[telegram] marking a chat as read has to wait: {e:#}");
        }
        Ok(())
    }

    async fn set_unread(&self, chat: &str, unread: bool) -> Result<()> {
        manage::mark(&self.shared, &*self.shared.online()?, chat_id(chat)?, unread).await
    }

    async fn set_muted(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        mute::set(&self.shared, &*self.shared.online()?, ChatRef::parse(chat)?, until).await
    }

    async fn set_pinned(&self, chat: &str, pinned: bool) -> Result<()> {
        manage::pin(&self.shared, &*self.shared.online()?, chat_id(chat)?, pinned).await
    }

    async fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
        manage::archive(&self.shared, &*self.shared.online()?, chat_id(chat)?, archived).await
    }

    /// The daemon keeps the messages with a star, and nothing here undoes that.
    async fn clear_chat(&self, chat: &str, for_everyone: bool, _keep_starred: bool) -> Result<()> {
        manage::clear(&self.shared, &*self.shared.online()?, chat_id(chat)?, for_everyone).await
    }

    async fn delete_chat(&self, chat: &str) -> Result<()> {
        manage::delete(&self.shared, &*self.shared.online()?, chat_id(chat)?, false).await
    }

    async fn delete_chat_for_everyone(&self, chat: &str) -> Result<()> {
        manage::delete(&self.shared, &*self.shared.online()?, chat_id(chat)?, true).await
    }

    async fn leave_chat(&self, chat: &str, delete: bool) -> Result<()> {
        manage::leave(&self.shared, &*self.shared.online()?, chat_id(chat)?, delete).await
    }

    async fn set_blocked(&self, user: &str, blocked: bool) -> Result<()> {
        manage::block(&self.shared, &*self.shared.online()?, chat_id(user)?, blocked).await
    }

    async fn report(
        &self,
        chat: &str,
        messages: &[String],
        option: Option<&str>,
        text: Option<&str>,
    ) -> Result<ReportStep> {
        manage::report(&self.shared, &*self.shared.online()?, chat_id(chat)?, messages, option, text).await
    }

    async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        contacts::list(&self.shared, query).await
    }

    async fn start_chat(&self, contact: &str) -> Result<String> {
        contacts::start(&self.shared, contact).await
    }

    async fn create_group(&self, name: &str, members: &[String]) -> Result<String> {
        self.new_chat("group", name, None, None, members, &ChatSettings::default(), None).await
    }

    async fn chat_details(&self, chat: &str) -> Result<ChatDetails> {
        pages::chat_details(&self.shared, chat_id(chat)?).await
    }

    async fn chat_info(&self, chat: &str) -> Result<ChatInfo> {
        pages::chat_info(&self.shared, chat_id(chat)?).await
    }

    async fn members(
        &self,
        chat: &str,
        query: Option<&str>,
        filter: MemberFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<MemberPage> {
        members::list(&self.shared, chat_id(chat)?, query, filter, cursor, limit).await
    }

    async fn shared(
        &self,
        chat: &str,
        kind: SharedKind,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<Option<Found>> {
        pages::shared_page(&self.shared, chat_id(chat)?, kind, cursor, limit).await.map(Some)
    }

    async fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        admin::act(&self.shared, &*self.shared.online()?, chat_id(chat)?, action).await
    }

    async fn new_chat(
        &self,
        kind: &str,
        name: &str,
        about: Option<&str>,
        picture: Option<&Path>,
        members: &[String],
        settings: &ChatSettings,
        parent: Option<&str>,
    ) -> Result<String> {
        let wanted = create::Wanted { kind, name, about, picture, members, settings, parent };
        create::new_chat(&self.shared, &*self.shared.online()?, &wanted).await
    }

    async fn invite_preview(&self, link: &str) -> Result<ChatInfo> {
        invites::preview(&self.shared, link).await
    }

    async fn join_chat(&self, link: &str, accept: bool) -> Result<String> {
        invites::join(&self.shared, link, accept).await
    }

    async fn set_draft(&self, chat: &str, text: Option<&str>) -> Result<()> {
        drafts::save(&self.shared, &*self.shared.online()?, ChatRef::parse(chat)?, text).await
    }

    async fn set_chat_folder(&self, chat: &str, folder: &str, member: bool) -> Result<()> {
        folders::set_member(&self.shared, &*self.shared.online()?, chat_id(chat)?, folder, member).await
    }

    async fn edit_folder(&self, folder: &Folder) -> Result<String> {
        folders::edit(&self.shared, &*self.shared.online()?, folder).await
    }

    async fn delete_folder(&self, folder: &str) -> Result<()> {
        folders::delete(&self.shared, &*self.shared.online()?, folder).await
    }

    async fn order_folders(&self, folders: &[String]) -> Result<()> {
        folders::order(&self.shared, &*self.shared.online()?, folders).await
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        typing::set(&self.shared, ChatRef::parse(chat)?, false, active);
        Ok(())
    }

    async fn set_recording(&self, chat: &str, active: bool) -> Result<()> {
        typing::set(&self.shared, ChatRef::parse(chat)?, true, active);
        Ok(())
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        let link = self.shared.online()?;
        dialogs::older(&self.shared, &link, chat_id(chat)?, limit).await
    }

    async fn load_around(&self, chat: &str, message: &str, limit: u32) -> Result<bool> {
        let link = self.shared.online()?;
        dialogs::around(&self.shared, &link, ChatRef::parse(chat)?, MessageRef::parse(message)?, limit).await
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        media::fetch(&self.shared, chat_id(chat)?, MessageRef::parse(message)?).await.map_err(errors::or_wait)
    }

    async fn fetch_media_part(&self, chat: &str, message: &str, part: MediaPart) -> Result<String> {
        match part {
            MediaPart::Main => self.fetch_media(chat, message).await,
            MediaPart::Motion => {
                let path = media::fetch_film(&self.shared, chat_id(chat)?, MessageRef::parse(message)?).await;
                path.map_err(errors::or_wait)
            }
        }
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

    async fn remove_recent_sticker(&self, sticker: Option<&Sticker>) -> Result<()> {
        stickers::forget_recent(&self.shared, sticker).await
    }

    async fn fetch_pack(&self, pack: &str) -> Result<()> {
        packs::fetch(&self.shared, pack).await
    }

    async fn install_pack(&self, pack: &str, installed: bool) -> Result<()> {
        packs::packs_wanted(&self.shared);
        packs::install(&self.shared, pack, installed).await
    }

    async fn archive_pack(&self, pack: &str, archived: bool) -> Result<()> {
        packs::archive(&self.shared, pack, archived).await
    }

    async fn order_packs(&self, packs: &[String]) -> Result<()> {
        packs::order(&self.shared, packs).await
    }

    async fn mirror_pack(&self, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
        mirror::copy_pack(&self.shared, pack, stickers).await
    }

    async fn unmirror_pack(&self, remote: &str) -> Result<()> {
        mirror::remove_pack(&self.shared, remote).await
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use confluence_core::backend::Host;

    use super::*;
    use crate::link::tests::{dead_link, rpc, silent_link};
    use crate::peers;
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
            mute: true,
            pin: true,
            archive: true,
            delete_chat: true,
            contacts: true,
            new_group: true,
            details: true,
        };
        assert_eq!(telegram.features(), expected);
        let caps = [
            "folders",
            "folders.edit",
            "new.channel",
            "new.group",
            "new.join",
            "packs",
            "packs.order",
            "packs.own",
            "send.token",
        ];
        assert_eq!(telegram.caps(), caps);
        assert_eq!(telegram.limits(), AccountLimits::default());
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

    fn failure(e: &Error) -> &SendFailed {
        e.downcast_ref::<SendFailed>().unwrap_or_else(|| panic!("{e:#}"))
    }

    fn hi() -> Outgoing {
        Outgoing::Text { body: "hi".into(), entities: Vec::new() }
    }

    /// With the name the daemon has for the message.
    fn named(local_id: &str) -> SendOptions {
        SendOptions { local_id: Some(local_id.into()), ..SendOptions::default() }
    }

    fn a_file(path: &Path) -> OutgoingMedia {
        let path = path.to_string_lossy().into_owned();
        OutgoingMedia { kind: MediaKind::File, path, local_id: Some("local-1".into()), ..OutgoingMedia::default() }
    }

    #[tokio::test]
    async fn offline_is_reported_at_once() {
        let (dir, host, telegram) = offline("at-once");
        let minute = Duration::from_secs(60);
        let sent = tokio::time::timeout(minute / 60, telegram.send("5", &hi(), &named("local-1"))).await.unwrap();
        assert_eq!(failure(&sent.unwrap_err()).code, fail::OFFLINE);
        // Nothing left, so nothing is known of it.
        assert!(telegram.shared.store.known_token("local-1").unwrap().is_none());
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"x").unwrap();
        let up = tokio::time::timeout(minute / 60, telegram.prepare("5", &a_file(&path))).await.unwrap();
        assert_eq!(failure(&up.unwrap_err()).code, fail::OFFLINE);
        // What is there already is told without asking anybody.
        telegram.shared.store.token("local-1", 0, "5", None, 1).unwrap();
        telegram.shared.store.settle("local-1", 0, "12").unwrap();
        assert_eq!(telegram.send("5", &hi(), &named("local-1")).await.unwrap(), "12");
        assert!(host.outcomes().is_empty());
    }

    #[tokio::test]
    async fn other_kinds_are_not_sent_here() {
        let (_dir, _host, telegram) = offline("kinds");
        let e = telegram.send("5", &Outgoing::Dice { emoji: "🎲".into() }, &named("local-1")).await.unwrap_err();
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), (fail::KIND_NOT_ALLOWED, None));
    }

    #[tokio::test]
    async fn a_missing_file_fails_before_the_upload() {
        let (dir, host, telegram) = offline("missing-file");
        telegram.shared.set_link(Some(Arc::new(dead_link())));
        let media = a_file(&dir.path().join("gone.bin"));
        let e = telegram.send("5", &Outgoing::Media(media.clone()), &SendOptions::default()).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::FILE_MISSING);
        std::fs::write(&media.path, b"").unwrap();
        let e = telegram.send_media("5", media).await.unwrap_err();
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), (fail::OTHER, Some(words::FILE_EMPTY)));
        assert!(host.transfers().is_empty() && !telegram.shared.store.known_token("local-1").unwrap().unwrap().left);
    }

    #[tokio::test]
    async fn too_large_is_refused_locally() {
        let (dir, host, telegram) = offline("too-large");
        telegram.shared.set_link(Some(Arc::new(dead_link())));
        let media = a_file(&dir.path().join("large.bin"));
        std::fs::File::create(&media.path).unwrap().set_len(media::MAX_UPLOAD + 1).unwrap();
        telegram.prepare("5", &media).await.unwrap();
        let e = telegram.send_media("5", media.clone()).await.unwrap_err();
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), (fail::TOO_LARGE, Some(words::FILE_TOO_LARGE)));
        assert!(host.transfers().is_empty());
        // One that fits gets as far as the connection does, and did not leave.
        std::fs::write(&media.path, b"x").unwrap();
        let e = telegram.send_media("5", media).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::UPLOAD);
        assert!(!telegram.shared.store.known_token("local-1").unwrap().unwrap().left);
    }

    #[tokio::test]
    async fn what_cannot_be_sent_is_not_uploaded() {
        let (dir, host, telegram) = offline("no-upload");
        telegram.shared.set_link(Some(Arc::new(dead_link())));
        let file = a_file(&dir.path().join("a.bin"));
        std::fs::write(&file.path, b"x").unwrap();
        let sticker = OutgoingMedia {
            kind: MediaKind::Sticker,
            path: dir.path().join("a.webp").to_string_lossy().into_owned(),
            ..file.clone()
        };
        std::fs::write(&sticker.path, crate::tests::webp(20, 10)).unwrap();
        // An answer to one that is itself still waiting to be sent.
        let answer = SendOptions { reply_to: Some("local-0".into()), ..SendOptions::default() };
        for media in [file.clone(), sticker] {
            for (chat, options, why) in [
                ("6", SendOptions::default(), words::CHAT_UNKNOWN.to_string()),
                ("5", answer.clone(), words::fill(words::NOT_A_MESSAGE, "local-0")),
            ] {
                let e = telegram.send(chat, &Outgoing::Media(media.clone()), &options).await.unwrap_err();
                assert_eq!((failure(&e).code, failure(&e).detail.as_ref()), (fail::OTHER, Some(&why)));
                assert!(host.transfers().is_empty());
            }
        }
        // Nor ahead of its message.
        telegram.prepare("6", &file).await.unwrap();
        assert!(host.transfers().is_empty());
        // With both in order it does go up, as far as this connection lets it.
        let e = telegram.send("5", &Outgoing::Media(file), &SendOptions::default()).await.unwrap_err();
        assert_eq!((failure(&e).code, host.transfers().len()), (fail::UPLOAD, 1));
    }

    #[tokio::test]
    async fn an_empty_name_is_none() {
        let (dir, host, telegram) = offline("empty-name");
        telegram.shared.set_link(Some(Arc::new(dead_link())));
        let media = OutgoingMedia { local_id: Some(String::new()), ..a_file(&dir.path().join("a.bin")) };
        std::fs::write(&media.path, b"x").unwrap();
        telegram.prepare("5", &media).await.unwrap();
        assert!(host.transfers().is_empty());
        let item = Outgoing::Media(media);
        telegram.send("5", &item, &named("local-9")).await.unwrap_err();
        assert!(telegram.shared.store.known_token("local-9").unwrap().is_some());
        assert!(host.transfers().iter().all(|(_, name, ..)| name == "local-9"));
        // One with no name at all goes as well, and leaves nothing behind.
        telegram.send("5", &item, &named("")).await.unwrap_err();
        assert!(telegram.shared.store.known_token("").unwrap().is_none());
    }

    #[tokio::test]
    async fn a_lost_answer_is_repeated_with_the_same_number() {
        let (_dir, host, telegram) = offline("lost-answer");
        let shared = &telegram.shared;
        shared.set_link(Some(Arc::new(dead_link())));
        let known = || shared.store.known_token("local-1").unwrap().unwrap();
        let e = telegram.send("5", &hi(), &named("local-1")).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::UNCONFIRMED);
        let first = known();
        assert!(first.left && first.sent_id.is_none() && !shared.is_sending("local-1"));
        let e = telegram.send("5", &hi(), &named("local-1")).await.unwrap_err();
        assert_eq!((failure(&e).code, known()), (fail::UNCONFIRMED, first.clone()));
        // The server says in between that it arrived.
        let number = tl::types::UpdateMessageId { id: 12, random_id: first.random_id };
        updates::handle(shared, &number.into());
        assert_eq!(telegram.send("5", &hi(), &named("local-1")).await.unwrap(), "12");
        assert!(host.waits().is_empty());
        // One that nobody named is sent all the same.
        let e = telegram.send_text("5", "hi", None).await.unwrap_err();
        assert_eq!(failure(&e).code, fail::UNCONFIRMED);
    }

    /// A text on its way whose first try was answered by nobody.
    fn lost(shared: &Shared, local_id: &str) -> (Token, Carried) {
        shared.store.token(local_id, 0, "5", None, 1_700_000_000_000).unwrap();
        shared.store.mark_left(local_id).unwrap();
        let carried = Carried { said: Said::Text("hi".into()), path: None, sticker: None };
        (shared.store.known_token(local_id).unwrap().unwrap(), carried)
    }

    fn own(id: i32, body: &str) -> tl::enums::Message {
        let mut m = text(id, 5, body);
        m.out = true;
        m.into()
    }

    #[tokio::test]
    async fn duplicate_is_success() {
        let (_dir, host, telegram) = offline("duplicate");
        let shared = &telegram.shared;
        let settled = |local_id: &str| shared.store.known_token(local_id).unwrap().unwrap().sent_id;
        // Among the latest messages the server has.
        let (token, carried) = lost(shared, "local-1");
        let latest = [own(13, "later"), own(12, "hi"), own(11, "before")];
        assert_eq!(telegram.adopt(5, &token, &carried, &latest).unwrap(), "12");
        assert_eq!(settled("local-1").as_deref(), Some("12"));
        assert_eq!(host.get_message("", "5", "12").unwrap().replaces.as_deref(), Some("local-1"));

        // Among those that are here, without asking for more.
        let (token, carried) = lost(shared, "local-2");
        updates::keep_sent(shared, &own(14, "hi"), None, None);
        let link = dead_link();
        let options = named("local-2");
        let leaving = Leaving { link: &link, to: 5.into(), token, options: &options, draft: AtomicU64::new(0) };
        let duplicate = || rpc(400, "RANDOM_ID_DUPLICATE");
        assert_eq!(telegram.unanswered(&leaving, &carried, None, duplicate()).await.unwrap(), "14");
        assert_eq!(settled("local-2").as_deref(), Some("14"));
        assert_eq!(host.get_message("", "5", "14").unwrap().replaces.as_deref(), Some("local-2"));

        // One that waits for its hour is not looked for in the chat.
        let (token, carried) = lost(shared, "local-3");
        updates::keep_sent(shared, &own(15, "hi"), None, None);
        let leaving = Leaving { token: Token { at: Some(1_800_000_000_000), ..token }, ..leaving };
        let e = telegram.unanswered(&leaving, &carried, None, duplicate()).await.unwrap_err();
        assert_eq!(failure(&e).detail.as_deref(), Some(words::SENT_BUT_NOT_FOUND));
    }

    #[tokio::test]
    async fn nothing_found_is_a_stated_failure() {
        let (_dir, _host, telegram) = offline("not-found");
        let (token, carried) = lost(&telegram.shared, "local-1");
        let e = telegram.adopt(5, &token, &carried, &[own(12, "other")]).unwrap_err();
        let detail = "Telegram already has this message, but it could not be found in the chat";
        assert_eq!((failure(&e).code, failure(&e).detail.as_deref()), (fail::OTHER, Some(detail)));
        // The next try has the same number.
        assert_eq!(telegram.shared.store.known_token("local-1").unwrap(), Some(token));
    }

    #[tokio::test]
    async fn flood_wait_reaches_the_account() {
        let (_dir, host, telegram) = offline("flood");
        let e = telegram.failed("5", rpc(420, "FLOOD_WAIT_30").into());
        let until = failure(&e).retry_at.unwrap();
        assert!(failure(&e).code == fail::RATE && until > now_ms() + 29_000);
        assert_eq!(host.waits(), [Some(until)]);
        // Something that got through before the pause is over says nothing.
        telegram.shared.got_through(until - 1);
        assert!(host.waits().is_empty());
        telegram.shared.got_through(until);
        telegram.shared.got_through(until + 1);
        assert_eq!(host.waits(), [None]);
        // A failure of another kind is no pause.
        telegram.failed("5", rpc(400, "PEER_FLOOD").into());
        assert!(host.waits().is_empty());
    }

    #[tokio::test]
    async fn slow_mode_wait_corrects_the_chat() {
        let (_dir, host, telegram) = offline("slow-mode");
        let trip = peers::channel(9);
        telegram.shared.update_chat(trip, |_| {});
        let e = telegram.failed(&trip.to_string(), rpc(420, "SLOWMODE_WAIT_45").into());
        assert_eq!(failure(&e).code, fail::SLOW_MODE);
        let limits = host.get_chat("", &trip.to_string()).unwrap().limits.unwrap();
        assert_eq!(limits, ChatLimits { next_send: failure(&e).retry_at, ..ChatLimits::default() });
        assert!(limits.next_send.unwrap() > now_ms() + 44_000);
        // It is about this chat, and not about the account.
        assert!(host.waits().is_empty());
    }

    #[tokio::test]
    async fn a_send_moves_next_send_forward() {
        let (_dir, host, telegram) = offline("slow-next");
        let shared = &telegram.shared;
        let trip = peers::channel(9);
        let limits = || host.get_chat("", &trip.to_string()).unwrap().limits;
        shared.update_chat(trip, |_| {});
        shared.sent_to(trip, 1_000);
        assert_eq!(limits(), None);
        shared.update_chat(trip, |c| {
            c.limits = Some(ChatLimits { slow_mode: Some(30), next_send: Some(5), ..ChatLimits::default() });
        });
        shared.sent_to(trip, 1_000);
        assert_eq!(limits().unwrap().next_send, Some(31_000));
        shared.update_chat(trip, |c| c.limits.as_mut().unwrap().slow_mode = Some(0));
        shared.sent_to(trip, 9_000);
        assert_eq!(limits().unwrap().next_send, Some(31_000));
    }

    #[tokio::test]
    async fn reading_without_a_word_sends_nothing() {
        let (_dir, _host, telegram) = offline("quietly");
        updates::receive(&telegram.shared, &text(10, 5, "hello").into(), false);
        // Whatever is asked of this one waits for ever.
        let (link, _pool) = silent_link();
        let link = Arc::new(link);
        telegram.shared.set_link(Some(link.clone()));
        tokio::time::timeout(Duration::from_secs(5), telegram.mark_read_quietly("5")).await.unwrap().unwrap();
        assert!(telegram.shared.store.owed_reads().unwrap().is_empty());
        assert_eq!(link.outstanding(), 0);
        // As it does for a word.
        let told = tokio::time::timeout(Duration::from_millis(100), telegram.mark_read("5")).await;
        assert!(told.is_err() && !telegram.shared.store.owed_reads().unwrap().is_empty());
    }

    #[tokio::test]
    async fn turning_the_sticker_import_on_reads_the_account() {
        let dir = scratch("import-switch");
        let host = Daemon::at(&dir);
        let off = host.import_stickers(false);
        let telegram = Telegram::new(host.clone(), "tg-1").unwrap();
        assert!(!telegram.shared.imports_stickers());
        let (link, _pool) = silent_link();
        let link = Arc::new(link);
        telegram.shared.set_link(Some(link.clone()));
        stickers::resume(&telegram.shared);
        telegram.settings_changed(&off);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(link.outstanding(), 0);
        telegram.settings_changed(&host.import_stickers(true));
        assert!(telegram.shared.imports_stickers());
        let asked = async {
            while link.outstanding() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), asked).await.unwrap();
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
        let token = Token { random_id: 1, ..Token::default() };
        let sent = telegram.settle(&answer.clone().into(), &token).unwrap();
        let hi = Outgoing::Text { body: "hi".into(), entities: Vec::new() };
        let options = SendOptions { reply_to: Some("10".into()), ..SendOptions::default() };
        telegram.keep_short(5, &sent, &hi, &options, Some("local-1"));
        let kept = host.get_message("", "5", "12").unwrap();
        assert_eq!((kept.order, kept.reply_to.as_deref(), kept.status), (12, Some("10"), Delivery::Sent));
        assert_eq!(kept.replaces.as_deref(), Some("local-1"));
        // The server found an address in it, and counts without the blanks.
        let found = tl::types::UpdateShortSentMessage {
            entities: Some(vec![tl::types::MessageEntityUrl { offset: 3, length: 9 }.into()]),
            ..answer.clone()
        };
        let sent = telegram.settle(&found.into(), &token).unwrap();
        let see = Outgoing::Text { body: " 🎉 a.example 🎉".into(), entities: Vec::new() };
        telegram.keep_short(5, &sent, &see, &options, None);
        let kept = host.get_message("", "5", "12").unwrap().entities;
        let value = Some("https://a.example".into());
        let link = TextEntity { start: 3, len: 9, kind: "link".into(), value, emoji: None };
        assert_eq!(kept, [link]);
        // The same number for something that waits for its hour.
        let later = Token { at: Some(1_800_000_000_000), ..token.clone() };
        assert_eq!(telegram.settle(&answer.into(), &later).unwrap().name(), "s12");
        // Taken, but nobody knows as what.
        assert!(telegram.settle(&tl::enums::Updates::TooLong, &token).is_none());
        assert_eq!(failure(&errors::unconfirmed()).code, fail::UNCONFIRMED);
    }

    #[tokio::test]
    async fn an_edit_shows_what_the_server_made_of_it() {
        let (_dir, host, telegram) = offline("edit");
        let shared = &telegram.shared;
        let mut own = text(10, 5, "helo");
        own.out = true;
        updates::keep_sent(shared, &own.clone().into(), None, None);

        own.message = "hello".into();
        own.edit_date = Some(1_700_000_100);
        let edit = tl::types::UpdateEditMessage { message: own.into(), pts: 1, pts_count: 1 };
        let answer = |updates| {
            tl::types::Updates { updates, users: Vec::new(), chats: Vec::new(), date: 0, seq: 0 }.into()
        };
        updates::keep_edit(shared, 5, 10.into(), "ignored", Vec::new(), &answer(vec![edit.into()]));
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
        updates::keep_edit(shared, 5, 10.into(), "hello!", Vec::new(), &answer(vec![other.into()]));
        assert_eq!(shown().content, Content::Text { body: "hello!".into() });
        // Under a file the text is its caption, and the file stays.
        let mut film = text(11, 5, "old");
        film.media = Some(document_media(doc(4, "video/mp4", Vec::new())));
        updates::keep_sent(shared, &film.into(), None, None);
        updates::keep_edit(shared, 5, 11.into(), "new", Vec::new(), &answer(Vec::new()));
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
}
