//! What can be done with a whole chat: the entries of its menu in the list.
//! What is not possible with a chat is not in there.

use std::rc::Rc;

use adw::prelude::*;
use confluence_core::ipc::{Request, feature};
use confluence_core::model::*;
use confluence_core::rights::allows;

use crate::i18n::tr;
use crate::sheet;
use crate::tabs::is_unread;

/// Something to do with a chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Read,
    Unread,
    Pin,
    Unpin,
    /// For a time that is chosen next.
    Mute,
    Unmute,
    Archive,
    Unarchive,
    Clear,
    /// The network keeps what is cleared.
    ClearHere,
    Block,
    Unblock,
    Leave,
    DeleteAndLeave,
    Delete,
    DeleteForEveryone,
}

/// How long a chat is muted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Span {
    Hours8,
    Week,
    Always,
}

impl Span {
    pub const ALL: [Span; 3] = [Span::Hours8, Span::Week, Span::Always];

    pub fn label(self) -> &'static str {
        match self {
            Span::Hours8 => tr("8 hours"),
            Span::Week => tr("1 week"),
            Span::Always => tr("Always"),
        }
    }

    /// When it ends, as the service is told. Zero is never.
    pub fn until(self, now: Timestamp) -> Timestamp {
        const HOUR: Timestamp = 60 * 60 * 1000;
        match self {
            Span::Hours8 => now + 8 * HOUR,
            Span::Week => now + 7 * 24 * HOUR,
            Span::Always => 0,
        }
    }
}

/// What the user chose.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Do(Entry),
    Mute(Span),
}

/// The entries of a chat, in their order. `has` is whether the service has a
/// feature.
pub fn entries(account: &Account, chat: &Chat, has: impl Fn(&str) -> bool) -> Vec<Entry> {
    let may = |cap| allows(account, chat, cap);
    let (network, acts, chats) = (&account.features, has(feature::CHAT_ACTIONS), has(feature::CHATS));
    let direct = chat.kind == ChatKind::Direct;
    let leaves = acts && !direct && chat.membership == Membership::Member && may(cap::CHAT_LEAVE);
    let left = matches!(chat.membership, Membership::Left | Membership::Removed | Membership::Banned);
    let deletes = chats && network.delete_chat;
    // One of the two, by the state it is in.
    let either = |on, undo, act| if on { undo } else { act };
    [
        (Entry::Read, is_unread(chat)),
        (Entry::Unread, !is_unread(chat) && acts),
        (either(chat.pinned, Entry::Unpin, Entry::Pin), chats && network.pin),
        (either(chat.muted, Entry::Unmute, Entry::Mute), has(feature::MUTE)),
        (either(chat.archived, Entry::Unarchive, Entry::Archive), chats && network.archive),
        (either(may(cap::CHAT_CLEAR), Entry::Clear, Entry::ClearHere), acts),
        (either(chat.blocked, Entry::Unblock, Entry::Block), acts && direct && may(cap::CHAT_BLOCK)),
        (Entry::Leave, leaves),
        (Entry::DeleteAndLeave, leaves && deletes),
        (Entry::Delete, deletes && (direct || left)),
        // In a direct chat it is a part of the question about deleting it.
        (Entry::DeleteForEveryone, acts && chats && !direct && may(cap::CHAT_DELETE_ALL)),
    ]
    .into_iter()
    .filter_map(|(entry, there)| there.then_some(entry))
    .collect()
}

/// What the page about a chat has at its end: the entries that lose something,
/// and the way back from blocking somebody. Only from a service that has them
/// all.
pub fn danger(account: &Account, chat: &Chat, has: impl Fn(&str) -> bool) -> Vec<Entry> {
    if !has(feature::CHAT_ACTIONS) {
        return Vec::new();
    }
    entries(account, chat, has).into_iter().filter(|entry| is_destructive(*entry) || *entry == Entry::Unblock).collect()
}

/// What to ask the service for. `Mute` needs a time, and comes as a choice of
/// its own. `everyone` is the answer to a question that has it.
pub fn request(entry: Entry, chat: &Chat, everyone: bool) -> Option<Request> {
    let (account, id) = (chat.account.clone(), chat.id.clone());
    Some(match entry {
        Entry::Read => Request::MarkRead { account, chat: id },
        Entry::Unread => Request::SetChatUnread { account, chat: id, unread: true },
        Entry::Pin | Entry::Unpin => Request::SetChatPinned { account, chat: id, pinned: entry == Entry::Pin },
        Entry::Mute => return None,
        Entry::Unmute => Request::SetChatMuted { account, chat: id, until: None, everyone: false },
        Entry::Archive | Entry::Unarchive => Request::SetChatArchived { account, chat: id, archived: entry == Entry::Archive },
        Entry::Clear => Request::ClearChat { account, chat: id, for_everyone: everyone, keep_starred: false },
        Entry::ClearHere => Request::ClearChat { account, chat: id, for_everyone: false, keep_starred: false },
        Entry::Block | Entry::Unblock => Request::SetBlocked { account, user: id, blocked: entry == Entry::Block },
        Entry::Leave | Entry::DeleteAndLeave => Request::LeaveChat { account, chat: id, delete: entry == Entry::DeleteAndLeave },
        Entry::Delete => Request::DeleteChat { account, chat: id, for_everyone: everyone },
        Entry::DeleteForEveryone => Request::DeleteChat { account, chat: id, for_everyone: true },
    })
}

pub fn mute(span: Span, chat: &Chat, now: Timestamp) -> Request {
    Request::SetChatMuted { account: chat.account.clone(), chat: chat.id.clone(), until: Some(span.until(now)), everyone: false }
}

pub fn icon(entry: Entry) -> &'static str {
    match entry {
        Entry::Read => "mail-read-symbolic",
        Entry::Unread => "mail-unread-symbolic",
        Entry::Pin | Entry::Unpin => "view-pin-symbolic",
        Entry::Mute => "notifications-disabled-symbolic",
        Entry::Unmute => "preferences-system-notifications-symbolic",
        Entry::Archive | Entry::Unarchive => "folder-symbolic",
        Entry::Clear | Entry::ClearHere => "edit-clear-all-symbolic",
        Entry::Block | Entry::Unblock => "action-unavailable-symbolic",
        Entry::Leave => "system-log-out-symbolic",
        Entry::DeleteAndLeave | Entry::Delete | Entry::DeleteForEveryone => "user-trash-symbolic",
    }
}

pub fn label(entry: Entry) -> &'static str {
    match entry {
        Entry::Read => tr("Mark as read"),
        Entry::Unread => tr("Mark as unread"),
        Entry::Pin => tr("Pin"),
        Entry::Unpin => tr("Unpin"),
        Entry::Mute => tr("Mute"),
        Entry::Unmute => tr("Unmute"),
        Entry::Archive => tr("Archive"),
        Entry::Unarchive => tr("Unarchive"),
        Entry::Clear => tr("Clear chat"),
        Entry::ClearHere => tr("Clear on this device"),
        Entry::Block => tr("Block"),
        Entry::Unblock => tr("Unblock"),
        Entry::Leave => tr("Leave"),
        Entry::DeleteAndLeave => tr("Delete and leave"),
        Entry::Delete => tr("Delete chat"),
        Entry::DeleteForEveryone => tr("Delete group for everyone"),
    }
}

/// Whether something is lost by it.
pub fn is_destructive(entry: Entry) -> bool {
    matches!(
        entry,
        Entry::Clear
            | Entry::ClearHere
            | Entry::Block
            | Entry::Leave
            | Entry::DeleteAndLeave
            | Entry::Delete
            | Entry::DeleteForEveryone
    )
}

type Choose = Rc<dyn Fn(Choice)>;

/// The second page: for how long.
fn spans(pages: &gtk::Stack, choose: &Choose) -> gtk::Box {
    let column = sheet::column();
    let back = sheet::row("go-previous-symbolic", tr("Back"));
    let of = pages.downgrade();
    back.connect_clicked(move |_| {
        if let Some(pages) = of.upgrade() {
            pages.set_visible_child_name("first");
            sheet::refit(&pages);
        }
    });
    column.append(&back);
    add_spans(&column, choose);
    column
}

fn add_spans(column: &gtk::Box, choose: &Choose) {
    for span in Span::ALL {
        let row = sheet::row(icon(Entry::Mute), span.label());
        let choose = choose.clone();
        row.connect_clicked(move |row| {
            sheet::dismiss(row);
            choose(Choice::Mute(span));
        });
        column.append(&row);
    }
}

/// Asks at `anchor` for how long to mute a chat.
pub fn ask_span(anchor: &impl IsA<gtk::Widget>, choose: impl Fn(Choice) + 'static) {
    let column = sheet::column();
    let choose: Choose = Rc::new(choose);
    add_spans(&column, &choose);
    sheet::open(anchor, None, column.upcast_ref(), || {});
}

/// Shows entries at a point of `anchor`. `choose` is told what the user wants,
/// and `closed` that the menu is gone.
pub fn show(
    anchor: &impl IsA<gtk::Widget>,
    at: (f64, f64),
    entries: &[Entry],
    choose: impl Fn(Choice) + 'static,
    closed: impl Fn() + 'static,
) {
    let choose: Choose = Rc::new(choose);
    let first = sheet::column();
    let pages = gtk::Stack::new();
    pages.set_vhomogeneous(false);
    for &entry in entries {
        let line = sheet::row(icon(entry), label(entry));
        if is_destructive(entry) {
            line.add_css_class("error");
        }
        let (choose, of) = (choose.clone(), pages.downgrade());
        line.connect_clicked(move |line| match entry {
            Entry::Mute => {
                if let Some(pages) = of.upgrade() {
                    pages.set_visible_child_name("spans");
                    sheet::refit(&pages);
                }
            }
            entry => {
                sheet::dismiss(line);
                choose(Choice::Do(entry));
            }
        });
        first.append(&line);
    }
    pages.add_named(&first, Some("first"));
    if entries.contains(&Entry::Mute) {
        pages.add_named(&spans(&pages, &choose), Some("spans"));
    }
    sheet::open(anchor, Some(at), pages.upcast_ref(), closed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    const EVERY_FEATURE: [&str; 3] = [feature::MUTE, feature::CHATS, feature::CHAT_ACTIONS];

    /// An account whose network can do everything there is.
    fn able() -> Account {
        let features = Features { pin: true, archive: true, delete_chat: true, ..Features::default() };
        Account { features, ..account("a", Protocol::Matrix) }
    }

    fn chat(kind: ChatKind, caps: &[&str]) -> Chat {
        Chat { account: "a".into(), id: "c".into(), kind, caps: Some(caps.iter().map(|c| c.to_string()).collect()), ..Chat::default() }
    }

    const CAPS: [&str; 5] = [cap::CHAT_CLEAR, cap::CHAT_BLOCK, cap::CHAT_LEAVE, cap::CHAT_DELETE_ALL, cap::CHAT_CLEAR_ALL];

    fn of(account: &Account, chat: &Chat, features: &[&str]) -> Vec<Entry> {
        entries(account, chat, |name| features.contains(&name))
    }

    #[test]
    fn the_entries_come_in_their_order() {
        use Entry::*;
        let all = |chat: &Chat| of(&able(), chat, &EVERY_FEATURE);
        assert_eq!(all(&chat(ChatKind::Direct, &CAPS)), [Unread, Pin, Mute, Archive, Clear, Block, Delete]);
        let group = [Unread, Pin, Mute, Archive, Clear, Leave, DeleteAndLeave, DeleteForEveryone];
        assert_eq!(all(&chat(ChatKind::Group, &CAPS)), group);
        assert_eq!(all(&chat(ChatKind::Channel, &CAPS)), group);
        // Each one has its way back.
        let on = Chat { pinned: true, muted: true, archived: true, blocked: true, unread: 3, ..chat(ChatKind::Direct, &CAPS) };
        assert_eq!(all(&on), [Read, Unpin, Unmute, Unarchive, Clear, Unblock, Delete]);
    }

    #[test]
    fn each_entry_has_its_gate() {
        use Entry::*;
        let direct = chat(ChatKind::Direct, &CAPS);
        let group = chat(ChatKind::Group, &CAPS);
        let without = |gone: &str| EVERY_FEATURE.into_iter().filter(|name| *name != gone).collect::<Vec<_>>();
        let less = |of: &Chat, gone: &str| {
            let caps = of.caps.iter().flatten().filter(|cap| *cap != gone).cloned().collect();
            Chat { caps: Some(caps), ..of.clone() }
        };
        let missing = |from: &[Entry], left: &[Entry]| from.iter().filter(|e| !left.contains(e)).copied().collect::<Vec<_>>();
        let (in_direct, in_group) = (of(&able(), &direct, &EVERY_FEATURE), of(&able(), &group, &EVERY_FEATURE));

        // What the service must have.
        for (gone, direct_loses, group_loses) in [
            (feature::MUTE, vec![Mute], vec![Mute]),
            (feature::CHATS, vec![Pin, Archive, Delete], vec![Pin, Archive, DeleteAndLeave, DeleteForEveryone]),
            (feature::CHAT_ACTIONS, vec![Unread, Clear, Block], vec![Unread, Clear, Leave, DeleteAndLeave, DeleteForEveryone]),
        ] {
            assert_eq!(missing(&in_direct, &of(&able(), &direct, &without(gone))), direct_loses, "{gone}");
            assert_eq!(missing(&in_group, &of(&able(), &group, &without(gone))), group_loses, "{gone}");
        }
        // What the network must.
        let network = |change: fn(&mut Features)| {
            let mut account = able();
            change(&mut account.features);
            account
        };
        for (account, direct_loses, group_loses) in [
            (network(|f| f.pin = false), vec![Pin], vec![Pin]),
            (network(|f| f.archive = false), vec![Archive], vec![Archive]),
            (network(|f| f.delete_chat = false), vec![Delete], vec![DeleteAndLeave]),
        ] {
            assert_eq!(missing(&in_direct, &of(&account, &direct, &EVERY_FEATURE)), direct_loses);
            assert_eq!(missing(&in_group, &of(&account, &group, &EVERY_FEATURE)), group_loses);
        }
        // What the chat must allow.
        assert_eq!(missing(&in_direct, &of(&able(), &less(&direct, cap::CHAT_BLOCK), &EVERY_FEATURE)), [Block]);
        assert_eq!(missing(&in_group, &of(&able(), &less(&group, cap::CHAT_LEAVE), &EVERY_FEATURE)), [Leave, DeleteAndLeave]);
        assert_eq!(missing(&in_group, &of(&able(), &less(&group, cap::CHAT_DELETE_ALL), &EVERY_FEATURE)), [DeleteForEveryone]);
        // Without the capability it is only emptied here.
        for chat in [&direct, &group] {
            let left = of(&able(), &less(chat, cap::CHAT_CLEAR), &EVERY_FEATURE);
            assert!(left.contains(&ClearHere) && !left.contains(&Clear));
        }
        // An older service has none of it but for reading.
        assert_eq!(of(&able(), &direct, &[]), []);
        assert_eq!(of(&able(), &Chat { unread: 1, ..direct }, &[]), [Read]);
    }

    #[test]
    fn a_chat_is_marked_read_or_unread_by_what_it_is() {
        let of = |chat: Chat| of(&able(), &chat, &EVERY_FEATURE)[0];
        let read = chat(ChatKind::Direct, &CAPS);
        assert_eq!(of(read.clone()), Entry::Unread);
        assert_eq!(of(Chat { unread: 1, ..read.clone() }), Entry::Read);
        assert_eq!(of(Chat { marked_unread: true, ..read }), Entry::Read);
    }

    #[test]
    fn a_group_is_left_before_it_is_deleted() {
        use Entry::*;
        let gone = [Leave, DeleteAndLeave, Delete, Block, Unblock];
        let of = |membership| {
            let chat = Chat { membership, ..chat(ChatKind::Group, &[cap::CHAT_CLEAR, cap::CHAT_LEAVE, cap::CHAT_BLOCK]) };
            of(&able(), &chat, &EVERY_FEATURE).into_iter().filter(|e| gone.contains(e)).collect::<Vec<_>>()
        };
        assert_eq!(of(Membership::Member), [Leave, DeleteAndLeave]);
        for left in [Membership::Left, Membership::Removed, Membership::Banned] {
            assert_eq!(of(left), [Delete]);
        }
        // One that was never joined is neither.
        for other in [Membership::Invited, Membership::Requested, Membership::Visitor] {
            assert_eq!(of(other), []);
        }
    }

    #[test]
    fn a_choice_becomes_a_request() {
        let chat = Chat { account: "a".into(), id: "c".into(), ..Chat::default() };
        let text = |entry, everyone| serde_json::to_string(&request(entry, &chat, everyone).unwrap()).unwrap();
        for (entry, part) in [
            (Entry::Read, "mark_read"),
            (Entry::Unread, r#""unread":true"#),
            (Entry::Pin, r#""pinned":true"#),
            (Entry::Unpin, r#""pinned":false"#),
            (Entry::Unmute, r#""until":null"#),
            (Entry::Archive, r#""archived":true"#),
            (Entry::Unarchive, r#""archived":false"#),
            (Entry::Block, r#""blocked":true"#),
            (Entry::Unblock, r#""blocked":false"#),
            (Entry::Leave, r#""delete":false"#),
            (Entry::DeleteAndLeave, r#""delete":true"#),
            (Entry::Delete, r#""for_everyone":false"#),
            (Entry::DeleteForEveryone, r#""for_everyone":true"#),
        ] {
            let sent = text(entry, false);
            assert!(sent.contains(part) && sent.contains(r#""account":"a""#), "{entry:?}: {sent}");
        }
        // The tick of a question counts only where there is one.
        assert!(text(Entry::Clear, true).contains(r#""for_everyone":true"#));
        assert!(text(Entry::ClearHere, true).contains(r#""for_everyone":false"#));
        assert!(text(Entry::Delete, true).contains(r#""for_everyone":true"#));
        // A time is chosen first.
        assert!(request(Entry::Mute, &chat, false).is_none());
        let muted = |span| serde_json::to_string(&mute(span, &chat, 1_000)).unwrap();
        assert!(muted(Span::Hours8).contains(r#""until":28801000"#));
        assert!(muted(Span::Week).contains(r#""until":604801000"#));
        assert!(muted(Span::Always).contains(r#""until":0"#));
    }
}
