//! People, groups and channels: how they are numbered and what is known of
//! each.
//!
//! Confluence files a chat under the number bots use for it: users keep their
//! own, basic groups are negative and channels start at -1000000000000.

use grammers_tl_types as tl;
use confluence_core::model::ChatKind;
use serde::{Deserialize, Serialize};
use tl::Deserializable;

use crate::words;

const CHANNEL_BASE: i64 = 1_000_000_000_000;

pub fn channel(id: i64) -> i64 {
    -(CHANNEL_BASE + id)
}

/// The channel's own number, for channels and supergroups.
pub fn as_channel(id: i64) -> Option<i64> {
    (id < -CHANNEL_BASE).then_some(-id - CHANNEL_BASE)
}

pub fn of(peer: &tl::enums::Peer) -> i64 {
    match peer {
        tl::enums::Peer::User(p) => p.user_id,
        tl::enums::Peer::Chat(p) => -p.chat_id,
        tl::enums::Peer::Channel(p) => channel(p.channel_id),
    }
}

pub fn of_dialog(peer: &tl::enums::DialogPeer) -> Option<i64> {
    match peer {
        tl::enums::DialogPeer::Peer(p) => Some(of(&p.peer)),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    User,
    Group,
    Supergroup,
    Channel,
}

impl Kind {
    pub fn chat(self) -> ChatKind {
        match self {
            Kind::User => ChatKind::Direct,
            Kind::Group | Kind::Supergroup => ChatKind::Group,
            Kind::Channel => ChatKind::Channel,
        }
    }

    pub fn code(self) -> i64 {
        self as i64
    }

    pub fn from_code(code: i64) -> Self {
        [Kind::User, Kind::Group, Kind::Supergroup, Kind::Channel].get(code as usize).copied().unwrap_or_default()
    }
}

/// What is true of a peer, one bit each. The side store keeps them, so a bit
/// never changes its meaning.
pub mod flag {
    // People.
    pub const DELETED: u32 = 1;
    pub const CONTACT: u32 = 1 << 1;
    pub const MUTUAL: u32 = 1 << 2;
    pub const PREMIUM: u32 = 1 << 3;
    pub const SUPPORT: u32 = 1 << 4;
    pub const VERIFIED: u32 = 1 << 5;
    pub const SCAM: u32 = 1 << 6;
    pub const FAKE: u32 = 1 << 7;
    /// A bot nobody can add to a group.
    pub const NO_GROUPS: u32 = 1 << 8;
    /// Only contacts and subscribers may write to this person.
    pub const NEEDS_PREMIUM: u32 = 1 << 9;
    pub const RESTRICTED: u32 = 1 << 10;
    // Groups and channels.
    pub const CREATOR: u32 = 1 << 11;
    pub const LEFT: u32 = 1 << 12;
    pub const DEACTIVATED: u32 = 1 << 13;
    /// Nothing may be saved or forwarded from there.
    pub const PROTECTED: u32 = 1 << 14;
    pub const GIGAGROUP: u32 = 1 << 15;
    pub const FORUM: u32 = 1 << 16;
    pub const SLOW_MODE: u32 = 1 << 17;
    pub const JOIN_TO_SEND: u32 = 1 << 18;
    pub const JOIN_REQUEST: u32 = 1 << 19;
    /// A group with a channel, or a channel with a group.
    pub const LINKED: u32 = 1 << 20;
    /// Closed to this account: thrown out, or banned.
    pub const FORBIDDEN: u32 = 1 << 21;
    /// A channel whose posts say who wrote them.
    pub const SIGNATURES: u32 = 1 << 22;
}

/// The bits of `chatAdminRights` that count here.
pub mod right {
    pub const CHANGE_INFO: u32 = 1;
    pub const POST: u32 = 1 << 1;
    pub const EDIT: u32 = 1 << 2;
    pub const DELETE: u32 = 1 << 3;
    pub const BAN: u32 = 1 << 4;
    pub const INVITE: u32 = 1 << 5;
    pub const PIN: u32 = 1 << 7;
    pub const ADD_ADMINS: u32 = 1 << 9;
    pub const ANONYMOUS: u32 = 1 << 10;
    pub const CALLS: u32 = 1 << 11;
    pub const TOPICS: u32 = 1 << 13;
    pub const RANKS: u32 = 1 << 18;
}

/// The bits of `chatBannedRights`: what is NOT allowed.
pub mod ban {
    pub const VIEW: u32 = 1;
    pub const SEND: u32 = 1 << 1;
    pub const MEDIA: u32 = 1 << 2;
    pub const STICKERS: u32 = 1 << 3;
    pub const GIFS: u32 = 1 << 4;
    pub const GAMES: u32 = 1 << 5;
    pub const INLINE: u32 = 1 << 6;
    pub const LINKS: u32 = 1 << 7;
    pub const POLLS: u32 = 1 << 8;
    pub const CHANGE_INFO: u32 = 1 << 10;
    pub const INVITE: u32 = 1 << 15;
    pub const PIN: u32 = 1 << 17;
    pub const TOPICS: u32 = 1 << 18;
    pub const PHOTOS: u32 = 1 << 19;
    pub const VIDEOS: u32 = 1 << 20;
    pub const ROUND: u32 = 1 << 21;
    pub const AUDIOS: u32 = 1 << 22;
    pub const VOICES: u32 = 1 << 23;
    pub const FILES: u32 = 1 << 24;
    pub const PLAIN: u32 = 1 << 25;
    /// To give oneself a tag.
    pub const OWN_TAG: u32 = 1 << 26;
    pub const REACTIONS: u32 = 1 << 27;
}

/// When a person was last there, as far as it is told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    /// There, and gone after this second unless there is news.
    Online { until: i32 },
    Offline { since: i32 },
    /// No more than about when. `hidden`: because the own time is not told.
    Recently { hidden: bool },
    Week { hidden: bool },
    Month { hidden: bool },
    LongAgo,
}

impl Status {
    pub fn of(status: &tl::enums::UserStatus) -> Self {
        use tl::enums::UserStatus as S;
        match status {
            S::Online(s) => Status::Online { until: s.expires },
            S::Offline(s) => Status::Offline { since: s.was_online },
            S::Recently(s) => Status::Recently { hidden: s.by_me },
            S::LastWeek(s) => Status::Week { hidden: s.by_me },
            S::LastMonth(s) => Status::Month { hidden: s.by_me },
            S::Empty => Status::LongAgo,
        }
    }

    /// Kind and number, as the side store keeps it.
    pub fn code(self) -> (i64, i64) {
        match self {
            Status::Online { until } => (0, until.into()),
            Status::Offline { since } => (1, since.into()),
            Status::Recently { hidden } => (2, hidden.into()),
            Status::Week { hidden } => (3, hidden.into()),
            Status::Month { hidden } => (4, hidden.into()),
            Status::LongAgo => (5, 0),
        }
    }

    pub fn from_code(kind: i64, number: i64) -> Option<Self> {
        let (time, hidden) = (i32::try_from(number).unwrap_or_default(), number != 0);
        Some(match kind {
            0 => Status::Online { until: time },
            1 => Status::Offline { since: time },
            2 => Status::Recently { hidden },
            3 => Status::Week { hidden },
            4 => Status::Month { hidden },
            5 => Status::LongAgo,
            _ => return None,
        })
    }

    /// Whether the person is there at this second.
    pub fn is_online(self, now: i64) -> bool {
        matches!(self, Status::Online { until } if i64::from(until) > now)
    }
}

/// One of the public names of somebody who has several.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Name {
    pub name: String,
    pub active: bool,
    /// The one that can be changed in the settings.
    pub main: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Peer {
    pub id: i64,
    pub kind: Kind,
    /// Proof that we have met this peer; requests about it must carry it.
    pub hash: Option<i64>,
    pub name: String,
    pub username: Option<String>,
    pub phone: Option<String>,
    /// Current profile picture and where it is stored.
    pub photo: Option<i64>,
    pub bot: bool,
    pub me: bool,
    /// A channel left or forbidden, or a group that became a supergroup.
    pub gone: bool,
    /// Shortened description: good for a name, not for requests.
    pub partial: bool,
    /// What else is true of it, see `flag`.
    pub flags: u32,
    /// What I may do there as an admin, see `right`; `None` when I am none.
    pub admin: Option<u32>,
    /// What I am not allowed there, and until when; `None` has no end. And
    /// what nobody is who is no admin. See `ban`.
    pub banned: Option<u32>,
    pub banned_until: Option<i32>,
    pub default_banned: Option<u32>,
    pub members: Option<i32>,
    pub status: Option<Status>,
    /// The custom emoji beside the name, and until when.
    pub emoji_status: Option<i64>,
    pub emoji_until: Option<i32>,
    /// Both parts of a person's name, the way I have it.
    pub first: Option<String>,
    pub last: Option<String>,
    /// All public names, when there is more than the one.
    pub names: Vec<Name>,
    /// When a group or channel was made. Of a supergroup or channel that is
    /// told to its creator only: the others get when they joined.
    pub created: Option<i32>,
}

impl Peer {
    pub fn input(&self) -> Option<tl::enums::InputPeer> {
        Some(match self.kind {
            Kind::User => tl::types::InputPeerUser { user_id: self.id, access_hash: self.hash? }.into(),
            Kind::Group => tl::types::InputPeerChat { chat_id: -self.id }.into(),
            Kind::Supergroup | Kind::Channel => {
                tl::types::InputPeerChannel { channel_id: as_channel(self.id)?, access_hash: self.hash? }.into()
            }
        })
    }

    /// A person as the requests about people name them.
    pub fn input_user(&self) -> Option<tl::enums::InputUser> {
        match (self.kind, self.me) {
            (Kind::User, true) => Some(tl::enums::InputUser::UserSelf),
            (Kind::User, false) => Some(tl::types::InputUser { user_id: self.id, access_hash: self.hash? }.into()),
            _ => None,
        }
    }

    pub fn input_channel(&self) -> Option<tl::enums::InputChannel> {
        Some(tl::types::InputChannel { channel_id: as_channel(self.id)?, access_hash: self.hash? }.into())
    }

    /// Whether this is true of it: one of `flag`.
    pub fn is(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// Whether the account is no part of this group or channel, whoever put an
    /// end to it.
    pub fn is_out(&self) -> bool {
        self.gone || self.is(flag::LEFT | flag::FORBIDDEN | flag::DEACTIVATED)
    }

    /// Whether the creator or an admin of the group or channel is asking.
    pub fn is_admin(&self) -> bool {
        self.is(flag::CREATOR) || self.admin.is_some()
    }

    /// Whether I may do this there as an admin: one of `right`.
    pub fn may(&self, right: u32) -> bool {
        self.is(flag::CREATOR) || self.admin.is_some_and(|rights| rights & right != 0)
    }

    /// Whether I am kept from doing this there, by a ban of my own or by what
    /// holds for every member: one of `ban`.
    pub fn is_kept_from(&self, what: u32) -> bool {
        !self.is_admin() && (forbids(self.banned, what) || forbids(self.default_banned, what))
    }

    /// The same peer at this second: a ban that is over is none.
    pub fn at(mut self, now: i64) -> Self {
        if self.banned_until.is_some_and(|until| i64::from(until) <= now) {
            (self.banned, self.banned_until) = (None, None);
        }
        self
    }
}

/// Whether these bans cover something. The older, wider ones hold for all that
/// was split off them since.
pub fn forbids(bans: Option<u32>, what: u32) -> bool {
    const SENT: u32 = ban::MEDIA | ban::STICKERS | ban::GIFS | ban::GAMES | ban::INLINE | ban::LINKS | ban::POLLS;
    const FILES: u32 = ban::PHOTOS | ban::VIDEOS | ban::ROUND | ban::AUDIOS | ban::VOICES | ban::FILES;
    let mut all = bans.unwrap_or(0);
    if all & ban::VIEW != 0 {
        return true;
    }
    if all & ban::SEND != 0 {
        all |= SENT | ban::PLAIN;
    }
    if all & ban::MEDIA != 0 {
        all |= FILES;
    }
    all & what != 0
}

/// The bits of a set of rights, which is how Telegram sends one.
fn bits(rights: &impl tl::Serializable) -> u32 {
    let bytes = rights.to_bytes();
    bytes.first_chunk().map_or(0, |bytes| u32::from_le_bytes(*bytes))
}

/// The bits of an admin's rights.
pub fn admin_bits(rights: &tl::enums::ChatAdminRights) -> u32 {
    let tl::enums::ChatAdminRights::Rights(rights) = rights;
    bits(rights)
}

/// The other way round.
pub fn admin_rights(bits: u32) -> tl::enums::ChatAdminRights {
    tl::types::ChatAdminRights::from_bytes(&bits.to_le_bytes()).expect("rights are nothing but bits").into()
}

/// Bans and until when they hold.
pub fn bans(rights: &tl::enums::ChatBannedRights) -> (u32, Option<i32>) {
    let tl::enums::ChatBannedRights::Rights(rights) = rights;
    (bits(rights), end(rights.until_date))
}

/// The other way round; `until` 0 has no end.
pub fn banned_rights(bits: u32, until: i32) -> tl::enums::ChatBannedRights {
    let bytes = [bits.to_le_bytes(), until.to_le_bytes()].concat();
    tl::types::ChatBannedRights::from_bytes(&bytes).expect("bans are nothing but bits and a date").into()
}

/// Telegram writes "for ever" in two ways.
fn end(date: i32) -> Option<i32> {
    (date > 0 && date < i32::MAX).then_some(date)
}

fn flags(all: &[(bool, u32)]) -> u32 {
    all.iter().filter(|(is, _)| *is).fold(0, |flags, (_, flag)| flags | flag)
}

fn emoji_status(status: &Option<tl::enums::EmojiStatus>) -> (Option<i64>, Option<i32>) {
    match status {
        Some(tl::enums::EmojiStatus::Status(s)) => (Some(s.document_id), s.until),
        Some(tl::enums::EmojiStatus::Collectible(s)) => (Some(s.document_id), s.until),
        _ => (None, None),
    }
}

/// All the public names, when there are several.
pub fn names(many: Option<&[tl::enums::Username]>) -> Vec<Name> {
    let many = many.unwrap_or_default();
    let name = |tl::enums::Username::Username(u): &tl::enums::Username| Name {
        name: u.username.clone(),
        active: u.active,
        main: u.editable,
    };
    if many.len() > 1 { many.iter().map(name).collect() } else { Vec::new() }
}

pub fn username(single: &Option<String>, many: &Option<Vec<tl::enums::Username>>) -> Option<String> {
    let active = many.iter().flatten().find_map(|tl::enums::Username::Username(u)| u.active.then(|| u.username.clone()));
    single.clone().or(active).filter(|u| !u.is_empty())
}

fn photo(photo: &tl::enums::ChatPhoto) -> Option<i64> {
    match photo {
        tl::enums::ChatPhoto::Photo(p) => Some(p.photo_id),
        tl::enums::ChatPhoto::Empty => None,
    }
}

pub fn full_name(first: Option<&str>, last: Option<&str>) -> String {
    [first, last].into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn from_user(user: &tl::enums::User) -> Option<Peer> {
    let tl::enums::User::User(u) = user else { return None };
    let username = username(&u.username, &u.usernames);
    let phone = u.phone.clone().filter(|p| !p.is_empty()).map(|p| format!("+{}", p.trim_start_matches('+')));
    let mut name = full_name(u.first_name.as_deref(), u.last_name.as_deref());
    if u.deleted {
        name = words::DELETED_ACCOUNT.into();
    } else if name.is_empty() {
        name = username.clone().or_else(|| phone.clone()).unwrap_or_else(|| words::fill(words::SOME_USER, u.id));
    }
    let (emoji_status, emoji_until) = emoji_status(&u.emoji_status);
    Some(Peer {
        id: u.id,
        kind: Kind::User,
        hash: u.access_hash.filter(|_| !u.min),
        name,
        username,
        phone,
        photo: match &u.photo {
            Some(tl::enums::UserProfilePhoto::Photo(p)) => Some(p.photo_id),
            _ => None,
        },
        bot: u.bot,
        me: u.is_self,
        partial: u.min,
        flags: flags(&[
            (u.deleted, flag::DELETED),
            (u.contact, flag::CONTACT),
            (u.mutual_contact, flag::MUTUAL),
            (u.premium, flag::PREMIUM),
            (u.support, flag::SUPPORT),
            (u.verified, flag::VERIFIED),
            (u.scam, flag::SCAM),
            (u.fake, flag::FAKE),
            (u.bot_nochats, flag::NO_GROUPS),
            (u.contact_require_premium, flag::NEEDS_PREMIUM),
            (u.restricted, flag::RESTRICTED),
        ]),
        status: u.status.as_ref().map(Status::of),
        emoji_status,
        emoji_until,
        first: u.first_name.clone().filter(|n| !n.is_empty()),
        last: u.last_name.clone().filter(|n| !n.is_empty()),
        names: names(u.usernames.as_deref()),
        ..Peer::default()
    })
}

pub fn from_chat(chat: &tl::enums::Chat) -> Option<Peer> {
    use tl::enums::Chat;
    Some(match chat {
        Chat::Chat(c) => Peer {
            id: -c.id,
            kind: Kind::Group,
            name: c.title.clone(),
            photo: photo(&c.photo),
            gone: c.migrated_to.is_some(),
            flags: flags(&[
                (c.creator, flag::CREATOR),
                (c.left, flag::LEFT),
                (c.deactivated, flag::DEACTIVATED),
                (c.noforwards, flag::PROTECTED),
            ]),
            admin: c.admin_rights.as_ref().map(admin_bits),
            default_banned: c.default_banned_rights.as_ref().map(|r| bans(r).0),
            members: Some(c.participants_count),
            created: Some(c.date).filter(|at| *at > 0),
            ..Peer::default()
        },
        Chat::Forbidden(c) => Peer {
            id: -c.id,
            kind: Kind::Group,
            name: c.title.clone(),
            flags: flag::FORBIDDEN,
            ..Peer::default()
        },
        Chat::Channel(c) => Peer {
            id: channel(c.id),
            kind: if c.broadcast { Kind::Channel } else { Kind::Supergroup },
            hash: c.access_hash.filter(|_| !c.min),
            name: c.title.clone(),
            username: username(&c.username, &c.usernames),
            photo: photo(&c.photo),
            gone: c.left,
            partial: c.min,
            flags: flags(&[
                (c.creator, flag::CREATOR),
                (c.left, flag::LEFT),
                (c.verified, flag::VERIFIED),
                (c.scam, flag::SCAM),
                (c.fake, flag::FAKE),
                (c.restricted, flag::RESTRICTED),
                (c.noforwards, flag::PROTECTED),
                (c.gigagroup, flag::GIGAGROUP),
                (c.forum, flag::FORUM),
                (c.slowmode_enabled, flag::SLOW_MODE),
                (c.join_to_send, flag::JOIN_TO_SEND),
                (c.join_request, flag::JOIN_REQUEST),
                (c.has_link, flag::LINKED),
                (c.signatures, flag::SIGNATURES),
            ]),
            admin: c.admin_rights.as_ref().map(admin_bits),
            banned: c.banned_rights.as_ref().map(|r| bans(r).0),
            banned_until: c.banned_rights.as_ref().and_then(|r| bans(r).1),
            default_banned: c.default_banned_rights.as_ref().map(|r| bans(r).0),
            members: c.participants_count,
            emoji_status: emoji_status(&c.emoji_status).0,
            emoji_until: emoji_status(&c.emoji_status).1,
            names: names(c.usernames.as_deref()),
            created: Some(c.date).filter(|at| c.creator && *at > 0),
            ..Peer::default()
        },
        Chat::ChannelForbidden(c) => Peer {
            id: channel(c.id),
            kind: if c.broadcast { Kind::Channel } else { Kind::Supergroup },
            hash: Some(c.access_hash),
            name: c.title.clone(),
            gone: true,
            flags: flag::FORBIDDEN,
            banned_until: c.until_date.and_then(end),
            ..Peer::default()
        },
        // Communities only group other chats.
        Chat::Empty(_) | Chat::Community(_) | Chat::CommunityForbidden(_) => return None,
    })
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// How updates name the peer with this number.
    pub fn peer(id: i64) -> tl::enums::Peer {
        match as_channel(id) {
            Some(channel_id) => tl::types::PeerChannel { channel_id }.into(),
            None if id < 0 => tl::types::PeerChat { chat_id: -id }.into(),
            None => tl::types::PeerUser { user_id: id }.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SideStore;
    use crate::tests::{admin_rights, banned_rights, supergroup, user};

    #[test]
    fn numbers_tell_the_kinds_apart() {
        let c: tl::enums::Peer = tl::types::PeerChannel { channel_id: 42 }.into();
        assert_eq!(of(&c), -1_000_000_000_042);
        assert_eq!(as_channel(of(&c)), Some(42));
        let g: tl::enums::Peer = tl::types::PeerChat { chat_id: 42 }.into();
        assert_eq!((of(&g), as_channel(of(&g))), (-42, None));
        assert_eq!(as_channel(42), None);
    }

    #[test]
    fn people_get_the_best_name_there_is() {
        let name = |change: fn(&mut tl::types::User)| {
            let mut u = user(7, "Ana");
            change(&mut u);
            from_user(&u.into()).unwrap().name
        };
        assert_eq!(name(|u| u.last_name = Some("López".into())), "Ana López");
        assert_eq!(name(|u| (u.first_name, u.username) = (None, Some("ana".into()))), "ana");
        assert_eq!(name(|u| (u.first_name, u.phone) = (None, Some("34600".into()))), "+34600");
        assert_eq!(name(|u| u.first_name = None), "User 7");
        assert_eq!(name(|u| u.deleted = true), "Deleted account");
    }

    #[test]
    fn rights_survive_the_store() {
        let s = SideStore::in_memory();
        let mut c = supergroup(9, "Trip");
        (c.creator, c.forum, c.slowmode_enabled, c.participants_count) = (true, true, true, Some(40));
        c.admin_rights = Some(admin_rights(right::DELETE | right::PIN));
        c.banned_rights = Some(banned_rights(ban::MEDIA, 1_700_000_000));
        c.default_banned_rights = Some(banned_rights(ban::PIN, i32::MAX));
        let status = |document_id, until| tl::types::EmojiStatus { document_id, until }.into();
        c.emoji_status = Some(status(77, Some(1_800_000_000)));
        let name = |username: &str, active, editable| {
            tl::types::Username { username: username.into(), active, editable, deletable: false, expired: false }.into()
        };
        (c.usernames, c.date) = (Some(vec![name("trip", true, true), name("trips", false, false)]), 1_600_000_000);
        let trip = from_chat(&c.into()).unwrap();
        assert_eq!(trip.flags, flag::CREATOR | flag::FORUM | flag::SLOW_MODE);
        assert_eq!((trip.names.len(), trip.created), (2, Some(1_600_000_000)));
        assert_eq!((trip.admin, trip.banned), (Some(right::DELETE | right::PIN), Some(ban::MEDIA)));
        assert_eq!((trip.banned_until, trip.default_banned), (Some(1_700_000_000), Some(ban::PIN)));
        assert_eq!((trip.members, trip.emoji_status, trip.emoji_until), (Some(40), Some(77), Some(1_800_000_000)));
        s.learn(&trip).unwrap();
        assert_eq!(s.peer(trip.id).unwrap(), Some(trip.clone()));

        let mut u = user(7, "Ana");
        (u.contact, u.verified, u.premium) = (true, true, true);
        u.last_name = Some("López".into());
        let every = [
            tl::enums::UserStatus::Empty,
            tl::types::UserStatusOnline { expires: 5 }.into(),
            tl::types::UserStatusOffline { was_online: 6 }.into(),
            tl::types::UserStatusRecently { by_me: true }.into(),
            tl::types::UserStatusLastWeek { by_me: false }.into(),
            tl::types::UserStatusLastMonth { by_me: true }.into(),
        ];
        for status in every {
            u.status = Some(status);
            let ana = from_user(&u.clone().into()).unwrap();
            assert_eq!(ana.flags, flag::CONTACT | flag::VERIFIED | flag::PREMIUM);
            s.learn(&ana).unwrap();
            assert_eq!(s.peer(7).unwrap(), Some(ana));
        }
    }

    #[test]
    fn a_min_channel_does_not_wipe_known_rights() {
        let s = SideStore::in_memory();
        let mut c = supergroup(9, "Trip");
        c.admin_rights = Some(admin_rights(right::DELETE));
        c.participants_count = Some(40);
        let trip = from_chat(&c.into()).unwrap();
        s.learn(&trip).unwrap();
        let short = tl::types::Channel { min: true, access_hash: Some(1), ..supergroup(9, "Trip") };
        s.learn(&from_chat(&short.into()).unwrap()).unwrap();
        let known = s.peer(trip.id).unwrap().unwrap();
        assert_eq!(known, trip);
        // A whole one without rights takes them back; how many there are is
        // left out more often than not.
        s.learn(&from_chat(&supergroup(9, "Trip").into()).unwrap()).unwrap();
        let known = s.peer(trip.id).unwrap().unwrap();
        assert_eq!((known.admin, known.members), (None, Some(40)));
    }

    #[test]
    fn forbidden_channel_is_banned_until() {
        let forbidden = |until_date| {
            let c = tl::types::ChannelForbidden {
                broadcast: false,
                megagroup: true,
                monoforum: false,
                id: 9,
                access_hash: 5,
                title: "Trip".into(),
                until_date,
            };
            from_chat(&c.into()).unwrap()
        };
        let banned = forbidden(Some(1_800_000_000));
        assert!(banned.gone && banned.is(flag::FORBIDDEN));
        assert_eq!((banned.banned_until, forbidden(None).banned_until), (Some(1_800_000_000), None));
        // Two ways to say that there is no end.
        assert_eq!((forbidden(Some(0)).banned_until, forbidden(Some(i32::MAX)).banned_until), (None, None));
    }

    #[test]
    fn a_ban_covers_what_was_split_off_it() {
        assert!(forbids(Some(ban::SEND), ban::PLAIN) && forbids(Some(ban::SEND), ban::VOICES));
        assert!(forbids(Some(ban::MEDIA), ban::PHOTOS) && !forbids(Some(ban::MEDIA), ban::PLAIN));
        assert!(forbids(Some(ban::VIEW), ban::REACTIONS) && !forbids(None, ban::SEND));
        // One that is over is none.
        let peer = Peer { banned: Some(ban::SEND), banned_until: Some(100), ..Peer::default() };
        assert_eq!(peer.clone().at(99).banned, Some(ban::SEND));
        assert_eq!((peer.clone().at(100).banned, peer.at(100).banned_until), (None, None));
    }

    #[test]
    fn shortened_peers_cannot_be_asked_about() {
        let mut u = user(7, "Ana");
        assert!(from_user(&u.clone().into()).unwrap().input().is_some());
        u.min = true;
        let p = from_user(&u.into()).unwrap();
        assert!(p.partial && p.input().is_none());
        let mut c = supergroup(9, "Trip");
        c.broadcast = true;
        let p = from_chat(&c.into()).unwrap();
        assert_eq!((p.kind.chat(), p.id), (ChatKind::Channel, channel(9)));
    }
}
