//! Shared pieces of Confluence: the data model, the daemon's wire protocol, the
//! backend contract and the well-known paths.

pub mod backend;
pub mod ipc;
pub mod model;
pub mod network;
pub mod paths;
pub mod rights;
pub mod video;

// A separate bus name lets a Flatpak and a system package run side by side.
pub const FLATPAK_ID: Option<&str> = option_env!("CONFLUENCE_FLATPAK_ID");
pub const APP_ID: &str = match FLATPAK_ID {
    Some(id) => id,
    None => "app.confluence.Confluence",
};
pub const APP_NAME: &str = "Confluence";
