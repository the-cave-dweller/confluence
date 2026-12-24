//! Shared pieces of Confluence: the data model, the daemon's wire protocol, the
//! backend contract and the well-known paths.

pub mod backend;
pub mod ipc;
pub mod model;
pub mod network;
pub mod paths;
pub mod rights;
pub mod video;

pub const APP_ID: &str = "app.confluence.Confluence";
pub const APP_NAME: &str = "Confluence";
