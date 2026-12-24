//! WhatsApp Web backend (whatsapp-rust).
//!
//! `session` owns the connection, `worker` turns its events into chats and
//! messages, `backend` carries out what the UI asks for and `calls` runs voice
//! and video calls.

mod appstate;
mod background;
mod backend;
mod calls;
mod changes;
mod convert;
mod errors;
mod gates;
mod history;
mod jid;
mod login;
mod manage;
mod media;
mod outgoing;
mod parts;
mod proxy;
mod rights;
mod session;
mod shared;
mod stickers;
mod store;
#[cfg(test)]
mod tests;
mod texts;
mod worker;

use std::sync::Arc;

use anyhow::Result;
use confluence_core::backend::{BackendRef, HostRef, LoginContext};
use confluence_core::model::LoginStart;

/// Runs a login flow to completion and returns the connected backend.
pub async fn login(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    login::run(ctx, start).await
}

/// Builds the backend of an account linked earlier, from its stored session.
pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    Ok(Arc::new(backend::Whatsapp::new(host, account)?))
}
