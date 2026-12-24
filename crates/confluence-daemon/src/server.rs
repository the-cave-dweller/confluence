//! The control socket: newline-delimited JSON frames, see `confluence_core::ipc`.

use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use confluence_core::ipc::{Frame, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

use crate::hub::Hub;
use crate::transfers::BROKE_OFF;

/// A client, for as long as it is connected.
struct Present(Arc<Hub>);

impl Present {
    /// None when the service is about to end.
    fn new(hub: Arc<Hub>) -> Option<Self> {
        let let_in = hub.presence.came();
        let_in.then(|| Present(hub))
    }
}

impl Drop for Present {
    fn drop(&mut self) {
        if self.0.presence.left() {
            // Nobody shows a chat any more.
            self.0.set_focus(None);
        }
    }
}

/// Binds the socket, refusing to start next to a running daemon.
pub async fn bind(path: &Path) -> Result<UnixListener> {
    // Two daemons that start together must not take each other's socket for
    // one left behind: from the look to the binding, each has its turn.
    let turn = path.with_extension("lock");
    let _turn = tokio::task::spawn_blocking(move || {
        let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(&turn)?;
        file.lock()?;
        std::io::Result::Ok(file)
    })
    .await?
    .context("waiting for another daemon to start")?;
    if path.exists() {
        if UnixStream::connect(path).await.is_ok() {
            bail!("another daemon is already running on {}", path.display());
        }
        // Left behind by a daemon that was killed.
        std::fs::remove_file(path).with_context(|| format!("removing stale {}", path.display()))?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Answers whoever connects until the service is about to end. What is asked
/// for after that would be lost with it.
///
/// Returns the listener, to be kept until the accounts are disconnected: as
/// long as it lives no other daemon starts beside this one, and who connects
/// waits. When it goes they find their connection closed, and start one.
pub async fn serve(hub: Arc<Hub>, listener: UnixListener) -> UnixListener {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = hub.presence.closed() => return listener,
        };
        match accepted {
            Ok((stream, _)) => {
                let Some(present) = Present::new(hub.clone()) else { return listener };
                let hub = hub.clone();
                tokio::spawn(async move {
                    if let Err(e) = client(hub, stream).await {
                        log::debug!("[server] client ended: {e:#}");
                    }
                    drop(present);
                });
            }
            Err(e) => {
                log::error!("[server] accept: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }
    }
}

/// Requests that take effect in the order the client made them: what it
/// sends to a chat, which chat it shows, what the user typed for a login,
/// which switch was turned.
/// The daemon answers all of them without waiting for a network.
fn in_order(request: &Request) -> bool {
    matches!(
        request,
        Request::SendText { .. }
            | Request::SendMedia { .. }
            | Request::SendSticker { .. }
            | Request::Resend { .. }
            | Request::RetrySend { .. }
            | Request::Focus { .. }
            | Request::LoginInput { .. }
            | Request::SetSettings { .. }
            | Request::SetStickerSync { .. }
            | Request::UndoStickerSync
            | Request::NetworkHint { .. }
            | Request::SetChatKeepMedia { .. }
            | Request::SetDraft { .. }
    )
}

/// The id of a request, read from a frame that is not understood as a whole.
fn request_id(line: &str) -> Option<u64> {
    let frame: serde_json::Value = serde_json::from_str(line).ok()?;
    frame.get("id")?.as_u64()
}

/// What the log says about such a frame. The error itself stays out of it: it
/// quotes the value that did not fit, which may be a password.
fn about_bad_frame(line: &str, error: &serde_json::Error) -> String {
    let frame = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
    // A name is letters and underscores; anything else is not repeated.
    let method = frame["body"]["method"].as_str().filter(|m| m.len() <= 40 && m.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
    format!(
        "id {}, method {}: {:?} error at line {} column {}",
        frame["id"].as_u64().unwrap_or(0),
        method.unwrap_or("unknown"),
        error.classify(),
        error.line(),
        error.column()
    )
}

/// An answer as it leaves. Requests are answered side by side with the events,
/// so one with the settings, or with the transfers, may have waited while a
/// newer event went out.
fn up_to_date(hub: &Hub, frame: Frame) -> Frame {
    match frame {
        Frame::Res { id, body: Reply::Settings { .. } } => Frame::Res { id, body: hub.settings_reply() },
        Frame::Res { id, body: Reply::Transfers { .. } } => Frame::Res { id, body: hub.transfers_reply() },
        frame => frame,
    }
}

/// Does what a request asks and answers it, also when the work ends without
/// an answer: the client waits for one, for as long as it takes.
async fn answer(hub: Arc<Hub>, id: u64, body: Request) -> Frame {
    let body = tokio::spawn(async move { hub.handle(body).await }).await.unwrap_or_else(|e| {
        log::error!("[server] request {id} ended without an answer: {e}");
        Reply::Error { message: BROKE_OFF.into() }
    });
    Frame::Res { id, body }
}

pub(crate) async fn client(hub: Arc<Hub>, stream: UnixStream) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let mut events = hub.subscribe();
    // Replies of requests running in parallel funnel through here.
    let (reply_tx, mut reply_rx) = mpsc::unbounded_channel::<Frame>();

    loop {
        let frame = tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Frame>(&line) {
                    Ok(Frame::Req { id, body }) if in_order(&body) => {
                        // Answered before the next frame is read: these wait
                        // for nothing, and their order is the client's.
                        let _ = reply_tx.send(answer(hub.clone(), id, body).await);
                    }
                    Ok(Frame::Req { id, body }) => {
                        let quit = matches!(body, Request::Quit);
                        let hub = hub.clone();
                        let tx = reply_tx.clone();
                        // Slow requests (history, media) must not hold up the others.
                        let task = tokio::spawn(async move {
                            let _ = tx.send(answer(hub, id, body).await);
                        });
                        if quit {
                            let _ = task.await;
                        }
                    }
                    Ok(_) => log::debug!("[server] ignoring a frame only the daemon sends"),
                    Err(e) => {
                        log::warn!("[server] bad frame: {}", about_bad_frame(&line, &e));
                        // A request this daemon does not know, from a newer
                        // client, still has an id: whoever waits for the
                        // answer gets the error. Without one there is
                        // nothing to match it to.
                        let id = request_id(&line).unwrap_or(0);
                        let _ = reply_tx.send(Frame::Res { id, body: Reply::Error { message: format!("bad frame: {e}") } });
                    }
                }
                continue;
            }
            Some(frame) = reply_rx.recv() => up_to_date(&hub, frame),
            event = events.recv() => match event {
                Ok(body) => Frame::Ev { body },
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    // The client reloads its lists when it reconnects.
                    bail!("client fell {n} events behind");
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        };
        let mut line = serde_json::to_vec(&frame)?;
        line.push(b'\n');
        write.write_all(&line).await?;
    }
}

// The test with a runtime has one thread, and the lock it holds throughout
// keeps it apart from other tests, not from its own tasks.
#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use std::time::Duration;

    use confluence_core::model::{Protocol, Transfer, TransferState};

    use super::*;
    use crate::hub::lock;
    use crate::hub::tests::{Fake, hub, link};
    use crate::stickers::tests::{ENV, folder};

    #[test]
    fn the_id_of_a_request_is_read_from_a_frame_not_understood() {
        assert_eq!(request_id(r#"{"t":"req","id":7,"body":{"method":"from_a_newer_client"}}"#), Some(7));
        assert_eq!(request_id(r#"{"t":"req","body":{"method":"hello"}}"#), None);
        assert_eq!(request_id("not a frame"), None);
    }

    #[test]
    fn the_log_does_not_repeat_what_a_bad_frame_holds() {
        let about = |line: &str| about_bad_frame(line, &serde_json::from_str::<Frame>(line).unwrap_err());
        for (line, method) in [
            (r#"{"t":"req","id":7,"body":{"method":"login_input","flow":"hunter-two","text":"x"}}"#, "login_input"),
            (r#"{"t":"req","id":7,"body":{"method":"unlock","code":482913}}"#, "unlock"),
            (r#"{"t":"req","id":7,"body":{"method":"482913 hunter-two"}}"#, "unknown"),
            (r#"{"t":"req","id":7,"body":{"method":["hunter-two"]}}"#, "unknown"),
        ] {
            let said = about(line);
            assert!(said.starts_with(&format!("id 7, method {method}: Data error")), "{said}");
            assert!(!said.contains("hunter") && !said.contains("482913"), "{said}");
        }
        assert_eq!(about("hunter-two"), "id 0, method unknown: Syntax error at line 1 column 1");
    }

    #[tokio::test]
    async fn transfers_leave_as_they_are_when_they_leave() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("late-transfers");
        // One that ended while the answer waited for its turn.
        let ended = Transfer {
            account: "demo-1".into(),
            chat: "ana".into(),
            message: "m1".into(),
            upload: false,
            state: TransferState::Running,
            done: 0,
            total: None,
            error: None,
        };
        let left = up_to_date(&hub, Frame::Res { id: 7, body: Reply::Transfers { transfers: vec![ended] } });
        assert!(matches!(left, Frame::Res { id: 7, body: Reply::Transfers { transfers } } if transfers.is_empty()));
    }

    #[tokio::test]
    async fn settings_leave_as_they_are_when_they_leave() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("late");
        let waiting = hub.handle(Request::GetSettings).await;
        // Changed for everybody while that answer waits for its turn.
        let changes = serde_json::json!({"playback": {"speed": 150}});
        assert!(matches!(hub.handle(Request::SetSettings { changes }).await, Reply::Settings { .. }));
        let left = up_to_date(&hub, Frame::Res { id: 7, body: waiting });
        assert!(matches!(left, Frame::Res { id: 7, body: Reply::Settings { settings, .. } } if settings.playback.speed == 150));
        // Any other frame is left alone.
        assert!(matches!(up_to_date(&hub, Frame::Res { id: 8, body: Reply::Ok }), Frame::Res { id: 8, body: Reply::Ok }));
    }

    #[tokio::test]
    async fn an_unknown_request_is_answered_under_its_id() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("server");
        let (ours, theirs) = UnixStream::pair().unwrap();
        tokio::spawn(client(hub, theirs));
        let (read, mut write) = ours.into_split();
        let mut lines = BufReader::new(read).lines();

        let frames = concat!(
            r#"{"t":"req","id":7,"body":{"method":"from_a_newer_client","x":1}}"#,
            "\n",
            r#"{"t":"req","id":8,"body":{"method":"focus","chat":null}}"#,
            "\n",
        );
        write.write_all(frames.as_bytes()).await.unwrap();
        let mut next = async || serde_json::from_str::<Frame>(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert!(matches!(next().await, Frame::Res { id: 7, body: Reply::Error { .. } }));
        assert!(matches!(next().await, Frame::Res { id: 8, body: Reply::Ok }));
    }

    #[tokio::test]
    async fn a_request_that_breaks_is_answered_too() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("breaks");
        link(&hub, "demo-1", Protocol::Demo, Some(Arc::new(Fake::that_breaks())));
        let (ours, theirs) = UnixStream::pair().unwrap();
        tokio::spawn(client(hub, theirs));
        let (read, mut write) = ours.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut ask = async |frame: &str| {
            write.write_all(format!("{frame}\n").as_bytes()).await.unwrap();
            serde_json::from_str::<Frame>(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };

        let reply = ask(r#"{"t":"req","id":7,"body":{"method":"load_older","account":"demo-1","chat":"ana"}}"#).await;
        let Frame::Res { id: 7, body: Reply::Error { message } } = reply else { panic!("{reply:?}") };
        assert_eq!(message, "The request ended without an answer");
        // The connection goes on.
        assert!(matches!(ask(r#"{"t":"req","id":8,"body":{"method":"focus","chat":null}}"#).await, Frame::Res { id: 8, body: Reply::Ok }));
    }

    #[tokio::test]
    async fn who_comes_while_the_service_ends_is_not_answered() {
        let _guard = lock(&ENV);
        let (hub, dir) = hub("ending");
        let path = dir.join("daemon.sock");
        let serving = tokio::spawn(serve(hub.clone(), bind(&path).await.unwrap()));
        let ask = async |line: &str| {
            let mut stream = UnixStream::connect(&path).await.unwrap();
            stream.write_all(line.as_bytes()).await.unwrap();
            BufReader::new(stream).lines()
        };
        let focus = "{\"t\":\"req\",\"id\":7,\"body\":{\"method\":\"focus\",\"chat\":[\"demo-1\",\"ana\"]}}\n";
        assert!(ask(focus).await.next_line().await.unwrap().is_some());

        hub.presence.close();
        let listener = tokio::time::timeout(Duration::from_secs(5), serving).await.unwrap().unwrap();
        // It connects and waits, and no other daemon takes the place.
        let mut late = ask(focus).await;
        assert!(tokio::time::timeout(Duration::from_millis(100), late.next_line()).await.is_err());
        assert!(bind(&path).await.unwrap_err().to_string().contains("already running"));
        // It finds out when this one is gone, and then another can start.
        std::fs::remove_file(&path).unwrap();
        drop(listener);
        assert!(!matches!(late.next_line().await, Ok(Some(_))));
        assert!(bind(&path).await.is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_one_of_two_daemons_that_start_together_stays() {
        let dir = folder("bind");
        for round in 0..20 {
            let path = dir.join(format!("{round}.sock"));
            // Left behind by a daemon that was killed.
            drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
            let start = || {
                let path = path.clone();
                tokio::spawn(async move { bind(&path).await })
            };
            let (one, other) = (start(), start());
            let started: Vec<_> = [one.await.unwrap(), other.await.unwrap()].into_iter().collect();
            assert_eq!(started.iter().filter(|s| s.is_ok()).count(), 1, "{started:?}");
            let refused = started.iter().find_map(|s| s.as_ref().err()).unwrap();
            assert!(refused.to_string().contains("already running"), "{refused:#}");
            // The one that stayed is the one clients reach.
            assert!(UnixStream::connect(&path).await.is_ok());
        }
    }
}
