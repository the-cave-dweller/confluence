//! People, groups and channels: how they are numbered and what is known of
//! each.
//!
//! Confluence files a chat under the number bots use for it: users keep their
//! own, basic groups are negative and channels start at -1000000000000.

use grammers_tl_types as tl;
use confluence_core::model::ChatKind;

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
}

fn username(single: &Option<String>, many: &Option<Vec<tl::enums::Username>>) -> Option<String> {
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
        gone: false,
        partial: u.min,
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
            ..Peer::default()
        },
        Chat::Forbidden(c) => Peer { id: -c.id, kind: Kind::Group, name: c.title.clone(), ..Peer::default() },
        Chat::Channel(c) => Peer {
            id: channel(c.id),
            kind: if c.broadcast { Kind::Channel } else { Kind::Supergroup },
            hash: c.access_hash.filter(|_| !c.min),
            name: c.title.clone(),
            username: username(&c.username, &c.usernames),
            photo: photo(&c.photo),
            gone: c.left,
            partial: c.min,
            ..Peer::default()
        },
        Chat::ChannelForbidden(c) => Peer {
            id: channel(c.id),
            kind: if c.broadcast { Kind::Channel } else { Kind::Supergroup },
            hash: Some(c.access_hash),
            name: c.title.clone(),
            gone: true,
            ..Peer::default()
        },
        // Communities only group other chats.
        Chat::Empty(_) | Chat::Community(_) | Chat::CommunityForbidden(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{supergroup, user};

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
