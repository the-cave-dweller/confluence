//! Connection to the daemon. It starts the daemon when it is not running and
//! reconnects by itself; everything here runs on the GTK main thread except
//! the thread that reads the socket.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use gtk::glib;
use confluence_core::ipc::{Event, Frame, PROTOCOL_VERSION, Reply, Request};
use confluence_core::paths;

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
    on_event: RefCell<Option<EventHandler>>,
    on_link: RefCell<Option<LinkHandler>>,
}

#[derive(Clone)]
pub struct Client(Rc<Inner>);

impl Client {
    pub fn new() -> Self {
        Client(Rc::new(Inner {
            writer: RefCell::new(None),
            pending: RefCell::new(HashMap::new()),
            next: Cell::new(1),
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

    /// Connects and keeps connected for the life of the app.
    pub fn start(&self) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let mut spawned = false;
            loop {
                let stream = match UnixStream::connect(paths::socket_path()) {
                    Ok(s) => s,
                    Err(_) => {
                        if !spawned {
                            spawn_daemon();
                            spawned = true;
                        }
                        glib::timeout_future(Duration::from_millis(300)).await;
                        continue;
                    }
                };
                this.run(stream).await;
                // The daemon went away; a new one may need starting.
                spawned = false;
                glib::timeout_future(Duration::from_secs(1)).await;
            }
        });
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
        // Dropping the senders fails the requests still waiting.
        self.0.pending.borrow_mut().clear();
        self.link(false);
    }

    fn link(&self, up: bool) {
        if let Some(f) = self.0.on_link.borrow().as_ref() {
            f(up);
        }
    }

    /// Sends a request and waits for its reply. A `Reply::Error` becomes `Err`.
    pub async fn request(&self, body: Request) -> Result<Reply> {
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
mod tests {
    use super::*;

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

    #[test]
    fn the_protocol_of_the_daemon_is_checked() {
        let same = Reply::Hello { version: PROTOCOL_VERSION, daemon: "0.1.0".into(), features: Vec::new() };
        assert!(version_problem(&same).is_none());
        let other = Reply::Hello { version: PROTOCOL_VERSION + 1, daemon: "0.2.0".into(), features: Vec::new() };
        assert!(version_problem(&other).is_some_and(|p| p.contains("0.2.0")));
        assert!(version_problem(&Reply::Ok).is_some());
    }
}
