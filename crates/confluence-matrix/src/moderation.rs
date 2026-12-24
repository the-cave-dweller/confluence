//! Blocking people and reporting what they send.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::model::ReportStep;
use matrix_sdk::ruma::{OwnedUserId, UserId};
use matrix_sdk::{Room, RoomState};
use serde_json::json;

use crate::backend::{Session, event_id};
use crate::{errors, say};

const BLOCK_USER: &str = "com.beeper.block_user";
/// Server of the people that Beeper's bridges stand in for.
const GHOSTS: &str = "beeper.local";
/// Choices of a report.
const REPORT: &str = "report";
const BLOCK: &str = "block";

/// A server without the address of a report has nobody who would read one.
fn not_reported(error: matrix_sdk::Error) -> anyhow::Error {
    let absent = error.as_client_api_error().is_some_and(|answer| answer.status_code.as_u16() == 404)
        || errors::unrecognized(&error);
    if absent { Refused(say::NO_REPORTS.into()).into() } else { errors::refused(error) }
}

impl Session {
    /// The conversation with somebody: the one the account marked as such, or
    /// one that they are the other member of.
    pub async fn direct_room(&self, user: &UserId) -> Option<Room> {
        if let Some(room) = self.client.get_dm_room(user) {
            return Some(room);
        }
        for room in self.client.joined_rooms() {
            if self.is_direct(&room) && self.other_person(&room).await.as_deref() == Some(user) {
                return Some(room);
            }
        }
        None
    }

    /// Who a direct chat is with, or who invited the account to one.
    pub async fn other_person(&self, room: &Room) -> Option<OwnedUserId> {
        if room.state() == RoomState::Invited {
            return self.inviter(room).await.map(|inviter| inviter.id);
        }
        let bot = self.bridge(room).await.bot;
        self.other_ids(room).await.into_iter().find(|id| bot.as_deref() != Some(id.as_str()))
    }

    /// Blocks somebody, or no longer. `user` is a person or the chat with one.
    pub async fn set_blocked(self: &Arc<Self>, user: &str, blocked: bool) -> Result<()> {
        let refused = || Err(Refused(say::REFUSED.into()).into());
        let (room, person) = if user.starts_with('!') {
            let room = self.room(user)?;
            let person = self.other_person(&room).await;
            (Some(room), person)
        } else {
            let person = UserId::parse(user).map_err(|_| anyhow!("invalid user id"))?;
            (self.direct_room(&person).await, Some(person))
        };
        if let Some(room) = &room {
            let bridge = self.bridge(room).await;
            if bridge.network.is_some() {
                let Some(features) = bridge.features.filter(|features| features.block_user) else { return refused() };
                if !blocked && features.no_unblock {
                    return Err(Refused(say::NO_UNBLOCKING.into()).into());
                }
                self.ask_bridge(room, BLOCK_USER, json!({"block": blocked})).await?.check()?;
                self.note_blocked(room, blocked).await;
                return Ok(());
            }
        }
        // The server would drop what a bridge brings of somebody who is
        // ignored, also after an unblocking on the telephone.
        let Some(person) = person.filter(|person| person.server_name() != GHOSTS) else { return refused() };
        let account = self.client.account();
        let done = if blocked { account.ignore_user(&person).await } else { account.unignore_user(&person).await };
        done.map_err(errors::refused)
    }

    /// Shows what the bridge confirmed. It says it in the state of the room
    /// too, but not all of them soon.
    async fn note_blocked(self: &Arc<Self>, room: &Room, blocked: bool) {
        if let Some(bridge) = self.bridges().get_mut(room.room_id().as_str()) {
            bridge.blocked = blocked;
        }
        self.refresh_chat(room, 0, None).await;
    }

    /// Reports messages, or the whole chat when none are given.
    pub async fn report(
        self: &Arc<Self>,
        chat: &str,
        messages: &[String],
        option: Option<&str>,
        text: Option<&str>,
    ) -> Result<ReportStep> {
        let done = ReportStep { done: true, ..Default::default() };
        let room = self.room(chat)?;
        let bridge = self.bridge(&room).await;
        if bridge.network.is_some() {
            let Some(features) = bridge.features.filter(|features| features.report_spam) else {
                return Err(Refused(say::REFUSED.into()).into());
            };
            let Some(option) = option else {
                let mut options = vec![(REPORT.to_string(), say::REPORT.to_string())];
                if features.block_user {
                    options.push((BLOCK.to_string(), say::REPORT_AND_BLOCK.to_string()));
                }
                return Ok(ReportStep { title: Some(say::REPORT.into()), options, ..Default::default() });
            };
            let mut content = json!({"report_spam": true});
            let block = option == BLOCK;
            if block {
                content["block"] = true.into();
            }
            self.ask_bridge(&room, BLOCK_USER, content).await?.check()?;
            if block {
                self.note_blocked(&room, true).await;
            }
            return Ok(done);
        }
        let reason = text.map(str::trim).filter(|text| !text.is_empty()).map(str::to_string);
        let rooms = self.rooms_of(chat)?;
        for message in messages {
            let id = event_id(message)?;
            // The server knows a message only in the room it was sent to, which
            // may be one that this one took the place of.
            let room = if rooms.len() > 1 { self.find_event(chat, &id).await?.0 } else { room.clone() };
            room.report_content(id, reason.clone()).await.map_err(not_reported)?;
        }
        if messages.is_empty() {
            let reason = reason.unwrap_or_default();
            let direct = self.is_direct(&room);
            match self.other_person(&room).await.filter(|_| direct) {
                Some(person) => self.client.report_user(&person, reason).await.map(drop).map_err(not_reported)?,
                None => room.report_room(reason).await.map(drop).map_err(not_reported)?,
            }
        }
        Ok(done)
    }
}
