//! Addresses of rooms, people and messages, where they lead, and joining
//! through one.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use confluence_core::backend::{Opened, Refused};
use confluence_core::model::{ChatInfo, ChatSettings};
use matrix_sdk::RoomState;
use matrix_sdk::room_preview::RoomPreview;
use matrix_sdk::ruma::matrix_uri::MatrixId;
use matrix_sdk::ruma::room::JoinRuleSummary;
use matrix_sdk::ruma::{
    MatrixToUri, MatrixUri, OwnedEventId, OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName, OwnedUserId, RoomAliasId,
    RoomId, RoomOrAliasId, UserId,
};

use crate::backend::Session;
use crate::rooms::tidy;
use crate::{errors, say};

const MATRIX_TO: &str = "matrix.to/";
/// How long the picture of a room that is only looked at has.
const PICTURE: Duration = Duration::from_secs(10);

/// What an address names.
#[derive(Debug, Clone, PartialEq)]
enum Address {
    Room {
        id: OwnedRoomOrAliasId,
        /// Servers that know the room.
        via: Vec<OwnedServerName>,
        event: Option<OwnedEventId>,
    },
    Person(OwnedUserId),
}

/// Reads an address, or nothing when it is not one of Matrix.
fn read(link: &str) -> Option<Address> {
    let link = link.trim();
    let web = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
    let (id, via) = if link.starts_with("matrix:") {
        let uri = MatrixUri::parse(link).ok()?;
        (uri.id().clone(), uri.via().to_vec())
    } else if web.starts_with(MATRIX_TO) {
        let uri = MatrixToUri::parse(&format!("https://{web}")).ok()?;
        (uri.id().clone(), uri.via().to_vec())
    } else {
        let id = match link.chars().next()? {
            '#' => MatrixId::RoomAlias(RoomAliasId::parse(link).ok()?),
            '!' => MatrixId::Room(RoomId::parse(link).ok()?),
            '@' => MatrixId::User(UserId::parse(link).ok()?),
            _ => return None,
        };
        (id, Vec::new())
    };
    let room = |id: OwnedRoomOrAliasId, event| Address::Room { id, via, event };
    match id {
        MatrixId::Room(id) => Some(room(id.into(), None)),
        MatrixId::RoomAlias(alias) => Some(room(alias.into(), None)),
        MatrixId::Event(id, event) => Some(room(id, Some(event))),
        MatrixId::User(user) => Some(Address::Person(user)),
        _ => None,
    }
}

fn refuse<T>(why: &str) -> Result<T> {
    Err(Refused(why.into()).into())
}

/// The address of a room to give to others.
fn written(id: &RoomOrAliasId, via: &[OwnedServerName]) -> String {
    match <&RoomId>::try_from(id) {
        Ok(id) => id.matrix_to_uri_via(via.iter().cloned()).to_string(),
        Err(alias) => alias.matrix_to_uri().to_string(),
    }
}

/// Whether the server answered with this status.
fn says(error: &matrix_sdk::Error, status: u16) -> bool {
    error.as_client_api_error().is_some_and(|answer| answer.status_code.as_u16() == status)
}

impl Session {
    /// The room behind the name of one, and the servers that know it.
    async fn resolve(
        &self,
        id: &OwnedRoomOrAliasId,
        via: Vec<OwnedServerName>,
    ) -> Result<(OwnedRoomId, Vec<OwnedServerName>)> {
        let alias = match <&RoomId>::try_from(&**id) {
            Ok(id) => return Ok((id.to_owned(), via)),
            Err(alias) => alias,
        };
        match self.client.resolve_room_alias(alias).await.map_err(matrix_sdk::Error::from) {
            Ok(found) => Ok((found.room_id, if via.is_empty() { found.servers } else { via })),
            Err(e) if says(&e, 404) => refuse(say::LEADS_NOWHERE),
            Err(e) => Err(errors::refused(e).context(say::NO_ANSWER)),
        }
    }

    /// Where an address leads. Nothing is joined, made or sent by it.
    pub async fn open_link(&self, link: &str) -> Result<Opened> {
        match read(link) {
            Some(Address::Person(person)) => match self.direct_room(&person).await {
                Some(room) => Ok(Opened { chat: self.chat_of(&room), ..Default::default() }),
                None => refuse(say::NO_CHAT_YET),
            },
            Some(Address::Room { id, via, event }) => {
                let (id, _) = self.resolve(&id, via).await?;
                // One that was replaced is a part of the chat of the next.
                let chat = self.links.replaced(id.as_str()).unwrap_or_else(|| id.to_string());
                let Some(room) = self.client.get_room(<&RoomId>::try_from(chat.as_str())?) else {
                    return refuse(say::NOT_YOURS);
                };
                if room.is_space() && room.state() == RoomState::Joined {
                    return refuse(say::LEADS_NOWHERE);
                }
                let there = matches!(room.state(), RoomState::Joined | RoomState::Invited);
                if !there || self.host.get_chat(&self.account, &chat).is_none() {
                    return refuse(say::NOT_YOURS);
                }
                Ok(Opened { chat, message: event.map(|event| event.to_string()), ..Default::default() })
            }
            None => refuse(say::LEADS_NOWHERE),
        }
    }

    /// What a room is, before anybody joins it.
    pub async fn invite_preview(&self, link: &str) -> Result<ChatInfo> {
        let Some(Address::Room { id, via, .. }) = read(link) else { return refuse(say::LEADS_NOWHERE) };
        let (room, via) = self.resolve(&id, via).await?;
        let mut info = ChatInfo {
            account: self.account.clone(),
            chat: room.to_string(),
            // All there is to tell of a room that is kept to its members.
            name: id.to_string(),
            link: Some(written(&id, &via)),
            ..Default::default()
        };
        let preview = match self.client.get_room_preview((&*room).into(), via.clone()).await {
            Ok(preview) => preview,
            Err(e) => {
                log::debug!("[matrix] nothing is told of {room}: {e}");
                self.why_untold(room, &id, via).await?;
                return Ok(info);
            }
        };
        let alias = preview.canonical_alias.map(|alias| alias.to_string());
        if let Some(name) = preview.name.map(|name| tidy(&name)).filter(|name| !name.is_empty()).or(alias) {
            info.name = name;
        }
        info.about = preview.topic.filter(|topic| !topic.trim().is_empty());
        info.members = Some(preview.num_joined_members.try_into().unwrap_or(u32::MAX));
        let approval = matches!(preview.join_rule, Some(JoinRuleSummary::Knock | JoinRuleSummary::KnockRestricted(_)));
        info.settings = ChatSettings { approval: Some(approval), ..Default::default() };
        if let Some(url) = preview.avatar_url {
            let path = self.avatar_path(&url);
            if let Ok(Err(e)) = tokio::time::timeout(PICTURE, self.fetch_small(&url, &path)).await {
                log::debug!("[matrix] picture of {room}: {e:#}");
            }
            info.picture = path.exists().then(|| path.to_str().map(str::to_string)).flatten();
        }
        Ok(info)
    }

    /// Whether nothing is told of a room because its server keeps it to itself,
    /// and not because there was no answer. The library tries more than one way
    /// and does not say why the last one failed, so the first is asked again.
    /// Of a room that does not exist servers say the same as of one that may
    /// not be seen.
    async fn why_untold(&self, room: OwnedRoomId, id: &RoomOrAliasId, via: Vec<OwnedServerName>) -> Result<()> {
        match RoomPreview::from_room_summary(&self.client, room, id, via).await {
            Err(e) if !errors::absent(&e) && !errors::unrecognized(&e) => {
                Err(errors::refused(e).context(say::NO_ANSWER))
            }
            _ => Ok(()),
        }
    }

    /// Joins the room of an address, or asks to be let in. The id of a chat
    /// that waits for an answer gets that answer. Returns the id of the chat.
    pub async fn join_chat(self: &Arc<Self>, link: &str, accept: bool) -> Result<String> {
        let link = link.trim();
        let Some(Address::Room { id, via, .. }) = read(link) else { return refuse(say::LEADS_NOWHERE) };
        let (room, via) = self.resolve(&id, via).await?;
        if let Some(known) = self.client.get_room(&room) {
            let waits = matches!(known.state(), RoomState::Joined | RoomState::Invited | RoomState::Knocked);
            if waits || !accept || known.is_tombstoned() {
                return self.answer(room.as_str(), accept).await;
            }
        }
        if !accept {
            return refuse(say::NOT_YOURS);
        }
        let rule = self.client.get_room_preview((&*room).into(), via.clone()).await.ok();
        let rule = rule.and_then(|preview| preview.join_rule);
        if !matches!(rule, Some(JoinRuleSummary::Knock)) {
            match self.client.join_room_by_id_or_alias(&id, &via).await {
                Ok(joined) => return Ok(joined.room_id().to_string()),
                Err(e) if says(&e, 404) => return refuse(say::LEADS_NOWHERE),
                Err(e) if !says(&e, 403) => return Err(errors::refused(e).context(say::NOT_CHANGED)),
                // Those who may ask can still do it.
                Err(_) if matches!(rule, None | Some(JoinRuleSummary::KnockRestricted(_))) => {}
                Err(_) => return refuse(say::INVITATION_NEEDED),
            }
        }
        match self.client.knock(room.clone().into(), None, via).await {
            Ok(asked) => {
                self.knocked(&asked).await;
                Ok(room.to_string())
            }
            // A room of an old version knows no requests, which is no error of
            // its own.
            Err(e) if says(&e, 403) || says(&e, 400) => refuse(say::INVITATION_NEEDED),
            Err(e) => Err(errors::refused(e).context(say::NOT_CHANGED)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str, via: &[&str], event: Option<&str>) -> Option<Address> {
        Some(Address::Room {
            id: OwnedRoomOrAliasId::try_from(id).unwrap(),
            via: via.iter().map(|server| OwnedServerName::try_from(*server).unwrap()).collect(),
            event: event.map(|event| OwnedEventId::try_from(event).unwrap()),
        })
    }

    #[test]
    fn matrix_to_links_are_understood() {
        assert_eq!(read(" https://matrix.to/#/%23hikes:x.org "), room("#hikes:x.org", &[], None));
        assert_eq!(read("matrix.to/#/#hikes:x.org"), room("#hikes:x.org", &[], None));
        let message = "https://matrix.to/#/!a:x.org/$e:x.org?via=x.org&via=y.org";
        assert_eq!(read(message), room("!a:x.org", &["x.org", "y.org"], Some("$e:x.org")));
        assert_eq!(read("matrix:r/hikes:x.org"), room("#hikes:x.org", &[], None));
        assert_eq!(read("matrix:roomid/a:x.org/e/e:x.org?via=y.org"), room("!a:x.org", &["y.org"], Some("$e:x.org")));
        assert_eq!(read("#hikes:x.org"), room("#hikes:x.org", &[], None));
        assert_eq!(read("!a:x.org"), room("!a:x.org", &[], None));
        // The newest rooms have an id without a server.
        let new = "!31hneApxJ_1o-63DmFrpeqnkFfWppnzWso1JvH3ogLM";
        assert_eq!(read(new), room(new, &[], None));
        let ana = Some(Address::Person(OwnedUserId::try_from("@ana:x.org").unwrap()));
        assert_eq!(read("https://matrix.to/#/@ana:x.org"), ana);
        assert_eq!(read("matrix:u/ana:x.org?action=chat"), ana);
        assert_eq!(read("@ana:x.org"), ana);
        for other in ["", "hello", "https://example.org/#/#a:b", "https://matrix.to/", "#nothing", "+34600"] {
            assert_eq!(read(other), None, "{other}");
        }
    }
}
