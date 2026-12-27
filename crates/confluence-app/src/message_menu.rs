//! What can be done with one message: its reactions and its entries, in a
//! sheet on a phone and in a popover where the pointer is on a wide window.
//! What is not possible with a message is not in there.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use confluence_core::model::*;

use crate::bubbles::{self, LOCAL};
use crate::i18n::{tr, trf};
use crate::{ask, network, one_file, sheet};

const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// Something to do with a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Retry,
    /// Send a voice message that did not leave as an audio file.
    AsAudio,
    Reply,
    Copy,
    Forward,
    Edit,
    SaveCopy,
    OpenWith,
    DropFile,
    /// Keep it as a sticker.
    Keep,
    Details,
    Delete,
}

/// What the user chose.
pub enum Choice {
    Do(Entry),
    /// Gives a reaction, or takes back the one that is given already.
    React(String),
    /// Any other emoji than the ones offered.
    MoreReactions,
    /// Keep it as a sticker, filed under this network.
    KeepIn(Protocol),
}

/// What the service, the network and this device allow with a message.
#[derive(Clone, Copy, Default)]
pub struct Gates {
    /// The service sends again, edits and deletes, forwards, and deletes
    /// single files.
    pub resend: bool,
    pub edit: bool,
    pub forward: bool,
    pub storage: bool,
    /// The network has its own text messages edited.
    pub edits: bool,
    /// The file of the message is here, and lies where the service keeps
    /// them.
    pub file: bool,
    pub ours: bool,
    /// Stickers can be kept.
    pub keeps: bool,
    /// Something can be written in the chat: not in a group that was left.
    pub writes: bool,
    pub reacts: bool,
}

fn is_local(m: &Message) -> bool {
    m.id.starts_with(LOCAL)
}

/// Whether one more try is offered. A message that is on the network under
/// an id of its own cannot be sent again by the service.
pub fn can_retry(m: &Message, resend: bool) -> bool {
    resend && m.outgoing && is_local(m) && m.status == Delivery::Failed && m.send.as_ref().is_none_or(|send| send.retry)
}

/// Whether a message stays here until something else happens: it did not
/// leave, and nothing of it is on its way.
fn is_held(m: &Message) -> bool {
    is_local(m)
        && (m.status == Delivery::Failed || m.send.as_ref().is_some_and(|send| send.phase == SendPhase::Waiting))
}

pub fn text_of(m: &Message) -> Option<&str> {
    match &m.content {
        Content::Text { body } => Some(body.as_str()),
        Content::Media(media) => media.caption.as_deref(),
        _ => None,
    }
    .filter(|text| !text.is_empty())
}

/// Whether a message can become a sticker. One in a format that cannot be
/// drawn here cannot be kept either.
fn is_keepable(m: &Message) -> bool {
    match &m.content {
        Content::Media(media) => match media.kind {
            MediaKind::Sticker => media.mime.is_empty() || media.mime.starts_with("image/"),
            MediaKind::Image => true,
            _ => false,
        },
        _ => false,
    }
}

pub fn can_react(m: &Message) -> bool {
    !is_local(m) && !matches!(m.content, Content::Deleted)
}

/// Whether there is something in a message to react to.
pub fn is_reactable(m: &Message) -> bool {
    can_react(m) && !matches!(m.content, Content::Notice { .. } | Content::Call { .. })
}

/// Whether a message can be answered.
pub fn can_reply(m: &Message) -> bool {
    !is_local(m) && !matches!(m.content, Content::Deleted | Content::Notice { .. } | Content::Call { .. })
}

/// The entries of a message, in their order. None for one that has no menu.
pub fn entries(m: &Message, may: &Gates) -> Vec<Entry> {
    if matches!(m.content, Content::Deleted | Content::Notice { .. } | Content::Call { .. }) {
        return Vec::new();
    }
    let local = is_local(m);
    let media = match &m.content {
        Content::Media(media) => Some(media),
        _ => None,
    };
    let retry = can_retry(m, may.resend);
    let voice = media.is_some_and(|media| media.kind == MediaKind::Voice);
    // What its sender or its chat protects is only to be looked at.
    let free = !m.protected;
    let leaves = one_file::may_leave(m);
    let goes_on = leaves || free && matches!(m.content, Content::Text { .. });
    let file = may.file && leaves;
    [
        (Entry::Retry, retry),
        (Entry::AsAudio, retry && voice),
        (Entry::Reply, may.writes && can_reply(m)),
        (Entry::Copy, free && text_of(m).is_some()),
        (Entry::Forward, may.forward && !local && !m.no_forward && goes_on),
        (Entry::Edit, may.writes && may.edit && may.edits && m.outgoing && !local && matches!(m.content, Content::Text { .. })),
        (Entry::SaveCopy, file),
        (Entry::OpenWith, file),
        (Entry::Keep, may.keeps && !local && leaves && is_keepable(m)),
        (Entry::DropFile, may.storage && media.is_some() && may.file && may.ours && !local),
        (Entry::Details, true),
        (Entry::Delete, may.edit && (!local || is_held(m))),
    ]
    .into_iter()
    .filter_map(|(entry, there)| there.then_some(entry))
    .collect()
}

fn icon(entry: Entry) -> &'static str {
    match entry {
        Entry::Retry => "view-refresh-symbolic",
        Entry::AsAudio => "audio-x-generic-symbolic",
        Entry::Reply => "mail-reply-sender-symbolic",
        Entry::Copy => "edit-copy-symbolic",
        Entry::Forward => "mail-forward-symbolic",
        Entry::Edit => "document-edit-symbolic",
        Entry::SaveCopy => "document-save-symbolic",
        Entry::OpenWith => "document-open-symbolic",
        Entry::DropFile => "edit-clear-symbolic",
        Entry::Keep => "starred-symbolic",
        Entry::Details => "help-about-symbolic",
        Entry::Delete => "user-trash-symbolic",
    }
}

fn label(entry: Entry) -> &'static str {
    match entry {
        Entry::Retry => tr("Try again"),
        Entry::AsAudio => tr("Send as an audio file"),
        Entry::Reply => tr("Reply"),
        Entry::Copy => tr("Copy"),
        Entry::Forward => tr("Forward"),
        Entry::Edit => tr("Edit"),
        Entry::SaveCopy => tr("Save a copy…"),
        Entry::OpenWith => tr("Open with another application"),
        Entry::DropFile => tr("Delete from this device"),
        Entry::Keep => tr("Save to stickers"),
        Entry::Details => tr("Details"),
        Entry::Delete => tr("Delete"),
    }
}

type Choose = Rc<dyn Fn(Choice)>;

/// The row of reactions, with any other one behind the last button.
fn reactions(m: &Message, choose: &Choose) -> gtk::Widget {
    // More than the narrowest window has room for go on in another line.
    let row = crate::fit::Wrap::new(2, crate::fit::Lies::AtStart);
    row.add_css_class("reaction-row");
    row.set_halign(gtk::Align::Center);
    for emoji in QUICK_REACTIONS {
        let button = gtk::Button::with_label(emoji);
        button.add_css_class("flat");
        button.add_css_class("reaction-pick");
        if m.reactions.iter().any(|r| r.mine && r.emoji == emoji) {
            button.add_css_class("mine");
        }
        let choose = choose.clone();
        button.connect_clicked(move |button| {
            sheet::dismiss(button);
            choose(Choice::React(emoji.to_string()));
        });
        row.append(&button);
    }
    let more = gtk::Button::from_icon_name("list-add-symbolic");
    more.add_css_class("flat");
    more.add_css_class("reaction-pick");
    more.set_tooltip_text(Some(tr("More reactions")));
    let choose = choose.clone();
    more.connect_clicked(move |button| {
        sheet::dismiss(button);
        choose(Choice::MoreReactions);
    });
    row.append(&more);
    row.upcast()
}

/// Only the reactions, at a point of the row of the message. `closed` is called
/// when they go.
pub fn show_reactions(row: &gtk::Box, at: (f64, f64), m: &Message, choose: impl Fn(Choice) + 'static, closed: impl Fn() + 'static) {
    let choose: Choose = Rc::new(choose);
    sheet::open(row, Some(at), &reactions(m, &choose), closed);
}

/// The second page: which network to file a sticker under.
fn networks(pages: &gtk::Stack, accounts: &[Account], choose: &Choose) -> gtk::Widget {
    let column = sheet::column();
    let back = sheet::row("go-previous-symbolic", tr("Back"));
    let of = pages.downgrade();
    back.connect_clicked(move |_| {
        if let Some(pages) = of.upgrade() {
            pages.set_visible_child_name("first");
        }
    });
    column.append(&back);
    for protocol in network::for_stickers(accounts) {
        let row = sheet::row(network::icon(protocol), &trf("Save in {}", network::name_for(protocol, accounts)));
        let choose = choose.clone();
        row.connect_clicked(move |row| {
            sheet::dismiss(row);
            choose(Choice::KeepIn(protocol));
        });
        column.append(&row);
    }
    column.upcast()
}

/// Shows the menu of a message at a point of `row`, which is marked as long
/// as it is there. `choose` is told what the user wants.
pub fn show(row: &gtk::Box, at: (f64, f64), m: &Message, may: &Gates, accounts: &[Account], choose: impl Fn(Choice) + 'static) {
    let entries = entries(m, may);
    if entries.is_empty() {
        return;
    }
    let choose: Choose = Rc::new(choose);
    let first = sheet::column();
    if may.reacts && can_react(m) {
        first.append(&reactions(m, &choose));
    }
    let pages = gtk::Stack::new();
    pages.set_vhomogeneous(false);
    let linked = network::for_stickers(accounts);
    for entry in entries {
        let line = sheet::row(icon(entry), label(entry));
        if entry == Entry::Delete {
            line.add_css_class("error");
        }
        let (choose, only) = (choose.clone(), linked.first().copied().filter(|_| linked.len() == 1));
        let of = pages.downgrade();
        line.connect_clicked(move |line| match (entry, only) {
            (Entry::Keep, None) => {
                if let Some(pages) = of.upgrade() {
                    pages.set_visible_child_name("networks");
                }
            }
            (Entry::Keep, Some(protocol)) => {
                sheet::dismiss(line);
                choose(Choice::KeepIn(protocol));
            }
            _ => {
                sheet::dismiss(line);
                choose(Choice::Do(entry));
            }
        });
        first.append(&line);
    }
    pages.add_named(&first, Some("first"));
    if linked.len() > 1 && is_keepable(m) {
        pages.add_named(&networks(&pages, accounts, &choose), Some("networks"));
    }
    row.add_css_class("chosen");
    let marked = row.downgrade();
    sheet::open(row, Some(at), pages.upcast_ref(), move || {
        if let Some(row) = marked.upgrade() {
            row.remove_css_class("chosen");
        }
    });
}

/// Has the user pick any emoji, at a point of `row`.
pub fn pick_emoji(row: &gtk::Box, at: (f64, f64), picked: impl Fn(String) + 'static) {
    let chooser = gtk::EmojiChooser::new();
    chooser.set_parent(row);
    chooser.set_pointing_to(Some(&gtk::gdk::Rectangle::new(at.0 as i32, at.1 as i32, 1, 1)));
    chooser.connect_emoji_picked(move |_, emoji| picked(emoji.to_string()));
    row.add_css_class("chosen");
    let marked = row.downgrade();
    chooser.connect_closed(move |chooser| {
        if let Some(row) = marked.upgrade() {
            row.remove_css_class("chosen");
        }
        // The one that was picked is told of after this.
        let chooser = chooser.clone();
        glib::idle_add_local_once(move || chooser.unparent());
    });
    chooser.popup();
}

/// What `Details` says: a name and a value for each line.
fn details_of(m: &Message, when: &str) -> Vec<(&'static str, String)> {
    let state = match m.status {
        _ if !m.outgoing => tr("Received"),
        Delivery::Pending => match &m.send {
            Some(SendState { phase: SendPhase::Waiting, .. }) => tr("Not sent"),
            _ => tr("Sending"),
        },
        Delivery::Sent => tr("Sent"),
        Delivery::Delivered => tr("Delivered"),
        Delivery::Read => tr("Read"),
        Delivery::Failed => tr("Not sent"),
    };
    let mut lines = vec![(state, when.to_string())];
    if let Content::Media(media) = &m.content {
        if let Some(name) = media.file_name.as_ref().filter(|name| !name.is_empty()) {
            lines.push((tr("File"), name.clone()));
        }
        if let Some(size) = media.size.filter(|bytes| *bytes > 0) {
            lines.push((tr("Size"), bubbles::size_text(size)));
        }
    }
    lines
}

pub fn show_details(m: &Message, over: &impl IsA<gtk::Widget>) {
    let when = glib::DateTime::from_unix_local(m.ts / 1000).and_then(|d| d.format(&format!("{}, %H:%M:%S", tr("%-d %B %Y"))));
    let when = when.map(|w| w.to_string()).unwrap_or_default();
    let group = adw::PreferencesGroup::new();
    for (name, value) in details_of(m, &when) {
        let row = adw::ActionRow::new();
        // A file's name is no markup.
        row.set_use_markup(false);
        row.set_title(name);
        row.set_subtitle(&value);
        row.set_subtitle_selectable(true);
        row.add_css_class("property");
        group.add(&row);
    }
    group.set_margin_top(6);
    group.set_margin_bottom(18);
    group.set_margin_start(12);
    group.set_margin_end(12);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&group));
    let dialog = adw::Dialog::new();
    dialog.set_title(tr("Details"));
    dialog.set_content_width(360);
    dialog.set_child(Some(&view));
    dialog.present(Some(over));
}

/// Asks from where to delete a message that was sent, and tells whether for
/// everyone. `for_everyone` is whether that is possible.
pub fn ask_delete(m: &Message, for_everyone: bool, over: &impl IsA<gtk::Widget>, chosen: impl Fn(bool) + 'static) {
    // The message is there to see, marked, but one line of it helps.
    let line = bubbles::one_line(&bubbles::summary(m));
    let dialog = adw::AlertDialog::new(Some(tr("Delete")), Some(&line));
    dialog.set_body_use_markup(false);
    dialog.add_response("cancel", tr("Cancel"));
    dialog.add_response("me", tr("Delete for me"));
    dialog.set_response_appearance("me", adw::ResponseAppearance::Destructive);
    if for_everyone {
        dialog.add_response("everyone", tr("Delete for everyone"));
        dialog.set_response_appearance("everyone", adw::ResponseAppearance::Destructive);
    }
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("cancel"));
    let told = Cell::new(false);
    dialog.connect_response(None, move |_, response| {
        if response != "cancel" && !told.replace(true) {
            chosen(response == "everyone");
        }
    });
    ask::present(&dialog, over);
}

/// Whether a message is deleted at once: nobody else has one that did not
/// leave.
pub fn deletes_at_once(m: &Message) -> bool {
    is_held(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Gates = Gates {
        resend: true,
        edit: true,
        forward: true,
        storage: true,
        edits: true,
        file: true,
        ours: true,
        keeps: true,
        writes: true,
        reacts: true,
    };

    fn text(outgoing: bool) -> Message {
        Message { id: "m".into(), outgoing, status: Delivery::Sent, content: Content::Text { body: "x".into() }, ..Default::default() }
    }

    fn with(kind: MediaKind, outgoing: bool) -> Message {
        let media = Media { kind, path: Some("/x".into()), ..Default::default() };
        Message { content: Content::Media(media), ..text(outgoing) }
    }

    fn failed(m: Message, retry: bool) -> Message {
        let send = SendState { phase: SendPhase::Failed, retry, ..Default::default() };
        Message { id: format!("{LOCAL}1"), status: Delivery::Failed, send: Some(send), ..m }
    }

    #[test]
    fn a_text_has_what_can_be_done_with_it() {
        use Entry::*;
        assert_eq!(entries(&text(false), &ALL), [Reply, Copy, Forward, Details, Delete]);
        assert_eq!(entries(&text(true), &ALL), [Reply, Copy, Forward, Edit, Details, Delete]);
        // An older service, or one that finished none of it.
        assert_eq!(entries(&text(true), &Gates { writes: true, ..Gates::default() }), [Reply, Copy, Details]);
        // In a group that was left there is nowhere to write.
        assert_eq!(entries(&text(true), &Gates { writes: false, ..ALL }), [Copy, Forward, Details, Delete]);
    }

    #[test]
    fn each_entry_has_its_gate() {
        let sent = with(MediaKind::Image, true);
        let without = |change: fn(&mut Gates)| {
            let mut may = ALL;
            change(&mut may);
            may
        };
        for (gone, may) in [
            (vec![Entry::Forward], without(|may| may.forward = false)),
            (vec![Entry::DropFile], without(|may| may.storage = false)),
            (vec![Entry::DropFile], without(|may| may.ours = false)),
            (vec![Entry::Keep], without(|may| may.keeps = false)),
            (vec![Entry::Delete], without(|may| may.edit = false)),
            (vec![Entry::SaveCopy, Entry::OpenWith, Entry::DropFile], without(|may| may.file = false)),
        ] {
            let left = entries(&sent, &may);
            let expected: Vec<Entry> = entries(&sent, &ALL).into_iter().filter(|e| !gone.contains(e)).collect();
            assert_eq!(left, expected);
        }
        // Editing needs both the service and the network.
        for may in [without(|may| may.edit = false), without(|may| may.edits = false)] {
            assert!(!entries(&text(true), &may).contains(&Entry::Edit));
        }
    }

    #[test]
    fn media_have_their_file_and_no_editing() {
        use Entry::*;
        assert_eq!(
            entries(&with(MediaKind::Image, true), &ALL),
            [Reply, Forward, SaveCopy, OpenWith, Keep, DropFile, Details, Delete]
        );
        assert_eq!(
            entries(&with(MediaKind::File, false), &ALL),
            [Reply, Forward, SaveCopy, OpenWith, DropFile, Details, Delete]
        );
    }

    #[test]
    fn one_that_failed_can_be_sent_again_copied_and_deleted() {
        use Entry::*;
        assert_eq!(entries(&failed(text(true), true), &ALL), [Retry, Copy, Details, Delete]);
        // Another try would not help.
        assert_eq!(entries(&failed(text(true), false), &ALL), [Copy, Details, Delete]);
        // An older service cannot send it again.
        assert_eq!(entries(&failed(text(true), true), &Gates::default()), [Copy, Details]);
        let voice = failed(with(MediaKind::Voice, true), true);
        assert_eq!(entries(&voice, &ALL), [Retry, AsAudio, SaveCopy, OpenWith, Details, Delete]);
        assert!(!entries(&failed(with(MediaKind::Image, true), true), &ALL).contains(&AsAudio));
        // The network has it, and says that it failed.
        let elsewhere = Message { id: "m".into(), ..failed(text(true), true) };
        assert!(!can_retry(&elsewhere, true) && entries(&elsewhere, &ALL).contains(&Delete));
        assert!(deletes_at_once(&voice) && !deletes_at_once(&elsewhere));
    }

    #[test]
    fn one_that_waits_can_be_deleted_and_one_that_is_leaving_cannot() {
        let pending = |phase| Message {
            id: format!("{LOCAL}1"),
            status: Delivery::Pending,
            send: phase,
            ..text(true)
        };
        let waiting = pending(Some(SendState { phase: SendPhase::Waiting, ..Default::default() }));
        assert_eq!(entries(&waiting, &ALL), [Entry::Copy, Entry::Details, Entry::Delete]);
        assert!(deletes_at_once(&waiting));
        assert_eq!(entries(&pending(None), &ALL), [Entry::Copy, Entry::Details]);
    }

    #[test]
    fn what_is_protected_is_only_looked_at() {
        let kept = Message { protected: true, ..with(MediaKind::Image, false) };
        assert_eq!(entries(&kept, &ALL), [Entry::Reply, Entry::DropFile, Entry::Details, Entry::Delete]);
        assert!(!entries(&Message { protected: true, ..text(false) }, &ALL).contains(&Entry::Copy));
        // One of a kind that cannot be forwarded is not protected.
        let odd = entries(&Message { no_forward: true, ..text(false) }, &ALL);
        assert!(odd.contains(&Entry::Copy) && !odd.contains(&Entry::Forward));
    }

    #[test]
    fn what_is_to_be_looked_at_once_does_not_leave() {
        for kind in [MediaKind::Image, MediaKind::Video, MediaKind::Voice, MediaKind::Sticker] {
            let mut m = with(kind, false);
            assert!(one_file::may_leave(&m) && entries(&m, &ALL).contains(&Entry::SaveCopy));
            if let Content::Media(media) = &mut m.content {
                media.view_once = true;
            }
            // No copy, no other application, no forwarding and no sticker.
            assert!(!one_file::may_leave(&m));
            assert_eq!(entries(&m, &ALL), [Entry::Reply, Entry::DropFile, Entry::Details, Entry::Delete], "{kind:?}");
        }
    }

    #[test]
    fn a_deleted_message_and_a_service_line_have_no_menu() {
        for content in [Content::Deleted, Content::Notice { body: "x".into() }] {
            assert!(entries(&Message { content, ..text(false) }, &ALL).is_empty());
        }
    }

    #[test]
    fn details_tell_the_state_the_time_and_the_file() {
        let of = |m: &Message| details_of(m, "now");
        assert_eq!(of(&text(false)), [(tr("Received"), "now".to_string())]);
        for (status, state) in [
            (Delivery::Pending, "Sending"),
            (Delivery::Sent, "Sent"),
            (Delivery::Delivered, "Delivered"),
            (Delivery::Read, "Read"),
            (Delivery::Failed, "Not sent"),
        ] {
            assert_eq!(of(&Message { status, ..text(true) })[0].0, tr(state));
        }
        let media = Media { file_name: Some("a.pdf".into()), size: Some(18_000), ..Default::default() };
        let lines = of(&Message { content: Content::Media(media), ..text(false) });
        assert_eq!(lines[1..], [(tr("File"), "a.pdf".to_string()), (tr("Size"), "18 kB".to_string())]);
        assert_eq!(of(&with(MediaKind::File, false)).len(), 1);
    }
}
