//! The application's own API credentials.
//!
//! Telegram asks every application for an `api_id` and `api_hash`. They come
//! from the login form, from the pair remembered in the settings, or from the
//! build.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use confluence_core::backend::HostRef;
use confluence_core::paths;

const SECRET: &str = "telegram_api";
const MISSING: &str = "Telegram needs API credentials: get an api_id and api_hash at https://my.telegram.org \
                       (API development tools) and enter them here";

const BUILT_IN: (Option<&str>, Option<&str>) =
    (option_env!("CONFLUENCE_TELEGRAM_API_ID"), option_env!("CONFLUENCE_TELEGRAM_API_HASH"));

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Api {
    pub api_id: i32,
    pub api_hash: String,
}

fn config_file() -> PathBuf {
    paths::config_dir().join("telegram.json")
}

fn valid(api_id: i32, api_hash: &str) -> bool {
    api_id > 0 && api_hash.len() == 32 && api_hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read(file: &Path) -> Option<Api> {
    let text = std::fs::read(file).ok()?;
    match serde_json::from_slice::<Api>(&text) {
        Ok(api) if valid(api.api_id, &api.api_hash) => Some(api),
        _ => {
            log::warn!("[telegram] ignoring {}: not a pair of API credentials", file.display());
            None
        }
    }
}

/// Picks the credentials for a new login.
fn choose(
    given: (Option<i32>, Option<&str>),
    file: &Path,
    built_in: (Option<&str>, Option<&str>),
) -> Result<(Api, bool)> {
    let hash = given.1.map(str::trim).filter(|h| !h.is_empty());
    match (given.0.filter(|id| *id != 0), hash) {
        (Some(api_id), Some(hash)) => {
            if !valid(api_id, hash) {
                bail!("those API credentials are not valid: the api_id is a number and the api_hash has 32 hexadecimal digits");
            }
            return Ok((Api { api_id, api_hash: hash.to_ascii_lowercase() }, true));
        }
        (None, None) => {}
        _ => bail!("enter both the api_id and the api_hash"),
    }
    if let Some(api) = read(file) {
        return Ok((api, false));
    }
    if let (Some(id), Some(hash)) = built_in
        && let Ok(api_id) = id.trim().parse()
        && valid(api_id, hash.trim())
    {
        return Ok((Api { api_id, api_hash: hash.trim().to_string() }, false));
    }
    bail!(MISSING)
}

/// Credentials for a new login, and whether the user has just typed them.
pub fn resolve(api_id: Option<i32>, api_hash: Option<&str>) -> Result<(Api, bool)> {
    choose((api_id, api_hash), &config_file(), BUILT_IN)
}

/// Keeps a pair that worked, for the account and, when new, for later logins.
pub fn remember(host: &HostRef, account: &str, api: &Api, typed: bool) {
    let Ok(json) = serde_json::to_string(api) else { return };
    host.save_secret(account, SECRET, &json);
    if typed && let Err(e) = write_private(&config_file(), json.as_bytes()) {
        log::warn!("[telegram] remembering the API credentials: {e:#}");
    }
}

/// Credentials of an account linked earlier.
pub fn of_account(host: &HostRef, account: &str) -> Result<Api> {
    match host.load_secret(account, SECRET).and_then(|s| serde_json::from_str(&s).ok()) {
        Some(api) => Ok(api),
        None => Ok(resolve(None, None)?.0),
    }
}

/// Replaces a file that only its owner may read.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    }
    let part = path.with_extension(format!("part-{}", std::process::id()));
    let _ = std::fs::remove_file(&part);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&part, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::tests::scratch;

    const A: &str = "0123456789abcdef0123456789abcdef";
    const B: &str = "ffffffffffffffffffffffffffffffff";

    #[test]
    fn the_typed_pair_wins_then_the_remembered_then_the_built_in() {
        let dir = scratch("api");
        let file = dir.path().join("sub/telegram.json");
        let built_in = (Some("7"), Some(B));
        assert!(choose((None, None), &file, (None, None)).err().unwrap().to_string().contains("my.telegram.org"));
        assert_eq!(choose((None, None), &file, built_in).unwrap().0.api_id, 7);

        write_private(&file, format!(r#"{{"api_id":5,"api_hash":"{A}"}}"#).as_bytes()).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let (api, typed) = choose((None, Some(" ")), &file, built_in).unwrap();
        assert_eq!((api.api_id, api.api_hash.as_str(), typed), (5, A, false));

        let (api, typed) = choose((Some(3), Some(B)), &file, built_in).unwrap();
        assert_eq!((api.api_id, api.api_hash.as_str(), typed), (3, B, true));
    }

    #[test]
    fn half_or_broken_pairs_are_refused() {
        let dir = scratch("api-bad");
        let file = dir.path().join("telegram.json");
        assert!(choose((Some(3), None), &file, (None, None)).is_err());
        assert!(choose((None, Some(A)), &file, (None, None)).is_err());
        assert!(choose((Some(3), Some("short")), &file, (None, None)).is_err());
        write_private(&file, b"{}").unwrap();
        assert!(choose((None, None), &file, (Some("x"), Some(A))).is_err());
    }
}
