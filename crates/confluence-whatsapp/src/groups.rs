//! Groups: who is in them, what is known of them, and changing both. What a
//! request changed and what the network tells of somebody else's change go
//! through the same functions, those without `async`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Error, Result, bail};
use confluence_core::backend::Refused;
use confluence_core::model::*;
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::GroupUpdate;
use whatsapp_rust::types::message::AddressingMode;
use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction as Did, GroupParticipantInfo};
use whatsapp_rust::{
    GroupDescription, GroupError, GroupMetadata, GroupOverview, GroupParticipant, GroupSubject, MemberAddMode,
    MemberLinkMode, MemberShareHistoryMode, ParticipantChangeResponse, ParticipantType, PreviousDescription,
};

use crate::background::Errand;
use crate::manage::in_ms;
use crate::shared::{Shared, check, now_ms};
use crate::store::{GroupRow, MemberRow, clean};
use crate::worker::Job;
use crate::{errors, jid, media, rights, texts};

/// What is known of a group is asked for again after this long, once somebody
/// looks at its page.
const AGE_MS: i64 = 3600 * 1000;
/// Letters of the name a member has in one group.
const TAG: usize = 30;
/// Messages of a person that go when they are taken out with them.
const TAKEN_BACK: u32 = 100;
/// They go one at a time, this far apart.
pub const BETWEEN: Duration = Duration::from_secs(1);

fn refusal(why: &str) -> Error {
    Refused(why.into()).into()
}

fn role_of(kind: Option<&ParticipantType>) -> MemberRole {
    match kind {
        Some(ParticipantType::SuperAdmin) => MemberRole::Owner,
        Some(ParticipantType::Admin) => MemberRole::Admin,
        _ => MemberRole::Member,
    }
}

/// The address among these that hides the number.
fn hidden(address: &Jid, other: Option<&Jid>) -> Option<String> {
    [Some(address), other].into_iter().flatten().find(|j| j.server.is_lid_family()).map(jid::bare)
}

pub fn subject(name: &str) -> Result<GroupSubject> {
    let name = clean(name).ok_or_else(|| refusal(texts::NAME_EMPTY))?;
    GroupSubject::new(name).map_err(|_| refusal(texts::TOO_LONG))
}

/// `None` for a text without words: that takes the description away.
pub fn description(text: &str) -> Result<Option<GroupDescription>> {
    let text = clean(text).map(GroupDescription::new).transpose();
    text.map_err(|_| refusal(texts::TOO_LONG))
}

fn label(tag: &str) -> Result<String> {
    let tag = tag.trim();
    if tag.chars().count() > TAG { Err(refusal(texts::TOO_LONG)) } else { Ok(tag.to_string()) }
}

/// Reads a picture for a group and makes it what WhatsApp keeps of one.
pub async fn picture(path: &Path) -> Result<Vec<u8>> {
    let bytes = tokio::fs::read(path).await.map_err(|_| refusal(texts::FILE_MISSING))?;
    let picture = tokio::task::spawn_blocking(move || media::group_picture(&bytes)).await?;
    picture.ok_or_else(|| refusal(texts::BAD_MEDIA))
}

/// Why somebody was not taken out, or did not become what they were to be.
fn unchanged(code: u16) -> &'static str {
    match code {
        404 => texts::GROUP_OVER,
        429 => texts::TRY_LATER,
        _ => texts::REFUSED,
    }
}

impl Shared {
    /// What somebody the network names by one address or by two is filed
    /// under.
    pub fn somebody(&self, address: &Jid, number: Option<&Jid>) -> String {
        let id = number.filter(|j| j.server.is_pn_family()).map_or_else(|| self.canonical(address), jid::bare);
        if self.is_me(&id) || self.is_me(&jid::bare(address)) { self.me().pn.unwrap_or(id) } else { id }
    }

    // What the network says of a group

    fn member_of(&self, p: &GroupParticipant) -> MemberRow {
        let details = p.details.as_deref();
        MemberRow {
            user: self.somebody(&p.jid, p.phone_number.as_ref()),
            lid: hidden(&p.jid, p.lid.as_ref()),
            role: role_of(Some(&p.participant_type)),
            tag: details.and_then(|d| d.participant_label.as_deref()).and_then(clean),
            joined: details.and_then(|d| d.join_time).map(|s| in_ms(s as i64)),
        }
    }

    /// Takes in all there is to know of a group.
    pub fn metadata_apply(&self, meta: &GroupMetadata) -> Result<()> {
        let (id, store) = (jid::bare(&meta.id), &self.store);
        let people: Vec<MemberRow> = meta.participants.iter().map(|p| self.member_of(p)).collect();
        let size = meta.participant_count.unwrap_or(0).max(people.len() as u32);
        store.set_group(&id, meta.subject.as_deref(), Some(size))?;
        store.set_addressing(&id, meta.addressing_mode == AddressingMode::Lid)?;
        store.set_timer(&id, meta.ephemeral.as_ref().and_then(|e| e.expiration).unwrap_or(0))?;
        let role = people.iter().find(|p| self.is_me(&p.user)).map(|p| p.role);
        let by = |address: &Option<Jid>, number: &Option<Jid>| {
            address.as_ref().or(number.as_ref()).map(|address| self.somebody(address, number.as_ref()))
        };
        let date = |seconds: Option<u64>| seconds.map(|s| in_ms(s as i64));
        store.change_group(&id, |group| {
            // The list does not name everybody in every group, so not being on
            // it says nothing.
            let outside = [Membership::Left, Membership::Removed, Membership::Requested];
            if role.is_some() || !group.standing.is_some_and(|standing| outside.contains(&standing)) {
                group.standing = Some(Membership::Member);
                group.role = role;
            }
            *group = GroupRow {
                locked: Some(meta.is_locked),
                announce: Some(meta.is_announcement),
                approval: Some(meta.membership_approval),
                all_add: Some(matches!(meta.member_add_mode, Some(MemberAddMode::AllMemberAdd))),
                admin_reports: Some(meta.allow_admin_reports),
                parent: meta.parent_group_jid.as_ref().map(jid::bare),
                community: Some(meta.is_parent_group),
                announcements: Some(meta.is_default_sub_group),
                ended: Some(meta.is_suspended),
                description: meta.description.as_deref().and_then(clean),
                description_id: meta.description_id.clone(),
                description_by: by(&meta.description_owner, &meta.description_owner_pn),
                description_ts: date(meta.description_time),
                creator: by(&meta.creator, &meta.creator_pn),
                created: date(meta.creation_time),
                all_link: Some(matches!(meta.member_link_mode, Some(MemberLinkMode::AllMemberLink))),
                all_share: Some(matches!(meta.member_share_history_mode, Some(MemberShareHistoryMode::AllMemberShare))),
                history_for_new: Some(meta.has_group_history),
                no_many_forwards: Some(meta.no_frequently_forwarded),
                limited_sharing: Some(meta.is_limit_sharing_enabled),
                general: Some(meta.is_general_chat),
                hidden: Some(meta.is_hidden_group),
                ..std::mem::take(group)
            };
        })?;
        store.set_members(&id, &people, !meta.has_missing_participant_identification && !people.is_empty())?;
        store.set_group_checked(&id, now_ms())?;
        for (p, person) in meta.participants.iter().zip(&people) {
            self.learn_business(&person.user, None, p.username.as_deref());
        }
        self.refresh_name(&id);
        self.redescribe(&id);
        self.count_members(&id);
        self.page_changed(&id);
        let mut pairs = Vec::new();
        for p in &meta.participants {
            let others = [&p.phone_number, &p.lid].into_iter().flatten();
            pairs.extend(others.filter_map(|other| jid::lid_pair(&p.jid, other)));
        }
        if !pairs.is_empty() {
            // Joining chats has to happen in order with their messages.
            let _ = self.jobs.try_send(Job::Learned(pairs));
        }
        Ok(())
    }

    /// Asks for all there is to know of a group. The library's error comes as
    /// it is.
    pub async fn fetch_group(&self, client: &Client, id: &str) -> Result<()> {
        let jid = jid::parse(id).context("not a group")?;
        match client.groups().fetch_metadata(&jid).await {
            // Only those inside are told, and I may still be waiting to get in.
            Err(e) if errors::is_outside(&e) => {
                if self.store.group_row(id)?.standing != Some(Membership::Requested) {
                    self.outside(id, Membership::Left);
                }
                self.store.set_group_checked(id, now_ms())
            }
            meta => self.metadata_apply(&meta?),
        }
    }

    /// The same when somebody looks at a group, unless it was done not long
    /// ago. Returns whether it was asked for.
    pub async fn freshen(&self, id: &str) -> Result<bool> {
        let inside = matches!(self.facts(id).membership, Membership::Member);
        let fresh = self.store.group_checked(id)?.is_some_and(|at| now_ms() - at < AGE_MS);
        if !inside || fresh {
            return Ok(false);
        }
        let client = self.online()?;
        self.fetch_group(&client, id).await.map(|()| true)
    }

    /// Takes in the list of the groups I am in, which has the ones that no
    /// history told of.
    pub fn overview_apply(&self, groups: &[GroupOverview]) {
        let look = |id: &str| {
            let _ = self.errands.send(Errand::Group(id.to_string()));
        };
        for g in groups {
            let id = jid::bare(&g.id);
            let (_, size) = check("reading a group", self.store.group(&id));
            let row = check("reading a group", self.store.group_row(&id));
            check("saving a group", self.store.set_group(&id, g.subject.as_deref(), g.participant_count));
            let changed = self.store.change_group(&id, |group| {
                group.parent = g.parent_group_jid().map(jid::bare);
                group.community = Some(g.is_parent_group());
                group.announcements = Some(g.is_default_sub_group());
                group.general = Some(g.is_general_chat());
            });
            check("saving a group", changed);
            let deleted = check("reading a chat", self.store.chat(&id)).cleared_ts.is_some();
            if self.host.get_chat(&self.account, &id).is_some() {
                self.refresh_name(&id);
                self.redescribe(&id);
                // Being on the list, I was let in or came back.
                let outside = [Membership::Left, Membership::Removed, Membership::Requested];
                let outside = row.standing.is_some_and(|standing| outside.contains(&standing));
                if outside || (size.is_some() && g.participant_count.is_some_and(|count| Some(count) != size)) {
                    look(&id);
                }
            } else if !g.is_parent_group() && !deleted {
                // Making it asks for the rest.
                self.update_chat(&id, |_| {});
            }
        }
        // I left these, or was taken out, while nobody was here to hear it.
        for id in check("reading chats", self.store.chats()) {
            let listed = groups.iter().any(|g| jid::bare(&g.id) == id);
            if jid::kind(&id) == ChatKind::Group && !listed && self.facts(&id).membership == Membership::Member {
                look(&id);
            }
        }
    }

    // Who comes, goes and rises

    /// The people a notification is about.
    fn people(&self, list: &[GroupParticipantInfo]) -> Vec<MemberRow> {
        list.iter()
            .map(|p| MemberRow {
                user: self.somebody(&p.jid, p.phone_number.as_ref()),
                lid: hidden(&p.jid, p.lid.as_ref()),
                joined: p.join_time.map(|s| in_ms(s as i64)),
                ..MemberRow::default()
            })
            .collect()
    }

    /// People came into a group. Where it is not known who is in it there is
    /// only their number to change, and that once, when the network tells it.
    pub fn came(&self, chat: &str, people: Vec<MemberRow>, told: bool) {
        let known = check("reading the members", self.store.members(chat));
        let new: Vec<_> = people.into_iter().filter(|p| !known.iter().any(|k| k.user == p.user)).collect();
        if !known.is_empty() {
            check("saving the members", self.store.set_members(chat, &new, false));
        }
        self.resized(chat, new.len() as i64, !known.is_empty() || told);
    }

    /// People are no longer in a group.
    pub fn went(&self, chat: &str, people: &[String], why: &str, ts: Timestamp, told: bool) {
        let known = check("reading the members", self.store.members(chat));
        let gone = people.iter().filter(|p| known.is_empty() || known.iter().any(|k| k.user == **p)).count();
        if !known.is_empty() {
            check("saving the members", self.store.drop_members(chat, people, why, ts));
        }
        self.resized(chat, -(gone as i64), !known.is_empty() || told);
    }

    fn resized(&self, chat: &str, change: i64, sure: bool) {
        if sure {
            check("resizing a group", self.store.resize_group(chat, change));
            self.count_members(chat);
            self.redescribe(chat);
            self.page_changed(chat);
        } else {
            let _ = self.errands.send(Errand::Group(chat.to_string()));
        }
    }

    /// People became admins, or are none any more. Whoever made the group
    /// stays what they are.
    pub fn raised(&self, chat: &str, people: &[String], role: MemberRole) {
        for user in people {
            let known = check("reading the members", self.store.member(chat, user));
            if known.is_none_or(|m| m.role != MemberRole::Owner) {
                check("saving the members", self.store.set_role(chat, user, role));
            }
        }
        if people.iter().any(|user| self.is_me(user)) {
            let changed = self.store.change_group(chat, |group| {
                if group.role != Some(MemberRole::Owner) {
                    group.role = Some(role);
                }
            });
            check("saving a group", changed);
        }
        self.redescribe(chat);
        self.page_changed(chat);
    }

    /// Somebody wrote what a group is about.
    fn described(&self, chat: &str, text: Option<&str>, id: Option<&str>, by: Option<String>, ts: Timestamp) {
        let changed = self.store.change_group(chat, |group| {
            group.description = text.and_then(clean);
            group.description_id = id.map(str::to_string);
            (group.description_by, group.description_ts) = (by, Some(ts));
        });
        check("saving a group", changed);
        self.page_changed(chat);
    }

    /// The code of the invitation to a group, or that the one there was is
    /// worth nothing any more.
    pub fn invited_by(&self, chat: &str, code: Option<&str>) {
        check("saving a group", self.store.change_group(chat, |group| group.link = code.map(str::to_string)));
        self.page_changed(chat);
    }

    /// What a change of a group means for me and for what I may do there.
    /// Returns whether it is me who left.
    pub fn regroup(&self, chat: &str, g: &GroupUpdate) -> bool {
        let ts = g.timestamp.as_millis();
        let author = g.participant.as_ref().or(g.participant_pn.as_ref());
        let author = author.map(|by| self.somebody(by, g.participant_pn.as_ref()));
        let users = |list: &[GroupParticipantInfo]| self.people(list).into_iter().map(|p| p.user).collect::<Vec<_>>();
        let names_me = |users: &[String]| users.iter().any(|user| self.is_me(user));
        let ask = || {
            let _ = self.errands.send(Errand::Group(chat.to_string()));
        };
        let change = |change: &dyn Fn(&mut GroupRow)| {
            check("saving a group", self.store.change_group(chat, change));
        };
        match &*g.action {
            Did::Add { participants, .. } => {
                if names_me(&users(participants)) {
                    change(&|group| {
                        group.standing = Some(Membership::Member);
                        group.role = Some(MemberRole::Member);
                    });
                    // What it is like by now.
                    ask();
                }
                self.came(chat, self.people(participants), true);
            }
            Did::Remove { participants, .. } => {
                let gone = users(participants);
                let alone = author.as_ref().is_some_and(|by| gone == [by.clone()]);
                self.went(chat, &gone, if alone { "left" } else { "removed" }, ts, true);
                if names_me(&gone) {
                    let by_me = author.as_deref().is_some_and(|by| self.is_me(by));
                    self.outside(chat, if by_me { Membership::Left } else { Membership::Removed });
                    return by_me;
                }
            }
            Did::Promote { participants, .. } => self.raised(chat, &users(participants), MemberRole::Admin),
            Did::Demote { participants, .. } => self.raised(chat, &users(participants), MemberRole::Member),
            // Somebody is in it under another address now.
            Did::Modify { .. } | Did::ChangeNumber { .. } => ask(),
            Did::Description { id, description, .. } => {
                self.described(chat, description.as_deref(), Some(id), author, ts);
            }
            Did::Invite { code, .. } => self.invited_by(chat, Some(code)),
            Did::RevokeInvite => self.invited_by(chat, None),
            Did::RevokedMembershipRequests { participants, .. } => {
                let me = participants.iter().any(|p| self.is_me(&self.somebody(p, None)));
                if me && self.facts(chat).membership == Membership::Requested {
                    self.outside(chat, Membership::Left);
                }
            }
            Did::Announce => change(&|group| group.announce = Some(true)),
            Did::NotAnnounce => change(&|group| group.announce = Some(false)),
            Did::Locked { .. } => change(&|group| group.locked = Some(true)),
            Did::Unlocked => change(&|group| group.locked = Some(false)),
            Did::MembershipApprovalMode { enabled, .. } => change(&|group| group.approval = Some(*enabled)),
            Did::MemberAddMode { mode, .. } => change(&|group| group.all_add = Some(mode == "all_member_add")),
            Did::NoFrequentlyForwarded => change(&|group| group.no_many_forwards = Some(true)),
            Did::FrequentlyForwardedOk => change(&|group| group.no_many_forwards = Some(false)),
            Did::LimitSharingEnabled { .. } => change(&|group| group.limited_sharing = Some(true)),
            Did::AllowAdminReports => change(&|group| group.admin_reports = Some(true)),
            Did::NotAllowAdminReports => change(&|group| group.admin_reports = Some(false)),
            Did::Suspended | Did::Delete { .. } => change(&|group| group.ended = Some(true)),
            Did::Unsuspended => change(&|group| group.ended = Some(false)),
            _ => {}
        }
        false
    }

    // What is done from here

    /// The addresses of people of a group, as it names them, each beside what
    /// they are filed under. `inside`: they are in it already.
    pub fn named_in(&self, chat: &str, users: &[String], inside: bool) -> Result<Vec<(String, Jid)>> {
        let hides = inside && self.store.addressing(chat)? == Some(true);
        users
            .iter()
            .map(|user| {
                let id = self.somebody(&jid::parse(user).context("not somebody on WhatsApp")?, None);
                let lid = if hides { self.store.member(chat, &id)?.and_then(|m| m.lid) } else { None };
                let lid = lid.or_else(|| self.store.lid_of(&id).filter(|_| hides));
                let address = jid::parse(lid.as_deref().unwrap_or(&id)).context("not somebody on WhatsApp")?;
                Ok((id, address))
            })
            .collect()
    }

    /// Whom each part of an answer is about, with the code of a refusal.
    pub fn outcome<'a>(
        &self,
        asked: &[(String, Jid)],
        answer: &'a [ParticipantChangeResponse],
    ) -> Vec<(String, Option<u16>, &'a ParticipantChangeResponse)> {
        let whose = |p: &ParticipantChangeResponse| {
            let names = |address: &Jid| *address == p.jid || Some(address) == p.phone_number.as_ref();
            let known = asked.iter().find(|(_, address)| names(address));
            known.map_or_else(|| self.somebody(&p.jid, p.phone_number.as_ref()), |(id, _)| id.clone())
        };
        let code = |p: &ParticipantChangeResponse| {
            let code = p.error.as_ref().map(|code| code.parse().unwrap_or(0));
            code.filter(|code| *code != 200)
        };
        answer.iter().map(|p| (whose(p), code(p), p)).collect()
    }

    /// Splits an answer into those who are now what they were to be and the
    /// others, each with the reason.
    fn split(&self, asked: &[(String, Jid)], answer: &[ParticipantChangeResponse]) -> (Vec<String>, AdminResult) {
        let (mut done, mut result) = (Vec::new(), AdminResult::default());
        for (user, code, _) in self.outcome(asked, answer) {
            match code {
                None => done.push(user),
                Some(code) => result.refused.push((user, unchanged(code).to_string())),
            }
        }
        (done, result)
    }

    /// Changes a group. What has to be sent as a message is not done here.
    pub async fn administer(&self, chat: &str, action: &AdminAction) -> Result<AdminResult> {
        let group = jid::parse(chat).filter(|_| jid::kind(chat) == ChatKind::Group).context("not a group")?;
        let client = self.online()?;
        let groups = client.groups();
        match action {
            AdminAction::Rename { name } => {
                let subject = subject(name)?;
                let name = subject.as_str().to_string();
                groups.set_subject(&group, subject).await.map_err(errors::refused)?;
                self.renamed_to(chat, &name);
            }
            AdminAction::Describe { text } => {
                let text = description(text)?;
                self.describe_group(&client, &group, text.clone()).await.map_err(errors::refused)?;
                let text = text.as_ref().map(|text| text.as_str());
                // Its new name on the network comes with the notification.
                self.described(chat, text, None, self.me().pn, now_ms());
            }
            AdminAction::Picture { path } => {
                let done = match path {
                    Some(path) => groups.set_profile_picture(&group, picture(Path::new(path)).await?).await,
                    None => groups.remove_profile_picture(&group).await,
                };
                done.map_err(errors::refused)?;
                let _ = self.errands.send(Errand::Avatar { id: chat.to_string(), changed: true });
            }
            AdminAction::Remove { users, .. } => {
                let asked = self.named_in(chat, users, true)?;
                let people: Vec<Jid> = asked.iter().map(|(_, address)| address.clone()).collect();
                let answer = groups.remove_participants(&group, &people).await.map_err(errors::refused)?;
                let (gone, result) = self.split(&asked, &answer);
                self.went(chat, &gone, "removed", now_ms(), false);
                return Ok(result);
            }
            AdminAction::Role { user, role, tag, .. } => {
                let asked = self.named_in(chat, std::slice::from_ref(user), true)?;
                let id = &asked[0].0;
                let known = self.store.member(chat, id)?.map(|m| m.role);
                let is = if self.is_me(id) { self.store.group_row(chat)?.role.or(known) } else { known };
                match (tag, role) {
                    (Some(tag), role) if self.is_me(id) && is.is_none_or(|is| is == *role) => {
                        let tag = label(tag)?;
                        groups.update_member_label(&group, tag.clone()).await.map_err(errors::refused)?;
                        self.tagged(chat, id, Some(&tag));
                    }
                    (_, MemberRole::Owner) => return Err(refusal(texts::CREATOR_STAYS)),
                    _ if is == Some(MemberRole::Owner) => return Err(refusal(texts::CREATOR_STAYS)),
                    (_, MemberRole::Admin | MemberRole::Member) => {
                        let people = [asked[0].1.clone()];
                        let answer = match role {
                            MemberRole::Admin => groups.promote_participants(&group, &people).await,
                            _ => groups.demote_participants(&group, &people).await,
                        };
                        let (done, result) = self.split(&asked, &answer.map_err(errors::refused)?);
                        self.raised(chat, &done, *role);
                        return Ok(result);
                    }
                    _ => bail!("nobody is that in a group"),
                }
            }
            AdminAction::Add { users, history } => return self.add_people(&client, &group, chat, users, *history).await,
            AdminAction::Uninvite { users } => return self.uninvite(&client, &group, chat, users).await,
            AdminAction::MainLink { reset } => {
                let link = groups.get_invite_link(&group, *reset).await.map_err(errors::refused)?;
                return self.link_apply(chat, &link);
            }
            AdminAction::Links | AdminAction::Link { .. } => return Err(refusal(texts::ONE_LINK)),
            _ => bail!("this is not supported here"),
        }
        Ok(AdminResult::default())
    }

    /// Writes what a group is about in place of what the network has, which
    /// may be another text by now.
    async fn describe_group(
        &self,
        client: &Arc<Client>,
        group: &Jid,
        text: Option<GroupDescription>,
    ) -> Result<(), GroupError> {
        let known = check("reading a group", self.store.group_row(&jid::bare(group))).description_id;
        let before = known.as_deref().map_or(PreviousDescription::Resolve, PreviousDescription::Id);
        match client.groups().set_description(group, text.clone(), before).await {
            Err(GroupError::DescriptionConflict) => {
                client.groups().set_description(group, text, PreviousDescription::Resolve).await
            }
            done => done,
        }
    }

    /// A group has another name.
    pub fn renamed_to(&self, chat: &str, name: &str) {
        check("renaming a group", self.store.set_group(chat, Some(name), None));
        self.refresh_name(chat);
        self.page_changed(chat);
    }

    /// What somebody is called in a group changed.
    pub fn tagged(&self, chat: &str, user: &str, tag: Option<&str>) {
        if check("saving the members", self.store.set_tag(chat, user, tag.and_then(clean).as_deref())) {
            self.page_changed(chat);
        }
    }

    /// Those who are out of a group after an answer. A refusal, or no word at
    /// all, says that somebody is still in it.
    pub fn taken_out(&self, chat: &str, users: &[String], answer: &AdminResult) -> Result<Vec<String>> {
        let mut gone = Vec::new();
        for user in users.iter().filter_map(|user| jid::parse(user)) {
            let user = self.somebody(&user, None);
            let refused = answer.refused.iter().any(|(refused, _)| *refused == user);
            if !refused && self.store.member(chat, &user)?.is_none() {
                gone.push(user);
            }
        }
        Ok(gone)
    }

    /// Deletes for everybody what people who were taken out wrote lately.
    /// `delete`: deletes one message.
    pub async fn take_back<F: Future<Output = Result<()>>>(
        &self,
        chat: &str,
        people: &[String],
        between: Duration,
        delete: impl Fn(String) -> F,
    ) -> Result<Vec<(String, String)>> {
        let since = now_ms() - i64::from(rights::DELETE_WINDOW) * 1000;
        let (mut refused, mut tried, mut stopped) = (Vec::new(), false, false);
        for user in people {
            let from: Vec<String> = [user.clone()].into_iter().chain(self.store.lid_of(user)).collect();
            let mut left = false;
            for m in self.store.written_since(chat, &from, since, TAKEN_BACK)? {
                // Asked too much, the network is asked nothing more: the
                // account could pay for it.
                if stopped {
                    break;
                }
                if std::mem::replace(&mut tried, true) {
                    tokio::time::sleep(between).await;
                }
                if let Err(e) = delete(m.id).await {
                    log::info!("[whatsapp] a message of somebody taken out stays: {e:#}");
                    (left, stopped) = (true, errors::is_limit(&e));
                }
            }
            left |= !self.store.written_since(chat, &from, since, 1)?.is_empty();
            if left {
                refused.push((user.clone(), texts::MESSAGES_STAY.to_string()));
            }
        }
        Ok(refused)
    }
}

#[cfg(test)]
pub mod tests;
