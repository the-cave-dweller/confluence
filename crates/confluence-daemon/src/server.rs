//! The control socket: newline-delimited JSON frames, see `confluence_core::ipc`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use confluence_core::ipc::{Frame, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

use crate::hub::Hub;

/// Clients connected right now; the focused chat is forgotten when it drops to zero.
static CLIENTS: AtomicUsize = AtomicUsize::new(0);

/// Binds the socket, refusing to start next to a running daemon.
pub async fn bind(path: &Path) -> Result<UnixListener> {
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

pub async fn serve(hub: Arc<Hub>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let hub = hub.clone();
                tokio::spawn(async move {
                    CLIENTS.fetch_add(1, Ordering::Relaxed);
                    if let Err(e) = client(hub.clone(), stream).await {
                        log::debug!("[server] client ended: {e:#}");
                    }
                    if CLIENTS.fetch_sub(1, Ordering::Relaxed) == 1 {
                        hub.set_focus(None);
                    }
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
/// sends to a chat, which chat it shows, what the user typed for a login.
/// The daemon answers all of them without waiting for a network.
fn in_order(request: &Request) -> bool {
    matches!(
        request,
        Request::SendText { .. }
            | Request::SendMedia { .. }
            | Request::SendSticker { .. }
            | Request::Focus { .. }
            | Request::LoginInput { .. }
    )
}

/// The id of a request, read from a frame that is not understood as a whole.
fn request_id(line: &str) -> Option<u64> {
    let frame: serde_json::Value = serde_json::from_str(line).ok()?;
    frame.get("id")?.as_u64()
}

async fn client(hub: Arc<Hub>, stream: UnixStream) -> Result<()> {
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
                        let body = hub.handle(body).await;
                        let _ = reply_tx.send(Frame::Res { id, body });
                    }
                    Ok(Frame::Req { id, body }) => {
                        let quit = matches!(body, Request::Quit);
                        let hub = hub.clone();
                        let tx = reply_tx.clone();
                        // Slow requests (history, media) must not hold up the others.
                        let task = tokio::spawn(async move {
                            let body = hub.handle(body).await;
                            let _ = tx.send(Frame::Res { id, body });
                        });
                        if quit {
                            let _ = task.await;
                        }
                    }
                    Ok(_) => log::debug!("[server] ignoring a frame only the daemon sends"),
                    Err(e) => {
                        log::warn!("[server] bad frame: {e}");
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
            Some(frame) = reply_rx.recv() => frame,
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
    use super::*;
    use crate::hub::lock;
    use crate::stickers::tests::{ENV, scratch};
    use crate::store::Store;

    #[test]
    fn the_id_of_a_request_is_read_from_a_frame_not_understood() {
        assert_eq!(request_id(r#"{"t":"req","id":7,"body":{"method":"from_a_newer_client"}}"#), Some(7));
        assert_eq!(request_id(r#"{"t":"req","body":{"method":"hello"}}"#), None);
        assert_eq!(request_id("not a frame"), None);
    }

    #[tokio::test]
    async fn an_unknown_request_is_answered_under_its_id() {
        let _guard = lock(&ENV);
        scratch("server");
        let (notes, _) = mpsc::unbounded_channel();
        let hub = Hub::new(Store::in_memory(), notes);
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
}
