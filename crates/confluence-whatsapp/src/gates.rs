//! What the server lets this account do. It tells with switches, and only
//! about those asked for when the client is made.

use std::sync::Weak;
use std::time::Duration;

use confluence_core::model::{AccountState, cap};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::iq::abprops::{AbProp, web};

use crate::shared::{Shared, lock};
use crate::worker::Job;

/// The switches come right after the connection.
const SETTLE: Duration = Duration::from_secs(5);

pub const WATCHED: [AbProp; 3] = [
    web::SCHEDULED_MESSAGES_SENDER_ENABLED,
    web::SCHEDULED_MESSAGES_PHOTO_VIDEO_SENDER_ENABLED,
    web::SMB_MD_AGENT_CHAT_ASSIGNMENT_ENABLED,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Gates {
    /// Messages sent at a time chosen before.
    pub schedule: bool,
    /// The same with photos and videos.
    pub schedule_files: bool,
    /// A business gives each chat to one of its people.
    pub assign: bool,
}

impl Gates {
    /// Reads the answers to `WATCHED`. One the server did not give is off.
    fn read(answers: [Option<bool>; WATCHED.len()]) -> Self {
        let [schedule, schedule_files, assign] = answers.map(|on| on == Some(true));
        Gates { schedule, schedule_files, assign }
    }

    /// The capabilities that hang on a switch and have it on.
    pub fn caps(&self) -> Vec<&'static str> {
        [(self.schedule, cap::SEND_SCHEDULE)].into_iter().filter(|(on, _)| *on).map(|(_, cap)| cap).collect()
    }
}

async fn ask(client: &Client) -> Gates {
    let mut answers = [None; WATCHED.len()];
    for (answer, switch) in answers.iter_mut().zip(WATCHED) {
        *answer = client.ab_prop_enabled(switch).await;
    }
    Gates::read(answers)
}

impl Shared {
    /// Takes over what the switches say. When that changes something, the
    /// account is told once, so that what it can do is asked for again.
    fn set_gates(&self, now: Gates) {
        let before = std::mem::replace(&mut *lock(&self.gates), now);
        if before != now {
            log::info!("[whatsapp] {}: the server allows {now:?}", self.account);
            self.state(AccountState::Online);
            let _ = self.jobs.try_send(Job::Describe);
        }
    }
}

/// Reads the switches of a connection that has just come up.
pub async fn settle(shared: Weak<Shared>) {
    tokio::time::sleep(SETTLE).await;
    let Some(shared) = shared.upgrade() else { return };
    let Ok(client) = shared.online() else { return };
    let gates = ask(&client).await;
    // Lost meanwhile: the next connection asks again.
    if shared.online().is_ok() {
        shared.set_gates(gates);
    }
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::test_support::CallFixture;

    use super::*;
    use crate::tests::bench_in;

    #[tokio::test(flavor = "multi_thread")]
    async fn an_unknown_switch_is_off() {
        assert_eq!(Gates::read([None; 3]), Gates::default());
        assert_eq!(Gates::read([Some(false), None, Some(true)]), Gates { assign: true, ..Gates::default() });
        // A server that said nothing of them.
        let fixture = CallFixture::new().await.unwrap();
        assert_eq!(ask(fixture.client()).await, Gates::default());
        fixture.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_switch_that_turns_on_adds_its_capability() {
        let b = bench_in("");
        assert!(b.shared.gates.lock().unwrap().caps().is_empty());
        let on = Gates::read([Some(true), Some(false), None]);
        b.shared.set_gates(on);
        assert_eq!(b.shared.gates.lock().unwrap().caps(), [cap::SEND_SCHEDULE]);
        // Told once, and not again when the next connection says the same.
        b.shared.set_gates(on);
        assert_eq!(b.host.states(), [AccountState::Online]);
        b.shared.set_gates(Gates::default());
        assert!(b.shared.gates.lock().unwrap().caps().is_empty());
        assert_eq!(b.host.states().len(), 2);
    }
}
