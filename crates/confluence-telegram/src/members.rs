//! Who is in a group or channel, what each of them is there and may do.
//!
//! A basic group comes with all its people, and is looked through here. Of a
//! larger one the server gives a page at a time, to whoever may see it, and
//! nothing here ever asks for all of them.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use confluence_core::backend::{MemberPage, Refused};
use confluence_core::model::{Member, MemberFilter, MemberRole, right as name};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::info::{self, Full};
use crate::link::{Link, Pauses};
use crate::peers::{self, Kind, Peer, ban, flag, forbids, right};
use crate::shared::{Shared, now_ms};
use crate::{caps, contacts, errors, focus, media, words};

/// How old what is known of a chat may be when somebody opens its page.
pub const PAGE_AGE: Duration = Duration::from_secs(5 * 60);
/// The most people of one page.
pub const MOST: u32 = 200;

// The names of rights

const ADMIN: [(&str, u32); 12] = [
    (name::CHANGE_INFO, right::CHANGE_INFO),
    (name::DELETE_MESSAGES, right::DELETE),
    (name::BAN, right::BAN),
    (name::INVITE, right::INVITE),
    (name::PIN, right::PIN),
    (name::ADD_ADMINS, right::ADD_ADMINS),
    (name::POST, right::POST),
    (name::EDIT_POSTS, right::EDIT),
    (name::TOPICS, right::TOPICS),
    (name::CALLS, right::CALLS),
    (name::ANONYMOUS, right::ANONYMOUS),
    (name::TAGS, right::RANKS),
];

/// What a member may do, and the bans that take it away.
const MEMBER: [(&str, u32); 11] = [
    (name::SEND_TEXT, ban::PLAIN),
    (name::SEND_MEDIA, ban::PHOTOS | ban::VIDEOS),
    (name::SEND_STICKERS, ban::STICKERS | ban::GIFS),
    (name::SEND_VOICE, ban::VOICES | ban::ROUND),
    (name::SEND_FILES, ban::FILES | ban::AUDIOS),
    (name::SEND_POLLS, ban::POLLS),
    (name::SEND_LINKS, ban::LINKS),
    (name::REACT, ban::REACTIONS),
    (name::CHANGE_INFO, ban::CHANGE_INFO),
    (name::INVITE, ban::INVITE),
    (name::PIN, ban::PIN),
];

/// The names of an admin's rights.
pub fn admin_names(bits: u32) -> Vec<String> {
    ADMIN.iter().filter(|(_, bit)| bits & bit != 0).map(|(name, _)| name.to_string()).collect()
}

/// The other way round. A name that means nothing here is left out.
pub fn admin_bits(names: &[String]) -> u32 {
    ADMIN.iter().filter(|(name, _)| names.iter().any(|n| n == name)).fold(0, |bits, (_, bit)| bits | bit)
}

/// The admin's rights that have a name here. The others are never touched.
pub fn named_admin_bits() -> u32 {
    ADMIN.iter().fold(0, |bits, (_, bit)| bits | bit)
}

/// What these bans take away.
pub fn taken(bans: u32) -> Vec<String> {
    MEMBER.iter().filter(|(_, bits)| forbids(Some(bans), *bits)).map(|(name, _)| name.to_string()).collect()
}

/// What they leave.
pub fn left(bans: u32) -> Vec<String> {
    MEMBER.iter().filter(|(_, bits)| !forbids(Some(bans), *bits)).map(|(name, _)| name.to_string()).collect()
}

/// The bans that take one thing away, with what goes with it: games and the
/// results of bots have no name of their own.
fn bans_of(right: &str) -> u32 {
    let bits = MEMBER.iter().find(|(name, _)| *name == right).map_or(0, |(_, bits)| *bits);
    if right == name::SEND_STICKERS { bits | ban::GAMES | ban::INLINE } else { bits }
}

/// The bans that leave no more than this.
pub fn bans_but(allowed: &[String]) -> u32 {
    let taken = MEMBER.iter().filter(|(name, _)| allowed.iter().all(|a| a != name));
    taken.fold(0, |bans, (name, _)| bans | bans_of(name))
}

/// These bans with one thing given or taken. What is as asked already stays
/// the way it is, however it was written.
pub fn with(bans: u32, right: &str, allowed: bool) -> u32 {
    let bits = bans_of(right);
    if bits == 0 || forbids(Some(bans), bits) != allowed {
        return bans;
    }
    let bans = spread(bans);
    if allowed { bans & !bits } else { bans | bits }
}

/// The same bans without the wide ones, which would go on forbidding what is
/// given back.
fn spread(bans: u32) -> u32 {
    let narrow = [
        ban::STICKERS,
        ban::GIFS,
        ban::GAMES,
        ban::INLINE,
        ban::LINKS,
        ban::POLLS,
        ban::PHOTOS,
        ban::VIDEOS,
        ban::ROUND,
        ban::AUDIOS,
        ban::VOICES,
        ban::FILES,
        ban::PLAIN,
    ];
    let wide = bans & (ban::SEND | ban::MEDIA);
    if wide == 0 {
        return bans;
    }
    narrow.iter().filter(|bit| forbids(Some(wide), **bit)).fold(bans & !wide, |bans, bit| bans | bit)
}

// Members

fn some(text: &Option<String>) -> Option<String> {
    text.clone().filter(|t| !t.is_empty())
}

fn ms(at: i32) -> Option<i64> {
    (at > 0).then(|| i64::from(at) * 1000)
}

/// Somebody, without what he is there.
pub fn person(shared: &Shared, id: i64) -> Member {
    let peer = shared.peer(id).unwrap_or_else(|| Peer { id, name: shared.person(id), ..Peer::default() });
    let told = caps::has_presence(shared, &peer) && !peer.is(flag::DELETED);
    Member {
        id: id.to_string(),
        avatar: media::avatar(shared, &peer),
        me: id == shared.me(),
        detail: contacts::address_of(&peer),
        contact: peer.is(flag::CONTACT),
        presence: peer.status.filter(|_| told).map(|s| focus::presence(s, now_ms())),
        name: peer.name,
        ..Member::default()
    }
}

/// Same, for a role with its tag.
fn as_role(shared: &Shared, id: i64, role: MemberRole, tag: &Option<String>) -> Member {
    let admin = matches!(role, MemberRole::Owner | MemberRole::Admin);
    Member { role, admin, tag: some(tag), ..person(shared, id) }
}

/// Somebody in a supergroup or channel, or kept out of it.
pub fn member(shared: &Shared, participant: &tl::enums::ChannelParticipant) -> Member {
    use tl::enums::ChannelParticipant as P;
    match participant {
        P::Participant(p) => as_role(shared, p.user_id, MemberRole::Member, &p.rank),
        P::ParticipantSelf(p) => as_role(shared, p.user_id, MemberRole::Member, &p.rank),
        P::Creator(p) => Member {
            rights: admin_names(peers::admin_bits(&p.admin_rights)),
            ..as_role(shared, p.user_id, MemberRole::Owner, &p.rank)
        },
        P::Admin(p) => Member {
            rights: admin_names(peers::admin_bits(&p.admin_rights)),
            ..as_role(shared, p.user_id, MemberRole::Admin, &p.rank)
        },
        P::Banned(p) => {
            let (bans, until) = peers::bans(&p.banned_rights);
            let out = forbids(Some(bans), ban::VIEW);
            let role = if out { MemberRole::Banned } else { MemberRole::Restricted };
            Member {
                rights: if out { Vec::new() } else { taken(bans) },
                until: until.and_then(ms),
                ..as_role(shared, peers::of(&p.peer), role, &p.rank)
            }
        }
        P::Left(p) => as_role(shared, peers::of(&p.peer), MemberRole::Left, &None),
    }
}

/// Somebody in a basic group.
fn of_group(shared: &Shared, participant: &tl::enums::ChatParticipant) -> Member {
    use tl::enums::ChatParticipant as P;
    match participant {
        P::Participant(p) => as_role(shared, p.user_id, MemberRole::Member, &p.rank),
        P::Creator(p) => as_role(shared, p.user_id, MemberRole::Owner, &p.rank),
        P::Admin(p) => as_role(shared, p.user_id, MemberRole::Admin, &p.rank),
    }
}

/// The owner first, then the admins, then the others, each by name.
pub fn sort(members: &mut [Member]) {
    let rank = |m: &Member| match m.role {
        MemberRole::Owner => 0,
        MemberRole::Admin => 1,
        _ => 2,
    };
    members.sort_by_cached_key(|m| (rank(m), contacts::fold(&m.name), m.id.clone()));
}

/// Everybody in a basic group, in order; `None` when the server does not say.
pub fn all_of_group(shared: &Shared, full: &tl::types::ChatFull) -> Option<Vec<Member>> {
    let tl::enums::ChatParticipants::Participants(all) = &full.participants else { return None };
    let mut members: Vec<Member> = all.participants.iter().map(|p| of_group(shared, p)).collect();
    sort(&mut members);
    Some(members)
}

// A page of them

/// Which people of a basic group are asked for.
fn among(shared: &Shared, member: &Member, query: &str, filter: MemberFilter) -> bool {
    let kind = match filter {
        MemberFilter::All => true,
        MemberFilter::Admins => member.admin,
        MemberFilter::Contacts => member.contact,
        MemberFilter::Bots => member.id.parse().ok().and_then(|id| shared.peer(id)).is_some_and(|p| p.bot),
        // There is no such thing in a basic group.
        MemberFilter::Restricted | MemberFilter::Banned | MemberFilter::Requested | MemberFilter::Past => false,
    };
    kind && is_called(member, query)
}

fn is_called(member: &Member, query: &str) -> bool {
    let asked = contacts::fold(query.trim());
    let detail = member.detail.as_deref().unwrap_or_default().to_lowercase();
    contacts::fold(&member.name).contains(&asked) || detail.contains(&asked)
}

/// Where a page starts, as the one before it said.
fn start(cursor: Option<&str>) -> Result<i32> {
    let number = |cursor: &str| cursor.parse().ok().filter(|n| *n >= 0);
    cursor.map_or(Some(0), number).context(Refused(words::NOT_ACCEPTED.into()))
}

fn cut(members: Vec<Member>, start: i32, limit: u32) -> MemberPage {
    let (total, from) = (members.len(), start as usize);
    let page: Vec<Member> = members.into_iter().skip(from).take(limit as usize).collect();
    let next = from + page.len();
    MemberPage { members: page, next: (next < total).then(|| next.to_string()), total: Some(total as u32) }
}

/// What to ask for, where the server can look for it.
fn wanted(filter: MemberFilter, query: &str) -> Option<tl::enums::ChannelParticipantsFilter> {
    use tl::enums::ChannelParticipantsFilter as F;
    let q = query.trim().to_string();
    Some(match filter {
        MemberFilter::All if q.is_empty() => F::ChannelParticipantsRecent,
        MemberFilter::All => tl::types::ChannelParticipantsSearch { q }.into(),
        MemberFilter::Admins => F::ChannelParticipantsAdmins,
        MemberFilter::Bots => F::ChannelParticipantsBots,
        MemberFilter::Restricted => tl::types::ChannelParticipantsBanned { q }.into(),
        MemberFilter::Banned => tl::types::ChannelParticipantsKicked { q }.into(),
        MemberFilter::Contacts => tl::types::ChannelParticipantsContacts { q }.into(),
        MemberFilter::Requested | MemberFilter::Past => return None,
    })
}

pub fn list_request(
    channel: tl::enums::InputChannel,
    filter: tl::enums::ChannelParticipantsFilter,
    offset: i32,
    limit: u32,
) -> channels::GetParticipants {
    channels::GetParticipants { channel, filter, offset, limit: limit.clamp(1, MOST) as i32, hash: 0 }
}

/// A page of the server's. One shorter than asked is the last.
pub fn take_list(
    shared: &Shared,
    asked: &channels::GetParticipants,
    answer: &tl::enums::channels::ChannelParticipants,
) -> MemberPage {
    let tl::enums::channels::ChannelParticipants::Participants(page) = answer else { return MemberPage::default() };
    shared.learn(&page.users, &page.chats);
    let members: Vec<Member> = page.participants.iter().map(|p| member(shared, p)).collect();
    let next = asked.offset + members.len() as i32;
    let more = members.len() as i32 == asked.limit && next < page.count;
    MemberPage { members, next: more.then(|| next.to_string()), total: u32::try_from(page.count).ok() }
}

/// Of those who asked to join: a cursor has the time of the last one and who
/// it was.
fn waiting_request(
    shared: &Shared,
    chat: i64,
    query: &str,
    cursor: Option<&str>,
    limit: u32,
) -> Result<messages::GetChatInviteImporters> {
    let last = match cursor {
        Some(cursor) => {
            let parts = cursor.split_once(':').and_then(|(at, who)| Some((at.parse().ok()?, who.parse().ok()?)));
            Some(parts.context(Refused(words::NOT_ACCEPTED.into()))?)
        }
        None => None,
    };
    let last_user = last.and_then(|(_, who): (i32, i64)| shared.peer(who)?.input_user());
    Ok(messages::GetChatInviteImporters {
        requested: true,
        subscription_expired: false,
        peer: shared.input(chat)?,
        link: None,
        q: Some(query.trim().to_string()).filter(|q| !q.is_empty()),
        offset_date: last.map_or(0, |(at, _)| at),
        offset_user: last_user.unwrap_or(tl::enums::InputUser::Empty),
        limit: limit.clamp(1, MOST) as i32,
    })
}

fn take_waiting(shared: &Shared, limit: i32, answer: &tl::enums::messages::ChatInviteImporters) -> MemberPage {
    let tl::enums::messages::ChatInviteImporters::Importers(page) = answer;
    shared.learn(&page.users, &[]);
    let last = page.importers.last().filter(|_| page.importers.len() as i32 == limit);
    let next = last.map(|tl::enums::ChatInviteImporter::Importer(i)| format!("{}:{}", i.date, i.user_id));
    let one = |tl::enums::ChatInviteImporter::Importer(i): &tl::enums::ChatInviteImporter| Member {
        when: ms(i.date),
        ..as_role(shared, i.user_id, MemberRole::Requested, &None)
    };
    MemberPage { members: page.importers.iter().map(one).collect(), next, total: u32::try_from(page.count).ok() }
}

/// Who left or was removed is in the log of the admins, for two days.
fn past_request(shared: &Shared, chat: i64, cursor: Option<&str>, limit: u32) -> Result<Option<channels::GetAdminLog>> {
    let admin = shared.peer(chat).is_some_and(|p| p.is_admin() && !p.is_out());
    let Some(channel) = shared.input_channel(chat)?.filter(|_| admin) else { return Ok(None) };
    let before = cursor.map_or(Some(0), |cursor| cursor.parse().ok());
    let events = tl::types::ChannelAdminLogEventsFilter {
        join: false,
        leave: true,
        invite: false,
        ban: true,
        unban: false,
        kick: true,
        unkick: false,
        promote: false,
        demote: false,
        info: false,
        settings: false,
        pinned: false,
        edit: false,
        delete: false,
        group_call: false,
        invites: false,
        send: false,
        forums: false,
        sub_extend: false,
        edit_rank: false,
    };
    Ok(Some(channels::GetAdminLog {
        channel,
        q: String::new(),
        events_filter: Some(events.into()),
        admins: None,
        max_id: before.context(Refused(words::NOT_ACCEPTED.into()))?,
        min_id: 0,
        limit: limit.clamp(1, 100) as i32,
    }))
}

fn take_past(shared: &Shared, limit: i32, query: &str, answer: &tl::enums::channels::AdminLogResults) -> MemberPage {
    use tl::enums::ChannelAdminLogEventAction as A;
    let tl::enums::channels::AdminLogResults::Results(log) = answer;
    shared.learn(&log.users, &log.chats);
    let mut members: Vec<Member> = Vec::new();
    for tl::enums::ChannelAdminLogEvent::Event(event) in &log.events {
        let gone = match &event.action {
            A::ParticipantLeave => as_role(shared, event.user_id, MemberRole::Left, &None),
            A::ParticipantToggleBan(a) => member(shared, &a.new_participant),
            _ => continue,
        };
        // Whoever may only do less is still there. Of two times the last counts.
        let out = matches!(gone.role, MemberRole::Left | MemberRole::Banned);
        if out && is_called(&gone, query) && members.iter().all(|m| m.id != gone.id) {
            members.push(Member { when: ms(event.date), ..gone });
        }
    }
    let oldest = log.events.iter().map(|tl::enums::ChannelAdminLogEvent::Event(e)| e.id).min();
    let next = oldest.filter(|_| log.events.len() as i32 == limit).map(|id| id.to_string());
    MemberPage { members, next, total: None }
}

/// Only admins see some lists, and for the others they are empty.
pub fn unless_hidden<T>(answer: Result<T, InvocationError>) -> Result<Option<T>, InvocationError> {
    match answer {
        Err(e) if e.is("CHAT_ADMIN_REQUIRED") => Ok(None),
        answer => answer.map(Some),
    }
}

/// A page of the people of a group or channel.
pub async fn list(
    shared: &Arc<Shared>,
    chat: i64,
    query: Option<&str>,
    filter: MemberFilter,
    cursor: Option<&str>,
    limit: u32,
) -> Result<MemberPage> {
    let (query, limit) = (query.unwrap_or_default(), limit.clamp(1, MOST));
    let kind = shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()))?.kind;
    let link = || -> Result<Arc<Link>> { shared.online() };
    match (kind, filter) {
        (Kind::User, _) => Err(Refused(words::NOT_FOR_THIS_CHAT.into()).into()),
        (_, MemberFilter::Requested) => {
            let request = waiting_request(shared, chat, query, cursor, limit)?;
            let answer = unless_hidden(link()?.call(&request).await).map_err(errors::refused)?;
            Ok(answer.map(|a| take_waiting(shared, request.limit, &a)).unwrap_or_default())
        }
        (_, MemberFilter::Past) => {
            let Some(request) = past_request(shared, chat, cursor, limit)? else { return Ok(MemberPage::default()) };
            let answer = unless_hidden(link()?.call(&request).await).map_err(errors::refused)?;
            Ok(answer.map(|a| take_past(shared, request.limit, query, &a)).unwrap_or_default())
        }
        (Kind::Group, _) => {
            let start = start(cursor)?;
            let Full::Chat(full) = info::full(shared, chat, PAGE_AGE).await? else { return Ok(MemberPage::default()) };
            Ok(in_group(shared, &full, query, filter, start, limit))
        }
        _ => {
            let channel = shared.input_channel(chat)?.context(words::CHAT_UNKNOWN)?;
            let filter = wanted(filter, query).context(words::NOT_ACCEPTED)?;
            let request = list_request(channel, filter, start(cursor)?, limit);
            let answer = info::carefully(shared, &*link()?, &request, Pauses::SatOut).await;
            let answer = unless_hidden(answer).map_err(errors::refused)?;
            Ok(answer.map(|a| take_list(shared, &request, &a)).unwrap_or_default())
        }
    }
}

/// The same of a basic group, from what is here.
fn in_group(
    shared: &Shared,
    full: &tl::types::ChatFull,
    query: &str,
    filter: MemberFilter,
    start: i32,
    limit: u32,
) -> MemberPage {
    let Some(mut members) = all_of_group(shared, full) else { return MemberPage::default() };
    members.retain(|m| among(shared, m, query, filter));
    cut(members, start, limit)
}

/// Asks what somebody is in a supergroup or channel.
pub fn present_request(shared: &Shared, chat: i64, user: i64) -> Result<channels::GetParticipant> {
    let channel = shared.input_channel(chat)?.context(words::CHAT_UNKNOWN)?;
    Ok(channels::GetParticipant { channel, participant: shared.input(user)? })
}

/// `None` for whoever is not in it.
pub fn take_present(
    shared: &Shared,
    answer: Result<tl::enums::channels::ChannelParticipant, InvocationError>,
) -> Result<Option<tl::enums::ChannelParticipant>, InvocationError> {
    match answer {
        Ok(tl::enums::channels::ChannelParticipant::Participant(p)) => {
            shared.learn(&p.users, &p.chats);
            Ok(Some(p.participant))
        }
        Err(e) if e.is("USER_NOT_PARTICIPANT") => Ok(None),
        Err(e) => Err(e),
    }
}

/// What somebody is in a supergroup or channel right now.
pub async fn present(
    shared: &Shared,
    link: &Link,
    chat: i64,
    user: i64,
) -> Result<Option<tl::enums::ChannelParticipant>> {
    let answer = link.call(&present_request(shared, chat, user)?).await;
    take_present(shared, answer).map_err(errors::refused)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub fn admin(user_id: i64, bits: u32, rank: Option<&str>) -> tl::enums::ChannelParticipant {
        tl::types::ChannelParticipantAdmin {
            can_edit: true,
            is_self: false,
            user_id,
            inviter_id: None,
            promoted_by: 1,
            date: 0,
            admin_rights: peers::admin_rights(bits),
            rank: rank.map(str::to_string),
        }
        .into()
    }

    pub fn creator(user_id: i64) -> tl::enums::ChannelParticipant {
        let admin_rights = peers::admin_rights(right::CHANGE_INFO);
        tl::types::ChannelParticipantCreator { user_id, admin_rights, rank: None }.into()
    }

    pub fn plain(user_id: i64, rank: Option<&str>) -> tl::enums::ChannelParticipant {
        let rank = rank.map(str::to_string);
        tl::types::ChannelParticipant { user_id, date: 0, subscription_until_date: None, rank }.into()
    }

    pub fn banned(user_id: i64, bans: u32, until: i32) -> tl::enums::ChannelParticipant {
        tl::types::ChannelParticipantBanned {
            left: false,
            peer: peers::testing::peer(user_id),
            kicked_by: 1,
            date: 0,
            banned_rights: peers::banned_rights(bans, until),
            rank: None,
        }
        .into()
    }

    pub fn page(
        count: i32,
        participants: Vec<tl::enums::ChannelParticipant>,
    ) -> tl::enums::channels::ChannelParticipants {
        let (chats, users) = (Vec::new(), Vec::new());
        tl::types::channels::ChannelParticipants { count, participants, chats, users }.into()
    }

    pub fn event(
        id: i64,
        user_id: i64,
        action: tl::enums::ChannelAdminLogEventAction,
    ) -> tl::enums::ChannelAdminLogEvent {
        tl::types::ChannelAdminLogEvent { id, date: 1_700_000_000 + id as i32, user_id, action }.into()
    }

    pub fn log(events: Vec<tl::enums::ChannelAdminLogEvent>) -> tl::enums::channels::AdminLogResults {
        tl::types::channels::AdminLogResults { events, chats: Vec::new(), users: Vec::new() }.into()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::peers::channel;
    use crate::tests::{ANA, GROUP, ME, bench, chat_full, group, supergroup, user};

    fn trip() -> tl::enums::InputChannel {
        tl::types::InputChannel { channel_id: 9, access_hash: 90 }.into()
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn ids(page: &MemberPage) -> Vec<&str> {
        page.members.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn each_filter_maps() {
        use tl::enums::ChannelParticipantsFilter as F;
        let q = || "ana".to_string();
        let cases: [(MemberFilter, &str, F); 8] = [
            (MemberFilter::All, " ", F::ChannelParticipantsRecent),
            (MemberFilter::All, "ana ", tl::types::ChannelParticipantsSearch { q: q() }.into()),
            (MemberFilter::Admins, "", F::ChannelParticipantsAdmins),
            (MemberFilter::Bots, "", F::ChannelParticipantsBots),
            (MemberFilter::Restricted, "ana", tl::types::ChannelParticipantsBanned { q: q() }.into()),
            (MemberFilter::Banned, "ana", tl::types::ChannelParticipantsKicked { q: q() }.into()),
            (MemberFilter::Contacts, "ana", tl::types::ChannelParticipantsContacts { q: q() }.into()),
            (MemberFilter::Contacts, "", tl::types::ChannelParticipantsContacts { q: String::new() }.into()),
        ];
        for (filter, query, asked) in cases {
            assert_eq!(wanted(filter, query), Some(asked), "{filter:?}");
        }
        assert!(wanted(MemberFilter::Requested, "").is_none() && wanted(MemberFilter::Past, "").is_none());
        let request = list_request(trip(), F::ChannelParticipantsRecent, 200, 500);
        assert_eq!((request.offset, request.limit, request.hash), (200, 200, 0));
    }

    #[tokio::test]
    async fn each_participant_kind_maps() {
        let b = bench("members-kinds");
        let told = |p: tl::enums::ChannelParticipant| member(&b.shared, &p);
        let ana = told(plain(ANA, Some("")));
        assert_eq!((ana.id.as_str(), ana.name.as_str(), ana.role), ("5", "Ana", MemberRole::Member));
        assert!(!ana.admin && !ana.me && ana.tag.is_none() && ana.rights.is_empty());
        assert_eq!(told(plain(ANA, Some("Cook"))).tag.as_deref(), Some("Cook"));
        let owner = told(creator(ANA));
        assert_eq!((owner.role, owner.admin, owner.rights), (MemberRole::Owner, true, strings(&["change_info"])));
        let helper = told(admin(ANA, right::PIN | right::DELETE, Some("Guide")));
        assert_eq!((helper.role, helper.admin, helper.tag.as_deref()), (MemberRole::Admin, true, Some("Guide")));
        assert_eq!(helper.rights, strings(&["delete_messages", "pin"]));
        let quiet = told(banned(ANA, ban::PLAIN | ban::LINKS, 1_800_000_000));
        assert_eq!((quiet.role, quiet.until), (MemberRole::Restricted, Some(1_800_000_000_000)));
        assert_eq!(quiet.rights, strings(&["send_text", "send_links"]));
        let out = told(banned(ANA, ban::VIEW | ban::SEND, 0));
        assert_eq!((out.role, out.until, out.rights.len()), (MemberRole::Banned, None, 0));
        let left = tl::types::ChannelParticipantLeft { peer: peers::testing::peer(ANA) };
        assert_eq!(told(left.into()).role, MemberRole::Left);
        let own = tl::types::ChannelParticipantSelf {
            via_request: false,
            user_id: ME,
            inviter_id: 0,
            date: 0,
            subscription_until_date: None,
            rank: None,
        };
        let own = told(own.into());
        assert_eq!((own.me, own.role, own.name.as_str()), (true, MemberRole::Member, "Me"));
        // A channel can be kept out as well, and somebody nobody heard of.
        assert_eq!(told(banned(channel(9), ban::VIEW, 0)).name, "Trip");
        assert_eq!(told(plain(99, None)).name, "User 99");
    }

    #[tokio::test]
    async fn a_member_says_how_to_know_him() {
        let b = bench("members-detail");
        let mut bob = user(20, "Bob");
        (bob.phone, bob.contact) = (Some("34600".into()), true);
        bob.status = Some(tl::types::UserStatusRecently { by_me: false }.into());
        let mut carl = user(21, "Carl");
        (carl.username, carl.phone) = (Some("carl".into()), Some("34601".into()));
        b.shared.learn(&[bob.into(), carl.into()], &[]);
        let bob = person(&b.shared, 20);
        assert_eq!((bob.detail.as_deref(), bob.contact), (Some("+34600"), true));
        assert_eq!(bob.presence.unwrap().about.as_deref(), Some("recently"));
        let carl = person(&b.shared, 21);
        assert_eq!((carl.detail.as_deref(), carl.contact, carl.presence), (Some("@carl"), false, None));
    }

    #[test]
    fn rights_map_both_ways() {
        for (name, bit) in ADMIN {
            assert_eq!((admin_names(bit), admin_bits(&strings(&[name]))), (strings(&[name]), bit));
        }
        let all: Vec<String> = ADMIN.iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!((admin_bits(&all), admin_names(u32::MAX)), (named_admin_bits(), all));
        assert_eq!(admin_bits(&strings(&["fly"])), 0);
        for (name, bits) in MEMBER {
            assert_eq!(taken(bits), strings(&[name]));
            assert!(!left(bits).contains(&name.to_string()));
            let others: Vec<String> = left(bits);
            assert_eq!(taken(bans_but(&others)), strings(&[name]));
        }
        // Half of something is not all of it.
        assert_eq!(taken(ban::GIFS), strings(&["send_stickers"]));
        // The wide ones take all that was split off them.
        assert_eq!(left(ban::SEND), strings(&["react", "change_info", "invite", "pin"]));
        assert_eq!(left(ban::VIEW).len(), 0);
        // One thing given back does not give the others.
        let bans = with(ban::SEND | ban::OWN_TAG, "send_text", true);
        assert_eq!(left(bans), strings(&["send_text", "react", "change_info", "invite", "pin"]));
        assert_ne!(bans & ban::OWN_TAG, 0);
        // What is so already stays as it was written.
        assert_eq!(with(ban::SEND, "send_polls", false), ban::SEND);
        assert_eq!(with(ban::PIN, "fly", false), ban::PIN);
        assert_eq!(with(0, "send_stickers", false), ban::STICKERS | ban::GIFS | ban::GAMES | ban::INLINE);
    }

    #[tokio::test]
    async fn a_page_shorter_than_asked_is_the_last() {
        let b = bench("members-pages");
        let recent = || tl::enums::ChannelParticipantsFilter::ChannelParticipantsRecent;
        let request = |offset| list_request(trip(), recent(), offset, 2);
        let two = || vec![plain(ANA, None), plain(ME, None)];
        let first = take_list(&b.shared, &request(0), &page(5, two()));
        assert_eq!((ids(&first), first.next.as_deref(), first.total), (vec!["5", "1"], Some("2"), Some(5)));
        assert_eq!(take_list(&b.shared, &request(2), &page(5, vec![plain(ANA, None)])).next, None);
        assert_eq!(take_list(&b.shared, &request(2), &page(4, two())).next, None);
        assert_eq!(start(Some("2")).unwrap(), 2);
        assert!(start(Some("-2")).is_err() && start(Some("x")).is_err());
        // Hidden from this account.
        let hidden = unless_hidden::<()>(Err(crate::link::tests::rpc(400, "CHAT_ADMIN_REQUIRED")));
        assert!(hidden.unwrap().is_none());
        assert!(unless_hidden::<()>(Err(crate::link::tests::rpc(400, "CHANNEL_PRIVATE"))).is_err());
    }

    #[tokio::test]
    async fn those_who_wait_come_by_time() {
        let b = bench("members-waiting");
        let request = waiting_request(&b.shared, channel(9), "", None, 1).unwrap();
        assert!(request.requested && request.q.is_none() && request.link.is_none());
        assert_eq!((request.offset_date, &request.offset_user), (0, &tl::enums::InputUser::Empty));
        let importer = tl::types::ChatInviteImporter {
            requested: true,
            via_chatlist: false,
            user_id: ANA,
            date: 1_700_000_000,
            about: None,
            approved_by: None,
        };
        let answer = tl::types::messages::ChatInviteImporters {
            count: 3,
            importers: vec![importer.into()],
            users: Vec::new(),
        };
        let page = take_waiting(&b.shared, 1, &answer.into());
        let ana = &page.members[0];
        assert_eq!((ana.role, ana.when, page.total), (MemberRole::Requested, Some(1_700_000_000_000), Some(3)));
        let request = waiting_request(&b.shared, channel(9), "a", page.next.as_deref(), 1).unwrap();
        let ana = tl::types::InputUser { user_id: ANA, access_hash: ANA * 10 };
        assert_eq!((request.offset_date, request.offset_user), (1_700_000_000, ana.into()));
        assert_eq!(request.q.as_deref(), Some("a"));
        assert!(waiting_request(&b.shared, channel(9), "", Some("x"), 1).is_err());
    }

    #[tokio::test]
    async fn a_basic_group_filters_locally() {
        let b = bench("members-group");
        let mut robot = user(22, "Robot");
        robot.bot = true;
        let mut bea = user(21, "Béa");
        bea.contact = true;
        b.shared.learn(&[user(20, "Zoe").into(), bea.into(), robot.into()], &[group(20, "Home").into()]);
        let mut full = chat_full(20, &[ANA, 20, 21, 22]);
        let tl::enums::ChatParticipants::Participants(all) = &mut full.participants else { unreachable!() };
        let zoe = tl::types::ChatParticipantAdmin { user_id: 20, inviter_id: 0, date: 0, rank: Some("Cook".into()) };
        all.participants[1] = zoe.into();
        all.participants.push(tl::types::ChatParticipantCreator { user_id: ME, rank: None }.into());
        let page = |query, filter, start, limit| in_group(&b.shared, &full, query, filter, start, limit);
        let everybody = page("", MemberFilter::All, 0, 200);
        assert_eq!((ids(&everybody), everybody.next.is_none()), (vec!["1", "20", "5", "21", "22"], true));
        assert_eq!(everybody.members[1].tag.as_deref(), Some("Cook"));
        assert_eq!(ids(&page("", MemberFilter::Admins, 0, 200)), ["1", "20"]);
        assert_eq!(ids(&page("", MemberFilter::Bots, 0, 200)), ["22"]);
        assert_eq!(ids(&page("", MemberFilter::Contacts, 0, 200)), ["21"]);
        assert_eq!(ids(&page("bea", MemberFilter::All, 0, 200)), ["21"]);
        assert!(page("", MemberFilter::Banned, 0, 200).members.is_empty());
        let second = page("", MemberFilter::All, 2, 2);
        assert_eq!((ids(&second), second.next.as_deref(), second.total), (vec!["5", "21"], Some("4"), Some(5)));
        // The same through the door, from what is here.
        info::keep(&b.shared, GROUP, &Full::Chat(Box::new(full.clone()))).unwrap();
        let through = list(&b.shared, GROUP, Some("zoe"), MemberFilter::All, None, 50).await.unwrap();
        assert_eq!(ids(&through), ["20"]);
        assert!(list(&b.shared, ANA, None, MemberFilter::All, None, 50).await.is_err());
    }

    #[tokio::test]
    async fn past_members_come_from_the_log() {
        use tl::enums::ChannelAdminLogEventAction as A;
        let b = bench("members-past");
        let chief = tl::types::Channel { admin_rights: Some(peers::admin_rights(right::BAN)), ..supergroup(9, "Trip") };
        b.shared.learn(&[user(20, "Bob").into(), user(21, "Carl").into()], &[chief.into()]);
        let request = past_request(&b.shared, channel(9), Some("40"), 3).unwrap().unwrap();
        let tl::enums::ChannelAdminLogEventsFilter::Filter(events) = request.events_filter.unwrap();
        assert!(events.leave && events.kick && events.ban && !events.join && !events.unban);
        assert_eq!((request.max_id, request.limit), (40, 3));
        let toggled = |user, bans| -> A {
            let (prev_participant, new_participant) = (plain(user, None), banned(user, bans, 0));
            tl::types::ChannelAdminLogEventActionParticipantToggleBan { prev_participant, new_participant }.into()
        };
        let events = vec![
            event(39, 20, A::ParticipantLeave),
            event(38, ME, toggled(21, ban::VIEW)),
            event(37, ME, toggled(ANA, ban::PLAIN)),
            event(36, 20, A::ParticipantLeave),
        ];
        let page = take_past(&b.shared, 4, "", &log(events.clone()));
        let told: Vec<_> = page.members.iter().map(|m| (m.name.as_str(), m.role, m.when.unwrap())).collect();
        let at = |id: i64| (1_700_000_000 + id) * 1000;
        assert_eq!(told, [("Bob", MemberRole::Left, at(39)), ("Carl", MemberRole::Banned, at(38))]);
        assert_eq!(page.next.as_deref(), Some("36"));
        let last = take_past(&b.shared, 5, "carl", &log(events));
        assert_eq!((ids(&last), &last.next), (vec!["21"], &None));
    }

    #[tokio::test]
    async fn past_is_empty_for_a_plain_member() {
        let b = bench("members-past-plain");
        b.shared.learn(&[], &[group(20, "Home").into()]);
        // Nobody is asked: there is no connection here.
        for chat in [channel(9), GROUP] {
            let page = list(&b.shared, chat, None, MemberFilter::Past, None, 50).await.unwrap();
            assert!(page.members.is_empty() && page.next.is_none(), "{chat}");
        }
    }
}
