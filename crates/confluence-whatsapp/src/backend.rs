//! What the daemon asks of a WhatsApp account.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use confluence_core::backend::{Backend, ContactEdit, HostRef, MemberPage, Refused, SendFailed};
use confluence_core::model::{SendOptions, *};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whatsapp_rust::DeregistrationOutcome;
use whatsapp_rust::prelude::{SendOptions as WireOptions, *};
use whatsapp_rust::types::presence::ChatActivity;

use crate::changes::By;
use crate::convert::{self, Action};
use crate::errors::Failure;
use crate::groups::BETWEEN;
use crate::invites::{PACE, Wanted};
use crate::jid::Target;
use crate::manage::READING;
use crate::media::Uploads;
use crate::outgoing::Kept;
use crate::rights::{self, AccountFacts};
use crate::session::{Session, flush_receipts};
use crate::shared::{Me, Shared, check, lock, now_ms};
use crate::store::{ME, SideStore, Token};
use crate::worker::{self, Job};
use crate::{background, errors, jid, media, outgoing, stickers, texts};

/// While the user goes on writing, the others are told again after this long.
const TOLD_EVERY: Duration = Duration::from_secs(10);

/// Whether a message is too old for something that is allowed for `window`
/// seconds. Later the others ignore it, without a word: here it would look done.
fn is_past(window: u32, sent: Timestamp) -> bool {
    now_ms() - sent > Timestamp::from(window) * 1000
}

/// Why something cannot be done, for the user.
fn refused<T>(why: &str) -> Result<T> {
    Err(Refused(why.into()).into())
}

/// How long a group gets to say who is in it.
const MEMBERS_TIMEOUT: Duration = Duration::from_secs(10);

fn not_sent(why: Failure) -> anyhow::Error {
    SendFailed::from(why).into()
}

/// Whether one of these addresses is mine.
fn lists<'a>(me: &Me, mut people: impl Iterator<Item = &'a Jid>) -> bool {
    people.any(|p| Some(jid::bare(p)).is_some_and(|p| me.pn.as_deref() == Some(&p) || me.lid.as_deref() == Some(&p)))
}

pub struct Whatsapp {
    shared: Arc<Shared>,
    session: Session,
    errands: JoinHandle<()>,
    /// Whether the stickers of the account were wanted, last time it was told.
    imports: AtomicBool,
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
        let imports = AtomicBool::new(shared.imports_stickers());
        Ok(Whatsapp { session: Session::new(shared.clone()), shared, errands, imports })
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

    /// The client, for something to be sent.
    fn sender(&self) -> Result<Arc<Client>> {
        self.shared.online().map_err(|e| {
            log::debug!("[whatsapp] nothing can be sent: {e}");
            not_sent(Failure::new(fail::OFFLINE, texts::OFFLINE))
        })
    }

    /// Whether anything may be sent to a chat, as far as that is known here.
    fn may_write(&self, chat: &str) -> Result<()> {
        if self.shared.store.chat(chat)?.phone_only {
            return Err(not_sent(Failure::new(fail::NOT_ALLOWED, texts::PHONE_ONLY)));
        }
        match self.shared.restriction().filter(|_| self.shared.is_first_message(chat)) {
            Some(why) => Err(not_sent(why)),
            None => Ok(()),
        }
    }

    /// Why a message did not go out. Somebody who was taken out of a group
    /// gets the same answer as one who may not write in it: the group knows.
    async fn why_not(&self, client: &Client, to: &Jid, failed: SendFailed) -> SendFailed {
        let failed = self.shared.explained(failed).await;
        if failed.code != fail::NOT_ALLOWED || jid::kind(&jid::bare(to)) != ChatKind::Group {
            return failed;
        }
        let asked = tokio::time::timeout(MEMBERS_TIMEOUT, client.groups().fetch_metadata(to)).await;
        let me = self.shared.me();
        let inside = match asked {
            Ok(Ok(group)) => {
                let people = group.participants.iter().map(|p| [Some(&p.jid), p.phone_number.as_ref(), p.lid.as_ref()]);
                lists(&me, people.flatten().flatten())
            }
            // Only those inside are told who is.
            Ok(Err(e)) if errors::is_outside(&e) => {
                self.shared.outside(&jid::bare(to), Membership::Left);
                false
            }
            Ok(Err(_)) => true,
            Err(_) => true,
        };
        if inside { failed } else { Failure::new(fail::NOT_MEMBER, texts::NOT_MEMBER).into() }
    }

    /// What the tries to send a message share, made the first time.
    fn token(&self, chat: &str, local: &str) -> Result<Token> {
        let client = self.sender()?;
        let make = || (client.generate_message_id().to_string(), outgoing::new_secret());
        self.shared.store.token(local, chat, now_ms(), make)
    }

    /// Sends one message, or finds that an earlier try did. `to` is where its
    /// file goes, if it has one.
    async fn send_from(
        &self,
        chat: &str,
        item: &Outgoing,
        options: &SendOptions,
        to: impl Fn() -> Result<Arc<dyn Uploads>> + Send + Sync,
    ) -> Result<String> {
        let mut options = options.clone();
        if let Outgoing::Media(media) = item {
            options.local_id = options.local_id.or_else(|| media.local_id.clone());
            options.reply_to = options.reply_to.or_else(|| media.reply_to.clone());
        }
        let local = options.local_id.clone().filter(|id| !id.is_empty()).unwrap_or_else(outgoing::made_up_id);
        let _turn = self.shared.turn(&local).await;
        if let Some(token) = self.shared.store.known_token(&local)?.filter(|token| token.acked) {
            return Ok(token.id);
        }
        // Sent as something else it would not be what the user asked for.
        let secret = matches!(item, Outgoing::Media(media) if media.view_once);
        if secret || options.at.is_some() || options.when_online || options.story.is_some() {
            return Err(not_sent(Failure::new(fail::KIND_NOT_ALLOWED, texts::KIND_NOT_ALLOWED)));
        }
        self.may_write(chat)?;
        match item {
            Outgoing::Text { body, entities } => {
                let message = outgoing::text_message(&self.shared, chat, body, entities, &options)?;
                self.deliver(chat, &local, message, None).await
            }
            Outgoing::Media(media) => {
                let caption = media.caption.as_deref().unwrap_or_default();
                let (caption, context) = outgoing::words(&self.shared, chat, caption, &media.entities, &options)?;
                let mut message = self.uploaded(chat, &local, media, to).await?;
                if !caption.is_empty() {
                    convert::set_caption(&mut message, Some(caption));
                }
                if let Some(context) = context {
                    message.set_context_info(context);
                }
                let id = self.deliver(chat, &local, message, Some(media.path.clone())).await?;
                if media.kind == MediaKind::Sticker {
                    self.remember_sent_sticker(chat, &id, &media.path).await;
                }
                Ok(id)
            }
            _ => bail!("this kind of message is not supported here"),
        }
    }

    /// Uploads the file of a message, unless that was done: the answer of the
    /// server is kept with the token, for the next try.
    async fn uploaded(
        &self,
        chat: &str,
        local: &str,
        media: &OutgoingMedia,
        to: impl Fn() -> Result<Arc<dyn Uploads>>,
    ) -> Result<wa::Message> {
        let kept = Kept::of(&self.token(chat, local)?);
        if let Some(message) = kept.fresh_file() {
            return Ok(message);
        }
        let to = to()?;
        let message = media::outgoing(&*to, media).await?;
        let kept = Kept { file: Some((now_ms(), message.clone())), ..kept };
        self.shared.store.set_token_extra(local, Some(&kept.encode()))?;
        Ok(message)
    }

    /// Uploads a file ahead of its turn. Whoever sends it meanwhile waits.
    async fn prepare_from(
        &self,
        chat: &str,
        media: &OutgoingMedia,
        to: impl Fn() -> Result<Arc<dyn Uploads>>,
    ) -> Result<()> {
        let Some(local) = media.local_id.as_deref().filter(|id| !id.is_empty()) else { return Ok(()) };
        let _turn = self.shared.turn(local).await;
        if self.shared.store.known_token(local)?.is_some_and(|token| token.acked) {
            return Ok(());
        }
        self.may_write(chat)?;
        self.uploaded(chat, local, media, to).await.map(drop)
    }

    /// Hands a message to the server and waits until it says that it has it.
    async fn deliver(&self, chat: &str, local: &str, message: wa::Message, path: Option<String>) -> Result<String> {
        let to = Self::chat_jid(chat)?;
        let client = self.sender()?;
        self.session.user_active();
        let token = self.token(chat, local)?;
        let message = outgoing::with_secret(message, token.secret);
        // For an answer that comes when nobody waits for it any more.
        let kept = Kept { sent: Some((message.clone(), path.clone())), ..Kept::of(&token) };
        self.shared.store.set_token_extra(local, Some(&kept.encode()))?;

        let mut wire = WireOptions::default().with_message_id(MessageId::new(&token.id)?);
        let timer = self.shared.store.timer(chat)?;
        if timer > 0 {
            wire = wire.with_ephemeral_expiration(timer);
        }
        let answer = self.shared.await_answer(&token.id);
        let pause = *lock(&self.shared.held);
        let failed = match client.send(SendRequest::new(&to, message).with_options(wire)).await {
            Ok(sent) => match answer.wait().await {
                Some(None) => {
                    self.shared.file_sent(local, &sent.message, path);
                    // That one goes says nothing of a pause asked for since.
                    if let Some(until) = pause {
                        self.shared.release_sends(until);
                    }
                    return Ok(token.id);
                }
                Some(Some(code)) => errors::answered(&code, now_ms()),
                None => Failure::new(fail::UNCONFIRMED, texts::UNCONFIRMED).into(),
            },
            Err(e) => errors::send_failed(&e, now_ms()),
        };
        Err(self.why_not(&client, &to, failed).await.into())
    }

    /// Keeps the keys of a sticker sent from here: starring it needs them.
    async fn remember_sent_sticker(&self, chat: &str, id: &str, path: &str) {
        let message = check("reading a message", self.shared.store.message(chat, id));
        let Some(mut record) = message.and_then(|m| stickers::from_message(&m, now_ms())) else { return };
        // A converted picture is not the file that was sent.
        let same = tokio::fs::read(path).await.is_ok_and(|bytes| stickers::file_hash(&bytes) == record.hash);
        record.path = same.then(|| path.to_string());
        // The daemon counts this use itself.
        check("saving a sticker", self.shared.store.note_sticker(&record));
    }

    fn target(&self, chat: &str, message: &str) -> Result<Target> {
        Target::of(&self.shared.store.entry(chat, message)?.context("no such message")?)
    }

    /// Deletes one message for everybody, with its other copies.
    async fn revoke(&self, chat: &str, message: &str) -> Result<()> {
        let shared = &self.shared;
        shared.may_reach(chat)?;
        let id = shared.store.parent_of(chat, message)?;
        let entry = shared.store.entry(chat, &id)?.context("no such message")?;
        let others = !entry.from_me;
        if others && !(jid::kind(chat) == ChatKind::Group && shared.facts(chat).is_admin()) {
            return refused(texts::NOT_MINE);
        }
        if is_past(rights::DELETE_WINDOW, entry.ts) {
            return refused("Messages can only be deleted for everyone during 2 days and 12 hours");
        }
        // The message itself goes last: until then it can be tried again.
        let mut all = shared.store.parts(chat, &id)?;
        all.push(entry);
        let client = shared.online()?;
        self.session.user_active();
        for copy in &all {
            let target = Target::of(copy)?;
            client.revoke_message(&target.reference()?).await.map_err(errors::refused)?;
            // Who deletes it is not told about it.
            shared.change_known(chat, &copy.id, &By::me(others), Action::Revoke { target: copy.id.clone() });
        }
        Ok(())
    }

    /// Tells the others what the user is doing in a chat.
    async fn doing(&self, chat: &str, what: ChatActivity) -> Result<()> {
        let to = Self::chat_jid(chat)?;
        let Ok(client) = self.shared.online() else { return Ok(()) };
        self.session.user_active();
        {
            let mut told = lock(&self.shared.told_doing);
            let known = |(there, that, at): &(String, ChatActivity, Instant)| {
                there == chat && *that == what && at.elapsed() < TOLD_EVERY
            };
            if told.as_ref().is_some_and(known) {
                return Ok(());
            }
            *told = (what != ChatActivity::Idle).then(|| (chat.to_string(), what, Instant::now()));
        }
        client.chatstate().send(&to, what).await.map_err(errors::refused)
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
    fn features(&self) -> Features {
        Features {
            played: true,
            reply_media: true,
            edit: true,
            delete: true,
            recording: true,
            download_progress: true,
            copies_apart: true,
            mute: true,
            pin: true,
            archive: true,
            delete_chat: true,
            contacts: true,
            new_group: true,
            details: true,
            ..Features::default()
        }
    }

    fn caps(&self) -> Vec<String> {
        // Whether it is one of a business, nobody has said yet.
        rights::told_of_account(&lock(&self.shared.gates), &AccountFacts::default())
    }

    fn limits(&self) -> AccountLimits {
        rights::account_limits()
    }

    fn settings_changed(&self, settings: &Settings) {
        self.session.settings_changed();
        if !settings.privacy.online {
            let shared = self.shared.clone();
            self.shared.runtime.spawn(async move { shared.unfollow().await });
        }
        let imports = settings.stickers.import;
        if !self.imports.swap(imports, Ordering::Relaxed) && imports {
            background::resume_stickers(&self.shared);
        }
        if !settings.privacy.read_receipts {
            check("forgetting receipts", self.shared.store.forget_receipts(None));
        }
    }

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
        let options = SendOptions { reply_to: reply_to.map(str::to_string), ..SendOptions::default() };
        self.send(chat, &Outgoing::Text { body: body.to_string(), entities: Vec::new() }, &options).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        self.send(chat, &Outgoing::Media(media), &SendOptions::default()).await
    }

    async fn send(&self, chat: &str, item: &Outgoing, options: &SendOptions) -> Result<String> {
        self.send_from(chat, item, options, || Ok(self.sender()? as Arc<dyn Uploads>)).await
    }

    async fn prepare(&self, chat: &str, media: &OutgoingMedia) -> Result<()> {
        self.prepare_from(chat, media, || Ok(self.sender()? as Arc<dyn Uploads>)).await
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        self.shared.may_reach(chat)?;
        let target = self.target(chat, message)?;
        let client = self.shared.online()?;
        self.session.user_active();
        client.send_reaction(&target.reference()?, emoji).await.map_err(errors::refused)?;
        self.shared.reaction(chat, message, ME, emoji, now_ms());
        Ok(())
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
        self.shared.may_reach(chat)?;
        let target = self.target(chat, message)?;
        let stored = self.shared.host.get_message(&self.shared.account, chat, message).context("no such message")?;
        if !stored.outgoing {
            return refused("Only your own messages can be edited");
        }
        // The new text would take the place of a file.
        let Content::Text { body: before } = &stored.content else {
            return refused("Only text messages can be edited");
        };
        if is_past(rights::EDIT_WINDOW, stored.ts) {
            return refused("It can no longer be edited");
        }
        let client = self.shared.online()?;
        self.session.user_active();
        // Whoever does not know of formatting changes only the words.
        let kept = entities.is_none().then(|| outgoing::carried(before, &stored.entities, body));
        // The whole message is replaced, what it answers included.
        let options = SendOptions {
            reply_to: stored.reply_to,
            reply_chat: stored.reply.and_then(|reply| reply.chat),
            ..SendOptions::default()
        };
        let new = outgoing::text_message(&self.shared, chat, body, entities.or(kept.as_deref()).unwrap_or_default(), &options)?;
        let Action::Show(shown) = convert::action(&new) else { bail!("not a text") };
        client.edit_message(EditRequest::new(target.reference()?, new)).await.map_err(errors::refused)?;
        // Who changes it is not told about it.
        let change = Action::Edit { target: message.to_string(), body: shown };
        self.shared.change_known(chat, message, &By::me(false), change);
        Ok(())
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        self.revoke(chat, message).await
    }

    async fn delete_messages(&self, chat: &str, messages: &[String], for_everyone: bool) -> Result<()> {
        let mut failed = None;
        for message in messages {
            let done = if for_everyone {
                self.revoke(chat, message).await
            } else {
                self.shared.delete_for_me(chat, message).await
            };
            // One that cannot go does not hold the others back.
            if let Err(e) = done {
                failed.get_or_insert(e);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    async fn set_muted(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        self.shared.mute(chat, until).await
    }

    async fn mute_everyone(&self, chat: &str, until: Option<Timestamp>) -> Result<()> {
        if jid::kind(chat) != ChatKind::Group {
            bail!("nobody mentions everybody in this chat");
        }
        self.shared.hush_everyone(chat, until).await
    }

    async fn set_pinned(&self, chat: &str, pinned: bool) -> Result<()> {
        self.shared.pin(chat, pinned).await
    }

    async fn set_archived(&self, chat: &str, archived: bool) -> Result<()> {
        self.shared.archive(chat, archived).await
    }

    async fn set_unread(&self, chat: &str, unread: bool) -> Result<()> {
        self.shared.mark_unread(chat, unread).await
    }

    async fn clear_chat(&self, chat: &str, for_everyone: bool, keep_starred: bool) -> Result<()> {
        if for_everyone {
            return refused(texts::CLEARED_FOR_ME);
        }
        self.shared.clear(chat, keep_starred).await
    }

    async fn delete_chat(&self, chat: &str) -> Result<()> {
        self.shared.delete(chat).await
    }

    async fn leave_chat(&self, chat: &str, delete: bool) -> Result<()> {
        if jid::kind(chat) != ChatKind::Group {
            bail!("only a group can be left");
        }
        if delete { self.shared.delete(chat).await } else { self.shared.leave(chat).await }
    }

    async fn set_blocked(&self, user: &str, blocked: bool) -> Result<()> {
        self.shared.block(user, blocked).await
    }

    async fn report(
        &self,
        chat: &str,
        _messages: &[String],
        _option: Option<&str>,
        _text: Option<&str>,
    ) -> Result<ReportStep> {
        self.shared.report_chat(chat).await?;
        Ok(ReportStep { done: true, ..ReportStep::default() })
    }

    async fn watch(&self, chat: Option<&str>) {
        let before = std::mem::replace(&mut *lock(&self.shared.watched), chat.map(str::to_string));
        if before.as_deref() == chat {
            return;
        }
        self.shared.unfollow().await;
        let Some(chat) = chat else { return };
        match jid::kind(chat) {
            ChatKind::Direct => self.shared.ask_blocked(),
            ChatKind::Group => self.shared.count_members(chat),
            ChatKind::Channel => {}
        }
        // Otherwise it is asked for as soon as the account is.
        let is_shown = self.session.is_active();
        self.session.user_active();
        if is_shown {
            self.shared.follow().await;
        }
    }

    async fn mark_played(&self, chat: &str, message: &str) -> Result<()> {
        // Nobody is told in a channel.
        if jid::kind(chat) == ChatKind::Channel {
            return Ok(());
        }
        let target = self.target(chat, message)?;
        let client = self.shared.online()?;
        self.session.user_active();
        client.mark_message_played(&target.reference()?).await.map_err(errors::refused)
    }

    async fn mark_read(&self, chat: &str) -> Result<()> {
        if !self.shared.host.settings().privacy.read_receipts {
            return self.mark_read_quietly(chat).await;
        }
        self.shared.store.mark_read(chat, Timestamp::MAX, true)?;
        self.shared.store.seen(chat, now_ms())?;
        self.session.user_active();
        if self.shared.store.chat(chat)?.marked_unread {
            self.shared.read_here(chat, Duration::ZERO);
        }
        // Without network they go out with the next connection.
        flush_receipts(&self.shared).await;
        Ok(())
    }

    async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
        let marked = self.shared.store.chat(chat)?.marked_unread;
        // The senders hear nothing, so the other devices have to be told.
        if marked || self.shared.store.unread_count(chat)? > 0 {
            self.shared.read_here(chat, if marked { Duration::ZERO } else { READING });
        }
        self.shared.store.mark_read(chat, Timestamp::MAX, false)?;
        self.shared.store.seen(chat, now_ms())?;
        self.shared.store.forget_receipts(Some(chat))?;
        self.session.user_active();
        // Drops those of the other chats, when none is wanted.
        flush_receipts(&self.shared).await;
        Ok(())
    }

    async fn set_typing(&self, chat: &str, active: bool) -> Result<()> {
        self.doing(chat, if active { ChatActivity::Typing } else { ChatActivity::Idle }).await
    }

    async fn set_recording(&self, chat: &str, active: bool) -> Result<()> {
        self.doing(chat, if active { ChatActivity::RecordingAudio } else { ChatActivity::Idle }).await
    }

    async fn load_older(&self, chat: &str, limit: u32) -> Result<bool> {
        self.shared.load_older(chat, limit).await
    }

    async fn load_around(&self, chat: &str, message: &str, _limit: u32) -> Result<bool> {
        self.shared.load_around(chat, message).await
    }

    async fn load_at(&self, chat: &str, anchor: &Anchor, _limit: u32) -> Result<Option<String>> {
        self.shared.load_at(chat, anchor).await
    }

    async fn contacts(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        self.shared.find_people(query).await
    }

    async fn start_chat(&self, contact: &str) -> Result<String> {
        self.shared.start_chat(contact).await
    }

    async fn create_group(&self, name: &str, members: &[String]) -> Result<String> {
        self.new_chat("group", name, None, None, members, &ChatSettings::default(), None).await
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
        if kind != "group" || parent.is_some() {
            bail!("only groups are made here");
        }
        self.session.user_active();
        self.shared.new_group(&Wanted { name, about, picture, members, settings }).await
    }

    async fn invite_preview(&self, link: &str) -> Result<ChatInfo> {
        self.shared.look_at(link).await
    }

    async fn join_chat(&self, link: &str, accept: bool) -> Result<String> {
        if !accept {
            bail!("nobody waits for an answer to an invitation");
        }
        self.session.user_active();
        self.shared.join_group(link).await
    }

    async fn chat_details(&self, chat: &str) -> Result<ChatDetails> {
        self.shared.details(chat).await
    }

    async fn chat_info(&self, chat: &str) -> Result<ChatInfo> {
        Ok(self.shared.open_page(chat))
    }

    async fn members(
        &self,
        chat: &str,
        query: Option<&str>,
        filter: MemberFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<MemberPage> {
        self.shared.members(chat, query, filter, cursor, limit).await
    }

    async fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        self.session.user_active();
        if let AdminAction::Invite { users } = action {
            let send = |user: String, invitation: wa::Message| async move {
                self.may_write(&user)?;
                self.deliver(&user, &outgoing::made_up_id(), invitation, None).await.map(drop)
            };
            return self.shared.invite_people(chat, users, PACE, send).await;
        }
        let mut result = self.shared.administer(chat, action).await?;
        if let AdminAction::Remove { users, delete_messages: true } = action {
            let gone = self.shared.taken_out(chat, users, &result)?;
            let delete = |message: String| async move { self.revoke(chat, &message).await };
            result.refused.extend(self.shared.take_back(chat, &gone, BETWEEN, delete).await?);
        }
        Ok(result)
    }

    async fn save_contact(&self, contact: &ContactEdit) -> Result<String> {
        self.shared.save_contact(contact).await
    }

    async fn remove_contact(&self, user: &str) -> Result<()> {
        self.shared.remove_contact(user).await
    }

    async fn fetch_media(&self, chat: &str, message: &str) -> Result<String> {
        media::fetch(&self.shared, chat, message).await
    }

    async fn fetch_media_part(&self, chat: &str, message: &str, part: MediaPart) -> Result<String> {
        match part {
            MediaPart::Main => media::fetch(&self.shared, chat, message).await,
            MediaPart::Motion => media::fetch_film(&self.shared, chat, message).await,
        }
    }

    async fn sticker_favorite(&self, file: &Path, favorite: bool) -> Result<()> {
        self.shared.star_sticker(file, favorite).await
    }

    async fn mirror_sticker(&self, file: &Path, _keywords: &[String]) -> Result<()> {
        self.shared.copy_sticker(file, true).await
    }

    async fn unmirror_sticker(&self, file: &Path) -> Result<()> {
        self.shared.copy_sticker(file, false).await
    }

    async fn remove_recent_sticker(&self, sticker: Option<&Sticker>) -> Result<()> {
        match sticker {
            Some(s) => self.shared.remove_recent_sticker(&stickers::from_hex(&s.id)?, s.last_used).await,
            None => self.shared.remove_recent_stickers().await,
        }
    }

    async fn call(&self, action: CallAction) -> Result<Option<String>> {
        self.session.user_active();
        self.shared.calls.clone().act(&self.shared, action).await
    }
}

#[cfg(test)]
pub mod tests {
    use confluence_core::backend::Host;
    use whatsapp_rust::test_support::CallFixture;
    use whatsapp_rust::types::events::{Disconnected, ReachoutTimelockUpdate, ServerAck};
    use whatsapp_rust::types::presence::ReceiptType;
    use whatsapp_rust::wacore::net::DisconnectReason;
    use whatsapp_rust::wacore::store::traits::AppStateSyncKey;
    use whatsapp_rust::wacore_binary::Node;
    use whatsapp_rust::wacore_binary::builder::NodeBuilder;
    use whatsapp_rust::waproto::whatsapp::message as pb;
    use whatsapp_rust::{ClientUploadError, ReachoutTimelock};

    use super::*;
    use crate::gates::Gates;
    use crate::media::Shape;
    use crate::session;
    use crate::tests::{Daemon, Scratch, envelope, receipt};

    const ANA: &str = "34600111222@s.whatsapp.net";

    fn backend(name: &str) -> (Scratch, Arc<Daemon>, Whatsapp) {
        let dir = Scratch::new(name);
        let host = Arc::new(Daemon::at(dir.path()));
        let backend = Whatsapp::new(host.clone(), "wa-1").unwrap();
        (dir, host, backend)
    }

    /// A backend whose client is connected to the library's made-up server.
    pub async fn connected(name: &str) -> (Scratch, Arc<Daemon>, Whatsapp, CallFixture) {
        let (dir, host, backend) = backend(name);
        let fixture = CallFixture::new().await.unwrap();
        backend.shared().set_client(Some(fixture.client().clone()));
        backend.shared().refresh_me();
        (dir, host, backend, fixture)
    }

    /// Files a text the account sent from its phone so many minutes ago.
    fn sent_before(wa: &Whatsapp, chat: &str, id: &str, minutes: i64) {
        let mut info = envelope(id, chat, "34999@s.whatsapp.net", None);
        info.timestamp = whatsapp_rust::wacore::time::from_secs(now_ms() / 1000 - minutes * 60).unwrap();
        wa.shared().on_message(&wa::Message::text("mine"), &info, None);
    }

    /// What was sent with that name, leaving out the rest.
    pub fn sent(fixture: &CallFixture, tag: &str) -> Vec<Node> {
        fixture.outgoing_stanzas().unwrap().into_iter().filter(|n| n.tag == tag).collect()
    }

    pub fn attr(node: &Node, name: &str) -> Option<String> {
        node.attrs.get(name).map(|v| v.as_str().to_string())
    }

    #[tokio::test]
    async fn quoted_media_carries_the_context() {
        let (_dir, _, wa) = backend("quote");
        wa.shared().on_message(&wa::Message::text("where?"), &envelope("Q1", ANA, ANA, None), None);
        let kinds: [fn(&mut wa::Message); 5] = [
            |m| m.image_message = MessageField::some(pb::ImageMessage::default()),
            |m| m.video_message = MessageField::some(pb::VideoMessage::default()),
            |m| m.audio_message = MessageField::some(pb::AudioMessage::default()),
            |m| m.document_message = MessageField::some(pb::DocumentMessage::default()),
            |m| m.sticker_message = MessageField::some(pb::StickerMessage::default()),
        ];
        for fill in kinds {
            let mut message = wa::Message::default();
            fill(&mut message);
            message.set_context_info(outgoing::quote(wa.shared(), ANA, "Q1", ANA).unwrap().unwrap());
            let context = message.context_info().unwrap();
            assert_eq!((context.stanza_id.as_deref(), context.participant.as_deref()), (Some("Q1"), Some(ANA)));
            assert_eq!(context.quoted_message.as_option().unwrap().text_content(), Some("where?"));
            // It is filed as a reply here as well.
            let Action::Show(body) = convert::action(&message) else { panic!("it is shown") };
            assert_eq!(body.reply_to.as_deref(), Some("Q1"));
        }
        // Without a quote, or with one of something unknown, it goes as it is.
        for quoted in [None, Some("Q2")] {
            let options = SendOptions { reply_to: quoted.map(Into::into), ..SendOptions::default() };
            assert_eq!(outgoing::words(wa.shared(), ANA, "", &[], &options).unwrap(), (String::new(), None));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recording_and_listening_are_told() {
        let (_dir, _, wa, fixture) = connected("told").await;
        wa.set_typing(ANA, true).await.unwrap();
        wa.set_recording(ANA, true).await.unwrap();
        wa.set_recording(ANA, false).await.unwrap();
        let states: Vec<_> = sent(&fixture, "chatstate")
            .iter()
            .map(|n| {
                let state = &n.children().unwrap()[0];
                (attr(n, "to").unwrap(), state.tag.to_string(), attr(state, "media"))
            })
            .collect();
        let state = |tag: &str, media: Option<&str>| (ANA.to_string(), tag.to_string(), media.map(str::to_string));
        assert_eq!(states, [state("composing", None), state("composing", Some("audio")), state("paused", None)]);

        // The receipt goes where the note came from.
        let group = "120363000000000001@g.us";
        wa.shared().on_message(&wa::Message::text("a note"), &envelope("V1", ANA, ANA, None), None);
        wa.shared().on_message(&wa::Message::text("a note"), &envelope("V2", group, "99887766@lid", Some(ANA)), None);
        wa.mark_played(ANA, "V1").await.unwrap();
        wa.mark_played(group, "V2").await.unwrap();
        assert!(wa.mark_played(ANA, "V3").await.is_err());
        // Nobody is told in a channel.
        wa.mark_played("120363000000000002@newsletter", "V4").await.unwrap();
        let receipts: Vec<_> = sent(&fixture, "receipt")
            .iter()
            .map(|n| ["type", "to", "id", "participant"].map(|name| attr(n, name).unwrap_or_default()))
            .collect();
        assert_eq!(receipts, [["played", ANA, "V1", ""], ["played", group, "V2", "99887766@lid"]]);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn own_texts_are_edited_and_deleted_for_everyone() {
        let (_dir, host, wa, fixture) = connected("edit").await;
        let peer = fixture.peer().to_string();
        wa.shared().on_message(&wa::Message::text("when?"), &envelope("Q1", &peer, &peer, None), None);
        let id = answered(&wa, &fixture, None, wa.send_text(&peer, "tomorow", Some("Q1"))).await.unwrap();
        let bold = TextEntity { start: 0, len: 8, kind: "bold".into(), ..TextEntity::default() };
        wa.edit_message(&peer, &id, "tomorrow", Some(std::slice::from_ref(&bold))).await.unwrap();
        assert_eq!(wa.shared().store.message(&peer, &id).unwrap().unwrap().text_content(), Some("*tomorrow*"));
        assert_eq!(host.get_message("", &peer, &id).unwrap().entities, std::slice::from_ref(&bold));
        wa.edit_text(&peer, &id, "tomorrow").await.unwrap();
        let m = host.get_message("", &peer, &id).unwrap();
        assert_eq!(m.content, Content::Text { body: "tomorrow".into() });
        assert_eq!((m.edited, m.reply_to.as_deref()), (true, Some("Q1")));
        // Said without a word about its formatting, it has the same.
        assert_eq!(m.entities, [bold]);
        assert_eq!(m.reply.unwrap().text, "when?");
        wa.delete_message(&peer, &id).await.unwrap();
        assert_eq!(host.get_message("", &peer, &id).unwrap().content, Content::Deleted);
        // A message, its edits and its deletion, each with an id of its own.
        let messages = sent(&fixture, "message");
        let edits: Vec<_> = messages.iter().map(|n| attr(n, "edit").unwrap_or_default()).collect();
        assert_eq!(edits, ["", "1", "1", "7"]);
        assert_eq!(attr(&messages[0], "id").as_deref(), Some(id.as_str()));
        assert!(messages[1..].iter().all(|n| attr(n, "id").as_deref() != Some(id.as_str())));

        // What others wrote stays theirs, and a file is no text.
        assert!(wa.edit_text(&peer, "Q1", "never").await.is_err());
        assert!(wa.delete_message(&peer, "Q1").await.is_err());
        assert!(wa.edit_text(&peer, &id, "again").await.is_err());
        assert_eq!(host.get_message("", &peer, "Q1").unwrap().content, Content::Text { body: "when?".into() });
        assert_eq!(sent(&fixture, "message").len(), 4);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edit_keeps_the_formatting_it_says_nothing_of() {
        let (_dir, host, wa, fixture) = connected("edit-kept").await;
        let peer = fixture.peer().to_string();
        let mention = |start: u32| TextEntity {
            start,
            len: 13,
            kind: "mention".into(),
            value: Some(ANA.into()),
            ..TextEntity::default()
        };
        let bold = |start: u32| TextEntity { start, len: 9, kind: "bold".into(), ..TextEntity::default() };
        let text = "+34600111222";
        let body = format!("this is important, @{text}");
        let written = Outgoing::Text { body: body.clone(), entities: vec![bold(8), mention(19)] };
        let options = confluence_core::model::SendOptions::default();
        let id = answered(&wa, &fixture, None, wa.send(&peer, &written, &options)).await.unwrap();
        let shown = || {
            let m = host.get_message("", &peer, &id).unwrap();
            let Content::Text { body } = m.content else { panic!("not a text") };
            (body, m.entities)
        };
        let kept = || {
            let message = wa.shared().store.message(&peer, &id).unwrap().unwrap();
            let context = message.context_info().cloned().unwrap_or_default();
            (message.text_content().unwrap_or_default().to_string(), context.mentioned_jid)
        };
        assert_eq!(shown(), (body.clone(), vec![bold(8), mention(19)]));

        wa.edit_message(&peer, &id, &format!("{body}!"), None).await.unwrap();
        assert_eq!(shown(), (format!("{body}!"), vec![bold(8), mention(19)]));
        assert_eq!(kept(), ("this is *important*, @34600111222!".into(), vec![ANA.to_string()]));
        // Whatever is written before them moves them.
        wa.edit_text(&peer, &id, &format!("Oh, {body}!")).await.unwrap();
        assert_eq!(shown(), (format!("Oh, {body}!"), vec![bold(12), mention(23)]));
        assert_eq!(kept(), ("Oh, this is *important*, @34600111222!".into(), vec![ANA.to_string()]));
        // Without the name nobody is mentioned.
        wa.edit_text(&peer, &id, "this is important").await.unwrap();
        assert_eq!((shown(), kept()), (("this is important".into(), vec![bold(8)]), ("this is *important*".into(), vec![])));
        // Whoever says that there is no formatting is taken at their word.
        wa.edit_message(&peer, &id, "this is important", Some(&[])).await.unwrap();
        assert_eq!((shown().1, kept().0.as_str()), (vec![], "this is important"));
        fixture.shutdown().await.unwrap();
    }

    /// The others ignore what comes too late, so it must not look done here.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_edit_or_deletion_is_refused() {
        let (_dir, host, wa, fixture) = connected("late").await;
        let peer = fixture.peer().to_string();
        let hours = |n: i64| n * 60;
        for (id, minutes) in [("M1", 14), ("M2", 16), ("M3", hours(59)), ("M4", hours(61))] {
            sent_before(&wa, &peer, id, minutes);
        }
        let content = |id: &str| host.get_message("", &peer, id).unwrap().content;
        let mine = Content::Text { body: "mine".into() };
        let why = |e: anyhow::Error| e.downcast::<Refused>().unwrap().0;

        wa.edit_text(&peer, "M1", "other").await.unwrap();
        assert_eq!(content("M1"), Content::Text { body: "other".into() });
        assert_eq!(why(wa.edit_text(&peer, "M2", "other").await.unwrap_err()), "It can no longer be edited");
        assert_eq!(content("M2"), mine);

        wa.delete_message(&peer, "M3").await.unwrap();
        assert_eq!(content("M3"), Content::Deleted);
        assert_eq!(
            why(wa.delete_message(&peer, "M4").await.unwrap_err()),
            "Messages can only be deleted for everyone during 2 days and 12 hours"
        );
        assert_eq!(content("M4"), mine);
        // Only what was done went out.
        assert_eq!(sent(&fixture, "message").len(), 2);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn without_a_connection_nothing_changes() {
        let (_dir, host, wa) = backend("offline");
        sent_before(&wa, ANA, "M1", 1);
        for e in [wa.edit_text(ANA, "M1", "other").await, wa.delete_message(ANA, "M1").await] {
            assert_eq!(e.unwrap_err().to_string(), "WhatsApp is not connected");
        }
        let m = host.get_message("", ANA, "M1").unwrap();
        assert_eq!((m.content, m.edited), (Content::Text { body: "mine".into() }, false));
        // What somebody is doing now is of no use later.
        wa.set_recording(ANA, true).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn text_is_kept_with_its_secret() {
        let (_dir, _, wa, fixture) = connected("kept").await;
        let peer = fixture.peer().to_string();
        let id = answered(&wa, &fixture, None, wa.send_text(&peer, "remember this", None)).await.unwrap();
        let entry = wa.shared().store.entry(&peer, &id).unwrap().unwrap();
        assert_eq!(entry.kind.as_deref(), Some("text"));
        assert!(entry.secret.is_some_and(|s| s != [0; 32]));
        assert_eq!(wa.shared().store.message(&peer, &id).unwrap().unwrap().text_content(), Some("remember this"));
        // No two messages share it.
        let other = answered(&wa, &fixture, None, wa.send_text(&peer, "remember this", None)).await.unwrap();
        assert_ne!(wa.shared().store.entry(&peer, &other).unwrap().unwrap().secret, entry.secret);

        // The new words of an edit are what is kept.
        wa.edit_text(&peer, &id, "remember that").await.unwrap();
        assert_eq!(wa.shared().store.message(&peer, &id).unwrap().unwrap().text_content(), Some("remember that"));
        assert_eq!(wa.shared().store.entry(&peer, &id).unwrap().unwrap().secret, entry.secret);
        fixture.shutdown().await.unwrap();
    }

    fn failed(e: anyhow::Error) -> (&'static str, String) {
        let f = e.downcast::<SendFailed>().unwrap();
        (f.code, f.detail.unwrap())
    }

    #[tokio::test]
    async fn a_message_that_cannot_leave_says_why() {
        let (dir, _, wa) = backend("why");
        let offline = failed(wa.send_text(ANA, "hi", None).await.unwrap_err());
        assert_eq!(offline, (fail::OFFLINE, "WhatsApp is offline".to_string()));
        let media = |name: &str, kind| OutgoingMedia {
            path: dir.path().join(name).to_string_lossy().into_owned(),
            kind,
            ..OutgoingMedia::default()
        };
        assert_eq!(failed(wa.send_media(ANA, media("a", MediaKind::File)).await.unwrap_err()).0, fail::OFFLINE);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_cannot_leave_says_why() {
        let (dir, _, wa, fixture) = connected("files").await;
        let peer = fixture.peer().to_string();
        let send = async |name: &str, kind| {
            let path = dir.path().join(name).to_string_lossy().into_owned();
            let media = OutgoingMedia { path, kind, ..OutgoingMedia::default() };
            failed(wa.send_media(&peer, media).await.unwrap_err())
        };
        assert_eq!(send("gone", MediaKind::File).await.0, fail::FILE_MISSING);
        // As large as it says, without taking the room.
        std::fs::File::create(dir.path().join("large")).unwrap().set_len(201 * 1024 * 1024).unwrap();
        let large = (fail::TOO_LARGE, "The file is too large for this network".to_string());
        assert_eq!(send("large", MediaKind::Video).await, large);
        std::fs::write(dir.path().join("text"), b"no picture").unwrap();
        assert_eq!(send("text", MediaKind::Sticker).await.0, fail::BAD_MEDIA);
        assert!(sent(&fixture, "message").is_empty());
        fixture.shutdown().await.unwrap();
    }

    #[test]
    fn somebody_taken_out_is_not_listed() {
        let me = Me { pn: Some("34999@s.whatsapp.net".into()), lid: Some("5555@lid".into()), name: String::new() };
        let jid = |s: &str| s.parse::<Jid>().unwrap();
        assert!(lists(&me, [&jid(ANA), &jid("5555@lid")].into_iter()));
        assert!(lists(&me, [&jid("34999@s.whatsapp.net")].into_iter()));
        assert!(!lists(&me, [&jid(ANA)].into_iter()) && !lists(&me, [].into_iter()));
        assert!(!lists(&Me::default(), [&jid(ANA)].into_iter()));
    }

    #[tokio::test]
    async fn what_this_account_can_do() {
        let (_dir, _, wa) = backend("caps");
        let told = [cap::SEND_TOKEN, cap::ACCOUNT_PROXY, cap::CONTACTS_EDIT, cap::NEW_GROUP, cap::NEW_JOIN];
        assert_eq!(wa.caps(), told);
        assert_eq!((wa.limits(), wa.limits().pinned_chats), (rights::account_limits(), Some(3)));
        assert_eq!(wa.limits().contact_fields, ["last"]);
        let features = wa.features();
        assert!(features.copies_apart && features.contacts && features.new_group && features.details);
        // The server allows more than what is carried out here.
        *lock(&wa.shared().gates) = Gates { schedule: true, schedule_files: true, assign: true };
        assert_eq!(wa.caps(), told);
    }

    // One message, however often it is tried

    /// The word of the server on a message: an error code, or none when it has
    /// it.
    fn ack(id: &str, error: Option<&str>) -> Event {
        let ack = ServerAck::builder().id(id.into()).class("message".into());
        Event::ServerAck(ack.maybe_error(error.map(str::to_string)).build())
    }

    /// Lets something be sent, with a server that says this of every message.
    async fn answered<T>(
        wa: &Whatsapp,
        fixture: &CallFixture,
        error: Option<&str>,
        sending: impl Future<Output = T>,
    ) -> T {
        // By number: one that is sent again has the id it had.
        let mut before = ids(fixture).len();
        let server = async {
            loop {
                for id in ids(fixture).drain(..).skip(before) {
                    session::deliver(wa.shared(), ack(&id, error));
                    before += 1;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            done = sending => done,
            () = server => unreachable!(),
        }
    }

    fn text(body: &str) -> Outgoing {
        Outgoing::Text { body: body.into(), entities: Vec::new() }
    }

    fn under(local: &str) -> SendOptions {
        SendOptions { local_id: Some(local.into()), ..SendOptions::default() }
    }

    fn pending(host: &Daemon, chat: &str, local: &str) {
        let id = local.to_string();
        host.upsert_message(Message { chat: chat.into(), id, outgoing: true, ..Message::default() }, false);
    }

    /// The ids of the messages that left, in order.
    fn ids(fixture: &CallFixture) -> Vec<String> {
        sent(fixture, "message").iter().filter_map(|n| attr(n, "id")).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn resend_reuses_token() {
        let (_dir, host, wa, fixture) = connected("again").await;
        let peer = fixture.peer().to_string();
        pending(&host, &peer, "local-1");
        // Nobody confirms the first try.
        let lost = wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap_err();
        assert_eq!(failed(lost).0, fail::UNCONFIRMED);
        assert!(host.get_message("", &peer, "local-1").is_some());
        let id = answered(&wa, &fixture, None, wa.send(&peer, &text("hi"), &under("local-1"))).await.unwrap();
        assert_eq!(ids(&fixture), [id.clone(), id.clone()]);
        // The row of the first try became the message.
        let m = host.get_message("", &peer, &id).unwrap();
        assert_eq!((m.replaces.as_deref(), m.status), (Some("local-1"), Delivery::Sent));
        assert!(host.get_message("", &peer, "local-1").is_none());
        // Another message is another one.
        let other = answered(&wa, &fixture, None, wa.send(&peer, &text("hi"), &under("local-2"))).await.unwrap();
        assert_ne!(other, id);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_acked_token_does_not_send_again() {
        let (_dir, _, wa, fixture) = connected("done").await;
        let peer = fixture.peer().to_string();
        let id = answered(&wa, &fixture, None, wa.send(&peer, &text("hi"), &under("local-1"))).await.unwrap();
        // The service may not have heard that it went.
        assert_eq!(wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap(), id);
        assert_eq!(ids(&fixture), std::slice::from_ref(&id));
        // Not even a connection is needed to know.
        wa.shared().set_client(None);
        assert_eq!(wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap(), id);
        // What was kept for another try is gone.
        assert!(wa.shared().store.known_token("local-1").unwrap().unwrap().extra.is_none());
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ack_answers_the_send() {
        let (_dir, host, wa, fixture) = connected("ack").await;
        session::listen(wa.shared(), fixture.client());
        let peer = fixture.peer().to_string();
        let options = under("local-1");
        let item = text("hi");
        let sending = wa.send(&peer, &item, &options);
        let server = async {
            while ids(&fixture).is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // It left, and nobody says that it arrived.
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(lock(&host.messages).is_empty());
            let id = ids(&fixture)[0].clone();
            // One for something else that happens to have its id.
            let of = |class: &str| NodeBuilder::new("ack").attr("id", id.as_str()).attr("class", class);
            fixture.inject(of("receipt").attr("from", peer.as_str()).build()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(lock(&host.messages).is_empty());
            fixture.inject(of("message").attr("from", peer.as_str()).build()).await.unwrap();
        };
        let id = tokio::join!(sending, server).0.unwrap();
        let m = host.get_message("", &peer, &id).unwrap();
        assert_eq!((m.status, m.outgoing, m.content), (Delivery::Sent, true, Content::Text { body: "hi".into() }));
        // Nothing is left to be told later.
        assert!(lock(&host.outcomes).is_empty() && lock(&wa.shared().acks).is_empty());
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nack_is_an_error_with_its_code() {
        let (_dir, host, wa, fixture) = connected("nack").await;
        let peer = fixture.peer().to_string();
        let rows = [
            ("403", fail::NOT_ALLOWED, "You cannot send messages here"),
            ("463", fail::REFUSED_BY_PEER, "The other side does not accept this message"),
            ("479", fail::OTHER, "WhatsApp: refused (479)"),
        ];
        for (code, name, sentence) in rows {
            let e = answered(&wa, &fixture, Some(code), wa.send(&peer, &text("hi"), &under(code))).await.unwrap_err();
            assert_eq!(failed(e), (name, sentence.to_string()));
        }
        // The same code when the account is the reason.
        wa.shared().on_message(&wa::Message::text("hello"), &envelope("A1", &peer, &peer, None), None);
        restrict(&wa, true);
        let e = answered(&wa, &fixture, Some("463"), wa.send(&peer, &text("hi"), &under("new"))).await.unwrap_err();
        assert_eq!(failed(e).0, fail::ACCOUNT);
        let e = answered(&wa, &fixture, Some("429"), wa.send(&peer, &text("hi"), &under("slow"))).await.unwrap_err();
        let until = e.downcast::<SendFailed>().unwrap().retry_at;
        assert!(until.is_some() && *lock(&host.waits) == [until]);
        assert_eq!((lock(&host.messages).len(), sent(&fixture, "message").len()), (1, 5));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_ack_before_the_call_returns_is_not_lost() {
        let (_dir, host, wa, fixture) = connected("early").await;
        let peer = fixture.peer().to_string();
        // The id is known from an earlier try, and so its answer can be there
        // before this one has handed the message over.
        let token = wa.token(&peer, "local-1").unwrap();
        let early = async {
            while !wa.shared().answer(&token.id, None) {
                tokio::task::yield_now().await;
            }
        };
        let item = text("hi");
        let options = under("local-1");
        let (id, ()) = tokio::join!(wa.send(&peer, &item, &options), early);
        assert_eq!(id.unwrap(), token.id);
        assert_eq!(host.get_message("", &peer, &token.id).unwrap().status, Delivery::Sent);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_receipt_counts_as_an_ack() {
        let (_dir, host, wa, fixture) = connected("receipt").await;
        let peer = fixture.peer().to_string();
        let shared = wa.shared().clone();
        // She has it; and in the other case, another device of the account.
        for (local, echo) in [("local-1", false), ("local-2", true)] {
            let item = text("hi");
            let options = under(local);
            let known = ids(&fixture).len();
            let server = async {
                while ids(&fixture).len() == known {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let id = ids(&fixture)[known].clone();
                if echo {
                    let info = envelope(&id, &peer, "34999:7@s.whatsapp.net", None);
                    shared.on_message(&wa::Message::text("hi"), &info, None);
                } else {
                    shared.on_event(&receipt(&peer, &peer, false, &[&id], ReceiptType::Read));
                }
            };
            let id = tokio::join!(wa.send(&peer, &item, &options), server).0.unwrap();
            let m = host.get_message("", &peer, &id).unwrap();
            assert_eq!(m.replaces.as_deref(), Some(local));
            assert_eq!(m.status, if echo { Delivery::Sent } else { Delivery::Read });
        }
        assert_eq!(lock(&host.messages).len(), 2);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pause_outlives_the_answers_to_older_messages() {
        let (_dir, host, wa, fixture) = connected("pause").await;
        let peer = fixture.peer().to_string();
        let (one, two, item) = (under("local-1"), under("local-2"), text("hi"));
        let named = |local: &str| wa.shared().store.known_token(local).unwrap().unwrap().id;
        // Two leave together. The pause comes as the answer to one of them,
        // and the other one is taken all the same.
        let server = async {
            while ids(&fixture).len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            session::deliver(wa.shared(), ack(&named("local-2"), Some("429")));
            until("the pause is told", || !lock(&host.waits).is_empty()).await;
            session::deliver(wa.shared(), ack(&named("local-1"), None));
        };
        let (first, second, ()) = tokio::join!(wa.send(&peer, &item, &one), wa.send(&peer, &item, &two), server);
        assert!(first.is_ok() && second.is_err());
        let asked = lock(&host.waits).clone();
        assert!(matches!(asked[..], [Some(_)]), "{asked:?}");
        // One that leaves during the pause and is taken shows that it is over.
        answered(&wa, &fixture, None, wa.send(&peer, &item, &two)).await.unwrap();
        assert_eq!(*lock(&host.waits), [asked[0], None]);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn silence_is_unconfirmed() {
        let (_dir, host, wa, fixture) = connected("silence").await;
        let peer = fixture.peer().to_string();
        let e = wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap_err();
        assert_eq!(failed(e), (fail::UNCONFIRMED, "The network did not confirm it. It may have arrived".to_string()));
        assert!(lock(&host.messages).is_empty() && lock(&wa.shared().acks).is_empty());
        // A lost connection is not waited out.
        let began = std::time::Instant::now();
        let (item, options) = (text("hi"), under("local-2"));
        let lost = async {
            while ids(&fixture).len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let gone = Disconnected::builder().reason(DisconnectReason::StreamEnded).build();
            session::deliver(wa.shared(), Event::Disconnected(gone));
        };
        let e = tokio::join!(wa.send(&peer, &item, &options), lost).0.unwrap_err();
        assert_eq!(failed(e).0, fail::UNCONFIRMED);
        assert!(began.elapsed() < Duration::from_millis(1900));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_ack_repairs_the_row() {
        let (_dir, host, wa, fixture) = connected("late-ack").await;
        let peer = fixture.peer().to_string();
        for local in ["local-1", "local-2", "local-3"] {
            pending(&host, &peer, local);
            wa.send(&peer, &text(local), &under(local)).await.unwrap_err();
        }
        wa.send_text(&peer, "from elsewhere", None).await.unwrap_err();
        let ids = ids(&fixture);
        session::deliver(wa.shared(), ack(&ids[0], None));
        until("the row is repaired", || lock(&host.outcomes).len() == 1).await;
        let (local, id, why) = lock(&host.outcomes)[0].clone();
        assert_eq!((local.as_str(), id.as_ref()), ("local-1", Some(&ids[0])));
        assert!(why.is_none());
        let m = host.get_message("", &peer, &ids[0]).unwrap();
        assert_eq!((m.content, m.status), (Content::Text { body: "local-1".into() }, Delivery::Sent));
        assert!(host.get_message("", &peer, "local-1").is_none());
        // A second one says nothing new, and the next try sends nothing.
        session::deliver(wa.shared(), ack(&ids[0], None));
        assert_eq!(wa.send(&peer, &text("local-1"), &under("local-1")).await.unwrap(), ids[0]);

        // Late, and refused.
        session::deliver(wa.shared(), ack(&ids[1], Some("403")));
        until("the reason is told", || lock(&host.outcomes).len() == 2).await;
        let (local, id, why) = lock(&host.outcomes)[1].clone();
        assert_eq!((local.as_str(), id.as_ref(), why.unwrap().code), ("local-2", Some(&ids[1]), fail::NOT_ALLOWED));
        assert!(host.get_message("", &peer, "local-2").is_some());

        // What the service gave no id is filed, and nobody is told of it.
        session::deliver(wa.shared(), ack(&ids[3], None));
        until("it is filed", || host.get_message("", &peer, &ids[3]).is_some()).await;
        assert!(host.get_message("", &peer, &ids[3]).unwrap().replaces.is_none());
        assert_eq!(lock(&host.outcomes).len(), 2);

        // A file the server lost afterwards goes up again under the same id.
        wa.shared().on_event(&receipt(&peer, &peer, false, &[&ids[0]], ReceiptType::ServerError));
        let (local, _, why) = lock(&host.outcomes)[2].clone();
        assert_eq!((local.as_str(), why.unwrap().code), ("local-1", fail::UPLOAD));
        let acked = || wa.shared().store.known_token("local-1").unwrap().unwrap().acked;
        assert!(!acked());
        // Until it does, that somebody read the message is no news of it.
        wa.shared().on_event(&receipt(&peer, &peer, false, &[&ids[0]], ReceiptType::Read));
        assert_eq!((lock(&host.outcomes).len(), acked()), (3, false));
        let again = answered(&wa, &fixture, None, wa.send(&peer, &text("local-1"), &under("local-1"))).await;
        assert_eq!((again.unwrap(), acked()), (ids[0].clone(), true));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_closed_chat_refuses_locally() {
        let (_dir, _, wa, fixture) = connected("closed").await;
        let peer = fixture.peer().to_string();
        wa.shared().store.close_chat(&peer);
        let e = wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap_err();
        let sentence = "To send and receive new messages in this chat, use your primary phone.".to_string();
        assert_eq!(failed(e), (fail::NOT_ALLOWED, sentence));
        let file = OutgoingMedia { local_id: Some("local-2".into()), ..OutgoingMedia::default() };
        assert!(wa.prepare(&peer, &file).await.is_err());
        // Nor what would arrive as something else than was asked for.
        let later = SendOptions { at: Some(now_ms() + 3_600_000), ..under("local-3") };
        assert_eq!(failed(wa.send(ANA, &text("hi"), &later).await.unwrap_err()).0, fail::KIND_NOT_ALLOWED);
        let once = OutgoingMedia { view_once: true, ..OutgoingMedia::default() };
        let once = wa.send(ANA, &Outgoing::Media(once), &under("local-4")).await;
        assert_eq!(failed(once.unwrap_err()).0, fail::KIND_NOT_ALLOWED);
        assert!(wa.send(ANA, &Outgoing::Dice { emoji: "🎲".into() }, &under("local-5")).await.is_err());
        assert!(sent(&fixture, "message").is_empty());
        fixture.shutdown().await.unwrap();
    }

    fn restrict(wa: &Whatsapp, active: bool) {
        let mut state = ReachoutTimelock::default();
        state.is_active = Some(active);
        state.time_enforcement_ends = Some((now_ms() / 1000 + 3600).to_string());
        wa.shared().on_event(&Event::ReachoutTimelockUpdate(ReachoutTimelockUpdate::builder().state(state).build()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_lock_stops_only_new_chats() {
        let (_dir, _, wa, fixture) = connected("locked").await;
        let peer = fixture.peer().to_string();
        let group = "120363000000000001@g.us";
        restrict(&wa, true);
        let e = wa.send(&peer, &text("hi"), &under("local-1")).await.unwrap_err().downcast::<SendFailed>().unwrap();
        assert_eq!(e.code, fail::ACCOUNT);
        assert!(e.retry_at.is_some_and(|until| until > now_ms()));
        assert!(sent(&fixture, "message").is_empty());
        // A group is nobody new, and neither is who wrote before.
        assert!(wa.may_write(group).is_ok());
        wa.shared().on_message(&wa::Message::text("hello"), &envelope("A1", &peer, &peer, None), None);
        answered(&wa, &fixture, None, wa.send(&peer, &text("hi"), &under("local-1"))).await.unwrap();
        assert!(wa.may_write(ANA).is_err());
        restrict(&wa, false);
        assert!(wa.may_write(ANA).is_ok());
        fixture.shutdown().await.unwrap();
    }

    // Files

    /// Where files go in a test. It answers with a picture, whatever it gets.
    #[derive(Default)]
    struct Shelf {
        /// How many of the first tries fail.
        fails: usize,
        tries: std::sync::Mutex<usize>,
        /// How long one takes.
        takes: Duration,
    }

    impl Shelf {
        fn tries(&self) -> usize {
            *lock(&self.tries)
        }
    }

    #[async_trait]
    impl Uploads for Shelf {
        async fn upload(&self, bytes: Vec<u8>, shape: Shape) -> Result<wa::Message, ClientUploadError> {
            tokio::time::sleep(self.takes).await;
            let n = {
                let mut tries = lock(&self.tries);
                *tries += 1;
                *tries
            };
            if n <= self.fails {
                return Err(ClientUploadError::NoHosts);
            }
            assert!(matches!(shape, Shape::Image(..)) && !bytes.is_empty());
            let mut i = pb::ImageMessage::default();
            i.direct_path = Some(format!("/{n}"));
            i.media_key = Some(vec![7; 32]);
            i.mimetype = Some("image/png".into());
            let mut m = wa::Message::default();
            m.image_message = MessageField::some(i);
            Ok(m)
        }
    }

    fn picture(dir: &Scratch, local: &str) -> OutgoingMedia {
        let path = dir.path().join("sea.png");
        image::RgbaImage::new(40, 20).save_with_format(&path, image::ImageFormat::Png).unwrap();
        OutgoingMedia {
            kind: MediaKind::Image,
            path: path.to_string_lossy().into_owned(),
            local_id: Some(local.into()),
            ..OutgoingMedia::default()
        }
    }

    /// Sends a picture by way of a shelf.
    async fn hand_in(wa: &Whatsapp, shelf: &Arc<Shelf>, chat: &str, media: &OutgoingMedia) -> Result<String> {
        let to = || Ok(shelf.clone() as Arc<dyn Uploads>);
        wa.send_from(chat, &Outgoing::Media(media.clone()), &SendOptions::default(), to).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn media_send_uses_the_token() {
        let (dir, host, wa, fixture) = connected("media").await;
        let (peer, shelf) = (fixture.peer().to_string(), Arc::new(Shelf::default()));
        wa.shared().on_message(&wa::Message::text("where?"), &envelope("Q1", &peer, &peer, None), None);
        pending(&host, &peer, "local-1");
        let media = OutgoingMedia { reply_to: Some("Q1".into()), ..picture(&dir, "local-1") };
        let id = answered(&wa, &fixture, None, hand_in(&wa, &shelf, &peer, &media)).await.unwrap();
        assert_eq!(ids(&fixture), std::slice::from_ref(&id));
        let token = wa.shared().store.known_token("local-1").unwrap().unwrap();
        assert_eq!((token.id.as_str(), token.acked, token.extra), (id.as_str(), true, None));
        let entry = wa.shared().store.entry(&peer, &id).unwrap().unwrap();
        assert_eq!(entry.secret, Some(token.secret));
        let m = host.get_message("", &peer, &id).unwrap();
        assert_eq!((m.replaces.as_deref(), m.reply_to.as_deref()), (Some("local-1"), Some("Q1")));
        let Content::Media(shown) = m.content else { panic!("not a file") };
        assert_eq!(shown.path.as_deref(), Some(media.path.as_str()));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_try_reuses_the_upload() {
        let (dir, _, wa, fixture) = connected("reuse").await;
        let (peer, shelf) = (fixture.peer().to_string(), Arc::new(Shelf { fails: 2, ..Shelf::default() }));
        let media = picture(&dir, "local-1");
        assert_eq!(failed(hand_in(&wa, &shelf, &peer, &media).await.unwrap_err()).0, fail::UNCONFIRMED);
        assert_eq!(shelf.tries(), 3);
        // Not even the file is needed again.
        std::fs::remove_file(&media.path).unwrap();
        assert_eq!(failed(hand_in(&wa, &shelf, &peer, &media).await.unwrap_err()).0, fail::UNCONFIRMED);
        assert_eq!((shelf.tries(), ids(&fixture).len()), (3, 2));

        // An old one is made again, and goes with the id it had.
        let store = &wa.shared().store;
        let mut kept = Kept::of(&store.known_token("local-1").unwrap().unwrap());
        kept.file.as_mut().unwrap().0 -= 25 * 3_600_000;
        store.set_token_extra("local-1", Some(&kept.encode())).unwrap();
        assert_eq!(failed(hand_in(&wa, &shelf, &peer, &media).await.unwrap_err()).0, fail::FILE_MISSING);
        let media = picture(&dir, "local-1");
        assert_eq!(failed(hand_in(&wa, &shelf, &peer, &media).await.unwrap_err()).0, fail::UNCONFIRMED);
        let ids = ids(&fixture);
        assert_eq!((shelf.tries(), ids.len()), (4, 3));
        assert!(ids.iter().all(|id| *id == ids[0]));

        // One that cannot be uploaded at all says so, after some tries.
        let full = Arc::new(Shelf { fails: 99, ..Shelf::default() });
        let e = hand_in(&wa, &full, &peer, &picture(&dir, "local-2")).await.unwrap_err();
        assert_eq!((failed(e).0, full.tries()), (fail::UPLOAD, 4));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn prepare_then_send_uploads_once() {
        let (dir, host, wa, fixture) = connected("prepare").await;
        let slow = Shelf { takes: Duration::from_millis(80), ..Shelf::default() };
        let (peer, shelf) = (fixture.peer().to_string(), Arc::new(slow));
        let media = picture(&dir, "local-1");
        let to = || Ok(shelf.clone() as Arc<dyn Uploads>);
        // The message comes while its file is still on the way.
        let sending = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            hand_in(&wa, &shelf, &peer, &media).await
        };
        let both = async { tokio::join!(wa.prepare_from(&peer, &media, to), sending) };
        let (prepared, id) = answered(&wa, &fixture, None, both).await;
        prepared.unwrap();
        assert_eq!((shelf.tries(), ids(&fixture)), (1, vec![id.unwrap()]));
        // And after it was sent there is nothing to prepare.
        wa.prepare_from(&peer, &media, to).await.unwrap();
        assert_eq!(shelf.tries(), 1);

        // By itself it sends nothing and shows nothing.
        wa.prepare_from(&peer, &picture(&dir, "local-2"), to).await.unwrap();
        wa.prepare_from(&peer, &OutgoingMedia { local_id: None, ..media }, to).await.unwrap();
        assert_eq!((shelf.tries(), ids(&fixture).len(), lock(&host.messages).len()), (2, 1, 1));
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn caption_marks() {
        let (dir, host, wa, fixture) = connected("caption").await;
        let (peer, shelf) = (fixture.peer().to_string(), Arc::new(Shelf::default()));
        let bold = TextEntity { start: 4, len: 3, kind: "bold".into(), ..TextEntity::default() };
        let named = TextEntity { start: 8, len: 4, kind: "mention".into(), value: Some(ANA.into()), emoji: None };
        let media = OutgoingMedia {
            caption: Some("the sea @Ana".into()),
            entities: vec![bold, named],
            ..picture(&dir, "local-1")
        };
        let id = answered(&wa, &fixture, None, hand_in(&wa, &shelf, &peer, &media)).await.unwrap();
        let kept = wa.shared().store.message(&peer, &id).unwrap().unwrap();
        let kept = kept.image_message.as_option().unwrap();
        assert_eq!(kept.caption.as_deref(), Some("the *sea* @34600111222"));
        let m = host.get_message("", &peer, &id).unwrap();
        let Content::Media(shown) = m.content else { panic!("not a file") };
        assert_eq!(shown.caption.as_deref(), Some("the sea @+34600111222"));
        let shown = m.entities.iter().map(|e| (e.kind.as_str(), e.start, e.len, e.value.as_deref()));
        assert_eq!(shown.collect::<Vec<_>>(), [("bold", 4, 3, None), ("mention", 8, 13, Some(ANA))]);
        // Without words there is no empty caption.
        let bare = answered(&wa, &fixture, None, hand_in(&wa, &shelf, &peer, &picture(&dir, "local-2"))).await.unwrap();
        let kept = wa.shared().store.message(&peer, &bare).unwrap().unwrap();
        assert!(kept.image_message.as_option().unwrap().caption.is_none());
        fixture.shutdown().await.unwrap();
    }

    /// Files a text of somebody else that nobody has read here.
    fn unread(wa: &Whatsapp, chat: &str, id: &str) {
        wa.shared().on_message(&wa::Message::text("hi"), &envelope(id, chat, chat, None), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_quiet_read_tells_nobody() {
        let (_dir, host, wa) = backend("quiet");
        let peer = "34600999888@s.whatsapp.net";
        let store = &wa.shared().store;
        // Read without a connection, both wait to be told.
        unread(&wa, ANA, "U1");
        unread(&wa, peer, "U2");
        wa.mark_read(ANA).await.unwrap();
        wa.mark_read(peer).await.unwrap();
        assert_eq!(store.pending_receipts().unwrap().len(), 2);
        unread(&wa, ANA, "U3");
        wa.mark_read_quietly(ANA).await.unwrap();
        assert_eq!(store.unread_count(ANA).unwrap(), 0);
        // Of that chat nothing waits any more, neither old nor new.
        let waiting: Vec<_> = store.pending_receipts().unwrap().into_iter().map(|g| g.ids).collect();
        assert_eq!(waiting, [["U2"]]);

        // Turned off, nothing at all does.
        host.set(|s| s.privacy.read_receipts = false);
        wa.settings_changed(&host.settings());
        assert!(store.pending_receipts().unwrap().is_empty());
        let fixture = CallFixture::new().await.unwrap();
        wa.shared().set_client(Some(fixture.client().clone()));
        unread(&wa, peer, "U4");
        wa.mark_read(peer).await.unwrap();
        assert_eq!(store.unread_count(peer).unwrap(), 0);
        assert!(sent(&fixture, "receipt").is_empty());
        host.set(|s| s.privacy.read_receipts = true);
        unread(&wa, peer, "U5");
        wa.mark_read(peer).await.unwrap();
        assert_eq!(sent(&fixture, "receipt").len(), 1);
        fixture.shutdown().await.unwrap();
    }

    /// Waits for something another task does.
    pub async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_account_shows_as_online_only_when_wanted() {
        let (_dir, host, wa, fixture) = connected("online").await;
        // The library says something of its own when it connects.
        until("it is connected", || !sent(&fixture, "presence").is_empty()).await;
        let shown = || -> Vec<_> { sent(&fixture, "presence")[1..].iter().filter_map(|n| attr(n, "type")).collect() };
        host.set(|s| s.privacy.online = false);
        wa.set_typing(ANA, true).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(shown().is_empty());

        host.set(|s| s.privacy.online = true);
        wa.settings_changed(&host.settings());
        wa.set_typing(ANA, true).await.unwrap();
        until("it shows", || shown() == ["available"]).await;
        // Another setting changes nothing.
        wa.settings_changed(&host.settings());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(shown(), ["available"]);
        host.set(|s| s.privacy.online = false);
        wa.settings_changed(&host.settings());
        wa.settings_changed(&host.settings());
        until("it hides", || shown() == ["available", "unavailable"]).await;
        wa.set_typing(ANA, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(shown(), ["available", "unavailable"]);
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_proxy_that_cannot_be_read_connects_nowhere() {
        let (_dir, host, wa) = backend("proxy");
        lock(&host.secrets).insert("proxy".into(), "ftp://ana:secret@host".into());
        let why = wa.connect().await.unwrap_err();
        assert!(!format!("{why:#}").contains("secret"));
        assert_eq!(why.downcast::<Refused>().unwrap().0, "This proxy address is not valid");
        assert!(wa.shared().client().is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_removed_recent_goes_on_both_sides() {
        use crate::stickers::{from_metadata, tests::metadata};
        use whatsapp_rust::types::events::RemoveRecentStickerUpdate;
        let (_dir, _, wa, fixture) = connected("recent").await;
        let store = &wa.shared().store;
        for fill in 1..=3 {
            store.note_sticker(&from_metadata(&metadata(fill), false).unwrap()).unwrap();
        }
        wa.shared().settings.linked_long_ago(store);
        // What the settings of the account are sealed with.
        let key = AppStateSyncKey { key_data: vec![5; 32], fingerprint: Vec::new(), timestamp: 1 };
        fixture.client().persistence_manager().backend().set_sync_key(&[0, 0, 0, 0, 0, 1], key).await.unwrap();
        let changes = || {
            let sync = |n: &Node| attr(n, "xmlns").as_deref() == Some("w:sync:app:state");
            let names = |n: &Node| attr(&n.children().unwrap()[0].children().unwrap()[0], "name").unwrap();
            sent(&fixture, "iq").iter().filter(|n| sync(n)).map(names).collect::<Vec<_>>()
        };

        // From here it goes to the phone. The made-up server refuses it, and
        // then it stays here as well.
        let sticker = serde_json::json!({ "id": "01".repeat(32), "path": "", "last_used": 1_800_000_000_000_i64 });
        let sticker: Sticker = serde_json::from_value(sticker).unwrap();
        assert!(wa.remove_recent_sticker(Some(&sticker)).await.is_err());
        assert_eq!(changes(), ["regular_low"]);
        assert_eq!(store.recent_stickers().unwrap().len(), 3);
        // Without the phone's word nothing else is asked for either.
        assert!(wa.remove_recent_sticker(None).await.is_err());
        assert_eq!((changes().len(), store.recent_stickers().unwrap().len()), (2, 3));

        // From the phone it comes here.
        let mut action = wa::sync_action_value::RemoveRecentStickerAction::default();
        action.last_sticker_sent_ts = Some(1_800_000_000_000);
        let update = RemoveRecentStickerUpdate::builder()
            .filehash(stickers::from_hex(&sticker.id).unwrap())
            .timestamp(whatsapp_rust::wacore::time::from_secs(1_800_000_000).unwrap())
            .action(Box::new(action))
            .from_full_sync(false);
        wa.shared().on_event(&Event::RemoveRecentStickerUpdate(update.build()));
        assert_eq!(store.recent_stickers().unwrap().len(), 2);
        fixture.shutdown().await.unwrap();
    }
}
