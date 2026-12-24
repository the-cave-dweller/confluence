//! Addresses of chats, the links that let people into a group or channel, and
//! getting in by one.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::{ChatInfo, ChatSettings, InviteLink, MemberRole, Membership};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::background::Errand;
use crate::ids::ChatRef;
use crate::info::{self, Full};
use crate::link::{Link, Pauses};
use crate::manage::agreed;
use crate::peers::{self, Kind};
use crate::shared::Shared;
use crate::{contacts, errors, members, pages, updates, words};

/// Links asked for at once: those in use, and those revoked.
const LINKS: i32 = 50;

// Addresses

/// Where an address leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    /// By an invitation, of which this is what tells it from the others.
    Invite(String),
    /// To whoever has this public name.
    Name(String),
    /// To whoever has this phone number, with its `+`.
    Number(String),
    /// To a chat by its number.
    Chat(ChatRef),
}

/// What stands where a public name could and is none.
const NOT_NAMES: [&str; 22] = [
    "a", "addemoji", "addlist", "addstickers", "addtheme", "bg", "boost", "c", "confirmphone", "contact", "giftcode",
    "invoice", "iv", "joinchat", "k", "login", "m", "nft", "proxy", "s", "setlanguage", "share",
];

fn name(text: &str) -> Option<Address> {
    let letters = text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let is_name = letters && text.starts_with(|c: char| c.is_ascii_alphabetic());
    (is_name && !NOT_NAMES.contains(&text.to_ascii_lowercase().as_str())).then(|| Address::Name(text.into()))
}

fn invite(hash: &str) -> Option<Address> {
    let is_hash = !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    is_hash.then(|| Address::Invite(hash.into()))
}

/// What follows the host of a link.
fn path(path: &str) -> Option<Address> {
    let path = path.split(['?', '#']).next()?;
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?;
    if let Some(hash) = first.strip_prefix('+') {
        let is_number = hash.bytes().all(|b| b.is_ascii_digit()) && !hash.is_empty();
        return if is_number { Some(Address::Number(format!("+{hash}"))) } else { invite(hash) };
    }
    match first {
        "joinchat" => invite(parts.next()?),
        // A message of a chat without a public name.
        "c" => {
            let number = parts.next()?.parse().ok().filter(|n: &i64| *n > 0)?;
            Some(Address::Chat(peers::channel(number).into()))
        }
        first => name(first),
    }
}

/// One value of a `tg:` link.
fn value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// Reads an address the user typed or followed: a link, `@name` or the number
/// of a chat.
pub fn address(text: &str) -> Option<Address> {
    let text = text.trim();
    if let Some(typed) = text.strip_prefix('@') {
        return name(typed);
    }
    if let Some(link) = text.strip_prefix("tg:") {
        let (what, query) = link.trim_start_matches('/').split_once('?')?;
        return match what.trim_end_matches('/') {
            "join" => invite(value(query, "invite")?),
            "resolve" => match (value(query, "domain"), value(query, "phone")) {
                (Some(domain), _) => name(domain),
                (_, Some(phone)) => path(&format!("+{phone}")),
                _ => None,
            },
            _ => None,
        };
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    if let Some((host, rest)) = rest.split_once('/')
        && ["t.me", "telegram.me", "telegram.dog"].iter().any(|own| host.eq_ignore_ascii_case(own))
    {
        return path(rest);
    }
    ChatRef::parse(text).ok().map(Address::Chat)
}

// The links of a chat

/// A link as the pages show it; `None` for the notice that people ask to join
/// a public chat, which has no link of its own.
pub fn link(shared: &Shared, invite: &tl::enums::ExportedChatInvite) -> Option<InviteLink> {
    let tl::enums::ExportedChatInvite::ChatInviteExported(i) = invite else { return None };
    let count = |n: Option<i32>| n.and_then(|n| u32::try_from(n).ok());
    Some(InviteLink {
        url: i.link.clone(),
        name: i.title.clone().filter(|t| !t.is_empty()),
        main: i.permanent,
        revoked: i.revoked,
        expires: i.expire_date.filter(|at| *at > 0).map(|at| i64::from(at) * 1000),
        limit: count(i.usage_limit).filter(|n| *n > 0),
        uses: count(i.usage),
        approval: i.request_needed,
        creator_name: shared.peer(i.admin_id).map(|p| p.name),
    })
}

/// The main link, as it stands in the full information.
pub fn kept_link(shared: &Shared, full: &Full) -> Option<InviteLink> {
    let invite = match full {
        Full::User(_) => None,
        Full::Chat(c) => c.exported_invite.as_ref(),
        Full::Channel(c) => c.exported_invite.as_ref(),
    };
    link(shared, invite?).filter(|l| !l.revoked)
}

fn may_have_links(shared: &Shared, chat: i64) -> Result<()> {
    let peer = shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()))?;
    ensure!(peer.kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    Ok(())
}

/// A new main link; the one before it stops working.
fn main_request(shared: &Shared, chat: i64) -> Result<messages::ExportChatInvite> {
    Ok(messages::ExportChatInvite {
        legacy_revoke_permanent: true,
        request_needed: false,
        peer: shared.input(chat)?,
        expire_date: None,
        usage_limit: None,
        title: None,
        subscription_pricing: None,
    })
}

/// The main link of a chat, made if there is none or, with `reset`, anew.
pub async fn main_link(shared: &Arc<Shared>, server: &Link, chat: i64, reset: bool) -> Result<InviteLink> {
    may_have_links(shared, chat)?;
    if !reset {
        let full = info::full(shared, chat, members::PAGE_AGE).await?;
        if let Some(kept) = kept_link(shared, &full) {
            return Ok(kept);
        }
    }
    let made = server.call(&main_request(shared, chat)?).await.map_err(errors::refused)?;
    link(shared, &made).context(Refused(words::NOT_ACCEPTED.into()))
}

fn links_request(shared: &Shared, chat: i64, revoked: bool) -> Result<messages::GetExportedChatInvites> {
    Ok(messages::GetExportedChatInvites {
        revoked,
        peer: shared.input(chat)?,
        admin_id: tl::enums::InputUser::UserSelf,
        offset_date: None,
        offset_link: None,
        limit: LINKS,
    })
}

fn take_links(shared: &Shared, answer: &tl::enums::messages::ExportedChatInvites) -> Vec<InviteLink> {
    let tl::enums::messages::ExportedChatInvites::Invites(page) = answer;
    shared.learn(&page.users, &[]);
    page.invites.iter().filter_map(|invite| link(shared, invite)).collect()
}

/// My links to a chat, those in use first.
pub async fn links(shared: &Shared, server: &Link, chat: i64) -> Result<Vec<InviteLink>> {
    may_have_links(shared, chat)?;
    let mut all = Vec::new();
    for revoked in [false, true] {
        let answer = server.call(&links_request(shared, chat, revoked)?).await.map_err(errors::refused)?;
        all.extend(take_links(shared, &answer));
    }
    Ok(all)
}

/// What a link takes that is to be as told.
#[derive(Clone, Debug, PartialEq)]
enum Change {
    New(messages::ExportChatInvite),
    Edit(messages::EditExportedChatInvite),
    Delete(messages::DeleteExportedChatInvite),
}

/// `is_revoked`: whether it is so on the server already.
fn change_request(shared: &Shared, chat: i64, wanted: &InviteLink, is_revoked: bool) -> Result<Change> {
    let peer = shared.input(chat)?;
    let title = wanted.name.as_deref().unwrap_or_default().trim().to_string();
    let expires = wanted.expires.map(|at| i32::try_from(at / 1000).unwrap_or(i32::MAX));
    // Whoever has to be let in is not counted.
    let limit = wanted.limit.filter(|_| !wanted.approval).map(|n| i32::try_from(n).unwrap_or(i32::MAX));
    if wanted.url.is_empty() {
        return Ok(Change::New(messages::ExportChatInvite {
            legacy_revoke_permanent: false,
            request_needed: wanted.approval,
            peer,
            expire_date: expires,
            usage_limit: limit,
            title: Some(title).filter(|t| !t.is_empty()),
            subscription_pricing: None,
        }));
    }
    let link = wanted.url.clone();
    if wanted.revoked {
        return Ok(if is_revoked {
            Change::Delete(messages::DeleteExportedChatInvite { peer, link })
        } else {
            Change::Edit(messages::EditExportedChatInvite {
                revoked: true,
                peer,
                link,
                expire_date: None,
                usage_limit: None,
                request_needed: None,
                title: None,
            })
        });
    }
    // What is left out stays the way it is, so that zero stands for none.
    Ok(Change::Edit(messages::EditExportedChatInvite {
        revoked: false,
        peer,
        link,
        expire_date: Some(expires.unwrap_or(0)),
        usage_limit: Some(limit.unwrap_or(0)),
        request_needed: Some(wanted.approval),
        title: Some(title),
    }))
}

/// The link that an answer is about. In the place of the main one, which is
/// revoked, comes another.
fn take_link(shared: &Shared, answer: &tl::enums::messages::ExportedChatInvite) -> Option<InviteLink> {
    use tl::enums::messages::ExportedChatInvite as A;
    let (invite, users) = match answer {
        A::Invite(a) => (&a.invite, &a.users),
        A::Replaced(a) => (&a.new_invite, &a.users),
    };
    shared.learn(users, &[]);
    link(shared, invite)
}

/// Makes, changes, revokes or deletes a link. `None` once it is deleted.
pub async fn change(shared: &Shared, server: &Link, chat: i64, wanted: &InviteLink) -> Result<Option<InviteLink>> {
    may_have_links(shared, chat)?;
    let mut is_revoked = false;
    if wanted.revoked && !wanted.url.is_empty() {
        let ask = messages::GetExportedChatInvite { peer: shared.input(chat)?, link: wanted.url.clone() };
        let now = server.call(&ask).await.map_err(errors::refused)?;
        is_revoked = take_link(shared, &now).is_some_and(|l| l.revoked);
    }
    let changed = match change_request(shared, chat, wanted, is_revoked)? {
        Change::New(r) => link(shared, &server.call(&r).await.map_err(errors::refused)?),
        Change::Edit(r) => take_link(shared, &server.call(&r).await.map_err(errors::refused)?),
        Change::Delete(r) => {
            agreed(server.call(&r).await.map_err(errors::refused)?)?;
            return Ok(None);
        }
    };
    changed.context(Refused(words::NOT_ACCEPTED.into())).map(Some)
}

// Looking at an invitation

fn unreadable() -> anyhow::Error {
    Refused(words::BAD_INVITATION.into()).into()
}

/// What an invitation tells of the chat behind it.
fn take_preview(shared: &Shared, url: &str, answer: &tl::enums::ChatInvite) -> Result<ChatInfo> {
    let known = |chat: &tl::enums::Chat| {
        shared.learn(&[], std::slice::from_ref(chat));
        let id = peers::from_chat(chat).map(|p| p.id).ok_or_else(unreadable)?;
        Ok(pages::short(shared, id))
    };
    let i = match answer {
        tl::enums::ChatInvite::Already(a) => return known(&a.chat),
        tl::enums::ChatInvite::Peek(a) => return known(&a.chat),
        tl::enums::ChatInvite::Invite(i) => i,
    };
    let people = i.participants.as_deref().unwrap_or_default();
    shared.learn(people, &[]);
    let first_members: Vec<_> = people.iter().map(|u| members::person(shared, u.id())).collect();
    Ok(ChatInfo {
        account: shared.account.clone(),
        name: i.title.clone(),
        about: i.about.clone().filter(|a| !a.is_empty()),
        link: Some(url.to_string()),
        members: u32::try_from(i.participants_count).ok(),
        first_members: Some(first_members).filter(|m| !m.is_empty()),
        my_role: MemberRole::Left,
        settings: ChatSettings { approval: Some(i.request_needed), ..ChatSettings::default() },
        ..ChatInfo::default()
    })
}

/// The chat behind an address, without going there.
pub async fn preview(shared: &Arc<Shared>, text: &str) -> Result<ChatInfo> {
    let id = match address(text).ok_or_else(unreadable)? {
        Address::Invite(hash) => {
            let url = format!("https://t.me/+{hash}");
            let answer = shared.online()?.call(&messages::CheckChatInvite { hash }).await;
            return take_preview(shared, &url, &answer.map_err(errors::refused)?);
        }
        Address::Name(name) => contacts::by_name(shared, &name).await?,
        Address::Chat(chat) => chat.whole()?,
        Address::Number(_) => return Err(Refused(words::NOT_FOR_THIS_CHAT.into()).into()),
    };
    ensure!(shared.peer(id).is_some(), Refused(words::CHAT_UNKNOWN.into()));
    Ok(pages::short(shared, id))
}

// Getting in

/// What came of the wish to join.
#[derive(Debug, PartialEq)]
enum Joined {
    In,
    /// Whether I am let in is up to an admin.
    Asked,
}

fn outcome(e: InvocationError) -> Result<Joined> {
    if e.is("USER_ALREADY_PARTICIPANT") {
        return Ok(Joined::In);
    }
    if e.is("INVITE_REQUEST_SENT") {
        return Ok(Joined::Asked);
    }
    if e.is("USER_BANNED_IN_CHANNEL") {
        return Err(Refused(words::BANNED_FROM_CHAT.into()).into());
    }
    Err(errors::refused(e))
}

/// The first group or channel an answer tells of.
pub fn told(updates: &tl::enums::Updates) -> Option<i64> {
    let chats = match updates {
        tl::enums::Updates::Updates(u) => &u.chats,
        tl::enums::Updates::Combined(u) => &u.chats,
        _ => return None,
    };
    chats.iter().filter_map(peers::from_chat).map(|p| p.id).next()
}

/// Takes in the answer to joining. Returns the chat it was about, if the
/// server says.
fn take_joined(shared: &Arc<Shared>, answer: &tl::enums::messages::ChatInviteJoinResult) -> Result<Option<i64>> {
    use tl::enums::messages::ChatInviteJoinResult as A;
    match answer {
        A::Ok(ok) => {
            updates::apply(shared, &ok.updates, |update| info::concerned(update).is_some());
            Ok(told(&ok.updates))
        }
        A::WebView(_) => Err(Refused(words::STEP_IN_THE_APP.into()).into()),
    }
}

/// Shows the chat I got into, or wait to get into.
fn show(shared: &Arc<Shared>, chat: i64, joined: &Joined) {
    match joined {
        Joined::In => {
            shared.update_chat(chat, |c| c.membership = Membership::Member);
            shared.errand(Errand::Refresh(chat));
        }
        Joined::Asked => shared.update_chat(chat, |c| c.membership = Membership::Requested),
    }
    info::renew(shared, chat);
}

/// Joins by a link, a public name or a number, or asks to be let in. The
/// answer is empty for a chat the server gives no number of before I am in.
pub async fn join(shared: &Arc<Shared>, text: &str, accept: bool) -> Result<String> {
    // Nobody is put before a question here that could be answered with no.
    ensure!(accept, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let (chat, joined) = match address(text).ok_or_else(unreadable)? {
        Address::Invite(hash) => by_invitation(shared, hash).await?,
        Address::Name(name) => {
            let id = contacts::by_name(shared, &name).await?;
            (Some(id), by_number(shared, id).await?)
        }
        Address::Chat(chat) => {
            let id = chat.whole()?;
            (Some(id), by_number(shared, id).await?)
        }
        Address::Number(_) => return Err(Refused(words::NOT_FOR_THIS_CHAT.into()).into()),
    };
    let Some(chat) = chat else { return Ok(String::new()) };
    show(shared, chat, &joined);
    Ok(chat.to_string())
}

fn join_request(shared: &Shared, chat: i64) -> Result<channels::JoinChannel> {
    let peer = shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()))?;
    let open = matches!(peer.kind, Kind::Supergroup | Kind::Channel);
    ensure!(open, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let channel = peer.input_channel().context(Refused(words::CHAT_UNKNOWN.into()))?;
    Ok(channels::JoinChannel { channel })
}

async fn by_number(shared: &Arc<Shared>, chat: i64) -> Result<Joined> {
    let request = join_request(shared, chat)?;
    match info::carefully(shared, &*shared.online()?, &request, Pauses::SatOut).await {
        Ok(answer) => take_joined(shared, &answer).map(|_| Joined::In),
        Err(e) => outcome(e),
    }
}

async fn by_invitation(shared: &Arc<Shared>, hash: String) -> Result<(Option<i64>, Joined)> {
    let link = shared.online()?;
    let request = messages::ImportChatInvite { hash: hash.clone() };
    let joined = match info::carefully(shared, &link, &request, Pauses::SatOut).await {
        Ok(answer) => return Ok((take_joined(shared, &answer)?, Joined::In)),
        Err(e) => outcome(e)?,
    };
    // What is refused says nothing of the chat, which may be one I can see.
    let chat = match link.call(&messages::CheckChatInvite { hash }).await {
        Ok(answer) => take_preview(shared, "", &answer)?.chat.parse().ok(),
        Err(e) => {
            log::info!("[telegram] looking at an invitation: {e}");
            None
        }
    };
    Ok((chat, joined))
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;

    use super::*;
    use crate::link::tests::rpc;
    use crate::peers::channel;
    use crate::tests::{ANA, GROUP, bench, chat_full, group, supergroup, user};

    fn exported(url: &str) -> tl::types::ChatInviteExported {
        tl::types::ChatInviteExported {
            revoked: false,
            permanent: false,
            request_needed: false,
            link: url.into(),
            admin_id: ANA,
            date: 1_700_000_000,
            start_date: None,
            expire_date: None,
            usage_limit: None,
            usage: None,
            requested: None,
            subscription_expired: None,
            title: None,
            subscription_pricing: None,
        }
    }

    fn sentence(e: anyhow::Error) -> String {
        e.downcast_ref::<Refused>().expect("nothing was refused").0.clone()
    }

    #[test]
    fn each_link_form_parses() {
        let to_name = |n: &str| Some(Address::Name(n.into()));
        let by_link = |h: &str| Some(Address::Invite(h.into()));
        for text in ["https://t.me/+AbC-d_9", "t.me/joinchat/AbC-d_9", "tg://join?invite=AbC-d_9", "T.me/+AbC-d_9/"] {
            assert_eq!(address(text), by_link("AbC-d_9"), "{text}");
        }
        for text in [
            "@Trips_1",
            "https://t.me/Trips_1",
            "http://www.telegram.me/Trips_1/77?thread=5",
            "telegram.dog/Trips_1",
            "tg://resolve?domain=Trips_1&post=7",
            " t.me/Trips_1#x ",
        ] {
            assert_eq!(address(text), to_name("Trips_1"), "{text}");
        }
        for text in ["t.me/+34600111222", "tg://resolve?phone=34600111222"] {
            assert_eq!(address(text), Some(Address::Number("+34600111222".into())), "{text}");
        }
        assert_eq!(address("t.me/c/9/12"), Some(Address::Chat(channel(9).into())));
        assert_eq!(address("-1000000000009"), Some(Address::Chat(channel(9).into())));
        assert_eq!(address("-1000000000009/7"), ChatRef::parse("-1000000000009/7").ok().map(Address::Chat));
        for text in [
            "", "@", "@1abc", "Ana", "t.me/", "t.me/+", "t.me/joinchat", "t.me/addstickers/Cats", "tg://join",
            "t.me/share/url?url=x", "https://example.org/Trips_1", "tg://login?token=x", "t.me/c/x", "t.me/a.b",
        ] {
            assert_eq!(address(text), None, "{text}");
        }
    }

    #[tokio::test]
    async fn an_exported_link_maps() {
        let b = bench("invites-link");
        let full = tl::types::ChatInviteExported {
            permanent: true,
            request_needed: true,
            expire_date: Some(1_700_000_600),
            usage_limit: Some(10),
            usage: Some(3),
            title: Some("Friends".into()),
            ..exported("https://t.me/+a")
        };
        assert_eq!(link(&b.shared, &full.into()).unwrap(), InviteLink {
            url: "https://t.me/+a".into(),
            name: Some("Friends".into()),
            main: true,
            revoked: false,
            expires: Some(1_700_000_600_000),
            limit: Some(10),
            uses: Some(3),
            approval: true,
            creator_name: Some("Ana".into()),
        });
        let plain = link(&b.shared, &exported("https://t.me/+b").into()).unwrap();
        assert_eq!((plain.name, plain.expires, plain.limit, plain.main), (None, None, None, false));
        assert!(link(&b.shared, &tl::enums::ExportedChatInvite::ChatInvitePublicJoinRequests).is_none());
        // What stands for the main one is good only while it works.
        let of = |revoked: bool| {
            let mut full = chat_full(20, &[ANA]);
            full.exported_invite = Some(tl::types::ChatInviteExported { revoked, ..exported("x") }.into());
            kept_link(&b.shared, &Full::Chat(full.into())).map(|l| l.url)
        };
        assert_eq!((of(false).as_deref(), of(true)), (Some("x"), None));
    }

    #[tokio::test]
    async fn reset_revokes_the_permanent_link() {
        let b = bench("invites-reset");
        assert!(main_request(&b.shared, channel(9)).unwrap().legacy_revoke_permanent);
        // One of the others leaves it alone.
        let wanted = InviteLink { name: Some(" Friends ".into()), limit: Some(5), ..InviteLink::default() };
        let Change::New(new) = change_request(&b.shared, channel(9), &wanted, false).unwrap() else { panic!() };
        assert!(!new.legacy_revoke_permanent);
        assert_eq!((new.title.as_deref(), new.usage_limit, new.expire_date), (Some("Friends"), Some(5), None));
        // In the place of a main link that was revoked comes the next one.
        let answer = tl::types::messages::ExportedChatInviteReplaced {
            invite: tl::types::ChatInviteExported { revoked: true, ..exported("old") }.into(),
            new_invite: exported("new").into(),
            users: Vec::new(),
        };
        assert_eq!(take_link(&b.shared, &answer.into()).unwrap().url, "new");
        assert_eq!(sentence(may_have_links(&b.shared, ANA).unwrap_err()), words::NOT_FOR_THIS_CHAT);
    }

    #[tokio::test]
    async fn deleting_needs_a_revoked_link() {
        let b = bench("invites-delete");
        let wanted = InviteLink { url: "x".into(), revoked: true, ..InviteLink::default() };
        let Change::Edit(edit) = change_request(&b.shared, channel(9), &wanted, false).unwrap() else { panic!() };
        assert!(edit.revoked && edit.title.is_none() && edit.request_needed.is_none());
        let again = change_request(&b.shared, channel(9), &wanted, true).unwrap();
        assert!(matches!(again, Change::Delete(r) if r.link == "x"));
        // One that works is changed as told, and what is left out is taken away.
        let wanted = InviteLink { url: "x".into(), approval: true, limit: Some(5), ..InviteLink::default() };
        let Change::Edit(edit) = change_request(&b.shared, channel(9), &wanted, false).unwrap() else { panic!() };
        assert_eq!((edit.revoked, edit.expire_date, edit.usage_limit), (false, Some(0), Some(0)));
        assert_eq!((edit.request_needed, edit.title.as_deref()), (Some(true), Some("")));
    }

    #[tokio::test]
    async fn both_lists_of_links_are_asked_for() {
        let b = bench("invites-lists");
        for revoked in [false, true] {
            let request = links_request(&b.shared, channel(9), revoked).unwrap();
            assert_eq!((request.revoked, request.limit), (revoked, 50));
            assert_eq!(request.admin_id, tl::enums::InputUser::UserSelf);
        }
        let invites = vec![exported("a").into(), tl::enums::ExportedChatInvite::ChatInvitePublicJoinRequests];
        let answer = tl::types::messages::ExportedChatInvites { count: 2, invites, users: Vec::new() };
        assert_eq!(take_links(&b.shared, &answer.into()).len(), 1);
    }

    fn unknown(request_needed: bool) -> tl::enums::ChatInvite {
        tl::types::ChatInvite {
            channel: false,
            broadcast: false,
            public: false,
            megagroup: false,
            request_needed,
            verified: false,
            scam: false,
            fake: false,
            can_refulfill_subscription: false,
            title: "Climbers".into(),
            about: Some("Every Sunday".into()),
            photo: tl::types::PhotoEmpty { id: 0 }.into(),
            participants_count: 12,
            participants: Some(vec![user(ANA, "Ana").into()]),
            color: 0,
            subscription_pricing: None,
            subscription_form_id: None,
            bot_verification: None,
        }
        .into()
    }

    #[tokio::test]
    async fn a_preview_of_an_unknown_chat() {
        let b = bench("invites-preview");
        let page = take_preview(&b.shared, "https://t.me/+a", &unknown(true)).unwrap();
        assert_eq!((page.chat.as_str(), page.name.as_str(), page.members), ("", "Climbers", Some(12)));
        assert_eq!((page.about.as_deref(), page.link.as_deref()), (Some("Every Sunday"), Some("https://t.me/+a")));
        assert_eq!((page.settings.approval, page.my_role), (Some(true), MemberRole::Left));
        assert_eq!(page.first_members.unwrap()[0].name, "Ana");
        assert_eq!(take_preview(&b.shared, "", &unknown(false)).unwrap().settings.approval, Some(false));
        // One I am in is known, and tells which it is.
        let already = tl::types::ChatInviteAlready { chat: supergroup(9, "Trip").into() };
        let page = take_preview(&b.shared, "", &already.into()).unwrap();
        assert_eq!((page.chat, page.name.as_str()), (channel(9).to_string(), "Trip"));
        assert_eq!(page.my_role, MemberRole::Member);
        let e = preview(&b.shared, "https://example.org").await.unwrap_err();
        assert_eq!(sentence(e), words::BAD_INVITATION);
    }

    #[tokio::test]
    async fn a_request_to_join_is_requested() {
        let mut b = bench("invites-join");
        let club = tl::types::Channel { left: true, username: Some("club".into()), ..supergroup(8, "Club") };
        b.shared.learn(&[], &[club.into(), group(20, "Home").into()]);
        let chat = |b: &crate::tests::Bench| b.host.get_chat("", &channel(8).to_string());
        assert_eq!(outcome(rpc(400, "INVITE_REQUEST_SENT")).unwrap(), Joined::Asked);
        show(&b.shared, channel(8), &Joined::Asked);
        assert_eq!(chat(&b).unwrap().membership, Membership::Requested);
        // Being there already is no failure, a ban is.
        assert_eq!(outcome(rpc(400, "USER_ALREADY_PARTICIPANT")).unwrap(), Joined::In);
        assert_eq!(sentence(outcome(rpc(400, "USER_BANNED_IN_CHANNEL")).unwrap_err()), words::BANNED_FROM_CHAT);
        assert_eq!(sentence(outcome(rpc(400, "INVITE_HASH_EXPIRED")).unwrap_err()), words::BAD_INVITATION);
        // Once let in, the chat is one of mine and is asked for.
        let answer = tl::types::Updates {
            updates: vec![tl::types::UpdateChannel { channel_id: 8 }.into()],
            users: Vec::new(),
            chats: vec![supergroup(8, "Club").into()],
            date: 0,
            seq: 0,
        };
        let answer = tl::types::messages::ChatInviteJoinResultOk { updates: answer.into() };
        let answer = tl::enums::messages::ChatInviteJoinResult::Ok(answer);
        assert_eq!(take_joined(&b.shared, &answer).unwrap(), Some(channel(8)));
        while b.errands.try_recv().is_ok() {}
        show(&b.shared, channel(8), &Joined::In);
        assert_eq!(chat(&b).unwrap().membership, Membership::Member);
        assert!(std::iter::from_fn(|| b.errands.try_recv().ok()).any(|e| e == Errand::Refresh(channel(8))));
        // People and basic groups are not joined by name.
        for id in [ANA, GROUP] {
            assert_eq!(sentence(join_request(&b.shared, id).unwrap_err()), words::NOT_FOR_THIS_CHAT);
        }
        assert_eq!(sentence(join(&b.shared, "@club", false).await.unwrap_err()), words::NOT_FOR_THIS_CHAT);
    }
}
