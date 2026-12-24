//! One connection to Telegram, with the session kept in the side store.

use std::io;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Error, Result};
use grammers_client::Client;
use grammers_mtsender::{
    ConnectionParams, InvocationError, RetryContext, RetryPolicy, SenderPool, SenderPoolFatHandle,
};
use grammers_session::types::{ChannelKind, DcOption, PeerAuth, PeerId, PeerInfo, PeerKind, UpdateState, UpdatesState};
use grammers_session::updates::UpdatesLike;
use grammers_session::{BoxFuture, Session};
use grammers_tl_types::{self as tl, Identifiable};
use confluence_core::model::Timestamp;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::peers::{Kind, Peer};
use crate::shared::{lock, now_ms};
use crate::store::SideStore;
use crate::words;

/// Longest pause, in seconds, that any request sits out without a word.
const SHORT_WAIT: u32 = 3;
/// Longest pause the server may ask for before a request that nobody else
/// would repeat fails instead.
const MAX_FLOOD_WAIT: u32 = 120;
/// The same while signing in: somebody is looking at the dialog, and a login
/// gives up on an answer long before the pause above is over.
const LOGIN_FLOOD_WAIT: u32 = 10;
/// How often one request waits for the server.
const FLOOD_TRIES: u32 = 3;
/// Updates held while earlier ones are being stored.
const UPDATES_HELD: NonZeroUsize = NonZeroUsize::new(4096).unwrap();

/// What a request does when the server asks for a pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pauses {
    /// Sits it out, as `Link::call` does.
    SatOut,
    /// Comes back with it, as `Link::call_now` does.
    Told,
}

/// grammers' view of the side store.
struct Keys(Arc<SideStore>);

fn local(e: Error) -> io::Error {
    io::Error::other(format!("{e:#}"))
}

impl Session for Keys {
    type Error = io::Error;

    fn home_dc_id(&self) -> io::Result<i32> {
        Ok(self.0.home_dc())
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move { self.0.set_home_dc(dc_id).map_err(local) })
    }

    fn dc_option(&self, dc_id: i32) -> io::Result<Option<DcOption>> {
        Ok(self.0.dc(dc_id))
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, io::Result<()>> {
        let dc_option = dc_option.clone();
        Box::pin(async move { self.0.set_dc(&dc_option).map_err(local) })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, io::Result<Option<PeerInfo>>> {
        Box::pin(async move {
            let known = match peer.bot_api_dialog_id() {
                Some(id) => self.0.peer(id),
                None => self.0.me(),
            };
            Ok(known.map_err(local)?.map(|p| describe(&p)))
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let me = matches!(peer, PeerInfo::User { is_self: Some(true), .. });
            let Some(id) = peer.id().bot_api_dialog_id() else { return Ok(()) };
            let kind = match (&peer, peer.id().kind()) {
                (PeerInfo::Channel { kind: Some(ChannelKind::Broadcast), .. }, _) => Kind::Channel,
                (_, PeerKind::User) => Kind::User,
                (_, PeerKind::Chat) => Kind::Group,
                (_, PeerKind::Channel) => Kind::Supergroup,
            };
            let known = self.0.peer(id).map_err(local)?.unwrap_or(Peer { id, kind, ..Peer::default() });
            // Everything else is learned from the full description.
            let next = Peer { hash: peer.auth().map(PeerAuth::hash).or(known.hash), me: me || known.me, ..known };
            self.0.learn(&next).map_err(local)?;
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, io::Result<UpdatesState>> {
        Box::pin(async move { self.0.updates_state().map_err(local) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let mut state = self.0.updates_state().map_err(local)?;
            match update {
                UpdateState::All(all) => state = all,
                UpdateState::Primary { pts, date, seq } => {
                    (state.pts, state.date, state.seq) = (pts, date, seq);
                }
                UpdateState::Secondary { qts } => state.qts = qts,
                UpdateState::Channel { .. } => return Ok(()),
            }
            self.0.set_updates_state(&state).map_err(local)
        })
    }
}

fn describe(p: &Peer) -> PeerInfo {
    let auth = p.hash.map(PeerAuth::from_hash);
    match p.kind {
        Kind::User => PeerInfo::User { id: p.id, auth, bot: Some(p.bot), is_self: Some(p.me) },
        Kind::Group => PeerInfo::Chat { id: -p.id },
        Kind::Supergroup | Kind::Channel => PeerInfo::Channel {
            id: crate::peers::as_channel(p.id).unwrap_or_default(),
            auth,
            kind: Some(if p.kind == Kind::Channel { ChannelKind::Broadcast } else { ChannelKind::Megagroup }),
        },
    }
}

/// Deals with hiccups of the transport and with pauses too short to mention.
/// Whoever made the request deals with the rest, unless it was the library.
struct Patience {
    /// Longest flood, in seconds, that the library's own requests wait out.
    flood: u32,
}

impl RetryPolicy for Patience {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        let tries = ctx.fail_count.get();
        if let Some(seconds) = flood(&ctx.error) {
            let longest = if is_by_library(&ctx.error) { self.flood } else { SHORT_WAIT };
            if seconds > longest || tries > FLOOD_TRIES {
                return ControlFlow::Break(());
            }
            log::info!("[telegram] the server asks to wait {seconds} s");
            return ControlFlow::Continue(Duration::from_secs(u64::from(seconds)));
        }
        match &ctx.error {
            InvocationError::Rpc(e) if (e.code == 500 || e.code < 0) && tries <= 2 => {
                ControlFlow::Continue(Duration::from_secs(2))
            }
            InvocationError::Io(_) if tries == 1 => ControlFlow::Continue(Duration::from_secs(1)),
            _ => ControlFlow::Break(()),
        }
    }
}

/// Whether the server refused something the library asks for by itself, which
/// `Link::call` never gets to see. What came before is lost with it, so its
/// pauses are waited out in place.
fn is_by_library(e: &InvocationError) -> bool {
    use tl::functions::{auth, updates, upload};
    let InvocationError::Rpc(r) = e else { return false };
    let requests = [
        // The parts of a file on its way up: the server slows long ones down.
        upload::SaveFilePart::CONSTRUCTOR_ID,
        upload::SaveBigFilePart::CONSTRUCTOR_ID,
        // What was missed. An error here ends the whole connection.
        updates::GetState::CONSTRUCTOR_ID,
        updates::GetDifference::CONSTRUCTOR_ID,
        updates::GetChannelDifference::CONSTRUCTOR_ID,
        // The second step of a login, which would start again with a new code.
        auth::CheckPassword::CONSTRUCTOR_ID,
    ];
    r.caused_by.is_some_and(|id| requests.contains(&id))
}

/// How long to wait before a request is made again after its try number
/// `tries`; `None` when it fails. The short pauses are over by then.
fn sit_out(e: &InvocationError, tries: u32, longest: u32) -> Option<Duration> {
    let seconds = flood(e).filter(|s| *s > SHORT_WAIT && *s <= longest && tries <= FLOOD_TRIES)?;
    Some(Duration::from_secs(u64::from(seconds) + 1))
}

pub struct Link {
    pub client: Client,
    pub handle: SenderPoolFatHandle,
    store: Arc<SideStore>,
    /// Lets one download at a time introduce us to another data centre.
    introducing: tokio::sync::Mutex<()>,
    /// Files on their way up, and when a part of one last got through.
    uploads: Mutex<(usize, Instant)>,
    /// Longest flood, in seconds, that `call` waits out.
    patience: u32,
    opened: Instant,
    /// When something last arrived, in milliseconds since `opened`.
    last_traffic: AtomicU64,
    /// When a request last got what it asked for.
    last_success: AtomicI64,
    /// Requests that wait for their answer.
    outstanding: AtomicUsize,
    /// Parts of files on their way here, through the same line.
    fetching: AtomicUsize,
    /// Answers instead of the server.
    #[cfg(test)]
    script: Option<tests::Script>,
}

/// Counts something for as long as this lives.
struct Counted<'a>(&'a AtomicUsize);

impl<'a> Counted<'a> {
    fn one(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Counted(count)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The parts of a new connection only its keeper needs.
pub struct Ends {
    pub updates: mpsc::Receiver<UpdatesLike>,
    pub runner: Runner,
}

/// The task that drives the sockets. Stops when dropped.
pub struct Runner(pub JoinHandle<()>);

impl Drop for Runner {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Link {
    /// Prepares a connection. Nothing goes out before the first request.
    pub fn open(store: &Arc<SideStore>, api_id: i32) -> (Link, Ends) {
        Self::with(store, api_id, MAX_FLOOD_WAIT)
    }

    /// Same, for signing in: a flood wait of any length is told to the user
    /// instead of sat out behind a dialog that says nothing.
    pub fn open_for_login(store: &Arc<SideStore>, api_id: i32) -> (Link, Ends) {
        Self::with(store, api_id, LOGIN_FLOOD_WAIT)
    }

    fn with(store: &Arc<SideStore>, api_id: i32, patience: u32) -> (Link, Ends) {
        let pool = Self::pool(store, api_id, patience);
        let runner = Runner(tokio::spawn(pool.runner.run()));
        (Self::over(pool.handle, store, patience), Ends { updates: pool.updates, runner })
    }

    fn pool(store: &Arc<SideStore>, api_id: i32, patience: u32) -> SenderPool {
        let params = ConnectionParams {
            // What the list of devices in Telegram shows.
            device_model: "Confluence".into(),
            system_version: "Linux".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            retry_policy: Box::new(Patience { flood: patience }),
            updates_channel_capacity: UPDATES_HELD,
            ..ConnectionParams::default()
        };
        SenderPool::with_configuration(Arc::new(Keys(store.clone())), api_id, params)
    }

    fn over(handle: SenderPoolFatHandle, store: &Arc<SideStore>, patience: u32) -> Link {
        Link {
            client: Client::new(handle.clone()),
            handle,
            store: store.clone(),
            introducing: tokio::sync::Mutex::new(()),
            uploads: Mutex::new((0, Instant::now())),
            patience,
            opened: Instant::now(),
            last_traffic: AtomicU64::new(0),
            last_success: AtomicI64::new(0),
            outstanding: AtomicUsize::new(0),
            fetching: AtomicUsize::new(0),
            #[cfg(test)]
            script: None,
        }
    }

    /// Counts a file that starts on its way up.
    pub fn upload_started(&self) {
        let mut uploads = lock(&self.uploads);
        *uploads = (uploads.0 + 1, Instant::now());
    }

    /// Notes that a part of a file got through.
    pub fn upload_moved(&self) {
        lock(&self.uploads).1 = Instant::now();
    }

    pub fn upload_ended(&self) {
        let mut uploads = lock(&self.uploads);
        uploads.0 = uploads.0.saturating_sub(1);
    }

    /// Whether a file is on its way up and a part of it got through within
    /// `patience`. Anything else asked meanwhile waits its turn behind the
    /// parts, on a slow line for longer than a dead connection is given.
    pub fn uploading(&self, patience: Duration) -> bool {
        let (count, moved) = *lock(&self.uploads);
        count > 0 && moved.elapsed() < patience
    }

    /// Asks once. A pause the server asks for comes back as the error it is:
    /// for what the daemon tries again by itself (sends, sticker copies and
    /// downloads), and for what is worth nothing later.
    pub async fn call_now<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, InvocationError> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return script.answer(request);
        }
        let _waiting = Counted::one(&self.outstanding);
        let result = self.client.invoke(request).await;
        self.note(&result);
        result
    }

    /// Sends a file up.
    pub async fn upload(
        &self,
        from: &mut (impl tokio::io::AsyncRead + Unpin),
        size: usize,
        name: String,
    ) -> io::Result<tl::enums::InputFile> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            let bytes = name.clone().into_bytes();
            let part = tl::functions::upload::SaveFilePart { file_id: size as i64, file_part: 0, bytes };
            script.answer(&part).map_err(io::Error::other)?;
            let file = tl::types::InputFile { id: size as i64, parts: 1, name, md5_checksum: String::new() };
            return Ok(file.into());
        }
        Ok(self.client.upload_stream(from, size, name).await?.raw)
    }

    /// Asks a data centre for part of a file. Nobody else waits for it: it may
    /// take a slow line a while, and says for itself when it took too long.
    pub async fn part(
        &self,
        dc: i32,
        request: &tl::functions::upload::GetFile,
    ) -> Result<tl::enums::upload::File, InvocationError> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return script.answer(request);
        }
        if dc != self.home() {
            return self.client.invoke_in_dc(dc, request).await;
        }
        let _fetching = Counted::one(&self.fetching);
        let result = self.client.invoke_in_dc(dc, request).await;
        self.note(&result);
        result
    }

    // Signs of life

    fn note<T>(&self, result: &Result<T, InvocationError>) {
        match result {
            Ok(_) => {
                self.last_success.store(now_ms(), Ordering::Relaxed);
                self.heard();
            }
            // A refusal comes over the line as well.
            Err(InvocationError::Rpc(_)) => self.heard(),
            Err(_) => {}
        }
    }

    /// Notes that something arrived.
    pub fn heard(&self) {
        self.last_traffic.store(self.clock(), Ordering::Relaxed);
    }

    /// Milliseconds this connection has been open. Stands still while the
    /// device sleeps.
    pub fn clock(&self) -> u64 {
        self.opened.elapsed().as_millis() as u64
    }

    /// When something last arrived, by `clock`.
    pub fn last_traffic(&self) -> u64 {
        self.last_traffic.load(Ordering::Relaxed)
    }

    /// When a request last got what it asked for; zero when none did.
    pub fn last_success(&self) -> Timestamp {
        self.last_success.load(Ordering::Relaxed)
    }

    /// Requests whose answer somebody waits for right now.
    pub fn outstanding(&self) -> usize {
        self.outstanding.load(Ordering::Relaxed)
    }

    /// Whether part of a file is on its way here. The answers to anything else
    /// may come after it.
    pub fn fetching(&self) -> bool {
        self.fetching.load(Ordering::Relaxed) > 0
    }

    /// Asks, and waits out the pauses the server asks for, within reason: for
    /// everything that nobody would ask again.
    pub async fn call<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, InvocationError> {
        let mut tries = 1;
        loop {
            let result = self.call_now(request).await;
            let Some(wait) = result.as_ref().err().and_then(|e| sit_out(e, tries, self.patience)) else {
                return result;
            };
            log::info!("[telegram] the server asks to wait {} s", wait.as_secs());
            tokio::time::sleep(wait).await;
            tries += 1;
        }
    }

    /// Asks in one of the two ways, for whoever leaves that to somebody else.
    pub async fn ask<R: tl::RemoteCall>(&self, request: &R, pauses: Pauses) -> Result<R::Return, InvocationError> {
        match pauses {
            Pauses::SatOut => self.call(request).await,
            Pauses::Told => self.call_now(request).await,
        }
    }

    pub fn home(&self) -> i32 {
        self.store.home_dc()
    }

    /// Changes the data centre the account lives in, during a login.
    pub fn move_home(&self, dc: i32) -> Result<()> {
        self.handle.disconnect_from_dc(self.home());
        self.store.set_home_dc(dc)
    }

    /// Makes the user known to another data centre, to download from it.
    pub async fn introduce(&self, dc: i32) -> Result<(), InvocationError> {
        let _one = self.introducing.lock().await;
        let tl::enums::auth::ExportedAuthorization::Authorization(exported) =
            self.call_now(&tl::functions::auth::ExportAuthorization { dc_id: dc }).await?;
        let import = tl::functions::auth::ImportAuthorization { id: exported.id, bytes: exported.bytes };
        self.client.invoke_in_dc(dc, &import).await?;
        Ok(())
    }
}

/// A number the server uses to drop repeated sends.
pub fn random_id() -> i64 {
    static NEXT: AtomicI64 = AtomicI64::new(0);
    if NEXT.load(Ordering::Relaxed) == 0 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as i64);
        let _ = NEXT.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
    }
    NEXT.fetch_add(1, Ordering::Relaxed)
}

// Errors

/// The server's or network's part of an error, if there is one.
pub fn cause(e: &Error) -> Option<&InvocationError> {
    e.chain().find_map(|c| {
        c.downcast_ref::<InvocationError>().or_else(|| {
            // Uploads wrap theirs.
            c.downcast_ref::<io::Error>()?.get_ref()?.downcast_ref::<InvocationError>()
        })
    })
}

/// Whether the error is the server's answer with this name.
pub fn is(e: &Error, name: &str) -> bool {
    cause(e).is_some_and(|c| c.is(name))
}

/// Seconds the server wants us to wait because the account asks too much. The
/// pause between two messages of a group in slow mode is something else.
pub fn flood(e: &InvocationError) -> Option<u32> {
    match e {
        InvocationError::Rpc(r) if r.code == 420 && !r.is("SLOWMODE_WAIT") => r.value,
        _ => None,
    }
}

/// Same, for an error that has been passed on.
pub fn flood_wait(e: &Error) -> Option<u32> {
    flood(cause(e)?)
}

/// Whether the connection failed and the request may work on the next one.
pub fn is_network(e: &InvocationError) -> bool {
    matches!(e, InvocationError::Io(_) | InvocationError::Dropped(_) | InvocationError::Transport(_))
}

/// Whether the server no longer accepts the session.
pub fn is_revoked(e: &InvocationError) -> bool {
    match e {
        InvocationError::Rpc(r) => r.code == 401 || r.is("AUTH_KEY_DUPLICATED"),
        _ => false,
    }
}

/// The common failures in words; `None` for the rest.
pub fn reason(e: &InvocationError) -> Option<String> {
    let InvocationError::Rpc(r) = e else {
        return is_network(e).then(|| words::NO_CONNECTION.into());
    };
    let wait = r.value.unwrap_or(0);
    let sentence = match r.name.as_str() {
        "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => return Some(words::wait(wait)),
        "SLOWMODE_WAIT" => return Some(words::slow_mode(wait)),
        "MESSAGE_TOO_LONG" | "MEDIA_CAPTION_TOO_LONG" => words::TEXT_TOO_LONG,
        "CHAT_WRITE_FORBIDDEN" | "USER_BANNED_IN_CHANNEL" | "CHAT_RESTRICTED" | "CHAT_GUEST_SEND_FORBIDDEN"
        | "CHAT_SEND_PLAIN_FORBIDDEN" => words::MAY_NOT_WRITE,
        "CHAT_ADMIN_REQUIRED" => words::ONLY_ADMINS_DO,
        "TOPIC_CLOSED" => words::TOPIC_CLOSED,
        "PINNED_DIALOGS_TOO_MUCH" => words::PINS_FULL,
        "DIALOG_FILTERS_TOO_MUCH" => words::FOLDERS_FULL,
        "FILTER_INCLUDE_EMPTY" => words::FOLDER_EMPTY,
        "USER_IS_BLOCKED" | "YOU_BLOCKED_USER" => words::BLOCKED,
        "VOICE_MESSAGES_FORBIDDEN" => words::NO_VOICE_FOR_PERSON,
        "ALLOW_PAYMENT_REQUIRED" => words::ONLY_PAID_FOR_PERSON,
        "PEER_FLOOD" => words::ACCOUNT_LIMITED,
        "TTL_MEDIA_INVALID" => words::NOT_ONCE,
        "CHAT_FORWARDS_RESTRICTED" => words::NO_FORWARDING,
        "REACTION_INVALID" | "REACTIONS_TOO_MANY" => words::NOT_THIS_REACTION,
        "CHANNEL_PRIVATE" | "CHAT_FORBIDDEN" | "USER_NOT_PARTICIPANT" => words::LEFT_THE_CHAT,
        "CHAT_SEND_MEDIA_FORBIDDEN" => words::NO_MEDIA_AT_ALL,
        "CHAT_SEND_PHOTOS_FORBIDDEN" => words::NO_PHOTOS,
        "CHAT_SEND_VIDEOS_FORBIDDEN" => words::NO_VIDEOS,
        "CHAT_SEND_DOCS_FORBIDDEN" => words::NO_FILES,
        "CHAT_SEND_AUDIOS_FORBIDDEN" => words::NO_AUDIO,
        "CHAT_SEND_VOICES_FORBIDDEN" => words::NO_VOICE,
        "CHAT_SEND_ROUNDVIDEOS_FORBIDDEN" => words::NO_ROUND_VIDEOS,
        "CHAT_SEND_STICKERS_FORBIDDEN" => words::NO_STICKERS,
        "CHAT_SEND_GIFS_FORBIDDEN" => words::NO_GIFS,
        "CHAT_SEND_POLL_FORBIDDEN" => words::NO_POLLS,
        "CHAT_SEND_GAME_FORBIDDEN" => words::NO_GAMES,
        "CHAT_SEND_INLINE_FORBIDDEN" => words::NO_BOT_RESULTS,
        "CHAT_TITLE_EMPTY" => words::NAME_EMPTY,
        "CHAT_ABOUT_TOO_LONG" => words::ABOUT_TOO_LONG,
        "PHOTO_CROP_SIZE_SMALL" | "PHOTO_INVALID" => words::BAD_PICTURE,
        "USERS_TOO_MUCH" => words::GROUP_FULL,
        "USER_CHANNELS_TOO_MUCH" => words::PERSON_IN_TOO_MANY,
        "USER_KICKED" => words::BANNED_HERE,
        "USER_ALREADY_PARTICIPANT" => words::HERE_ALREADY,
        "BOTS_TOO_MUCH" => words::TOO_MANY_BOTS,
        "PASSWORD_MISSING" | "PASSWORD_TOO_FRESH" => words::PASSWORD_TOO_NEW,
        "SESSION_TOO_FRESH" => words::DEVICE_TOO_NEW,
        "RIGHT_FORBIDDEN" | "USER_CREATOR" => words::RIGHTS_STAY,
        "ADMINS_TOO_MUCH" => words::TOO_MANY_ADMINS,
        "ADMIN_RANK_INVALID" => words::BAD_TAG,
        "USERNAME_OCCUPIED" | "USERNAME_PURCHASE_AVAILABLE" => words::NAME_TAKEN,
        "USERNAME_INVALID" => words::BAD_NAME,
        "CHANNELS_ADMIN_PUBLIC_TOO_MUCH" => words::TOO_MANY_PUBLIC,
        "SECONDS_INVALID" | "TTL_PERIOD_INVALID" => words::BAD_TIME,
        "CHANNELS_TOO_MUCH" => words::IN_TOO_MANY,
        "USER_RESTRICTED" => words::LIMITED,
        "INVITE_HASH_EXPIRED" | "INVITE_HASH_INVALID" | "INVITE_HASH_EMPTY" => words::BAD_INVITATION,
        "PHONE_NOT_OCCUPIED" => words::NUMBER_UNKNOWN,
        "PREMIUM_ACCOUNT_REQUIRED" => words::ONLY_WITH_PREMIUM,
        "STICKERSET_INVALID" => words::PACK_GONE,
        name if name.starts_with("CHAT_SEND_") => words::NOT_THIS_KIND,
        _ => return None,
    };
    Some(sentence.into())
}

/// Puts the common failures in words.
pub fn explain(e: InvocationError) -> Error {
    match reason(&e) {
        Some(text) => Error::from(e).context(text),
        None => e.into(),
    }
}

pub fn offline() -> Error {
    Error::msg(words::OFFLINE)
}

#[cfg(test)]
pub mod tests {
    use std::num::NonZeroU32;

    use anyhow::Context;
    use grammers_mtsender::RpcError;
    use tl::Deserializable;

    use super::*;

    pub fn rpc(code: i32, message: &str) -> InvocationError {
        InvocationError::Rpc(RpcError::from(tl::types::RpcError { error_code: code, error_message: message.into() }))
    }

    /// A connection that is over: whatever is asked of it gets no answer.
    pub fn dead_link() -> Link {
        Link::open(&Arc::new(SideStore::in_memory()), 1).0
    }

    type Answer = Result<Vec<u8>, InvocationError>;
    type Server = dyn Fn(usize, &[u8]) -> Answer + Send + Sync;

    /// Stands in for the server.
    pub struct Script {
        asked: Mutex<Vec<Vec<u8>>>,
        answer: Box<Server>,
    }

    impl Script {
        pub fn answer<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, InvocationError> {
            let request = request.to_bytes();
            let number = lock(&self.asked).len();
            lock(&self.asked).push(request.clone());
            (self.answer)(number, &request).map(|answer| R::Return::from_bytes(&answer).unwrap())
        }
    }

    impl Link {
        /// What was asked of a made-up server since the last look.
        pub fn asked(&self) -> Vec<Vec<u8>> {
            std::mem::take(&mut lock(&self.script.as_ref().unwrap().asked))
        }
    }

    /// A connection to a made-up server. It is given each request, with how
    /// many came before it since the last look, and says what to answer.
    pub fn scripted(answer: impl Fn(usize, &[u8]) -> Answer + Send + Sync + 'static) -> Link {
        Link { script: Some(Script { asked: Mutex::default(), answer: Box::new(answer) }), ..dead_link() }
    }

    /// Whether these are the bytes of a request of this kind.
    pub fn is_a<R: Identifiable>(request: &[u8]) -> bool {
        request.starts_with(&R::CONSTRUCTOR_ID.to_le_bytes())
    }

    /// One that keeps silent: whatever is asked of it waits, for as long as
    /// the second value lives. Nothing goes out.
    pub fn silent_link() -> (Link, impl Sized) {
        let store = Arc::new(SideStore::in_memory());
        let pool = Link::pool(&store, 1, MAX_FLOOD_WAIT);
        (Link::over(pool.handle, &store, MAX_FLOOD_WAIT), (pool.runner, pool.updates))
    }

    /// Same, one that has been silent for so long already.
    pub fn silent_for(time: Duration) -> (Link, impl Sized) {
        let (link, pool) = silent_link();
        (Link { opened: Instant::now().checked_sub(time).unwrap(), ..link }, pool)
    }

    fn policy(error: InvocationError, tries: u32) -> ControlFlow<(), Duration> {
        policy_of(MAX_FLOOD_WAIT, error, tries)
    }

    fn policy_of(flood: u32, error: InvocationError, tries: u32) -> ControlFlow<(), Duration> {
        let ctx = RetryContext { fail_count: NonZeroU32::new(tries).unwrap(), slept_so_far: Duration::ZERO, error };
        Patience { flood }.should_retry(&ctx)
    }

    /// The server's refusal of the request with this number.
    fn refusal(message: &str, id: u32) -> InvocationError {
        match rpc(420, message) {
            InvocationError::Rpc(r) => InvocationError::Rpc(r.with_caused_by(id)),
            other => other,
        }
    }

    #[test]
    fn policy_leaves_long_waits_to_the_caller() {
        assert_eq!(policy(rpc(420, "FLOOD_WAIT_40"), 1), ControlFlow::Break(()));
        assert_eq!(policy(rpc(420, "FLOOD_PREMIUM_WAIT_4"), 1), ControlFlow::Break(()));
        assert_eq!(policy(rpc(400, "PEER_FLOOD"), 1), ControlFlow::Break(()));
        assert_eq!(policy(rpc(400, "MESSAGE_ID_INVALID"), 1), ControlFlow::Break(()));
    }

    #[test]
    fn policy_keeps_short_waits() {
        let wait = ControlFlow::Continue(Duration::from_secs(2));
        assert_eq!(policy(rpc(420, "FLOOD_WAIT_2"), 1), wait);
        assert_eq!(policy(rpc(420, "FLOOD_PREMIUM_WAIT_2"), 3), wait);
        assert_eq!(policy(rpc(420, "FLOOD_WAIT_2"), 4), ControlFlow::Break(()));
    }

    #[test]
    fn policy_never_sleeps_slow_mode() {
        assert_eq!(policy(rpc(420, "SLOWMODE_WAIT_1"), 1), ControlFlow::Break(()));
        assert_eq!(sit_out(&rpc(420, "SLOWMODE_WAIT_5"), 1, MAX_FLOOD_WAIT), None);
    }

    #[test]
    fn policy_waits_for_the_parts_of_a_file() {
        let small = tl::functions::upload::SaveFilePart::CONSTRUCTOR_ID;
        let big = tl::functions::upload::SaveBigFilePart::CONSTRUCTOR_ID;
        let wait = ControlFlow::Continue(Duration::from_secs(30));
        assert_eq!(policy(refusal("FLOOD_PREMIUM_WAIT_30", small), 1), wait);
        assert_eq!(policy(refusal("FLOOD_WAIT_30", big), 1), wait);
        assert_eq!(policy(refusal("FLOOD_WAIT_30", big), 4), ControlFlow::Break(()));
        assert_eq!(policy(refusal("FLOOD_WAIT_121", big), 1), ControlFlow::Break(()));
        // The message that carries the file is no part of it.
        let send = tl::functions::messages::SendMedia::CONSTRUCTOR_ID;
        assert_eq!(policy(refusal("FLOOD_WAIT_30", send), 1), ControlFlow::Break(()));
    }

    #[test]
    fn policy_waits_for_what_was_missed() {
        use tl::functions::updates::{GetChannelDifference, GetDifference, GetState};
        for id in [GetState::CONSTRUCTOR_ID, GetDifference::CONSTRUCTOR_ID, GetChannelDifference::CONSTRUCTOR_ID] {
            let wait = |seconds| ControlFlow::Continue(Duration::from_secs(seconds));
            assert_eq!(policy(refusal("FLOOD_WAIT_12", id), 1), wait(12));
            assert_eq!(policy(refusal("FLOOD_WAIT_120", id), 3), wait(120));
            assert_eq!(policy(refusal("FLOOD_WAIT_12", id), 4), ControlFlow::Break(()));
            assert_eq!(policy(refusal("FLOOD_WAIT_121", id), 1), ControlFlow::Break(()));
        }
    }

    #[test]
    fn policy_waits_for_a_password_while_somebody_looks() {
        let check = |message| {
            let id = tl::functions::auth::CheckPassword::CONSTRUCTOR_ID;
            policy_of(LOGIN_FLOOD_WAIT, refusal(message, id), 1)
        };
        assert_eq!(check("FLOOD_WAIT_10"), ControlFlow::Continue(Duration::from_secs(10)));
        assert_eq!(check("FLOOD_WAIT_11"), ControlFlow::Break(()));
        // The library asks for this one right after the password. Its answer
        // can be done without, so it must not use up the time a login has.
        let state = tl::functions::updates::GetState::CONSTRUCTOR_ID;
        assert_eq!(policy_of(LOGIN_FLOOD_WAIT, refusal("FLOOD_WAIT_30", state), 1), ControlFlow::Break(()));
    }

    #[test]
    fn floods_are_waited_out_within_reason() {
        let wait = |error, tries| sit_out(&error, tries, MAX_FLOOD_WAIT);
        assert_eq!(wait(rpc(420, "FLOOD_WAIT_30"), 1), Some(Duration::from_secs(31)));
        assert_eq!(wait(rpc(420, "FLOOD_WAIT_30"), 4), None);
        assert_eq!(wait(rpc(420, "FLOOD_WAIT_4000"), 1), None);
        assert_eq!(wait(rpc(400, "MESSAGE_ID_INVALID"), 1), None);
        // The policy has waited for these.
        assert_eq!(wait(rpc(420, "FLOOD_WAIT_2"), 1), None);
        // A login gives an answer a minute: a wait that long has to come out
        // as what it is, and be put in words.
        let login = |error| sit_out(&error, 1, LOGIN_FLOOD_WAIT);
        assert_eq!(login(rpc(420, "FLOOD_WAIT_5")), Some(Duration::from_secs(6)));
        assert_eq!(login(rpc(420, "FLOOD_WAIT_90")), None);
        let told = explain(rpc(420, "FLOOD_WAIT_90")).to_string();
        assert_eq!(told, "Telegram asks to wait 90 seconds before trying again");
    }

    #[test]
    fn waits_are_told_in_the_right_number() {
        let told = |seconds| explain(rpc(420, &format!("FLOOD_WAIT_{seconds}"))).to_string();
        for (seconds, span) in [
            (1, "1 second"),
            (2, "2 seconds"),
            (60, "1 minute"),
            (90, "90 seconds"),
            (91, "2 minutes"),
            (120, "2 minutes"),
            (3600, "1 hour"),
            (5400, "90 minutes"),
            (5401, "2 hours"),
        ] {
            assert_eq!(told(seconds), format!("Telegram asks to wait {span} before trying again"));
        }
        assert_eq!(explain(rpc(420, "SLOWMODE_WAIT_1")).to_string(), "this group is in slow mode, wait 1 second");
    }

    #[tokio::test]
    async fn uploads_count_while_their_parts_get_through() {
        let minute = Duration::from_secs(60);
        let (link, _ends) = Link::open(&Arc::new(SideStore::in_memory()), 1);
        assert!(!link.uploading(minute));
        link.upload_started();
        link.upload_started();
        assert!(link.uploading(minute));
        // Stuck for longer than the patience there is.
        assert!(!link.uploading(Duration::ZERO));
        link.upload_ended();
        link.upload_moved();
        assert!(link.uploading(minute));
        link.upload_ended();
        assert!(!link.uploading(minute));
    }

    #[tokio::test]
    async fn whoever_waits_for_an_answer_is_counted() {
        let link = dead_link();
        {
            let _waiting = Counted::one(&link.outstanding);
            assert_eq!(link.outstanding(), 1);
        }
        let ping = tl::functions::Ping { ping_id: 1 };
        assert!(is_network(&link.call_now(&ping).await.unwrap_err()));
        assert_eq!((link.outstanding(), link.last_traffic(), link.last_success()), (0, 0, 0));
        // Whatever comes from the server is a sign of life, what it grants a
        // success.
        tokio::time::sleep(Duration::from_millis(5)).await;
        link.note::<()>(&Err(InvocationError::Dropped("x")));
        assert_eq!(link.last_traffic(), 0);
        link.note::<()>(&Err(rpc(400, "MESSAGE_ID_INVALID")));
        assert!(link.last_traffic() > 0 && link.last_success() == 0);
        link.note(&Ok(()));
        assert!(link.last_success() > 0);
    }

    #[test]
    fn errors_keep_their_cause() {
        let e = explain(rpc(420, "FLOOD_WAIT_4000"));
        assert_eq!((e.to_string().as_str(), flood_wait(&e)), ("Telegram asks to wait 67 minutes before trying again", Some(4000)));
        let wrapped = Err::<(), _>(io::Error::other(rpc(400, "FILE_PARTS_INVALID"))).context("uploading").unwrap_err();
        assert!(is(&wrapped, "FILE_PARTS_*"));
        assert!(is_revoked(&rpc(401, "SESSION_REVOKED")) && !is_revoked(&rpc(400, "PEER_ID_INVALID")));
        assert!(is_network(&InvocationError::Dropped("x")));
    }

    #[test]
    fn random_ids_do_not_repeat() {
        let (a, b) = (random_id(), random_id());
        assert!(a != b && a != 0);
    }

    #[tokio::test]
    async fn the_library_finds_its_session_in_the_side_store() {
        let keys = Keys(Arc::new(SideStore::in_memory()));
        assert!(keys.peer(PeerId::self_user()).await.unwrap().is_none());
        let me = PeerInfo::User { id: 5, auth: Some(PeerAuth::from_hash(9)), bot: Some(false), is_self: Some(true) };
        keys.cache_peer(me.clone()).await.unwrap();
        assert_eq!(keys.peer(PeerId::self_user()).await.unwrap(), Some(me));
        let channel = PeerInfo::Channel { id: 8, auth: Some(PeerAuth::from_hash(1)), kind: Some(ChannelKind::Broadcast) };
        keys.cache_peer(channel.clone()).await.unwrap();
        assert_eq!(keys.peer(channel.id()).await.unwrap(), Some(channel));
        keys.set_update_state(UpdateState::Primary { pts: 3, date: 4, seq: 5 }).await.unwrap();
        keys.set_update_state(UpdateState::Secondary { qts: 6 }).await.unwrap();
        let state = keys.updates_state().await.unwrap();
        assert_eq!((state.pts, state.qts, state.seq), (3, 6, 5));
    }
}
