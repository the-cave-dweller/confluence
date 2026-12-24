//! `confluenced`: the background service. It keeps the accounts connected,
//! stores history, raises notifications and serves the app over a socket.

mod converters;
mod demo;
mod demo_calls;
mod hub;
mod network;
mod notify;
mod outgoing;
mod samples;
mod schema;
mod server;
mod settings;
mod stickers;
mod storage;
mod store;
mod transfers;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use confluence_core::paths;
use tokio::signal::unix::{SignalKind, signal};

/// Creates a directory only its owner can enter.
pub fn private_dir(dir: &Path) {
    if dir.is_dir() {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        log::error!("[main] creating {}: {e}", dir.display());
        return;
    }
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => {}
        Some("--version") => {
            println!("confluenced {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(_) => {
            println!("Usage: confluenced [--version]\n\nBackground service of Confluence. Set CONFLUENCE_LOG=debug for more output.");
            return Ok(());
        }
    }

    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("confluenced", log::LevelFilter::Info)
        .filter_module("confluence_matrix", log::LevelFilter::Info)
        .filter_module("confluence_whatsapp", log::LevelFilter::Info)
        .filter_module("confluence_sound", log::LevelFilter::Info)
        .parse_env("CONFLUENCE_LOG")
        .init();

    // A start that fails, as next to a daemon that already serves the
    // socket, ends here with status 1. The unit names that status in
    // `RestartPreventExitStatus=`, so it must stay the one of a failed start.
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = runtime.block_on(run());
    // A file being converted can take minutes, and nobody is there for it.
    runtime.shutdown_timeout(Duration::from_secs(5));
    converters::end(std::process::id());
    result
}

async fn run() -> Result<()> {
    private_dir(&paths::data_dir());
    private_dir(&paths::runtime_dir());
    let listener = server::bind(&paths::socket_path()).await?;

    let db = paths::data_dir().join("confluence.db");
    let store = store::Store::open(&db)?;
    // Session tokens live in here.
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).context("protecting the database")?;

    let (notes_tx, notes_rx) = tokio::sync::mpsc::unbounded_channel();
    let settings = settings::SettingsFile::new(&paths::config_dir());
    let (network, transfers) = (network::Network::of_this_device(), transfers::Transfers::new());
    let hub = hub::Hub::new(store, notes_tx, settings, network, transfers, outgoing::Converter::of_this_device());
    tokio::spawn(notify::run(hub.clone(), notes_rx));
    hub.start();
    tokio::spawn(server::serve(hub.clone(), listener));
    log::info!("[main] listening on {}", paths::socket_path().display());

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
        _ = hub.shutdown.notified() => {}
    }
    log::info!("[main] stopping");
    hub.stop().await;
    let _ = std::fs::remove_file(paths::socket_path());
    Ok(())
}
