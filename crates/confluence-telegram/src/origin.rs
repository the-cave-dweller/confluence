//! A group that became a supergroup is one chat.
//!
//! To Telegram they are two: the supergroup starts empty and numbers its
//! messages from 1 again, and the group stays behind with its own. Here the
//! messages of the group go in front of those of the supergroup, under names
//! that say where they come from (`g12`). That happens once, in the side store
//! first and then in the daemon, and only when the daemon can do its part.
//! Until then both stay what they are, and only which became which is noted.

use anyhow::Result;
use confluence_core::model::{Content, ServiceLine};
use grammers_tl_types as tl;

use crate::ids::MessageRef;
use crate::peers;
use crate::shared::{Shared, check, lock};
use crate::store::Origin;
use crate::updates;

/// What the name of a message from the group starts with.
const PREFIX: &str = "g";

/// Where a message is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub chat: i64,
    pub id: MessageRef,
    /// Among the messages of the same moment.
    pub order: i64,
}

/// Where message `id` of this chat of Telegram's is shown.
pub fn place(shared: &Shared, chat: i64, id: i32) -> Place {
    match successor(shared, chat) {
        Some(new) => Place { chat: new, id: MessageRef::Old(id), order: order(shared, new, MessageRef::Old(id)) },
        None => Place { chat, id: id.into(), order: id.into() },
    }
}

/// The chat that shows the messages of a group which became a supergroup.
fn successor(shared: &Shared, chat: i64) -> Option<i64> {
    let is_group = chat < 0 && peers::as_channel(chat).is_none();
    if !is_group || !shared.host.keeps_identity() {
        return None;
    }
    check("reading a chat", shared.store.successor(chat)).filter(|new| is_ours(shared, *new))
}

/// Its place among the messages of the same moment: those from the group come
/// before all others.
pub fn order(shared: &Shared, chat: i64, id: MessageRef) -> i64 {
    match id {
        MessageRef::Plain(id) | MessageRef::Scheduled(id) => id.into(),
        MessageRef::Old(id) => {
            let last = check("reading a chat", shared.store.origin(chat)).and_then(|o| o.last);
            (i64::from(id) - i64::from(last.unwrap_or(i32::MAX)) - 1).min(-1)
        }
    }
}

fn is_ours(shared: &Shared, chat: i64) -> bool {
    shared.peer(chat).is_some_and(|p| !p.gone)
}

/// Notes which group a supergroup was before, and makes one chat of them if
/// they still are two.
pub fn note(shared: &Shared, chat: i64, origin: Origin) {
    check("saving a chat", shared.store.note_origin(chat, origin));
    settle(shared, chat);
}

/// Notes what the server says of groups in passing.
pub fn learn(shared: &Shared, chats: &[tl::enums::Chat]) {
    for chat in chats {
        if let tl::enums::Chat::Chat(c) = chat
            && let Some(tl::enums::InputChannel::Channel(new)) = &c.migrated_to
        {
            note(shared, peers::channel(new.channel_id), Origin { peer: -c.id, last: None });
        }
    }
}

/// Same, for a message that says so: the last one of the group, or the first
/// one of the supergroup.
pub fn heard(shared: &Shared, message: &tl::enums::Message) {
    use tl::enums::MessageAction as A;
    let tl::enums::Message::Service(m) = message else { return };
    let chat = peers::of(&m.peer_id);
    match &m.action {
        A::ChatMigrateTo(a) => note(shared, peers::channel(a.channel_id), Origin { peer: chat, last: Some(m.id) }),
        A::ChannelMigrateFrom(a) => note(shared, chat, Origin { peer: -a.chat_id, last: None }),
        _ => {}
    }
}

/// The one line that both notices of the change become.
pub fn seam() -> Content {
    let text = "The group became a supergroup".to_string();
    Content::Service(ServiceLine { kind: "migrated".into(), text, ..ServiceLine::default() })
}

/// What stands for a notice of the change, where it is shown: nothing for the
/// one of the group, since the one of the supergroup follows it at once.
pub fn notice(
    shared: &Shared,
    place: Place,
    action: &tl::enums::MessageAction,
    otherwise: Option<Content>,
) -> Option<Content> {
    use tl::enums::MessageAction as A;
    match action {
        A::ChatMigrateTo(_) if matches!(place.id, MessageRef::Old(_)) => None,
        A::ChannelMigrateFrom(_) if shared.host.keeps_identity() => Some(seam()),
        _ => otherwise,
    }
}

/// Does for every group what is still to be done.
pub fn settle_all(shared: &Shared) {
    for chat in check("reading the chats", shared.store.successors()) {
        settle(shared, chat);
    }
}

/// Makes one chat of a supergroup and the group it was, if both are here. May
/// be done again after it was cut short.
fn settle(shared: &Shared, chat: i64) {
    let Some(origin) = check("reading a chat", shared.store.origin(chat)) else { return };
    let group = origin.peer;
    if !shared.host.keeps_identity() {
        return;
    }
    let shown = shared.knows_chat(group);
    if !shown && !check("reading a chat", shared.store.has_any(group)) {
        return;
    }
    if !is_ours(shared, chat) {
        // Nothing takes its place here, so what was said stays where it is.
        return shared.update_known_chat(group, |c| c.archived = true);
    }
    log::info!("[telegram] a group became a supergroup: its messages go there");
    let _guard = lock(&shared.messages);
    // Both chats have a line about it.
    let line = |chat: i64, id: i32| {
        let message = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string())?;
        matches!(message.content, Content::Notice { .. }).then_some(message)
    };
    if let Some(last) = origin.last.filter(|last| line(group, *last).is_some()) {
        updates::deleted(shared, Some(group), &[last]);
    }
    if let Some(mut first) = line(chat, 1) {
        first.content = seam();
        shared.host.upsert_message(first, false);
    }
    // It was put away because it was over. The daemon would put the whole
    // chat away with it.
    shared.update_known_chat(group, |c| c.archived = false);
    if let Err(e) = shared.store.take_over(group, chat) {
        // Nothing has changed yet: the next connection tries again.
        return log::error!("[telegram] moving the messages of a group: {e:#}");
    }
    let (old, new) = (group.to_string(), chat.to_string());
    shared.update_chat(chat, |c| c.replaces = Some(old.clone()));
    if shown {
        shared.host.rename_chat(&shared.account, &old, &new, Some(PREFIX));
    }
}

/// The group a supergroup was before and the message to look back from there,
/// zero for the last one. `None` when there is none, or when the group is
/// still a chat of its own.
pub fn before(shared: &Shared, chat: i64) -> Result<Option<(tl::enums::InputPeer, i32)>> {
    if !shared.host.keeps_identity() {
        return Ok(None);
    }
    let Some(origin) = shared.store.origin(chat)?.filter(|o| !shared.knows_chat(o.peer)) else { return Ok(None) };
    let from = match shared.store.oldest_before(chat)? {
        Some(oldest) => oldest,
        None => origin.last.map_or(0, |last| last.saturating_add(1)),
    };
    Ok(Some((tl::types::InputPeerChat { chat_id: -origin.peer }.into(), from)))
}
