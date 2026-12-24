//! Whether the connection of the device is metered: mobile data, or a phone
//! shared as one. The service decides it, because it downloads while no
//! window is open.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use zbus::proxy::MethodFlags;
use zbus::zvariant::OwnedValue;

use crate::hub::lock;

/// How long an answer of the system is good for.
const FRESH: Duration = Duration::from_secs(15);
/// Longest the system is waited for.
const PATIENCE: Duration = Duration::from_secs(2);

/// Asks the system. `None`: it does not know, or did not answer.
type Ask = Box<dyn Fn() -> Pin<Box<dyn Future<Output = Option<bool>> + Send>> + Send + Sync>;

pub struct Network {
    /// Set for tests: nobody is asked.
    forced: Option<bool>,
    ask: Ask,
    patience: Duration,
    /// The last answer of the system, and when it came.
    system: Mutex<Option<(Instant, Option<bool>)>>,
    /// What an interface said last.
    hint: Mutex<Option<bool>>,
    /// One question at a time: the others wait for its answer.
    asking: tokio::sync::Mutex<()>,
}

impl Network {
    pub fn new(forced: Option<bool>, ask: Ask) -> Self {
        Network {
            forced,
            ask,
            patience: PATIENCE,
            system: Mutex::new(None),
            hint: Mutex::new(None),
            asking: tokio::sync::Mutex::new(()),
        }
    }

    /// The connection of this device, unless `CONFLUENCE_METERED` says which
    /// one to take it for (`1` metered, `0` not).
    pub fn of_this_device() -> Self {
        Network::new(forced(std::env::var("CONFLUENCE_METERED").ok().as_deref()), Box::new(|| Box::pin(network_manager())))
    }

    /// Whether the connection is metered, and who says so (see
    /// `ServiceStatus::metered_source`). Asks the system when its last answer
    /// is old.
    pub async fn metered(&self) -> (bool, &'static str) {
        if self.is_stale() {
            let _turn = self.asking.lock().await;
            // Whoever had the turn before may have asked already.
            if self.is_stale() {
                let answer = tokio::time::timeout(self.patience, (self.ask)()).await.unwrap_or_else(|_| {
                    log::debug!("[network] the system did not say whether the connection is metered in time");
                    None
                });
                *lock(&self.system) = Some((Instant::now(), answer));
            }
        }
        self.known()
    }

    /// The same, from what is known already.
    pub fn known(&self) -> (bool, &'static str) {
        let system = lock(&self.system).and_then(|(_, answer)| answer);
        if let Some(metered) = self.forced {
            (metered, "environment")
        } else if let Some(metered) = system {
            (metered, "network_manager")
        } else if let Some(metered) = *lock(&self.hint) {
            (metered, "interface")
        } else {
            (false, "unknown")
        }
    }

    /// Whether the system has to be asked again.
    pub fn is_stale(&self) -> bool {
        self.forced.is_none() && !lock(&self.system).is_some_and(|(at, _)| at.elapsed() < FRESH)
    }

    /// Keeps what an interface sees, for when the system does not say.
    pub fn hint(&self, metered: bool) {
        *lock(&self.hint) = Some(metered);
    }
}

fn forced(value: Option<&str>) -> Option<bool> {
    match value {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// NetworkManager's `NMMetered`: yes, no, and its guesses of both.
fn meaning(value: u32) -> Option<bool> {
    match value {
        1 | 3 => Some(true),
        2 | 4 => Some(false),
        _ => None,
    }
}

async fn network_manager() -> Option<bool> {
    const NAME: &str = "org.freedesktop.NetworkManager";
    let read = async {
        let bus = zbus::Connection::system().await?;
        let proxy = zbus::Proxy::new(&bus, NAME, "/org/freedesktop/NetworkManager", "org.freedesktop.DBus.Properties").await?;
        // A NetworkManager that is not running is not started for this.
        let flags = MethodFlags::NoAutoStart.into();
        let value: Option<OwnedValue> = proxy.call_with_flags("Get", flags, &(NAME, "Metered")).await?;
        zbus::Result::Ok(value.and_then(|value| u32::try_from(value).ok()))
    };
    match read.await {
        Ok(value) => value.and_then(meaning),
        Err(e) => {
            log::debug!("[network] asking NetworkManager: {e}");
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A system that always gives the same answer, and how often it was asked.
    fn system(answer: Option<bool>) -> (Ask, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let ask: Ask = Box::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move { answer })
        });
        (ask, asked)
    }

    /// A network whose system gives that answer. Nobody is really asked.
    pub(crate) fn network(answer: Option<bool>) -> Network {
        Network::new(None, system(answer).0)
    }

    #[test]
    fn the_values_of_the_system_are_understood() {
        assert_eq!([0, 1, 2, 3, 4, 9].map(meaning), [None, Some(true), Some(false), Some(true), Some(false), None]);
        assert_eq!([Some("1"), Some("0"), Some("yes"), None].map(forced), [Some(true), Some(false), None, None]);
    }

    #[tokio::test]
    async fn the_system_comes_before_the_interface() {
        let (ask, asked) = system(Some(true));
        let network = Network::new(None, ask);
        assert_eq!(network.known(), (false, "unknown"));
        network.hint(false);
        assert_eq!(network.known(), (false, "interface"));
        assert_eq!(network.metered().await, (true, "network_manager"));
        // The answer is good for a while.
        assert_eq!(network.metered().await, (true, "network_manager"));
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        lock(&network.system).as_mut().unwrap().0 -= FRESH;
        network.metered().await;
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn the_interface_is_believed_when_the_system_does_not_know() {
        let network = network(None);
        assert_eq!(network.metered().await, (false, "unknown"));
        network.hint(true);
        // At once, with the system's silence still fresh.
        assert_eq!(network.known(), (true, "interface"));
        network.hint(false);
        assert_eq!(network.metered().await, (false, "interface"));
    }

    #[tokio::test]
    async fn the_environment_decides_for_tests() {
        let (ask, asked) = system(Some(true));
        let network = Network::new(Some(false), ask);
        network.hint(true);
        assert_eq!(network.metered().await, (false, "environment"));
        assert_eq!(asked.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_system_that_does_not_answer_is_not_waited_for() {
        let mut network = Network::new(None, Box::new(|| Box::pin(std::future::pending())));
        network.patience = Duration::from_millis(20);
        assert_eq!(network.metered().await, (false, "unknown"));
        // Nor asked again right away.
        assert!(!network.is_stale());
    }
}
