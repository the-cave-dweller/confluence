//! Getting people into groups: adding them, inviting those who do not let
//! themselves be added, the link of a group, a new group, and joining one.
//!
//! Whoever is added was picked by the user, and nobody is asked twice by
//! itself: that can count against the account.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Error, Result, bail};
use confluence_core::backend::{Refused, SendFailed};
use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::protocol::ProtocolNode;
use whatsapp_rust::wacore_binary::Node;
use whatsapp_rust::waproto::whatsapp::message::GroupInviteMessage;
use whatsapp_rust::waproto::whatsapp::web_message_info::Status;
use whatsapp_rust::{
    ErrorChainExt, GroupCreateOptions, GroupError, GroupHistoryShareOutcome, GroupMetadata, GroupParticipantOptions,
    JoinGroupResult, MemberAddMode, MemberLinkMode, MembershipApprovalMode, ParticipantChangeResponse,
    PreviousDescription,
};

use crate::background::Errand;
use crate::errors::{self, Failure};
use crate::manage::in_ms;
use crate::shared::{Shared, check, lock, now_ms};
use crate::store::{Invitation, MemberRow};
use crate::{groups, jid, texts};

/// Where the links of groups lead.
const HOST: &str = "chat.whatsapp.com/";
/// Invitations go out one at a time, this far apart.
pub const PACE: Duration = Duration::from_secs(2);
/// Messages that go along with somebody who is added, at most. How old they
/// may be is for the network to say.
const SHARED: u32 = 100;
/// A received invitation, as an address `join_chat` takes.
const CARD: &str = "invitation:";

/// Why the network did not add somebody.
fn not_added(code: u16, detail: Option<&str>) -> &'static str {
    match code {
        402 => texts::WAS_REMOVED,
        403 => texts::ADDS_REFUSED,
        404 => texts::GROUP_OVER,
        408 => texts::LEFT_RECENTLY,
        417 => texts::NOT_TO_COMMUNITY,
        419 | 500 => texts::GROUP_FULL,
        304 => texts::ASKED_ALREADY,
        421 if detail == Some("304") => texts::ASKED_ALREADY,
        421 => texts::TO_APPROVE,
        429 => texts::TRY_LATER,
        _ => texts::NOT_ADDED,
    }
}

/// Why an invitation led nowhere.
fn not_joined(e: GroupError) -> Error {
    match e.server_rejection().map(|r| r.code) {
        Some(400 | 404 | 406 | 410) => Refused(texts::INVITATION_OVER.into()).into(),
        Some(419) => Refused(texts::GROUP_FULL.into()).into(),
        _ => errors::refused(e),
    }
}

/// How somebody gets into a group.
#[derive(Debug, PartialEq)]
enum Door {
    /// With the code of its link.
    Code(String),
    /// With an invitation somebody sent: the chat and the message.
    Card(String, String),
}

/// The code at the beginning of a text.
fn code(text: &str) -> Option<String> {
    let end = text.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(text.len());
    (8..=64).contains(&end).then(|| text[..end].to_string())
}

/// Reads what the user wrote or pasted, with whatever follows it.
fn door(link: &str) -> Option<Door> {
    let link = link.trim();
    if let Some((chat, id)) = link.strip_prefix(CARD).and_then(|rest| rest.split_once('/')) {
        return Some(Door::Card(chat.into(), id.into()));
    }
    let lower = link.to_ascii_lowercase();
    if let Some(at) = lower.find(HOST) {
        // Another address may only have this one in it.
        let before = &lower[..at];
        if !(before.is_empty() || before.ends_with("://") || before.ends_with(char::is_whitespace)) {
            return None;
        }
        let rest = &link[at + HOST.len()..];
        let rest = rest.strip_prefix("invite/").unwrap_or(rest);
        return code(rest).map(Door::Code);
    }
    if lower.starts_with("whatsapp://chat") {
        let at = lower.find("code=")?;
        return code(&link[at + "code=".len()..]).map(Door::Code);
    }
    let alone = code(link).filter(|code| code.len() == link.len() && link.len() >= 16);
    alone.map(Door::Code)
}

/// The address with which `join_chat` answers an invitation in a chat.
#[allow(dead_code)] // For the card of a received invitation.
pub fn card_address(chat: &str, message: &str) -> String {
    format!("{CARD}{chat}/{message}")
}

/// Whether an invitation somebody sent is past its end.
fn is_over(invite: &GroupInviteMessage, now: Timestamp) -> bool {
    invite.invite_expiration.filter(|end| *end > 0).is_some_and(|end| in_ms(end) <= now)
}

/// A group to be made.
pub struct Wanted<'a> {
    pub name: &'a str,
    pub about: Option<&'a str>,
    pub picture: Option<&'a Path>,
    pub members: &'a [String],
    pub settings: &'a ChatSettings,
}

fn creation(name: &str, settings: &ChatSettings, people: Vec<GroupParticipantOptions>) -> GroupCreateOptions {
    let mut options = GroupCreateOptions::new(name);
    options.participants = people;
    options.member_add_mode = Some(match settings.add_members {
        Some(Who::Admins) => MemberAddMode::AdminAdd,
        _ => MemberAddMode::AllMemberAdd,
    });
    options.member_link_mode = Some(match settings.invite_link {
        Some(Who::Everyone) => MemberLinkMode::AllMemberLink,
        _ => MemberLinkMode::AdminLink,
    });
    options.membership_approval_mode = Some(match settings.approval {
        Some(true) => MembershipApprovalMode::On,
        _ => MembershipApprovalMode::Off,
    });
    options.ephemeral_expiration = Some(settings.disappearing.unwrap_or(0));
    options
}

/// Hears whom a new group was refused. The answer says it of each person, and
/// the library leaves it out.
#[derive(Default)]
struct Refusals(Mutex<Vec<ParticipantChangeResponse>>);

impl Refusals {
    fn of(answer: &Node) -> Vec<ParticipantChangeResponse> {
        let Some(group) = answer.children().and_then(|c| c.iter().find(|n| n.tag == "group")) else { return Vec::new() };
        let people = group.children().unwrap_or_default().iter().filter(|n| n.tag == "participant");
        people.filter_map(|n| ParticipantChangeResponse::try_from_node(n).ok()).filter(|p| !p.is_ok()).collect()
    }
}

impl EventHandler for Refusals {
    fn handle_event(&self, event: Arc<Event>) {
        if let Event::RawNode(node) = &*event
            && node.get().tag == "iq"
        {
            lock(&self.0).extend(Self::of(&node.to_owned_node()));
        }
    }
}

/// Notes what a new group goes without. It is there all the same: to say that
/// nothing came of it would have the user make it again.
fn left_out(what: &str, done: Result<(), GroupError>) {
    if let Err(e) = done {
        log::warn!("[whatsapp] the {what} of a new group: {e}");
    }
}

impl Shared {
    // Adding

    pub async fn add_people(
        &self,
        client: &Arc<Client>,
        group: &Jid,
        chat: &str,
        users: &[String],
        history: bool,
    ) -> Result<AdminResult> {
        let asked = self.named_in(chat, users, false)?;
        let people: Vec<Jid> = asked.iter().map(|(_, address)| address.clone()).collect();
        let facts = self.facts(chat);
        let shares = history && (facts.is_admin() || facts.settings.share_history == Some(Who::Everyone));
        let groups = client.groups();
        let answer = if shares {
            let words = self.last_words(chat)?;
            let done = groups.add_participants_with_history(group, &people, &people, &words).await;
            let done = done.map_err(errors::refused)?;
            if let GroupHistoryShareOutcome::Skipped(why) = &done.history_share {
                log::info!("[whatsapp] people were added without the recent messages: {why:?}");
            }
            done.participants
        } else {
            groups.add_participants(group, &people).await.map_err(errors::refused)?
        };
        Ok(self.added_apply(chat, &asked, &answer))
    }

    /// The last messages of a group for somebody who comes into it: only plain
    /// text that is there to stay.
    fn last_words(&self, chat: &str) -> Result<Vec<wa::WebMessageInfo>> {
        if self.store.timer(chat)? > 0 {
            return Ok(Vec::new());
        }
        let mut words = Vec::new();
        for entry in self.store.last_kept(chat, SHARED)? {
            let Some(message) = self.store.message(chat, &entry.id)? else { continue };
            let passes = |c: &wa::ContextInfo| c.expiration.unwrap_or(0) > 0;
            if message.text_content().is_none() || message.context_info().is_some_and(passes) {
                continue;
            }
            let mut key = wa::MessageKey::default();
            key.remote_jid = Some(chat.to_string());
            key.from_me = Some(entry.from_me);
            key.id = Some(entry.id.clone());
            key.participant = Some(entry.sender.clone());
            let mut info = wa::WebMessageInfo::default();
            info.key = MessageField::some(key);
            info.message = MessageField::some(message);
            info.message_timestamp = u64::try_from(entry.ts / 1000).ok();
            // Only what the server has is kept here.
            info.status = Some(Status::SERVER_ACK);
            info.participant = Some(entry.sender);
            words.push(info);
        }
        Ok(words)
    }

    /// Takes in who came into a group, who may be invited to it instead, and
    /// who will not come.
    pub fn added_apply(&self, chat: &str, asked: &[(String, Jid)], answer: &[ParticipantChangeResponse]) -> AdminResult {
        let (mut new, mut result) = (Vec::new(), AdminResult::default());
        for (user, code, p) in self.outcome(asked, answer) {
            match code {
                None => {
                    let lid = Some(&p.jid).filter(|j| j.server.is_lid_family()).map(jid::bare);
                    new.push(MemberRow { user, lid, joined: Some(now_ms()), ..MemberRow::default() });
                }
                // They were in it.
                Some(409) => {}
                Some(code) => match &p.add_request {
                    Some(request) if code == 403 => {
                        let expires = in_ms(i64::try_from(request.expiration).unwrap_or(0));
                        let invitation = Invitation { user: user.clone(), code: request.code.clone(), expires };
                        check("saving an invitation", self.store.set_invitation(chat, &invitation));
                        result.invite.push(self.contact(&user));
                    }
                    _ => result.refused.push((user, not_added(code, p.status.as_deref()).to_string())),
                },
            }
        }
        if !new.is_empty() {
            self.came(chat, new, false);
        }
        result
    }

    // Inviting

    /// The message that invites somebody to a group.
    fn invitation(&self, chat: &str, open: &Invitation) -> wa::Message {
        let mut invite = GroupInviteMessage::default();
        invite.group_jid = Some(chat.to_string());
        invite.invite_code = Some(open.code.clone());
        invite.invite_expiration = Some(open.expires / 1000);
        invite.group_name = Some(self.chat_name(chat));
        // The words that may go with it would be the user's, who wrote none.
        invite.jpeg_thumbnail = self.picture_of(chat).and_then(|path| std::fs::read(path).ok());
        let mut message = wa::Message::default();
        message.group_invite_message = MessageField::some(invite);
        message
    }

    /// Sends people the invitation the network gave for them, one after the
    /// other. `send`: sends one message to one person.
    pub async fn invite_people<F: Future<Output = Result<()>>>(
        &self,
        chat: &str,
        users: &[String],
        between: Duration,
        send: impl Fn(String, wa::Message) -> F,
    ) -> Result<AdminResult> {
        let open = self.store.invitations(chat, now_ms())?;
        let (mut result, mut sent, mut stopped) = (AdminResult::default(), 0, false);
        for user in users {
            let user = jid::parse(user).map_or_else(|| user.clone(), |j| self.canonical(&j));
            let mut refused = |why: &str| result.refused.push((user.clone(), why.to_string()));
            let Some(invitation) = open.iter().find(|i| i.user == user) else {
                refused(texts::INVITATION_OVER);
                continue;
            };
            if stopped {
                refused(texts::TRY_LATER);
                continue;
            }
            if sent > 0 {
                tokio::time::sleep(between).await;
            }
            sent += 1;
            let Err(e) = send(user.clone(), self.invitation(chat, invitation)).await else { continue };
            let failed = e.downcast_ref::<SendFailed>();
            stopped = errors::is_limit(&e);
            match failed.and_then(|f| f.detail.as_deref()) {
                _ if stopped => refused(texts::TRY_LATER),
                Some(why) => refused(why),
                None => {
                    log::warn!("[whatsapp] an invitation was not sent: {e:#}");
                    refused(texts::REFUSED);
                }
            }
        }
        Ok(result)
    }

    /// Takes invitations back that nobody answered.
    pub async fn uninvite(
        &self,
        client: &Arc<Client>,
        group: &Jid,
        chat: &str,
        users: &[String],
    ) -> Result<AdminResult> {
        let asked = self.named_in(chat, users, true)?;
        let people: Vec<Jid> = asked.iter().map(|(_, address)| address.clone()).collect();
        let answer = client.groups().revoke_request_code(group, &people).await.map_err(errors::refused)?;
        Ok(self.uninvited_apply(chat, &asked, &answer))
    }

    fn uninvited_apply(&self, chat: &str, asked: &[(String, Jid)], answer: &[ParticipantChangeResponse]) -> AdminResult {
        let mut result = AdminResult::default();
        for (user, code, _) in self.outcome(asked, answer) {
            match code {
                // The network may have forgotten it before.
                None | Some(404) => check("saving an invitation", self.store.drop_invitation(chat, &user)),
                Some(429) => result.refused.push((user, texts::TRY_LATER.to_string())),
                Some(_) => result.refused.push((user, texts::REFUSED.to_string())),
            }
        }
        self.page_changed(chat);
        result
    }

    // The link

    /// The link of a group, as far as it is known here.
    pub fn link_of(&self, chat: &str) -> Option<InviteLink> {
        let group = check("reading a group", self.store.group_row(chat));
        let url = format!("https://{HOST}{}", group.link?);
        Some(InviteLink { url, main: true, approval: group.approval == Some(true), ..InviteLink::default() })
    }

    pub fn link_apply(&self, chat: &str, link: &str) -> Result<AdminResult> {
        let Some(Door::Code(code)) = door(link) else { bail!("the network gave no link") };
        self.invited_by(chat, Some(&code));
        Ok(AdminResult { link: self.link_of(chat), ..AdminResult::default() })
    }

    // A new group

    /// Makes a group and returns it. Whoever could not be added is named in it,
    /// and may be invited.
    pub async fn new_group(&self, wanted: &Wanted<'_>) -> Result<String> {
        // All that may be wrong with it, before there is a group.
        let name = groups::subject(wanted.name)?;
        let about = groups::description(wanted.about.unwrap_or_default())?;
        let picture = match wanted.picture {
            Some(path) => Some(groups::picture(path).await?),
            None => None,
        };
        let client = self.online()?;
        let (mut people, mut without) = (Vec::new(), Vec::new());
        let asked = self.named_in("", wanted.members, false)?;
        for (user, address) in &asked {
            // The network makes no group with somebody whose number nobody
            // knows.
            if address.is_lid() && !matches!(client.get_lid_pn_entry(address).await, Ok(Some(_))) {
                without.push(user.clone());
            } else {
                people.push(GroupParticipantOptions::new(address.clone()));
            }
        }
        let refusals = Arc::new(Refusals::default());
        let made = {
            let _nodes = client.acquire_raw_node_forwarding();
            let _heard = client.subscribe_handler(refusals.clone());
            client.groups().create_group(creation(name.as_str(), wanted.settings, people)).await
        };
        let made = made.map_err(|e| errors::refused(Failure::from(e).of_something_new()))?;
        let refused = std::mem::take(&mut *lock(&refusals.0));
        let chat = self.created_apply(made.metadata, &asked, &refused, without)?;
        if let Some(group) = jid::parse(&chat) {
            if about.is_some() {
                let done = client.groups().set_description(&group, about, PreviousDescription::Absent).await;
                left_out("description", done);
            }
            if let Some(picture) = picture {
                left_out("picture", client.groups().set_profile_picture(&group, picture).await.map(drop));
            }
            // These two cannot be said while it is made.
            if wanted.settings.edit_info == Some(Who::Admins) {
                left_out("choice of who edits it", client.groups().set_locked(&group, true).await);
            }
            if wanted.settings.send == Some(Who::Admins) {
                left_out("choice of who writes", client.groups().set_announce(&group, true).await);
            }
            for changed in [Errand::Group(chat.clone()), Errand::Avatar { id: chat.clone(), changed: true }] {
                let _ = self.errands.send(changed);
            }
        }
        Ok(chat)
    }

    /// Takes in a group that was just made. `without`: those it was not even
    /// asked for.
    fn created_apply(
        &self,
        mut group: GroupMetadata,
        asked: &[(String, Jid)],
        refused: &[ParticipantChangeResponse],
        mut without: Vec<String>,
    ) -> Result<String> {
        // The answer lists them among the others.
        group.participants.retain(|p| !refused.iter().any(|r| r.jid == p.jid));
        group.participant_count = None;
        let chat = jid::bare(&group.id);
        self.metadata_apply(&group)?;
        self.update_chat(&chat, |_| {});
        let result = self.added_apply(&chat, asked, refused);
        without.extend(result.invite.into_iter().map(|c| c.id).chain(result.refused.into_iter().map(|(id, _)| id)));
        if !without.is_empty() {
            let now = now_ms();
            let line = ServiceLine {
                kind: "other".into(),
                targets: without.iter().map(|id| self.person(id)).collect(),
                text: texts::SOME_NOT_ADDED.into(),
                ..ServiceLine::default()
            };
            self.line(&chat, &format!("notice-added-{now}"), now, Content::Service(line));
        }
        Ok(chat)
    }

    // Joining

    /// What a group says of itself to whoever has its link.
    pub async fn look_at(&self, link: &str) -> Result<ChatInfo> {
        match door(link) {
            Some(Door::Code(code)) => {
                let group = self.online()?.groups().get_invite_info(&code).await.map_err(not_joined)?;
                Ok(self.seen_from_outside(&group))
            }
            Some(Door::Card(chat, id)) => {
                let (invite, _) = self.invite_in(&chat, &id)?;
                let group = invite.group_jid.as_deref().and_then(jid::parse).context("not a group")?;
                Ok(ChatInfo {
                    account: self.account.clone(),
                    chat: jid::bare(&group),
                    name: invite.group_name.unwrap_or_default(),
                    ..ChatInfo::default()
                })
            }
            None => Err(Refused(texts::INVITATION_OVER.into()).into()),
        }
    }

    fn seen_from_outside(&self, group: &GroupMetadata) -> ChatInfo {
        let chat = jid::bare(&group.id);
        let creator = group.creator.as_ref().map(|by| self.somebody(by, group.creator_pn.as_ref()));
        ChatInfo {
            account: self.account.clone(),
            name: group.subject.clone().unwrap_or_else(|| jid::fallback_name(&chat)),
            about: group.description.clone().filter(|text| !text.trim().is_empty()),
            created: group.creation_time.map(|s| in_ms(s as i64)),
            created_by: creator.map(|id| self.person(&id)),
            members: group.participant_count.or(Some(group.participants.len() as u32).filter(|n| *n > 0)),
            parent: group.parent_group_jid.as_ref().map(jid::bare),
            settings: ChatSettings { approval: Some(group.membership_approval), ..ChatSettings::default() },
            chat,
            ..ChatInfo::default()
        }
    }

    /// The invitation somebody sent in a message, and who that was, while it
    /// holds.
    fn invite_in(&self, chat: &str, id: &str) -> Result<(GroupInviteMessage, Jid)> {
        let over = || Error::from(Refused(texts::INVITATION_OVER.into()));
        let from = self.store.entry(chat, id)?.and_then(|e| jid::parse(&e.sender)).ok_or_else(over)?;
        let message = self.store.message(chat, id)?.ok_or_else(over)?;
        let invite = message.get_base_message().group_invite_message.as_option().cloned();
        Ok((invite.filter(|invite| !is_over(invite, now_ms())).ok_or_else(over)?, from))
    }

    /// Joins a group by its link or by an invitation, or asks to. Returns the
    /// chat.
    pub async fn join_group(&self, link: &str) -> Result<String> {
        match door(link) {
            Some(Door::Code(code)) => {
                let client = self.online()?;
                let joined = client.groups().join_with_invite_code(&code).await.map_err(not_joined)?;
                let name = match &joined {
                    // Nobody outside is told anything else of it.
                    JoinGroupResult::PendingApproval(_) => {
                        client.groups().get_invite_info(&code).await.ok().and_then(|group| group.subject)
                    }
                    JoinGroupResult::Joined(_) => None,
                };
                self.enter(&client, &joined, name).await
            }
            Some(Door::Card(chat, id)) => {
                let (invite, from) = self.invite_in(&chat, &id)?;
                let group = invite.group_jid.as_deref().and_then(jid::parse).context("not a group")?;
                let (code, end) = (invite.invite_code.unwrap_or_default(), invite.invite_expiration.unwrap_or(0));
                let client = self.online()?;
                let joined = client.groups().join_with_invite_v4(&group, &code, end, &from).await.map_err(not_joined)?;
                self.enter(&client, &joined, invite.group_name).await
            }
            None => Err(Refused(texts::INVITATION_OVER.into()).into()),
        }
    }

    async fn enter(&self, client: &Client, joined: &JoinGroupResult, name: Option<String>) -> Result<String> {
        let chat = self.entered(joined, name.as_deref())?;
        if matches!(joined, JoinGroupResult::Joined(_))
            && let Err(e) = self.fetch_group(client, &chat).await
        {
            // It is asked for again with everything else of a new chat.
            log::info!("[whatsapp] a group I joined says nothing of itself yet: {e:#}");
        }
        Ok(chat)
    }

    /// I am in a group now, or an admin has to let me in.
    fn entered(&self, joined: &JoinGroupResult, name: Option<&str>) -> Result<String> {
        let chat = jid::bare(joined.group_jid());
        let standing = match joined {
            JoinGroupResult::Joined(_) => Membership::Member,
            JoinGroupResult::PendingApproval(_) => Membership::Requested,
        };
        self.store.change_group(&chat, |group| {
            if group.standing != Some(standing) {
                (group.standing, group.role) = (Some(standing), Some(MemberRole::Member));
            }
        })?;
        if name.is_some() {
            self.store.set_group(&chat, name, None)?;
        }
        self.update_chat(&chat, |_| {});
        self.refresh_name(&chat);
        self.redescribe(&chat);
        Ok(chat)
    }
}

#[cfg(test)]
mod tests;
