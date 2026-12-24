//! Logging in, and storing and restoring the session.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::ruma::api::client::session::get_login_types::v3::LoginType;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::utils::local_server::{LocalServerBuilder, LocalServerIpAddress, LocalServerResponse};
use matrix_sdk::{Client, ClientBuilder};
use serde::{Deserialize, Serialize};
use confluence_core::APP_NAME;
use confluence_core::backend::{BackendRef, Host, HostRef, LoginContext};
use confluence_core::model::LoginStart;

use crate::backend::MatrixBackend;
use crate::beeper;

pub const USER_AGENT: &str = concat!("Confluence/", env!("CARGO_PKG_VERSION"));

const SESSION: &str = "session";
const PASSPHRASE: &str = "store-passphrase";

const SSO_PAGE: &str = "<!DOCTYPE html><meta charset=utf-8><meta name=viewport content='width=device-width'>\
<title>Confluence</title><p style='font:1.2em sans-serif;text-align:center;margin-top:4em'>\
You can close this page and return to Confluence.</p>";

/// Everything needed to resume without asking the server where it lives.
#[derive(Serialize, Deserialize)]
struct StoredSession {
    homeserver: String,
    #[serde(flatten)]
    session: MatrixSession,
}

fn store_dir(host: &dyn Host, account: &str) -> PathBuf {
    host.data_dir(account).join("sdk")
}

fn builder(host: &dyn Host, account: &str, passphrase: &str) -> ClientBuilder {
    Client::builder()
        .user_agent(USER_AGENT)
        .sqlite_store(store_dir(host, account), Some(passphrase))
        // The sync loop has its own backoff and has to learn about failures.
        .request_config(RequestConfig::new().timeout(Duration::from_secs(45)).retry_limit(2))
        .with_encryption_settings(EncryptionSettings {
            // Only for accounts without an identity: other clients refuse to
            // share keys with devices that no identity has signed.
            auto_enable_cross_signing: true,
            backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
            // A new backup is of no use until the user has its recovery key.
            auto_enable_backups: false,
        })
}

/// Splits `@user:server` when no server was given.
fn server_of(homeserver: &str, user: &str) -> Result<String> {
    let homeserver = homeserver.trim();
    if !homeserver.is_empty() {
        return Ok(homeserver.to_string());
    }
    user.trim()
        .strip_prefix('@')
        .and_then(|user| user.split_once(':'))
        .map(|(_, server)| server.to_string())
        .filter(|server| !server.is_empty())
        .context("enter the homeserver, or a full user id such as @name:example.org")
}

pub async fn login(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    let host = ctx.host.clone();
    let account = ctx.account.clone();

    let dir = store_dir(&*host, &account);
    if dir.exists() {
        // Left by an attempt that failed; its keys belong to another device.
        tokio::fs::remove_dir_all(&dir).await.context("could not clear the previous session")?;
    }
    tokio::fs::create_dir_all(&dir).await.context("could not create the account's directory")?;
    let passphrase: String = rand::random::<[u8; 32]>().iter().map(|byte| format!("{byte:02x}")).collect();
    let builder = builder(&*host, &account, &passphrase);

    let client = match start {
        LoginStart::MatrixPassword { homeserver, user, password } => {
            let server = server_of(&homeserver, &user)?;
            let client = discover(&ctx, builder, &server).await?;
            password_login(&client, user.trim(), &password).await?;
            client
        }
        LoginStart::MatrixSso { homeserver } => {
            let server = server_of(&homeserver, "")?;
            let client = discover(&ctx, builder, &server).await?;
            sso_login(&ctx, &client).await?;
            client
        }
        LoginStart::Beeper { email } => {
            // The code first: it is what usually fails.
            let token = beeper::login_token(&ctx, &email).await?;
            let client =
                builder.homeserver_url(beeper::HOMESERVER).build().await.context("could not set up the session")?;
            ctx.working("Signing in…");
            let data = [("token".to_string(), token.into())].into_iter().collect();
            client
                .matrix_auth()
                .login_custom(beeper::LOGIN_TYPE, data)?
                .initial_device_display_name(APP_NAME)
                .send()
                .await
                .map_err(login_error)?;
            client
        }
        LoginStart::Network { .. } => bail!("connecting a network is not supported here"),
        other => bail!("{:?} is not a Matrix login", other.protocol()),
    };

    let session = client.matrix_auth().session().context("the server did not return a session")?;
    let stored = StoredSession { homeserver: client.homeserver().to_string(), session };
    host.save_secret(&account, PASSPHRASE, &passphrase);
    host.save_secret(&account, SESSION, &serde_json::to_string(&stored)?);
    let user = stored.session.meta.user_id;
    let name = client.account().get_display_name().await.ok().flatten();
    host.account_profile(&account, user.as_str(), name.as_deref());
    log::info!("[matrix] {account} logged in");
    MatrixBackend::create(host, account, client)
}

pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    let secret = |key| host.load_secret(account, key).with_context(|| format!("the account has no stored {key}"));
    let stored: StoredSession =
        serde_json::from_str(&secret(SESSION)?).map_err(|_| anyhow!("the stored session is damaged"))?;
    let client = builder(&*host, account, &secret(PASSPHRASE)?)
        .homeserver_url(&stored.homeserver)
        .build()
        .await
        .context("could not open the account's data")?;
    client.restore_session(stored.session).await.context("could not restore the session")?;
    MatrixBackend::create(host.clone(), account.to_string(), client)
}

async fn discover(ctx: &LoginContext, builder: ClientBuilder, server: &str) -> Result<Client> {
    ctx.working("Looking for the server…");
    builder
        .server_name_or_homeserver_url(server)
        .build()
        .await
        .with_context(|| format!("could not find a Matrix server at {server}"))
}

async fn password_login(client: &Client, user: &str, password: &str) -> Result<()> {
    let flows = client.matrix_auth().get_login_types().await.context("the server does not answer")?.flows;
    if !flows.iter().any(|flow| matches!(flow, LoginType::Password(_))) {
        bail!("this server has no password login; sign in with the browser");
    }
    client
        .matrix_auth()
        .login_username(user, password)
        .initial_device_display_name(APP_NAME)
        .send()
        .await
        .map_err(login_error)?;
    Ok(())
}

async fn sso_login(ctx: &LoginContext, client: &Client) -> Result<()> {
    let flows = client.matrix_auth().get_login_types().await.context("the server does not answer")?.flows;
    if !flows.iter().any(|flow| matches!(flow, LoginType::Sso(_))) {
        bail!("this server has no browser login; use a user name and password");
    }
    let server = LocalServerBuilder::new()
        .ip_address(LocalServerIpAddress::Localhostv4)
        .response(LocalServerResponse::Html(SSO_PAGE.to_string()));
    let login = client
        .matrix_auth()
        .login_sso(|url| async move {
            ctx.step(confluence_core::model::LoginStep::OpenUrl { url });
            Ok(())
        })
        .initial_device_display_name(APP_NAME)
        .server_builder(server)
        .send();
    // The browser may never come back, so the user has to be able to cancel.
    let cancelled = async { while ctx.input.recv().await.is_ok() {} };
    tokio::select! {
        result = login => result.map(drop).map_err(login_error),
        () = cancelled => bail!("cancelled"),
    }
}

fn login_error(error: matrix_sdk::Error) -> anyhow::Error {
    match error.client_api_error_kind() {
        Some(ErrorKind::Forbidden) => anyhow!("the server rejected the user name or password"),
        Some(ErrorKind::UserDeactivated) => anyhow!("this account has been deactivated"),
        Some(ErrorKind::LimitExceeded(_)) => anyhow!("too many attempts; wait a few minutes"),
        _ => anyhow!(error).context("could not sign in"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_from_the_user_id() {
        assert_eq!(server_of(" example.org ", "ana").unwrap(), "example.org");
        assert_eq!(server_of("", "@ana:example.org:8448").unwrap(), "example.org:8448");
        assert!(server_of("", "ana").is_err());
        assert!(server_of("", "@ana").is_err());
    }

    #[test]
    fn stored_session_survives_a_round_trip() {
        let json = r#"{"homeserver":"https://x/","user_id":"@a:x","device_id":"D","access_token":"t"}"#;
        let stored: StoredSession = serde_json::from_str(json).unwrap();
        assert_eq!(stored.session.meta.user_id, "@a:x");
        let again: StoredSession = serde_json::from_str(&serde_json::to_string(&stored).unwrap()).unwrap();
        assert_eq!(again.session.tokens.access_token, "t");
    }
}
