//! Requests the library has no type for.
//!
//! The answers may hold tokens and private data, so neither the log nor an
//! error gets anything of them but the status.

use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::ruma::api::error::ErrorKind;
pub use matrix_sdk::ruma::exports::http::Method;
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

    /// Whoever was asked said no, and not that it cannot answer now.
    pub fn answered(&self) -> bool {
        self.status.is_some_and(|status| status != 429 && (status < 500 || self.code.is_some()))
    }

    /// One that nobody answered in time.
    pub fn without_answer() -> Self {
        Self { status: None, code: None, wait: None }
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

/// Without anything the server wrote but the name of the error.
impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(status) = self.status else { return f.write_str("no answer") };
        write!(f, "HTTP {status}")?;
        let is_name = |code: &str| code.bytes().all(|b| b.is_ascii_uppercase() || b"_.".contains(&b));
        match self.code.as_deref().filter(|code| code.len() <= 64 && is_name(code)) {
            Some(code) => write!(f, " {code}"),
            None => Ok(()),
        }
    }
}

/// Sends an object to the homeserver of the account. It has it even when what
/// it says to that is lost, which is nothing then.
pub async fn put(client: &Client, path: &[&str], content: &Value) -> Result<Value, Failed> {
    Ok(request(client, Method::PUT, path, &[], Some(content)).await?.unwrap_or_default())
}

/// Asks the homeserver of the account for something. `path` are the parts of
/// the address after the one of the server and `query` what follows them, all
/// as they are read. Returns what the server says, which is an object: one that
/// breaks off is no answer, and never one with nothing in it.
pub async fn ask(
    client: &Client,
    method: Method,
    path: &[&str],
    query: &[(&str, &str)],
    content: Option<&Value>,
) -> Result<Value, Failed> {
    request(client, method, path, query, content).await?.ok_or_else(Failed::without_answer)
}

/// Sends a request. Returns the object in the answer of a server that granted
/// it, if there is one that can be read.
async fn request(
    client: &Client,
    method: Method,
    path: &[&str],
    query: &[(&str, &str)],
    content: Option<&Value>,
) -> Result<Option<Value>, Failed> {
    let silent = Failed::without_answer;
    let token = client.access_token().ok_or_else(silent)?;
    let mut url = client.homeserver();
    url.path_segments_mut().map_err(|()| silent())?.pop_if_empty().extend(path);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let mut request = client.http_client().raw().request(method, url).bearer_auth(token).timeout(LIMIT);
    if let Some(content) = content {
        request = request.header("Content-Type", "application/json").body(content.to_string());
    }
    let response = request.send().await.map_err(|_| silent())?;
    let status = response.status();
    let answer = response.text().await.ok().and_then(|answer| serde_json::from_str::<Value>(&answer).ok());
    let answer = answer.filter(Value::is_object);
    if status.is_success() {
        return Ok(answer);
    }
    let answer = answer.unwrap_or_default();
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
    fn a_failure_shows_no_words_of_the_server() {
        let failed = |status, code: &str| Failed { status: Some(status), code: Some(code.into()), wait: None };
        assert_eq!(failed(404, "M_NOT_FOUND").to_string(), "HTTP 404 M_NOT_FOUND");
        assert_eq!(failed(500, "for +34600000000").to_string(), "HTTP 500");
        assert_eq!(Failed::without_answer().to_string(), "no answer");
        assert!(failed(500, "FI.MAU.NOT_THERE").answered() && !failed(429, "M_LIMIT_EXCEEDED").answered());
        assert!(!Failed { status: Some(502), code: None, wait: None }.answered());
    }

    /// Nobody may take it for one with nothing in it.
    #[tokio::test]
    async fn an_answer_that_cannot_be_read_is_none() {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        // Broken off, no JSON, JSON that says nothing, and one that is good. The
        // address is the place of the answer.
        let answers = [(500, "{\"users\": {"), (2, "no"), (4, "null"), (2, "[]"), (7, "{\"a\":1}")];
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).await.unwrap_or_default();
                let request = String::from_utf8_lossy(&request[..read]);
                let place = request.split(' ').nth(1).and_then(|path| path[1..].parse::<usize>().ok());
                let Some((length, body)) = place.and_then(|place| answers.get(place)) else { continue };
                let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        let client = Client::builder().homeserver_url(&address).build().await.unwrap();
        let session = serde_json::json!({"user_id": "@me:test", "device_id": "DEV", "access_token": "x"});
        client.restore_session(serde_json::from_value::<MatrixSession>(session).unwrap()).await.unwrap();
        for place in 0..answers.len() {
            let expected = (place == 4).then(|| serde_json::json!({"a": 1}));
            let path = [&*place.to_string()];
            let asked = ask(&client, Method::GET, &path, &[], None).await;
            assert_eq!(asked.ok(), expected, "{place}");
            // What was sent has arrived all the same.
            let sent = put(&client, &path, &serde_json::json!({})).await;
            assert_eq!(sent.unwrap(), expected.unwrap_or_default(), "{place}");
        }
    }

    #[test]
    fn a_wait_without_sense_is_cut_short() {
        let asked = |wait| Failed { status: Some(429), code: None, wait }.refused().downcast::<RetryAfter>().unwrap().0;
        let second = Duration::from_secs(1);
        assert_eq!([Some(second), None].map(asked), [second, UNTOLD_WAIT]);
        assert_eq!(asked(Some(Duration::from_millis(u64::MAX))), LONGEST_WAIT);
    }
}
