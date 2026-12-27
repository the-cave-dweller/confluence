//! Connection to the daemon. It starts the daemon when it is not running and
//! reconnects by itself; everything here runs on the GTK main thread except
//! the thread that reads the socket.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use gtk::{gio, glib};
use confluence_core::ipc::{Event, Frame, PROTOCOL_VERSION, Reply, Request, feature};
use confluence_core::paths;

use crate::explain::{explain, may_pass};
use crate::toasts::{Repeatable, Toast};

/// Names of `ipc::feature` whose replies and events this program reads. The
/// daemon is told at every connection, and sends the others in a form that
/// is understood without them.
const UNDERSTANDS: &[&str] = &[
    feature::TRANSFERS,
    feature::SETTINGS,
    feature::STORAGE,
    feature::PLAYED,
    feature::RESEND,
    feature::EDIT,
    feature::FORWARD,
    feature::SEARCH,
    feature::RECORDING,
    feature::REPLACES,
    feature::SWITCHES,
    feature::MUTE,
    feature::CHATS,
    feature::CONTACTS,
    feature::IDENTITY,
    feature::DETAILS,
    feature::LINK_PREVIEWS,
    feature::PACKS,
    feature::WHATSAPP_MODE,
    feature::PACK_ALIASES,
];

/// Where the package puts the programs. Only from there is the systemd unit
/// the one that goes with this program.
const INSTALLED: &str = "/usr/bin";
const UNIT: &str = "confluenced.service";
/// How long the unit has to bring the daemon up.
const UNIT_LIMIT: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// What is wrong with the daemon's answer to `Request::Hello`, if anything.
/// The daemon outlives the window, so after an update the one running can
/// be of another version: what it and this program say to each other is
/// then not all understood.
pub fn version_problem(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Hello { version, .. } if *version == PROTOCOL_VERSION => None,
        Reply::Hello { version, daemon, .. } => {
            Some(format!("the daemon ({daemon}) speaks protocol {version} and this program protocol {PROTOCOL_VERSION}"))
        }
        _ => Some("the daemon did not say which protocol it speaks".into()),
    }
}

/// What to do about the daemon that answered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Standing {
    /// It goes with this program, or does well enough.
    Fits,
    /// It is of another version, and nothing keeps it from being replaced.
    Replace,
    /// It lacks what this program needs and stays as it is: the user is
    /// told.
    Unfit,
}

/// Judges a daemon. `complete` is whether it has all this program counts on,
/// `same` whether it is of this very version; `calls` are those under way,
/// `None` when it did not say.
fn judge(complete: bool, same: bool, calls: Option<usize>, may_replace: bool) -> Standing {
    if complete && same {
        Standing::Fits
    } else if may_replace && calls == Some(0) {
        Standing::Replace
    } else if complete {
        Standing::Fits
    } else {
        Standing::Unfit
    }
}

/// Whether the daemon that systemd was asked for may still come up. `state`
/// is the `ActiveState` of its unit, `None` when systemd does not answer. The
/// unit can end at once and well: the user may have chosen not to have the
/// service start with the session.
fn still_starting(state: Option<&str>, waited: Duration) -> bool {
    waited < UNIT_LIMIT && matches!(state, Some("active" | "activating" | "reloading"))
}

/// What to make of a line from the daemon that is not a frame known here.
/// A reply this program cannot read, from a newer daemon, still names the
/// request it answers: that request ends with an error instead of waiting
/// for an answer that already came.
fn unreadable(line: &str, error: &str) -> Option<Frame> {
    let frame: serde_json::Value = serde_json::from_str(line).ok()?;
    if frame.get("t")?.as_str()? != "res" {
        return None;
    }
    let id = frame.get("id")?.as_u64()?;
    let message = format!("the background service gave an answer that is not understood: {error}");
    Some(Frame::Res { id, body: Reply::Error { message } })
}

type EventHandler = Box<dyn Fn(Event)>;
type LinkHandler = Box<dyn Fn(bool)>;

struct Inner {
    writer: RefCell<Option<UnixStream>>,
    pending: RefCell<HashMap<u64, async_channel::Sender<Reply>>>,
    next: Cell<u64>,
    /// What the connected daemon says it can do; nothing until it answered.
    features: RefCell<Option<Vec<String>>>,
    /// Set once a daemon of another version was asked to quit. Another one
    /// would be no better.
    replaced: Cell<bool>,
    /// Whether one was started since the last connection, or the last time
    /// the user asked for it. Another at every look would only be in the way.
    started: Cell<bool>,
    /// The daemon that is there is neither replaced nor started. For tests.
    keep: bool,
    on_event: RefCell<Option<EventHandler>>,
    on_link: RefCell<Option<LinkHandler>>,
}

#[derive(Clone)]
pub struct Client(Rc<Inner>);

impl Client {
    pub fn new() -> Self {
        Client::keeping(std::env::var_os("CONFLUENCE_KEEP_SERVICE").is_some_and(|v| v == "1"))
    }

    fn keeping(keep: bool) -> Self {
        Client(Rc::new(Inner {
            writer: RefCell::new(None),
            pending: RefCell::new(HashMap::new()),
            next: Cell::new(1),
            features: RefCell::new(None),
            replaced: Cell::new(false),
            started: Cell::new(false),
            keep,
            on_event: RefCell::new(None),
            on_link: RefCell::new(None),
        }))
    }

    /// Sets who receives the daemon's events.
    pub fn on_event(&self, f: impl Fn(Event) + 'static) {
        *self.0.on_event.borrow_mut() = Some(Box::new(f));
    }

    /// Sets who hears about the connection coming up (`true`) and going down.
    pub fn on_link(&self, f: impl Fn(bool) + 'static) {
        *self.0.on_link.borrow_mut() = Some(Box::new(f));
    }

    /// What to say to a daemon first.
    pub fn hello() -> Request {
        Request::Hello { understands: UNDERSTANDS.iter().map(|name| name.to_string()).collect() }
    }

    /// Whether the connected daemon has something, by its name in
    /// `ipc::feature`. What it lacks is not asked of it, nor shown.
    pub fn has(&self, feature: &str) -> bool {
        self.0.features.borrow().iter().flatten().any(|f| f == feature)
    }

    /// All that the connected daemon has. Nothing while there is none, or it
    /// did not answer yet.
    pub fn features(&self) -> Option<Vec<String>> {
        self.0.features.borrow().clone()
    }

    /// What to do about the daemon that answered `hello`, with `calls` under
    /// way.
    pub fn standing(&self, hello: &Reply, calls: Option<usize>) -> Standing {
        let complete = version_problem(hello).is_none() && self.has(feature::TRANSFERS);
        let same = matches!(hello, Reply::Hello { daemon, .. } if daemon == env!("CARGO_PKG_VERSION"));
        judge(complete, same, calls, !self.0.keep && !self.0.replaced.get())
    }

    /// Asks the daemon to end. The connection goes down with it, and the one
    /// installed is then started like any daemon that is not there.
    pub fn replace_daemon(&self) {
        log::info!("[client] the daemon is of another version: replacing it");
        self.0.replaced.set(true);
        self.send(Request::Quit);
    }

    /// Connects and keeps connected for the life of the app.
    pub fn start(&self) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let mut stream = UnixStream::connect(paths::socket_path()).ok();
                if stream.is_none() && !this.0.keep && !this.0.started.replace(true) {
                    stream = start_daemon().await;
                }
                let Some(stream) = stream else {
                    glib::timeout_future(Duration::from_millis(300)).await;
                    continue;
                };
                this.run(stream).await;
                // The daemon went away; a new one may need starting.
                this.0.started.set(false);
                glib::timeout_future(Duration::from_secs(1)).await;
            }
        });
    }

    /// Whether the daemon still hears what is asked of it. What is told of a
    /// lost connection comes a moment later.
    pub fn is_up(&self) -> bool {
        self.0.writer.borrow().is_some()
    }

    /// Has a daemon that does not come up started once more.
    pub fn try_again(&self) {
        log::info!("[client] looking for the daemon once more");
        self.0.started.set(false);
    }

    async fn run(&self, stream: UnixStream) {
        let Ok(reader) = stream.try_clone() else { return };
        let (tx, rx) = async_channel::unbounded::<Frame>();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let frame = match serde_json::from_str::<Frame>(&line) {
                    Ok(frame) => Some(frame),
                    Err(e) => {
                        log::warn!("[client] bad frame from the daemon: {e}");
                        unreadable(&line, &e.to_string())
                    }
                };
                if let Some(frame) = frame
                    && tx.send_blocking(frame).is_err()
                {
                    break;
                }
            }
        });
        *self.0.writer.borrow_mut() = Some(stream);
        self.link(true);

        while let Ok(frame) = rx.recv().await {
            match frame {
                Frame::Res { id, body } => {
                    self.learn(&body);
                    let waiter = self.0.pending.borrow_mut().remove(&id);
                    if let Some(tx) = waiter {
                        let _ = tx.try_send(body);
                    } else if id == 0 && matches!(body, Reply::Error { .. }) {
                        // The daemon could not read a request, not even its
                        // id. One of the requests waiting will get no other
                        // answer and there is no telling which: all of them
                        // end with the error.
                        log::warn!("[client] the daemon could not read a request");
                        for (_, tx) in self.0.pending.borrow_mut().drain() {
                            let _ = tx.try_send(body.clone());
                        }
                    }
                }
                Frame::Ev { body } => {
                    if let Some(f) = self.0.on_event.borrow().as_ref() {
                        f(body);
                    }
                }
                Frame::Req { .. } => {}
            }
        }

        *self.0.writer.borrow_mut() = None;
        self.0.features.take();
        // Dropping the senders fails the requests still waiting.
        self.0.pending.borrow_mut().clear();
        self.link(false);
    }

    /// Remembers what the daemon can do, from its answer to `hello`.
    fn learn(&self, reply: &Reply) {
        if let Reply::Hello { features, .. } = reply {
            *self.0.features.borrow_mut() = Some(features.clone());
        }
    }

    fn link(&self, up: bool) {
        if let Some(f) = self.0.on_link.borrow().as_ref() {
            f(up);
        }
    }

    /// Sends a request and waits for its reply. A `Reply::Error` becomes `Err`.
    pub async fn request(&self, body: Request) -> Result<Reply> {
        if log::log_enabled!(log::Level::Debug) {
            // Its name and nothing it says.
            let method = serde_json::to_value(&body).ok().and_then(|v| Some(v.get("method")?.as_str()?.to_string()));
            log::debug!("[client] asks for {}", method.unwrap_or_default());
        }
        let id = self.0.next.get();
        self.0.next.set(id + 1);
        let (tx, rx) = async_channel::bounded(1);
        {
            let mut writer = self.0.writer.borrow_mut();
            let Some(stream) = writer.as_mut() else { bail!("not connected to the background service") };
            let mut line = serde_json::to_vec(&Frame::Req { id, body })?;
            line.push(b'\n');
            if let Err(e) = stream.write_all(&line) {
                *writer = None;
                bail!("background service: {e}");
            }
        }
        self.0.pending.borrow_mut().insert(id, tx);
        match rx.recv().await {
            Ok(Reply::Error { message }) => Err(anyhow!(message)),
            Ok(reply) => Ok(reply),
            Err(_) => Err(anyhow!("the background service went away")),
        }
    }

    /// Asks for something that shows by itself once it is done. When it is not,
    /// `toast` says so in the words of `action`, and with `again` it offers one
    /// more try where that can end in another way.
    pub fn ask(&self, body: Request, action: &'static str, toast: &Toast, again: Option<&Repeatable>) {
        let (this, toast, again) = (self.clone(), toast.clone(), again.cloned());
        glib::spawn_future_local(async move {
            let Err(e) = this.request(body.clone()).await else { return };
            let said = explain(&e, action);
            match again.filter(|_| may_pass(&e)) {
                Some(offers) => {
                    let (toast, again) = (toast.clone(), offers.clone());
                    offers(said, Box::new(move || this.ask(body.clone(), action, &toast, Some(&again))));
                }
                None => toast(said),
            }
        });
    }

    /// Sends a request whose reply does not matter; failures are logged.
    pub fn send(&self, body: Request) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = this.request(body).await {
                log::warn!("[client] request failed: {e:#}");
            }
        });
    }
}

/// Has a daemon started. Returns the connection to it when it is already up.
async fn start_daemon() -> Option<UnixStream> {
    let installed = std::env::current_exe().is_ok_and(|exe| exe.parent() == Some(Path::new(INSTALLED)));
    if installed && let Some(stream) = start_unit().await {
        return Some(stream);
    }
    spawn_daemon();
    None
}

/// Starts the systemd unit, which looks after the daemon better than this
/// program can, and waits for the daemon to answer. `None` when it does not:
/// there may be no systemd here, or the unit has nothing to do.
async fn start_unit() -> Option<UnixStream> {
    let asked = Instant::now();
    glib::future_with_timeout(UNIT_LIMIT, systemctl(&["start", UNIT])).await.ok()??;
    loop {
        if let Ok(stream) = UnixStream::connect(paths::socket_path()) {
            log::info!("[client] systemd started {UNIT}");
            return Some(stream);
        }
        let state = glib::future_with_timeout(UNIT_LIMIT, systemctl(&["show", "--property=ActiveState", "--value", UNIT]));
        let state = state.await.ok().flatten();
        if !still_starting(state.as_deref(), asked.elapsed()) {
            log::info!("[client] {UNIT} did not bring the daemon up ({})", state.as_deref().unwrap_or("no answer"));
            return None;
        }
        glib::timeout_future(LOOK_AGAIN).await;
    }
}

/// Asks systemd something about the user's units. `None` when it is not
/// there or refuses.
async fn systemctl(args: &[&str]) -> Option<String> {
    let mut argv = vec![std::ffi::OsStr::new("systemctl"), "--user".as_ref()];
    argv.extend(args.iter().map(std::ffi::OsStr::new));
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let process = gio::Subprocess::newv(&argv, flags).ok()?;
    let (out, _) = process.communicate_utf8_future(None).await.ok()?;
    process.is_successful().then(|| out.unwrap_or_default().trim().to_string())
}

/// Starts the daemon detached, so it outlives the window.
fn spawn_daemon() {
    let binary = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("confluenced")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| "confluenced".into());
    let mut cmd = std::process::Command::new(&binary);
    cmd.stdin(std::process::Stdio::null()).process_group(0);
    match cmd.spawn() {
        Ok(_) => log::info!("[client] started {}", binary.display()),
        Err(e) => log::error!("[client] cannot start {}: {e}", binary.display()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::future::Future;

    use super::*;

    /// The daemon's end of a connection, worked by the test.
    pub struct Peer {
        stream: UnixStream,
        requests: async_channel::Receiver<(u64, Request)>,
    }

    impl Peer {
        /// A client, and the daemon with these features it is connected to.
        pub async fn meet(features: &[&str]) -> (Client, Peer) {
            let (near, far) = UnixStream::pair().unwrap();
            let (tx, requests) = async_channel::unbounded();
            let reader = BufReader::new(far.try_clone().unwrap());
            std::thread::spawn(move || {
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(Frame::Req { id, body }) = serde_json::from_str(&line)
                        && tx.send_blocking((id, body)).is_err()
                    {
                        break;
                    }
                }
            });
            let client = Client::keeping(true);
            let (up, linked) = async_channel::unbounded();
            client.on_link(move |is_up| up.try_send(is_up).unwrap_or_default());
            let this = client.clone();
            glib::spawn_future_local(async move { this.run(near).await });
            assert!(linked.recv().await.unwrap());
            client.learn(&hello(PROTOCOL_VERSION, "0.0.1", features));
            (client, Peer { stream: far, requests })
        }

        /// The next request, which has to come soon.
        pub async fn asked(&self) -> (u64, Request) {
            let next = glib::future_with_timeout(Duration::from_secs(10), self.requests.recv());
            next.await.expect("nothing was asked for").unwrap()
        }

        /// Whether nothing is asked for in a while.
        pub async fn hears_nothing(&self) -> bool {
            glib::future_with_timeout(Duration::from_millis(400), self.requests.recv()).await.is_err()
        }

        fn say(&self, frame: Frame) {
            let mut line = serde_json::to_vec(&frame).unwrap();
            line.push(b'\n');
            (&self.stream).write_all(&line).unwrap();
        }

        pub fn answer(&self, id: u64, body: Reply) {
            self.say(Frame::Res { id, body });
        }

        pub fn tell(&self, body: Event) {
            self.say(Frame::Ev { body });
        }
    }

    /// Runs a test on a main loop of its own.
    pub fn on_a_loop(test: impl Future<Output = ()>) {
        let context = glib::MainContext::new();
        context.with_thread_default(|| context.block_on(test)).unwrap();
    }

    #[test]
    fn a_reply_that_cannot_be_read_still_ends_its_request() {
        // A kind of reply a newer daemon may send.
        let line = r#"{"t":"res","id":7,"body":{"reply":"something_new","value":1}}"#;
        let error = serde_json::from_str::<Frame>(line).unwrap_err().to_string();
        match unreadable(line, &error) {
            Some(Frame::Res { id: 7, body: Reply::Error { message } }) => assert!(message.contains("not understood")),
            other => panic!("unexpected {other:?}"),
        }
        // An event of a kind not known here is nobody's answer.
        assert!(unreadable(r#"{"t":"ev","body":{"event":"something_new"}}"#, "x").is_none());
        // Neither is something that is not a frame at all.
        assert!(unreadable("not json", "x").is_none());
        assert!(unreadable(r#"{"t":"res","body":{}}"#, "x").is_none());
    }

    fn hello(version: u32, daemon: &str, features: &[&str]) -> Reply {
        Reply::Hello { version, daemon: daemon.into(), features: features.iter().map(|f| f.to_string()).collect() }
    }

    #[test]
    fn a_daemon_of_another_version_is_replaced_once() {
        const OWN: &str = env!("CARGO_PKG_VERSION");
        let client = Client::keeping(false);
        let standing = |reply: &Reply, calls| {
            client.learn(reply);
            client.standing(reply, calls)
        };
        let good = hello(PROTOCOL_VERSION, OWN, &[feature::TRANSFERS]);
        assert_eq!(standing(&good, Some(0)), Standing::Fits);
        // Of this version by its number, but without what came since.
        let old = hello(PROTOCOL_VERSION, OWN, &[]);
        assert_eq!(standing(&old, Some(0)), Standing::Replace);
        // Never during a call, nor without knowing whether there is one.
        assert_eq!(standing(&old, Some(1)), Standing::Unfit);
        assert_eq!(standing(&old, None), Standing::Unfit);
        // Another version that has all that is needed: worth replacing, not
        // worth a word when it cannot be.
        let near = hello(PROTOCOL_VERSION, "0.0.1", &[feature::TRANSFERS]);
        assert_eq!(standing(&near, Some(0)), Standing::Replace);
        assert_eq!(standing(&near, Some(1)), Standing::Fits);
        let foreign = hello(PROTOCOL_VERSION + 1, OWN, &[feature::TRANSFERS]);
        assert_eq!(standing(&foreign, Some(0)), Standing::Replace);

        // The next one is no better: nothing more is tried.
        client.0.replaced.set(true);
        assert_eq!(standing(&old, Some(0)), Standing::Unfit);
        assert_eq!(standing(&foreign, Some(0)), Standing::Unfit);
        assert_eq!(standing(&near, Some(0)), Standing::Fits);
        assert_eq!(standing(&good, Some(0)), Standing::Fits);
    }

    #[test]
    fn a_daemon_to_be_kept_is_not_replaced() {
        let client = Client::keeping(true);
        assert_eq!(client.standing(&hello(PROTOCOL_VERSION, "0.0.1", &[]), Some(0)), Standing::Unfit);
    }

    #[test]
    fn what_a_daemon_can_do_is_known_once_it_answered() {
        let client = Client::keeping(false);
        assert!(!client.has(feature::TRANSFERS));
        client.learn(&hello(PROTOCOL_VERSION, "0.2.0", &[feature::TRANSFERS, "something_new"]));
        assert!(client.has(feature::TRANSFERS) && !client.has(feature::SETTINGS));
        // Other answers say nothing about it.
        client.learn(&Reply::Ok);
        assert!(client.has(feature::TRANSFERS));
    }

    #[test]
    fn the_unit_is_waited_for_only_while_it_runs() {
        let soon = Duration::from_millis(300);
        assert!(still_starting(Some("active"), soon));
        assert!(still_starting(Some("activating"), soon));
        // It ended, well or not, or there is no systemd.
        assert!(!still_starting(Some("inactive"), soon));
        assert!(!still_starting(Some("failed"), soon));
        assert!(!still_starting(None, soon));
        assert!(!still_starting(Some("active"), UNIT_LIMIT));
    }

    #[test]
    fn the_protocol_of_the_daemon_is_checked() {
        let same = Reply::Hello { version: PROTOCOL_VERSION, daemon: "0.1.0".into(), features: Vec::new() };
        assert!(version_problem(&same).is_none());
        let other = Reply::Hello { version: PROTOCOL_VERSION + 1, daemon: "0.2.0".into(), features: Vec::new() };
        assert!(version_problem(&other).is_some_and(|p| p.contains("0.2.0")));
        assert!(version_problem(&Reply::Ok).is_some());
    }
}
