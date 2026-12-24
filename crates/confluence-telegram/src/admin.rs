//! What is done to a group or channel and to the people in it: its name and
//! picture, who gets in and out, who may do what, and its settings.
//!
//! What an action takes is a list of `Ask`s, put together without asking
//! anybody. They go one after the other, and the first refusal ends it. What
//! the page of the chat shows is asked for again after each action.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Error, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::ipc;
use confluence_core::model::{
    AdminAction, AdminResult, ChatSettings, Contact, Content, MemberRole, Message, SendOptions, Timestamp, Who,
    right as name,
};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, messages};

use crate::ids::ChatRef;
use crate::info::{self, Full};
use crate::link::{Link, Pauses, cause, flood, random_id, reason};
use crate::manage::{agreed, in_pieces};
use crate::outgoing::Sent;
use crate::peers::{self, Kind, Peer, ban, flag, forbids, right};
use crate::shared::{Shared, now_ms};
use crate::{actions, contacts, convert, errors, invites, media, members, outgoing, updates, words};

/// Between two messages to people, and between two requests about them.
const BETWEEN_INVITATIONS: Duration = Duration::from_secs(2);
const BETWEEN_PEOPLE: Duration = Duration::from_secs(1);
/// How often a ban is lifted that was not to stay, when no answer comes, and
/// how long after the time before.
const LIFTS: u32 = 3;
const BEFORE_LIFTING_AGAIN: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(5) };
/// People one request may bring into a supergroup or channel.
const TOGETHER: usize = 100;
/// Messages somebody new gets to see in a basic group, when he is to.
const HISTORY: i32 = 100;
/// What the server takes for the pause of slow mode, in seconds.
const SLOW_MODES: [u32; 8] = [0, 5, 10, 30, 60, 300, 900, 3600];
/// A ban that ends sooner than this, in seconds, would last for ever.
const SHORTEST_BAN: i64 = 35;

/// One thing to ask the server for.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    GroupTitle(messages::EditChatTitle),
    Title(channels::EditTitle),
    About(messages::EditChatAbout),
    GroupPhoto(messages::EditChatPhoto),
    Photo(channels::EditPhoto),
    GroupRemove(messages::DeleteChatUser),
    Ban(channels::EditBanned),
    GroupAdmin(messages::EditChatAdmin),
    Admin(channels::EditAdmin),
    Tag(messages::EditChatParticipantRank),
    Defaults(messages::EditChatDefaultBannedRights),
    Approval(channels::ToggleJoinRequest),
    SlowMode(channels::ToggleSlowMode),
    Timer(messages::SetHistoryTtl),
    OldHistory(channels::TogglePreHistoryHidden),
    Protect(messages::ToggleNoForwards),
    Reactions(messages::SetChatAvailableReactions),
    Signatures(channels::ToggleSignatures),
    Topics(channels::ToggleForum),
    PublicName(channels::UpdateUsername),
    Request(messages::HideChatJoinRequest),
    AllRequests(messages::HideAllChatJoinRequests),
}

/// Whether something was as asked before anybody asked.
fn is_same(e: &InvocationError) -> bool {
    matches!(e, InvocationError::Rpc(r) if r.name.ends_with("_NOT_MODIFIED"))
}

fn refused<T>(sentence: &str) -> Result<T> {
    Err(Refused(sentence.into()).into())
}

impl Ask {
    /// Asks, and shows what the answer says of the chat. Some requests are
    /// only answered with yes or no.
    async fn send(&self, shared: &Arc<Shared>, link: &Link, pauses: Pauses) -> Result<bool, InvocationError> {
        let answer = match self {
            Ask::GroupTitle(r) => link.ask(r, pauses).await,
            Ask::Title(r) => link.ask(r, pauses).await,
            Ask::GroupPhoto(r) => link.ask(r, pauses).await,
            Ask::Photo(r) => link.ask(r, pauses).await,
            Ask::GroupRemove(r) => link.ask(r, pauses).await,
            Ask::Ban(r) => link.ask(r, pauses).await,
            Ask::Admin(r) => link.ask(r, pauses).await,
            Ask::Tag(r) => link.ask(r, pauses).await,
            Ask::Defaults(r) => link.ask(r, pauses).await,
            Ask::Approval(r) => link.ask(r, pauses).await,
            Ask::SlowMode(r) => link.ask(r, pauses).await,
            Ask::Timer(r) => link.ask(r, pauses).await,
            Ask::OldHistory(r) => link.ask(r, pauses).await,
            Ask::Protect(r) => link.ask(r, pauses).await,
            Ask::Reactions(r) => link.ask(r, pauses).await,
            Ask::Signatures(r) => link.ask(r, pauses).await,
            Ask::Topics(r) => link.ask(r, pauses).await,
            Ask::Request(r) => link.ask(r, pauses).await,
            Ask::AllRequests(r) => link.ask(r, pauses).await,
            Ask::About(r) => return link.ask(r, pauses).await,
            Ask::GroupAdmin(r) => return link.ask(r, pauses).await,
            Ask::PublicName(r) => {
                // What is wrong with a name is told by the first of the two.
                let check = channels::CheckUsername { channel: r.channel.clone(), username: r.username.clone() };
                return Ok((r.username.is_empty() || link.ask(&check, pauses).await?) && link.ask(r, pauses).await?);
            }
        };
        take(shared, &answer?);
        Ok(true)
    }

    async fn carry_out(&self, shared: &Arc<Shared>, link: &Link) -> Result<()> {
        let no = if matches!(self, Ask::PublicName(_)) { words::NAME_TAKEN } else { words::NOT_ACCEPTED };
        done(self.send(shared, link, Pauses::SatOut).await, no)
    }
}

/// `no`: what a no without a reason comes to.
fn done(answer: Result<bool, InvocationError>, no: &str) -> Result<()> {
    match answer {
        Ok(true) => Ok(()),
        Ok(false) => refused(no),
        Err(e) if is_same(&e) => Ok(()),
        Err(e) => Err(errors::refused(e)),
    }
}

/// Shows what an answer says of groups and channels.
fn take(shared: &Arc<Shared>, answer: &tl::enums::Updates) {
    updates::apply(shared, answer, |update| info::concerned(update).is_some());
}

fn known(shared: &Shared, chat: i64) -> Result<Peer> {
    shared.peer(chat).context(Refused(words::CHAT_UNKNOWN.into()))
}

fn channel_of(shared: &Shared, chat: i64) -> Result<tl::enums::InputChannel> {
    shared.input_channel(chat)?.context(Refused(words::NOT_FOR_THIS_CHAT.into()))
}

pub fn person_of(shared: &Shared, user: i64) -> Result<tl::enums::InputUser> {
    shared.peer(user).and_then(|p| p.input_user()).context(Refused(words::CHAT_UNKNOWN.into()))
}

fn id_of(user: &str) -> Result<i64> {
    let id = user.parse().ok().filter(|id| *id != 0);
    id.context(Refused(words::fill(words::NOT_A_CHAT, user)))
}

// Name, description, picture

fn rename(shared: &Shared, chat: i64, title: &str) -> Result<Ask> {
    let title = title.trim().to_string();
    Ok(match known(shared, chat)?.kind {
        Kind::User => return refused(words::NOT_FOR_THIS_CHAT),
        Kind::Group => Ask::GroupTitle(messages::EditChatTitle { chat_id: -chat, title }),
        _ => Ask::Title(channels::EditTitle { channel: channel_of(shared, chat)?, title }),
    })
}

fn describe(shared: &Shared, chat: i64, text: &str) -> Result<Ask> {
    ensure!(known(shared, chat)?.kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    Ok(Ask::About(messages::EditChatAbout { peer: shared.input(chat)?, about: text.trim().to_string() }))
}

pub async fn set_about(shared: &Arc<Shared>, link: &Link, chat: i64, text: &str) -> Result<()> {
    describe(shared, chat, text)?.carry_out(shared, link).await
}

/// `file`: the picture, once it is on the server. `None` takes it away.
fn picture(shared: &Shared, chat: i64, file: Option<tl::enums::InputFile>) -> Result<Ask> {
    let photo = match file {
        None => tl::enums::InputChatPhoto::Empty,
        Some(file) => tl::types::InputChatUploadedPhoto {
            file: Some(file),
            video: None,
            video_start_ts: None,
            video_emoji_markup: None,
        }
        .into(),
    };
    Ok(match known(shared, chat)?.kind {
        Kind::User => return refused(words::NOT_FOR_THIS_CHAT),
        Kind::Group => Ask::GroupPhoto(messages::EditChatPhoto { chat_id: -chat, photo }),
        _ => Ask::Photo(channels::EditPhoto { channel: channel_of(shared, chat)?, photo }),
    })
}

pub async fn set_picture(shared: &Arc<Shared>, link: &Link, chat: i64, path: Option<&Path>) -> Result<()> {
    let file = match path {
        None => None,
        Some(path) => {
            let bytes = tokio::fs::read(path).await.context(Refused(words::BAD_PICTURE.into()))?;
            ensure!(!bytes.is_empty(), Refused(words::BAD_PICTURE.into()));
            Some(media::upload(shared, link, bytes, "picture.jpg", None).await?)
        }
    };
    picture(shared, chat, file)?.carry_out(shared, link).await
}

// People in and out

/// What became of a request about somebody that came to nothing.
#[derive(Debug, PartialEq)]
enum Fate {
    /// Only an invitation reaches this person.
    Invite,
    Refused(String),
    /// Nobody else is asked about after this.
    Stop(String),
}

fn fate(e: &Error) -> Fate {
    // Something here, before anything left.
    let Some(e) = cause(e) else { return Fate::Refused(format!("{e:#}")) };
    if flood(e).is_some() {
        return Fate::Stop(words::NOT_DONE_WAIT.into());
    }
    if e.is("PEER_FLOOD") {
        return Fate::Stop(words::LIMITED.into());
    }
    if e.is("USER_PRIVACY_RESTRICTED") || e.is("USER_NOT_MUTUAL_CONTACT") {
        return Fate::Invite;
    }
    let sentence = reason(e).unwrap_or_else(|| e.to_string());
    let answered = matches!(e, InvocationError::Rpc(r) if (400..500).contains(&r.code));
    if answered { Fate::Refused(sentence) } else { Fate::Stop(sentence) }
}

/// Somebody is out and was to be free to come back, but that part failed. The
/// error below says what it means for the others.
#[derive(Debug)]
struct StillBanned;

impl fmt::Display for StillBanned {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(words::STILL_BANNED)
    }
}

/// How long to wait before the next person.
fn pause(invitation: bool) -> Duration {
    if invitation { BETWEEN_INVITATIONS } else { BETWEEN_PEOPLE }
}

/// People as `AdminAction` names them; those nobody knows go to `refused`.
pub fn people(shared: &Shared, users: &[String], result: &mut AdminResult) -> Vec<i64> {
    let mut people = Vec::new();
    for user in users {
        match id_of(user).and_then(|id| person_of(shared, id).map(|_| id)) {
            Ok(id) if people.contains(&id) => {}
            Ok(id) => people.push(id),
            Err(_) => result.refused.push((user.clone(), words::fill(words::NOT_A_CHAT, user))),
        }
    }
    people
}

fn invitee(shared: &Shared, id: i64) -> Option<Contact> {
    shared.peer(id).map(|peer| contacts::contact(shared, &peer))
}

/// Asks about some people after the others, with a pause in between. Stops
/// when the server wants a pause or limits the account, and when somebody
/// stayed banned, so that `result` says of each whether anything was done.
/// `ask` comes back with a pause instead of sitting it out.
async fn each<F>(
    shared: &Shared,
    groups: Vec<Vec<i64>>,
    pause: Duration,
    result: &mut AdminResult,
    ask: impl Fn(Vec<i64>) -> F,
) where
    F: Future<Output = Result<Vec<Contact>>>,
{
    let mut groups = groups.into_iter();
    let mut wait = Duration::ZERO;
    while let Some(group) = groups.next() {
        tokio::time::sleep(wait).await;
        wait = pause;
        let refuse = |those: Vec<i64>, why: &str| -> Vec<(String, String)> {
            those.iter().map(|id| (id.to_string(), why.to_string())).collect()
        };
        match ask(group.clone()).await {
            Ok(missing) => result.invite.extend(missing),
            Err(e) => {
                let banned = e.is::<StillBanned>();
                match fate(&e) {
                    Fate::Invite => result.invite.extend(group.iter().filter_map(|id| invitee(shared, *id))),
                    Fate::Refused(why) if !banned => result.refused.extend(refuse(group, &why)),
                    Fate::Refused(why) | Fate::Stop(why) => {
                        log::warn!("[telegram] asking about people ends early: {e:#}");
                        result.refused.extend(refuse(group, if banned { words::STILL_BANNED } else { &why }));
                        result.refused.extend(refuse(groups.by_ref().flatten().collect(), &why));
                        return;
                    }
                }
            }
        }
    }
}

/// Who goes into one request: a basic group takes one at a time.
fn groups(kind: Kind, people: &[i64]) -> Vec<Vec<i64>> {
    people.chunks(if kind == Kind::Group { 1 } else { TOGETHER }).map(<[i64]>::to_vec).collect()
}

fn add_to_group(shared: &Shared, chat: i64, user: i64, history: bool) -> Result<messages::AddChatUser> {
    let fwd_limit = if history { HISTORY } else { 0 };
    Ok(messages::AddChatUser { chat_id: -chat, user_id: person_of(shared, user)?, fwd_limit })
}

fn add_to_channel(shared: &Shared, chat: i64, users: &[i64]) -> Result<channels::InviteToChannel> {
    let users = users.iter().map(|user| person_of(shared, *user)).collect::<Result<_>>()?;
    Ok(channels::InviteToChannel { channel: channel_of(shared, chat)?, users })
}

/// Whoever could not be added and may be sent an invitation.
pub fn missing(shared: &Shared, invitees: &[tl::enums::MissingInvitee]) -> Vec<Contact> {
    let one = |tl::enums::MissingInvitee::Invitee(m): &tl::enums::MissingInvitee| {
        let needs = m.premium_required_for_pm.then(|| "plan".to_string());
        invitee(shared, m.user_id).map(|c| Contact { needs: needs.or(c.needs), ..c })
    };
    invitees.iter().filter_map(one).collect()
}

/// Brings people into a group or channel. `result` says who did not get in.
pub async fn add(
    shared: &Arc<Shared>,
    link: &Link,
    chat: i64,
    people: &[i64],
    history: bool,
    result: &mut AdminResult,
) -> Result<()> {
    let kind = known(shared, chat)?.kind;
    ensure!(kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let ask = |group: Vec<i64>| async move {
        let _turn = shared.careful.lock().await;
        let answer = match kind {
            Kind::Group => link.call_now(&add_to_group(shared, chat, group[0], history)?).await,
            _ => link.call_now(&add_to_channel(shared, chat, &group)?).await,
        };
        let tl::enums::messages::InvitedUsers::Users(answer) = answer?;
        take(shared, &answer.updates);
        Ok(missing(shared, &answer.missing_invitees))
    };
    each(shared, groups(kind, people), pause(false), result, ask).await;
    Ok(())
}

/// Sends the link of the chat to each of these people.
async fn invite(
    shared: &Arc<Shared>,
    link: &Link,
    chat: i64,
    people: &[i64],
    result: &mut AdminResult,
) -> Result<()> {
    let url = invites::main_link(shared, link, chat, false).await?.url;
    let url = &url;
    let ask = |group: Vec<i64>| async move {
        let request = invitation(shared, group[0], url)?;
        let answer = link.call_now(&request).await?;
        shared.learn_from(&answer);
        match outgoing::find_sent(&answer, request.random_id) {
            Some(Sent { message: Some(message), .. }) => updates::keep_sent(shared, &message, None, None),
            Some(sent) => {
                let content = Content::Text { body: url.clone() };
                updates::keep_text(shared, group[0], &sent, Message { content, ..Message::default() });
            }
            None => {}
        }
        Ok(Vec::new())
    };
    each(shared, groups(Kind::Group, people), pause(true), result, ask).await;
    // Whoever takes no messages either cannot be reached at all.
    for contact in std::mem::take(&mut result.invite) {
        result.refused.push((contact.id, words::MAY_NOT_WRITE.into()));
    }
    Ok(())
}

fn invitation(shared: &Shared, user: i64, url: &str) -> Result<messages::SendMessage> {
    let options = SendOptions::default();
    let request = outgoing::text_request(shared, &ChatRef::from(user), url, &[], &options, random_id())?;
    // What the user was writing to this person is no part of it.
    Ok(messages::SendMessage { clear_draft: false, ..request })
}

fn ban_request(shared: &Shared, chat: i64, user: i64, bans: u32, until: i32) -> Result<Ask> {
    Ok(Ask::Ban(channels::EditBanned {
        channel: channel_of(shared, chat)?,
        participant: shared.input(user).context(Refused(words::CHAT_UNKNOWN.into()))?,
        banned_rights: peers::banned_rights(bans, until),
    }))
}

/// Everything a ban takes from somebody who is to be out.
fn out() -> u32 {
    ban::VIEW | members::bans_but(&[name::CHANGE_INFO, name::INVITE, name::PIN].map(String::from))
}

/// What puts somebody out, and what it takes after that not to keep him out.
fn remove_steps(shared: &Shared, chat: i64, user: i64, delete_messages: bool) -> Result<(Ask, Option<Ask>)> {
    Ok(match known(shared, chat)?.kind {
        Kind::User => return refused(words::NOT_FOR_THIS_CHAT),
        Kind::Group => {
            let user_id = person_of(shared, user)?;
            let request = messages::DeleteChatUser { revoke_history: delete_messages, chat_id: -chat, user_id };
            (Ask::GroupRemove(request), None)
        }
        _ => (ban_request(shared, chat, user, out(), 0)?, Some(ban_request(shared, chat, user, 0, 0)?)),
    })
}

/// Lifts the ban of somebody who was only to be put out. It must not stay
/// because the server wants a pause or a connection broke, so this one waits
/// and is asked for again.
async fn lift(shared: &Arc<Shared>, link: &Link, lift: &Ask) -> Result<()> {
    let mut answer = lift.send(shared, link, Pauses::SatOut).await;
    for _ in 1..LIFTS {
        if !answer.as_ref().is_err_and(errors::unanswered) {
            break;
        }
        tokio::time::sleep(BEFORE_LIFTING_AGAIN).await;
        // The connection may be another one by now.
        if let Ok(link) = shared.online() {
            answer = lift.send(shared, &link, Pauses::SatOut).await;
        }
    }
    match answer {
        Err(e) if !is_same(&e) => Err(Error::from(e).context(StillBanned)),
        _ => Ok(()),
    }
}

/// Deletes all that somebody wrote in a supergroup or channel, and his
/// reactions.
async fn delete_all_from(shared: &Shared, link: &Link, chat: i64, user: i64, pauses: Pauses) -> Result<()> {
    let participant = shared.input(user)?;
    let history =
        channels::DeleteParticipantHistory { channel: channel_of(shared, chat)?, participant: participant.clone() };
    in_pieces(|| link.ask(&history, pauses)).await.map_err(errors::refused)?;
    // Who asks for it gets no news of it.
    updates::deleted_from(shared, chat, user);
    let reactions = messages::DeleteParticipantReactions { peer: shared.input(chat)?, participant };
    agreed(link.ask(&reactions, pauses).await.map_err(errors::refused)?)
}

async fn remove(
    shared: &Arc<Shared>,
    link: &Link,
    chat: i64,
    people: &[i64],
    delete_messages: bool,
    result: &mut AdminResult,
) -> Result<()> {
    let kind = known(shared, chat)?.kind;
    ensure!(kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let ask = |group: Vec<i64>| async move {
        let (out, back) = remove_steps(shared, chat, group[0], delete_messages)?;
        if delete_messages && kind != Kind::Group {
            delete_all_from(shared, link, chat, group[0], Pauses::Told).await?;
        }
        out.send(shared, link, Pauses::Told).await?;
        if let Some(back) = back {
            lift(shared, link, &back).await?;
        }
        Ok(Vec::new())
    };
    each(shared, groups(Kind::Group, people), pause(false), result, ask).await;
    Ok(())
}

/// When nothing at all came of it, that is what the action comes to. Whoever
/// stayed banned is out, which is something.
fn unless_all_refused(result: AdminResult, asked: usize) -> Result<AdminResult> {
    let nothing = result.refused.len() >= asked && result.refused.iter().all(|(_, why)| why != words::STILL_BANNED);
    match result.refused.first() {
        Some((_, why)) if asked > 0 && nothing => refused(why),
        _ => Ok(result),
    }
}

// Bans

/// The bans that `AdminAction::Ban` stands for.
fn bans_for(banned: bool, rights: Option<&[String]>) -> u32 {
    match rights {
        _ if !banned => 0,
        None => out(),
        Some(allowed) => members::bans_but(allowed),
    }
}

/// The end of a ban as the server wants it.
fn end_of_ban(until: Option<Timestamp>, now: Timestamp) -> i32 {
    until.map_or(0, |until| i32::try_from((until / 1000).max(now / 1000 + SHORTEST_BAN)).unwrap_or(0))
}

// Roles, rights, tags

/// What somebody is in the group already, as far as it counts here.
#[derive(Clone, Debug, Default, PartialEq)]
struct Present {
    owner: bool,
    /// The rights of an admin; none in a basic group.
    admin: Option<u32>,
    tag: Option<String>,
}

impl Present {
    fn in_channel(participant: &tl::enums::ChannelParticipant) -> Self {
        use tl::enums::ChannelParticipant as P;
        match participant {
            P::Creator(p) => Present { owner: true, admin: Some(u32::MAX), tag: p.rank.clone() },
            P::Admin(p) => {
                Present { owner: false, admin: Some(peers::admin_bits(&p.admin_rights)), tag: p.rank.clone() }
            }
            _ => Present::default(),
        }
    }

    fn in_group(full: &tl::types::ChatFull, user: i64) -> Self {
        use tl::enums::{ChatParticipant as P, ChatParticipants::Participants};
        let Participants(all) = &full.participants else { return Present::default() };
        let one = |p: &P| match p {
            P::Creator(p) if p.user_id == user => Some(Present { owner: true, admin: Some(0), tag: p.rank.clone() }),
            P::Admin(p) if p.user_id == user => Some(Present { owner: false, admin: Some(0), tag: p.rank.clone() }),
            _ => None,
        };
        all.participants.iter().find_map(one).unwrap_or_default()
    }
}

/// What the official programs give a new admin.
fn default_rights(kind: Kind) -> u32 {
    let common = right::CHANGE_INFO | right::DELETE | right::BAN | right::INVITE | right::PIN | right::CALLS;
    if kind == Kind::Channel { common | right::POST | right::EDIT } else { common }
}

/// Whether the group is to become somebody else's. With a tag it is about the
/// tag, of whoever is the owner already, and nobody hands anything to himself.
fn hands_over(shared: &Shared, user: i64, role: MemberRole, tag: Option<&str>) -> bool {
    role == MemberRole::Owner && user != shared.me() && tag.is_none()
}

/// What it takes to make somebody this, with this tag. `role`: the one he has
/// when only the tag is to change.
fn role_steps(
    shared: &Shared,
    chat: i64,
    user: i64,
    role: MemberRole,
    rights: Option<&[String]>,
    tag: Option<&str>,
    present: &Present,
) -> Result<Vec<Ask>> {
    let kind = known(shared, chat)?.kind;
    ensure!(kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let label = || {
        let participant = shared.input(user).context(Refused(words::CHAT_UNKNOWN.into()))?;
        let request = messages::EditChatParticipantRank {
            peer: shared.input(chat)?,
            participant,
            rank: tag.unwrap_or_default().trim().to_string(),
        };
        anyhow::Ok(Ask::Tag(request))
    };
    if user == shared.me() {
        // Nobody changes his own rights.
        return if tag.is_some() { Ok(vec![label()?]) } else { refused(words::RIGHTS_STAY) };
    }
    ensure!(!present.owner, Refused(words::RIGHTS_STAY.into()));
    let is_admin = match role {
        MemberRole::Admin => true,
        MemberRole::Member => false,
        // What was taken from him stays taken.
        MemberRole::Restricted if tag.is_some() && rights.is_none() => return Ok(vec![label()?]),
        _ => return refused(words::NOT_FOR_THIS_CHAT),
    };
    let mut steps = Vec::new();
    if kind == Kind::Group {
        if is_admin != present.admin.is_some() {
            let user_id = person_of(shared, user)?;
            steps.push(Ask::GroupAdmin(messages::EditChatAdmin { chat_id: -chat, user_id, is_admin }));
        }
        if tag.is_some() {
            steps.push(label()?);
        }
        return Ok(steps);
    }
    if !is_admin && present.admin.is_none() && tag.is_some() {
        return Ok(vec![label()?]);
    }
    let rights = match (is_admin, rights, present.admin) {
        (false, ..) => 0,
        // What has no name here stays the way it is.
        (true, Some(names), had) => {
            members::admin_bits(names) | (had.unwrap_or(0) & !members::named_admin_bits())
        }
        (true, None, Some(had)) => had,
        (true, None, None) => default_rights(kind),
    };
    let had = present.tag.as_deref().filter(|_| is_admin);
    Ok(vec![Ask::Admin(channels::EditAdmin {
        channel: channel_of(shared, chat)?,
        user_id: person_of(shared, user)?,
        admin_rights: peers::admin_rights(rights),
        rank: tag.or(had).map(|tag| tag.trim().to_string()),
    })])
}

async fn present(shared: &Arc<Shared>, link: &Link, chat: i64, user: i64) -> Result<Present> {
    if user == shared.me() {
        return Ok(Present::default());
    }
    if known(shared, chat)?.kind == Kind::Group {
        return Ok(match info::full(shared, chat, members::PAGE_AGE).await? {
            Full::Chat(full) => Present::in_group(&full, user),
            _ => Present::default(),
        });
    }
    Ok(members::present(shared, link, chat, user).await?.map(|p| Present::in_channel(&p)).unwrap_or_default())
}

/// What the server says when the group is to become somebody else's, without
/// the password: whether it can, and that it wants one.
fn ownership(e: InvocationError) -> Error {
    if e.is("PASSWORD_HASH_INVALID") {
        return Refused(ipc::PASSWORD_NEEDED.into()).into();
    }
    errors::refused(e)
}

fn transfer_request(shared: &Shared, chat: i64, user: i64) -> Result<messages::EditChatCreator> {
    ensure!(user != shared.me(), Refused(words::RIGHTS_STAY.into()));
    ensure!(known(shared, chat)?.is(flag::CREATOR), Refused(words::ONLY_ADMINS_DO.into()));
    Ok(messages::EditChatCreator {
        peer: shared.input(chat)?,
        user_id: person_of(shared, user)?,
        password: tl::enums::InputCheckPasswordSrp::InputCheckPasswordEmpty,
    })
}

async fn hand_over(shared: &Arc<Shared>, link: &Link, chat: i64, user: i64, password: Option<&str>) -> Result<()> {
    let request = transfer_request(shared, chat, user)?;
    // Nothing here can prove a password to the server yet.
    ensure!(password.is_none(), Refused(words::PASSWORD_UNSUPPORTED.into()));
    take(shared, &link.call(&request).await.map_err(ownership)?);
    Ok(())
}

// Settings

/// The nearest pause the server takes.
fn slow_mode(seconds: u32) -> i32 {
    SLOW_MODES.into_iter().min_by_key(|allowed| allowed.abs_diff(seconds)).unwrap_or(0) as i32
}

/// What members may not do from now on, starting from what they may not now.
fn defaults(now: u32, settings: &ChatSettings) -> u32 {
    let mut bans = now;
    if let Some(who) = settings.send
        && (who == Who::Admins) != forbids(Some(bans), ban::PLAIN)
    {
        let sending = [
            name::SEND_TEXT,
            name::SEND_MEDIA,
            name::SEND_STICKERS,
            name::SEND_VOICE,
            name::SEND_FILES,
            name::SEND_POLLS,
            name::SEND_LINKS,
        ];
        bans = sending.iter().fold(bans, |bans, right| members::with(bans, right, who == Who::Everyone));
    }
    for (who, right) in [(settings.edit_info, name::CHANGE_INFO), (settings.add_members, name::INVITE)] {
        if let Some(who) = who {
            bans = members::with(bans, right, who == Who::Everyone);
        }
    }
    if let Some(allowed) = &settings.member_rights {
        let all = members::left(0);
        bans = all.iter().fold(bans, |bans, right| members::with(bans, right, allowed.contains(right)));
    }
    bans
}

/// Allowed reactions the way the page gives them: `*` stands for all.
fn reactions(allowed: &[String]) -> tl::enums::ChatReactions {
    match allowed {
        [] => tl::enums::ChatReactions::None,
        all if all.iter().any(|r| r == "*") => tl::types::ChatReactionsAll { allow_custom: true }.into(),
        some => {
            let one = |name: &String| match name.strip_prefix("emoji:").map(str::parse) {
                Some(Ok(document_id)) => vec![tl::types::ReactionCustomEmoji { document_id }.into()],
                _ => convert::reaction(name),
            };
            tl::types::ChatReactionsSome { reactions: some.iter().flat_map(one).collect() }.into()
        }
    }
}

/// Whether only a supergroup has something of this.
pub fn needs_supergroup(settings: &ChatSettings) -> bool {
    settings.approval == Some(true)
        || settings.slow_mode.is_some_and(|s| s > 0)
        || settings.history_for_new == Some(true)
        || settings.topics == Some(true)
        || settings.public_name.as_ref().is_some_and(|name| !name.trim().is_empty())
}

/// Whether a basic group has to become a supergroup for this. Only its owner
/// can have that.
fn must_grow(peer: &Peer, settings: &ChatSettings) -> Result<bool> {
    let grows = needs_supergroup(settings) && peer.kind == Kind::Group;
    ensure!(!grows || peer.is(flag::CREATOR), Refused(words::ONLY_THE_OWNER.into()));
    Ok(grows)
}

/// The settings that are never written from here.
pub fn is_foreign(s: &ChatSettings) -> bool {
    let written = ChatSettings {
        send: s.send,
        edit_info: s.edit_info,
        add_members: s.add_members,
        approval: s.approval,
        slow_mode: s.slow_mode,
        disappearing: s.disappearing,
        history_for_new: s.history_for_new,
        protect: s.protect,
        member_rights: s.member_rights.clone(),
        reactions: s.reactions.clone(),
        signatures: s.signatures,
        topics: s.topics,
        public_name: s.public_name.clone(),
        ..ChatSettings::default()
    };
    written != *s
}

/// What these settings take, each by itself and in this order. Something the
/// kind of chat does not have is refused.
fn settings_steps(shared: &Shared, chat: i64, settings: &ChatSettings) -> Result<Vec<Ask>> {
    let peer = known(shared, chat)?;
    let input = || shared.input(chat);
    let (user, group) = (peer.kind == Kind::User, matches!(peer.kind, Kind::Group | Kind::Supergroup));
    let (supergroup, channel) = (peer.kind == Kind::Supergroup, peer.kind == Kind::Channel);
    // Nothing to do in a basic group, which is that way already.
    let already = peer.kind == Kind::Group && !must_grow(&peer, settings)?;
    let s = settings;
    let of_members = s.send.is_some() || s.edit_info.is_some() || s.add_members.is_some() || s.member_rights.is_some();
    let of_supergroup =
        s.approval.is_some() || s.slow_mode.is_some() || s.history_for_new.is_some() || s.topics.is_some();
    let fits = (!of_members || group)
        && (!of_supergroup || supergroup || already)
        && (s.public_name.is_none() || supergroup || channel || already)
        && (s.signatures.is_none() || channel)
        && (s.reactions.is_none() || !user)
        && !is_foreign(s);
    ensure!(fits, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let mut steps = Vec::new();
    let now = peer.default_banned.unwrap_or(0);
    let bans = defaults(now, s);
    if bans != now {
        let banned_rights = peers::banned_rights(bans, 0);
        steps.push(Ask::Defaults(messages::EditChatDefaultBannedRights { peer: input()?, banned_rights }));
    }
    if let Some(enabled) = s.approval.filter(|_| supergroup) {
        let channel = channel_of(shared, chat)?;
        steps.push(Ask::Approval(channels::ToggleJoinRequest {
            apply_to_invites: false,
            channel,
            enabled,
            guard_bot: None,
        }));
    }
    if let Some(seconds) = s.slow_mode.filter(|_| supergroup) {
        let channel = channel_of(shared, chat)?;
        steps.push(Ask::SlowMode(channels::ToggleSlowMode { channel, seconds: slow_mode(seconds) }));
    }
    if let Some(seconds) = s.disappearing {
        let period = i32::try_from(seconds).unwrap_or(i32::MAX);
        steps.push(Ask::Timer(messages::SetHistoryTtl { peer: input()?, period }));
    }
    if let Some(shown) = s.history_for_new.filter(|_| supergroup) {
        let channel = channel_of(shared, chat)?;
        steps.push(Ask::OldHistory(channels::TogglePreHistoryHidden { channel, enabled: !shown }));
    }
    if let Some(enabled) = s.protect {
        ensure!(!user || shared.is_premium(), Refused(words::ONLY_WITH_PREMIUM.into()));
        steps.push(Ask::Protect(messages::ToggleNoForwards { peer: input()?, enabled, request_msg_id: None }));
    }
    if let Some(allowed) = &s.reactions {
        steps.push(Ask::Reactions(messages::SetChatAvailableReactions {
            peer: input()?,
            available_reactions: reactions(allowed),
            reactions_limit: None,
            paid_enabled: None,
        }));
    }
    if let Some(signatures_enabled) = s.signatures {
        let channel = channel_of(shared, chat)?;
        steps.push(Ask::Signatures(channels::ToggleSignatures {
            signatures_enabled,
            profiles_enabled: false,
            channel,
        }));
    }
    if let Some(enabled) = s.topics.filter(|_| supergroup) {
        let channel = channel_of(shared, chat)?;
        steps.push(Ask::Topics(channels::ToggleForum { channel, enabled, tabs: false, sidebar: false }));
    }
    if let Some(name) = s.public_name.as_ref().filter(|_| supergroup || channel) {
        let username = name.trim().trim_start_matches('@').to_string();
        steps.push(Ask::PublicName(channels::UpdateUsername { channel: channel_of(shared, chat)?, username }));
    }
    Ok(steps)
}

/// Makes a supergroup of a basic group and tells which one.
async fn grow(shared: &Arc<Shared>, link: &Link, chat: i64) -> Result<i64> {
    let answer = link.call(&messages::MigrateChat { chat_id: -chat }).await.map_err(errors::refused)?;
    // Everything about it moves over with this.
    take(shared, &answer);
    shared.store.successor(chat)?.context(Refused(words::NOT_ACCEPTED.into()))
}

/// Writes some settings. Tells the new chat when a basic group had to become
/// a supergroup.
pub async fn set(shared: &Arc<Shared>, link: &Link, chat: i64, settings: &ChatSettings) -> Result<Option<i64>> {
    let grows = must_grow(&known(shared, chat)?, settings)?;
    let now = if grows { grow(shared, link, chat).await? } else { chat };
    let steps = settings_steps(shared, now, settings)?;
    for step in &steps {
        if let Err(e) = step.carry_out(shared, link).await {
            if grows {
                info::renew(shared, now);
            }
            return Err(e);
        }
    }
    if let Some(name) = &settings.public_name {
        named(shared, now, name);
    }
    Ok(grows.then_some(now))
}

/// The server says no more than yes to a new public name.
fn named(shared: &Shared, chat: i64, name: &str) {
    let username = Some(name.trim().trim_start_matches('@').to_string()).filter(|n| !n.is_empty());
    if let Some(peer) = shared.peer(chat).filter(|p| p.kind != Kind::Group) {
        shared.learn_peer(&Peer { username, ..peer });
    }
}

// People who asked to join

fn answer_request(shared: &Shared, chat: i64, user: i64, approved: bool) -> Result<Ask> {
    let (peer, user_id) = (shared.input(chat)?, person_of(shared, user)?);
    Ok(Ask::Request(messages::HideChatJoinRequest { approved, peer, user_id }))
}

fn answer_all(shared: &Shared, chat: i64, approved: bool) -> Result<Ask> {
    Ok(Ask::AllRequests(messages::HideAllChatJoinRequests { approved, peer: shared.input(chat)?, link: None }))
}

async fn answer_requests(
    shared: &Arc<Shared>,
    link: &Link,
    chat: i64,
    people: &[i64],
    approved: bool,
    result: &mut AdminResult,
) {
    let ask = |group: Vec<i64>| async move {
        match answer_request(shared, chat, group[0], approved)?.send(shared, link, Pauses::Told).await {
            // Another admin was faster.
            Err(e) if !e.is("HIDE_REQUESTER_MISSING") => Err(e.into()),
            _ => Ok(Vec::new()),
        }
    };
    each(shared, groups(Kind::Group, people), pause(false), result, ask).await;
}

// The door

/// Whether an action only looks at something, or is none of this network's.
fn changes_nothing(action: &AdminAction) -> bool {
    matches!(
        action,
        AdminAction::Links
            | AdminAction::Log
            | AdminAction::NotSpam { .. }
            | AdminAction::Uninvite { .. }
            | AdminAction::Topic { .. }
            | AdminAction::Reports
            | AdminAction::Children { .. }
            | AdminAction::Names { .. }
    )
}

/// Carries out one action of an admin.
pub async fn act(shared: &Arc<Shared>, link: &Link, chat: i64, action: &AdminAction) -> Result<AdminResult> {
    let done = carry_out(shared, link, chat, action).await;
    if !changes_nothing(action) {
        // One that failed may have got half of the way. A group that became
        // another chat is looked at there.
        let grown = done.as_ref().ok().and_then(|result| result.chat.as_ref()?.parse().ok());
        info::renew(shared, grown.unwrap_or(chat));
    }
    done
}

async fn carry_out(shared: &Arc<Shared>, link: &Link, chat: i64, action: &AdminAction) -> Result<AdminResult> {
    let mut result = AdminResult::default();
    match action {
        AdminAction::Rename { name } => rename(shared, chat, name)?.carry_out(shared, link).await?,
        AdminAction::Describe { text } => set_about(shared, link, chat, text).await?,
        AdminAction::Picture { path } => {
            set_picture(shared, link, chat, path.as_deref().map(Path::new)).await?;
        }
        AdminAction::Add { users, history } => {
            let people = people(shared, users, &mut result);
            add(shared, link, chat, &people, *history, &mut result).await?;
        }
        AdminAction::Invite { users } => {
            let people = people(shared, users, &mut result);
            invite(shared, link, chat, &people, &mut result).await?;
        }
        AdminAction::Remove { users, delete_messages } => {
            let people = people(shared, users, &mut result);
            remove(shared, link, chat, &people, *delete_messages, &mut result).await?;
            return unless_all_refused(result, users.len());
        }
        AdminAction::Role { user, role, tag, password, .. }
            if hands_over(shared, id_of(user)?, *role, tag.as_deref()) =>
        {
            hand_over(shared, link, chat, id_of(user)?, password.as_deref()).await?;
        }
        AdminAction::Role { user, role, rights, tag, .. } => {
            let user = id_of(user)?;
            let present = present(shared, link, chat, user).await?;
            for step in role_steps(shared, chat, user, *role, rights.as_deref(), tag.as_deref(), &present)? {
                step.carry_out(shared, link).await?;
            }
        }
        AdminAction::Ban { user, banned, rights, until, delete_messages } => {
            let user = id_of(user)?;
            let (bans, until) = (bans_for(*banned, rights.as_deref()), end_of_ban(*until, now_ms()));
            let request = ban_request(shared, chat, user, bans, if bans == 0 { 0 } else { until })?;
            if *banned && *delete_messages {
                delete_all_from(shared, link, chat, user, Pauses::SatOut).await?;
            }
            request.carry_out(shared, link).await?;
        }
        AdminAction::Settings { settings } => {
            let grown = set(shared, link, chat, settings).await?;
            result.chat = grown.map(|chat| chat.to_string());
        }
        AdminAction::MainLink { reset } => {
            result.link = Some(invites::main_link(shared, link, chat, *reset).await?);
        }
        AdminAction::Links => {
            result.links = invites::links(shared, link, chat).await?;
        }
        AdminAction::Link { link: wanted } => result.link = invites::change(shared, link, chat, wanted).await?,
        AdminAction::Requests { users, approve } if users.is_empty() => {
            answer_all(shared, chat, *approve)?.carry_out(shared, link).await?;
        }
        AdminAction::Requests { users, approve } => {
            let people = people(shared, users, &mut result);
            answer_requests(shared, link, chat, &people, *approve, &mut result).await;
            return unless_all_refused(result, users.len());
        }
        AdminAction::Log => result.log = actions::log(shared, link, chat).await?,
        AdminAction::NotSpam { message } => actions::not_spam(shared, link, chat, message).await?,
        AdminAction::Uninvite { .. }
        | AdminAction::Topic { .. }
        | AdminAction::Reports
        | AdminAction::Children { .. }
        | AdminAction::Names { .. } => return refused(words::NOT_FOR_THIS_CHAT),
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tl::Serializable;

    use super::*;
    use crate::link::tests::{dead_link, is_a, rpc, scripted};
    use crate::members::testing::{admin, creator, plain};
    use crate::peers::channel;
    use crate::shared::lock;
    use crate::tests::{ANA, Bench, GROUP, ME, bench, chat_full, group, supergroup, user};

    const NEWS: i64 = 8;

    /// Knows a basic group, a supergroup (9) and a channel (8), and some
    /// people.
    fn admins(name: &str) -> Bench {
        let b = bench(name);
        let news = tl::types::Channel { megagroup: false, broadcast: true, ..supergroup(NEWS, "News") };
        let people = [(6, "Bob"), (7, "Carl"), (10, "Dora")].map(|(id, name)| user(id, name).into());
        b.shared.learn(&people, &[group(20, "Trip").into(), news.into()]);
        b
    }

    fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
        result.unwrap_err().downcast_ref::<Refused>().expect("not refused").0.clone()
    }

    fn trip() -> tl::enums::InputChannel {
        tl::types::InputChannel { channel_id: 9, access_hash: 90 }.into()
    }

    fn bob() -> tl::enums::InputUser {
        tl::types::InputUser { user_id: 6, access_hash: 60 }.into()
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    // Name, description, picture

    #[tokio::test]
    async fn each_kind_is_renamed_in_its_own_way() {
        let b = admins("admin-rename");
        let title = "Summit".to_string();
        let group = Ask::GroupTitle(messages::EditChatTitle { chat_id: 20, title: title.clone() });
        assert_eq!(rename(&b.shared, GROUP, " Summit ").unwrap(), group);
        let channel_title = Ask::Title(channels::EditTitle { channel: trip(), title });
        assert_eq!(rename(&b.shared, channel(9), "Summit").unwrap(), channel_title);
        assert_eq!(refusal(rename(&b.shared, ANA, "x")), words::NOT_FOR_THIS_CHAT);
        // The description goes the same way everywhere.
        for chat in [GROUP, channel(9), channel(NEWS)] {
            let Ask::About(request) = describe(&b.shared, chat, "Where to\n").unwrap() else { panic!() };
            assert_eq!((request.peer, request.about.as_str()), (b.shared.input(chat).unwrap(), "Where to"));
        }
        let Ask::GroupPhoto(taken) = picture(&b.shared, GROUP, None).unwrap() else { panic!() };
        assert_eq!((taken.chat_id, taken.photo), (20, tl::enums::InputChatPhoto::Empty));
        let file = tl::types::InputFile { id: 1, parts: 1, name: "picture.jpg".into(), md5_checksum: String::new() };
        let Ask::Photo(new) = picture(&b.shared, channel(9), Some(file.into())).unwrap() else { panic!() };
        assert!(matches!(new.photo, tl::enums::InputChatPhoto::InputChatUploadedPhoto(p) if p.file.is_some()));
        // A picture that is not there does not get as far as the server.
        let gone = Path::new("/nowhere.jpg");
        let set = set_picture(&b.shared, &dead_link(), GROUP, Some(gone)).await;
        assert_eq!(refusal(set), words::BAD_PICTURE);
    }

    #[test]
    fn not_modified_is_success() {
        for name in ["CHAT_NOT_MODIFIED", "CHAT_ABOUT_NOT_MODIFIED", "USERNAME_NOT_MODIFIED"] {
            done(Err(rpc(400, name)), words::NOT_ACCEPTED).unwrap();
        }
        done(Ok(true), words::NOT_ACCEPTED).unwrap();
        assert_eq!(refusal(done(Ok(false), words::NAME_TAKEN)), words::NAME_TAKEN);
        assert_eq!(refusal(done(Err(rpc(400, "CHAT_ABOUT_TOO_LONG")), "")), words::ABOUT_TOO_LONG);
        assert_eq!(refusal(done(Err(rpc(400, "CHAT_TITLE_EMPTY")), "")), words::NAME_EMPTY);
    }

    // People in and out

    #[tokio::test]
    async fn missing_invitees_come_back_for_invitation() {
        let b = admins("admin-missing");
        let one = |user_id, premium_required_for_pm| {
            tl::types::MissingInvitee { premium_would_allow_invite: false, premium_required_for_pm, user_id }.into()
        };
        let people = missing(&b.shared, &[one(6, false), one(7, true), one(99, false)]);
        let told: Vec<_> = people.iter().map(|c| (c.id.as_str(), c.name.as_str(), c.needs.as_deref())).collect();
        assert_eq!(told, [("6", "Bob", None), ("7", "Carl", Some("plan"))]);
        // The same for whoever the server refuses by name.
        assert_eq!(fate(&rpc(403, "USER_PRIVACY_RESTRICTED").into()), Fate::Invite);
        assert_eq!(fate(&rpc(400, "USER_NOT_MUTUAL_CONTACT").into()), Fate::Invite);
        assert!(matches!(fate(&rpc(400, "USER_CHANNELS_TOO_MUCH").into()), Fate::Refused(_)));
    }

    /// Asks about 6, 7 and 10, of whom the second gets this answer. Tells whom
    /// it got to.
    async fn asked(b: &Bench, second: &'static str, code: i32) -> (AdminResult, Vec<i64>) {
        let (mut result, seen) = (AdminResult::default(), Mutex::new(Vec::new()));
        let ask = |group: Vec<i64>| {
            lock(&seen).extend(&group);
            async move { if group == [7] { Err(rpc(code, second).into()) } else { Ok(Vec::new()) } }
        };
        each(&b.shared, groups(Kind::Group, &[6, 7, 10]), Duration::ZERO, &mut result, ask).await;
        (result, seen.into_inner().unwrap())
    }

    #[tokio::test]
    async fn peer_flood_stops_the_rest() {
        let b = admins("admin-flood");
        let (result, seen) = asked(&b, "PEER_FLOOD", 400).await;
        let limited = |id: &str| (id.to_string(), words::LIMITED.to_string());
        assert_eq!((seen, result.refused), (vec![6, 7], vec![limited("7"), limited("10")]));
        // What is about one of them is no reason to stop.
        let (result, seen) = asked(&b, "USER_PRIVACY_RESTRICTED", 403).await;
        assert_eq!((seen.len(), result.refused.len(), result.invite[0].id.as_str()), (3, 0, "7"));
        let (result, seen) = asked(&b, "USER_KICKED", 400).await;
        assert_eq!((seen.len(), result.refused.len()), (3, 1));
    }

    #[tokio::test]
    async fn a_wait_stops_the_rest_too() {
        let b = admins("admin-wait");
        let (result, seen) = asked(&b, "FLOOD_WAIT_30", 420).await;
        let waits = |id: &str| (id.to_string(), words::NOT_DONE_WAIT.to_string());
        assert_eq!((seen, result.refused), (vec![6, 7], vec![waits("7"), waits("10")]));
        // Nor does it go on when nobody knows whether an answer comes at all.
        let (mut result, link) = (AdminResult::default(), dead_link());
        let (shared, people) = (&b.shared, [6, 7]);
        tokio::time::timeout(Duration::from_secs(10), add(shared, &link, GROUP, &people, false, &mut result))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.refused.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["6", "7"]);
    }

    #[tokio::test]
    async fn history_is_shared_only_when_asked() {
        let b = admins("admin-history");
        let request = |history| add_to_group(&b.shared, GROUP, 6, history).unwrap();
        assert_eq!((request(false).fwd_limit, request(true).fwd_limit), (0, 100));
        assert_eq!((request(true).chat_id, request(true).user_id), (20, bob()));
        // Together where the server takes them together.
        let both = add_to_channel(&b.shared, channel(9), &[6, 7]).unwrap();
        assert_eq!((both.channel, both.users.len()), (trip(), 2));
        let many: Vec<i64> = (1..=150).collect();
        assert_eq!(groups(Kind::Supergroup, &many).iter().map(Vec::len).collect::<Vec<_>>(), [100, 50]);
        assert_eq!(groups(Kind::Group, &many).len(), 150);
        // Whoever nobody knows is not asked about.
        let mut result = AdminResult::default();
        assert_eq!(people(&b.shared, &strings(&["6", "x", "99", "6", "7"]), &mut result), [6, 7]);
        assert_eq!(result.refused.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["x", "99"]);
    }

    #[tokio::test]
    async fn invitations_are_two_seconds_apart() {
        assert_eq!((pause(true), pause(false)), (Duration::from_secs(2), Duration::from_secs(1)));
        let b = admins("admin-invite");
        let first = invitation(&b.shared, 6, "https://t.me/+a").unwrap();
        let second = invitation(&b.shared, 7, "https://t.me/+a").unwrap();
        assert_eq!((first.message.as_str(), first.clear_draft), ("https://t.me/+a", false));
        assert_ne!(first.random_id, second.random_id);
    }

    /// What a server that agrees with everything answers.
    fn yes(request: &[u8]) -> Result<Vec<u8>, InvocationError> {
        if is_a::<channels::DeleteParticipantHistory>(request) {
            let done = tl::types::messages::AffectedHistory { pts: 1, pts_count: 0, offset: 0 };
            return Ok(tl::enums::messages::AffectedHistory::from(done).to_bytes());
        }
        if is_a::<messages::DeleteParticipantReactions>(request) {
            return Ok(true.to_bytes());
        }
        let (updates, users, chats) = (Vec::new(), Vec::new(), Vec::new());
        Ok(tl::enums::Updates::from(tl::types::Updates { updates, users, chats, date: 0, seq: 0 }).to_bytes())
    }

    fn removal(users: &[&str], delete_messages: bool) -> AdminAction {
        AdminAction::Remove { users: strings(users), delete_messages }
    }

    #[tokio::test]
    async fn a_removal_stops_at_the_first_wait() {
        let b = admins("admin-remove-wait");
        // Nobody sits out half a minute here.
        let link = scripted(|_, _| Err(rpc(420, "FLOOD_WAIT_30")));
        let soon = Duration::from_secs(10);
        for (chat, delete) in [(channel(9), false), (channel(9), true), (GROUP, false), (GROUP, true)] {
            let action = removal(&["6", "7"], delete);
            let done = tokio::time::timeout(soon, act(&b.shared, &link, chat, &action)).await.unwrap();
            assert_eq!(refusal(done), words::NOT_DONE_WAIT);
            assert_eq!(link.asked().len(), 1);
        }
        // Nor for those who asked to join.
        let action = AdminAction::Requests { users: strings(&["6", "7"]), approve: true };
        let done = tokio::time::timeout(soon, act(&b.shared, &link, channel(9), &action)).await.unwrap();
        assert_eq!((refusal(done).as_str(), link.asked().len()), (words::NOT_DONE_WAIT, 1));
    }

    #[tokio::test]
    async fn a_ban_that_was_not_to_stay_is_lifted_again_and_again() {
        let b = admins("admin-lift-again");
        // The answer to the first lift gets lost.
        let link = |lost: bool| {
            scripted(move |number, request| match number {
                1 if lost => Err(InvocationError::Dropped("gone")),
                _ => yes(request),
            })
        };
        for (lost, asked) in [(false, 2), (true, 3)] {
            let link = Arc::new(link(lost));
            b.shared.set_link(Some(link.clone()));
            let done = act(&b.shared, &link, channel(9), &removal(&["6"], false)).await.unwrap();
            assert!(done.refused.is_empty());
            let requests = link.asked();
            assert_eq!(requests.len(), asked);
            assert!(requests.iter().all(|r| is_a::<channels::EditBanned>(r)));
            assert!(requests[0] != requests[1] && requests[1] == requests[asked - 1]);
        }
        // With what he wrote gone as well.
        let link = link(false);
        act(&b.shared, &link, channel(9), &removal(&["6"], true)).await.unwrap();
        assert_eq!(link.asked().len(), 4);
    }

    #[tokio::test]
    async fn whoever_stays_banned_is_told_so() {
        let b = admins("admin-still-banned");
        // Whether the server says no, wants a pause or says nothing.
        for (code, name, others) in [
            (400, "CHAT_ADMIN_REQUIRED", Some(words::ONLY_ADMINS_DO)),
            (420, "FLOOD_WAIT_9000", Some(words::NOT_DONE_WAIT)),
            (0, "", None),
        ] {
            let link = Arc::new(scripted(move |number, request| match (number, code) {
                (0, _) => yes(request),
                (_, 0) => Err(InvocationError::Dropped("gone")),
                _ => Err(rpc(code, name)),
            }));
            b.shared.set_link(Some(link.clone()));
            let done = act(&b.shared, &link, channel(9), &removal(&["6", "7"], false)).await.unwrap();
            let [(bob, why), (carl, reason)] = done.refused.as_slice() else { panic!("{:?}", done.refused) };
            assert_eq!((bob.as_str(), why.as_str(), carl.as_str()), ("6", words::STILL_BANNED, "7"));
            assert!(others.is_none_or(|others| others == reason) && reason != words::STILL_BANNED);
            // The other one was not touched.
            let lifts = link.asked().len() - 1;
            assert_eq!(lifts, if others.is_some() { 1 } else { LIFTS as usize });
        }
    }

    #[tokio::test]
    async fn remove_in_a_supergroup_is_ban_then_lift() {
        let b = admins("admin-remove");
        let steps = remove_steps(&b.shared, channel(9), 6, false).unwrap();
        let (Ask::Ban(ban), Some(Ask::Ban(lift))) = &steps else { panic!("{steps:?}") };
        let bans = |r: &channels::EditBanned| peers::bans(&r.banned_rights);
        assert!(bans(ban).0 & ban::VIEW != 0 && bans(lift) == (0, None));
        assert_eq!((&ban.participant, &lift.participant), (&b.shared.input(6).unwrap(), &ban.participant));
        let steps = remove_steps(&b.shared, GROUP, 6, true).unwrap();
        let gone = messages::DeleteChatUser { revoke_history: true, chat_id: 20, user_id: bob() };
        assert_eq!(steps, (Ask::GroupRemove(gone), None));
        assert_eq!(refusal(remove_steps(&b.shared, ANA, 6, false)), words::NOT_FOR_THIS_CHAT);
        // When it worked for nobody, that is the answer.
        let refused = vec![("6".to_string(), words::ONLY_ADMINS_DO.to_string())];
        let result = AdminResult { refused, ..AdminResult::default() };
        assert_eq!(refusal(unless_all_refused(result.clone(), 1)), words::ONLY_ADMINS_DO);
        assert!(unless_all_refused(result, 2).is_ok());
        let refused = vec![("6".to_string(), words::STILL_BANNED.to_string())];
        assert!(unless_all_refused(AdminResult { refused, ..AdminResult::default() }, 1).is_ok());
    }

    // Roles, rights, tags

    /// What somebody who is this already takes to become that.
    fn role_of(b: &Bench, chat: i64, wanted: MemberRole, rights: Option<&[&str]>, had: &Present) -> Vec<Ask> {
        let rights = rights.map(strings);
        role_steps(&b.shared, chat, 6, wanted, rights.as_deref(), None, had).unwrap()
    }

    fn rights_in(steps: &[Ask]) -> u32 {
        let [Ask::Admin(request)] = steps else { panic!("{steps:?}") };
        peers::admin_bits(&request.admin_rights)
    }

    #[tokio::test]
    async fn admin_rights_round_trip() {
        let b = admins("admin-rights");
        let names = [name::BAN, name::DELETE_MESSAGES, name::PIN];
        let steps = role_of(&b, channel(9), MemberRole::Admin, Some(&names), &Present::default());
        let mut back = members::admin_names(rights_in(&steps));
        back.sort();
        let mut expected = strings(&names);
        expected.sort();
        assert_eq!(back, expected);
        // What has no name here is left the way it is, and the rest follows.
        let stories = 1 << 14;
        assert_eq!(members::named_admin_bits() & stories, 0);
        let had = Present::in_channel(&admin(6, stories | right::PIN, Some("Cook")));
        let steps = role_of(&b, channel(9), MemberRole::Admin, Some(&[name::BAN]), &had);
        assert_eq!(rights_in(&steps), right::BAN | stories);
        // The tag stays unless another is given.
        assert!(matches!(steps.as_slice(), [Ask::Admin(r)] if r.rank.as_deref() == Some("Cook")));
        assert_eq!(rights_in(&role_of(&b, channel(9), MemberRole::Admin, None, &had)), stories | right::PIN);
        assert_eq!(rights_in(&role_of(&b, channel(9), MemberRole::Member, None, &had)), 0);
    }

    #[tokio::test]
    async fn default_admin_rights_differ_for_channels() {
        let b = admins("admin-defaults");
        let new = |chat| rights_in(&role_of(&b, chat, MemberRole::Admin, None, &Present::default()));
        let (trip, news) = (new(channel(9)), new(channel(NEWS)));
        assert!(trip & (right::POST | right::EDIT) == 0 && news & right::POST != 0 && news & right::EDIT != 0);
        assert!([trip, news].iter().all(|r| r & right::BAN != 0 && r & right::ADD_ADMINS == 0));
        // A basic group knows no rights, and says so only when it changes.
        let steps = role_of(&b, GROUP, MemberRole::Admin, None, &Present::default());
        assert_eq!(steps, [Ask::GroupAdmin(messages::EditChatAdmin { chat_id: 20, user_id: bob(), is_admin: true })]);
        let had = Present { admin: Some(0), ..Present::default() };
        assert!(role_of(&b, GROUP, MemberRole::Admin, None, &had).is_empty());
        assert_eq!(role_of(&b, GROUP, MemberRole::Member, None, &had).len(), 1);
    }

    #[tokio::test]
    async fn a_member_tag_uses_the_rank_request() {
        let b = admins("admin-tag");
        let steps = |chat, had: &Present, role| {
            role_steps(&b.shared, chat, 6, role, None, Some(" Cook "), had).unwrap()
        };
        for chat in [GROUP, channel(9)] {
            let steps = steps(chat, &Present::default(), MemberRole::Member);
            let [Ask::Tag(request)] = steps.as_slice() else { panic!("{steps:?}") };
            assert_eq!((request.rank.as_str(), &request.participant), ("Cook", &b.shared.input(6).unwrap()));
        }
        // An admin's goes with his rights.
        let had = Present::in_channel(&admin(6, right::PIN, None));
        let steps = steps(channel(9), &had, MemberRole::Admin);
        assert!(matches!(steps.as_slice(), [Ask::Admin(r)] if r.rank.as_deref() == Some("Cook")));
        assert_eq!(rights_in(&steps), right::PIN);
    }

    #[tokio::test]
    async fn the_tag_of_somebody_restricted_leaves_him_restricted() {
        let b = admins("admin-tag-restricted");
        let had = Present::in_channel(&members::testing::banned(6, ban::MEDIA, 0));
        let steps = |rights: Option<&[String]>, tag| {
            role_steps(&b.shared, channel(9), 6, MemberRole::Restricted, rights, tag, &had)
        };
        let tag = steps(None, Some("Cook")).unwrap();
        assert!(matches!(tag.as_slice(), [Ask::Tag(r)] if r.rank == "Cook"));
        // What he may do is not changed by a role.
        assert_eq!(refusal(steps(None, None)), words::NOT_FOR_THIS_CHAT);
        assert_eq!(refusal(steps(Some(&[]), Some("Cook"))), words::NOT_FOR_THIS_CHAT);
    }

    #[tokio::test]
    async fn an_owner_gives_himself_a_tag_and_nobody_the_group() {
        let b = admins("admin-owner-tag");
        let mine = tl::types::Channel { creator: true, ..supergroup(9, "Trip") };
        b.shared.learn(&[], &[mine.into(), tl::types::Chat { creator: true, ..group(20, "Trip") }.into()]);
        let role = |user: i64, tag: Option<&str>, password: Option<&str>| AdminAction::Role {
            user: user.to_string(),
            role: MemberRole::Owner,
            rights: None,
            tag: tag.map(String::from),
            password: password.map(String::from),
        };
        let link = scripted(|_, request| yes(request));
        for chat in [GROUP, channel(9)] {
            for password in [None, Some("x")] {
                act(&b.shared, &link, chat, &role(ME, Some("Cook"), password)).await.unwrap();
                let asked = link.asked();
                assert!(matches!(asked.as_slice(), [r] if is_a::<messages::EditChatParticipantRank>(r)));
                // Without a tag there is nothing to do, least of all giving it away.
                let done = act(&b.shared, &link, chat, &role(ME, None, password)).await;
                assert_eq!(refusal(done), words::RIGHTS_STAY);
                assert!(link.asked().is_empty());
            }
        }
        assert_eq!(refusal(transfer_request(&b.shared, channel(9), ME)), words::RIGHTS_STAY);
        // The tag of an owner who is somebody else is about him, too.
        let theirs = scripted(|_, _| {
            let (chats, users) = (Vec::new(), Vec::new());
            let bob = tl::types::channels::ChannelParticipant { participant: creator(6), chats, users };
            Ok(tl::enums::channels::ChannelParticipant::from(bob).to_bytes())
        });
        let done = act(&b.shared, &theirs, channel(9), &role(6, Some("Cook"), None)).await;
        assert_eq!((refusal(done).as_str(), theirs.asked().len()), (words::RIGHTS_STAY, 1));
        // Only without one it is about the group.
        act(&b.shared, &link, channel(9), &role(6, None, None)).await.unwrap();
        assert!(matches!(link.asked().as_slice(), [r] if is_a::<messages::EditChatCreator>(r)));
    }

    #[tokio::test]
    async fn my_own_tag_changes_no_role() {
        let b = admins("admin-my-tag");
        let mine = |tag| role_steps(&b.shared, channel(9), ME, MemberRole::Member, None, tag, &Present::default());
        let steps = mine(Some("Cook")).unwrap();
        assert!(matches!(steps.as_slice(), [Ask::Tag(r)] if r.participant == b.shared.input(ME).unwrap()));
        assert_eq!(refusal(mine(None)), words::RIGHTS_STAY);
        // Nobody takes anything from the owner either.
        let owner = Present::in_channel(&creator(6));
        let steps = role_steps(&b.shared, channel(9), 6, MemberRole::Member, None, None, &owner);
        assert_eq!(refusal(steps), words::RIGHTS_STAY);
        assert_eq!(Present::in_channel(&plain(6, Some("Cook"))), Present::default());
        let mut full = chat_full(20, &[7]);
        let tl::enums::ChatParticipants::Participants(list) = &mut full.participants else { panic!() };
        list.participants.push(tl::types::ChatParticipantCreator { user_id: 6, rank: None }.into());
        assert!(Present::in_group(&full, 6).owner && Present::in_group(&full, 7).admin.is_none());
    }

    #[tokio::test]
    async fn transfer_without_password_answers_the_agreed_text() {
        let b = admins("admin-transfer");
        assert_eq!(refusal(transfer_request(&b.shared, channel(9), 6)), words::ONLY_ADMINS_DO);
        let mine = tl::types::Channel { creator: true, ..supergroup(9, "Trip") };
        b.shared.learn(&[], &[mine.into()]);
        let request = transfer_request(&b.shared, channel(9), 6).unwrap();
        assert_eq!(request.password, tl::enums::InputCheckPasswordSrp::InputCheckPasswordEmpty);
        let refused = |name| refusal::<()>(Err(ownership(rpc(400, name))));
        assert_eq!(refused("PASSWORD_HASH_INVALID"), ipc::PASSWORD_NEEDED);
        assert_ne!(refused("PASSWORD_MISSING"), ipc::PASSWORD_NEEDED);
        // With one, nothing is asked for yet.
        let over = hand_over(&b.shared, &dead_link(), channel(9), 6, Some("x")).await;
        assert_eq!(refusal(over), words::PASSWORD_UNSUPPORTED);
    }

    // Bans

    #[test]
    fn ban_takes_everything() {
        let bans = bans_for(true, None);
        assert!(forbids(Some(bans), ban::VIEW));
        assert!(members::left(bans).iter().all(|n| [name::CHANGE_INFO, name::INVITE, name::PIN].contains(&n.as_str())));
        // The end is far enough away not to mean for ever.
        let now = 1_700_000_000_000;
        assert_eq!((end_of_ban(None, now), end_of_ban(Some(now + 5_000), now)), (0, 1_700_000_035));
        assert_eq!(end_of_ban(Some(now + 3_600_000), now), 1_700_003_600);
        assert_eq!(end_of_ban(Some(i64::MAX), now), 0);
    }

    #[test]
    fn allowed_list_is_inverted() {
        let allowed = strings(&[name::SEND_TEXT, name::SEND_LINKS]);
        let bans = bans_for(true, Some(&allowed));
        assert!(!forbids(Some(bans), ban::VIEW));
        assert_eq!(members::left(bans), allowed);
        assert_eq!(members::left(bans_for(true, Some(&[]))), Vec::<String>::new());
    }

    #[tokio::test]
    async fn lift_is_empty_rights() {
        assert_eq!(bans_for(false, Some(&strings(&[name::SEND_TEXT]))), 0);
        let b = admins("admin-lift");
        let lift = ban_request(&b.shared, channel(9), 6, bans_for(false, None), 0).unwrap();
        let Ask::Ban(request) = lift else { panic!() };
        assert_eq!(request.banned_rights, peers::banned_rights(0, 0));
        assert_eq!(refusal(ban_request(&b.shared, GROUP, 6, 0, 0)), words::NOT_FOR_THIS_CHAT);
    }

    // Settings

    fn steps(b: &Bench, chat: i64, settings: ChatSettings) -> Vec<Ask> {
        settings_steps(&b.shared, chat, &settings).unwrap()
    }

    #[tokio::test]
    async fn each_setting_has_its_request() {
        let b = admins("admin-settings");
        let nothing = ChatSettings::default;
        let one = |chat, settings| {
            let mut all = steps(&b, chat, settings);
            assert_eq!(all.len(), 1, "{all:?}");
            all.remove(0)
        };
        let nine = channel(9);
        let Ask::Approval(r) = one(nine, ChatSettings { approval: Some(true), ..nothing() }) else { panic!() };
        assert!(r.enabled && !r.apply_to_invites);
        let Ask::Timer(r) = one(GROUP, ChatSettings { disappearing: Some(86_400), ..nothing() }) else { panic!() };
        assert_eq!((r.period, r.peer), (86_400, b.shared.input(GROUP).unwrap()));
        let never = one(ANA, ChatSettings { disappearing: Some(0), ..nothing() });
        assert!(matches!(never, Ask::Timer(r) if r.period == 0));
        // What is a yes here is a no there.
        let Ask::OldHistory(r) = one(nine, ChatSettings { history_for_new: Some(true), ..nothing() }) else { panic!() };
        assert!(!r.enabled);
        assert!(matches!(one(GROUP, ChatSettings { protect: Some(true), ..nothing() }), Ask::Protect(r) if r.enabled));
        let signed = one(channel(NEWS), ChatSettings { signatures: Some(true), ..nothing() });
        let Ask::Signatures(r) = signed else { panic!() };
        assert!(r.signatures_enabled && !r.profiles_enabled);
        assert!(matches!(one(nine, ChatSettings { topics: Some(true), ..nothing() }), Ask::Topics(r) if r.enabled));
        let public = |name: &str| ChatSettings { public_name: Some(name.into()), ..nothing() };
        assert!(matches!(one(nine, public(" @trips ")), Ask::PublicName(r) if r.username == "trips"));
        assert!(matches!(one(nine, public("")), Ask::PublicName(r) if r.username.is_empty()));
        let allowed = |names: &[&str]| match one(nine, ChatSettings { reactions: Some(strings(names)), ..nothing() }) {
            Ask::Reactions(r) => r.available_reactions,
            other => panic!("{other:?}"),
        };
        assert_eq!(allowed(&[]), tl::enums::ChatReactions::None);
        assert_eq!(allowed(&["*"]), tl::types::ChatReactionsAll { allow_custom: true }.into());
        let tl::enums::ChatReactions::Some(some) = allowed(&["👍", "emoji:77"]) else { panic!() };
        assert_eq!(some.reactions[1], tl::types::ReactionCustomEmoji { document_id: 77 }.into());
        assert!(matches!(&some.reactions[0], tl::enums::Reaction::Emoji(e) if e.emoticon == "👍"));
        // Several go one after the other.
        let two = ChatSettings { slow_mode: Some(30), add_members: Some(Who::Admins), ..nothing() };
        assert!(matches!(steps(&b, nine, two).as_slice(), [Ask::Defaults(_), Ask::SlowMode(_)]));
        // What a kind of chat does not have, or nobody writes from here.
        for (chat, settings) in [
            (ANA, ChatSettings { send: Some(Who::Admins), ..nothing() }),
            (channel(NEWS), ChatSettings { topics: Some(true), ..nothing() }),
            (nine, ChatSettings { signatures: Some(true), ..nothing() }),
        ] {
            assert_eq!(refusal(settings_steps(&b.shared, chat, &settings)), words::NOT_FOR_THIS_CHAT);
        }
        assert!(steps(&b, nine, nothing()).is_empty());
    }

    #[test]
    fn slow_mode_rounds_to_an_allowed_value() {
        let rounded = [0, 3, 12, 45, 200, 700, 3600, 90_000].map(slow_mode);
        assert_eq!(rounded, [0, 5, 10, 30, 300, 900, 3600, 3600]);
    }

    #[test]
    fn default_rights_keep_the_untouched_bits() {
        let of = |now, settings| defaults(now, &settings);
        let now = ban::TOPICS | ban::OWN_TAG | ban::PIN;
        let closed = of(now, ChatSettings { add_members: Some(Who::Admins), ..ChatSettings::default() });
        assert_eq!(closed, now | ban::INVITE);
        let silent = of(now, ChatSettings { send: Some(Who::Admins), ..ChatSettings::default() });
        assert!(forbids(Some(silent), ban::PLAIN) && forbids(Some(silent), ban::PHOTOS) && silent & now == now);
        assert_eq!(of(silent, ChatSettings { send: Some(Who::Everyone), ..ChatSettings::default() }), now);
        // The way it is already changes nothing.
        assert_eq!(of(now, ChatSettings { send: Some(Who::Everyone), ..ChatSettings::default() }), now);
        let rights = strings(&[name::SEND_TEXT, name::PIN]);
        let few = of(now, ChatSettings { member_rights: Some(rights), ..ChatSettings::default() });
        assert_eq!(members::left(few), [name::SEND_TEXT, name::PIN]);
        assert_eq!(few & (ban::TOPICS | ban::OWN_TAG), ban::TOPICS | ban::OWN_TAG);
    }

    #[tokio::test]
    async fn a_basic_group_is_migrated_first_only_by_its_creator() {
        let b = admins("admin-grow");
        let approval = ChatSettings { approval: Some(true), ..ChatSettings::default() };
        let of = |settings: &ChatSettings| must_grow(&b.shared.peer(GROUP).unwrap(), settings);
        assert_eq!(refusal(of(&approval)), words::ONLY_THE_OWNER);
        b.shared.learn(&[], &[tl::types::Chat { creator: true, ..group(20, "Trip") }.into()]);
        assert!(of(&approval).unwrap());
        // What a basic group is or has already is no reason for it.
        for settings in [
            ChatSettings { approval: Some(false), slow_mode: Some(0), ..ChatSettings::default() },
            ChatSettings { public_name: Some(String::new()), topics: Some(false), ..ChatSettings::default() },
            ChatSettings { add_members: Some(Who::Admins), ..ChatSettings::default() },
        ] {
            assert!(!of(&settings).unwrap(), "{settings:?}");
        }
        let settings = ChatSettings { approval: Some(false), slow_mode: Some(0), ..ChatSettings::default() };
        assert!(steps(&b, GROUP, settings).is_empty());
        assert!(!must_grow(&b.shared.peer(channel(9)).unwrap(), &approval).unwrap());
    }

    #[tokio::test]
    async fn protection_of_a_direct_chat_needs_premium() {
        let b = admins("admin-protect");
        let settings = ChatSettings { protect: Some(true), ..ChatSettings::default() };
        assert_eq!(refusal(settings_steps(&b.shared, ANA, &settings)), words::ONLY_WITH_PREMIUM);
        let me = tl::types::User { is_self: true, premium: true, ..user(ME, "Me") };
        b.shared.signed_in_as(&me.into()).unwrap();
        let steps = steps(&b, ANA, settings);
        assert!(matches!(steps.as_slice(), [Ask::Protect(r)] if r.enabled && r.request_msg_id.is_none()));
    }

    #[tokio::test]
    async fn a_new_public_name_is_known_at_once() {
        let b = admins("admin-name");
        let name = || b.shared.peer(channel(9)).unwrap().username;
        named(&b.shared, channel(9), "@Trips");
        assert_eq!(name().as_deref(), Some("Trips"));
        named(&b.shared, channel(9), "");
        assert_eq!(name(), None);
    }

    // People who asked to join

    #[tokio::test]
    async fn approve_one() {
        let b = admins("admin-approve");
        let Ask::Request(request) = answer_request(&b.shared, channel(9), 6, true).unwrap() else { panic!() };
        assert_eq!((request.approved, request.user_id), (true, bob()));
        assert_eq!(request.peer, b.shared.input(channel(9)).unwrap());
    }

    #[tokio::test]
    async fn decline_all() {
        let b = admins("admin-decline");
        let Ask::AllRequests(request) = answer_all(&b.shared, GROUP, false).unwrap() else { panic!() };
        assert_eq!((request.approved, request.link), (false, None));
        assert_eq!(request.peer, b.shared.input(GROUP).unwrap());
    }

    // The door

    #[tokio::test]
    async fn the_page_is_told_whatever_became_of_a_change() {
        let b = admins("admin-told");
        b.shared.update_chat(channel(9), |_| {});
        info::keep(&b.shared, channel(9), &Full::Channel(crate::tests::channel_full(9).into())).unwrap();
        b.host.pages_told();
        // Nobody knows whether this one arrived.
        let text = "Where to".to_string();
        act(&b.shared, &dead_link(), channel(9), &AdminAction::Describe { text }).await.unwrap_err();
        assert_eq!(b.host.pages_told(), [channel(9).to_string()]);
        assert!(info::kept(&b.shared, channel(9)).unwrap().1);
        act(&b.shared, &dead_link(), channel(9), &AdminAction::Log).await.unwrap_err();
        // An action of another network's is none of this one.
        for action in [AdminAction::Reports, AdminAction::Names { names: Vec::new() }] {
            let done = act(&b.shared, &dead_link(), channel(9), &action).await;
            assert_eq!(refusal(done), words::NOT_FOR_THIS_CHAT);
        }
        assert!(b.host.pages_told().is_empty());
    }
}
