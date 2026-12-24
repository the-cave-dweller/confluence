//! Signing in, with the code Telegram sends or with a QR code.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use grammers_client::client::PasswordToken;
use grammers_client::{InvocationError, SignInError};
use grammers_session::updates::UpdatesLike;
use grammers_tl_types as tl;
use confluence_core::backend::{BackendRef, LoginContext};
use confluence_core::model::{LoginStart, LoginStep};
use tokio::sync::mpsc;

use crate::api::{self, Api};
use crate::backend::Telegram;
use crate::link::{Ends, Link, Runner, explain};
use crate::session::{greet, log_out};

/// How long QR codes are shown before giving up.
const QR_PATIENCE: Duration = Duration::from_secs(600);
/// How long to wait for any one answer.
const TIMEOUT: Duration = Duration::from_secs(60);
const NO_ACCOUNT: &str =
    "this number has no Telegram account; create one with the Telegram app on a phone first";

pub async fn run(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    let (phone, api_id, api_hash) = match start {
        LoginStart::Telegram { phone, api_id, api_hash } => (Some(phone_digits(&phone)?), api_id, api_hash),
        LoginStart::TelegramQr { api_id, api_hash } => (None, api_id, api_hash),
        _ => bail!("not a Telegram login"),
    };
    let (api, typed) = api::resolve(api_id, api_hash.as_deref())?;
    let backend = Telegram::new(ctx.host.clone(), &ctx.account)?;
    ctx.working("Connecting to Telegram…");
    let (link, Ends { mut updates, runner }) = Link::open_for_login(&backend.shared().store, api.api_id);
    let link = Arc::new(link);
    // On an error the attempt is dropped, which ends the session.
    let mut attempt = Attempt { backend: Some(backend), link: link.clone(), runner: Some(runner), signed_in: false };
    match &phone {
        Some(phone) => with_code(&ctx, &link, &api, phone, &mut attempt.signed_in).await?,
        None => with_qr(&ctx, &link, &api, &mut updates, &mut attempt.signed_in).await?,
    }
    ctx.working("Signing in…");
    let backend = attempt.backend.as_ref().expect("only taken below");
    within(greet(backend.shared(), &link)).await?.map_err(explain)?;
    if !backend.shared().store.signed_in()? {
        bail!("Telegram did not say who signed in");
    }
    api::remember(&ctx.host, &ctx.account, &api, typed);
    let backend = attempt.backend.take().expect("only taken here");
    link.handle.quit();
    Ok(Arc::new(backend))
}

fn phone_digits(phone: &str) -> Result<String> {
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    let odd = phone.chars().any(|c| !c.is_ascii_digit() && !matches!(c, '+' | ' ' | '-' | '(' | ')' | '.' | '/'));
    let digits = digits.strip_prefix("00").unwrap_or(&digits);
    if odd || !(7..=15).contains(&digits.len()) {
        bail!("enter the phone number with its country code");
    }
    Ok(digits.to_string())
}

async fn within<T>(work: impl Future<Output = T>) -> Result<T> {
    tokio::time::timeout(TIMEOUT, work).await.context("Telegram does not answer; check the network and try again")
}

/// Asks the data centre the account lives in, moving there when told to.
async fn ask<R: tl::RemoteCall>(link: &Link, request: &R) -> Result<Result<R::Return, InvocationError>> {
    for _ in 0..3 {
        match within(link.call(request)).await? {
            Err(InvocationError::Rpc(e)) if e.code == 303 && e.value.is_some() => {
                link.move_home(e.value.unwrap_or_default() as i32)?;
            }
            answer => return Ok(answer),
        }
    }
    bail!("Telegram keeps sending us to other servers")
}

fn refused(e: InvocationError) -> anyhow::Error {
    let InvocationError::Rpc(r) = &e else { return explain(e) };
    let text = match r.name.as_str() {
        "API_ID_INVALID" => "Telegram does not accept those API credentials; check them at my.telegram.org",
        "API_ID_PUBLISHED_FLOOD" => "Telegram blocked those API credentials because they were made public",
        "PHONE_NUMBER_INVALID" => "Telegram does not accept that phone number; enter it with its country code",
        "PHONE_NUMBER_BANNED" => "Telegram banned this phone number",
        "PHONE_NUMBER_UNOCCUPIED" => NO_ACCOUNT,
        "PHONE_NUMBER_FLOOD" | "PHONE_PASSWORD_FLOOD" => "too many attempts; wait some hours before trying again",
        "UPDATE_APP_TO_LOGIN" => "Telegram asks for a newer version of this program",
        _ => return explain(e),
    };
    let text = text.to_string();
    anyhow::Error::from(e).context(text)
}

fn authorized(answer: tl::enums::auth::Authorization) -> Result<()> {
    match answer {
        tl::enums::auth::Authorization::Authorization(_) => Ok(()),
        tl::enums::auth::Authorization::SignUpRequired(_) => bail!(NO_ACCOUNT),
    }
}

// With a code

/// How to ask for a code sent this way, and whether it came by e-mail.
fn prompt(kind: &tl::enums::auth::SentCodeType) -> Result<(String, bool)> {
    use tl::enums::auth::SentCodeType as T;
    let text = match kind {
        T::App(_) => "Enter the code Telegram sent to your other devices".into(),
        T::Sms(_) | T::FirebaseSms(_) => "Enter the code you got by SMS".into(),
        T::Call(_) => "Enter the code from the phone call".into(),
        T::FlashCall(_) => "Enter the number that has just called you".into(),
        T::MissedCall(c) => format!("Enter the last {} digits of the number that has just called you", c.length),
        T::FragmentSms(_) => "Enter the code you got on Fragment".into(),
        T::SmsWord(_) => "Enter the word you got by SMS".into(),
        T::SmsPhrase(_) => "Enter the phrase you got by SMS".into(),
        T::EmailCode(c) => return Ok((format!("Enter the code sent to {}", c.email_pattern), true)),
        T::SetUpEmailRequired(_) => {
            bail!("Telegram wants an e-mail address for this account; add it with the Telegram app first")
        }
    };
    Ok((text, false))
}

async fn with_code(ctx: &LoginContext, link: &Link, api: &Api, phone: &str, signed_in: &mut bool) -> Result<()> {
    let request = tl::functions::auth::SendCode {
        phone_number: phone.to_string(),
        api_id: api.api_id,
        api_hash: api.api_hash.clone(),
        settings: tl::types::CodeSettings {
            allow_flashcall: false,
            current_number: false,
            allow_app_hash: false,
            allow_missed_call: false,
            allow_firebase: false,
            unknown_number: false,
            logout_tokens: None,
            token: None,
            app_sandbox: None,
        }
        .into(),
    };
    let mut trouble = "";
    'send: loop {
        let sent = match ask(link, &request).await?.map_err(refused)? {
            tl::enums::auth::SentCode::Code(c) => c,
            tl::enums::auth::SentCode::Success(s) => {
                authorized(s.authorization)?;
                *signed_in = true;
                return Ok(());
            }
            tl::enums::auth::SentCode::PaymentRequired(_) => {
                bail!("Telegram asks to pay for the code of this number; sign in with a QR code instead")
            }
        };
        let (prompt, email) = prompt(&sent.r#type)?;
        loop {
            let code = ctx.ask(&format!("{trouble}{prompt}")).await?.trim().to_string();
            if code.is_empty() {
                continue;
            }
            ctx.working("Checking the code…");
            let request = tl::functions::auth::SignIn {
                phone_number: phone.to_string(),
                phone_code_hash: sent.phone_code_hash.clone(),
                phone_code: (!email).then(|| code.clone()),
                email_verification: email.then(|| tl::types::EmailVerificationCode { code: code.clone() }.into()),
            };
            match ask(link, &request).await? {
                Ok(answer) => {
                    authorized(answer)?;
                    *signed_in = true;
                    return Ok(());
                }
                Err(e) if e.is("SESSION_PASSWORD_NEEDED") => return with_password(ctx, link, signed_in).await,
                Err(e) if e.is("PHONE_CODE_EXPIRED") || e.is("EMAIL_VERIFY_EXPIRED") => {
                    trouble = "That code has expired and another one is on its way. ";
                    continue 'send;
                }
                Err(e) if e.is("PHONE_CODE_*") || e.is("CODE_INVALID") || e.is("EMAIL_CODE_INVALID") => {
                    trouble = "That code is not right. ";
                }
                Err(e) => return Err(refused(e)),
            }
        }
    }
}

// Two-step verification

async fn with_password(ctx: &LoginContext, link: &Link, signed_in: &mut bool) -> Result<()> {
    let mut trouble = "";
    loop {
        // Every attempt needs a new challenge.
        let tl::enums::account::Password::Password(challenge) =
            ask(link, &tl::functions::account::GetPassword {}).await?.map_err(refused)?;
        if !matches!(&challenge.current_algo, Some(a) if !matches!(a, tl::enums::PasswordKdfAlgo::Unknown)) {
            bail!("Telegram checks this account's password in a way not supported here");
        }
        let hint = challenge.hint.as_deref().filter(|h| !h.is_empty()).map(|h| format!(" (hint: {h})"));
        let question = format!("{trouble}Enter your two-step verification password{}", hint.unwrap_or_default());
        let password = ctx.ask(&question).await?;
        if password.is_empty() {
            continue;
        }
        ctx.working("Checking the password…");
        match within(link.client.check_password(PasswordToken::new(challenge), password)).await? {
            Ok(_) => {
                *signed_in = true;
                return Ok(());
            }
            Err(SignInError::InvalidPassword(_)) => trouble = "That password is not right. ",
            Err(SignInError::Other(e)) => return Err(refused(e)),
            Err(e) => bail!("signing in: {e}"),
        }
    }
}

// With a QR code

fn qr_link(token: &[u8]) -> String {
    format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(token))
}

async fn with_qr(
    ctx: &LoginContext,
    link: &Link,
    api: &Api,
    updates: &mut mpsc::Receiver<UpdatesLike>,
    signed_in: &mut bool,
) -> Result<()> {
    use tl::enums::auth::LoginToken as T;
    let export =
        tl::functions::auth::ExportLoginToken { api_id: api.api_id, api_hash: api.api_hash.clone(), except_ids: Vec::new() };
    let started = Instant::now();
    loop {
        if started.elapsed() > QR_PATIENCE {
            bail!("the time to scan the code ran out");
        }
        let mut answer = ask(link, &export).await?;
        if let Ok(T::MigrateTo(m)) = answer {
            link.move_home(m.dc_id)?;
            answer = ask(link, &tl::functions::auth::ImportLoginToken { token: m.token }).await?;
        }
        match answer {
            Ok(T::Token(t)) => {
                ctx.step(LoginStep::ShowQr { data: qr_link(&t.token) });
                let left = i64::from(t.expires) - crate::shared::now_ms() / 1000;
                // The clock of this device may be wrong.
                let left = Duration::from_secs(left.clamp(10, 30) as u64);
                tokio::select! {
                    _ = tokio::time::sleep(left) => {}
                    _ = scanned(updates) => ctx.working("Signing in…"),
                    _ = cancelled(ctx) => bail!("cancelled"),
                }
            }
            Ok(T::Success(s)) => {
                authorized(s.authorization)?;
                *signed_in = true;
                return Ok(());
            }
            Ok(T::MigrateTo(_)) => bail!("Telegram keeps sending us to other servers"),
            Err(e) if e.is("SESSION_PASSWORD_NEEDED") => return with_password(ctx, link, signed_in).await,
            // Scanned too late; the next one is on its way.
            Err(e) if e.is("AUTH_TOKEN_EXPIRED") || e.is("AUTH_TOKEN_INVALID*") => {}
            Err(e) => return Err(refused(e)),
        }
    }
}

/// Waits until somebody scans the code.
async fn scanned(updates: &mut mpsc::Receiver<UpdatesLike>) {
    while let Some(update) = updates.recv().await {
        if is_scan(&update) {
            return;
        }
    }
    std::future::pending().await
}

fn is_scan(update: &UpdatesLike) -> bool {
    let UpdatesLike::Updates(updates) = update else { return false };
    let scan = |u: &tl::enums::Update| matches!(u, tl::enums::Update::LoginToken);
    match updates {
        tl::enums::Updates::UpdateShort(u) => scan(&u.update),
        tl::enums::Updates::Updates(u) => u.updates.iter().any(scan),
        tl::enums::Updates::Combined(u) => u.updates.iter().any(scan),
        _ => false,
    }
}

/// Nothing is asked for while a code is shown, so the channel only closes.
async fn cancelled(ctx: &LoginContext) {
    while ctx.input.recv().await.is_ok() {}
}

/// A login under way. The daemon cancels by dropping it, and a session opened
/// by then must not stay on the user's list of devices.
struct Attempt {
    backend: Option<Telegram>,
    link: Arc<Link>,
    runner: Option<Runner>,
    signed_in: bool,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let Some(backend) = self.backend.take() else { return };
        let (link, runner) = (self.link.clone(), self.runner.take());
        if self.signed_in {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(10), log_out(backend.shared(), &link)).await;
                drop(runner);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_numbers_are_cleaned_up() {
        assert_eq!(phone_digits("+34 600-111 222").unwrap(), "34600111222");
        assert_eq!(phone_digits("0034600111222").unwrap(), "34600111222");
        assert!(phone_digits("600").is_err());
        assert!(phone_digits("@somebody1234567").is_err());
    }

    #[test]
    fn qr_codes_hold_the_link_telegram_expects() {
        assert_eq!(qr_link(&[0xfb, 0xff, 0xfe, 1]), "tg://login?token=-__-AQ");
    }

    #[test]
    fn scans_are_noticed() {
        let short = |update| UpdatesLike::Updates(tl::types::UpdateShort { update, date: 0 }.into());
        assert!(is_scan(&short(tl::enums::Update::LoginToken)));
        assert!(!is_scan(&short(tl::enums::Update::Config)));
        assert!(!is_scan(&UpdatesLike::Updates(tl::enums::Updates::TooLong)));
    }

    #[test]
    fn prompts_say_where_the_code_is() {
        let mail = tl::types::auth::SentCodeTypeEmailCode {
            apple_signin_allowed: false,
            google_signin_allowed: false,
            email_pattern: "a***@b.c".into(),
            length: 6,
            reset_available_period: None,
            reset_pending_date: None,
        };
        assert_eq!(prompt(&mail.into()).unwrap(), ("Enter the code sent to a***@b.c".into(), true));
        assert!(!prompt(&tl::types::auth::SentCodeTypeApp { length: 5 }.into()).unwrap().1);
        let setup = tl::types::auth::SentCodeTypeSetUpEmailRequired { apple_signin_allowed: false, google_signin_allowed: false };
        assert!(prompt(&setup.into()).is_err());
    }
}
