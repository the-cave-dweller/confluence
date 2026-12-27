//! Whether anybody uses the service, and its end when nobody does and the user
//! does not want it to go on in the background.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::hub::{Hub, lock};

/// How long the service goes on without an interface, when it is not to run in
/// the background. One that starts, or is started again, may take some seconds.
pub const ALONE: Duration = Duration::from_secs(30);
/// How long it goes on at least when the session started it, which may still be
/// opening its first windows.
pub const SESSION: Duration = Duration::from_secs(60);
/// Time between two looks at what keeps it from ending.
const LOOK: Duration = Duration::from_secs(1);

/// The interfaces that are connected.
pub struct Presence {
    state: Mutex<State>,
    news: Notify,
    closing: Notify,
}

struct State {
    clients: usize,
    /// When the last of them left, or the service started.
    since: Instant,
    /// The service is about to end, and lets nobody in any more.
    closed: bool,
}

impl Default for Presence {
    fn default() -> Self {
        let state = State { clients: 0, since: Instant::now(), closed: false };
        Presence { state: Mutex::new(state), news: Notify::new(), closing: Notify::new() }
    }
}

impl Presence {
    /// One connected. False when the service is about to end: it is not let in.
    pub fn came(&self) -> bool {
        {
            let mut state = lock(&self.state);
            if state.closed {
                return false;
            }
            state.clients += 1;
        }
        self.look_again();
        true
    }

    /// One left. Returns whether it was the last one.
    pub fn left(&self) -> bool {
        let last = {
            let mut state = lock(&self.state);
            state.clients = state.clients.saturating_sub(1);
            state.since = Instant::now();
            state.clients == 0
        };
        self.look_again();
        last
    }

    /// Something changed that says whether the service is to end.
    pub fn look_again(&self) {
        self.news.notify_one();
    }

    /// Lets nobody in from now on.
    pub fn close(&self) {
        lock(&self.state).closed = true;
        self.closing.notify_waiters();
    }

    /// The same, unless one is there or was since there had been none for
    /// `alone`. Returns whether nobody is let in now.
    fn close_unused(&self, alone: Duration) -> bool {
        let unused = {
            let mut state = lock(&self.state);
            state.closed |= state.clients == 0 && state.since.elapsed() >= alone;
            state.closed
        };
        if unused {
            self.closing.notify_waiters();
        }
        unused
    }

    /// Both listeners and any active Android streams must see shutdown.
    /// Subscribe before looking at the flag to avoid missing the broadcast.
    pub async fn closed(&self) {
        let closing = self.closing.notified();
        if !lock(&self.state).closed {
            closing.await;
        }
    }

    /// For how long there has been none.
    fn alone(&self) -> Option<Duration> {
        let state = lock(&self.state);
        (state.clients == 0).then(|| state.since.elapsed())
    }
}

/// Returns when the service is to end by itself: it is not to run in the
/// background, no interface has been connected for `patience`, and nothing is
/// under way that it has to finish. Never before `earliest`. Who comes after
/// that is not let in.
pub async fn until_unused(hub: Arc<Hub>, patience: Duration, earliest: Instant) {
    loop {
        let news = hub.presence.news.notified();
        let alone = hub.presence.alone().filter(|_| !hub.settings_now(|settings| settings.service.background));
        let Some(alone) = alone else {
            news.await;
            continue;
        };
        let left = patience.saturating_sub(alone).max(earliest.saturating_duration_since(Instant::now()));
        if left.is_zero() && !hub.is_busy(alone) && hub.presence.close_unused(alone) {
            return;
        }
        let _ = tokio::time::timeout(if left.is_zero() { LOOK } else { left }, news).await;
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::hub::tests::{hub, set};
    use crate::stickers::tests::ENV;

    const PATIENCE: Duration = Duration::from_millis(100);

    #[tokio::test]
    async fn shutdown_wakes_every_listener_even_if_a_view_is_open() {
        for idle in [true, false] {
            let presence = Presence::default();
            let close = async {
                tokio::task::yield_now().await;
                if idle {
                    assert!(presence.close_unused(Duration::ZERO));
                } else {
                    presence.close();
                }
            };
            let all = async { tokio::join!(presence.closed(), presence.closed(), presence.closed(), close) };
            tokio::time::timeout(PATIENCE, all).await.unwrap();
            // Also safe for a handler that only starts after the broadcast.
            tokio::time::timeout(PATIENCE, presence.closed()).await.unwrap();
        }
    }

    /// Whether the service has ended after a while.
    async fn ends(ending: &mut (impl Future<Output = ()> + Unpin), after: Duration) -> bool {
        tokio::time::timeout(after, ending).await.is_ok()
    }

    #[tokio::test]
    async fn the_service_ends_when_nobody_uses_it() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("idle");
        let mut ending = Box::pin(until_unused(hub.clone(), PATIENCE, Instant::now()));
        // In the background, as it is meant to run.
        assert!(!ends(&mut ending, PATIENCE * 3).await);
        hub.presence.came();
        set(&hub, json!({"service": {"background": false}})).await.unwrap();
        hub.presence.came();
        assert!(!hub.presence.left());
        assert!(!ends(&mut ending, PATIENCE * 3).await);
        // On again, the countdown is off.
        assert!(hub.presence.left());
        assert!(!ends(&mut ending, PATIENCE / 2).await);
        set(&hub, json!({"service": {"background": true}})).await.unwrap();
        assert!(!ends(&mut ending, PATIENCE * 3).await);
        // A window that is opened in time finds it.
        hub.presence.came();
        set(&hub, json!({"service": {"background": false}})).await.unwrap();
        hub.presence.left();
        assert!(!ends(&mut ending, PATIENCE / 2).await);
        hub.presence.came();
        assert!(!ends(&mut ending, PATIENCE * 3).await);
        let left = Instant::now();
        hub.presence.left();
        assert!(ends(&mut ending, PATIENCE * 20).await && left.elapsed() >= PATIENCE);
        // Too late: it would be greeted by a service that is going away.
        assert!(!hub.presence.came());
    }

    #[test]
    fn who_comes_first_keeps_the_service() {
        let presence = Presence::default();
        std::thread::sleep(Duration::from_millis(20));
        let alone = presence.alone().unwrap();
        assert!(presence.came());
        assert!(!presence.close_unused(alone));
        // Gone again, but it may have asked for something.
        presence.left();
        assert!(!presence.close_unused(alone));
        assert!(presence.close_unused(Duration::ZERO) && !presence.came());
        // Asked to end, it ends whoever is there.
        let presence = Presence::default();
        assert!(presence.came());
        presence.close();
        assert!(!presence.came());
    }

    #[tokio::test]
    async fn the_session_has_its_time_to_open_a_window() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("idle-session");
        set(&hub, json!({"service": {"background": false}})).await.unwrap();
        let start = Instant::now();
        until_unused(hub, Duration::ZERO, start + PATIENCE).await;
        assert!(start.elapsed() >= PATIENCE);
    }
}
