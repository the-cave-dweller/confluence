//! All requests to ARTON come from the same executable. Keep pixels out of
//! the account protocol and let a stalled viewer exert back pressure.
pub(crate) mod packs;

use crate::hub::Hub;
use anyhow::{Context, Result, ensure};
use confluence_core::{model::WhatsappMode, paths};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::Command,
    time::timeout,
};

const SHORT: Duration = Duration::from_secs(12);
const PROMPT: Duration = Duration::from_secs(180);
const OWNER: &str = "confluence";
static VIEW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn executable() -> PathBuf {
    if let Some(file) = std::env::var_os("CONFLUENCE_ARTON") {
        return file.into();
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for local in [".local/bin/arton", ".local/opt/arton/arton/arton"] {
            let file = home.join(local);
            if file.is_file() {
                return file;
            }
        }
    }
    PathBuf::from("/usr/bin/arton")
}

pub(crate) fn command(action: &str) -> Result<Command> {
    // In a demo even a machine with the real runtime installed stays offline.
    let exe = if std::env::var_os("CONFLUENCE_DEMO").is_some() {
        std::env::var_os("CONFLUENCE_DEMO_ARTON").context("Demo has no Android session")?
    } else {
        executable().into_os_string()
    };
    ensure!(
        Path::new(&exe).is_absolute(),
        "Expected an absolute ARTON path"
    );
    let mut cmd = Command::new(exe);
    cmd.args(["integrations", "delegated", action, "com.whatsapp", OWNER])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

async fn control(action: &str) -> Result<Value> {
    control_with(action, &[]).await
}

pub(crate) async fn control_with(action: &str, args: &[&std::ffi::OsStr]) -> Result<Value> {
    let mut child = command(action)?.args(args).spawn().context("Could not start ARTON")?;
    let read = async {
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap().take(8192))
            .read_line(&mut line)
            .await?;
        let result: Value =
            serde_json::from_str(&line).context("No delegation support in ARTON")?;
        ensure!(
            child.wait().await?.success() && result["v"] == 1 && result["ok"] == true,
            "ARTON did not approve this operation"
        );
        Ok(result)
    };
    timeout(
        if matches!(action, "request" | "hide" | "request-chats") {
            PROMPT
        } else {
            SHORT
        },
        read,
    )
    .await?
}

/// Reading and writing messages is a permission of its own in ARTON.
pub async fn allow_chats() -> Result<()> {
    let state = control("status").await?;
    ensure!(state["chats"] == true, "Update ARTON to show the chats of WhatsApp here");
    if state["messages"] != true {
        let answer = control("request-chats").await;
        ensure!(answer.is_ok_and(|a| a["messages"] == true), "Access to the chats of WhatsApp was not granted");
    }
    Ok(())
}

pub async fn active() -> bool {
    control("status")
        .await
        .is_ok_and(|r| r["allowed"] == true && r["provider"] == OWNER)
}

/// Only invoked after a deliberate change in the account chooser. Never
/// re-request access on service startup or upon a lost stream.
pub async fn change(entering: bool) -> Result<()> {
    if entering {
        if !active().await {
            let answer = control("request").await?;
            ensure!(
                answer["allowed"] == true && answer["provider"] == OWNER,
                "Access to WhatsApp was not granted"
            );
        }
    } else if std::env::var_os("CONFLUENCE_DEMO_ARTON").is_some() || executable().is_file() {
        let state = control("status").await?;
        if state["allowed"] == true && state["provider"] == OWNER {
            let reply = control("revoke").await?;
            ensure!(
                reply["allowed"] != true,
                "Could not restore the WhatsApp launcher"
            );
        }
    }
    Ok(())
}

fn sticker(file: &str) -> Result<PathBuf> {
    let path = Path::new(file);
    let root = paths::data_dir().join("stickers");
    ensure!(
        path.parent() == Some(root.as_path())
            && path.extension().is_some_and(|s| s == "webp")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
        "Not a library sticker"
    );
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 16 * 1024 * 1024,
        "Invalid sticker"
    );
    Ok(path.into())
}

fn permitted(action: &str, mode: WhatsappMode) -> bool {
    match action {
        "pair" => mode == WhatsappMode::Bridge,
        "stream" | "layout" | "share" | "stickers" | "status" | "hide" | "show" => {
            mode == WhatsappMode::Arton
        }
        _ => false,
    }
}

async fn handle(hub: Arc<Hub>, socket: &mut UnixStream) -> Result<()> {
    let (reader, mut writer) = socket.split();
    let mut input = BufReader::new(reader);
    let mut line = String::new();
    timeout(SHORT, (&mut input).take(8192).read_line(&mut line)).await??;
    ensure!(line.ends_with('\n'), "Invalid request");
    let request: Value = serde_json::from_str(&line)?;
    let action = request["action"].as_str().unwrap_or("");
    let allowed = || permitted(action, hub.whatsapp_mode());
    ensure!(allowed(), "Inactive route");
    if matches!(action, "status" | "show" | "hide") {
        let state = control(action).await?;
        writer.write_all(format!("{state}\n").as_bytes()).await?;
        return Ok(());
    }
    // Never route two views (including a share sheet) to one Android session.
    let _exclusive = timeout(Duration::from_secs(4), VIEW.lock()).await?;
    ensure!(allowed(), "Inactive route");
    let _held = crate::native::hold(&hub).await;
    let mut cmd = command(action)?;
    if action == "share" {
        cmd.arg(sticker(request["file"].as_str().unwrap_or(""))?);
    }
    // Keep the handoff alive until the Android view is done. Build it off
    // the event loop and re-check the selected route before opening ARTON.
    let _assets = if action == "stickers" {
        let state = control("status").await?;
        ensure!(
            state["stickers"] == true && state["allowed"] == true && state["provider"] == OWNER,
            "ARTON cannot open sticker packs"
        );
        let catalog = hub.clone();
        let selected = request["pack"].clone();
        let assets = match selected["source"].as_str() {
            Some(pack) => hub.next_native_pack(pack).await?,
            None => tokio::task::spawn_blocking(move || packs::prepare(&catalog, selected)).await??,
        };
        ensure!(allowed(), "Inactive route");
        let fd = std::os::fd::AsRawFd::as_raw_fd(input.get_ref().as_ref());
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLRDHUP,
            revents: 0,
        };
        // SAFETY: poll sees one live pollfd and never blocks.
        ensure!(
            unsafe { libc::poll(&mut poll, 1, 0) } == 0,
            "The view was closed"
        );
        cmd.arg(&assets.root).arg(&assets.id);
        Some(assets)
    } else {
        None
    };
    let mut child = cmd.stdin(Stdio::piped()).spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let changed = async {
        while allowed() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    };
    tokio::select! {
        _ = tokio::io::copy(&mut input, &mut stdin) => (),
        _ = tokio::io::copy(&mut stdout, &mut writer) => (),
        _ = changed => (),
        _ = hub.presence.closed() => (),
    }
    drop(stdin);
    drop(stdout);
    if timeout(Duration::from_secs(3), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    if action == "stickers" {
        hub.look_at_native_packs();
    }
    Ok(())
}

pub async fn serve(hub: Arc<Hub>, listener: tokio::net::UnixListener) {
    let limit = Arc::new(tokio::sync::Semaphore::new(6));
    loop {
        let next = tokio::select! {
            result = listener.accept() => result,
            _ = hub.presence.closed() => break,
        };
        let Ok((mut socket, _)) = next else { break };
        let Ok(slot) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let Ok(peer) = socket.peer_cred() else {
            continue;
        };
        if peer.uid() != unsafe { libc::geteuid() } {
            continue;
        }
        if std::env::var_os("CONFLUENCE_DEMO").is_none() {
            let Some(pid) = peer.pid() else { continue };
            let Ok(origin) = std::fs::read_link(format!("/proc/{pid}/exe")) else {
                continue;
            };
            let Ok(me) = std::env::current_exe() else {
                continue;
            };
            if !["confluence", "confluence-qt"]
                .iter()
                .any(|name| me.with_file_name(name) == origin)
            {
                continue;
            }
        }
        let hub = hub.clone();
        tokio::spawn(async move {
            let _slot = slot;
            if handle(hub, &mut socket).await.is_err() {
                let _ = socket.write_all(b"{\"v\":1,\"ok\":false}\n").await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn official_view_and_temporary_link_are_mutually_exclusive() {
        use WhatsappMode::*;
        for mode in [None, Bridge, Matrix, Arton] {
            for action in [
                "stream", "layout", "share", "stickers", "hide", "show", "status",
            ] {
                assert_eq!(permitted(action, mode), mode == Arton);
            }
            assert_eq!(permitted("pair", mode), mode == Bridge);
            assert!(!permitted("request", mode));
            assert!(!permitted("revoke", mode));
        }
        assert!(sticker("/tmp/wrong.webp").is_err());
    }
}
