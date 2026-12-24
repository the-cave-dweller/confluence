//! What Beeper has beside its homeserver, used as the official `bbctl` tool
//! does (github.com/beeper/bridge-manager): the login with an e-mail code, and
//! the list of the account's bridges.
//!
//! The e-mail code is exchanged for a JWT, which the homeserver accepts through
//! its `org.matrix.login.jwt` flow.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use matrix_sdk::reqwest;
use serde_json::{Value, json};
use confluence_core::backend::LoginContext;
use confluence_core::model::BridgeState;
use confluence_core::network;

use crate::backend::{Session, lock};
use crate::provision::logins;
use crate::{raw, say};

pub const HOMESERVER: &str = "https://matrix.beeper.com";
/// Server name in the user ids of its accounts.
pub const SERVER: &str = "beeper.com";
pub const LOGIN_TYPE: &str = "org.matrix.login.jwt";

const API: &str = "https://api.beeper.com";
/// Fixed value published in bbctl; it identifies no user.
const API_AUTH: &str = "BEEPER-PRIVATE-API-PLEASE-DONT-USE";
/// The API is only known to accept the application types of official clients.
const APP_TYPE: &str = "bbctl";
/// Time between two looks at the bridges of an account. The tests do not wait
/// that long.
const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 10 * 60 * 1000 });
/// The server itself, which is listed as a bridge in some places.
const NOT_A_BRIDGE: &str = "hungryserv";
/// Bridges that report no login of their own: they work when they run.
const WITHOUT_LOGINS: [&str; 2] = ["androidsms", "imessage"];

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

/// What Beeper said, as the cause of a sentence that can be translated.
fn refusal(message: String) -> anyhow::Error {
    anyhow!(message).context(say::NOT_SIGNED_IN)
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
            .context(say::NO_BEEPER)?;
        let status = response.status().as_u16();
        let text = response.text().await.context(say::BEEPER_UNREADABLE)?;
        Ok(read_reply(path, status, &text))
    }

    async fn post_ok(&self, path: &str, body: &Value) -> Result<Value> {
        match self.post(path, body).await? {
            Reply::Ok(value) => Ok(value),
            Reply::WrongCode => bail!(say::WRONG_CODE),
            Reply::Failed(message) => Err(refusal(message)),
        }
    }
}

/// Runs the e-mail code exchange and returns the JWT for the homeserver.
pub async fn login_token(ctx: &LoginContext, email: &str) -> Result<String> {
    let email = email.trim();
    if !email.contains('@') {
        bail!(say::ENTER_EMAIL);
    }
    let http =
        reqwest::Client::builder().timeout(Duration::from_secs(30)).user_agent(crate::auth::USER_AGENT).build()?;
    let api = Api { http };

    ctx.working(say::CONTACTING_BEEPER);
    let start = api.post_ok("/user/login", &json!({})).await?;
    let request = start.get("request").and_then(Value::as_str).context(say::NO_LOGIN_REQUEST)?.to_string();
    api.post_ok("/user/login/email", &email_body(&request, email)).await?;

    let mut prompt = say::ENTER_CODE;
    loop {
        let code = ctx.ask(prompt).await?;
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        ctx.working(say::CHECKING_CODE);
        match api.post("/user/login/response", &code_body(&request, code)).await? {
            Reply::Ok(value) => {
                return value.get("token").and_then(Value::as_str).map(str::to_string).context(say::NO_LOGIN_TOKEN);
            }
            Reply::WrongCode => prompt = say::CODE_NOT_VALID,
            Reply::Failed(message) => return Err(refusal(message)),
        }
    }
}

/// Address of the list of bridges. The tests have it on the server of the
/// account.
fn whoami(session: &Session) -> String {
    let api = if cfg!(test) { session.client.homeserver().to_string() } else { API.to_string() };
    format!("{}/whoami", api.trim_end_matches('/'))
}

/// The bridges of an answer of `whoami` and how many of them could not be read,
/// or nothing when it does not look like an answer. The rest of it has a token
/// and personal data.
fn bridges(answer: &Value) -> Option<(Vec<BridgeState>, usize)> {
    let (mut found, mut unread) = (Vec::new(), 0);
    for (name, bridge) in answer.pointer("/user/bridges")?.as_object()? {
        if name == NOT_A_BRIDGE {
            continue;
        }
        // Of the program: written differently from the ones of the logins.
        let state = bridge.pointer("/bridgeState/stateEvent").and_then(Value::as_str).filter(|state| !state.is_empty());
        let logins: Option<Vec<&Value>> = match &bridge["remoteState"] {
            Value::Null => Some(Vec::new()),
            logins => logins.as_object().map(|logins| logins.values().collect()),
        };
        // One that was never set up may say nothing. That is no reason to call
        // it disconnected, nor to keep quiet about the others.
        let (Some(state), Some(logins)) = (state, logins) else {
            unread += 1;
            continue;
        };
        if state == "DELETED" {
            continue;
        }
        let kind = bridge.pointer("/bridgeState/bridgeType").and_then(Value::as_str).filter(|kind| !kind.is_empty());
        // A login keeps its last state when the program is not running.
        let logged_in = if logins.is_empty() {
            WITHOUT_LOGINS.contains(&name.as_str())
        } else {
            logins.iter().any(|login| matches!(login["state_event"].as_str(), Some("CONNECTED" | "BACKFILLING")))
        };
        let connected = state == "RUNNING" && logged_in;
        let detail = logins.iter().filter_map(|login| login["message"].as_str()).find(|text| !text.trim().is_empty());
        found.push(BridgeState {
            network: network::normalize(kind.unwrap_or(name)),
            connected,
            detail: detail.filter(|_| !connected).map(str::to_string),
            ..Default::default()
        });
    }
    // In the order of the tabs, whatever the one of the answer.
    found.sort_by_key(|bridge| network::tab_key(&bridge.network));
    Some((found, unread))
}

impl Session {
    pub async fn read_bridges(&self) -> Result<Vec<BridgeState>> {
        let answer = raw::get(&self.client, &whoami(self)).await?;
        let (bridges, unread) = bridges(&answer).context("the answer has another shape")?;
        lock(&self.networks).logins = Some(logins(&answer));
        if unread > 0 && self.first_attempt("unread bridges") {
            log::warn!("[matrix] bridges of {} that could not be read: {unread}", self.account);
        }
        Ok(bridges)
    }

    /// Tells the daemon which networks the account reaches and how they are,
    /// after connecting and from time to time while connected. Without an
    /// answer that can be read there is nothing to show.
    pub async fn bridge_loop(self: Arc<Self>) {
        let mut failed = false;
        loop {
            tokio::select! {
                () = self.bridge_wake.notified() => {}
                () = tokio::time::sleep(LOOK_AGAIN) => {}
            }
            if !self.online.load(Ordering::Relaxed) {
                continue;
            }
            let bridges = self.read_bridges().await;
            // Without an answer the chats stay as the last one left them.
            let changed = bridges.as_ref().map(|bridges| self.note_networks(bridges)).unwrap_or_default();
            let bridges = bridges.unwrap_or_else(|e| {
                if !std::mem::replace(&mut failed, true) {
                    log::warn!("[matrix] the bridges of {} are not known: {e:#}", self.account);
                }
                Vec::new()
            });
            for bridge in &bridges {
                self.note_network(&bridge.network);
            }
            self.host.account_bridges(&self.account, bridges);
            if changed.is_empty() {
                continue;
            }
            for room in self.client.joined_rooms() {
                if self.bridge(&room).await.network.is_some_and(|network| changed.contains(&network)) {
                    self.refresh_chat(&room, 0, None).await;
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Written by hand from the definitions in bbctl, with invented values.
    pub const WHOAMI: &str = include_str!("../tests/data/whoami.json");
    pub const DAMAGED: &str = include_str!("../tests/data/whoami-damaged.json");

    fn read(answer: &str) -> Option<(Vec<BridgeState>, usize)> {
        bridges(&serde_json::from_str(answer).unwrap())
    }

    /// Whether each bridge of a list is connected, and how many were not read.
    fn connected(list: Value) -> (Vec<(String, bool)>, usize) {
        let (found, unread) = bridges(&json!({"user": {"bridges": list}})).unwrap();
        (found.into_iter().map(|bridge| (bridge.network, bridge.connected)).collect(), unread)
    }

    #[test]
    fn whoami_lists_the_bridges() {
        // Not even an invented one belongs in the sources.
        assert!(!WHOAMI.to_lowercase().contains("token"));
        let state = |network: &str, connected, detail: Option<&str>| BridgeState {
            network: network.into(),
            connected,
            detail: detail.map(str::to_string),
            ..Default::default()
        };
        let expected = [
            // One of its two logins works.
            state("whatsapp", true, None),
            state("telegram", false, Some("Sign in to Telegram again")),
            state("discord", true, None),
            // Nobody has signed in there.
            state("signal", false, None),
            // Its program does not answer, so its login is an old one.
            state("slack", false, None),
            state("androidsms", true, None),
            state("carrier-pigeon", false, None),
        ];
        assert_eq!(read(WHOAMI), Some((expected.to_vec(), 0)));
        assert_eq!(read(r#"{"user": {"bridges": {}}}"#), Some((vec![], 0)));
    }

    #[test]
    fn only_a_running_bridge_is_connected() {
        let login = json!({"1": {"state_event": "CONNECTED"}});
        for (state, runs) in [
            ("RUNNING", true),
            ("STARTING", false),
            ("STOPPED", false),
            ("CONFIGURING", false),
            ("UNCONFIGURED", false),
            ("BRIDGE_UNREACHABLE", false),
            ("UNKNOWN", false),
            ("ANOTHER_ONE", false),
        ] {
            let list = json!({
                "whatsapp": {"bridgeState": {"stateEvent": state}, "remoteState": login},
                "androidsms": {"bridgeState": {"stateEvent": state}, "remoteState": null},
            });
            let expected = vec![("whatsapp".to_string(), runs), ("androidsms".to_string(), runs)];
            assert_eq!(connected(list), (expected, 0), "{state}");
        }
    }

    #[test]
    fn an_answer_of_another_shape_says_nothing() {
        for answer in [DAMAGED, "{}", "[]", "null", r#"{"error": "M_FORBIDDEN"}"#, r#"{"user": {"bridges": null}}"#] {
            assert_eq!(read(answer), None, "{answer}");
        }
    }

    #[test]
    fn a_bridge_that_cannot_be_read_hides_no_other() {
        let logins = |logins: Value| json!({"bridgeState": {"stateEvent": "RUNNING"}, "remoteState": logins});
        let good = logins(json!({"1": {"state_event": "CONNECTED"}}));
        let whatsapp = ("whatsapp".to_string(), true);
        for broken in [
            json!(null),
            json!("RUNNING"),
            json!({"remoteState": {}}),
            json!({"bridgeState": null, "remoteState": {}}),
            json!({"bridgeState": {"stateEvent": ""}, "remoteState": {"1": {"state_event": "CONNECTED"}}}),
            json!({"bridgeState": {"state_event": "RUNNING"}, "remoteState": {}}),
            logins(json!(["CONNECTED"])),
        ] {
            let list = json!({"signal": broken, "whatsapp": good});
            assert_eq!(connected(list), (vec![whatsapp.clone()], 1), "{broken}");
        }

        // A login without a state was never finished. It hides no other either.
        let list = json!({
            "signal": logins(json!({"1": {"stateEvent": "CONNECTED"}, "2": null})),
            "telegram": logins(json!({"1": {}, "2": {"state_event": "CONNECTED"}})),
            "whatsapp": good,
        });
        let expected = vec![whatsapp, ("telegram".to_string(), true), ("signal".to_string(), false)];
        assert_eq!(connected(list), (expected, 0));
    }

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
