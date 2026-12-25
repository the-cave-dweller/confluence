//! A row of the chat list: who it is, what was said last, and in which state
//! the conversation is.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use confluence_core::model::*;

use crate::i18n::tr;
use crate::tabs::is_unread;
use crate::{bubbles, network};

/// Longest that somebody is said to be typing without that being told again.
const TYPING_LIMIT: Duration = Duration::from_secs(30);

/// What the service puts in front of a message that is no text: the sign, the
/// icon that is shown for it, and the word when nothing else is said.
const SIGNS: [(&str, &str, &str); 6] = [
    ("📷", "camera-photo-symbolic", "Photo"),
    ("🎬", "camera-video-symbolic", "Video"),
    ("🎵", "audio-x-generic-symbolic", "Audio"),
    ("🎤", "audio-input-microphone-symbolic", "Voice message"),
    ("🏷", "confluence-sticker-symbolic", "Sticker"),
    ("📎", "mail-attachment-symbolic", "File"),
];
/// The same for calls, which say nothing else.
const CALLS: [(&str, &str, &str); 2] =
    [("📹", "camera-video-symbolic", "Video call"), ("📞", "call-start-symbolic", "Voice call")];
const DELETED: &str = "🚫";

/// The last message, as the row shows it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Preview {
    /// Who wrote it, where several do.
    pub sender: Option<String>,
    pub icon: Option<&'static str>,
    pub text: String,
    pub deleted: bool,
    call: bool,
}

impl Preview {
    pub fn of(chat: &Chat) -> Preview {
        let named = Some(chat).filter(|chat| chat.kind != ChatKind::Direct && !chat.last_outgoing);
        let (sender, said) = match named.and_then(|chat| chat.preview.split_once(": ")) {
            Some((sender, said)) if !sender.trim().is_empty() => (Some(sender.to_string()), said),
            _ => (None, chat.preview.as_str()),
        };
        let plain = Preview { sender, ..Preview::default() };
        if said == DELETED {
            return Preview { text: tr("Message deleted").to_string(), deleted: true, ..plain };
        }
        if let Some((_, icon, word)) = CALLS.iter().find(|(sign, ..)| *sign == said) {
            return Preview { icon: Some(icon), text: tr(word).to_string(), call: true, ..plain };
        }
        for (sign, icon, word) in SIGNS {
            // Somebody may begin a text with one of them, and does not always
            // go on with a space.
            let Some(rest) = said.strip_prefix(sign).filter(|rest| rest.is_empty() || rest.starts_with(' ')) else { continue };
            let text = if rest.trim().is_empty() { tr(word) } else { rest.trim() };
            return Preview { icon: Some(icon), text: text.to_string(), ..plain };
        }
        Preview { text: said.to_string(), ..plain }
    }

    /// All of it in one line of text.
    pub fn line(&self) -> String {
        match &self.sender {
            Some(sender) => format!("{sender}: {}", self.text),
            None => self.text.clone(),
        }
    }
}

/// How far the last message got, when it is one of the user's own.
fn delivery(chat: &Chat, preview: &Preview) -> Option<Delivery> {
    (chat.last_outgoing && !preview.call && !preview.text.is_empty()).then_some(chat.last_status)
}

/// Time of the last message as the chat list shows it.
pub fn list_time(ts: Timestamp) -> String {
    if ts <= 0 {
        return String::new();
    }
    let Ok(when) = glib::DateTime::from_unix_local(ts / 1000) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let days = now.difference(&when).as_days();
    let format = if when.year() == now.year() && when.day_of_year() == now.day_of_year() {
        "%H:%M"
    } else if days < 6 {
        "%a"
    } else {
        "%-d/%-m/%y"
    };
    when.format(format).map(|s| s.to_string()).unwrap_or_default()
}

/// A number of unread messages in the little room there is for it.
pub fn count_text(count: u32) -> String {
    if count > 99 { "99+".to_string() } else { count.to_string() }
}

/// How large a row is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Measure {
    pub avatar: i32,
    pub height: i32,
}

/// A phone has larger rows, for the thumb, and a list may be made compact.
pub fn measure(wide: bool, compact: bool) -> Measure {
    match (compact, wide) {
        (true, _) => Measure { avatar: 36, height: 56 },
        (false, true) => Measure { avatar: 44, height: 64 },
        (false, false) => Measure { avatar: 52, height: 72 },
    }
}

/// Above and below what is in a row.
const MARGIN: i32 = 6;

pub fn fit(content: &gtk::Box, measure: Measure) {
    // Every row is as high as the others, whatever is written in it.
    content.set_height_request(measure.height - 2 * MARGIN);
}

/// Holds what is in a row, side by side.
pub fn content(measure: Measure) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.set_margin_top(MARGIN);
    content.set_margin_bottom(MARGIN);
    fit(&content, measure);
    content
}

fn label(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_single_line_mode(true);
    for class in classes {
        label.add_css_class(class);
    }
    label
}

fn small_icon(name: Option<&str>, size: i32) -> gtk::Image {
    let icon = gtk::Image::new();
    icon.set_icon_name(name);
    icon.set_pixel_size(size);
    icon.add_css_class("dim-label");
    icon
}

/// What is on the picture of a chat or beside it, for its network.
pub struct Mark {
    /// The look the user chose shows one of the two.
    badge: gtk::Image,
    edge: gtk::Box,
    shown: RefCell<Option<String>>,
}

impl Mark {
    pub fn new() -> Mark {
        let badge = gtk::Image::new();
        badge.set_pixel_size(11);
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::End);
        badge.add_css_class("network-badge");
        let edge = gtk::Box::new(gtk::Orientation::Vertical, 0);
        edge.set_halign(gtk::Align::Start);
        edge.add_css_class("network-edge");
        let mark = Mark { badge, edge, shown: RefCell::new(None) };
        mark.show(None);
        mark
    }

    /// Puts both in place: on `avatar`, and at the side of `content`.
    pub fn around(&self, avatar: &adw::Avatar, content: &gtk::Box) -> gtk::Overlay {
        let face = gtk::Overlay::new();
        face.set_valign(gtk::Align::Center);
        face.set_child(Some(avatar));
        face.add_overlay(&self.badge);
        content.prepend(&face);
        let whole = gtk::Overlay::new();
        whole.set_child(Some(content));
        whole.add_overlay(&self.edge);
        whole
    }

    /// Shows a network, or none.
    pub fn show(&self, network: Option<&str>) {
        self.badge.set_visible(network.is_some());
        self.edge.set_visible(network.is_some());
        let Some(id) = network else { return };
        let before = self.shown.replace(Some(id.to_string()));
        if before.as_deref() == Some(id) {
            return;
        }
        self.badge.set_icon_name(Some(network::icon_of(id)));
        for widget in [self.badge.upcast_ref::<gtk::Widget>(), self.edge.upcast_ref()] {
            if let Some(before) = &before {
                widget.remove_css_class(&network::class_of(before));
            }
            widget.add_css_class(&network::class_of(id));
        }
    }
}

/// The tag of a chat that is found although the list does not have it.
pub fn archived_tag() -> gtk::Label {
    let tag = label(&["list-tag"]);
    tag.set_text(tr("In the archive"));
    tag.set_valign(gtk::Align::Center);
    tag
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// What a row says of the messages not read yet.
struct Unread {
    badge: gtk::Label,
    /// For a chat that was marked by hand, where there is nothing to count.
    dot: gtk::Box,
}

impl Unread {
    fn new() -> Unread {
        let badge = label(&["unread-badge", "numeric"]);
        badge.set_valign(gtk::Align::Center);
        badge.set_visible(false);
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("unread-dot");
        dot.set_valign(gtk::Align::Center);
        dot.set_visible(false);
        Unread { badge, dot }
    }

    fn show(&self, chat: &Chat) {
        self.badge.set_text(&count_text(chat.unread));
        self.badge.set_visible(chat.unread > 0);
        self.dot.set_visible(chat.unread == 0 && chat.marked_unread);
        for widget in [self.badge.upcast_ref::<gtk::Widget>(), self.dot.upcast_ref()] {
            set_class(widget, "muted", chat.muted);
        }
    }
}

pub struct ChatRow {
    pub row: gtk::ListBoxRow,
    content: gtk::Box,
    avatar: adw::Avatar,
    avatar_path: RefCell<Option<String>>,
    name: gtk::Label,
    muted: gtk::Image,
    /// Said of an archived chat in what a search found.
    tag: gtk::Label,
    status: gtk::Label,
    /// The class the status has for its colour.
    status_class: Cell<Option<&'static str>>,
    time: gtk::Label,
    /// Through which account it comes, where that is not plain to see.
    via: gtk::Label,
    sender: gtk::Label,
    icon: gtk::Image,
    text: gtk::Label,
    pinned: gtk::Image,
    unread: Unread,
    mark: Mark,
    preview: RefCell<Preview>,
    /// What waits to be sent in it.
    draft: RefCell<Option<String>>,
    typing: Cell<bool>,
    /// Counts the times that was told.
    told: Cell<u64>,
}

impl ChatRow {
    pub fn new(measure: Measure) -> Rc<ChatRow> {
        let avatar = adw::Avatar::new(measure.avatar, None, true);
        let name = label(&["heading"]);
        name.set_xalign(0.0);
        name.set_ellipsize(pango::EllipsizeMode::End);
        let muted = small_icon(Some("notifications-disabled-symbolic"), 12);
        let tag = archived_tag();
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        title.set_hexpand(true);
        title.append(&name);
        title.append(&muted);
        title.append(&tag);
        let status = label(&["caption"]);
        let time = label(&["caption"]);
        let via = label(&["caption", "dim-label"]);
        via.set_ellipsize(pango::EllipsizeMode::End);
        via.set_max_width_chars(16);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        top.append(&title);
        top.append(&status);
        top.append(&time);
        top.append(&via);

        let sender = label(&[]);
        sender.set_ellipsize(pango::EllipsizeMode::End);
        sender.set_max_width_chars(16);
        let icon = small_icon(None, 14);
        let text = label(&[]);
        text.set_xalign(0.0);
        text.set_hexpand(true);
        text.set_ellipsize(pango::EllipsizeMode::End);
        let pinned = small_icon(Some("view-pin-symbolic"), 12);
        let unread = Unread::new();
        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        bottom.set_height_request(20);
        bottom.append(&sender);
        bottom.append(&icon);
        bottom.append(&text);
        bottom.append(&pinned);
        bottom.append(&unread.badge);
        bottom.append(&unread.dot);

        let lines = gtk::Box::new(gtk::Orientation::Vertical, 1);
        lines.set_valign(gtk::Align::Center);
        lines.append(&top);
        lines.append(&bottom);
        let content = content(measure);
        content.add_css_class("chat-line");
        content.append(&lines);
        let mark = Mark::new();
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&mark.around(&avatar, &content)));

        for widget in [muted.upcast_ref::<gtk::Widget>(), tag.upcast_ref(), via.upcast_ref()] {
            widget.set_visible(false);
        }
        Rc::new(ChatRow {
            row,
            content,
            avatar,
            avatar_path: RefCell::new(None),
            name,
            muted,
            tag,
            status,
            status_class: Cell::new(None),
            time,
            via,
            sender,
            icon,
            text,
            pinned,
            unread,
            mark,
            preview: RefCell::default(),
            draft: RefCell::default(),
            typing: Cell::new(false),
            told: Cell::new(0),
        })
    }

    pub fn fit(&self, measure: Measure) {
        self.avatar.set_size(measure.avatar);
        fit(&self.content, measure);
    }

    pub fn show(&self, chat: &Chat) {
        self.name.set_text(&chat.name);
        self.avatar.set_text(Some(&chat.name));
        if *self.avatar_path.borrow() != chat.avatar {
            let texture = chat.avatar.as_deref().and_then(|p| gdk::Texture::from_filename(p).ok());
            self.avatar.set_custom_image(texture.as_ref());
            *self.avatar_path.borrow_mut() = chat.avatar.clone();
        }
        self.muted.set_visible(chat.muted);
        self.pinned.set_visible(chat.pinned);
        self.unread.show(chat);
        self.time.set_text(&list_time(chat.last_ts));
        set_class(&self.time, "accent", is_unread(chat));
        set_class(&self.time, "dim-label", !is_unread(chat));

        let preview = Preview::of(chat);
        let delivery = delivery(chat, &preview);
        self.status.set_visible(delivery.is_some());
        if let Some(delivery) = delivery {
            let (sign, class) = bubbles::delivery_mark(delivery);
            self.status.set_text(sign);
            let class = class.unwrap_or("dim-label");
            if let Some(before) = self.status_class.replace(Some(class)) {
                self.status.remove_css_class(before);
            }
            self.status.add_css_class(class);
            self.status.set_tooltip_text((delivery == Delivery::Failed).then(|| tr("Not sent")));
        }
        *self.preview.borrow_mut() = preview;
        self.show_line();
    }

    /// The second line: that somebody writes, or what the user has not sent
    /// yet, or else what was said last.
    fn show_line(&self) {
        let (preview, typing) = (self.preview.borrow(), self.typing.get());
        let draft = self.draft.borrow();
        let draft = draft.as_deref().filter(|_| !typing);
        let last = !typing && draft.is_none();
        let sender = preview.sender.as_ref().filter(|_| last).map(|sender| format!("{sender}:"));
        let first = draft.map(|_| tr("Draft:").to_string()).or(sender);
        self.sender.set_visible(first.is_some());
        self.sender.set_text(&first.unwrap_or_default());
        set_class(&self.sender, "error", draft.is_some());
        self.icon.set_icon_name(preview.icon);
        self.icon.set_visible(preview.icon.is_some() && last);
        self.text.set_text(if typing { tr("typing…") } else { draft.unwrap_or(&preview.text) });
        set_class(&self.text, "accent", typing);
        set_class(&self.text, "dim-label", !typing);
        set_class(&self.text, "deleted", preview.deleted && last);
    }

    /// Shows what waits to be sent in the chat, or none.
    pub fn draft(&self, line: Option<String>) {
        if self.draft.replace(line.clone()) != line {
            self.show_line();
        }
    }

    /// Whether somebody is writing in the chat now.
    pub fn typing(self: &Rc<Self>, typing: bool) {
        let told = self.told.get() + 1;
        self.told.set(told);
        if self.typing.replace(typing) != typing {
            self.show_line();
        }
        if typing {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(TYPING_LIMIT, move || {
                if let Some(this) = weak.upgrade().filter(|this| this.told.get() == told) {
                    this.typing(false);
                }
            });
        }
    }

    /// Shows the network of its chat, or none.
    pub fn mark(&self, network: Option<&str>) {
        self.mark.show(network);
    }

    /// Through which account it comes, or nothing about that.
    pub fn via(&self, through: Option<&str>) {
        self.via.set_text(through.unwrap_or_default());
        self.via.set_visible(through.is_some());
    }

    /// Whether to say that it is an archived one.
    pub fn tag(&self, archived: bool) {
        self.tag.set_visible(archived);
    }
}

/// The row that leads to the archived chats.
pub struct ArchiveRow {
    pub row: gtk::ListBoxRow,
    content: gtk::Box,
    face: gtk::Image,
    count: gtk::Label,
}

impl ArchiveRow {
    pub fn new(measure: Measure) -> ArchiveRow {
        let face = gtk::Image::from_icon_name("folder-symbolic");
        face.add_css_class("archive-face");
        face.set_valign(gtk::Align::Center);
        let name = label(&["heading"]);
        name.set_text(tr("Archived"));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(pango::EllipsizeMode::End);
        let count = label(&["unread-badge", "muted", "numeric"]);
        count.set_valign(gtk::Align::Center);
        let content = content(measure);
        content.append(&face);
        content.append(&name);
        content.append(&count);
        let row = gtk::ListBoxRow::new();
        row.set_selectable(false);
        row.set_child(Some(&content));
        let this = ArchiveRow { row, content, face, count };
        this.fit(measure);
        this.show(0);
        this
    }

    pub fn fit(&self, measure: Measure) {
        self.face.set_size_request(measure.avatar, measure.avatar);
        fit(&self.content, measure);
    }

    /// `unread` is how many of the archived chats are.
    pub fn show(&self, unread: usize) {
        self.count.set_text(&count_text(unread.try_into().unwrap_or(u32::MAX)));
        self.count.set_visible(unread > 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(preview: &str) -> Chat {
        Chat { preview: preview.into(), ..Chat::default() }
    }

    fn in_group(preview: &str) -> Chat {
        Chat { kind: ChatKind::Group, ..said(preview) }
    }

    #[test]
    fn the_sign_of_the_service_becomes_an_icon_and_a_word() {
        for (sign, icon, word) in [
            ("📷", "camera-photo-symbolic", "Photo"),
            ("🎬", "camera-video-symbolic", "Video"),
            ("🎵", "audio-x-generic-symbolic", "Audio"),
            ("🎤", "audio-input-microphone-symbolic", "Voice message"),
            ("🏷", "confluence-sticker-symbolic", "Sticker"),
            ("📎", "mail-attachment-symbolic", "File"),
            ("📹", "camera-video-symbolic", "Video call"),
            ("📞", "call-start-symbolic", "Voice call"),
        ] {
            let preview = Preview::of(&said(sign));
            assert_eq!((preview.icon, preview.text.as_str()), (Some(icon), tr(word)), "{sign}");
            assert!(!preview.deleted && preview.sender.is_none());
        }
        // What is said with it takes the place of the word.
        for (line, icon, text) in [
            ("📷 Sunset from the roof", "camera-photo-symbolic", "Sunset from the roof"),
            ("📎 Notes.txt", "mail-attachment-symbolic", "Notes.txt"),
        ] {
            let preview = Preview::of(&said(line));
            assert_eq!((preview.icon, preview.text.as_str()), (Some(icon), text));
        }
        let deleted = Preview::of(&said("🚫"));
        assert_eq!((deleted.icon, deleted.text.as_str(), deleted.deleted), (None, tr("Message deleted"), true));
    }

    #[test]
    fn a_text_stays_as_it_was_written() {
        for text in ["See you at 8", "📷!", "🏷\u{fe0f} on sale", "📞 me at 8", "🚫 no", "🎲 5", "", "Poll: Pizza?"] {
            let preview = Preview::of(&said(text));
            assert_eq!(preview, Preview { text: text.into(), ..Preview::default() }, "{text}");
        }
    }

    #[test]
    fn in_a_group_the_sender_goes_first() {
        let preview = Preview::of(&in_group("Carlos: 🏷"));
        assert_eq!(preview.sender.as_deref(), Some("Carlos"));
        assert_eq!((preview.icon, preview.text.as_str()), (Some("confluence-sticker-symbolic"), tr("Sticker")));
        assert_eq!(preview.line(), format!("Carlos: {}", tr("Sticker")));
        // Only the first one is the sender.
        let preview = Preview::of(&in_group("Ana: look: here"));
        assert_eq!((preview.sender.as_deref(), preview.text.as_str()), (Some("Ana"), "look: here"));
        assert!(Preview::of(&in_group("Ana: 🚫")).deleted);
        // What the user wrote comes without a name, as what happened does.
        let own = Chat { last_outgoing: true, ..in_group("Poll: Pizza?") };
        assert_eq!(Preview::of(&own).sender, None);
        assert_eq!(Preview::of(&in_group("Ana left")).sender, None);
        // With one person there is nobody to tell apart.
        assert_eq!(Preview::of(&said("Note: buy bread")).sender, None);
    }

    #[test]
    fn only_the_last_own_message_says_how_far_it_got() {
        let of = |chat: &Chat| delivery(chat, &Preview::of(chat));
        let own = |status, preview: &str| Chat { last_outgoing: true, last_status: status, ..said(preview) };
        for status in [Delivery::Pending, Delivery::Sent, Delivery::Delivered, Delivery::Read, Delivery::Failed] {
            assert_eq!(of(&own(status, "Hello")), Some(status));
        }
        assert_eq!(of(&said("Hello")), None);
        // A call was not sent, and an empty chat has nothing that was.
        assert_eq!(of(&own(Delivery::Sent, "📞")), None);
        assert_eq!(of(&own(Delivery::Sent, "")), None);
    }

    #[test]
    fn rows_have_their_sizes() {
        assert_eq!(measure(false, false), Measure { avatar: 52, height: 72 });
        assert_eq!(measure(true, false), Measure { avatar: 44, height: 64 });
        for wide in [true, false] {
            assert_eq!(measure(wide, true), Measure { avatar: 36, height: 56 });
        }
        for measure in [measure(false, false), measure(true, false), measure(true, true)] {
            // The picture has its place between the margins.
            assert!(measure.avatar <= measure.height - 2 * MARGIN);
        }
        assert_eq!((count_text(3), count_text(99), count_text(100)), ("3".into(), "99".into(), "99+".into()));
    }
}
