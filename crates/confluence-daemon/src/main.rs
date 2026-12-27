//! `confluenced`: the background service. It keeps the accounts connected,
//! stores history, raises notifications and serves the app over a socket.

mod chats;
mod converters;
mod demo;
mod demo_calls;
#[cfg(not(all(feature = "matrix", feature = "whatsapp", feature = "telegram")))]
mod demo_linking;
mod demo_packs;
mod demo_people;
mod fold;
mod hub;
mod idle;
mod links;
mod native;
mod network;
mod notify;
mod official;
mod outbox;
mod outgoing;
mod packs;
mod rules;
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
use std::time::{Duration, Instant};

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

/// What the program is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    /// To run. The session asks for it when it starts, whoever wants it then
    /// or not; anybody else needs it now.
    Run { by_session: bool },
    Version,
    Usage,
}

fn asked(mut args: impl Iterator<Item = String>) -> Asked {
    match (args.next().as_deref(), args.next()) {
        (None, _) => Asked::Run { by_session: false },
        (Some("--session"), None) => Asked::Run { by_session: true },
        (Some("--version"), _) => Asked::Version,
        _ => Asked::Usage,
    }
}

/// Whether the service is to run at all, by what the user chose.
fn is_wanted(by_session: bool, settings: &settings::SettingsFile) -> bool {
    !by_session || rules::starts_with_session(&settings.load().0)
}

fn main() -> Result<()> {
    let by_session = match asked(std::env::args().skip(1)) {
        Asked::Run { by_session } => by_session,
        Asked::Version => {
            println!("confluenced {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Asked::Usage => {
            println!(
                "Usage: confluenced [--session] [--version]\n\n\
                 Background service of Confluence. Set CONFLUENCE_LOG=debug for more output.\n\n\
                 --session  For who starts it with the session: it ends at once when the settings say that it is\n           \
                 not to start with it, or not to run in the background."
            );
            return Ok(());
        }
    };

    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("confluenced", log::LevelFilter::Info)
        .filter_module("confluence_matrix", log::LevelFilter::Info)
        .filter_module("confluence_whatsapp", log::LevelFilter::Info)
        .filter_module("confluence_sound", log::LevelFilter::Info)
        .parse_env("CONFLUENCE_LOG")
        .init();

    if !is_wanted(by_session, &settings::SettingsFile::new(&paths::config_dir())) {
        log::info!("[main] not wanted at the start of the session");
        return Ok(());
    }

    // A start that fails, as next to a daemon that already serves the
    // socket, ends here with status 1. The unit names that status in
    // `RestartPreventExitStatus=`, so it must stay the one of a failed start.
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = runtime.block_on(run(by_session));
    // A file being converted can take minutes, and nobody is there for it.
    runtime.shutdown_timeout(Duration::from_secs(5));
    converters::end(std::process::id());
    result
}

async fn run(by_session: bool) -> Result<()> {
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
    hub.restore_local_bridge().await;
    hub.start();
    let android = paths::runtime_dir().join("official.sock");
    match server::bind(&android).await {
        Ok(views) => { tokio::spawn(official::serve(hub.clone(), views)); }
        Err(e) => log::warn!("[official] cannot open the ARTON channel: {e}"),
    }
    let serving = tokio::spawn(server::serve(hub.clone(), listener));
    log::info!("[main] listening on {}", paths::socket_path().display());

    // A test does not wait for half a minute.
    let asked = std::env::var("CONFLUENCE_IDLE_EXIT_MS").ok().and_then(|ms| ms.parse().ok());
    let patience = asked.map_or(idle::ALONE, Duration::from_millis);
    let earliest = Instant::now() + if by_session { idle::SESSION } else { Duration::ZERO };
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
        _ = hub.shutdown.notified() => {}
        _ = idle::until_unused(hub.clone(), patience, earliest) => {
            log::info!("[main] no interface is connected, and the service is not to run in the background");
        }
    }
    log::info!("[main] stopping");
    hub.presence.close();
    let listener = serving.await;
    hub.stop().await;
    let _ = std::fs::remove_file(paths::socket_path());
    let _ = std::fs::remove_file(android);
    drop(listener);
    Ok(())
}

#[cfg(test)]
mod tests {
    use confluence_core::model::Settings;
    use serde_json::json;

    use super::*;
    use crate::stickers::tests::folder;

    #[test]
    fn the_arguments_say_who_starts_it() {
        let ask = |args: &[&str]| asked(args.iter().map(|arg| arg.to_string()));
        assert_eq!(ask(&[]), Asked::Run { by_session: false });
        assert_eq!(ask(&["--session"]), Asked::Run { by_session: true });
        assert_eq!(ask(&["--version"]), Asked::Version);
        for other in [&["--help"][..], &["--sesion"], &["--session", "--now"], &[""], &["session"]] {
            assert_eq!(ask(other), Asked::Usage, "{other:?}");
        }
    }

    #[test]
    fn the_session_does_not_start_what_the_user_turned_off() {
        let dir = folder("session");
        let file = settings::SettingsFile::new(&dir);
        // Nobody chose anything yet.
        assert!(is_wanted(true, &file) && is_wanted(false, &file));
        let before = Settings::default();
        for (switches, wanted) in [
            (json!({"autostart": false}), false),
            (json!({"background": false}), false),
            (json!({"autostart": true, "background": true}), true),
        ] {
            let after = settings::merged(&before, &json!({ "service": switches })).unwrap();
            file.save_settings(&before, &after).unwrap();
            assert_eq!(is_wanted(true, &file), wanted, "{after:?}");
            // Who opens a window gets it all the same.
            assert!(is_wanted(false, &file));
        }
    }
}
