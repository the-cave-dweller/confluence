//! The connection: starting, watching and stopping the client.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use confluence_core::model::AccountState;
use tokio::sync::{Mutex, Notify, oneshot};
use tokio::task::JoinHandle;
use whatsapp_rust::http::{HttpClient, UreqHttpClient};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::transport::{TokioWebSocketTransportFactory, TransportFactory};
use whatsapp_rust::types::events::ConnectFailureReason;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::{InboundDurabilityHook, PresencePolicy};

use crate::login::LoginEvent;
use crate::proxy::Proxy;
use crate::shared::{Shared, check, lock};
use crate::worker::Job;
use crate::{background, calls, gates, jid};

/// How often the clock is checked for a suspend.
const CLOCK_CHECK: Duration = Duration::from_secs(5);
/// A gap this long between wall and running time means the device slept.
const SLEEP_GAP: Duration = Duration::from_secs(10);
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(300);
/// The account shows as online this long after the user last did something.
const ONLINE_FOR: Duration = Duration::from_secs(60);
/// The list of groups is asked for this long after the account is connected.
const GROUPS_AFTER: Duration = Duration::from_secs(10);

struct Run {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

pub struct Session {
    shared: Arc<Shared>,
    run: Mutex<Option<Run>>,
    active: Arc<Active>,
}

#[derive(Default)]
struct Active {
    /// When the user last did something, while shown as online.
    last: std::sync::Mutex<Option<Instant>>,
    /// Wakes whoever shows the account as online: the user may not want it
    /// any more.
    look: Notify,
}

/// What ended a client.
enum End {
    Asked,
    /// Unlinked, replaced or refused: trying again would not help.
    Fatal,
    Lost,
}

impl Session {
    pub fn new(shared: Arc<Shared>) -> Self {
        Session { shared, run: Mutex::new(None), active: Arc::default() }
    }

    /// Connects, or does nothing if a connection is already kept up.
    /// `pairing` allows a store without a linked phone, `phone` asks for a
    /// pairing code instead of QR codes.
    pub async fn start(&self, pairing: bool, phone: Option<String>) -> Result<()> {
        let mut run = self.run.lock().await;
        if run.as_ref().is_some_and(|r| !r.task.is_finished()) {
            let ready = self.shared.online().is_ok();
            self.shared.state(if ready { AccountState::Online } else { AccountState::Connecting });
            return Ok(());
        }
        self.shared.state(AccountState::Connecting);
        let fatal = Arc::new(AtomicBool::new(false));
        let bot = build(&self.shared, &fatal, phone).await?;
        // Whose account it is decides what some chats allow. Before anything
        // the connection brings.
        self.shared.refresh_me();
        let _ = self.shared.jobs.send(Job::Describe).await;
        if !pairing && bot.client().pn().is_none() {
            self.shared.state(AccountState::NeedsLogin);
            return Ok(());
        }
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(keep_up(self.shared.clone(), bot, fatal, stopped, pairing));
        *run = Some(Run { stop, task });
        Ok(())
    }

    pub async fn stop(&self) {
        if let Some(run) = self.run.lock().await.take() {
            let _ = run.stop.send(());
            let _ = run.task.await;
        }
    }

    /// Shows the account as online while the user is busy here. Otherwise it
    /// stays offline, or the phone would stop getting notifications. Who is
    /// there on the other side is told only to somebody online.
    pub fn user_active(&self) {
        let host = self.shared.host.clone();
        if !host.settings().privacy.online {
            return;
        }
        let Ok(client) = self.shared.online() else { return };
        if lock(&self.active.last).replace(Instant::now()).is_some() {
            return;
        }
        let (active, shared) = (self.active.clone(), self.shared.clone());
        tokio::spawn(async move {
            if let Err(e) = client.presence().set_available().await {
                log::debug!("[whatsapp] presence: {e}");
            }
            shared.follow().await;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(ONLINE_FOR / 4) => {}
                    _ = active.look.notified() => {}
                }
                let hidden = !host.settings().privacy.online;
                let mut last = lock(&active.last);
                if hidden || last.is_none_or(|t| t.elapsed() >= ONLINE_FOR) {
                    *last = None;
                    break;
                }
            }
            let _ = client.presence().set_unavailable().await;
        });
    }

    /// Whether the account is shown as online now.
    pub fn is_active(&self) -> bool {
        lock(&self.active.last).is_some()
    }

    /// The user may have asked not to be shown as online any more.
    pub fn settings_changed(&self) {
        if lock(&self.active.last).is_some() {
            self.active.look.notify_one();
        }
    }
}

/// How the client reaches the network: directly, or through the proxy of the
/// account and in no other way.
fn way_out(shared: &Arc<Shared>) -> Result<(Arc<dyn TransportFactory>, Arc<dyn HttpClient>)> {
    let transport = TokioWebSocketTransportFactory::new();
    let address = shared.host.load_secret(&shared.account, "proxy").filter(|a| !a.trim().is_empty());
    let Some(address) = address else { return Ok((Arc::new(transport), Arc::new(UreqHttpClient::new()))) };
    let proxy = Proxy::parse(&address)?;
    let files = proxy.files()?;
    let weak = Arc::downgrade(shared);
    let dialer = proxy.dialer(move |why| {
        if let Some(shared) = weak.upgrade() {
            shared.state(error(why));
        }
    });
    Ok((Arc::new(transport.with_dialer(dialer)), Arc::new(files)))
}

async fn build(shared: &Arc<Shared>, fatal: &Arc<AtomicBool>, phone: Option<String>) -> Result<Bot> {
    let (transport, files) = way_out(shared)?;
    let dir = shared.host.data_dir(&shared.account);
    std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
    let path = dir.join("whatsapp.db");
    let store = SqliteStore::open(path.to_str().context("the data directory is not valid UTF-8")?)
        .await
        .context("opening the WhatsApp session")?;
    let mut builder = Bot::builder()
        .with_backend(store)
        // The phone lists the linked device under this name.
        .with_device_props(
            DevicePropsOverride::new()
                .with_os("Confluence")
                .with_platform_type(wa::device_props::PlatformType::DESKTOP),
        )
        .with_transport_factory_arc(transport)
        .with_http_client_arc(files)
        .with_watched_ab_props(gates::WATCHED)
        .with_presence_policy(PresencePolicy::Manual)
        .with_event_handler(Events { shared: Arc::downgrade(shared), fatal: fatal.clone() })
        .with_inbound_durability_hook(Keeper(Arc::downgrade(shared)));
    if let Some(phone_number) = phone {
        builder = builder.with_pair_code(PairCodeOptions { phone_number, ..PairCodeOptions::default() });
    }
    let bot = builder.build().await.context("preparing the WhatsApp client")?;
    // Before any call: a call keeps the way to the relay it began with.
    bot.client().set_relay_transport_provider(shared.calls.relays());
    shared.set_client(Some(bot.client()));
    Ok(bot)
}

/// Runs clients one after another until told to stop. The library reconnects
/// by itself; a new client is only needed after it gave up.
async fn keep_up(
    shared: Arc<Shared>,
    first: Bot,
    fatal: Arc<AtomicBool>,
    mut stopped: oneshot::Receiver<()>,
    pairing: bool,
) {
    let mut next = Some(first);
    let mut wait = RETRY_FIRST;
    loop {
        if let Some(bot) = next.take() {
            let started = Instant::now();
            let end = run_client(bot, &fatal, &mut stopped).await;
            shared.calls.drop_all(&shared, calls::End::ConnectionLost);
            shared.set_client(None);
            shared.end_answers();
            let linked = !pairing || shared.me().pn.is_some();
            match end {
                End::Asked => return,
                End::Lost if linked => {
                    log::warn!("[whatsapp] {}: the client stopped, starting another", shared.account);
                    shared.state(AccountState::Connecting);
                }
                End::Fatal | End::Lost => {
                    // A login that ran out of QR codes starts over from here.
                    if let Some(login) = &*lock(&shared.login) {
                        let _ = login.send(LoginEvent::Ended);
                    }
                    return;
                }
            }
            if started.elapsed() > RETRY_MAX {
                wait = RETRY_FIRST;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = &mut stopped => return,
        }
        wait = (wait * 2).min(RETRY_MAX);
        match build(&shared, &fatal, None).await {
            Ok(bot) => next = Some(bot),
            Err(e) => {
                log::error!("[whatsapp] {}: {e:#}", shared.account);
                shared.state(AccountState::Error { message: format!("{e:#}") });
            }
        }
    }
}

async fn run_client(bot: Bot, fatal: &AtomicBool, stopped: &mut oneshot::Receiver<()>) -> End {
    let client = bot.client();
    let mut handle = bot.spawn();
    let mut clock = Clock::now();
    loop {
        tokio::select! {
            _ = &mut handle => {
                return if fatal.load(Ordering::Relaxed) { End::Fatal } else { End::Lost };
            }
            _ = &mut *stopped => break,
            _ = tokio::time::sleep(CLOCK_CHECK) => {}
        }
        if clock.slept() {
            log::info!("[whatsapp] back from suspend, reconnecting");
            let client = client.clone();
            tokio::spawn(async move { client.reconnect_immediately().await });
        }
    }
    let _ = handle.shutdown().await;
    End::Asked
}

/// Notices a suspend: the running clock stops during it and the wall clock
/// does not. The old socket is dead then, but nothing says so for minutes.
struct Clock {
    wall: SystemTime,
    running: Instant,
}

impl Clock {
    fn now() -> Self {
        Clock { wall: SystemTime::now(), running: Instant::now() }
    }

    fn slept(&mut self) -> bool {
        let now = Clock::now();
        let wall = now.wall.duration_since(self.wall).unwrap_or_default();
        let running = now.running.duration_since(self.running);
        *self = now;
        wall > running + SLEEP_GAP
    }
}

/// Stores messages before the server hears they arrived, so none is lost if
/// the daemon dies in between.
struct Keeper(Weak<Shared>);

#[async_trait::async_trait]
impl InboundDurabilityHook for Keeper {
    async fn on_messages(
        &self,
        _client: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let shared = self.0.upgrade().ok_or("the account is closed")?;
        let (done, stored) = oneshot::channel();
        shared.jobs.send(Job::Batch(batch.to_vec(), done)).await?;
        drop(shared);
        stored.await?;
        Ok(())
    }
}

struct Events {
    shared: Weak<Shared>,
    fatal: Arc<AtomicBool>,
}

impl Events {
    /// Ends the session for good, with the state that explains it.
    fn give_up(&self, shared: &Shared, state: AccountState) {
        self.fatal.store(true, Ordering::Relaxed);
        shared.state(state);
    }
}

fn error(message: impl Into<String>) -> AccountState {
    AccountState::Error { message: message.into() }
}

impl EventHandler for Events {
    /// Runs on the client's own task, so it only sorts events.
    fn handle_event(&self, event: Arc<Event>) {
        let Some(shared) = self.shared.upgrade() else { return };
        let login = |e: LoginEvent| {
            if let Some(tx) = &*lock(&shared.login) {
                let _ = tx.send(e);
            }
        };
        match &*event {
            Event::Connected(_) => {
                shared.state(AccountState::Online);
                login(LoginEvent::Connected);
                let runtime = shared.runtime.clone();
                runtime.spawn(on_connected(shared));
            }
            // Whoever sent the message waits for it, and the next one for them.
            Event::ServerAck(a) => {
                let of_message = a.class.as_deref().is_none_or(|class| class == "message");
                if of_message && !shared.answer(&a.id, a.error.as_deref()) {
                    let _ = shared.jobs.try_send(Job::Event(event));
                }
            }
            Event::Disconnected(_) => {
                shared.end_answers();
                if !self.fatal.load(Ordering::Relaxed) {
                    shared.state(AccountState::Connecting);
                }
            }
            Event::PairingQrCode(q) => login(LoginEvent::Qr(q.code.to_string())),
            Event::PairingCode(c) => login(LoginEvent::Code(c.code.to_string(), c.timeout)),
            Event::PairingCodeRefresh(_) => login(LoginEvent::CodeExpired),
            Event::PairingCodeError(e) => login(LoginEvent::Failed(e.error.clone())),
            Event::PairError(e) => login(LoginEvent::Failed(e.error.clone())),
            Event::QrScannedWithoutMultidevice(_) => {
                login(LoginEvent::Failed("update WhatsApp on the phone and try again".into()));
            }
            Event::PairSuccess(p) => {
                shared.learn_own_address(&p.id, &p.lid);
                shared.settings.linked(&shared.store);
                login(LoginEvent::Paired);
            }
            Event::LoggedOut(l) => {
                log::warn!("[whatsapp] {}: unlinked ({:?})", shared.account, l.reason);
                let state = match l.reason {
                    ConnectFailureReason::AccountLocked => error("WhatsApp locked this account"),
                    _ => AccountState::NeedsLogin,
                };
                self.give_up(&shared, state);
            }
            Event::StreamReplaced(_) => {
                self.give_up(&shared, error("another program took over this WhatsApp session"));
            }
            Event::ClientOutdated(_) => {
                self.give_up(&shared, error("WhatsApp no longer accepts this version of Confluence"));
            }
            Event::TemporaryBan(b) => {
                let hours = b.expire.as_secs().div_ceil(3600);
                self.give_up(&shared, error(format!("WhatsApp suspended this account for {hours} hours")));
            }
            Event::SelfPushNameUpdated(_) => {
                let runtime = shared.runtime.clone();
                runtime.spawn(async move { shared.refresh_me() });
            }
            Event::IncomingCall(_) | Event::MissedCall(_) | Event::CallEndedElsewhere(_) => {
                shared.calls.clone().on_event(&shared, event);
            }
            _ => {
                let _ = shared.jobs.try_send(Job::Event(event));
            }
        }
    }
}

async fn on_connected(shared: Arc<Shared>) {
    tokio::spawn(calls::prepare());
    shared.refresh_me();
    if let Ok(client) = shared.client() {
        // Offline until the user does something here.
        let _ = client.presence().set_unavailable().await;
    }
    let _ = shared.jobs.send(Job::Connected).await;
    shared.settings.connected(&shared);
    tokio::spawn(gates::settle(Arc::downgrade(&shared)));
    let restricted = shared.clone();
    tokio::spawn(async move { restricted.ask_about_restriction().await });
    flush_receipts(&shared).await;
    background::resume(&shared);
    // The groups history did not tell of, once the first rush is over and
    // unless this was another connection by then.
    let this = shared.connections.fetch_add(1, Ordering::Relaxed) + 1;
    let shared = Arc::downgrade(&shared);
    tokio::spawn(async move {
        tokio::time::sleep(GROUPS_AFTER).await;
        if let Some(shared) = shared.upgrade().filter(|s| s.connections.load(Ordering::Relaxed) == this) {
            let _ = shared.errands.send(background::Errand::Groups);
        }
    });
}

/// Sends the read receipts still owed, or forgets them when the user does not
/// want any sent.
pub async fn flush_receipts(shared: &Shared) {
    if !shared.host.settings().privacy.read_receipts {
        check("forgetting receipts", shared.store.forget_receipts(None));
        return;
    }
    let Ok(client) = shared.online() else { return };
    let groups = shared.store.pending_receipts().unwrap_or_else(|e| {
        log::error!("[whatsapp] reading receipts: {e:#}");
        Vec::new()
    });
    for g in groups {
        let Some(chat) = jid::parse(&g.wire_chat) else { continue };
        // Only group receipts name the sender.
        let sender = jid::parse(&g.sender).filter(|s| !s.is_same_chat_as(&chat) && g.wire_chat.ends_with("@g.us"));
        let ids: Vec<&str> = g.ids.iter().map(String::as_str).collect();
        match client.mark_as_read(&chat, sender.as_ref(), &ids).await {
            Ok(()) => {
                if let Err(e) = shared.store.receipts_sent(&g) {
                    log::error!("[whatsapp] saving receipts: {e:#}");
                }
            }
            Err(e) => {
                log::warn!("[whatsapp] read receipts not sent, kept for later: {e}");
                return;
            }
        }
    }
}

/// Hands one event of the client to the handler, as a running client would.
#[cfg(test)]
pub fn deliver(shared: &Arc<Shared>, event: Event) {
    Events { shared: Arc::downgrade(shared), fatal: Arc::default() }.handle_event(Arc::new(event));
}

/// Takes the events of a client, as when it was built here.
#[cfg(test)]
pub fn listen(shared: &Arc<Shared>, client: &Arc<Client>) {
    client.subscribe_handler(Arc::new(Events { shared: Arc::downgrade(shared), fatal: Arc::default() })).detach();
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::http::HttpRequest;

    use super::*;
    use crate::tests::bench_in;

    #[tokio::test]
    async fn a_silent_proxy_is_told_and_not_gone_around() {
        let b = bench_in("");
        // Somewhere nobody listens.
        let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        lock(&b.host.secrets).insert("proxy".into(), format!("socks5://ana:secret@127.0.0.1:{port}"));
        let (transport, files) = way_out(&b.shared).unwrap();
        let why = transport.create_transport().await.err().unwrap();
        assert!(!format!("{why:?} {why}").contains("secret"));
        assert_eq!(b.host.states(), [error("The proxy does not answer")]);
        let why = files.execute(HttpRequest::get("http://files.invalid/")).await.err().unwrap();
        assert!(!format!("{why:?} {why}").contains("secret"));
    }

    #[test]
    fn a_suspend_shows_as_a_clock_gap() {
        let mut c = Clock::now();
        assert!(!c.slept());
        c.wall -= Duration::from_secs(60);
        assert!(c.slept());
        assert!(!c.slept());
        // Setting the clock back is not a suspend.
        c.wall += Duration::from_secs(60);
        assert!(!c.slept());
    }
}
