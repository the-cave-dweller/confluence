//! Matrix backend (matrix-rust-sdk), including Beeper's login.
#![recursion_limit = "256"]

mod addresses;
mod admin;
mod around;
mod auth;
mod backend;
mod beeper;
mod calls;
mod caps;
mod changes;
mod compose;
mod copies;
mod contacts;
mod errors;
mod format;
mod inbox;
mod info;
mod invites;
mod leaving;
mod links;
mod mapping;
mod media;
mod moderation;
mod packs;
mod people;
mod pins;
mod provision;
mod raw;
mod replaced;
mod rooms;
mod say;
mod sync;
mod timeline;

#[cfg(test)]
mod server_test;

use anyhow::Result;
use confluence_core::backend::{BackendRef, HostRef, LoginContext};
use confluence_core::model::LoginStart;

/// Runs a login flow to completion and returns the logged-in backend. The
/// caller starts the sync with `Backend::connect`.
pub async fn login(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    auth::login(ctx, start).await
}

/// Builds the backend of an account linked earlier, from its stored session.
/// Works without network.
pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    auth::restore(host, account).await
}
