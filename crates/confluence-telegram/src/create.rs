//! New groups and channels.
//!
//! Once the server has made one, whatever else was wanted of it and does not
//! work is only noted: to say that nothing came of it would make the user
//! create it again.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::{AdminResult, ChatSettings};
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::background::Errand;
use crate::link::Link;
use crate::shared::Shared;
use crate::{admin, errors, info, invites, updates, words};

/// What a new chat is to be.
pub struct Wanted<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub about: Option<&'a str>,
    pub picture: Option<&'a Path>,
    pub members: &'a [String],
    pub settings: &'a ChatSettings,
    pub parent: Option<&'a str>,
}

/// The request that makes it.
#[derive(Debug, PartialEq)]
enum Make {
    /// With its people in it.
    Group(messages::CreateChat),
    /// They are added afterwards.
    Channel(channels::CreateChannel),
}

fn request(shared: &Shared, wanted: &Wanted, people: &[i64]) -> Result<Make> {
    let settings = wanted.settings;
    let title = wanted.name.trim().to_string();
    ensure!(!title.is_empty(), Refused(words::NAME_EMPTY.into()));
    let known = matches!(wanted.kind, "group" | "channel") && wanted.parent.is_none();
    ensure!(known && !admin::is_foreign(settings), Refused(words::NOT_FOR_THIS_CHAT.into()));
    let ttl_period = settings.disappearing.filter(|s| *s > 0).map(|s| i32::try_from(s).unwrap_or(i32::MAX));
    let broadcast = wanted.kind == "channel";
    if !broadcast && !admin::needs_supergroup(settings) {
        let users = people.iter().map(|id| admin::person_of(shared, *id)).collect::<Result<_>>()?;
        return Ok(Make::Group(messages::CreateChat { users, title, ttl_period }));
    }
    Ok(Make::Channel(channels::CreateChannel {
        broadcast,
        megagroup: !broadcast,
        for_import: false,
        forum: !broadcast && settings.topics == Some(true),
        title,
        about: wanted.about.unwrap_or_default().trim().to_string(),
        geo_point: None,
        address: None,
        ttl_period,
    }))
}

/// What is still to be set once it is there.
fn rest(settings: &ChatSettings) -> ChatSettings {
    ChatSettings { topics: None, disappearing: None, ..settings.clone() }
}

/// Shows the chat that was made and tells which it is.
fn take(shared: &Arc<Shared>, answer: &tl::enums::Updates) -> Result<i64> {
    updates::apply(shared, answer, |update| info::concerned(update).is_some());
    let chat = invites::told(answer).context(Refused(words::NOT_ACCEPTED.into()))?;
    shared.update_chat(chat, |_| {});
    shared.errand(Errand::Refresh(chat));
    Ok(chat)
}

fn left_out(what: &str, done: Result<()>) {
    if let Err(e) = done {
        log::warn!("[telegram] a new chat goes without {what}: {e:#}");
    }
}

fn not_added(result: &AdminResult) {
    let missing = result.invite.len() + result.refused.len();
    if missing > 0 {
        log::warn!("[telegram] {missing} people could not be added to a new chat");
    }
}

/// Makes a group or channel and tells which it is.
pub async fn new_chat(shared: &Arc<Shared>, link: &Link, wanted: &Wanted<'_>) -> Result<String> {
    let mut result = AdminResult::default();
    let people = admin::people(shared, wanted.members, &mut result);
    if let Some((_, why)) = result.refused.pop() {
        return Err(Refused(why).into());
    }
    let about = wanted.about.map(str::trim).filter(|a| !a.is_empty());
    let chat = match request(shared, wanted, &people)? {
        Make::Group(request) => {
            let answer = link.call_now(&request).await.map_err(errors::refused)?;
            let tl::enums::messages::InvitedUsers::Users(answer) = answer;
            let chat = take(shared, &answer.updates)?;
            result.invite = admin::missing(shared, &answer.missing_invitees);
            if let Some(about) = about {
                left_out("its description", admin::set_about(shared, link, chat, about).await);
            }
            chat
        }
        Make::Channel(request) => {
            let chat = take(shared, &link.call_now(&request).await.map_err(errors::refused)?)?;
            if !people.is_empty() {
                left_out("its members", admin::add(shared, link, chat, &people, false, &mut result).await);
            }
            chat
        }
    };
    not_added(&result);
    if wanted.picture.is_some() {
        left_out("its picture", admin::set_picture(shared, link, chat, wanted.picture).await);
    }
    left_out("a setting", admin::set(shared, link, chat, &rest(wanted.settings)).await.map(|_| ()));
    info::renew(shared, chat);
    Ok(chat.to_string())
}

#[cfg(test)]
mod tests {
    use confluence_core::backend::Host;

    use super::*;
    use crate::tests::{ANA, GROUP, bench, group};

    fn wanted<'a>(kind: &'a str, settings: &'a ChatSettings) -> Wanted<'a> {
        Wanted { kind, name: " Trip ", about: Some("Where to"), picture: None, members: &[], settings, parent: None }
    }

    fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
        result.unwrap_err().downcast_ref::<Refused>().expect("not refused").0.clone()
    }

    #[tokio::test]
    async fn a_plain_group_is_a_basic_group() {
        let mut b = bench("create-group");
        let settings = ChatSettings { disappearing: Some(86_400), topics: Some(false), ..ChatSettings::default() };
        let Make::Group(made) = request(&b.shared, &wanted("group", &settings), &[ANA]).unwrap() else { panic!() };
        assert_eq!((made.title.as_str(), made.ttl_period), ("Trip", Some(86_400)));
        let ana = tl::types::InputUser { user_id: ANA, access_hash: ANA * 10 };
        assert_eq!(made.users, [ana.into()]);
        // The answer tells which one it is, and it is shown at once.
        let answer = tl::types::Updates {
            updates: Vec::new(),
            users: Vec::new(),
            chats: vec![group(20, "Trip").into()],
            date: 0,
            seq: 0,
        };
        assert_eq!(take(&b.shared, &answer.into()).unwrap(), GROUP);
        assert_eq!(b.host.get_chat("", &GROUP.to_string()).unwrap().name, "Trip");
        assert!(std::iter::from_fn(|| b.errands.try_recv().ok()).any(|e| e == Errand::Refresh(GROUP)));
        let unnamed = Wanted { name: " ", ..wanted("group", &settings) };
        assert_eq!(refusal(request(&b.shared, &unnamed, &[])), words::NAME_EMPTY);
    }

    #[tokio::test]
    async fn a_group_with_topics_is_a_supergroup() {
        let b = bench("create-supergroup");
        let settings = ChatSettings { topics: Some(true), slow_mode: Some(30), ..ChatSettings::default() };
        let Make::Channel(made) = request(&b.shared, &wanted("group", &settings), &[ANA]).unwrap() else { panic!() };
        assert!(made.megagroup && made.forum && !made.broadcast);
        assert_eq!(made.about, "Where to");
        // The topics came with it, the rest is still to be done.
        assert_eq!(rest(&settings), ChatSettings { slow_mode: Some(30), ..ChatSettings::default() });
        let public = ChatSettings { public_name: Some("trips".into()), ..ChatSettings::default() };
        let made = request(&b.shared, &wanted("group", &public), &[]).unwrap();
        assert!(matches!(made, Make::Channel(r) if r.megagroup && !r.forum));
    }

    #[tokio::test]
    async fn a_channel_is_broadcast() {
        let b = bench("create-channel");
        let settings = ChatSettings::default();
        let Make::Channel(made) = request(&b.shared, &wanted("channel", &settings), &[]).unwrap() else { panic!() };
        assert!(made.broadcast && !made.megagroup && !made.forum && made.ttl_period.is_none());
        // Communities are not made here, nor groups inside one.
        assert_eq!(refusal(request(&b.shared, &wanted("community", &settings), &[])), words::NOT_FOR_THIS_CHAT);
        let inside = Wanted { parent: Some("-1"), ..wanted("group", &settings) };
        assert_eq!(refusal(request(&b.shared, &inside, &[])), words::NOT_FOR_THIS_CHAT);
    }
}
