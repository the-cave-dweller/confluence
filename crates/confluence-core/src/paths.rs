//! Well-known locations, following the XDG base directories.

use std::env;
use std::path::PathBuf;

const DIR: &str = "confluence";

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_else(|| "/".into()))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

/// User settings: `~/.config/confluence`.
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(DIR)
}

/// Accounts, sessions and message history: `~/.local/share/confluence`.
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join(DIR)
}

/// Things the application remembers without being asked, which are not
/// settings: text being written, the size of a window.
/// `~/.local/state/confluence`. What the user chooses never goes here: that is
/// `config_dir()`.
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join(DIR)
}

/// Downloaded media and avatars: `~/.cache/confluence`.
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join(DIR)
}

/// Sockets: `$XDG_RUNTIME_DIR/confluence`, or a private directory under the
/// cache when the session has no runtime directory.
pub fn runtime_dir() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR") {
        Some(v) if !v.is_empty() => PathBuf::from(v).join(DIR),
        _ => cache_dir().join("run"),
    }
}

/// The daemon's control socket.
pub fn socket_path() -> PathBuf {
    runtime_dir().join("daemon.sock")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_remembered_has_a_folder_of_its_own() {
        let state = state_dir();
        assert!(state.ends_with(DIR));
        assert!([config_dir(), data_dir(), cache_dir(), runtime_dir()].iter().all(|dir| *dir != state));
    }
}
