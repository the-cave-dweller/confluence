//! Beeper's e-mail code login, following the sequence of the official
//! `bbctl` tool (github.com/beeper/bridge-manager).
//!
//! The e-mail code is exchanged for a JWT, which the homeserver accepts through
//! its `org.matrix.login.jwt` flow.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::reqwest;
use serde_json::{Value, json};
use confluence_core::backend::LoginContext;

pub const HOMESERVER: &str = "https://matrix.beeper.com";
pub const LOGIN_TYPE: &str = "org.matrix.login.jwt";

const API: &str = "https://api.beeper.com";
/// Fixed value published in bbctl; it identifies no user.
const API_AUTH: &str = "BEEPER-PRIVATE-API-PLEASE-DONT-USE";
/// The API is only known to accept the application types of official clients.
const APP_TYPE: &str = "bbctl";

fn email_body(request: &str, email: &str) -> Value {
    json!({
        "request": request,
        "email": email,
        "appType": APP_TYPE,
        "onlyExistingAccounts": true,
    })
}

fn code_body(request: &str, code: &str) -> Value {
    json!({
        "request": request,
        "response": code,
        "appType": APP_TYPE,
        "onlyExistingAccounts": true,
    })
}

#[derive(Debug, PartialEq)]
enum Reply {
    Ok(Value),
    /// The code was wrong and the user may try again.
    WrongCode,
    Failed(String),
}

fn read_reply(path: &str, status: u16, body: &str) -> Reply {
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Reply::Ok(json);
    }
    let retries = json.get("retries").and_then(Value::as_f64).unwrap_or(0.0);
    if status == 403 && retries > 0.0 && path == "/user/login/response" {
        return Reply::WrongCode;
    }
    Reply::Failed(match json.get("error").and_then(Value::as_str) {
        Some(error) => format!("Beeper: {error} (HTTP {status})"),
        None => format!("Beeper answered with HTTP {status}"),
    })
}

struct Api {
    http: reqwest::Client,
}

impl Api {
    async fn post(&self, path: &str, body: &Value) -> Result<Reply> {
        let response = self
            .http
            .post(format!("{API}{path}"))
            .header("Authorization", format!("Bearer {API_AUTH}"))
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .context("could not reach Beeper")?;
        let status = response.status().as_u16();
        let text = response.text().await.context("could not read Beeper's answer")?;
        Ok(read_reply(path, status, &text))
    }

    async fn post_ok(&self, path: &str, body: &Value) -> Result<Value> {
        match self.post(path, body).await? {
            Reply::Ok(value) => Ok(value),
            Reply::WrongCode => bail!("wrong code"),
            Reply::Failed(message) => Err(anyhow!(message)),
        }
    }
}

/// Runs the e-mail code exchange and returns the JWT for the homeserver.
pub async fn login_token(ctx: &LoginContext, email: &str) -> Result<String> {
    let email = email.trim();
    if !email.contains('@') {
        bail!("enter the e-mail address of the Beeper account");
    }
    let http =
        reqwest::Client::builder().timeout(Duration::from_secs(30)).user_agent(crate::auth::USER_AGENT).build()?;
    let api = Api { http };

    ctx.working("Contacting Beeper…");
    let start = api.post_ok("/user/login", &json!({})).await?;
    let request =
        start.get("request").and_then(Value::as_str).context("Beeper did not return a login request")?.to_string();
    api.post_ok("/user/login/email", &email_body(&request, email)).await?;

    let mut prompt = "Enter the code Beeper sent to your e-mail";
    loop {
        let code = ctx.ask(prompt).await?;
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        ctx.working("Checking the code…");
        match api.post("/user/login/response", &code_body(&request, code)).await? {
            Reply::Ok(value) => {
                return value
                    .get("token")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .context("Beeper did not return a login token");
            }
            Reply::WrongCode => prompt = "That code is not valid. Enter the code Beeper sent to your e-mail",
            Reply::Failed(message) => bail!(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_match_the_official_tool() {
        assert_eq!(
            email_body("r1", "someone@example.org"),
            json!({"request": "r1", "email": "someone@example.org", "appType": "bbctl", "onlyExistingAccounts": true})
        );
        assert_eq!(
            code_body("r1", "123456"),
            json!({"request": "r1", "response": "123456", "appType": "bbctl", "onlyExistingAccounts": true})
        );
    }

    #[test]
    fn replies() {
        let path = "/user/login/response";
        assert_eq!(read_reply(path, 200, r#"{"token":"t"}"#), Reply::Ok(json!({"token": "t"})));
        assert_eq!(read_reply(path, 403, r#"{"retries":2,"error":"no"}"#), Reply::WrongCode);
        assert_eq!(
            read_reply(path, 403, r#"{"retries":0,"error":"no"}"#),
            Reply::Failed("Beeper: no (HTTP 403)".into())
        );
        assert_eq!(read_reply("/user/login", 502, "<html>"), Reply::Failed("Beeper answered with HTTP 502".into()));
    }
}
