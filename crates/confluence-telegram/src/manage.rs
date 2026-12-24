//! What is done to a whole chat: pinned, archived, marked, cleared, left,
//! deleted, blocked and reported.
//!
//! Each of these asks the server, and shows here what follows once that has
//! agreed. The kinds of chat differ in what the same wish takes: `delete_steps`
//! has the list.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use confluence_core::backend::Refused;
use confluence_core::model::{Membership, ReportStep};
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::functions::{channels, contacts, folders, messages};

use crate::background::Errand;
use crate::caps::SERVICE_CHAT;
use crate::info::{self, Full};
use crate::link::Link;
use crate::peers::{Kind, Peer, flag};
use crate::shared::{Shared, check, lock, message_id};
use crate::{dialogs, errors, origin, updates, words};

/// The archive, as the server numbers it. The other chats are in 0.
pub const ARCHIVE: i32 = 1;

/// The server says yes or no to some requests, and no reason with a no.
pub fn agreed(yes: bool) -> Result<()> {
    ensure!(yes, Refused(words::NOT_ACCEPTED.into()));
    Ok(())
}

/// Whether the server says no to something, rather than nothing at all.
pub fn is_refusal(e: &InvocationError) -> bool {
    matches!(e, InvocationError::Rpc(r) if matches!(r.code, 400 | 403))
}

/// Asks for something the server does piece by piece, until nothing is left.
pub async fn in_pieces<F>(ask: impl Fn() -> F) -> Result<(), InvocationError>
where
    F: Future<Output = Result<tl::enums::messages::AffectedHistory, InvocationError>>,
{
    loop {
        let tl::enums::messages::AffectedHistory::History(done) = ask().await?;
        if done.offset == 0 {
            return Ok(());
        }
    }
}

fn dialog_peer(shared: &Shared, chat: i64) -> Result<tl::enums::InputDialogPeer> {
    Ok(tl::types::InputDialogPeer { peer: shared.input(chat)? }.into())
}

// Pinned, archived, marked

fn pin_request(shared: &Shared, chat: i64, pinned: bool) -> Result<messages::ToggleDialogPin> {
    Ok(messages::ToggleDialogPin { pinned, peer: dialog_peer(shared, chat)? })
}

pub async fn pin(shared: &Shared, link: &Link, chat: i64, pinned: bool) -> Result<()> {
    agreed(link.call(&pin_request(shared, chat, pinned)?).await.map_err(errors::refused)?)?;
    dialogs::pinned(shared, chat, shared.store.listed(chat)?.folder, pinned);
    Ok(())
}

fn archive_request(shared: &Shared, chat: i64, archived: bool) -> Result<folders::EditPeerFolders> {
    // These two have their place in the list.
    ensure!(chat != shared.me() && chat != SERVICE_CHAT, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let folder_id = if archived { ARCHIVE } else { 0 };
    Ok(folders::EditPeerFolders {
        folder_peers: vec![tl::types::InputFolderPeer { peer: shared.input(chat)?, folder_id }.into()],
    })
}

pub async fn archive(shared: &Arc<Shared>, link: &Link, chat: i64, archived: bool) -> Result<()> {
    let answer = link.call(&archive_request(shared, chat, archived)?).await.map_err(errors::refused)?;
    if !updates::apply(shared, &answer, |u| matches!(u, tl::enums::Update::FolderPeers(_))) {
        dialogs::moved(shared, chat, if archived { ARCHIVE } else { 0 });
    }
    Ok(())
}

/// Sets or takes back the mark a user sets by hand.
pub fn mark_request(shared: &Shared, chat: i64, unread: bool) -> Result<messages::MarkDialogUnread> {
    Ok(messages::MarkDialogUnread { unread, parent_peer: None, peer: dialog_peer(shared, chat)? })
}

pub async fn mark(shared: &Shared, link: &Link, chat: i64, unread: bool) -> Result<()> {
    agreed(link.call(&mark_request(shared, chat, unread)?).await.map_err(errors::refused)?)?;
    updates::mark_unread(shared, chat, unread);
    Ok(())
}

// Clearing, leaving and deleting

/// One thing to ask for on the way there.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// Deletes what was said, and the chat from the list unless told not to.
    History(messages::DeleteHistory),
    /// Same, in a supergroup or channel, where the list keeps the chat.
    ChannelHistory(channels::DeleteHistory),
    LeaveGroup(messages::DeleteChatUser),
    LeaveChannel(channels::LeaveChannel),
    DeleteGroup(messages::DeleteChat),
    DeleteChannel(channels::DeleteChannel),
}

fn history(peer: tl::enums::InputPeer, just_clear: bool, revoke: bool) -> Step {
    Step::History(messages::DeleteHistory { just_clear, revoke, peer, max_id: 0, min_date: None, max_date: None })
}

fn channel_of(shared: &Shared, chat: i64) -> Result<tl::enums::InputChannel> {
    shared.input_channel(chat)?.context(words::CHAT_UNKNOWN)
}

fn known(shared: &Shared, chat: i64) -> Result<Peer> {
    shared.peer(chat).context(words::CHAT_UNKNOWN)
}

/// Whoever is out of a chat already need not leave it.
fn unless_out(done: Result<(), InvocationError>) -> Result<(), InvocationError> {
    match done {
        Err(e) if e.is("USER_NOT_PARTICIPANT") || e.is("CHANNEL_PRIVATE") => Ok(()),
        done => done,
    }
}

async fn carry_out(shared: &Shared, link: &Link, step: &Step) -> Result<()> {
    let learn = |answer: Result<tl::enums::Updates, _>| answer.map(|answer| shared.learn_from(&answer));
    let done = match step {
        Step::History(r) => in_pieces(|| link.call(r)).await,
        Step::ChannelHistory(r) => learn(link.call(r).await),
        Step::LeaveGroup(r) => unless_out(learn(link.call(r).await)),
        Step::LeaveChannel(r) => unless_out(learn(link.call(r).await)),
        Step::DeleteChannel(r) => learn(link.call(r).await),
        Step::DeleteGroup(r) => match link.call(r).await {
            // Whoever has left the group has to be in it to delete it.
            Err(e) if e.is("PEER_ID_INVALID") => {
                link.call(&back_into(r.chat_id)).await.map_err(errors::refused)?;
                return agreed(link.call(r).await.map_err(errors::refused)?);
            }
            Ok(yes) => return agreed(yes),
            Err(e) => Err(e),
        },
    };
    done.map_err(errors::refused)
}

fn back_into(chat_id: i64) -> messages::AddChatUser {
    messages::AddChatUser { chat_id, user_id: tl::enums::InputUser::UserSelf, fwd_limit: 0 }
}

/// The last message there is to clear. What comes in meanwhile is not cleared
/// with the rest.
fn last_known(shared: &Shared, chat: i64) -> Result<i32> {
    Ok(shared.store.newest(chat)?.unwrap_or(0).max(shared.store.chat(chat)?.counted))
}

/// What it takes to clear a chat, without the group it was before.
fn clear_step(shared: &Shared, chat: i64, for_everyone: bool, last: i32) -> Result<Step> {
    let Some(channel) = shared.input_channel(chat)? else {
        return Ok(history(shared.input(chat)?, true, for_everyone));
    };
    Ok(Step::ChannelHistory(channels::DeleteHistory { for_everyone, channel, max_id: last }))
}

/// Deletes what was said in a chat, which stays in the list.
pub async fn clear(shared: &Shared, link: &Link, chat: i64, for_everyone: bool) -> Result<()> {
    let last = last_known(shared, chat)?;
    carry_out(shared, link, &clear_step(shared, chat, for_everyone, last)?).await?;
    // The server still counts the group it was before as another chat.
    if let Some((group, _)) = origin::before(shared, chat)?
        && let Step::History(request) = history(group, true, for_everyone)
    {
        match in_pieces(|| link.call(&request)).await {
            // Whoever joined later never was in it.
            Err(e) if is_refusal(&e) => log::info!("[telegram] clearing a group from before it grew: {e}"),
            done => done.map_err(errors::refused)?,
        }
    }
    cleared(shared, chat, last);
    Ok(())
}

/// Nothing that was said in the chat up to this message is there any more. What
/// the daemon has of it is the daemon's to delete.
fn cleared(shared: &Shared, chat: i64, last: i32) {
    let _guard = lock(&shared.messages);
    let unread = check("clearing a chat", shared.store.clear_chat(chat, last));
    shared.update_known_chat(chat, |c| c.unread = unread);
    if check("reading a chat", shared.store.newest(chat)).is_some() {
        // Something came in meanwhile. Whether the server cleared it with the
        // rest, and whether it calls the user, only the server knows.
        shared.errand(Errand::Refresh(chat));
    }
}

fn leave_step(shared: &Shared, chat: i64, kind: Kind) -> Result<Step> {
    Ok(match kind {
        Kind::Group => Step::LeaveGroup(messages::DeleteChatUser {
            revoke_history: false,
            chat_id: -chat,
            user_id: tl::enums::InputUser::UserSelf,
        }),
        _ => Step::LeaveChannel(channels::LeaveChannel { channel: channel_of(shared, chat)? }),
    })
}

/// What it takes to delete a chat, for this account or for everybody in it.
fn delete_steps(shared: &Shared, chat: i64, for_everyone: bool) -> Result<Vec<Step>> {
    let peer = known(shared, chat)?;
    let all = |revoke| anyhow::Ok(history(shared.input(chat)?, false, revoke));
    let only = |may: bool| {
        ensure!(may, Refused(words::ONLY_ADMINS_DO.into()));
        Ok(())
    };
    Ok(match (peer.kind, for_everyone) {
        (Kind::User, revoke) => vec![all(revoke)?],
        (Kind::Group, true) => {
            only(peer.is(flag::CREATOR))?;
            vec![Step::DeleteGroup(messages::DeleteChat { chat_id: -chat })]
        }
        (Kind::Group, false) if peer.is_out() => vec![all(false)?],
        // Leaving alone would let it stay in the list.
        (Kind::Group, false) => vec![leave_step(shared, chat, peer.kind)?, all(false)?],
        (kind, false) => vec![leave_step(shared, chat, kind)?],
        (_, true) => {
            let full = info::kept(shared, chat).map(|(full, _)| full);
            only(matches!(full, Some(Full::Channel(c)) if c.can_delete_channel))?;
            vec![Step::DeleteChannel(channels::DeleteChannel { channel: channel_of(shared, chat)? })]
        }
    })
}

/// Takes a chat off the account, or away from everybody.
pub async fn delete(shared: &Shared, link: &Link, chat: i64, for_everyone: bool) -> Result<()> {
    for step in delete_steps(shared, chat, for_everyone)? {
        carry_out(shared, link, &step).await?;
    }
    shared.forget(chat);
    Ok(())
}

/// What it takes to leave a chat that is to stay in the list, if it can.
fn may_leave(shared: &Shared, chat: i64) -> Result<Step> {
    let peer = known(shared, chat)?;
    ensure!(peer.kind != Kind::User, Refused(words::NOT_FOR_THIS_CHAT.into()));
    let shown = shared.host.get_chat(&shared.account, &chat.to_string());
    let asked = shown.is_some_and(|c| c.membership == Membership::Requested);
    ensure!(!asked, Refused(words::REQUEST_STAYS.into()));
    leave_step(shared, chat, peer.kind)
}

/// Leaves a group or channel; with `delete` also takes it off the list.
pub async fn leave(shared: &Shared, link: &Link, chat: i64, delete: bool) -> Result<()> {
    if delete && known(shared, chat)?.kind != Kind::User {
        return self::delete(shared, link, chat, false).await;
    }
    carry_out(shared, link, &may_leave(shared, chat)?).await?;
    left(shared, chat);
    Ok(())
}

/// The account has left. The server keeps a basic group in the list, to be
/// read, and nothing else.
fn left(shared: &Shared, chat: i64) {
    match shared.peer(chat) {
        Some(peer) if peer.kind == Kind::Group => {
            if !peer.is_out() {
                shared.learn_peer(&Peer { flags: peer.flags | flag::LEFT, ..peer });
            }
        }
        _ => shared.forget(chat),
    }
}

/// Somebody took the account out of a basic group. If it left by itself, the
/// server has said so before this.
pub fn put_out(shared: &Shared, chat: i64) {
    if let Some(peer) = shared.peer(chat).filter(|p| !p.is_out()) {
        shared.learn_peer(&Peer { flags: (peer.flags & !flag::CREATOR) | flag::FORBIDDEN, admin: None, ..peer });
    }
}

// Blocking and reporting

pub async fn block(shared: &Arc<Shared>, link: &Link, user: i64, blocked: bool) -> Result<()> {
    ensure!(user > 0 && user != shared.me(), Refused(words::NOT_FOR_THIS_CHAT.into()));
    let id = shared.input(user)?;
    let done = if blocked {
        link.call(&contacts::Block { my_stories_from: false, id }).await
    } else {
        link.call(&contacts::Unblock { my_stories_from: false, id }).await
    };
    agreed(done.map_err(errors::refused)?)?;
    // What is known of the person says something else.
    info::changed(shared, user);
    set_blocked(shared, user, blocked);
    Ok(())
}

/// Shows whether somebody is kept from writing to this account.
pub fn set_blocked(shared: &Shared, user: i64, blocked: bool) {
    shared.update_known_chat(user, |c| c.blocked = blocked);
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    digits.len().is_multiple_of(2).then(|| digits.chunks(2).map(byte).collect())?
}

fn report_request(
    shared: &Shared,
    chat: i64,
    ids: &[String],
    option: Option<&str>,
    text: Option<&str>,
) -> Result<messages::Report> {
    Ok(messages::Report {
        peer: shared.input(chat)?,
        id: ids.iter().map(|id| message_id(id)).collect::<Result<_>>()?,
        option: from_hex(option.unwrap_or_default()).context(Refused(words::NOT_ACCEPTED.into()))?,
        message: text.unwrap_or_default().to_string(),
    })
}

/// What the server wants to know next. Its options are bytes that go back as
/// they came.
fn next_step(answer: tl::enums::ReportResult) -> ReportStep {
    use tl::enums::ReportResult as R;
    match answer {
        R::ChooseOption(r) => ReportStep {
            title: Some(r.title),
            options: r
                .options
                .into_iter()
                .map(|tl::enums::MessageReportOption::Option(o)| (to_hex(&o.option), o.text))
                .collect(),
            ..ReportStep::default()
        },
        R::AddComment(r) => ReportStep {
            ask_text: true,
            // One without a name: there is nothing to choose.
            options: vec![(to_hex(&r.option), String::new())],
            ..ReportStep::default()
        },
        R::Reported => ReportStep { done: true, ..ReportStep::default() },
    }
}

/// Same, from an answer that may be a refusal.
fn report_step(answer: Result<tl::enums::ReportResult, InvocationError>, whole: bool) -> Result<ReportStep> {
    match answer {
        Ok(answer) => Ok(next_step(answer)),
        // About the chat alone it takes no report.
        Err(e) if whole && e.is("MESSAGE_ID_REQUIRED") => {
            Ok(ReportStep { ask_messages: true, ..ReportStep::default() })
        }
        Err(e) => Err(errors::refused(e)),
    }
}

/// Goes one step further in reporting a chat, or messages in it.
pub async fn report(
    shared: &Shared,
    link: &Link,
    chat: i64,
    ids: &[String],
    option: Option<&str>,
    text: Option<&str>,
) -> Result<ReportStep> {
    let request = report_request(shared, chat, ids, option, text)?;
    report_step(link.call(&request).await, ids.is_empty())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use confluence_core::backend::Host;
    use confluence_core::model::Chat;

    use super::*;
    use crate::link::tests::rpc;
    use crate::peers::{self, channel};
    use crate::store::Entry;
    use crate::tests::{ANA, Bench, GROUP, ME, bench, channel_full, group, supergroup};
    use crate::updates::handle;

    /// A bench where these chats are known, a basic group among them.
    fn list(name: &str) -> Bench {
        let b = bench(name);
        b.shared.learn(&[], &[group(20, "Home").into()]);
        for chat in [ANA, GROUP, channel(9)] {
            b.shared.update_chat(chat, |_| {});
        }
        b
    }

    fn shown(b: &Bench, chat: i64) -> Option<Chat> {
        b.host.get_chat("", &chat.to_string())
    }

    fn reason(chat: &Chat) -> Option<&str> {
        chat.closed.as_ref().map(|c| c.reason.as_str())
    }

    fn refusal<T>(result: Result<T>) -> String {
        result.err().and_then(|e| e.downcast_ref::<Refused>().map(|r| r.0.clone())).expect("nothing was refused")
    }

    fn trip() -> tl::enums::InputChannel {
        tl::types::InputChannel { channel_id: 9, access_hash: 90 }.into()
    }

    fn leaving_home() -> Step {
        let user_id = tl::enums::InputUser::UserSelf;
        Step::LeaveGroup(messages::DeleteChatUser { revoke_history: false, chat_id: 20, user_id })
    }

    fn home() -> tl::enums::InputPeer {
        tl::types::InputPeerChat { chat_id: 20 }.into()
    }

    // Archived and marked

    fn folder_peers(chat: i64, folder_id: i32) -> tl::enums::Update {
        let peer = tl::types::FolderPeer { peer: peers::testing::peer(chat), folder_id }.into();
        tl::types::UpdateFolderPeers { folder_peers: vec![peer], pts: 0, pts_count: 0 }.into()
    }

    #[tokio::test]
    async fn folder_update_archives_and_unpins() {
        let b = list("archive");
        dialogs::pinned(&b.shared, GROUP, 0, true);
        dialogs::pinned(&b.shared, ANA, 0, true);
        let request = archive_request(&b.shared, ANA, true).unwrap();
        let tl::enums::InputFolderPeer::Peer(asked) = &request.folder_peers[0];
        assert_eq!((asked.folder_id, &asked.peer), (1, &b.shared.input(ANA).unwrap()));
        handle(&b.shared, &folder_peers(ANA, 1));
        let ana = shown(&b, ANA).unwrap();
        assert_eq!((ana.archived, ana.pinned, ana.pin_order), (true, false, None));
        // The others close up.
        assert_eq!(shown(&b, GROUP).unwrap().pin_order, Some(0));
        // The same again changes nothing, a pin in the archive included.
        dialogs::pinned(&b.shared, ANA, 1, true);
        handle(&b.shared, &folder_peers(ANA, 1));
        assert_eq!(shown(&b, ANA).unwrap().pin_order, Some(0));
        for chat in [ME, SERVICE_CHAT] {
            assert_eq!(refusal(archive_request(&b.shared, chat, true)), words::NOT_FOR_THIS_CHAT);
        }
    }

    #[tokio::test]
    async fn folder_update_from_another_device_unarchives() {
        let b = list("unarchive");
        handle(&b.shared, &folder_peers(ANA, 1));
        assert!(shown(&b, ANA).unwrap().archived);
        handle(&b.shared, &folder_peers(ANA, 0));
        assert!(!shown(&b, ANA).unwrap().archived);
        assert_eq!(b.shared.store.listed(ANA).unwrap().folder, 0);
    }

    // Clearing

    #[tokio::test]
    async fn clear_request_for_a_person() {
        let b = list("clear-person");
        for revoke in [false, true] {
            let Step::History(r) = clear_step(&b.shared, ANA, revoke, 7).unwrap() else { panic!("another request") };
            assert_eq!((r.just_clear, r.revoke, r.max_id, r.peer), (true, revoke, 0, b.shared.input(ANA).unwrap()));
        }
        assert_eq!(clear_step(&b.shared, GROUP, false, 7).unwrap(), history(home(), true, false));
    }

    #[tokio::test]
    async fn clear_request_for_a_supergroup() {
        let b = list("clear-supergroup");
        let chat = channel(9);
        b.shared.store.add(&[Entry { chat, id: 7, ..Entry::default() }]).unwrap();
        let request =
            |max_id| Step::ChannelHistory(channels::DeleteHistory { for_everyone: true, channel: trip(), max_id });
        let step = || clear_step(&b.shared, chat, true, last_known(&b.shared, chat).unwrap()).unwrap();
        assert_eq!(step(), request(7));
        // The list may know of a newer one than those that are here.
        b.shared.store.set_counted(chat, 12).unwrap();
        assert_eq!(step(), request(12));
        b.shared.store.open_gap(chat, 7).unwrap();
        b.shared.update_chat(chat, |c| c.unread = 5);
        cleared(&b.shared, chat, 12);
        assert_eq!((b.shared.store.newest(chat).unwrap(), shown(&b, chat).unwrap().unread), (None, 0));
        assert!(b.shared.store.gaps().unwrap().is_empty());
    }

    #[tokio::test]
    async fn what_comes_in_while_a_chat_is_cleared_stays() {
        let mut b = list("clear-meanwhile");
        let refreshed = |b: &mut Bench, chat| {
            std::iter::from_fn(|| b.errands.try_recv().ok()).filter(|e| *e == Errand::Refresh(chat)).count()
        };
        for chat in [ANA, channel(9)] {
            let of = |id, out| Entry { chat, id, out, ..Entry::default() };
            b.shared.store.add(&[of(6, false), of(7, false)]).unwrap();
            b.shared.update_chat(chat, |c| c.unread = 2);
            let last = last_known(&b.shared, chat).unwrap();
            // One from outside and one from another device of the account.
            b.shared.store.add(&[of(8, false), of(9, true)]).unwrap();
            b.shared.update_chat(chat, |c| c.unread = 3);
            cleared(&b.shared, chat, last);
            let left = (b.shared.store.oldest(chat).unwrap(), b.shared.store.newest(chat).unwrap());
            assert_eq!((left, shown(&b, chat).unwrap().unread), ((Some(8), Some(9)), 1));
            // What it is comes from the server, and is asked where there is any.
            assert_eq!(refreshed(&mut b, chat), 1);
            cleared(&b.shared, chat, 9);
            assert_eq!((b.shared.store.newest(chat).unwrap(), shown(&b, chat).unwrap().unread), (None, 0));
            assert_eq!(refreshed(&mut b, chat), 0);
        }
    }

    #[tokio::test]
    async fn the_loop_ends_at_offset_zero() {
        let answers = RefCell::new(vec![0, 0, 100]);
        let ask = || async {
            let offset = answers.borrow_mut().pop().unwrap();
            Ok(tl::types::messages::AffectedHistory { pts: 1, pts_count: 1, offset }.into())
        };
        in_pieces(ask).await.unwrap();
        // The first answer was not the last one, the second was.
        assert_eq!(*answers.borrow(), [0]);
        let refused = in_pieces(|| async { Err(rpc(400, "CHAT_ADMIN_REQUIRED")) }).await.unwrap_err();
        assert_eq!(refusal::<()>(Err(errors::refused(refused))), words::ONLY_ADMINS_DO);
    }

    #[tokio::test]
    async fn what_was_cleared_elsewhere_goes_away_here() {
        let b = list("cleared-elsewhere");
        let chat = channel(9);
        for id in [3, 4, 5] {
            b.shared.store.add(&[Entry { chat, id, ..Entry::default() }]).unwrap();
        }
        handle(&b.shared, &tl::types::UpdateChannelAvailableMessages { channel_id: 9, available_min_id: 4 }.into());
        assert_eq!((b.shared.store.oldest(chat).unwrap(), b.shared.store.newest(chat).unwrap()), (Some(5), Some(5)));
    }

    // Deleting

    #[tokio::test]
    async fn deleting_a_person_takes_the_history() {
        let b = list("delete-person");
        for chat in [ANA, ME] {
            let peer = b.shared.input(chat).unwrap();
            assert_eq!(delete_steps(&b.shared, chat, false).unwrap(), [history(peer, false, false)]);
        }
    }

    #[tokio::test]
    async fn deleting_a_person_for_everyone_revokes_it() {
        let b = list("delete-person-all");
        let peer = b.shared.input(ANA).unwrap();
        assert_eq!(delete_steps(&b.shared, ANA, true).unwrap(), [history(peer, false, true)]);
    }

    #[tokio::test]
    async fn deleting_a_group_leaves_it_first() {
        let b = list("delete-group");
        assert_eq!(delete_steps(&b.shared, GROUP, false).unwrap(), [leaving_home(), history(home(), false, false)]);
    }

    #[tokio::test]
    async fn deleting_a_group_that_was_left_takes_the_history_only() {
        for out in [flag::LEFT, flag::FORBIDDEN, flag::DEACTIVATED] {
            let b = list(&format!("delete-left-{out}"));
            let peer = b.shared.peer(GROUP).unwrap();
            b.shared.learn_peer(&Peer { flags: out, ..peer });
            assert_eq!(delete_steps(&b.shared, GROUP, false).unwrap(), [history(home(), false, false)]);
        }
    }

    #[tokio::test]
    async fn only_its_creator_deletes_a_group_for_everyone() {
        let b = list("delete-group-all");
        assert_eq!(refusal(delete_steps(&b.shared, GROUP, true)), words::ONLY_ADMINS_DO);
        b.shared.learn(&[], &[tl::types::Chat { creator: true, ..group(20, "Home") }.into()]);
        let all = Step::DeleteGroup(messages::DeleteChat { chat_id: 20 });
        assert_eq!(delete_steps(&b.shared, GROUP, true).unwrap(), [all]);
        // On the way back in after leaving it.
        let back = back_into(20);
        assert_eq!((back.chat_id, back.user_id, back.fwd_limit), (20, tl::enums::InputUser::UserSelf, 0));
    }

    #[tokio::test]
    async fn deleting_a_channel_leaves_it() {
        let b = list("delete-channel");
        let leave = Step::LeaveChannel(channels::LeaveChannel { channel: trip() });
        assert_eq!(delete_steps(&b.shared, channel(9), false).unwrap(), [leave]);
    }

    #[tokio::test]
    async fn a_channel_is_deleted_for_everyone_where_that_is_allowed() {
        let b = list("delete-channel-all");
        let chat = channel(9);
        assert_eq!(refusal(delete_steps(&b.shared, chat, true)), words::ONLY_ADMINS_DO);
        let full = tl::types::ChannelFull { can_delete_channel: true, ..channel_full(9) };
        info::keep(&b.shared, chat, &Full::Channel(Box::new(full))).unwrap();
        let all = Step::DeleteChannel(channels::DeleteChannel { channel: trip() });
        assert_eq!(delete_steps(&b.shared, chat, true).unwrap(), [all]);
    }

    #[test]
    fn already_gone_counts_as_done() {
        for name in ["USER_NOT_PARTICIPANT", "CHANNEL_PRIVATE"] {
            assert!(unless_out(Err(rpc(400, name))).is_ok(), "{name}");
        }
        assert!(unless_out(Err(rpc(400, "CHAT_ADMIN_REQUIRED"))).is_err() && unless_out(Ok(())).is_ok());
    }

    // Leaving

    #[tokio::test]
    async fn leaving_a_basic_group_keeps_it_as_left() {
        let b = list("leave-group");
        assert_eq!(may_leave(&b.shared, GROUP).unwrap(), leaving_home());
        left(&b.shared, GROUP);
        let home = shown(&b, GROUP).unwrap();
        assert_eq!((home.membership, reason(&home)), (Membership::Left, Some("not_member")));
        // Once it is deleted as well, late news of it do not bring it back.
        b.shared.forget(GROUP);
        updates::receive(&b.shared, &crate::tests::in_group(4, 20, "bye").into(), true);
        assert_eq!(shown(&b, GROUP), None);
        assert_eq!(refusal(may_leave(&b.shared, ANA)), words::NOT_FOR_THIS_CHAT);
    }

    #[tokio::test]
    async fn leaving_a_channel_removes_it() {
        let b = list("leave-channel");
        let leave = Step::LeaveChannel(channels::LeaveChannel { channel: trip() });
        assert_eq!(may_leave(&b.shared, channel(9)).unwrap(), leave);
        left(&b.shared, channel(9));
        assert_eq!(shown(&b, channel(9)), None);
    }

    #[tokio::test]
    async fn a_request_to_join_stays() {
        let b = list("leave-request");
        let chat = channel(9);
        b.host.upsert_chat(Chat { membership: Membership::Requested, ..shown(&b, chat).unwrap() });
        assert_eq!(refusal(may_leave(&b.shared, chat)), words::REQUEST_STAYS);
        assert!(shown(&b, chat).is_some());
    }

    #[tokio::test]
    async fn being_removed_closes_the_composer() {
        let b = list("removed");
        let of = |chat| {
            let chat = shown(&b, chat).unwrap();
            (chat.membership, chat.closed.map(|c| c.reason))
        };
        let removed = (Membership::Removed, Some("not_member".to_string()));
        let gone = |user_id| tl::types::UpdateChatParticipantDelete { chat_id: 20, user_id, version: 2 }.into();
        handle(&b.shared, &gone(ANA));
        assert_eq!(of(GROUP), (Membership::Member, None));
        handle(&b.shared, &gone(ME));
        assert_eq!(of(GROUP), removed);

        // Who is in it may be hidden from somebody who still is.
        b.shared.learn(&[], &[group(20, "Home").into()]);
        let hidden = |mine: bool| {
            let me = tl::types::ChatParticipant { user_id: ME, inviter_id: ANA, date: 0, rank: None };
            let self_participant = mine.then(|| me.into());
            let participants = tl::types::ChatParticipantsForbidden { chat_id: 20, self_participant }.into();
            tl::types::UpdateChatParticipants { participants }.into()
        };
        handle(&b.shared, &hidden(true));
        assert_eq!(of(GROUP), (Membership::Member, None));
        handle(&b.shared, &hidden(false));
        assert_eq!(of(GROUP), removed);

        // Out of a supergroup: the chat stays to say so.
        let shut = tl::types::ChannelForbidden {
            broadcast: false,
            megagroup: true,
            monoforum: false,
            id: 9,
            access_hash: 90,
            title: "Trip".into(),
            until_date: None,
        };
        b.shared.learn(&[], &[shut.into()]);
        handle(&b.shared, &tl::types::UpdateChannel { channel_id: 9 }.into());
        assert_eq!(of(channel(9)), removed);
    }

    #[tokio::test]
    async fn a_channel_left_elsewhere_goes_away() {
        let left = |username: Option<&str>| {
            let username = username.map(str::to_string);
            tl::enums::Chat::from(tl::types::Channel { left: true, username, ..supergroup(9, "Trip") })
        };
        let chat = channel(9);
        let news = |b: &Bench, now| {
            b.shared.learn(&[], &[now]);
            handle(&b.shared, &tl::types::UpdateChannel { channel_id: 9 }.into());
        };
        let b = list("left-elsewhere");
        news(&b, left(None));
        assert_eq!(shown(&b, chat), None);

        // On screen, one that anybody may read stays until that is over.
        let b = list("left-on-screen");
        crate::focus::watch(&b.shared, Some(chat.into()));
        news(&b, left(Some("trip")));
        assert_eq!(shown(&b, chat).unwrap().membership, Membership::Visitor);
        crate::focus::watch(&b.shared, Some(chat.into()));
        assert!(shown(&b, chat).is_some());
        crate::focus::watch(&b.shared, Some(ANA.into()));
        assert_eq!(shown(&b, chat), None);
        crate::focus::stop(&b.shared);
        assert_eq!(b.shared.store.number("left_on_screen").unwrap(), None);
    }

    #[tokio::test]
    async fn a_channel_left_on_screen_goes_away_after_a_restart() {
        let channel_now = |left| {
            tl::enums::Chat::from(tl::types::Channel { left, username: Some("trip".into()), ..supergroup(9, "Trip") })
        };
        let chat = channel(9);
        // Left while it is read, and then the program stops.
        let stopped = |name: &str| {
            let b = list(name);
            crate::focus::watch(&b.shared, Some(chat.into()));
            b.shared.learn(&[], &[channel_now(true)]);
            assert_eq!(shown(&b, chat).unwrap().membership, Membership::Visitor);
            crate::focus::stop(&b.shared);
            *lock(&b.shared.focus) = Default::default();
            b
        };
        let b = stopped("left-restart");
        crate::focus::restore(&b.shared);
        assert_eq!((shown(&b, chat), b.shared.store.number("left_on_screen").unwrap()), (None, None));
        assert!(shown(&b, ANA).is_some());

        // On screen again before that was looked at, it stays for as long.
        let b = stopped("left-restart-read");
        crate::focus::watch(&b.shared, Some(chat.into()));
        crate::focus::restore(&b.shared);
        assert!(shown(&b, chat).is_some());
        crate::focus::watch(&b.shared, None);
        assert_eq!(shown(&b, chat), None);

        // Joined again meanwhile, it is a chat like the others.
        let b = stopped("left-restart-back");
        b.shared.learn(&[], &[channel_now(false)]);
        crate::focus::restore(&b.shared);
        assert!(shown(&b, chat).is_some() && b.shared.store.number("left_on_screen").unwrap().is_none());
    }

    // Blocking and reporting

    #[tokio::test]
    async fn a_block_closes_the_composer_with_unblock() {
        let b = list("block");
        let full = crate::tests::user_full(ANA);
        info::keep(&b.shared, ANA, &Full::User(Box::new(full))).unwrap();
        info::changed(&b.shared, ANA);
        set_blocked(&b.shared, ANA, true);
        let ana = shown(&b, ANA).unwrap();
        let closed = ana.closed.unwrap();
        assert_eq!((ana.blocked, closed.reason.as_str(), closed.remedy.as_deref()), (true, "blocked", Some("unblock")));
        // What was known before does not count any more.
        b.shared.update_chat(ANA, |_| {});
        assert!(shown(&b, ANA).unwrap().blocked);
        set_blocked(&b.shared, ANA, false);
        assert_eq!(shown(&b, ANA).unwrap().closed, None);
    }

    #[tokio::test]
    async fn a_block_from_another_device_arrives() {
        let b = list("block-elsewhere");
        info::keep(&b.shared, ANA, &Full::User(Box::new(crate::tests::user_full(ANA)))).unwrap();
        let news = |blocked| {
            let peer_id = peers::testing::peer(ANA);
            tl::types::UpdatePeerBlocked { blocked, blocked_my_stories_from: false, peer_id }.into()
        };
        handle(&b.shared, &news(true));
        assert!(shown(&b, ANA).unwrap().blocked && info::kept(&b.shared, ANA).unwrap().1);
        handle(&b.shared, &news(false));
        assert!(!shown(&b, ANA).unwrap().blocked);
    }

    #[test]
    fn each_answer_becomes_its_step() {
        let option = |text: &str, option: &[u8]| {
            tl::types::MessageReportOption { text: text.into(), option: option.into() }.into()
        };
        let choose = tl::types::ReportResultChooseOption {
            title: "Why?".into(),
            options: vec![option("Spam", &[1]), option("Other", &[0xab, 0])],
        };
        let step = report_step(Ok(choose.into()), true).unwrap();
        let options = [("01", "Spam"), ("ab00", "Other")].map(|(id, text)| (id.to_string(), text.to_string()));
        let expected = ReportStep { title: Some("Why?".into()), options: options.into(), ..ReportStep::default() };
        assert_eq!(step, expected);

        let comment = tl::types::ReportResultAddComment { optional: false, option: vec![2] };
        let step = report_step(Ok(comment.into()), true).unwrap();
        assert!(step.ask_text && !step.done);
        assert_eq!(step.options, [("02".to_string(), String::new())]);

        let step = report_step(Ok(tl::enums::ReportResult::Reported), false).unwrap();
        assert_eq!(step, ReportStep { done: true, ..ReportStep::default() });

        let wants = || Err(rpc(400, "MESSAGE_ID_REQUIRED"));
        assert_eq!(report_step(wants(), true).unwrap(), ReportStep { ask_messages: true, ..ReportStep::default() });
        assert!(report_step(wants(), false).is_err());
    }

    #[tokio::test]
    async fn options_round_trip_as_hex() {
        let b = list("report");
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(from_hex(&to_hex(&all)), Some(all));
        assert_eq!((from_hex(""), from_hex("abc"), from_hex("zz")), (Some(vec![]), None, None));
        let ids = ["10".to_string(), "12".to_string()];
        let first = report_request(&b.shared, ANA, &[], None, None).unwrap();
        assert!(first.id.is_empty() && first.option.is_empty() && first.message.is_empty());
        let last = report_request(&b.shared, ANA, &ids, Some("ab00"), Some("look")).unwrap();
        assert_eq!((last.id, last.option, last.message.as_str()), (vec![10, 12], vec![0xab, 0], "look"));
        assert!(report_request(&b.shared, ANA, &ids, Some("nope"), None).is_err());
        assert!(report_request(&b.shared, ANA, &["g10".to_string()], None, None).is_err());
    }

    #[tokio::test]
    async fn a_chat_that_grew_is_read_again() {
        let mut b = list("joined");
        b.shared.forget(GROUP);
        while b.errands.try_recv().is_ok() {}
        handle(&b.shared, &tl::types::UpdateChat { chat_id: 20 }.into());
        assert_eq!(b.errands.try_recv().ok(), Some(Errand::Refresh(GROUP)));
        // One that the account is out of stays away.
        put_out(&b.shared, GROUP);
        handle(&b.shared, &tl::types::UpdateChat { chat_id: 20 }.into());
        assert!(b.errands.try_recv().is_err() && shown(&b, GROUP).is_none());
    }
}
