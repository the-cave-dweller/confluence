//! Desktop notifications over `org.freedesktop.Notifications`.
//!
//! One notification per chat, replaced as messages arrive and withdrawn when
//! the chat is read. The `im.received` and `call.incoming` categories let the
//! shell pick its own sound and vibration.

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::StreamExt;
use confluence_core::ipc::{Event, Request};
use confluence_core::model::{CallAction, CallInfo};
use confluence_core::{APP_ID, APP_NAME};
use tokio::sync::mpsc;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy};

use crate::hub::Hub;

pub enum Note {
    Message { account: String, chat: String, title: String, body: String, icon: Option<String> },
    /// The chat was read: withdraw its notification.
    Clear { account: String, chat: String },
    IncomingCall { call: Box<CallInfo> },
    ClearCall { call: String },
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Target {
    Chat(String, String),
    Call { account: String, chat: String, call: String },
}

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

pub async fn run(hub: Arc<Hub>, mut notes: mpsc::UnboundedReceiver<Note>) {
    let conn = match Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            log::warn!("[notify] no session bus, notifications are off: {e}");
            // Keep draining so senders never pile up.
            while notes.recv().await.is_some() {}
            return;
        }
    };
    let proxy = match Proxy::new(&conn, DEST, PATH, DEST).await {
        Ok(p) => p,
        Err(e) => {
            log::warn!("[notify] notification service unavailable: {e}");
            while notes.recv().await.is_some() {}
            return;
        }
    };
    // A server that reads the body as markup would take a "<" in a message
    // for the start of a tag, and a tag someone sent for one of ours. When it
    // does not say, the text is escaped as well: the harmless way to be wrong.
    let markup = match proxy.call_method("GetCapabilities", &()).await.and_then(|r| r.body().deserialize::<Vec<String>>()) {
        Ok(capabilities) => capabilities.iter().any(|c| c == "body-markup"),
        Err(e) => {
            log::warn!("[notify] cannot ask what the notification service supports: {e}");
            true
        }
    };
    let mut actions = match proxy.receive_signal("ActionInvoked").await {
        Ok(s) => Some(s),
        Err(e) => {
            log::warn!("[notify] cannot listen for notification clicks: {e}");
            None
        }
    };

    let mut shown: HashMap<Target, u32> = HashMap::new();
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { break };
                match note {
                    Note::Message { account, chat, title, body, icon } => {
                        let target = Target::Chat(account, chat);
                        let replaces = shown.get(&target).copied().unwrap_or(0);
                        let mut hints: HashMap<&str, Value> = HashMap::new();
                        hints.insert("desktop-entry", Value::from(APP_ID));
                        hints.insert("category", Value::from("im.received"));
                        let icon = icon.unwrap_or_else(|| APP_ID.to_string());
                        let body = if markup { escape(&body) } else { body };
                        match send(&proxy, replaces, &icon, &title, &body, &["default", ""], hints, -1).await {
                            Ok(id) => { shown.insert(target, id); }
                            Err(e) => log::warn!("[notify] {e}"),
                        }
                    }
                    Note::Clear { account, chat } => {
                        if let Some(id) = shown.remove(&Target::Chat(account, chat)) {
                            let _ = proxy.call_method("CloseNotification", &(id,)).await;
                        }
                    }
                    Note::IncomingCall { call } => {
                        let target = Target::Call { account: call.account.clone(), chat: call.chat.clone(), call: call.id.clone() };
                        let mut hints: HashMap<&str, Value> = HashMap::new();
                        hints.insert("desktop-entry", Value::from(APP_ID));
                        hints.insert("category", Value::from("call.incoming"));
                        hints.insert("urgency", Value::from(2u8));
                        hints.insert("resident", Value::from(true));
                        let body = if call.video { "📹" } else { "📞" };
                        let actions = ["default", "", "accept", "✔", "reject", "✖"];
                        match send(&proxy, 0, APP_ID, &call.peer_name, body, &actions, hints, 0).await {
                            Ok(id) => { shown.insert(target, id); }
                            Err(e) => log::warn!("[notify] {e}"),
                        }
                        // A ringing call needs its screen even with the app closed.
                        open_app(&conn, &hub, &call.account, &call.chat).await;
                    }
                    Note::ClearCall { call } => {
                        let key = shown.keys().find(|t| matches!(t, Target::Call { call: c, .. } if *c == call)).cloned();
                        if let Some(id) = key.and_then(|k| shown.remove(&k)) {
                            let _ = proxy.call_method("CloseNotification", &(id,)).await;
                        }
                    }
                }
            }
            signal = next_signal(&mut actions) => {
                let Some(msg) = signal else { actions = None; continue };
                let Ok((id, action)) = msg.body().deserialize::<(u32, String)>() else { continue };
                let Some(target) = shown.iter().find(|(_, v)| **v == id).map(|(k, _)| k.clone()) else { continue };
                match target {
                    Target::Chat(account, chat) => {
                        shown.remove(&Target::Chat(account.clone(), chat.clone()));
                        open_app(&conn, &hub, &account, &chat).await;
                    }
                    Target::Call { account, chat, call } => {
                        let request = match action.as_str() {
                            "accept" => Some(CallAction::Accept { call }),
                            "reject" => Some(CallAction::Reject { call }),
                            _ => None,
                        };
                        if let Some(action) = request {
                            hub.handle(Request::Call { account: account.clone(), action }).await;
                        }
                        open_app(&conn, &hub, &account, &chat).await;
                    }
                }
            }
        }
    }
}

async fn next_signal(stream: &mut Option<zbus::proxy::SignalStream<'static>>) -> Option<zbus::Message> {
    match stream {
        Some(s) => s.next().await,
        None => std::future::pending().await,
    }
}

/// Text as a server that reads markup shows it literally.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[allow(clippy::too_many_arguments)]
async fn send(
    proxy: &Proxy<'_>,
    replaces: u32,
    icon: &str,
    title: &str,
    body: &str,
    actions: &[&str],
    hints: HashMap<&str, Value<'_>>,
    timeout: i32,
) -> zbus::Result<u32> {
    let reply = proxy
        .call_method("Notify", &(APP_NAME, replaces, icon, title, body, actions, hints, timeout))
        .await?;
    reply.body().deserialize::<u32>()
}

/// Brings the app to the front on a chat, starting it if needed.
async fn open_app(conn: &Connection, hub: &Hub, account: &str, chat: &str) {
    hub.emit(Event::OpenChat { account: account.to_string(), chat: chat.to_string() });

    // D-Bus activation starts the installed app inside the session's environment.
    let object = format!("/{}", APP_ID.replace('.', "/"));
    let parameter = vec![Value::from((account, chat))];
    let platform: HashMap<&str, Value> = HashMap::new();
    let activated = conn
        .call_method(
            Some(APP_ID),
            object.as_str(),
            Some("org.freedesktop.Application"),
            "ActivateAction",
            &("open-chat", parameter, platform),
        )
        .await;
    if activated.is_ok() {
        return;
    }
    // Not installed as a D-Bus service (development tree): run the binary.
    let binary = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("confluence")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "confluence".into());
    if let Err(e) = std::process::Command::new(&binary).args(["--chat", account, chat]).spawn() {
        log::warn!("[notify] cannot start {}: {e}", binary.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_text_is_not_read_as_markup() {
        assert_eq!(escape("I <3 you & yours"), "I &lt;3 you &amp; yours");
        assert_eq!(
            escape("<a href=\"https://example.org\">Open photo</a>"),
            "&lt;a href=\"https://example.org\"&gt;Open photo&lt;/a&gt;"
        );
        // Already escaped text is shown as it was written.
        assert_eq!(escape("&lt;"), "&amp;lt;");
        assert_eq!(escape("plain 🙂"), "plain 🙂");
    }
}
