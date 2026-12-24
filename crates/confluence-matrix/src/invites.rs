//! Invitations, requests to write and requests to join: chats that wait for an
//! answer.

use std::sync::Arc;

use anyhow::{Context, Result};
use confluence_core::backend::Refused;
use confluence_core::model::{
    Chat, ChatKind, Closed, Content, Membership, Message, ServiceLine, Timestamp, cap, shape,
};
use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk::{Room, RoomState};
use serde_json::json;

use crate::backend::Session;
use crate::mapping::{is_bridge_bot, localpart};
use crate::rooms::tidy;
use crate::sync::now;
use crate::{caps, errors, say};

const ACCEPT: &str = "com.beeper.accept_message_request";
/// Note with the time an invitation was first seen. It has none of its own.
const INVITE: &str = "invite:";
/// Before the room, the id of the line that says that the account asked to join.
const KNOCK: &str = "knock:";

/// Who invited the account to a room.
pub struct Inviter {
    pub id: OwnedUserId,
    pub name: String,
    /// Somebody who uses Matrix, and not a bridge.
    pub person: bool,
}

impl Session {
    pub async fn inviter(&self, room: &Room) -> Option<Inviter> {
        let invite = room.invite_details().await;
        let invite = invite.inspect_err(|e| log::warn!("[matrix] invitation to {}: {e}", room.room_id())).ok()?;
        let id = invite.inviter_id;
        let name = invite.inviter.as_ref().and_then(|member| member.display_name()).map(tidy);
        let name = name.filter(|name| !name.is_empty()).unwrap_or_else(|| localpart(id.as_str()).to_string());
        let person = !is_bridge_bot(id.as_str()) && self.bridge(room).await.network.is_none();
        Some(Inviter { id, name, person })
    }

    /// Shows the rooms that wait for an answer.
    pub async fn refresh_invitations(self: &Arc<Self>, notify: bool) {
        for room in self.client.rooms() {
            match room.state() {
                RoomState::Invited => self.invited(&room, notify).await,
                RoomState::Knocked => self.knocked(&room).await,
                _ => {}
            }
        }
    }

    /// Shows an invitation as a chat that can be accepted.
    pub async fn invited(self: &Arc<Self>, room: &Room, notify: bool) {
        let space = room.is_space();
        if !space && self.hidden(room).await {
            return;
        }
        let chat = room.room_id().as_str();
        let inviter = self.inviter(room).await;
        let direct = !space && room.is_direct().await.unwrap_or(false);
        let named = room.name().map(|name| tidy(&name)).filter(|name| !name.is_empty());
        let name = match (&inviter, named) {
            (_, Some(name)) => name,
            (Some(inviter), None) if direct => inviter.name.clone(),
            _ => self.name_of(room).await,
        };
        let note = format!("{INVITE}{chat}");
        let seen = self.links.note(&note).and_then(|ts| ts.parse().ok());
        let ts = seen.unwrap_or_else(now);
        let stored = self.host.get_chat(&self.account, chat);
        // The account had asked for it.
        if stored.as_ref().is_some_and(|chat| chat.membership == Membership::Requested) {
            self.host.remove_message(&self.account, chat, &format!("{KNOCK}{chat}"));
        }
        let bridge = self.bridge(room).await;
        let mut names = vec![cap::CHAT_DELETE, cap::INFO_PAGE];
        if inviter.as_ref().is_some_and(|inviter| inviter.person) {
            names.push(cap::CHAT_BLOCK);
        }
        // Of a bridge only itself can take a report.
        if bridge.network.is_none() || bridge.features.is_some_and(|features| features.report_spam) {
            names.push(cap::CHAT_REPORT);
        }
        let shown = Chat {
            account: self.account.clone(),
            id: chat.to_string(),
            name,
            kind: if direct { ChatKind::Direct } else { ChatKind::Group },
            network: bridge.network,
            membership: Membership::Invited,
            closed: Some(Closed { reason: "request".into(), until: None, remedy: Some("accept".into()) }),
            caps: Some(caps::built(&names)),
            shape: if space { shape::COMMUNITY.into() } else { String::new() },
            unread: stored.as_ref().map_or(0, |chat| chat.unread) + u32::from(seen.is_none()),
            last_ts: stored.as_ref().map_or(ts, |chat| chat.last_ts),
            ..stored.clone().unwrap_or_default()
        };
        if stored.as_ref() != Some(&shown) {
            self.host.upsert_chat(shown);
        }
        if seen.is_some() {
            return;
        }
        self.links.set_note(&note, &ts.to_string());
        let me = match room.get_member_no_sync(&self.me).await {
            Ok(Some(member)) => member.display_name().map(tidy),
            _ => None,
        };
        let me = me.filter(|name| !name.is_empty()).unwrap_or_else(|| localpart(self.me.as_str()).to_string());
        let line = ServiceLine {
            kind: "added".into(),
            actor: inviter.as_ref().map(|inviter| inviter.id.to_string()),
            actor_name: inviter.as_ref().map(|inviter| inviter.name.clone()),
            targets: vec![me],
            value: None,
            text: say::INVITED.into(),
        };
        let message = Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: note,
            sender: line.actor.clone().unwrap_or_default(),
            sender_name: line.actor_name.clone().unwrap_or_default(),
            ts,
            content: Content::Service(line),
            ..Default::default()
        };
        self.host.upsert_message(message, notify);
    }

    /// Shows a room that the account asked to be let into.
    pub async fn knocked(self: &Arc<Self>, room: &Room) {
        let chat = room.room_id().as_str();
        let stored = self.host.get_chat(&self.account, chat);
        let known = stored.as_ref().is_some_and(|chat| chat.membership == Membership::Requested);
        let ts = now();
        let shown = Chat {
            account: self.account.clone(),
            id: chat.to_string(),
            name: self.name_of(room).await,
            kind: stored.as_ref().map_or(ChatKind::Group, |chat| chat.kind),
            membership: Membership::Requested,
            closed: Some(Closed { reason: "not_member".into(), until: None, remedy: None }),
            caps: Some(Vec::new()),
            last_ts: stored.as_ref().map_or(ts, |chat| chat.last_ts),
            ..stored.clone().unwrap_or_default()
        };
        if stored.as_ref() != Some(&shown) {
            self.host.upsert_chat(shown);
        }
        if known {
            return;
        }
        let line = ServiceLine {
            kind: "other".into(),
            actor: Some(self.me.to_string()),
            text: say::ASKED.into(),
            ..Default::default()
        };
        let message = Message {
            account: self.account.clone(),
            chat: chat.to_string(),
            id: format!("{KNOCK}{chat}"),
            sender: self.me.to_string(),
            ts,
            outgoing: true,
            content: Content::Service(line),
            ..Default::default()
        };
        self.host.upsert_message(message, false);
    }

    /// Accepts or declines what a chat waits for, or takes a request back.
    /// Returns the id of the chat.
    pub async fn answer(self: &Arc<Self>, chat: &str, accept: bool) -> Result<String> {
        let room = self.room(chat)?;
        let same = || Ok(chat.to_string());
        match room.state() {
            RoomState::Invited if accept => {
                room.join().await.map_err(errors::refused).context(say::NOT_CHANGED)?;
                self.entered(chat, room.is_space());
                same()
            }
            RoomState::Invited | RoomState::Knocked if !accept => self.decline(&room).await.and_then(|()| same()),
            RoomState::Knocked => same(),
            RoomState::Joined => {
                if accept && room.is_tombstoned() {
                    return self.join_successor(&room).await;
                }
                let bridge = self.bridge(&room).await;
                if !bridge.request {
                    return same();
                }
                if !accept {
                    return self.delete_joined(&room, true).await.and_then(|()| same());
                }
                // Where only an answer accepts, there is nothing to press. After
                // a yes the chat stays closed until the bridge opens it: what is
                // written before would go into a request that is still there.
                if bridge.accepts_with_button() {
                    self.ask_bridge(&room, ACCEPT, json!({})).await?.check()?;
                }
                same()
            }
            _ if accept && room.is_tombstoned() => self.join_successor(&room).await,
            _ => Err(Refused(say::NOT_IN_CHAT.into()).into()),
        }
    }

    /// The server let the account in. The rest comes with the next sync.
    fn entered(&self, chat: &str, space: bool) {
        if space {
            // It is not a conversation but a group of them.
            return self.drop_chat(chat);
        }
        let stored = self.host.get_chat(&self.account, chat);
        if let Some(mut stored) = stored.filter(|chat| chat.membership == Membership::Invited) {
            stored.membership = Membership::Member;
            stored.closed = None;
            self.host.upsert_chat(stored);
        }
    }

    /// Declines an invitation, or takes the request to join a room back.
    pub async fn decline(self: &Arc<Self>, room: &Room) -> Result<()> {
        room.leave().await.map_err(errors::refused).context(say::NOT_CHANGED)?;
        self.close_invitation(room.room_id().as_str());
        Ok(())
    }

    /// An invitation, or a request, that came to nothing. What was said when
    /// the account was in that room before stays.
    pub fn close_invitation(&self, chat: &str) {
        for line in [INVITE, KNOCK] {
            self.host.remove_message(&self.account, chat, &format!("{line}{chat}"));
        }
        self.forget_invitation(chat);
        if !self.shut_again(chat) {
            self.drop_chat(chat);
        }
    }

    /// Returns whether there was one.
    pub fn forget_invitation(&self, chat: &str) -> bool {
        self.links.take_note(&format!("{INVITE}{chat}")).is_some()
    }

    /// The server sends a room that the account is in. Returns its chat as it
    /// was until now, unless that only waited for an answer, and the time of
    /// the last message it had, after which some may be missing.
    pub fn opened(&self, chat: &str) -> (Option<Chat>, Option<Timestamp>) {
        let before = self.host.get_chat(&self.account, chat);
        let asked = before.as_ref().is_some_and(|chat| chat.membership == Membership::Requested);
        if asked {
            self.host.remove_message(&self.account, chat, &format!("{KNOCK}{chat}"));
        }
        let outside = self.back_in(chat);
        let waited = self.forget_invitation(chat) || asked;
        let before = before.filter(|_| !waited);
        let last = outside.or(before.as_ref().map(|chat| chat.last_ts));
        (before, last.filter(|ts| *ts > 0))
    }
}
