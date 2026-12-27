//! Desktop notifications over `org.freedesktop.Notifications`.
//!
//! One notification per chat, replaced as messages arrive and withdrawn when
//! the chat is read. The `im.received` and `call.incoming` categories let the
//! shell pick its own sound and vibration.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use futures_util::StreamExt;
use confluence_core::backend::Host;
use confluence_core::ipc::{Event, Reply, Request};
use confluence_core::model::{CallAction, CallInfo, Settings};
use confluence_core::{APP_ID, APP_NAME};
use tokio::sync::mpsc;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy};

use crate::hub::Hub;
use crate::rules::{SILENT_WITHOUT_CATEGORY, Source, say};

pub enum Note {
    Message {
        source: Source,
        account: String,
        chat: String,
        title: String,
        body: String,
        icon: Option<String>,
        sound: bool,
        /// It does not wake the screen.
        quiet: bool,
        /// Its chat is locked: nothing is done with it from here.
        locked: bool,
    },
    /// The chat was read or silenced, or what it said is gone: withdraw its
    /// notification.
    Clear { account: String, chat: String },
    /// The settings changed: withdraw what they do not let notify any more.
    Recheck { settings: Box<Settings> },
    IncomingCall { call: Box<CallInfo> },
    ClearCall { call: String },
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Target {
    Chat(String, String),
    Call { account: String, call: String },
}

/// A notification as it is handed to the desktop.
struct Notice {
    title: String,
    body: String,
    icon: String,
    /// What can be done with it: the name of each action and its label.
    actions: Vec<(&'static str, &'static str)>,
    hints: HashMap<&'static str, Value<'static>>,
    timeout: i32,
}

/// What is needed of the desktop. The tests have one of their own: nothing they
/// do is seen, or heard.
#[async_trait]
trait Desktop: Send + Sync {
    /// Shows a notification in the place of another one, unless `replaces` is
    /// zero, and returns its number.
    async fn show(&self, replaces: u32, notice: Notice) -> Result<u32>;
    async fn close(&self, id: u32);
    /// Has the installed application come to the front, on a chat if there is
    /// one. No, when there is no such application.
    async fn activate(&self, chat: Option<(&str, &str)>) -> bool;
    /// Runs the application's program.
    fn run(&self, args: &[&str]);
}

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

const MARK_READ: &str = "mark-read";
pub const MARK_AS_READ: &str = "Mark as read";
/// The texts the service shows by itself, and each in Spanish.
pub const OWN_WORDS: [(&str, &str); 3] =
    [(MARK_AS_READ, "Marcar como leído"), (say::NEW_MESSAGE, "Mensaje nuevo"), (say::INVITATION, "Invitación")];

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

    let mut board = Board::new(hub, Bus { conn: conn.clone(), proxy }, markup, own_words(MARK_AS_READ));
    loop {
        tokio::select! {
            note = notes.recv() => {
                let Some(note) = note else { break };
                board.take(note).await;
            }
            signal = next_signal(&mut actions) => {
                let Some(msg) = signal else { actions = None; continue };
                let Ok((id, action)) = msg.body().deserialize::<(u32, String)>() else { continue };
                board.clicked(id, &action).await;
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

/// One of `OWN_WORDS` in the language of the session.
pub fn own_words(text: &'static str) -> &'static str {
    in_language(text, |name| std::env::var(name).ok())
}

/// The same, given the environment of the session.
fn in_language(text: &'static str, variable: impl Fn(&str) -> Option<String>) -> &'static str {
    let names = ["LC_ALL", "LC_MESSAGES", "LANG"];
    let language = names.into_iter().filter_map(variable).find(|value| !value.is_empty()).unwrap_or_default();
    let spanish = OWN_WORDS.iter().find(|(english, _)| *english == text).map(|(_, spanish)| *spanish);
    spanish.filter(|_| language.split(['_', '.', '@']).next() == Some("es")).unwrap_or(text)
}

/// Text as a server that reads markup shows it literally.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The hints of a notification of a message. `quiet`: it does not wake the
/// screen. `bare`: a silent one does not say what it is of either; see
/// `SILENT_WITHOUT_CATEGORY`.
fn message_hints(sound: bool, quiet: bool, bare: bool) -> HashMap<&'static str, Value<'static>> {
    let mut hints = HashMap::from([("desktop-entry", Value::from(APP_ID))]);
    if !sound {
        hints.insert("suppress-sound", Value::from(true));
    }
    if sound || !bare {
        hints.insert("category", Value::from("im.received"));
    }
    if quiet || (bare && !sound) {
        hints.insert("urgency", Value::from(0u8));
    }
    hints
}

/// The notifications that are shown.
struct Board<D> {
    hub: Arc<Hub>,
    desktop: D,
    markup: bool,
    mark_read: &'static str,
    shown: HashMap<Target, (u32, Source)>,
}

impl<D: Desktop> Board<D> {
    fn new(hub: Arc<Hub>, desktop: D, markup: bool, mark_read: &'static str) -> Self {
        Board { hub, desktop, markup, mark_read, shown: HashMap::new() }
    }

    async fn show(&mut self, target: Target, source: Source, notice: Notice) {
        let replaces = self.shown.get(&target).map_or(0, |(id, _)| *id);
        match self.desktop.show(replaces, notice).await {
            Ok(id) => {
                self.shown.insert(target, (id, source));
            }
            Err(e) => log::warn!("[notify] {e}"),
        }
    }

    async fn withdraw(&mut self, which: impl Fn(&Target, &Source) -> bool) {
        let gone = self.shown.iter().filter(|(target, (_, source))| which(target, source));
        let gone: Vec<Target> = gone.map(|(target, _)| target.clone()).collect();
        for target in gone {
            if let Some((id, _)) = self.shown.remove(&target) {
                self.desktop.close(id).await;
            }
        }
    }

    async fn take(&mut self, note: Note) {
        match note {
            Note::Message { source, account, chat, title, body, icon, sound, quiet, locked } => {
                let mut actions = vec![("default", "")];
                if !locked {
                    actions.push((MARK_READ, self.mark_read));
                }
                let notice = Notice {
                    title,
                    body: if self.markup { escape(&body) } else { body },
                    icon: icon.unwrap_or_else(|| APP_ID.to_string()),
                    actions,
                    hints: message_hints(sound, quiet, SILENT_WITHOUT_CATEGORY),
                    timeout: -1,
                };
                self.show(Target::Chat(account, chat), source, notice).await;
            }
            Note::Clear { account, chat } => {
                let read = Target::Chat(account, chat);
                self.withdraw(|target, _| *target == read).await;
            }
            Note::Recheck { settings } => self.withdraw(|_, source| !source.allowed(&settings)).await,
            Note::IncomingCall { call } => {
                let hints = HashMap::from([
                    ("desktop-entry", Value::from(APP_ID)),
                    ("category", Value::from("call.incoming")),
                    ("urgency", Value::from(2u8)),
                    ("resident", Value::from(true)),
                ]);
                let notice = Notice {
                    title: call.peer_name,
                    body: if call.video { "📹" } else { "📞" }.into(),
                    icon: APP_ID.into(),
                    actions: vec![("default", ""), ("accept", "✔"), ("reject", "✖")],
                    hints,
                    timeout: 0,
                };
                let source = Source::Call { account: call.account.clone() };
                self.show(Target::Call { account: call.account, call: call.id }, source, notice).await;
                // A ringing call needs its screen even with the app closed.
                self.open_app(None).await;
            }
            Note::ClearCall { call } => {
                self.withdraw(|target, _| matches!(target, Target::Call { call: c, .. } if *c == call)).await;
            }
        }
    }

    /// The user chose an action of a notification.
    async fn clicked(&mut self, id: u32, action: &str) {
        let chosen = self.shown.iter().find(|(_, (shown, _))| *shown == id);
        let Some(target) = chosen.map(|(target, _)| target.clone()) else { return };
        match target {
            Target::Chat(account, chat) if action == MARK_READ => {
                // It is withdrawn as whenever a chat is read. The network may
                // take its time to hear of it, which the others do not wait for.
                let hub = self.hub.clone();
                tokio::spawn(async move {
                    if let Reply::Error { message } = hub.handle(Request::MarkRead { account, chat }).await {
                        log::warn!("[notify] marking a chat as read: {message}");
                    }
                });
            }
            Target::Chat(account, chat) => {
                self.shown.remove(&Target::Chat(account.clone(), chat.clone()));
                // What is behind a lock is opened there, not from here.
                if !self.hub.active_chat(&account, &chat) {
                    return;
                }
                let locked = self.hub.get_chat(&account, &chat).is_some_and(|chat| chat.locked);
                self.open_app((!locked).then_some((account.as_str(), chat.as_str()))).await;
            }
            Target::Call { account, call } => {
                let request = match action {
                    "accept" => Some(CallAction::Accept { call }),
                    "reject" => Some(CallAction::Reject { call }),
                    _ => None,
                };
                if let Some(action) = request {
                    self.hub.handle(Request::Call { account, action }).await;
                }
                self.open_app(None).await;
            }
        }
    }

    /// Brings the app to the front, starting it if needed. A chat is opened
    /// only for who chose its notification: a call has its own screen, which
    /// comes up over whatever conversation there is.
    async fn open_app(&self, chat: Option<(&str, &str)>) {
        if let Some((account, chat)) = chat {
            self.hub.emit(Event::OpenChat { account: account.to_string(), chat: chat.to_string() });
        }
        if self.desktop.activate(chat).await {
            return;
        }
        match chat {
            Some((account, chat)) => self.desktop.run(&["--chat", account, chat]),
            None => self.desktop.run(&[]),
        }
    }
}

/// The desktop of the session.
struct Bus {
    conn: Connection,
    proxy: Proxy<'static>,
}

#[async_trait]
impl Desktop for Bus {
    async fn show(&self, replaces: u32, notice: Notice) -> Result<u32> {
        let Notice { title, body, icon, actions, hints, timeout } = notice;
        let actions: Vec<&str> = actions.into_iter().flat_map(|(name, label)| [name, label]).collect();
        let reply = self.proxy.call_method("Notify", &(APP_NAME, replaces, icon, title, body, actions, hints, timeout)).await?;
        Ok(reply.body().deserialize::<u32>()?)
    }

    async fn close(&self, id: u32) {
        let _ = self.proxy.call_method("CloseNotification", &(id,)).await;
    }

    async fn activate(&self, chat: Option<(&str, &str)>) -> bool {
        // D-Bus activation starts the installed app inside the session's environment.
        let object = format!("/{}", APP_ID.replace('.', "/"));
        let platform: HashMap<&str, Value> = HashMap::new();
        let interface = Some("org.freedesktop.Application");
        let answer = match chat {
            Some(chat) => {
                let body = ("open-chat", vec![Value::from(chat)], platform);
                self.conn.call_method(Some(APP_ID), object.as_str(), interface, "ActivateAction", &body).await
            }
            None => self.conn.call_method(Some(APP_ID), object.as_str(), interface, "Activate", &(platform,)).await,
        };
        answer.is_ok()
    }

    fn run(&self, args: &[&str]) {
        // Not installed as a D-Bus service (development tree): run the binary.
        let binary = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("confluence")))
            .filter(|p| p.exists())
            .unwrap_or_else(|| "confluence".into());
        if let Err(e) = std::process::Command::new(&binary).args(args).spawn() {
            log::warn!("[notify] cannot start {}: {e}", binary.display());
        }
    }
}

// Each test runs on a runtime of one thread, and the lock it holds
// throughout keeps the tests apart, not the tasks of one.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::sync::Mutex;

    use confluence_core::backend::Host;
    use confluence_core::model::{CallState, Chat, Content, Message, Protocol};
    use serde_json::json;

    use super::*;
    use crate::hub::lock;
    use crate::hub::tests::{Fake, fresh, hub_and_notes, link, set, told, until};
    use crate::stickers::tests::{ENV, Folder};

    /// A desktop that writes down what it is asked for.
    #[derive(Default)]
    struct Paper {
        asked: Mutex<Vec<String>>,
        next: Mutex<u32>,
        /// The application is not installed.
        bare: bool,
    }

    impl Paper {
        fn note(&self, what: String) {
            lock(&self.asked).push(what);
        }
    }

    #[async_trait]
    impl Desktop for Arc<Paper> {
        async fn show(&self, replaces: u32, notice: Notice) -> Result<u32> {
            let id = if replaces == 0 {
                *lock(&self.next) += 1;
                *lock(&self.next)
            } else {
                replaces
            };
            let actions: Vec<&str> = notice.actions.iter().map(|(name, _)| *name).collect();
            let silent = if notice.hints.contains_key("suppress-sound") { " silent" } else { "" };
            self.note(format!("show {id} {}: {} [{}]{silent}", notice.title, notice.body, actions.join(" ")));
            Ok(id)
        }

        async fn close(&self, id: u32) {
            self.note(format!("close {id}"));
        }

        async fn activate(&self, chat: Option<(&str, &str)>) -> bool {
            self.note(format!("activate {chat:?}"));
            !self.bare
        }

        fn run(&self, args: &[&str]) {
            self.note(format!("run {args:?}"));
        }
    }

    /// A hub whose notifications go to paper.
    struct Rig {
        hub: Arc<Hub>,
        notes: mpsc::UnboundedReceiver<Note>,
        board: Board<Arc<Paper>>,
        paper: Arc<Paper>,
        _dir: Folder,
    }

    impl Rig {
        fn new(name: &str, bare: bool) -> Self {
            let (hub, notes, _dir) = hub_and_notes(name);
            let paper = Arc::new(Paper { bare, ..Paper::default() });
            let board = Board::new(hub.clone(), paper.clone(), true, MARK_AS_READ);
            for id in ["demo-1", "demo-2"] {
                link(&hub, id, Protocol::Demo, Some(Arc::new(Fake::default())));
                hub.upsert_chat(Chat { account: id.into(), id: "c".into(), name: format!("Ana of {id}"), ..Default::default() });
            }
            Rig { hub, notes, board, paper, _dir }
        }

        fn arrives(&self, account: &str, id: &str) {
            let content = Content::Text { body: id.into() };
            self.hub.upsert_message(Message { account: account.into(), ..fresh(id, content) }, true);
        }

        fn rings(&self, id: &str, state: CallState) {
            let (account, chat, peer_name) = ("demo-1".into(), "c".into(), "Ana".into());
            self.hub.call(CallInfo { id: id.into(), account, chat, peer_name, state, ..Default::default() });
        }

        /// What the desktop is asked for by all that was told so far.
        async fn seen(&mut self) -> Vec<String> {
            while let Ok(note) = self.notes.try_recv() {
                self.board.take(note).await;
            }
            std::mem::take(&mut *lock(&self.paper.asked))
        }
    }

    #[tokio::test]
    async fn what_a_switch_silences_is_withdrawn() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("board-switches", false);
        rig.arrives("demo-1", "m1");
        rig.arrives("demo-2", "m1");
        assert_eq!(
            rig.seen().await,
            ["show 1 Ana of demo-1: m1 [default mark-read]", "show 2 Ana of demo-2: m1 [default mark-read]"]
        );
        // The next one of a chat takes the place of the last.
        set(&rig.hub, json!({"notifications": {"sound": false, "preview": false}})).await.unwrap();
        rig.arrives("demo-1", "m2");
        let line = own_words(say::NEW_MESSAGE);
        assert_eq!(rig.seen().await, [format!("show 1 Ana of demo-1: {line} [default mark-read] silent")]);

        set(&rig.hub, json!({"notifications": {"accounts": {"demo-2": false}}})).await.unwrap();
        rig.arrives("demo-2", "m2");
        assert_eq!(rig.seen().await, ["close 2"]);
        rig.rings("call", CallState::Ringing);
        assert_eq!(rig.seen().await, ["show 3 Ana: 📞 [default accept reject]", "activate None"]);
        set(&rig.hub, json!({"notifications": {"enabled": false}})).await.unwrap();
        assert_eq!(rig.seen().await, ["close 1"]);
        set(&rig.hub, json!({"notifications": {"calls": false}})).await.unwrap();
        assert_eq!(rig.seen().await, ["close 3"]);
        // On again, only what is new notifies.
        set(&rig.hub, json!({"notifications": null})).await.unwrap();
        assert!(rig.seen().await.is_empty());
        rig.arrives("demo-1", "m3");
        assert_eq!(rig.seen().await.len(), 1);
        // A muted chat, and a paused account.
        let mute = Request::SetChatMuted { account: "demo-1".into(), chat: "c".into(), until: Some(0), everyone: false };
        rig.hub.handle(mute).await;
        rig.arrives("demo-1", "m4");
        assert_eq!(rig.seen().await, ["close 4"]);
        rig.arrives("demo-2", "m3");
        set(&rig.hub, json!({"accounts": {"connect": {"demo-2": false}}})).await.unwrap();
        assert_eq!(rig.seen().await, ["show 5 Ana of demo-2: m3 [default mark-read]", "close 5"]);
    }

    #[tokio::test]
    async fn a_message_is_marked_as_read_from_its_notification() {
        let _guard = lock(&ENV);
        let mut rig = Rig::new("board-read", false);
        let mut events = rig.hub.subscribe();
        let unread = |rig: &Rig| rig.hub.get_chat("demo-1", "c").unwrap().unread;
        for (n, receipts) in [(1, true), (2, false)] {
            set(&rig.hub, json!({"privacy": {"read_receipts": receipts}})).await.unwrap();
            let chat = rig.hub.get_chat("demo-1", "c").unwrap();
            rig.hub.upsert_chat(Chat { unread: 1, ..chat });
            rig.arrives("demo-1", &format!("m{n}"));
            assert_eq!(rig.seen().await.len(), 1);
            rig.board.clicked(n, MARK_READ).await;
            until("the chat to be read", || unread(&rig) == 0).await;
            // The application stays where it is.
            assert_eq!(rig.seen().await, [format!("close {n}")]);
        }
        assert!(told(&mut events, |e| matches!(e, Event::OpenChat { .. }).then_some(())).is_empty());
        // One that is gone, or of another program.
        rig.board.clicked(2, "default").await;
        rig.board.clicked(99, "default").await;
        assert!(rig.seen().await.is_empty());
    }

    #[tokio::test]
    async fn only_a_message_opens_its_chat() {
        let _guard = lock(&ENV);
        for bare in [false, true] {
            let mut rig = Rig::new("board-open", bare);
            let mut events = rig.hub.subscribe();
            let mut opened = || {
                told(&mut events, |e| match e {
                    Event::OpenChat { account, chat } => Some(format!("{account}/{chat}")),
                    _ => None,
                })
            };
            let and_runs = |activated: &str, args: &str| {
                let run = bare.then(|| format!("run {args}"));
                std::iter::once(format!("activate {activated}")).chain(run).collect::<Vec<_>>()
            };
            rig.rings("one", CallState::Ringing);
            assert_eq!(rig.seen().await[1..], and_runs("None", "[]"));
            rig.board.clicked(1, "accept").await;
            assert_eq!(rig.seen().await, and_runs("None", "[]"));
            rig.board.clicked(1, "default").await;
            assert_eq!(rig.seen().await, and_runs("None", "[]"));
            rig.rings("one", CallState::Active);
            assert_eq!(rig.seen().await, ["close 1"]);
            // Another one while it lasts, and one that does not ring here.
            rig.rings("two", CallState::Ringing);
            rig.rings("one", CallState::Ended { reason: "hangup".into() });
            rig.rings("two", CallState::Ended { reason: "missed".into() });
            assert!(rig.seen().await.is_empty());
            set(&rig.hub, json!({"notifications": {"calls": false}})).await.unwrap();
            rig.rings("three", CallState::Ringing);
            assert!(rig.seen().await.is_empty() && opened().is_empty());

            rig.arrives("demo-1", "m1");
            assert_eq!(rig.seen().await.len(), 1);
            rig.board.clicked(2, "default").await;
            assert_eq!(rig.seen().await, and_runs(r#"Some(("demo-1", "c"))"#, r#"["--chat", "demo-1", "c"]"#));
            assert_eq!(opened(), ["demo-1/c"]);
        }
    }

    #[test]
    fn the_action_speaks_the_language_of_the_session() {
        let spanish_of = |text: &str| OWN_WORDS.iter().find(|(english, _)| *english == text).unwrap().1;
        let label = |variables: &[(&str, &str)]| {
            in_language(MARK_AS_READ, |name| variables.iter().find(|(known, _)| *known == name).map(|(_, value)| value.to_string()))
        };
        assert_eq!(label(&[]), MARK_AS_READ);
        for spanish in ["es_MX.UTF-8", "es", "es_ES@euro", "es.UTF-8"] {
            assert_eq!(label(&[("LANG", spanish)]), spanish_of(MARK_AS_READ), "{spanish}");
        }
        for other in ["C", "en_US.UTF-8", "est", ""] {
            assert_eq!(label(&[("LANG", other)]), MARK_AS_READ, "{other}");
        }
        assert_eq!(label(&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "es_MX.UTF-8")]), spanish_of(MARK_AS_READ));
        assert_eq!(label(&[("LANG", "es_MX.UTF-8"), ("LC_MESSAGES", "de_DE.UTF-8"), ("LC_ALL", "")]), MARK_AS_READ);
    }

    #[test]
    fn a_silent_notification_says_so() {
        let names = |sound, bare| {
            let mut names: Vec<_> = message_hints(sound, false, bare).into_keys().collect();
            names.sort();
            names
        };
        for bare in [false, true] {
            assert_eq!(names(true, bare), ["category", "desktop-entry"]);
        }
        assert_eq!(names(false, false), ["category", "desktop-entry", "suppress-sound"]);
        assert_eq!(names(false, true), ["desktop-entry", "suppress-sound", "urgency"]);
        assert_eq!(message_hints(false, false, true)["urgency"], Value::from(0u8));
        assert_eq!(message_hints(false, false, false)["suppress-sound"], Value::from(true));
        // One that was sent so does not wake the screen.
        let quiet = message_hints(false, true, false);
        assert_eq!((&quiet["urgency"], quiet.contains_key("category")), (&Value::from(0u8), true));
    }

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
