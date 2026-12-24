//! Requests the library has no type for.
//!
//! The answers may hold tokens and private data, so neither the log nor an
//! error gets anything of them but the status.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::Client;
use serde_json::Value;

const LIMIT: Duration = Duration::from_secs(30);

/// Asks a server that knows the account by the access token of its session:
/// no other address may be given.
pub async fn get(client: &Client, url: &str) -> Result<Value> {
    let token = client.access_token().context("the session has no token")?;
    let request = client.http_client().raw().get(url).bearer_auth(token).timeout(LIMIT);
    let response = request.send().await.map_err(|e| e.without_url()).context("no answer")?;
    let status = response.status();
    if !status.is_success() {
        bail!("HTTP {}", status.as_u16());
    }
    let answer = response.text().await.map_err(|e| e.without_url()).context("the answer was cut short")?;
    serde_json::from_str(&answer).map_err(|_| anyhow!("the answer is not JSON"))
}
