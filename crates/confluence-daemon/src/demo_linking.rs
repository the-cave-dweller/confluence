//! Linking an account of a network as it goes there, step by step, with nobody
//! at the other end: for the pages of an interface that lead through it. Only
//! where this program was built without the network, and when it is asked for.

use std::sync::Weak;

use anyhow::{Result, bail};
use confluence_core::backend::{BackendRef, HostRef, LoginContext};
use confluence_core::model::*;

use crate::demo::{self, ms};
use crate::hub::Hub;
use crate::rules;

/// Has this take the place of the networks that are not in this program.
const WANTED: &str = "CONFLUENCE_DEMO_LINKING";
/// Kept with an account that was linked here: no other is opened by this.
const LINKED: &str = "demo-linked";

/// What a phone would read off the screen. It leads nowhere.
const WHATSAPP_QR: &str = "2@confluence-demo-linking,not-a-real-code,scan-it-as-often-as-you-like,1234567890";
const TELEGRAM_QR: &str = "tg://login?token=Y29uZmx1ZW5jZS1kZW1vLWxpbmtpbmc";
const PAIR_CODE: &str = "DEMO2468";
const PAIR_CODE_MS: u64 = 60_000;
/// How long the user takes to have the phone read that.
const PHONE_MS: u64 = 8_000;

pub const NUMBER: &str = "Enter your phone number with its country code";
/// The words of the networks themselves.
pub const TELEGRAM_CODE: &str = "Enter the code Telegram sent to your other devices";
pub const BEEPER_CODE: &str = "Enter the code Beeper sent to your e-mail";
pub const SERVER: &str = "Enter the address of your server";
pub const PASSWORD: &str = "Enter your password";
pub const NOT_THIS_NUMBER: &str = "the demo does not link a number that ends in 0";

pub fn is_wanted() -> bool {
    std::env::var(WANTED).is_ok_and(|wanted| wanted == "1")
}

pub fn is_linked(host: &HostRef, account: &str) -> bool {
    host.load_secret(account, LINKED).is_some()
}

fn accepted(number: String) -> Result<String> {
    if number.trim().ends_with('0') {
        bail!(NOT_THIS_NUMBER);
    }
    Ok(number)
}

/// What was filled in already, or else what the user answers.
async fn given(ctx: &LoginContext, filled_in: String, prompt: &str) -> Result<String> {
    if filled_in.trim().is_empty() { ctx.ask(prompt).await } else { Ok(filled_in) }
}

pub async fn login(ctx: LoginContext, hub: Weak<Hub>, start: LoginStart) -> Result<BackendRef> {
    let label = match start {
        LoginStart::WhatsappQr => {
            ctx.step(LoginStep::ShowQr { data: WHATSAPP_QR.into() });
            tokio::time::sleep(ms(PHONE_MS)).await;
            "+1 555 0142".to_string()
        }
        LoginStart::WhatsappCode { phone } => {
            let phone = accepted(given(&ctx, phone, NUMBER).await?)?;
            ctx.step(LoginStep::ShowPairCode { code: PAIR_CODE.into(), valid_ms: Some(PAIR_CODE_MS) });
            tokio::time::sleep(ms(PHONE_MS)).await;
            phone
        }
        LoginStart::Telegram { phone, .. } => {
            let phone = accepted(given(&ctx, phone, NUMBER).await?)?;
            ctx.ask(TELEGRAM_CODE).await?;
            phone
        }
        LoginStart::TelegramQr { .. } => {
            ctx.step(LoginStep::ShowQr { data: TELEGRAM_QR.into() });
            tokio::time::sleep(ms(PHONE_MS)).await;
            "+1 555 0143".to_string()
        }
        LoginStart::MatrixPassword { homeserver, user, password } => {
            let server = given(&ctx, homeserver, SERVER).await?;
            given(&ctx, password, PASSWORD).await?;
            let user = user.trim().trim_start_matches('@');
            let user = if user.is_empty() { "demo" } else { user };
            if user.contains(':') { format!("@{user}") } else { format!("@{user}:{}", server.trim()) }
        }
        LoginStart::MatrixSso { homeserver } => {
            let server = given(&ctx, homeserver, SERVER).await?;
            ctx.ask(PASSWORD).await?;
            format!("@demo:{}", server.trim())
        }
        LoginStart::Beeper { email } => {
            ctx.ask(BEEPER_CODE).await?;
            email
        }
        LoginStart::Demo | LoginStart::Network { .. } => bail!(rules::NOT_SERVED),
    };
    ctx.host.save_secret(&ctx.account, LINKED, "1");
    demo::link(ctx, hub, label.trim(), "Demo").await
}

#[cfg(all(test, not(any(feature = "matrix", feature = "whatsapp", feature = "telegram"))))]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use confluence_core::ipc::{Event, Reply, Request};
    use serde_json::json;

    use super::*;
    use crate::hub::tests::hub;
    use crate::hub::{Hub, lock};
    use crate::stickers::tests::ENV;

    /// Goes through the steps, giving those answers. Returns what was shown and
    /// how it ended.
    async fn through(hub: &Arc<Hub>, start: serde_json::Value, mut answers: Vec<&str>) -> (Vec<String>, String) {
        let mut events = hub.subscribe();
        let request = serde_json::from_value(json!({"method": "login", "start": start})).unwrap();
        let reply = hub.handle(request).await;
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
        let mut shown = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv()).await.expect("a step").unwrap();
            let Event::Login { flow, step } = event else { continue };
            match step {
                LoginStep::Done { account } => return (shown, account),
                LoginStep::Failed { message } => return (shown, message),
                LoginStep::ShowQr { data } => shown.push(data),
                LoginStep::ShowPairCode { code, valid_ms } => shown.push(format!("{code} {valid_ms:?}")),
                LoginStep::NeedInput { prompt } => {
                    shown.push(prompt);
                    let input = Request::LoginInput { flow, text: answers.remove(0).into() };
                    assert!(matches!(hub.handle(input).await, Reply::Ok));
                }
                _ => {}
            }
        }
    }

    #[tokio::test]
    async fn an_account_of_a_network_is_linked_only_when_it_is_asked_for() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("linking");
        crate::hub::tests::set(&hub, json!({"accounts":{"whatsapp":"bridge"}})).await.unwrap();
        let qr = json!({"kind": "whatsapp_qr"});
        assert_eq!(through(&hub, qr.clone(), Vec::new()).await, (Vec::new(), "this build has no whatsapp support".to_string()));

        // SAFETY: whoever reads or writes the environment in a test holds the
        // guard.
        unsafe { std::env::set_var(WANTED, "1") };
        let phone = |phone: &str| json!({"kind": "whatsapp_code", "phone": phone});
        assert_eq!(through(&hub, qr, Vec::new()).await, (vec![WHATSAPP_QR.into()], "whatsapp-1".into()));
        let code = format!("{PAIR_CODE} Some(60000)");
        assert_eq!(through(&hub, phone("+1 555 0111"), Vec::new()).await, (vec![code], "whatsapp-2".into()));
        assert_eq!(through(&hub, phone("+1 555 0110"), Vec::new()).await, (Vec::new(), NOT_THIS_NUMBER.into()));
        let telegram = json!({"kind": "telegram", "phone": ""});
        let asked = vec![NUMBER.to_string(), TELEGRAM_CODE.to_string()];
        assert_eq!(through(&hub, telegram.clone(), vec!["+1 555 0112", "12345"]).await, (asked, "telegram-1".into()));
        assert_eq!(through(&hub, telegram, vec!["+1 555 0110"]).await, (vec![NUMBER.into()], NOT_THIS_NUMBER.into()));
        let matrix = json!({"kind": "matrix_password", "homeserver": "", "user": "", "password": ""});
        let asked = vec![SERVER.to_string(), PASSWORD.to_string()];
        assert_eq!(through(&hub, matrix, vec!["example.org", "x"]).await, (asked, "matrix-1".into()));

        let Reply::Accounts { accounts } = hub.handle(Request::ListAccounts).await else { panic!() };
        let labels: Vec<_> = accounts.iter().map(|a| (a.protocol, a.label.as_str())).collect();
        let expected = [
            (Protocol::Whatsapp, "+1 555 0142"),
            (Protocol::Whatsapp, "+1 555 0111"),
            (Protocol::Telegram, "+1 555 0112"),
            (Protocol::Matrix, "@demo:example.org"),
        ];
        assert_eq!(labels, expected);
        // Each is opened by this again, and no other is.
        let host: HostRef = hub.clone();
        assert!(is_linked(&host, "whatsapp-1") && !is_linked(&host, "whatsapp-9"));
        assert!(demo::restore(host, Weak::new(), "whatsapp-1").await.is_ok());
        unsafe { std::env::remove_var(WANTED) };
    }

    #[test]
    fn what_linking_says_can_be_translated() {
        let texts = include_str!("../TEXTS.md");
        for text in [NUMBER, TELEGRAM_CODE, BEEPER_CODE, SERVER, PASSWORD, NOT_THIS_NUMBER] {
            assert!(texts.contains(&format!("\n{text}\t")), "{text}");
        }
    }
}
