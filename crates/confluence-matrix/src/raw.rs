//! Requests the library has no type for.
//!
//! The answers may hold tokens and private data, so neither the log nor an
//! error gets anything of them but the status.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::{Client, HttpError};
use serde_json::Value;
use confluence_core::backend::{Refused, RetryAfter};

use crate::errors::{LONGEST_WAIT, UNTOLD_WAIT};
use crate::say;

const LIMIT: Duration = Duration::from_secs(30);

/// Whether the server says that it does not have what a request is about.
pub fn not_found(error: &HttpError) -> bool {
    let answer = error.as_client_api_error();
    answer.is_some_and(|answer| {
        answer.status_code.as_u16() == 404 && !matches!(answer.error_kind(), Some(ErrorKind::Unrecognized))
    })
}

/// A request that came to nothing.
#[derive(Debug)]
pub struct Failed {
    /// Nothing when there was no answer.
    status: Option<u16>,
    /// Name that Matrix has for the error.
    code: Option<String>,
    wait: Option<Duration>,
}

impl Failed {
    /// The server does not have this address, or not for this account.
    pub fn absent(&self) -> bool {
        matches!(self.status, Some(403 | 404)) || self.code.as_deref() == Some("M_UNRECOGNIZED")
    }

    /// The error in the terms the daemon acts on.
    pub fn refused(self) -> anyhow::Error {
        match self.status {
            Some(403) => Refused(say::REFUSED.into()).into(),
            Some(429) => RetryAfter(self.wait.unwrap_or(UNTOLD_WAIT).min(LONGEST_WAIT)).into(),
            Some(status) => anyhow!("HTTP {status}"),
            None => anyhow!("no answer"),
        }
    }
}

/// Sends an object to the homeserver of the account. `path` are the parts of
/// the address after the one of the server, as they are read. Returns what the
/// server says.
pub async fn put(client: &Client, path: &[&str], content: &Value) -> Result<Value, Failed> {
    let silent = || Failed { status: None, code: None, wait: None };
    let token = client.access_token().ok_or_else(silent)?;
    let mut url = client.homeserver();
    url.path_segments_mut().map_err(|()| silent())?.pop_if_empty().extend(path);
    let request = client.http_client().raw().put(url).bearer_auth(token).timeout(LIMIT);
    let request = request.header("Content-Type", "application/json").body(content.to_string());
    let response = request.send().await.map_err(|_| silent())?;
    let status = response.status();
    let answer = response.text().await.unwrap_or_default();
    let answer: Value = serde_json::from_str(&answer).unwrap_or_default();
    if status.is_success() {
        return Ok(answer);
    }
    Err(Failed {
        status: Some(status.as_u16()),
        code: answer["errcode"].as_str().map(str::to_string),
        wait: answer["retry_after_ms"].as_u64().map(Duration::from_millis),
    })
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_without_sense_is_cut_short() {
        let asked = |wait| Failed { status: Some(429), code: None, wait }.refused().downcast::<RetryAfter>().unwrap().0;
        let second = Duration::from_secs(1);
        assert_eq!([Some(second), None].map(asked), [second, UNTOLD_WAIT]);
        assert_eq!(asked(Some(Duration::from_millis(u64::MAX))), LONGEST_WAIT);
    }
}
