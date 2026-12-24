//! Telegram backend (MTProto through grammers).
//!
//! `session` keeps the connection up, `updates` turns what arrives into chats
//! and messages, `dialogs` fills in what was missed or is older, `backend`
//! carries out what the UI asks for, `outgoing` prepares what is sent and
//! `stickers` keeps the user's library in step with Telegram's, `packs` the
//! list of its packs, `mirror` puts copies of others on the account and `emoji`
//! brings the pictures of custom ones. `config` and
//! `info` hold what the server says of its limits and of a peer, `caps` tells
//! from both what a chat allows, `origin` makes one chat of a supergroup and
//! the group it was, `focus` looks after the chat on screen and `typing` tells
//! what the user does there. `manage` does what is done to a whole chat, `mute`
//! keeps the time of the silent ones, and `drafts` and `folders` keep what their
//! names say the same as on the other devices. `pages` puts together the page of
//! a chat, `members` tells who is in one, `contacts` who is in the address book.
//! `admin` changes groups and channels, `create` makes them, `invites` reads the
//! links to them and `actions` the log of their admins.
//!
//! Of a message, `replies` has what it answers, `marks` where it comes from and
//! what the chat says about it, and `kinds` what it brings besides its text.
//! `albums` sends several files as one, `forwards` passes messages on, and
//! `messages` does what is done to those that are there. `screen` counts what
//! was seen and keeps it true. `words` has every sentence the user may get to
//! read.

mod actions;
mod admin;
mod albums;
mod api;
mod backend;
mod background;
mod caps;
mod config;
mod contacts;
mod convert;
mod create;
mod dialogs;
mod drafts;
mod emoji;
mod entities;
mod errors;
mod focus;
mod folders;
mod forwards;
mod ids;
mod info;
mod invites;
mod kinds;
mod link;
mod login;
mod manage;
mod marks;
mod media;
mod members;
mod messages;
mod mirror;
mod mute;
mod origin;
mod outgoing;
mod packs;
mod pages;
mod peers;
mod replies;
mod screen;
mod session;
mod shared;
mod stickers;
mod store;
#[cfg(test)]
mod tests;
mod typing;
mod updates;
mod words;

use std::sync::Arc;

use anyhow::Result;
use confluence_core::backend::{BackendRef, HostRef, LoginContext};
use confluence_core::model::LoginStart;

/// Runs a login flow to completion and returns the backend, ready to connect.
/// Whether a login can start without the user typing API credentials: a
/// pair is built in or was remembered from an earlier login.
pub fn has_api_credentials() -> bool {
    api::resolve(None, None).is_ok()
}

pub async fn login(ctx: LoginContext, start: LoginStart) -> Result<BackendRef> {
    login::run(ctx, start).await
}

/// Builds the backend of an account linked earlier, from its stored session.
pub async fn restore(host: HostRef, account: &str) -> Result<BackendRef> {
    Ok(Arc::new(backend::Telegram::new(host, account)?))
}
