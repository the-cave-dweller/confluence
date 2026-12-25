//! What one may do with a group and the people in it, and its settings.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::{Refused, RetryAfter};
use confluence_core::model::{AdminAction, AdminResult, ChatSettings, MemberRole, Who, cap};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::events::room::history_visibility::HistoryVisibility;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::room::power_levels::{RoomPowerLevels, RoomPowerLevelsEventContent, UserPowerLevel};
use matrix_sdk::ruma::room::JoinRule;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomAliasId, OwnedUserId, RoomAliasId, UserId};
use matrix_sdk::{Room, RoomMemberships};
use mime::Mime;
use serde_json::{Value, json};

use crate::backend::Session;
use crate::caps::{Own, RoomFeatures, TIMER, Timers};
use crate::mapping::{author, is_bridge_bot, is_said, is_stand_in, network_of_user};
use crate::{errors, say};

const LEVELS: &str = "m.room.power_levels";
/// Bytes of the largest picture of a group.
const LARGEST_PICTURE: u64 = 5 << 20;
/// The level of an administrator, and the one that administrators of a plain
/// room get. Bridges know the first.
const ADMIN: i64 = 50;
const FULL: i64 = 100;
/// Who may change each of these can be told apart from the rest of a room.
const ABOUT_IT: &[&str] = &["m.room.name", "m.room.topic", "m.room.avatar"];
/// How often a deletion waits because the server asks for it, before it gives
/// up on the rest.
const PATIENCE: usize = 5;

fn refuse<T>(why: &str) -> Result<T> {
    Err(Refused(why.into()).into())
}

fn who(level: i64) -> Who {
    if level >= ADMIN { Who::Admins } else { Who::Everyone }
}

fn level_of(who: Who) -> i64 {
    if who == Who::Admins { ADMIN } else { 0 }
}

/// Whether a bridge passes on who may do what in its room.
fn passes_levels(features: Option<&RoomFeatures>) -> bool {
    features.is_some_and(|features| features.state.get(LEVELS).is_none_or(|state| state.level >= 1))
}

/// The timer of a room as its bridge reads it. Nothing when it has no such
/// time.
fn timer_content(timers: &Timers, seconds: u32) -> Option<Value> {
    if seconds == 0 {
        return Some(if timers.omit_empty_timer { json!({}) } else { json!({"type": "", "timer": 0}) });
    }
    let ms = u64::from(seconds) * 1000;
    if !timers.timers.is_empty() && !timers.timers.contains(&ms) {
        return None;
    }
    let kind = timers.types.first().map_or("after_send", String::as_str);
    Some(json!({"type": kind, "timer": ms}))
}

/// The levels of a room with one user at another. The default is the one of
/// those who are not named.
fn with_level(levels: &Value, user: &str, level: Option<i64>) -> Value {
    let mut levels = levels.clone();
    if !levels["users"].is_object() {
        levels["users"] = json!({});
    }
    let users = levels["users"].as_object_mut().into_iter();
    for users in users {
        match level {
            Some(level) => users.insert(user.to_string(), json!(level)),
            None => users.remove(user),
        };
    }
    levels
}

/// The levels of a room with some of the switches of its settings changed.
fn with_switches(levels: &Value, settings: &ChatSettings) -> Value {
    let mut levels = levels.clone();
    if let Some(send) = settings.send {
        levels["events_default"] = json!(level_of(send));
    }
    if let Some(add) = settings.add_members {
        levels["invite"] = json!(level_of(add));
    }
    if let Some(edit) = settings.edit_info {
        if !levels["events"].is_object() {
            levels["events"] = json!({});
        }
        for kind in ABOUT_IT {
            levels["events"][*kind] = json!(level_of(edit));
        }
    }
    levels
}

/// Whether some settings ask for one that Matrix does not have.
pub fn has_others(settings: &ChatSettings) -> bool {
    let known = ChatSettings {
        send: settings.send,
        edit_info: settings.edit_info,
        add_members: settings.add_members,
        approval: settings.approval,
        disappearing: settings.disappearing,
        history_for_new: settings.history_for_new,
        public_name: settings.public_name.clone(),
        ..Default::default()
    };
    known != *settings
}

/// What became of a change for some people, one after the other. Whoever the
/// server refuses is told apart. Anything else ends it, as long as nobody was
/// dealt with.
#[derive(Default)]
struct Tally {
    begun: bool,
    result: AdminResult,
}

impl Tally {
    fn note(&mut self, user: &str, done: Result<()>) -> Result<()> {
        let first = !std::mem::replace(&mut self.begun, true);
        let Err(error) = done else { return Ok(()) };
        let why = match error.downcast_ref::<Refused>() {
            Some(refused) => refused.0.clone(),
            None if first => return Err(error.context(say::NOT_CHANGED)),
            None => {
                log::warn!("[matrix] a change of members was cut short: {error:#}");
                say::NOT_CHANGED.into()
            }
        };
        self.result.refused.push((user.to_string(), why));
        Ok(())
    }
}

impl Session {
    /// The settings of a chat as they are.
    pub async fn settings(&self, room: &Room, direct: bool) -> ChatSettings {
        let bridge = self.bridge(room).await;
        let mut settings = ChatSettings::default();
        if self.allows(room.room_id().as_str(), cap::ADMIN_DISAPPEARING) {
            settings.disappearing = Some(bridge.timer.unwrap_or(0));
        }
        if direct {
            return settings;
        }
        let plain = bridge.network.is_none();
        if let Ok(levels) = room.power_levels().await {
            if plain || passes_levels(bridge.features.as_deref()) {
                settings.send = Some(who(levels.events_default.into()));
            }
            if plain {
                settings.edit_info = Some(who(levels.for_state(StateEventType::RoomName).into()));
                settings.add_members = Some(who(levels.invite.into()));
            }
        }
        if plain {
            settings.approval = Some(matches!(room.join_rule(), Some(JoinRule::Knock | JoinRule::KnockRestricted(_))));
            let seen = room.history_visibility_or_default();
            settings.history_for_new =
                Some(matches!(seen, HistoryVisibility::Shared | HistoryVisibility::WorldReadable));
            settings.public_name = Some(room.canonical_alias().map(|alias| alias.to_string()).unwrap_or_default());
        }
        settings
    }

    /// Does one of the things that an administrator can do. What it changes is
    /// shown when the server sends it back.
    pub async fn administer(self: &Arc<Self>, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        let room = self.room(chat)?;
        let done = || Ok(AdminResult::default());
        let changed = |result: matrix_sdk::Result<_>| {
            result.map(|_: matrix_sdk::ruma::api::client::state::send_state_event::v3::Response| AdminResult::default())
        };
        let shown = |error| errors::refused(error).context(say::NOT_CHANGED);
        match action {
            AdminAction::Rename { name } => {
                self.check(chat, cap::ADMIN_NAME)?;
                changed(room.set_name(name.trim().to_string()).await).map_err(shown)
            }
            AdminAction::Describe { text } => {
                self.check(chat, cap::ADMIN_DESCRIPTION)?;
                changed(room.set_room_topic(text.trim()).await).map_err(shown)
            }
            AdminAction::Picture { path } => {
                self.check(chat, cap::ADMIN_PICTURE)?;
                match path {
                    Some(path) => self.set_picture(&room, Path::new(path)).await.and_then(|()| done()),
                    None => changed(room.remove_avatar().await).map_err(shown),
                }
            }
            AdminAction::Add { users, .. } | AdminAction::Invite { users } => {
                self.check(chat, cap::ADMIN_ADD)?;
                self.add(&room, users).await
            }
            AdminAction::Uninvite { users } => {
                self.check(chat, cap::ADMIN_ADD)?;
                self.uninvite(&room, users).await
            }
            AdminAction::Remove { users, delete_messages } => {
                self.check(chat, cap::ADMIN_REMOVE)?;
                if *delete_messages {
                    self.check(chat, cap::MSG_DELETE_OTHERS)?;
                }
                let mut tally = Tally::default();
                for user in users {
                    tally.note(user, self.remove(&room, user).await)?;
                }
                if *delete_messages {
                    self.delete_all_of(chat, users, &tally.result);
                }
                Ok(tally.result)
            }
            AdminAction::Role { user, role, rights, tag, .. } => {
                if *role == MemberRole::Owner {
                    return refuse(say::NO_HANDING_OVER);
                }
                if rights.is_some() || tag.is_some() || !matches!(role, MemberRole::Admin | MemberRole::Member) {
                    return refuse(say::NOT_HERE);
                }
                self.check(chat, cap::ADMIN_ROLES)?;
                self.set_role(&room, &user_id(user)?, *role == MemberRole::Admin).await.and_then(|()| done())
            }
            AdminAction::Ban { user, banned, rights, until, delete_messages } => {
                if *banned && until.is_some() {
                    return refuse(say::NO_TEMPORARY_BANS);
                }
                if rights.is_some() {
                    return refuse(say::NOT_HERE);
                }
                self.check(chat, cap::ADMIN_BAN)?;
                let delete = *banned && *delete_messages;
                if delete {
                    self.check(chat, cap::MSG_DELETE_OTHERS)?;
                }
                let id = user_id(user)?;
                let sent = if *banned { room.ban_user(&id, None).await } else { room.unban_user(&id, None).await };
                sent.map_err(shown)?;
                if delete {
                    self.delete_all_of(chat, std::slice::from_ref(user), &AdminResult::default());
                }
                done()
            }
            AdminAction::Settings { settings } => self.change_settings(&room, settings).await.and_then(|()| done()),
            AdminAction::MainLink { reset } => {
                self.check(chat, cap::ADMIN_LINK)?;
                if *reset {
                    return refuse(say::NO_REVOKING);
                }
                Ok(AdminResult { link: Some(self.main_link(&room).await?), ..Default::default() })
            }
            AdminAction::Requests { users, approve } => {
                self.check(chat, cap::ADMIN_REQUESTS)?;
                self.answer_requests(&room, users, *approve).await
            }
            // The rooms of a space are changed as a folder is.
            AdminAction::Links
            | AdminAction::Link { .. }
            | AdminAction::Topic { .. }
            | AdminAction::Log
            | AdminAction::NotSpam { .. }
            | AdminAction::Reports
            | AdminAction::Children { .. }
            | AdminAction::Names { .. } => refuse(say::NOT_HERE),
        }
    }

    async fn membership(&self, room: &Room, user: &UserId) -> Option<MembershipState> {
        Some(room.get_member_no_sync(user).await.ok()??.membership().clone())
    }

    /// Whether somebody can be in a room: anybody in a plain one, and in that
    /// of a bridge only who the same bridge stands in for.
    async fn fits(&self, room: &Room, user: &UserId) -> bool {
        let bridge = self.bridge(room).await;
        // In a room that no bridge reads they would hear nothing.
        let Some(network) = bridge.network else { return !(self.beeper && is_stand_in(user.as_str())) };
        let of_network = self.beeper && is_stand_in(user.as_str()) && {
            let told = self.told_of(user.as_str(), |person| person.network.clone());
            network_of_user(user.as_str()).or(told) == Some(network)
        };
        let Some(bot) = bridge.bot.as_deref().and_then(|bot| UserId::parse(bot).ok()) else { return of_network };
        if bot == user || self.beeper && is_bridge_bot(user.as_str()) {
            return false;
        }
        // A bridge begins the ids of all of them as the one of its bot.
        let tail = bot.localpart().strip_suffix("bot").and_then(|bridge| user.localpart().strip_prefix(bridge));
        of_network || bot.server_name() == user.server_name() && tail.is_some_and(|tail| tail.starts_with('_'))
    }

    async fn remove(&self, room: &Room, user: &str) -> Result<()> {
        room.kick_user(&user_id(user)?, None).await.map_err(errors::refused)
    }

    /// Invites some people. Those of a bridged network come in by themselves.
    pub async fn add(&self, room: &Room, users: &[String]) -> Result<AdminResult> {
        self.load_members(room).await;
        let mut tally = Tally::default();
        for user in users {
            tally.note(user, self.invite(room, user).await)?;
        }
        Ok(tally.result)
    }

    async fn invite(&self, room: &Room, user: &str) -> Result<()> {
        let Some(user) = self.invitable(user).await else { return refuse(say::CANNOT_ADD) };
        if !self.fits(room, &user).await {
            return refuse(say::OTHER_NETWORK);
        }
        if matches!(self.membership(room, &user).await, Some(MembershipState::Join | MembershipState::Invite)) {
            return Ok(());
        }
        let Err(error) = room.invite_user_by_id(&user).await else { return Ok(()) };
        if matches!(error.client_api_error_kind(), Some(ErrorKind::Forbidden)) {
            log::info!("[matrix] an invitation to {} was refused: {error}", room.room_id());
            return refuse(say::CANNOT_ADD);
        }
        Err(errors::refused(error))
    }

    /// Takes invitations back. Whoever has come in meanwhile stays.
    async fn uninvite(&self, room: &Room, users: &[String]) -> Result<AdminResult> {
        self.load_members(room).await;
        let levels = room.power_levels().await.ok();
        let own = levels.map_or_else(Own::default, |levels| Own::of(&levels, &self.me));
        let mut tally = Tally::default();
        for user in users {
            if self.membership(room, &user_id(user)?).await != Some(MembershipState::Invite) {
                continue;
            }
            tally.note(user, if own.kick { self.remove(room, user).await } else { refuse(say::NOT_HERE) })?;
        }
        Ok(tally.result)
    }

    /// Lets in those who asked, or not. Without names it is about all of them.
    async fn answer_requests(&self, room: &Room, users: &[String], approve: bool) -> Result<AdminResult> {
        self.load_members(room).await;
        let users = if users.is_empty() {
            let waiting = room.members_no_sync(RoomMemberships::KNOCK).await.map_err(errors::refused)?;
            waiting.iter().map(|member| member.user_id().to_string()).collect()
        } else {
            users.to_vec()
        };
        let mut tally = Tally::default();
        for user in &users {
            let id = user_id(user)?;
            // Somebody else may have answered them.
            if self.membership(room, &id).await != Some(MembershipState::Knock) {
                continue;
            }
            let sent = if approve { room.invite_user_by_id(&id).await } else { room.kick_user(&id, None).await };
            tally.note(user, sent.map_err(errors::refused))?;
        }
        Ok(tally.result)
    }

    /// Makes somebody an administrator, or no longer.
    async fn set_role(&self, room: &Room, user: &UserId, admin: bool) -> Result<()> {
        let levels = room.power_levels().await.context(say::NOT_CHANGED)?;
        let plain = self.bridge(room).await.network.is_none();
        let own = match levels.for_user(&self.me) {
            UserPowerLevel::Int(level) => level.into(),
            // Who made the room can do everything.
            _ => FULL,
        };
        // Nobody can give more than they have.
        let level = admin.then(|| if plain { FULL.min(own) } else { ADMIN.min(own) });
        let known = known_levels(levels)?;
        let change = |levels: &Value| Some(with_level(levels, user.as_str(), level)).filter(|new| new != levels);
        self.rewrite(room, LEVELS, known, change).await.map(drop)
    }

    async fn set_picture(&self, room: &Room, path: &Path) -> Result<()> {
        let (mime, data) = picture_file(path).await?;
        let sent = room.upload_avatar(&mime, data, None).await;
        sent.map(drop).map_err(errors::refused).context(say::NOT_CHANGED)
    }

    async fn change_settings(&self, room: &Room, settings: &ChatSettings) -> Result<()> {
        let chat = room.room_id().as_str();
        let bridge = self.bridge(room).await;
        let plain = bridge.network.is_none();
        let ChatSettings { send, edit_info, add_members, approval, disappearing, history_for_new, public_name, .. } =
            settings;
        // Looked at as a whole first: half of it would be worse than nothing.
        let of_plain = edit_info.is_some()
            || add_members.is_some()
            || approval.is_some()
            || history_for_new.is_some()
            || public_name.is_some();
        if has_others(settings) || of_plain && !plain {
            return refuse(say::NOT_HERE);
        }
        if send.is_some() || of_plain {
            self.check(chat, if plain { cap::ADMIN_SETTINGS } else { cap::ADMIN_ROLES })?;
        }
        let timer = match disappearing {
            Some(seconds) => {
                self.check(chat, cap::ADMIN_DISAPPEARING)?;
                let timers = bridge.features.as_ref().and_then(|features| features.disappearing_timer.as_ref());
                let Some(content) = timer_content(timers.unwrap_or(&Timers::default()), *seconds) else {
                    return refuse(say::NO_SUCH_TIME);
                };
                Some(content)
            }
            None => None,
        };
        let failed = |error| errors::refused(error).context(say::NOT_CHANGED);
        self.set_levels(room, settings).await?;
        if let Some(rule) = approval.and_then(|approval| join_rule(room.join_rule(), approval)) {
            room.privacy_settings().update_join_rule(rule).await.map_err(failed)?;
        }
        if let Some(shown) = history_for_new {
            let seen = if *shown { HistoryVisibility::Shared } else { HistoryVisibility::Invited };
            room.privacy_settings().update_room_history_visibility(seen).await.map_err(failed)?;
        }
        if let Some(content) = timer {
            room.send_state_event_raw(TIMER, "", content).await.map_err(failed)?;
        }
        if let Some(name) = public_name {
            self.set_public_name(room, name.trim()).await?;
        }
        Ok(())
    }

    /// Writes the settings that are levels, all of them at once.
    pub async fn set_levels(&self, room: &Room, settings: &ChatSettings) -> Result<()> {
        if settings.send.is_none() && settings.edit_info.is_none() && settings.add_members.is_none() {
            return Ok(());
        }
        let known = known_levels(room.power_levels().await.context(say::NOT_CHANGED)?)?;
        let change = |levels: &Value| Some(with_switches(levels, settings)).filter(|new| new != levels);
        self.rewrite(room, LEVELS, known, change).await.map(drop)
    }

    /// The address that a name stands for, on the server of the account unless
    /// it names another.
    pub fn alias(&self, name: &str) -> Result<OwnedRoomAliasId> {
        let name = name.strip_prefix('#').unwrap_or(name);
        let whole = if name.contains(':') { format!("#{name}") } else { format!("#{name}:{}", self.me.server_name()) };
        RoomAliasId::parse(whole).map_err(|_| Refused(say::REFUSED.into()).into())
    }

    /// Gives a room an address that can be read, or takes it away.
    async fn set_public_name(&self, room: &Room, name: &str) -> Result<()> {
        let failed = |error| errors::refused(error).context(say::NOT_CHANGED);
        let settings = room.privacy_settings();
        if name.is_empty() {
            return settings.update_canonical_alias(None, room.alt_aliases()).await.map_err(failed);
        }
        let alias = self.alias(name)?;
        if room.canonical_alias().as_ref() == Some(&alias) {
            return Ok(());
        }
        if let Err(error) = self.client.create_room_alias(&alias, room.room_id()).await {
            let error = matrix_sdk::Error::from(error);
            let taken = matches!(error.client_api_error_kind(), Some(ErrorKind::RoomInUse))
                || error.as_client_api_error().is_some_and(|answer| answer.status_code.as_u16() == 409);
            if !taken {
                return Err(failed(error));
            }
            // It may be one that this room had before.
            let owner = self.client.resolve_room_alias(&alias).await;
            if owner.map_or(true, |owner| owner.room_id != room.room_id()) {
                return refuse(say::NAME_TAKEN);
            }
        }
        settings.update_canonical_alias(Some(alias), room.alt_aliases()).await.map_err(failed)
    }

    /// Deletes what some people said and how they reacted, one after the other
    /// and as far as it is known here. Nobody waits for it: it may take long.
    fn delete_all_of(self: &Arc<Self>, chat: &str, users: &[String], done: &AdminResult) {
        let stayed: HashSet<&String> = done.refused.iter().map(|(user, _)| user).collect();
        let users: HashSet<String> = users.iter().filter(|user| !stayed.contains(user)).cloned().collect();
        if users.is_empty() {
            return;
        }
        let (session, chat) = (self.clone(), chat.to_string());
        self.spawn(async move {
            for room in session.rooms_of(&chat).unwrap_or_default() {
                let theirs = session.said_by(&room, &chat, &users).await;
                if let Err(e) = session.redact_all(&room, theirs).await {
                    log::warn!("[matrix] not all messages of somebody in {} were deleted: {e:#}", room.room_id());
                    return;
                }
            }
        });
    }

    /// What some people said in a room and how they reacted, without what was
    /// deleted.
    async fn said_by(&self, room: &Room, chat: &str, users: &HashSet<String>) -> Vec<OwnedEventId> {
        let events = self.cached_events(room.room_id()).await;
        let events = events.inspect_err(|e| log::warn!("[matrix] events of {}: {e:#}", room.room_id()));
        let mut found = Vec::new();
        for event in events.unwrap_or_default() {
            let event = crate::sync::json(&event);
            let there = event["content"].as_object().is_some_and(|content| !content.is_empty());
            let theirs = event["sender"].as_str().is_some_and(|sender| users.contains(sender));
            if there && theirs && is_said(&event) {
                found.extend(event["event_id"].as_str().and_then(|id| matrix_sdk::ruma::EventId::parse(id).ok()));
            }
        }
        // Those the library does not have, from further back.
        for id in self.links.window(chat) {
            let message = self.host.get_message(&self.account, chat, &id);
            let theirs = message.is_some_and(|message| {
                users.contains(author(&message.sender)) && message.content != confluence_core::model::Content::Deleted
            });
            if theirs && let Ok(id) = matrix_sdk::ruma::EventId::parse(id) && !found.contains(&id) {
                found.push(id);
            }
        }
        found
    }

    async fn redact_all(&self, room: &Room, events: Vec<OwnedEventId>) -> Result<()> {
        let mut waits = 0;
        for id in events {
            while let Err(error) = room.redact(&id, None, None).await {
                let error = errors::refused(error.into());
                let Some(RetryAfter(wait)) = error.downcast_ref::<RetryAfter>() else { return Err(error) };
                waits += 1;
                if waits > PATIENCE {
                    return Err(error);
                }
                tokio::time::sleep(*wait).await;
            }
        }
        Ok(())
    }
}

fn user_id(user: &str) -> Result<OwnedUserId> {
    UserId::parse(user).map_err(|_| Refused(say::CANNOT_ADD.into()).into())
}

/// The rule for coming into a room with or without the word of somebody in it.
/// Nothing when it need not change.
fn join_rule(rule: Option<JoinRule>, approval: bool) -> Option<JoinRule> {
    match (rule.unwrap_or(JoinRule::Invite), approval) {
        (JoinRule::Knock | JoinRule::KnockRestricted(_), true) => None,
        (JoinRule::Restricted(allowed), true) => Some(JoinRule::KnockRestricted(allowed)),
        (_, true) => Some(JoinRule::Knock),
        (JoinRule::KnockRestricted(allowed), false) => Some(JoinRule::Restricted(allowed)),
        (JoinRule::Knock, false) => Some(JoinRule::Invite),
        // Everybody can come in already.
        (_, false) => None,
    }
}

/// Reads the picture of a group, if it can be one.
pub async fn picture_file(path: &Path) -> Result<(Mime, Vec<u8>)> {
    let mime = mime_guess::from_path(path).first();
    let mime = mime.filter(|mime| mime.type_() == mime::IMAGE);
    let size = tokio::fs::metadata(path).await.map(|file| file.len()).ok();
    let (Some(mime), Some(1..=LARGEST_PICTURE)) = (mime, size) else { return refuse(say::BAD_PICTURE) };
    let data = tokio::fs::read(path).await.map_err(|_| Refused(say::BAD_PICTURE.into()))?;
    Ok((mime, data))
}

/// The levels of a room as its event has them.
fn known_levels(levels: RoomPowerLevels) -> Result<Value> {
    let content = RoomPowerLevelsEventContent::try_from(levels).map_err(|e| anyhow!("{e}"))?;
    Ok(serde_json::to_value(content)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_is_one_of_those_the_network_has() {
        let timers = |list: &[u64], omit| Timers {
            types: vec!["after_read".into(), "after_send".into()],
            timers: list.to_vec(),
            omit_empty_timer: omit,
        };
        let day = 24 * 60 * 60;
        let some = timers(&[u64::from(day) * 1000], true);
        assert_eq!(timer_content(&some, day), Some(json!({"type": "after_read", "timer": 86_400_000})));
        assert_eq!(timer_content(&some, day + 1), None);
        assert_eq!(timer_content(&some, 0), Some(json!({})));
        assert_eq!(timer_content(&timers(&[], false), 0), Some(json!({"type": "", "timer": 0})));
        // More milliseconds than the seconds of the contract have room for.
        let long = timer_content(&timers(&[], false), u32::MAX).unwrap();
        assert_eq!(long["timer"], u64::from(u32::MAX) * 1000);
    }

    #[test]
    fn a_change_of_levels_keeps_the_rest() {
        let levels = json!({"users": {"@me:x": 100, "@ana:x": 50}, "events": {"m.room.name": 0, "x": 7}, "y": 1});
        assert_eq!(with_level(&levels, "@ana:x", None)["users"], json!({"@me:x": 100}));
        assert_eq!(with_level(&json!({}), "@ana:x", Some(50)), json!({"users": {"@ana:x": 50}}));
        let settings = ChatSettings {
            send: Some(Who::Admins),
            add_members: Some(Who::Everyone),
            edit_info: Some(Who::Admins),
            ..Default::default()
        };
        let changed = with_switches(&levels, &settings);
        assert_eq!((&changed["events_default"], &changed["invite"], &changed["y"]), (&json!(50), &json!(0), &json!(1)));
        let events = json!({"m.room.name": 50, "m.room.topic": 50, "m.room.avatar": 50, "x": 7});
        assert_eq!(changed["events"], events);
    }

    #[test]
    fn a_public_room_stays_so() {
        assert!(join_rule(Some(JoinRule::Public), false).is_none());
        assert!(matches!(join_rule(Some(JoinRule::Public), true), Some(JoinRule::Knock)));
        assert!(matches!(join_rule(Some(JoinRule::Knock), false), Some(JoinRule::Invite)));
        assert!(join_rule(None, false).is_none());
    }

    #[test]
    fn what_matrix_does_not_have_is_seen() {
        assert!(!has_others(&ChatSettings { approval: Some(true), ..Default::default() }));
        assert!(has_others(&ChatSettings { slow_mode: Some(30), ..Default::default() }));
    }
}
