//! Builds the application's Telegram API credentials into the program when
//! the person building it has a pair.
//!
//! They come from the environment (`CONFLUENCE_TELEGRAM_API_ID`,
//! `CONFLUENCE_TELEGRAM_API_HASH`) or, when it has none, from the file
//! `telegram-api.env` at the top of the source tree, which holds the same
//! two names as `NAME=value` lines and is never committed.

use std::path::Path;

const NAMES: [&str; 2] = ["CONFLUENCE_TELEGRAM_API_ID", "CONFLUENCE_TELEGRAM_API_HASH"];

fn main() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../telegram-api.env");
    println!("cargo:rerun-if-changed={}", file.display());
    for name in NAMES {
        println!("cargo:rerun-if-env-changed={name}");
    }
    // The environment wins: the code reads it directly.
    if NAMES.iter().all(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim().trim_matches('"'));
        if NAMES.contains(&name) && !value.is_empty() && std::env::var_os(name).is_none() {
            println!("cargo:rustc-env={name}={value}");
        }
    }
}
