//! The pages of a chat: what it is, who is in it and the pictures it had.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::{MemberPage, Refused};
use confluence_core::model::{
    Chat, ChatDetails, ChatInfo, ChatKind, Encryption, InviteLink, Member, MemberFilter, MemberRole, Membership,
    Mirror, Timestamp, cap, right, shape,
};
use futures_util::future::join_all;
use matrix_sdk::deserialized_responses::MemberEvent;
use matrix_sdk::media::MediaFormat;
use matrix_sdk::room::{MessagesOptions, RoomMember};
use matrix_sdk::ruma::api::client::filter::RoomEventFilter;
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::member::{MembershipState, SyncRoomMemberEvent};
use matrix_sdk::ruma::events::room::power_levels::UserPowerLevel;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::room::JoinRule;
use matrix_sdk::ruma::{OwnedMxcUri, OwnedUserId, UInt, UserId};
use matrix_sdk::{Room, RoomMemberships, RoomState};
use serde_json::Value;
use tokio::time::Instant;

use crate::backend::{Session, event_id, lock};
use crate::caps::Own;
use crate::mapping::{is_bridge_bot, is_stand_in, localpart};
use crate::people::Person;
use crate::rooms::tidy;
use crate::sync::json;
use crate::{errors, media, say};

/// Members in the first page of a chat, and in the list that comes with its
/// short form.
const FIRST_MEMBERS: u32 = 50;
const SHORT_LIST: u32 = 200;
/// With more members than this the server is not asked for all of them.
const MANY: u64 = 5000;
/// Chats with somebody that are named.
const COMMON: usize = 20;
/// Pictures in a page of the ones a chat had.
const PICTURES: u32 = 20;
/// Time between two words about the same page having changed.
const PAGE_PAUSE: Duration = Duration::from_secs(1);
/// State events that something on the page of a chat comes from.
const ON_THE_PAGE: &[&str] = &[
    "m.room.name",
    "m.room.topic",
    "m.room.avatar",
    "m.room.power_levels",
    "m.room.join_rules",
    "m.room.history_visibility",
    "m.room.canonical_alias",
    "m.room.member",
    "m.room.pinned_events",
    "com.beeper.disappearing_timer",
];

/// The members somebody asked for, in their order, for the pages that follow.
pub struct Listed {
    chat: String,
    query: String,
    filter: MemberFilter,
    ids: Vec<OwnedUserId>,
    /// Those of them of whom only the role is known here.
    unseen: HashMap<OwnedUserId, MemberRole>,
    /// People there is a chat with, and which one.
    direct: Arc<HashMap<String, String>>,
    /// Those of them who can do more than the others.
    admins: u32,
    /// How many there are, when the list does not have them all.
    more: Option<u32>,
}

/// When it was last said that a page changed.
pub struct Told {
    last: Instant,
    /// It is going to be said again.
    waiting: bool,
}

/// Text as it is searched for: without capitals nor the accents of Latin
/// letters.
pub fn folded(text: &str) -> String {
    let bare = |letter: char| match letter {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' => 't',
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    };
    // Some write the accent as a character of its own.
    let accent = |letter: &char| ('\u{300}'..='\u{36f}').contains(letter);
    text.chars().flat_map(char::to_lowercase).filter(|letter| !accent(letter)).map(bare).collect()
}

/// Whether somebody is one that is searched for. A number may be written in
/// more than one way.
pub fn matches(person: &Person, name: &str, query: &str) -> bool {
    let digits = |text: &str| text.chars().filter(char::is_ascii_digit).collect::<String>();
    let number = query.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')' | '.'));
    let wanted = digits(query);
    let called = || {
        number && !wanted.is_empty() && person.phone.as_deref().is_some_and(|phone| digits(phone).contains(&wanted))
    };
    // The ids that bridges make have the name of the network in all of them.
    let id = Some(person.id.as_str()).filter(|id| id.starts_with('@') && !is_stand_in(id));
    let said = [Some(name), id, person.username.as_deref(), person.email.as_deref()];
    query.is_empty() || said.into_iter().flatten().any(|text| folded(text).contains(query)) || called()
}

/// What somebody is in a group by their level. The one who owns a group in a
/// bridged network does not get the highest level from every bridge.
pub fn role(level: UserPowerLevel, bridged: bool) -> MemberRole {
    let UserPowerLevel::Int(level) = level else { return MemberRole::Owner };
    match i64::from(level) {
        75.. if bridged => MemberRole::Owner,
        100.. => MemberRole::Owner,
        50.. => MemberRole::Admin,
        _ => MemberRole::Member,
    }
}

/// The administrative rights of the account, by their names.
fn rights(own: &Own) -> Vec<String> {
    let names = [
        (right::CHANGE_INFO, own.state_name || own.state_topic || own.state_avatar),
        (right::DELETE_MESSAGES, own.redact_other),
        (right::BAN, own.ban),
        (right::INVITE, own.invite),
        (right::PIN, own.pin),
        (right::ADD_ADMINS, own.state_power_levels),
    ];
    names.into_iter().filter(|(_, allowed)| *allowed).map(|(name, _)| name.to_string()).collect()
}

/// The code two people compare: the key of the other side in groups of four.
fn security_code(key: &str) -> String {
    let letters: Vec<char> = key.trim_end_matches('=').chars().collect();
    letters.chunks(4).map(|group| group.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// Whether a member event is from somebody who was in the room and left it, and
/// when. Who turned an invitation down never was.
fn left_at(event: &MemberEvent) -> Option<Timestamp> {
    let MemberEvent::Sync(SyncRoomMemberEvent::Original(event)) = event else { return Some(0) };
    let before = event.unsigned.prev_content.as_ref().map(|content| &content.membership);
    let invited = matches!(before, Some(MembershipState::Invite | MembershipState::Knock));
    (!invited).then(|| event.origin_server_ts.get().into())
}

/// The addresses of the pictures in some state events, the newest first, each
/// once.
fn addresses(events: &[Value], key: &str) -> Vec<OwnedMxcUri> {
    let mut seen = HashSet::new();
    let urls = events.iter().filter_map(|event| event["content"][key].as_str()).filter(|url| !url.is_empty());
    urls.filter(|url| seen.insert(url.to_string())).map(OwnedMxcUri::from).collect()
}

impl Session {
    /// Whether a chat offers something, by the last word of its room.
    pub fn allows(&self, chat: &str, name: &str) -> bool {
        let caps = self.host.get_chat(&self.account, chat).and_then(|chat| chat.caps);
        caps.is_some_and(|caps| caps.iter().any(|cap| cap == name))
    }

    /// The same as an error for who asks without it: a menu may be older than
    /// what the chat allows.
    pub fn check(&self, chat: &str, name: &str) -> Result<()> {
        if self.allows(chat, name) { Ok(()) } else { Err(Refused(say::NOT_HERE.into()).into()) }
    }

    /// Asks the server once for the members of a room, unless they are too
    /// many to have at hand.
    pub async fn load_members(&self, room: &Room) {
        if room.state() != RoomState::Joined || room.joined_members_count() > MANY {
            return;
        }
        if let Err(e) = room.sync_members().await {
            log::debug!("[matrix] members of {}: {e}", room.room_id());
        }
    }

    /// Something changed in the room of the chat that is looked at: state
    /// events by their type and key.
    pub async fn page_changed(self: &Arc<Self>, room: &Room, changes: &[(String, String)]) {
        if changes.iter().any(|(kind, _)| kind == "m.room.member") {
            self.show_header(room).await;
        }
        if changes.iter().any(|(kind, _)| ON_THE_PAGE.contains(&kind.as_str())) {
            self.tell_page(room.room_id().as_str());
        }
    }

    /// Says that the page of a chat changed, not more than once in a while.
    pub fn tell_page(self: &Arc<Self>, chat: &str) {
        let mut pages = lock(&self.pages_told);
        // Those of long ago say nothing any more.
        pages.retain(|_, told| told.waiting || told.last.elapsed() < PAGE_PAUSE);
        match pages.get_mut(chat) {
            None => {
                pages.insert(chat.to_string(), Told { last: Instant::now(), waiting: false });
                drop(pages);
                self.host.chat_info_changed(&self.account, chat);
            }
            Some(told) if told.waiting => {}
            Some(told) => {
                told.waiting = true;
                let at = told.last + PAGE_PAUSE;
                let (session, chat) = (self.clone(), chat.to_string());
                self.spawn(async move {
                    tokio::time::sleep_until(at).await;
                    let told = Told { last: Instant::now(), waiting: false };
                    lock(&session.pages_told).insert(chat.clone(), told);
                    session.host.chat_info_changed(&session.account, &chat);
                });
            }
        }
    }

    /// The small pictures of some people: where each one is, and the ones that
    /// are not here yet are fetched before the page is said to have changed.
    pub fn small_pictures(self: &Arc<Self>, chat: &str, wanted: Vec<Option<OwnedMxcUri>>) -> Vec<Option<String>> {
        let mut missing = Vec::new();
        let mut place = |url: Option<OwnedMxcUri>| {
            let url = url?;
            let path = self.avatar_path(&url);
            if path.exists() {
                return path.to_str().map(str::to_string);
            }
            if self.first_attempt(url.as_str()) {
                missing.push((url, path));
            }
            None
        };
        let places = wanted.into_iter().map(&mut place).collect();
        if !missing.is_empty() {
            let (session, chat) = (self.clone(), chat.to_string());
            self.spawn(async move {
                let fetched = join_all(missing.iter().map(|(url, path)| session.fetch_small(url, path))).await;
                for ((url, _), result) in missing.iter().zip(&fetched) {
                    let Err(error) = result else { continue };
                    log::debug!("[matrix] picture of somebody: {error:#}");
                    if media::may_come(error) {
                        session.try_later(url.as_str());
                    }
                }
                if fetched.iter().any(Result::is_ok) {
                    session.tell_page(&chat);
                }
            });
        }
        places
    }

    /// Where the whole picture behind an address is kept.
    fn whole_path(&self, url: &OwnedMxcUri) -> PathBuf {
        let name = format!("avatar-full-{}", media::file_stem(url.as_str().trim_start_matches("mxc://")));
        self.host.media_dir(&self.account).join(name)
    }

    /// Fetches the whole picture behind an address, unless it is here.
    async fn whole_picture(&self, url: OwnedMxcUri) -> Result<String> {
        let path = self.whole_path(&url);
        if !path.exists() {
            let _permit = self.downloads.acquire().await?;
            let source = MediaSource::Plain(url);
            let done = media::download(&self.client, source, MediaFormat::File, &path, |_, _| ()).await;
            done.inspect_err(|e| log::debug!("[matrix] picture of a chat: {e:#}"))?;
        }
        path.to_str().map(str::to_string).context("the place of a picture is no text")
    }

    /// The people the account has a chat with, and the id of each chat. Of two
    /// with the same person, the one that was used last.
    pub async fn direct_chats(&self) -> HashMap<String, String> {
        let mut chats: Vec<Chat> = Vec::new();
        for room in self.client.joined_rooms() {
            let chat = self.host.get_chat(&self.account, room.room_id().as_str());
            chats.extend(chat.filter(|chat| chat.kind == ChatKind::Direct));
        }
        chats.sort_by_key(|chat| chat.last_ts);
        let mut people = HashMap::with_capacity(chats.len());
        for chat in chats {
            if let Ok(room) = self.room(&chat.id)
                && let Some(person) = self.other_person(&room).await
            {
                people.insert(person.to_string(), chat.id);
            }
        }
        people
    }

    /// Who can do more than others in a room without being known here as a
    /// member: with more people than are asked for, only their levels tell of
    /// them. Whoever is known to have left is not one of them.
    async fn unseen_admins(&self, room: &Room, bridged: bool) -> HashMap<OwnedUserId, MemberRole> {
        let Ok(levels) = room.power_levels().await else { return HashMap::new() };
        let creators = room.creators().into_iter().flatten();
        let named: HashSet<OwnedUserId> = levels.users.keys().cloned().chain(creators).collect();
        let mut unseen = HashMap::new();
        for user in named {
            let role = role(levels.for_user(&user), bridged);
            if role != MemberRole::Member && matches!(room.get_member_no_sync(&user).await, Ok(None)) {
                unseen.insert(user, role);
            }
        }
        unseen
    }

    /// The members of a room that are asked for, in the order they are shown.
    async fn list(&self, room: &Room, query: String, filter: MemberFilter) -> Result<Listed> {
        let which = match filter {
            MemberFilter::Banned => RoomMemberships::BAN,
            MemberFilter::Requested => RoomMemberships::KNOCK,
            MemberFilter::Past => RoomMemberships::LEAVE,
            _ => RoomMemberships::ACTIVE,
        };
        self.load_members(room).await;
        let bridged = self.bridge(room).await.network.is_some();
        let bots = self.bots(room).await;
        let is_bot = |user: &str| bots.contains(user) || self.beeper && is_bridge_bot(user);
        let direct = Arc::new(self.direct_chats().await);
        let members = room.members_no_sync(which).await.map_err(errors::refused)?;
        let mut admins = 0;
        let mut shown = Vec::with_capacity(members.len());
        let place = |id: &OwnedUserId, role: MemberRole, name: &str| {
            let rank = match role {
                MemberRole::Owner => 0,
                MemberRole::Admin => 1,
                _ => 2,
            };
            (*id != self.me, rank, folded(name))
        };
        for member in members {
            let id = member.user_id();
            if is_bot(id.as_str()) {
                continue;
            }
            let role = role(member.power_level(), bridged);
            let when = if filter == MemberFilter::Past { left_at(member.event()) } else { Some(0) };
            let Some(when) = when else { continue };
            let wanted = match filter {
                MemberFilter::Admins => role != MemberRole::Member,
                MemberFilter::Contacts => direct.contains_key(id.as_str()),
                MemberFilter::Bots => self.person_here(room, id).await.network_bot,
                _ => true,
            };
            let name = shown_name(&member);
            if !wanted || !query.is_empty() && !matches(&self.person_here(room, id).await, &name, &query) {
                continue;
            }
            admins += u32::from(role != MemberRole::Member);
            let id = id.to_owned();
            shown.push(((Reverse(when), place(&id, role, &name)), id));
        }
        // Of a room like that only a part is known here.
        let large = room.joined_members_count() > MANY;
        let mut unseen = HashMap::new();
        if large && matches!(filter, MemberFilter::All | MemberFilter::Admins) {
            unseen = self.unseen_admins(room, bridged).await;
            unseen.retain(|id, _| !is_bot(id.as_str()));
        }
        for (id, role) in &unseen {
            let person = self.person_here(room, id).await;
            if matches(&person, &person.name, &query) {
                admins += 1;
                shown.push(((Reverse(0), place(id, *role, &person.name)), id.clone()));
            }
        }
        shown.sort();
        let ids: Vec<OwnedUserId> = shown.into_iter().map(|(_, id)| id).collect();
        let whole = filter == MemberFilter::All && query.is_empty();
        let more = if whole && large { Some(self.people_count(room, false).await) } else { None };
        Ok(Listed { chat: room.room_id().to_string(), query, filter, ids, unseen, direct, admins, more })
    }

    /// Somebody as the list of members shows them, without the picture.
    async fn member(&self, room: &Room, member: &RoomMember, listed: &Listed, plain: bool) -> Member {
        let id = member.user_id();
        let person = self.person_here(room, id).await;
        let group = !self.is_direct(room);
        let role = match member.membership() {
            MembershipState::Invite => MemberRole::Invited,
            MembershipState::Knock => MemberRole::Requested,
            MembershipState::Ban => MemberRole::Banned,
            MembershipState::Leave => MemberRole::Left,
            _ if group => role(member.power_level(), !plain),
            _ => MemberRole::Member,
        };
        let when = left_at(member.event()).filter(|_| role == MemberRole::Left).filter(|when| *when > 0);
        Member {
            id: id.to_string(),
            name: shown_name(member),
            admin: matches!(role, MemberRole::Admin | MemberRole::Owner),
            me: *id == self.me,
            role,
            detail: person.detail().or_else(|| plain.then(|| id.to_string())),
            contact: listed.direct.contains_key(id.as_str()),
            when,
            ..Default::default()
        }
    }

    /// The same for somebody of whom only the role is known.
    async fn unseen_member(&self, room: &Room, id: &UserId, role: MemberRole, listed: &Listed, plain: bool) -> Member {
        let person = self.person_here(room, id).await;
        Member {
            id: id.to_string(),
            detail: person.detail().or_else(|| plain.then(|| id.to_string())),
            name: person.name,
            admin: true,
            me: *id == self.me,
            role,
            contact: listed.direct.contains_key(id.as_str()),
            ..Default::default()
        }
    }

    /// A page of the members of a chat. `cursor` is a place in their list,
    /// which stays the same from one page to the next.
    pub async fn members(
        self: &Arc<Self>,
        chat: &str,
        query: Option<&str>,
        filter: MemberFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<MemberPage> {
        let room = self.room(chat)?;
        // Nobody can be kept from writing alone.
        if filter == MemberFilter::Restricted {
            return Ok(MemberPage { total: Some(0), ..Default::default() });
        }
        let query = folded(query.unwrap_or_default().trim());
        let start: usize = cursor.map(str::parse).transpose().map_err(|_| anyhow!("invalid cursor"))?.unwrap_or(0);
        let same = |listed: &&Arc<Listed>| listed.chat == chat && listed.query == query && listed.filter == filter;
        let before = lock(&self.listed).as_ref().filter(same).filter(|_| cursor.is_some()).cloned();
        let listed = match before {
            Some(listed) => listed,
            None => {
                let listed = Arc::new(self.list(&room, query, filter).await?);
                *lock(&self.listed) = Some(listed.clone());
                listed
            }
        };
        self.page(&room, &listed, start, limit).await
    }

    async fn page(self: &Arc<Self>, room: &Room, listed: &Listed, start: usize, limit: u32) -> Result<MemberPage> {
        let plain = self.bridge(room).await.network.is_none();
        let end = start.saturating_add(limit.max(1) as usize).min(listed.ids.len());
        let (mut members, mut pictures) = (Vec::new(), Vec::new());
        for id in listed.ids.get(start..end).unwrap_or_default() {
            match (room.get_member_no_sync(id).await.map_err(errors::refused)?, listed.unseen.get(id)) {
                (Some(member), _) => {
                    members.push(self.member(room, &member, listed, plain).await);
                    pictures.push(member.avatar_url().map(ToOwned::to_owned));
                }
                (None, Some(role)) => {
                    members.push(self.unseen_member(room, id, *role, listed, plain).await);
                    pictures.push(None);
                }
                // Somebody may have gone since the list was made.
                (None, None) => {}
            }
        }
        for (member, picture) in members.iter_mut().zip(self.small_pictures(&listed.chat, pictures)) {
            member.avatar = picture;
        }
        let total = listed.more.unwrap_or(listed.ids.len() as u32);
        let next = (end < listed.ids.len() && listed.more.is_none()).then(|| end.to_string());
        Ok(MemberPage { members, next, total: Some(total) })
    }

    /// What encrypts a chat, and what tells whether the other side is who they
    /// say.
    async fn encryption(&self, room: &Room, bridged: bool, person: Option<&UserId>) -> Encryption {
        let encrypted = room.encryption_state().is_encrypted();
        let kind = if bridged {
            // The bridge reads everything to pass it on.
            "bridge"
        } else if encrypted {
            "end_to_end"
        } else {
            "none"
        };
        let mut encryption = Encryption { kind: kind.into(), ..Default::default() };
        if let Some(person) = person.filter(|_| encrypted && !bridged)
            && let Ok(Some(identity)) = self.client.encryption().get_user_identity(person).await
        {
            encryption.verified = Some(identity.is_verified());
            encryption.code = identity.master_key().get_first_key().map(|key| security_code(&key.to_base64()));
        }
        encryption
    }

    /// The chats, beside the one with them, that somebody is in too: some of
    /// them, and how many there are.
    async fn common(&self, room: &Room, person: &UserId, bridged: bool) -> (Vec<String>, u32) {
        let mut found: Vec<String> = Vec::new();
        let is_chat = |id: &str| id != room.room_id() && self.host.get_chat(&self.account, id).is_some();
        // The server knows of rooms whose members are not here, where it can
        // be asked. The library says no by itself where it cannot.
        if !bridged && let Ok(answer) = self.client.get_mutual_rooms(person, None).await {
            found.extend(answer.joined.iter().map(ToString::to_string).filter(|id| is_chat(id)));
        } else {
            for other in self.client.joined_rooms() {
                let member = other.get_member_no_sync(person).await.ok().flatten();
                let there = member.is_some_and(|member| *member.membership() == MembershipState::Join);
                if there && is_chat(other.room_id().as_str()) && !self.is_direct(&other) {
                    found.push(other.room_id().to_string());
                }
            }
        }
        let count = found.len() as u32;
        found.truncate(COMMON);
        (found, count)
    }

    /// The name of somebody by their id, as this room has it.
    async fn name_in(&self, room: &Room, user: &str) -> String {
        let names = self.names(room, [user].into_iter()).await;
        names.get(user).map(|name| tidy(name)).unwrap_or_else(|| localpart(user).to_string())
    }

    /// The page of a chat.
    pub async fn chat_info(self: &Arc<Self>, chat: &str) -> Result<ChatInfo> {
        let room = self.room(chat)?;
        let stored = self.host.get_chat(&self.account, chat).context(say::NOT_IN_CHAT)?;
        let bridge = self.bridge(&room).await;
        let bridged = bridge.network.is_some();
        let direct = stored.kind == ChatKind::Direct;
        let inside = room.state() == RoomState::Joined;
        self.load_members(&room).await;
        let mirror = bridge.network.clone().zip(bridge.remote.clone());
        let mut info = ChatInfo {
            account: self.account.clone(),
            chat: chat.to_string(),
            name: stored.name.clone(),
            encryption: Some(self.encryption(&room, bridged, None).await),
            bridge: mirror.map(|(network, remote)| Mirror { network, remote }),
            ..Default::default()
        };
        let mut picture = room.avatar_url();
        if direct {
            let person = self.other_person(&room).await.filter(|_| matches!(stored.shape.as_str(), "" | shape::BOT));
            if let Some(id) = &person {
                let known = self.person(&room, id).await;
                let member = room.get_member_no_sync(id).await.ok().flatten();
                picture = picture.or(member.as_ref().and_then(|member| member.avatar_url()).map(ToOwned::to_owned));
                // A room can have a name of its own, which hides theirs.
                info.own_name = Some(known.name.clone()).filter(|name| *name != stored.name);
                info.phone = known.phone;
                info.username = if bridged { known.username } else { Some(id.to_string()) };
                info.encryption = Some(self.encryption(&room, bridged, Some(id)).await);
                if inside {
                    let (common, count) = self.common(&room, id, bridged).await;
                    (info.common, info.common_count) = (common, Some(count));
                    if !bridged {
                        info.presence = self.presence_of(id).await;
                    }
                }
            }
        } else {
            self.group_info(&room, &stored, &mut info, bridged).await?;
        }
        if inside {
            info.settings = self.settings(&room, direct).await;
            info.pinned = self.pins(&room).iter().rev().map(ToString::to_string).collect();
            self.fetch_pins(&room);
        }
        if let Some(url) = picture {
            let path = self.whole_path(&url);
            if path.exists() {
                info.picture = path.to_str().map(str::to_string);
            } else if self.first_attempt(&format!("whole {url}")) {
                let (session, chat) = (self.clone(), chat.to_string());
                self.spawn(async move {
                    match session.whole_picture(url.clone()).await {
                        Ok(_) => session.tell_page(&chat),
                        Err(e) if media::may_come(&e) => session.try_later(&format!("whole {url}")),
                        Err(_) => {}
                    }
                });
            }
        }
        Ok(info)
    }

    /// What the page of a group has and that of a person has not.
    async fn group_info(
        self: &Arc<Self>,
        room: &Room,
        stored: &Chat,
        info: &mut ChatInfo,
        bridged: bool,
    ) -> Result<()> {
        let chat = stored.id.as_str();
        info.about = room.topic().filter(|topic| !topic.trim().is_empty());
        let bots = self.bots(room).await;
        let nobody = |user: &str| bots.contains(user) || self.beeper && is_bridge_bot(user);
        if info.about.is_some()
            && let Some(event) = self.state_event(room, StateEventType::RoomTopic, "").await
            // A bridge writes it for somebody it does not name.
            && !nobody(&event.sender)
        {
            info.about_by = Some(self.name_in(room, &event.sender).await);
            info.about_ts = Some(event.ts).filter(|ts| *ts > 0);
        }
        // Of a bridged group that would be the day the bridge heard of it.
        if !bridged {
            let created = self.state_event(room, StateEventType::RoomCreate, "").await;
            info.created = created.map(|event| event.ts).filter(|ts| *ts > 0);
            if let Some(creator) = room.creators().and_then(|creators| creators.into_iter().next()) {
                info.created_by = Some(self.name_in(room, creator.as_str()).await);
            }
            let public = matches!(room.join_rule(), Some(JoinRule::Public));
            info.link = room.canonical_alias().filter(|_| public).map(|alias| alias.matrix_to_uri().to_string());
        }
        // Until the account is in, what the server tells of the members is
        // not all of them.
        if stored.membership != Membership::Member || room.state() != RoomState::Joined {
            return Ok(());
        }
        info.members = Some(self.people_count(room, false).await);
        let listed = self.list(room, String::new(), MemberFilter::All).await?;
        info.first_members = Some(self.page(room, &listed, 0, FIRST_MEMBERS).await?.members);
        info.admins = Some(listed.admins);
        if let Ok(levels) = room.power_levels().await {
            info.my_role = role(levels.for_user(&self.me), bridged);
            info.my_rights = rights(&Own::of(&levels, &self.me));
        }
        if self.allows(chat, cap::ADMIN_REQUESTS) {
            let waiting = room.members_no_sync(RoomMemberships::KNOCK).await.unwrap_or_default();
            info.requests = Some(waiting.len() as u32);
        }
        if self.allows(chat, cap::ADMIN_LINK) {
            info.main_link = self.main_link(room).await.ok();
        }
        Ok(())
    }

    /// The address of a room to give to somebody.
    pub async fn main_link(&self, room: &Room) -> Result<InviteLink> {
        let url = room.matrix_to_permalink().await.map_err(errors::refused)?.to_string();
        let approval = matches!(room.join_rule(), Some(JoinRule::Knock | JoinRule::KnockRestricted(_)));
        Ok(InviteLink { url, main: true, approval, ..Default::default() })
    }

    /// The short form of the page.
    pub async fn chat_details(self: &Arc<Self>, chat: &str) -> Result<ChatDetails> {
        let room = self.room(chat)?;
        let mut details =
            ChatDetails { account: self.account.clone(), chat: chat.to_string(), ..Default::default() };
        if !self.is_direct(&room) {
            details.topic = room.topic().filter(|topic| !topic.trim().is_empty());
            if room.state() == RoomState::Joined {
                details.members = self.members(chat, None, MemberFilter::All, None, SHORT_LIST).await?.members;
                details.member_count = Some(self.people_count(&room, false).await);
            }
            return Ok(details);
        }
        let Some(id) = self.other_person(&room).await else { return Ok(details) };
        let bridged = self.bridge(&room).await.network.is_some();
        let person = self.person(&room, &id).await;
        details.address = person.detail().or_else(|| (!bridged).then(|| id.to_string()));
        if !bridged && let Some(presence) = self.presence_of(&id).await {
            (details.online, details.last_seen) = (presence.online, presence.last_seen);
        }
        Ok(details)
    }

    /// The pictures a person or a group had, the newest first. `cursor` is the
    /// place in the history of the room.
    pub async fn pictures(&self, user: &str, cursor: Option<&str>) -> Result<(Vec<String>, Option<String>)> {
        let (room, person) = if user.starts_with('!') {
            let room = self.room(user)?;
            let person = if self.is_direct(&room) { self.other_person(&room).await } else { None };
            (Some(room), person)
        } else {
            let person = UserId::parse(user).map_err(|_| anyhow!("invalid user id"))?;
            (self.direct_room(&person).await, Some(person))
        };
        let bridged = match &room {
            Some(room) => self.bridge(room).await.network.is_some(),
            None => false,
        };
        let mut urls: Vec<OwnedMxcUri> = Vec::new();
        if cursor.is_none() {
            let present = match (&room, &person) {
                (Some(room), Some(person)) => {
                    let member = room.get_member_no_sync(person).await.ok().flatten();
                    member.and_then(|member| member.avatar_url().map(ToOwned::to_owned)).or_else(|| room.avatar_url())
                }
                (Some(room), None) => room.avatar_url(),
                (None, Some(person)) => {
                    let profile = self.client.account().fetch_user_profile_of(person).await;
                    let url = profile.ok().and_then(|profile| profile.get("avatar_url").cloned());
                    url.and_then(|url| url.as_str().map(OwnedMxcUri::from))
                }
                (None, None) => None,
            };
            urls.extend(present);
        }
        // What a bridge writes of somebody is not their history but its own.
        let mut next = None;
        if let Some(room) = room.filter(|_| person.is_none() || !bridged) {
            let (kind, key) = if person.is_some() { ("m.room.member", "avatar_url") } else { ("m.room.avatar", "url") };
            let mut filter = RoomEventFilter::default();
            filter.types = Some(vec![kind.into()]);
            filter.senders = person.map(|person| vec![person]);
            let mut options = MessagesOptions::backward().from(cursor);
            (options.limit, options.filter) = (UInt::from(PICTURES), filter);
            let page = room.messages(options).await.map_err(errors::refused)?;
            let events: Vec<Value> = page.chunk.iter().map(json).collect();
            for url in addresses(&events, key) {
                if !urls.contains(&url) {
                    urls.push(url);
                }
            }
            next = page.end.filter(|_| !events.is_empty());
        }
        // Those that are not to be had are left out.
        let pictures = join_all(urls.into_iter().map(|url| self.whole_picture(url))).await;
        Ok((pictures.into_iter().flatten().collect(), next))
    }

    /// The address of a message, for somebody who uses Matrix.
    pub async fn message_link(&self, chat: &str, message: &str) -> Result<String> {
        self.check(chat, cap::MSG_LINK)?;
        let id = event_id(message)?;
        let rooms = self.rooms_of(chat)?;
        // Of more than one room, the one that has it.
        let room = if rooms.len() > 1 { self.find_event(chat, &id).await?.0 } else { self.room(chat)? };
        Ok(room.matrix_to_event_permalink(id).await.map_err(errors::refused)?.to_string())
    }
}

/// The name of a member as it is shown.
fn shown_name(member: &RoomMember) -> String {
    let name = member.display_name().map(tidy).filter(|name| !name.is_empty());
    name.unwrap_or_else(|| localpart(member.user_id().as_str()).to_string())
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::Int;
    use serde_json::json;

    use super::*;

    #[test]
    fn text_is_searched_without_accents() {
        assert_eq!(folded("Ángel Núñez"), "angel nunez");
        assert_eq!(folded("I\u{301}ñigo ŁÓDŹ"), "inigo lodz");
        assert_eq!(folded("Анна 山"), "анна 山");
    }

    #[test]
    fn somebody_is_found_by_their_number() {
        let ana = Person {
            id: "@whatsapp_5215500000000:beeper.local".into(),
            phone: Some("+5215500000000".into()),
            username: Some("@anita".into()),
            ..Default::default()
        };
        for query in ["ana", "+52 1 55", "55-0000", "anita", ""] {
            assert!(matches(&ana, "Ana", query), "{query}");
        }
        // The network is not something about her.
        for query in ["eva", "77", "+", "whatsapp_"] {
            assert!(!matches(&ana, "Ana", query), "{query}");
        }
    }

    #[test]
    fn a_level_is_a_role() {
        let of = |level: i32, bridged| role(UserPowerLevel::Int(Int::from(level)), bridged);
        assert_eq!([0, 49, 50, 99, 100].map(|level| of(level, false)), {
            use MemberRole::*;
            [Member, Member, Admin, Admin, Owner]
        });
        assert_eq!([50, 75, 95].map(|level| of(level, true)), {
            use MemberRole::*;
            [Admin, Owner, Owner]
        });
        assert_eq!(role(UserPowerLevel::Infinite, false), MemberRole::Owner);
    }

    #[test]
    fn a_code_is_read_in_groups() {
        assert_eq!(security_code("abcdefghij="), "abcd efgh ij");
    }

    #[test]
    fn each_picture_is_shown_once() {
        let event = |url: &str| json!({"content": {"url": url}});
        let events = [event("mxc://x/b"), event(""), event("mxc://x/a"), event("mxc://x/b"), json!({"content": {}})];
        let urls: Vec<String> = addresses(&events, "url").iter().map(ToString::to_string).collect();
        assert_eq!(urls, ["mxc://x/b", "mxc://x/a"]);
    }
}
