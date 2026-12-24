//! What the daemon asks of a WhatsApp account.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use confluence_core::backend::{Backend, HostRef, Refused, SendFailed};
use confluence_core::model::*;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use whatsapp_rust::{DeregistrationOutcome, SendError};
use whatsapp_rust::prelude::{SendOptions, *};
use whatsapp_rust::types::presence::ChatActivity;
use whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info;

use crate::convert::{self, Action};
use crate::errors::Failure;
use crate::jid::Target;
use crate::session::{Session, flush_receipts};
use crate::shared::{Me, Shared, check, lock, now_ms};
use crate::store::{Entry, ME, SideStore};
use crate::worker::{self, Job};
use crate::{background, errors, jid, media, outgoing, stickers, texts};

/// How long the phone gets to answer a request for older messages.
const HISTORY_TIMEOUT: Duration = Duration::from_secs(30);

/// How old a message may be to be edited or deleted for everyone. Later the
/// others ignore it, without a word: here it would look done. They allow some
/// more (5 minutes and 12 hours) for what is on its way.
const EDIT_WINDOW: Duration = Duration::from_secs(15 * 60);
const DELETE_WINDOW: Duration = Duration::from_secs(60 * 60 * 60);

fn is_past(window: Duration, sent: Timestamp) -> bool {
    now_ms() - sent > window.as_millis() as i64
}

/// Why something cannot be done, for the user.
fn refused<T>(why: &str) -> Result<T> {
    Err(Refused(why.into()).into())
}

/// How long a group gets to say who is in it.
const MEMBERS_TIMEOUT: Duration = Duration::from_secs(10);

/// What hangs on a switch of the server and is carried out here. Whatever the
/// server allows, nothing is offered that this version cannot do.
const CARRIED_OUT: &[&str] = &[];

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
        Ok(())
    }

    /// Why a message did not go out. Somebody who was taken out of a group
    /// gets the same answer as one who may not write in it: the group knows.
    async fn why_not(&self, client: &Client, to: &Jid, error: &SendError) -> SendFailed {
        let failed = errors::send_failed(error, now_ms());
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
            Ok(Err(e)) => !matches!(Failure::from(e).code, fail::NOT_ALLOWED | fail::CHAT_GONE),
            Err(_) => true,
        };
        if inside { failed } else { Failure::new(fail::NOT_MEMBER, texts::NOT_MEMBER).into() }
    }

    /// Sends a message and files it as the account's own.
    async fn send(&self, chat: &str, message: wa::Message, path: Option<String>) -> Result<String> {
        let to = Self::chat_jid(chat)?;
        self.may_write(chat)?;
        let client = self.sender()?;
        self.session.user_active();
        let secret = outgoing::new_secret();
        let message = outgoing::with_secret(message, secret);
        let id = client.generate_message_id();
        let mut options = SendOptions::default().with_message_id(id);
        let timer = self.shared.store.timer(chat)?;
        if timer > 0 {
            options = options.with_ephemeral_expiration(timer);
        }
        let sent = match client.send(SendRequest::new(&to, message).with_options(options)).await {
            Ok(sent) => sent,
            Err(e) => return Err(self.why_not(&client, &to, &e).await.into()),
        };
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
            order: self.shared.order(chat, &id),
            secret: convert::secret(&sent.message).or(Some(secret)),
            kind: Some(body.kind.into()),
            ..Entry::default()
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
        let message = check("reading a message", self.shared.store.message(chat, id));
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
        // Of an old message only what is shown of it was kept.
        let shown = || {
            let m = self.shared.host.get_message(&self.shared.account, chat, id)?;
            Some(wa::Message::text(match m.content {
                Content::Text { body } => body,
                other => other.preview(),
            }))
        };
        let kept = self.shared.store.message(chat, id).ok().flatten();
        let Some(quoted) = kept.or_else(shown) else { return Ok(None) };
        let to = Self::chat_jid(chat)?;
        let sender = Self::chat_jid(&entry.sender)?;
        Ok(Some(build_quote_context_with_info(id, &sender, &to, &to, &quoted)))
    }

    /// Makes a message an answer to `reply_to`, when there is one.
    fn answering(&self, chat: &str, reply_to: Option<&str>, mut message: wa::Message) -> Result<wa::Message> {
        if let Some(id) = reply_to
            && let Some(context) = self.quote(chat, id)?
        {
            message.set_context_info(context);
        }
        Ok(message)
    }

    fn target(&self, chat: &str, message: &str) -> Result<Target> {
        Target::of(&self.shared.store.entry(chat, message)?.context("no such message")?)
    }

    /// Tells the others what the user is doing in a chat.
    async fn doing(&self, chat: &str, what: ChatActivity) -> Result<()> {
        let to = Self::chat_jid(chat)?;
        let Ok(client) = self.shared.online() else { return Ok(()) };
        self.session.user_active();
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
            ..Features::default()
        }
    }

    fn caps(&self) -> Vec<String> {
        let switched = lock(&self.shared.gates).caps().into_iter().filter(|c| CARRIED_OUT.contains(c));
        [cap::ACCOUNT_PROXY].into_iter().chain(switched).map(str::to_string).collect()
    }

    fn settings_changed(&self, settings: &Settings) {
        self.session.settings_changed();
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
        let message = self.answering(chat, reply_to, wa::Message::text(body))?;
        self.send(chat, message, None).await
    }

    async fn send_media(&self, chat: &str, media: OutgoingMedia) -> Result<String> {
        // Before the upload, which can take long.
        self.may_write(chat)?;
        let client = self.sender()?;
        let message = media::outgoing(&client, &media).await?;
        let message = self.answering(chat, media.reply_to.as_deref(), message)?;
        let id = self.send(chat, message, Some(media.path.clone())).await?;
        if media.kind == MediaKind::Sticker {
            self.remember_sent_sticker(chat, &id, &media.path).await;
        }
        Ok(id)
    }

    async fn react(&self, chat: &str, message: &str, emoji: &str) -> Result<()> {
        let target = self.target(chat, message)?;
        let client = self.shared.online()?;
        self.session.user_active();
        client.send_reaction(&target.reference()?, emoji).await.map_err(errors::refused)?;
        self.shared.reaction(chat, message, ME, emoji);
        Ok(())
    }

    async fn edit_text(&self, chat: &str, message: &str, body: &str) -> Result<()> {
        let target = self.target(chat, message)?;
        let stored = self.shared.host.get_message(&self.shared.account, chat, message).context("no such message")?;
        if !stored.outgoing {
            return refused("Only your own messages can be edited");
        }
        // The new text would take the place of a file.
        if !matches!(stored.content, Content::Text { .. }) {
            return refused("Only text messages can be edited");
        }
        if is_past(EDIT_WINDOW, stored.ts) {
            return refused("It can no longer be edited");
        }
        let client = self.shared.online()?;
        self.session.user_active();
        // The whole message is replaced, what it answers included.
        let new = self.answering(chat, stored.reply_to.as_deref(), wa::Message::text(body))?;
        let Action::Show(shown) = convert::action(&new) else { bail!("not a text") };
        client.edit_message(EditRequest::new(target.reference()?, new)).await.map_err(errors::refused)?;
        // Who changes it is not told about it.
        self.shared.edit(chat, ME, true, message, *shown, now_ms());
        Ok(())
    }

    async fn delete_message(&self, chat: &str, message: &str) -> Result<()> {
        let entry = self.shared.store.entry(chat, message)?.context("no such message")?;
        // An admin may delete what others wrote, but the server does not
        // answer whether it did: here it would look deleted for everybody.
        if !entry.from_me {
            return refused("Only your own messages can be deleted for everyone");
        }
        if is_past(DELETE_WINDOW, entry.ts) {
            return refused("Messages can only be deleted for everyone during 2 days and 12 hours");
        }
        let target = Target::of(&entry)?;
        let client = self.shared.online()?;
        self.session.user_active();
        client.revoke_message(&target.reference()?).await.map_err(errors::refused)?;
        self.shared.revoke(chat, ME, true, message, false);
        Ok(())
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
        self.session.user_active();
        // Without network they go out with the next connection.
        flush_receipts(&self.shared).await;
        Ok(())
    }

    async fn mark_read_quietly(&self, chat: &str) -> Result<()> {
        self.shared.store.mark_read(chat, Timestamp::MAX, false)?;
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
            return Err(errors::refused(e));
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
mod tests {
    use confluence_core::backend::Host;
    use whatsapp_rust::test_support::CallFixture;
    use whatsapp_rust::wacore::store::traits::AppStateSyncKey;
    use whatsapp_rust::wacore_binary::Node;
    use whatsapp_rust::waproto::whatsapp::message as pb;

    use super::*;
    use crate::gates::Gates;
    use crate::tests::{Daemon, Scratch, envelope};

    const ANA: &str = "34600111222@s.whatsapp.net";

    fn backend(name: &str) -> (Scratch, Arc<Daemon>, Whatsapp) {
        let dir = Scratch::new(name);
        let host = Arc::new(Daemon::at(dir.path()));
        let backend = Whatsapp::new(host.clone(), "wa-1").unwrap();
        (dir, host, backend)
    }

    /// A backend whose client is connected to the library's made-up server.
    async fn connected(name: &str) -> (Scratch, Arc<Daemon>, Whatsapp, CallFixture) {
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
    fn sent(fixture: &CallFixture, tag: &str) -> Vec<Node> {
        fixture.outgoing_stanzas().unwrap().into_iter().filter(|n| n.tag == tag).collect()
    }

    fn attr(node: &Node, name: &str) -> Option<String> {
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
            let message = wa.answering(ANA, Some("Q1"), message).unwrap();
            let context = message.context_info().unwrap();
            assert_eq!((context.stanza_id.as_deref(), context.participant.as_deref()), (Some("Q1"), Some(ANA)));
            assert_eq!(context.quoted_message.as_option().unwrap().text_content(), Some("where?"));
            // It is filed as a reply here as well.
            let Action::Show(body) = convert::action(&message) else { panic!("it is shown") };
            assert_eq!(body.reply_to.as_deref(), Some("Q1"));
        }
        // Without a quote, or with one of something unknown, it goes as it is.
        for quoted in [None, Some("Q2")] {
            let mut message = wa::Message::default();
            message.image_message = MessageField::some(pb::ImageMessage::default());
            assert!(wa.answering(ANA, quoted, message).unwrap().context_info().is_none());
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
        let id = wa.send_text(&peer, "tomorow", Some("Q1")).await.unwrap();
        wa.edit_text(&peer, &id, "tomorrow").await.unwrap();
        let m = host.get_message("", &peer, &id).unwrap();
        assert_eq!(m.content, Content::Text { body: "tomorrow".into() });
        assert_eq!((m.edited, m.reply_to.as_deref()), (true, Some("Q1")));
        wa.delete_message(&peer, &id).await.unwrap();
        assert_eq!(host.get_message("", &peer, &id).unwrap().content, Content::Deleted);
        // A message, its edit and its deletion, each with an id of its own.
        let messages = sent(&fixture, "message");
        let edits: Vec<_> = messages.iter().map(|n| attr(n, "edit").unwrap_or_default()).collect();
        assert_eq!(edits, ["", "1", "7"]);
        assert_eq!(attr(&messages[0], "id").as_deref(), Some(id.as_str()));
        assert!(messages[1..].iter().all(|n| attr(n, "id").as_deref() != Some(id.as_str())));

        // What others wrote stays theirs, and a file is no text.
        assert!(wa.edit_text(&peer, "Q1", "never").await.is_err());
        assert!(wa.delete_message(&peer, "Q1").await.is_err());
        assert!(wa.edit_text(&peer, &id, "again").await.is_err());
        assert_eq!(host.get_message("", &peer, "Q1").unwrap().content, Content::Text { body: "when?".into() });
        assert_eq!(sent(&fixture, "message").len(), 3);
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
        let id = wa.send_text(&peer, "remember this", None).await.unwrap();
        let entry = wa.shared().store.entry(&peer, &id).unwrap().unwrap();
        assert_eq!(entry.kind.as_deref(), Some("text"));
        assert!(entry.secret.is_some_and(|s| s != [0; 32]));
        assert_eq!(wa.shared().store.message(&peer, &id).unwrap().unwrap().text_content(), Some("remember this"));
        // No two messages share it.
        let other = wa.send_text(&peer, "remember this", None).await.unwrap();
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
        assert_eq!(wa.caps(), [cap::ACCOUNT_PROXY]);
        assert_eq!(wa.limits(), AccountLimits::default());
        assert!(wa.features().copies_apart);
        // The server allows more than what is carried out here.
        *lock(&wa.shared().gates) = Gates { schedule: true, schedule_files: true, assign: true };
        assert_eq!(wa.caps(), [cap::ACCOUNT_PROXY]);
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
    async fn until(what: &str, done: impl Fn() -> bool) {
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
