//! The connection: opening it, watching it and opening the next one.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow};
use grammers_client::InvocationError;
use grammers_mtsender::{UpdatesConfiguration, UpdatesReceiver};
use grammers_tl_types as tl;
use confluence_core::model::AccountState;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use crate::api::{self, Api};
use crate::background::Errand;
use crate::link::{Ends, Link, flood, is_network, is_revoked, reason};
use crate::shared::{Shared, check, now_ms};
use crate::{focus, folders, origin, stickers, updates, words};

/// How often the clock is checked for a suspend.
const CLOCK_CHECK: Duration = Duration::from_secs(5);
/// A gap this long between wall and running time means the device slept.
const SLEEP_GAP: Duration = Duration::from_secs(10);
/// After how long without a word the server is asked for a sign of life, and
/// how long it has.
const PROBE_EVERY: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// The same while somebody waits for an answer.
const BUSY_SILENCE: Duration = Duration::from_secs(10);
const BUSY_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// A file going up that gets no part through for this long does not stand in
/// for the sign of life any more.
const UPLOAD_STALL: Duration = Duration::from_secs(120);
/// The first connection of all has to agree on a key.
const GREETING_TIMEOUT: Duration = Duration::from_secs(60);
/// The chat list is compared again this often: updates of channels can get
/// lost without a word.
const SYNC_EVERY: Duration = Duration::from_secs(1800);
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(120);
/// Failures in a row, not the network's, before starting over from the
/// present: the server may not accept our place in the stream any more.
const MAX_REFUSALS: u32 = 3;

struct Run {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

pub struct Session {
    shared: Arc<Shared>,
    run: Mutex<Option<Run>>,
}

/// What ended a connection.
enum End {
    /// The server does not accept the session: trying again would not help.
    Revoked,
    /// The network failed.
    Lost(String),
    /// The device slept, which leaves a dead socket behind and is no failure.
    Slept,
    /// The server wants to be left alone for a while, in seconds.
    Flooded(u32, String),
    /// The server answered with another error.
    Refused(String),
}

impl From<InvocationError> for End {
    fn from(e: InvocationError) -> Self {
        match e {
            e if is_revoked(&e) => End::Revoked,
            e if is_network(&e) => End::Lost(e.to_string()),
            e => match flood(&e) {
                Some(seconds) => End::Flooded(seconds, reason(&e).unwrap_or_else(|| e.to_string())),
                None => End::Refused(e.to_string()),
            },
        }
    }
}

impl Session {
    pub fn new(shared: Arc<Shared>) -> Self {
        Session { shared, run: Mutex::new(None) }
    }

    /// Connects, or does nothing if a connection is already kept up.
    pub async fn start(&self) -> Result<()> {
        let mut run = self.run.lock().await;
        if run.as_ref().is_some_and(|r| !r.task.is_finished()) {
            let ready = self.shared.online().is_ok();
            self.shared.state(if ready { AccountState::Online } else { AccountState::Connecting });
            return Ok(());
        }
        self.shared.state(AccountState::Connecting);
        if !self.shared.store.signed_in()? {
            self.shared.state(AccountState::NeedsLogin);
            return Ok(());
        }
        let api = api::of_account(&self.shared.host, &self.shared.account)?;
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(keep_up(self.shared.clone(), api, stopped));
        *run = Some(Run { stop, task });
        Ok(())
    }

    pub async fn stop(&self) {
        focus::leave(&self.shared).await;
        if let Some(run) = self.run.lock().await.take() {
            let _ = run.stop.send(());
            let _ = run.task.await;
        }
    }
}

/// Opens one connection after another until told to stop.
async fn keep_up(shared: Arc<Shared>, api: Api, mut stopped: oneshot::Receiver<()>) {
    let mut wait = RETRY_FIRST;
    let mut refusals = 0;
    loop {
        let started = Instant::now();
        let mut online = false;
        let end = tokio::select! {
            _ = &mut stopped => None,
            end = connection(&shared, &api, &mut online) => Some(end),
        };
        // Whoever waits for an answer hears that none will come.
        if let Ok(link) = shared.online() {
            link.handle.quit();
        }
        shared.set_link(None);
        if end.as_ref().is_some_and(|end| was_good(end, online, started.elapsed())) {
            (wait, refusals) = (RETRY_FIRST, 0);
        }
        let rest = end.as_ref().map_or(wait, |end| rest(end, wait));
        match end {
            None => return,
            Some(End::Revoked) => {
                log::warn!("[telegram] {}: the session was ended elsewhere", shared.account);
                check("forgetting the session", shared.store.forget_session());
                shared.state(AccountState::NeedsLogin);
                return;
            }
            Some(End::Slept) => {
                log::info!("[telegram] {}: disconnected: back from suspend", shared.account);
                shared.state(AccountState::Connecting);
                // The pause is for failures.
                continue;
            }
            Some(End::Lost(why)) => {
                log::info!("[telegram] {}: disconnected: {why}", shared.account);
                shared.state(AccountState::Connecting);
            }
            Some(End::Flooded(_, why)) => {
                // Says nothing about our place in the stream, so it is kept.
                log::warn!("[telegram] {}: disconnected: {why}", shared.account);
                shared.state(AccountState::Error { message: why });
            }
            Some(End::Refused(why)) => {
                log::warn!("[telegram] {}: {why}", shared.account);
                refusals += 1;
                if refusals == MAX_REFUSALS {
                    log::warn!("[telegram] {}: starting over from the present", shared.account);
                    check("saving the session", shared.store.set_updates_state(&Default::default()));
                }
                let message = words::fill(words::CONNECTION_REFUSED, why);
                shared.state(if refusals > 1 { AccountState::Error { message } } else { AccountState::Connecting });
            }
        }
        shared.set_next_attempt(Some(now_ms() + rest.as_millis() as i64));
        let slept = tokio::select! {
            slept = pause(rest) => Some(slept),
            _ = &mut stopped => None,
        };
        shared.set_next_attempt(None);
        let Some(slept) = slept else { return };
        wait = if slept { RETRY_FIRST } else { (wait * 2).min(RETRY_MAX) };
    }
}

/// Whether the connection that ended was a good one, after which the next is
/// tried soon: it lasted, or it worked until the network or a suspend cut it.
/// How long it lasted is not enough to tell: that clock stops while the device
/// sleeps, so on a phone that wakes for a minute at a time none ever lasts.
fn was_good(end: &End, online: bool, lasted: Duration) -> bool {
    lasted > RETRY_MAX || (online && matches!(end, End::Lost(_) | End::Slept))
}

/// How long to wait before the next attempt: `wait`, or longer when the server
/// says so.
fn rest(end: &End, wait: Duration) -> Duration {
    match end {
        End::Flooded(seconds, _) => wait.max(Duration::from_secs(u64::from(*seconds) + 1)),
        _ => wait,
    }
}

/// Waits before the next attempt. Returns early, and says so, when the device
/// slept meanwhile: it wakes up to another network, and the time left would be
/// counted from its waking hours.
async fn pause(wait: Duration) -> bool {
    let mut clock = Clock::now();
    let until = Instant::now() + wait;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        tokio::time::sleep(left.min(CLOCK_CHECK)).await;
        if clock.slept() {
            return true;
        }
    }
}

/// Asks the server who is signed in, which shows whether the session works.
pub async fn greet(shared: &Shared, link: &Link) -> Result<(), InvocationError> {
    let users = link.call(&tl::functions::users::GetUsers { id: vec![tl::enums::InputUser::UserSelf] }).await?;
    if let Some(user) = users.first() {
        check("saving the own user", shared.signed_in_as(user));
    }
    Ok(())
}

/// Lives as long as one connection does, and notes whether it got to work.
async fn connection(shared: &Arc<Shared>, api: &Api, online: &mut bool) -> End {
    let (link, ends) = Link::open(&shared.store, api.api_id);
    let link = Arc::new(link);
    let Ends { updates, mut runner } = ends;
    match tokio::time::timeout(GREETING_TIMEOUT, greet(shared, &link)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return e.into(),
        Err(_) => return End::Lost("no answer".into()),
    }
    let configuration = UpdatesConfiguration { catch_up: true };
    let session = link.handle.session.clone();
    let mut receiver =
        match UpdatesReceiver::create(link.handle.thin.clone(), session, updates, configuration).await {
            Ok(receiver) => receiver,
            Err(e) => return End::Refused(e.to_string()),
        };
    // Whatever a daemon of an earlier version could not do yet.
    origin::settle_all(shared);
    shared.set_link(Some(link.clone()));
    shared.state(AccountState::Online);
    *online = true;
    log::info!("[telegram] {}: connected", shared.account);
    // Here even while it is empty: the chat with oneself is where the daemon
    // looks for it.
    shared.update_chat(shared.me(), |_| {});
    folders::tell(shared);
    for errand in [Errand::Config, Errand::Sync, Errand::Folders, Errand::Drafts] {
        shared.errand(errand);
    }
    let teller = shared.clone();
    tokio::spawn(async move { focus::tell(&teller).await });
    stickers::resume(shared);
    tokio::select! {
        end = listen(shared, &link, &mut receiver) => end,
        end = watch(shared, &link) => end,
        _ = &mut runner.0 => End::Lost("the connection's task ended".into()),
    }
}

/// Handles what arrives, in order.
async fn listen(shared: &Arc<Shared>, link: &Link, receiver: &mut UpdatesReceiver) -> End {
    loop {
        let (news, users, chats) = match receiver.next().await {
            Ok(news) => news,
            Err(e) => return e.into(),
        };
        link.heard();
        shared.learn(&users, &chats);
        for (update, _) in &news {
            updates::handle(shared, update);
        }
        // Saved once everything is stored, so that nothing is lost if the
        // daemon dies in between.
        let saved = receiver.sync_update_state().await.map_err(|e| anyhow!("{e}"));
        check("saving the session", saved);
    }
}

/// What to do about a connection that says nothing.
#[derive(Debug, PartialEq, Eq)]
enum Probe {
    /// Something else shows that it works.
    None,
    /// Look again then, at the latest.
    In(Duration),
    /// Ask for a sign of life, and give it this long.
    Now(Duration),
}

/// `now` and `last_traffic` count milliseconds of the same clock.
///
/// `uploading`: a file on its way up is getting through, which is a sign of
/// life; a ping would wait its turn behind the parts and look like silence.
/// `fetching`: part of a file is on its way here. That proves nothing, since
/// nothing is heard of it until it is here whole; but on a slow line the answer
/// to a ping may have to wait for it, and gets more time.
fn next_probe(now: u64, last_traffic: u64, outstanding: usize, uploading: bool, fetching: bool) -> Probe {
    if uploading {
        return Probe::None;
    }
    let (longest, patience) = match outstanding {
        0 => (PROBE_EVERY, PROBE_TIMEOUT),
        _ if fetching => (BUSY_SILENCE, PROBE_TIMEOUT),
        _ => (BUSY_SILENCE, BUSY_PROBE_TIMEOUT),
    };
    match longest.saturating_sub(Duration::from_millis(now.saturating_sub(last_traffic))) {
        Duration::ZERO => Probe::Now(patience),
        left => Probe::In(left),
    }
}

/// Same, of this connection now.
fn probe(link: &Link) -> Probe {
    let uploading = link.uploading(UPLOAD_STALL);
    next_probe(link.clock(), link.last_traffic(), link.outstanding(), uploading, link.fetching())
}

/// Notices when the connection stops working without saying so.
async fn watch(shared: &Shared, link: &Link) -> End {
    let mut clock = Clock::now();
    let mut synced = Instant::now();
    let mut rest = CLOCK_CHECK;
    loop {
        tokio::time::sleep(rest).await;
        rest = CLOCK_CHECK;
        if clock.slept() {
            return End::Slept;
        }
        if synced.elapsed() > SYNC_EVERY {
            synced = Instant::now();
            shared.errand(Errand::Sync);
        }
        shared.got_through(link.last_success());
        let last = link.last_traffic();
        match probe(link) {
            Probe::None => {}
            Probe::In(left) => rest = left.min(CLOCK_CHECK),
            Probe::Now(patience) => {
                let ping = tl::functions::Ping { ping_id: crate::link::random_id() };
                match tokio::time::timeout(patience, link.call_now(&ping)).await {
                    Ok(Ok(_)) => {}
                    // An answer as well.
                    Ok(Err(e)) if flood(&e).is_some() => {}
                    Ok(Err(e)) => return e.into(),
                    // Whatever came before the answer shows as much.
                    Err(_) if link.last_traffic() > last => {}
                    Err(_) => return End::Lost("the server went silent".into()),
                }
            }
        }
    }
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

/// Ends the session on the server and forgets it here.
pub async fn log_out(shared: &Shared, link: &Link) -> Result<()> {
    match link.call(&tl::functions::auth::LogOut {}).await {
        Err(e) if !is_revoked(&e) => Err(e).context(words::LOGOUT_UNCONFIRMED),
        _ => shared.store.forget_session(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suspend_is_told_from_a_slow_moment() {
        let mut clock = Clock::now();
        assert!(!clock.slept());
        clock.wall -= Duration::from_secs(60);
        assert!(clock.slept());
        assert!(!clock.slept());
    }

    #[test]
    fn silence_is_looked_into_sooner_while_somebody_waits() {
        let second = |s| Duration::from_secs(s);
        // Something came a moment ago.
        assert_eq!(next_probe(100_000, 95_000, 0, false, false), Probe::In(second(55)));
        assert_eq!(next_probe(100_000, 95_000, 2, false, false), Probe::In(second(5)));
        // Nothing came for too long.
        assert_eq!(next_probe(160_000, 100_000, 0, false, false), Probe::Now(PROBE_TIMEOUT));
        assert_eq!(next_probe(110_000, 100_000, 1, false, false), Probe::Now(BUSY_PROBE_TIMEOUT));
        assert_eq!(next_probe(159_999, 100_000, 0, false, false), Probe::In(Duration::from_millis(1)));
        // A file on its way up shows that the line works.
        assert_eq!(next_probe(900_000, 0, 3, true, true), Probe::None);
        // One on its way here does not, but the answer may come after it.
        assert_eq!(next_probe(110_000, 100_000, 1, false, true), Probe::Now(PROBE_TIMEOUT));
        assert_eq!(next_probe(110_000, 100_000, 0, false, true), Probe::In(second(50)));
        assert_eq!(next_probe(160_000, 100_000, 0, false, true), Probe::Now(PROBE_TIMEOUT));
        // Heard of while this was being asked.
        assert_eq!(next_probe(5, 9, 0, false, false), Probe::In(PROBE_EVERY));
        // Noticed within seconds, whatever moment it happens at.
        assert!(CLOCK_CHECK + BUSY_SILENCE + BUSY_PROBE_TIMEOUT < second(30));
        assert!(CLOCK_CHECK + BUSY_SILENCE + PROBE_TIMEOUT < second(40));
    }

    #[tokio::test]
    async fn a_download_does_not_hide_a_dead_connection() {
        use crate::link::tests::silent_for;
        let moment = Duration::from_millis(50);
        let dir = crate::tests::scratch("watch-download");
        let path = dir.path().join("a.jpg");
        let (link, _pool) = silent_for(BUSY_SILENCE);
        let location = tl::enums::InputFileLocation::InputTakeoutFileLocation;
        let mut file = Box::pin(crate::media::download(&link, link.home(), location, &path, &crate::media::unheard));
        assert!(tokio::time::timeout(moment, &mut file).await.is_err() && link.fetching());
        // Nobody waits for anything else yet.
        assert!(matches!(probe(&link), Probe::In(_)));
        let ping = tl::functions::Ping { ping_id: 1 };
        let mut asked = Box::pin(link.call_now(&ping));
        assert!(tokio::time::timeout(moment, &mut asked).await.is_err());
        assert_eq!(probe(&link), Probe::Now(PROBE_TIMEOUT));
        drop(file);
        assert_eq!(probe(&link), Probe::Now(BUSY_PROBE_TIMEOUT));
        drop(asked);
        assert!(matches!(probe(&link), Probe::In(_)));
    }

    #[test]
    fn short_lives_are_no_failures_when_the_connection_worked() {
        let short = Duration::from_secs(40);
        // A phone that wakes for less than the longest pause at a time.
        assert!(was_good(&End::Slept, true, short));
        assert!(was_good(&End::Lost("reset".into()), true, short));
        // Never got through, or got an answer it did not like.
        assert!(!was_good(&End::Lost("no answer".into()), false, short));
        assert!(!was_good(&End::Refused("no".into()), true, short));
        assert!(was_good(&End::Refused("no".into()), true, RETRY_MAX + short));
    }

    #[test]
    fn a_flood_is_waited_for_and_is_no_refusal() {
        use crate::link::tests::rpc;
        let end = End::from(rpc(420, "FLOOD_WAIT_300"));
        assert_eq!(rest(&end, RETRY_FIRST), Duration::from_secs(301));
        let End::Flooded(300, why) = end else { panic!() };
        assert_eq!(why, "Telegram asks to wait 5 minutes before trying again");
        // The pause between failures grows as before, and is never cut short.
        assert_eq!(rest(&End::from(rpc(420, "FLOOD_WAIT_5")), RETRY_MAX), RETRY_MAX);
        let refused = End::from(rpc(400, "PERSISTENT_TIMESTAMP_INVALID"));
        assert_eq!(rest(&refused, RETRY_FIRST), RETRY_FIRST);
        assert!(matches!(refused, End::Refused(_)));
        assert!(matches!(End::from(rpc(401, "SESSION_REVOKED")), End::Revoked));
    }

    #[tokio::test]
    async fn the_pause_runs_its_time_while_awake() {
        assert!(!pause(Duration::from_millis(20)).await);
    }
}
