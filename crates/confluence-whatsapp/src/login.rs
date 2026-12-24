//! Linking a phone, by QR code or by pairing code.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use confluence_core::backend::{BackendRef, LoginContext};
use confluence_core::model::{LoginStart, LoginStep};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::backend::Whatsapp;
use crate::jid;
use crate::shared::lock;

/// Each connection hands out a few minutes' worth of codes.
const MAX_ROUNDS: u32 = 5;
/// After pairing, the client reconnects with its new identity.
const FIRST_CONNECTION: Duration = Duration::from_secs(60);
/// A code typed at the last moment gets this long to finish linking before
/// it is replaced.
const CODE_GRACE: Duration = Duration::from_secs(10);

pub enum LoginEvent {
    Qr(String),
    /// A pairing code, and how long the phone accepts it.
    Code(String, Duration),
    CodeExpired,
    Paired,
    Connected,
    Failed(String),
    /// The client stopped, normally because nobody scanned its codes.
    Ended,
}

pub async fn run(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    let phone = match start {
        LoginStart::WhatsappQr => None,
        LoginStart::WhatsappCode { phone } => match jid::phone_digits(&phone) {
            Some(digits) => Some(digits),
            None => bail!("enter the phone number with its country code"),
        },
        _ => bail!("not a WhatsApp login"),
    };
    let backend = Whatsapp::new(ctx.host.clone(), &ctx.account)?;
    let (tx, events) = mpsc::unbounded_channel();
    *lock(&backend.shared().login) = Some(tx);

    let mut attempt = Attempt { backend: Some(backend), paired: false };
    // On an error the attempt is dropped, which stops and unlinks the client.
    follow(&ctx, &mut attempt, phone, events).await?;
    let backend = attempt.backend.take().expect("only taken here");
    *lock(&backend.shared().login) = None;
    Ok(Arc::new(backend))
}

async fn follow(
    ctx: &LoginContext,
    attempt: &mut Attempt,
    phone: Option<String>,
    mut events: mpsc::UnboundedReceiver<LoginEvent>,
) -> Result<()> {
    let backend = attempt.backend.as_ref().expect("set until the login ends");
    ctx.working("Connecting to WhatsApp…");
    backend.session().start(true, phone.clone()).await?;
    let mut rounds = 1;
    // When the code on screen stops working. Nothing announces it.
    let mut code_ends = None;
    loop {
        let event = tokio::select! {
            event = next_event(&mut events, code_ends.filter(|_| !attempt.paired)) => event,
            // Nothing is asked for, so the channel only ever closes.
            input = ctx.input.recv() => match input {
                Ok(_) => continue,
                Err(_) => bail!("cancelled"),
            },
            _ = tokio::time::sleep(FIRST_CONNECTION), if attempt.paired => {
                log::warn!("[whatsapp] linked, but not connected yet");
                return Ok(());
            }
        };
        match event {
            Some(LoginEvent::Qr(data)) if phone.is_none() && !attempt.paired => ctx.step(LoginStep::ShowQr { data }),
            // The code screen has no use for the QR codes that come along.
            Some(LoginEvent::Qr(_)) => {}
            Some(LoginEvent::Code(code, valid)) => {
                code_ends = Some(Instant::now() + valid + CODE_GRACE);
                ctx.step(pair_code(code, valid));
            }
            Some(LoginEvent::Paired) => {
                attempt.paired = true;
                ctx.working("Linking…");
            }
            Some(LoginEvent::Connected) if attempt.paired => {
                backend.shared().refresh_me();
                return Ok(());
            }
            Some(LoginEvent::Connected) => {}
            Some(LoginEvent::Failed(message)) => bail!("WhatsApp did not link this device: {message}"),
            Some(LoginEvent::CodeExpired | LoginEvent::Ended) => {
                if attempt.paired {
                    bail!("the connection ended while linking");
                }
                if rounds == MAX_ROUNDS {
                    bail!("the time to link the phone ran out");
                }
                rounds += 1;
                code_ends = None;
                ctx.working("Asking for a new code…");
                backend.session().stop().await;
                backend.session().start(true, phone.clone()).await?;
            }
            None => bail!("the WhatsApp client is gone"),
        }
    }
}

fn pair_code(code: String, valid: Duration) -> LoginStep {
    LoginStep::ShowPairCode { code, valid_ms: u64::try_from(valid.as_millis()).ok() }
}

/// The next thing the client reports. A pairing code that outlived
/// `code_ends` counts as expired: the client keeps waiting on it in silence,
/// while the phone no longer accepts it.
async fn next_event(
    events: &mut mpsc::UnboundedReceiver<LoginEvent>,
    code_ends: Option<Instant>,
) -> Option<LoginEvent> {
    tokio::select! {
        // What already happened goes first, so that a link made just in time
        // is not taken for an expired code.
        biased;
        event = events.recv() => event,
        _ = tokio::time::sleep_until(code_ends.unwrap_or_else(Instant::now)), if code_ends.is_some() => {
            Some(LoginEvent::CodeExpired)
        }
    }
}

/// A login under way. The daemon cancels by dropping it, and a phone linked
/// by then must not keep a device nobody uses.
struct Attempt {
    backend: Option<Whatsapp>,
    paired: bool,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let Some(backend) = self.backend.take() else { return };
        let paired = self.paired;
        tokio::spawn(async move {
            if paired && let Ok(client) = backend.shared().client() {
                let _ = tokio::time::timeout(Duration::from_secs(10), client.logout()).await;
            }
            backend.session().stop().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_shown_with_its_time() {
        let LoginStep::ShowPairCode { code, valid_ms } = pair_code("ABCD1234".into(), Duration::from_secs(180)) else {
            panic!("it is a code")
        };
        assert_eq!((code.as_str(), valid_ms), ("ABCD1234", Some(180_000)));
    }

    #[tokio::test]
    async fn a_code_past_its_time_is_renewed() {
        let (tx, mut events) = mpsc::unbounded_channel();
        let lapsed = Some(Instant::now());
        // Linking that got through in time wins over the clock.
        tx.send(LoginEvent::Paired).unwrap();
        assert!(matches!(next_event(&mut events, lapsed).await, Some(LoginEvent::Paired)));
        assert!(matches!(next_event(&mut events, lapsed).await, Some(LoginEvent::CodeExpired)));
        // A code still good, or none at all, only waits for the client.
        let later = Some(Instant::now() + Duration::from_secs(3600));
        tx.send(LoginEvent::Connected).unwrap();
        assert!(matches!(next_event(&mut events, later).await, Some(LoginEvent::Connected)));
        let quiet = tokio::time::timeout(Duration::from_millis(50), next_event(&mut events, later)).await;
        assert!(quiet.is_err());
        drop(tx);
        assert!(next_event(&mut events, None).await.is_none());
    }
}
