//! One connection to Telegram, with the session kept in the side store.

use std::io;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Error, Result, anyhow};
use grammers_client::Client;
use grammers_mtsender::{
    ConnectionParams, InvocationError, RetryContext, RetryPolicy, SenderPool, SenderPoolFatHandle,
};
use grammers_session::types::{ChannelKind, DcOption, PeerAuth, PeerId, PeerInfo, PeerKind, UpdateState, UpdatesState};
use grammers_session::updates::UpdatesLike;
use grammers_session::{BoxFuture, Session};
use grammers_tl_types as tl;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::peers::{Kind, Peer};
use crate::shared::lock;
use crate::store::SideStore;

/// Longest pause the server may ask for before the request fails instead.
const MAX_FLOOD_WAIT: u32 = 120;
/// The same while signing in: somebody is looking at the dialog, and a login
/// gives up on an answer long before the pause above is over.
const LOGIN_FLOOD_WAIT: u32 = 10;
/// Updates held while earlier ones are being stored.
const UPDATES_HELD: NonZeroUsize = NonZeroUsize::new(4096).unwrap();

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

/// Waits out short floods and hiccups; the callers deal with the rest.
struct Patience {
    /// Longest flood, in seconds, that is waited out.
    flood: u32,
}

impl RetryPolicy for Patience {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        let tries = ctx.fail_count.get();
        match &ctx.error {
            InvocationError::Rpc(e) if e.code == 420 => match e.value {
                Some(s) if s <= self.flood && tries <= 3 && !e.is("SLOWMODE_WAIT") => {
                    log::info!("[telegram] the server asks to wait {s} s");
                    ControlFlow::Continue(Duration::from_secs(u64::from(s) + 1))
                }
                _ => ControlFlow::Break(()),
            },
            InvocationError::Rpc(e) if (e.code == 500 || e.code < 0) && tries <= 2 => {
                ControlFlow::Continue(Duration::from_secs(2))
            }
            InvocationError::Io(_) if tries == 1 => ControlFlow::Continue(Duration::from_secs(1)),
            _ => ControlFlow::Break(()),
        }
    }
}

pub struct Link {
    pub client: Client,
    pub handle: SenderPoolFatHandle,
    store: Arc<SideStore>,
    /// Lets one download at a time introduce us to another data centre.
    introducing: tokio::sync::Mutex<()>,
    /// Files on their way up, and when a part of one last got through.
    uploads: Mutex<(usize, Instant)>,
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
        Self::with(store, api_id, Patience { flood: MAX_FLOOD_WAIT })
    }

    /// Same, for signing in: a flood wait of any length is told to the user
    /// instead of sat out behind a dialog that says nothing.
    pub fn open_for_login(store: &Arc<SideStore>, api_id: i32) -> (Link, Ends) {
        Self::with(store, api_id, Patience { flood: LOGIN_FLOOD_WAIT })
    }

    fn with(store: &Arc<SideStore>, api_id: i32, patience: Patience) -> (Link, Ends) {
        let params = ConnectionParams {
            // What the list of devices in Telegram shows.
            device_model: "Confluence".into(),
            system_version: "Linux".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            retry_policy: Box::new(patience),
            updates_channel_capacity: UPDATES_HELD,
            ..ConnectionParams::default()
        };
        let pool = SenderPool::with_configuration(Arc::new(Keys(store.clone())), api_id, params);
        let runner = Runner(tokio::spawn(pool.runner.run()));
        let link = Link {
            client: Client::new(pool.handle.clone()),
            handle: pool.handle,
            store: store.clone(),
            introducing: tokio::sync::Mutex::new(()),
            uploads: Mutex::new((0, Instant::now())),
        };
        (link, Ends { updates: pool.updates, runner })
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

    pub async fn call<R: tl::RemoteCall>(&self, request: &R) -> Result<R::Return, InvocationError> {
        self.client.invoke(request).await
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
            self.call(&tl::functions::auth::ExportAuthorization { dc_id: dc }).await?;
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

/// Seconds the server wants us to wait.
pub fn flood_wait(e: &Error) -> Option<u32> {
    match cause(e)? {
        InvocationError::Rpc(r) if r.code == 420 => r.value,
        _ => None,
    }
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

/// Puts the common refusals in words.
pub fn explain(e: InvocationError) -> Error {
    let InvocationError::Rpc(r) = &e else {
        return if is_network(&e) { Error::from(e).context("the connection to Telegram failed") } else { e.into() };
    };
    let wait = r.value.unwrap_or(0);
    let text = match r.name.as_str() {
        "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => format!("Telegram asks to wait {} before trying again", span(wait)),
        "SLOWMODE_WAIT" => format!("this group is in slow mode, wait {}", span(wait)),
        "MESSAGE_TOO_LONG" | "MEDIA_CAPTION_TOO_LONG" => "the text is too long for Telegram".into(),
        "CHAT_WRITE_FORBIDDEN" | "CHAT_ADMIN_REQUIRED" | "USER_BANNED_IN_CHANNEL" | "CHAT_RESTRICTED"
        | "CHAT_GUEST_SEND_FORBIDDEN" => "you may not write in this chat".into(),
        "USER_IS_BLOCKED" | "YOU_BLOCKED_USER" => "this person cannot be written to: one of you blocked the other".into(),
        "PEER_FLOOD" => "Telegram limited this account for writing to too many strangers".into(),
        "REACTION_INVALID" | "REACTIONS_TOO_MANY" => "this chat does not allow that reaction".into(),
        "CHANNEL_PRIVATE" | "CHAT_FORBIDDEN" => "you are no longer in this chat".into(),
        name if name.starts_with("CHAT_SEND_") => "this chat does not allow that kind of message".into(),
        _ => return e.into(),
    };
    Error::from(e).context(text)
}

fn span(seconds: u32) -> String {
    match seconds {
        0..=90 => format!("{seconds} seconds"),
        91..=5400 => format!("{} minutes", seconds.div_ceil(60)),
        _ => format!("{} hours", seconds.div_ceil(3600)),
    }
}

pub fn offline() -> Error {
    anyhow!("Telegram is offline")
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use anyhow::Context;
    use grammers_mtsender::RpcError;

    use super::*;

    fn rpc(code: i32, message: &str) -> InvocationError {
        InvocationError::Rpc(RpcError::from(tl::types::RpcError { error_code: code, error_message: message.into() }))
    }

    #[test]
    fn floods_are_waited_out_within_reason() {
        let retry_with = |flood, error, tries| {
            let ctx = RetryContext { fail_count: NonZeroU32::new(tries).unwrap(), slept_so_far: Duration::ZERO, error };
            Patience { flood }.should_retry(&ctx)
        };
        let retry = |error, tries| retry_with(MAX_FLOOD_WAIT, error, tries);
        assert_eq!(retry(rpc(420, "FLOOD_WAIT_30"), 1), ControlFlow::Continue(Duration::from_secs(31)));
        assert_eq!(retry(rpc(420, "FLOOD_WAIT_30"), 4), ControlFlow::Break(()));
        assert_eq!(retry(rpc(420, "FLOOD_WAIT_4000"), 1), ControlFlow::Break(()));
        assert_eq!(retry(rpc(420, "SLOWMODE_WAIT_5"), 1), ControlFlow::Break(()));
        assert_eq!(retry(rpc(400, "MESSAGE_ID_INVALID"), 1), ControlFlow::Break(()));
        // A login gives an answer a minute: a wait that long has to come out
        // as what it is, and be put in words.
        let login = |error| retry_with(LOGIN_FLOOD_WAIT, error, 1);
        assert_eq!(login(rpc(420, "FLOOD_WAIT_5")), ControlFlow::Continue(Duration::from_secs(6)));
        assert_eq!(login(rpc(420, "FLOOD_WAIT_90")), ControlFlow::Break(()));
        let told = explain(rpc(420, "FLOOD_WAIT_90")).to_string();
        assert_eq!(told, "Telegram asks to wait 90 seconds before trying again");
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
