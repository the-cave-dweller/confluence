//! The pictures, files and voice messages of one conversation, whether its
//! messages are loaded or not: a page over the conversation, so that what is
//! opened from here comes over it and goes back to it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::*;

use crate::audio::{self, Queue, Track};
use crate::bubbles::{Action, Context, clock, day_label, duration, has_file, kind_name};
use crate::fit::{Fit, Size};
use crate::i18n::{tr, tr_dyn};
use crate::paging::{self, Back};
use crate::toasts::Toast;
use crate::transfers::{self, View};
use crate::viewer::{self, Viewer};
use crate::{media_tile, pictures, voice_widget};

/// A picture in the grid, which has at least three of them in a row on a
/// phone, and the pixels it is kept at.
const CELL: Size = Size::Line { least: 92, most: 104, height: 112 };
const CELL_SIDE: u32 = 320;
/// The next page is asked for this many pixels before the end of the list.
const NEAR_END: f64 = 400.0;

/// What a tab is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Looks,
    Files,
    Sounds,
}

const TABS: [Kind; 3] = [Kind::Looks, Kind::Files, Kind::Sounds];

impl Kind {
    fn takes(self) -> Vec<MediaKind> {
        match self {
            Kind::Looks => vec![MediaKind::Image, MediaKind::Video],
            Kind::Files => vec![MediaKind::File],
            Kind::Sounds => vec![MediaKind::Voice, MediaKind::Audio],
        }
    }

    fn has(self, m: &Message) -> bool {
        matches!(&m.content, Content::Media(media) if self.takes().contains(&media.kind))
    }
}

/// What to do with the list of a tab, the newest message first, for a message
/// the service reported.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    /// It takes the place of the one that is at `0`.
    Replace(usize),
    Insert(usize),
    Remove(usize),
    Nothing,
}

/// `ended` is whether the list goes back to the beginning of the conversation.
fn change(list: &[Message], m: &Message, belongs: bool, ended: bool) -> Change {
    let known = list.iter().position(|k| k.id == m.id || m.replaces.as_ref() == Some(&k.id));
    match known {
        Some(at) if belongs => Change::Replace(at),
        Some(at) => Change::Remove(at),
        None if belongs => {
            let at = list.partition_point(|k| k.ts > m.ts);
            // One from before the list comes with its page.
            if at == list.len() && !ended { Change::Nothing } else { Change::Insert(at) }
        }
        None => Change::Nothing,
    }
}

struct Tab {
    kind: Kind,
    pages: gtk::Stack,
    /// A grid of pictures, or a list.
    items: gtk::Widget,
    messages: RefCell<Vec<Message>>,
    back: RefCell<Back>,
}

impl Tab {
    fn insert(&self, at: usize, item: &gtk::Widget) {
        if let Some(grid) = self.items.downcast_ref::<gtk::FlowBox>() {
            grid.insert(item, at as i32);
        } else if let Some(list) = self.items.downcast_ref::<gtk::ListBox>() {
            list.insert(item, at as i32);
        }
    }

    fn remove(&self, at: usize) {
        if let Some(grid) = self.items.downcast_ref::<gtk::FlowBox>() {
            if let Some(child) = grid.child_at_index(at as i32) {
                grid.remove(&child);
            }
        } else if let Some(list) = self.items.downcast_ref::<gtk::ListBox>()
            && let Some(row) = list.row_at_index(at as i32)
        {
            list.remove(&row);
        }
    }
}

pub struct SharedMedia {
    pub root: adw::ToolbarView,
    tabs: Vec<Tab>,
    /// The account and the chat.
    place: (String, String),
    /// What the rows are built with.
    context: Context,
    viewer: Rc<Viewer>,
    toast: Toast,
    /// The messages that are shown with their file here.
    with_file: RefCell<HashSet<String>>,
    me: Weak<SharedMedia>,
}

/// The square of a picture or a video in the grid.
fn cell(media: &Media, view: View) -> gtk::Button {
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Cover);
    let over = gtk::Overlay::new();
    over.set_child(Some(&picture));
    over.set_overflow(gtk::Overflow::Hidden);
    over.add_css_class("media-tile");
    let video = media.kind == MediaKind::Video;
    let own = media.path.clone().filter(|path| !video && view == View::Here && !pictures::is_refused(path));
    let preview = media.thumbnail.as_deref().and_then(pictures::load);
    if let Some(preview) = &preview {
        picture.set_paintable(Some(preview));
    } else if own.is_none() {
        let icon = if view == View::Here { media_tile::file_icon(&media.mime) } else { "folder-download-symbolic" };
        let sign = gtk::Image::from_icon_name(if video { "video-x-generic-symbolic" } else { icon });
        sign.set_pixel_size(28);
        sign.add_css_class("dim-label");
        sign.set_can_target(false);
        over.add_overlay(&sign);
    }
    if let Some(path) = own {
        if let Some(kept) = pictures::kept(&path, CELL_SIDE) {
            picture.set_paintable(Some(&kept.texture));
        } else {
            let weak = picture.downgrade();
            glib::spawn_future_local(async move {
                let fitted = pictures::fitted(&path, CELL_SIDE).await;
                if let (Some(picture), Some(fitted)) = (weak.upgrade(), fitted) {
                    picture.set_paintable(Some(&fitted.texture));
                }
            });
        }
    }
    if video {
        let length = media.duration_ms.filter(|ms| *ms > 0).map(|ms| format!("▶ {}", duration(ms)));
        let pill = gtk::Label::new(Some(&length.unwrap_or("▶".into())));
        for class in ["media-pill", "caption", "numeric"] {
            pill.add_css_class(class);
        }
        pill.set_halign(gtk::Align::Start);
        pill.set_valign(gtk::Align::End);
        pill.set_can_target(false);
        over.add_overlay(&pill);
    }
    let button = gtk::Button::new();
    button.set_child(Some(&Fit::new(&over, CELL)));
    button.add_css_class("flat");
    button.add_css_class("media-cell");
    button.set_tooltip_text(Some(kind_name(media.kind)));
    button
}

impl SharedMedia {
    /// `context` is the one of the conversation, `name` what it is called,
    /// and `leave` takes the page away.
    pub fn new(
        context: &Context,
        viewer: Rc<Viewer>,
        toast: Toast,
        place: (String, String),
        name: &str,
        leave: impl Fn() + 'static,
    ) -> Rc<SharedMedia> {
        let title = adw::WindowTitle::new(tr("Media"), name);
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        // The one of the window would lead to the list of chats.
        header.set_show_back_button(false);
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some(tr("Back")));
        back.connect_clicked(move |_| leave());
        header.pack_start(&back);

        let stack = adw::ViewStack::new();
        stack.set_vexpand(true);
        let switcher = adw::ViewSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_policy(adw::ViewSwitcherPolicy::Narrow);
        // Side by side on a wide window they would lie far apart.
        let kinds = adw::Clamp::new();
        kinds.set_maximum_size(480);
        kinds.set_child(Some(&switcher));
        kinds.add_css_class("media-kinds");
        let root = adw::ToolbarView::new();
        root.add_top_bar(&header);
        root.add_top_bar(&kinds);
        root.set_content(Some(&stack));

        let tabs = TABS.map(|kind| {
            let items: gtk::Widget = if kind == Kind::Looks {
                let grid = gtk::FlowBox::new();
                grid.set_selection_mode(gtk::SelectionMode::None);
                grid.set_homogeneous(true);
                grid.set_min_children_per_line(2);
                grid.set_max_children_per_line(6);
                grid.set_row_spacing(4);
                grid.set_column_spacing(4);
                grid.upcast()
            } else {
                let list = gtk::ListBox::new();
                list.set_selection_mode(gtk::SelectionMode::None);
                list.add_css_class("shared-list");
                list.upcast()
            };
            items.set_valign(gtk::Align::Start);
            items.set_margin_top(6);
            items.set_margin_bottom(6);
            items.set_margin_start(6);
            items.set_margin_end(6);
            let clamp = adw::Clamp::new();
            clamp.set_maximum_size(760);
            clamp.set_child(Some(&items));
            let scroll = gtk::ScrolledWindow::new();
            scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            scroll.set_child(Some(&clamp));
            let none = adw::StatusPage::new();
            let (label, icon) = match kind {
                Kind::Looks => (tr("Photos and videos"), "folder-pictures-symbolic"),
                Kind::Files => (tr("Files"), "text-x-generic-symbolic"),
                Kind::Sounds => (tr("Voice and audio"), "audio-x-generic-symbolic"),
            };
            none.set_icon_name(Some(icon));
            none.set_title(tr("No results"));
            let pages = gtk::Stack::new();
            pages.add_named(&scroll, Some("items"));
            pages.add_named(&none, Some("none"));
            let page = stack.add_titled(&pages, None, label);
            page.set_icon_name(Some(icon));
            (Tab { kind, pages, items, messages: RefCell::default(), back: RefCell::default() }, scroll)
        });
        let (tabs, scrolls): (Vec<Tab>, Vec<gtk::ScrolledWindow>) = tabs.into_iter().unzip();

        let this = Rc::new_cyclic(|me: &Weak<SharedMedia>| {
            let weak = me.clone();
            let context = Context {
                on_action: Rc::new(move |action| {
                    let Some(this) = weak.upgrade() else { return };
                    match action {
                        Action::Open(id) => this.open(&id),
                        Action::Play { message, from } => this.play(&message, from),
                        _ => {}
                    }
                }),
                ..context.clone()
            };
            SharedMedia { root, tabs, place, context, viewer, toast, with_file: RefCell::default(), me: me.clone() }
        });
        for (at, scroll) in scrolls.iter().enumerate() {
            // Looked at when it is scrolled, and when a page has not filled
            // it.
            let ask = {
                let weak = this.me.clone();
                move |adjustment: &gtk::Adjustment| {
                    let near = adjustment.value() + adjustment.page_size() >= adjustment.upper() - NEAR_END;
                    if let Some(this) = weak.upgrade().filter(|_| near) {
                        this.ask(at);
                    }
                }
            };
            scroll.vadjustment().connect_value_changed(ask.clone());
            scroll.vadjustment().connect_changed(ask);
            this.ask(at);
        }
        this
    }

    /// Asks for the next page of a tab.
    fn ask(&self, at: usize) {
        let tab = &self.tabs[at];
        let Some((before, before_id)) = tab.back.borrow_mut().ask() else { return };
        let (account, chat) = self.place.clone();
        let request = Request::ListMedia { account, chat, kinds: tab.kind.takes(), before, before_id, limit: paging::MEDIA };
        let (client, weak) = (self.context.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade() else { return };
            let tab = &this.tabs[at];
            match reply {
                Ok(Reply::Messages { messages, more }) => {
                    tab.back.borrow_mut().took(&messages, more);
                    for m in messages {
                        this.append(tab, m);
                    }
                    let none = tab.messages.borrow().is_empty();
                    tab.pages.set_visible_child_name(if none { "none" } else { "items" });
                }
                Ok(_) => tab.back.borrow_mut().end(),
                Err(e) => {
                    tab.back.borrow_mut().failed();
                    (this.toast)(tr_dyn(&format!("{e:#}")));
                }
            }
        });
    }

    fn append(&self, tab: &Tab, m: Message) {
        // One that was reported meanwhile is there already.
        if tab.messages.borrow().iter().any(|k| k.id == m.id) {
            return;
        }
        let item = self.build(tab.kind, &m);
        let at = tab.messages.borrow().len();
        tab.insert(at, &item);
        tab.messages.borrow_mut().push(m);
    }

    fn build(&self, kind: Kind, m: &Message) -> gtk::Widget {
        if has_file(m) {
            self.with_file.borrow_mut().insert(m.id.clone());
        } else {
            self.with_file.borrow_mut().remove(&m.id);
        }
        let Content::Media(media) = &m.content else { return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast() };
        if kind == Kind::Looks {
            let view = self.context.transfers.view(&transfers::key_of(m), media);
            let button = cell(media, view);
            let (weak, id) = (self.me.clone(), m.id.clone());
            button.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.open(&id);
                }
            });
            return button.upcast();
        }
        let context = Rc::new(self.context.clone());
        let stamp = gtk::Label::new(Some(&format!("{}, {}", day_label(m.ts), clock(m.ts))));
        stamp.add_css_class("caption");
        stamp.add_css_class("dim-label");
        stamp.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let row = if kind == Kind::Sounds {
            voice_widget::build(&context, m, media, Some(stamp.upcast_ref()))
        } else {
            media_tile::file(&context, m, media, kind_name(media.kind), Some(stamp.upcast_ref()))
        };
        let who = gtk::Label::new(Some(if m.outgoing { tr("You") } else { &m.sender_name }));
        who.set_xalign(0.0);
        who.set_ellipsize(gtk::pango::EllipsizeMode::End);
        who.add_css_class("caption-heading");
        who.add_css_class("dim-label");
        let card = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for class in ["bubble", "theirs", "shared-card"] {
            card.add_css_class(class);
        }
        card.append(&who);
        card.append(&row);
        card.upcast()
    }

    /// The messages of a tab in the order of time.
    fn in_time(&self, kind: Kind) -> Vec<Message> {
        let tab = self.tabs.iter().find(|tab| tab.kind == kind);
        tab.map(|tab| tab.messages.borrow().iter().rev().cloned().collect()).unwrap_or_default()
    }

    fn find(&self, id: &str) -> Option<(Kind, Message)> {
        self.tabs.iter().find_map(|tab| {
            let m = tab.messages.borrow().iter().find(|m| m.id == id).cloned()?;
            Some((tab.kind, m))
        })
    }

    fn play(&self, id: &str, from: f64) {
        let messages = self.in_time(Kind::Sounds);
        if let Some(track) = messages.iter().find(|m| m.id == id).and_then(Track::of) {
            self.context.player.play(track, Queue::after(&messages, id), from);
        }
    }

    /// Opens a picture or a video in the viewer, and a file with its
    /// application: once it is here, if the user still looks at this page.
    fn open(&self, id: &str) {
        let Some((kind, m)) = self.find(id) else { return };
        if kind == Kind::Looks {
            self.viewer.open(self.in_time(Kind::Looks), id);
            return;
        }
        let Content::Media(media) = &m.content else { return };
        if has_file(&m) {
            if let Some(path) = &media.path {
                viewer::launch(path, false, &self.root, &self.toast);
            }
            return;
        }
        let (client, weak, key) = (self.context.client.clone(), self.me.clone(), transfers::key_of(&m));
        glib::spawn_future_local(async move {
            let there = || weak.upgrade().filter(|this| this.root.is_mapped());
            let known = || there().is_none_or(|this| this.find(&key.2).is_some_and(|(_, m)| has_file(&m)));
            match transfers::bring(&client, &key, m.ts, known).await {
                Ok(message) => {
                    let Some(this) = there() else { return };
                    if let Some(m) = message {
                        this.messages(&key.0, &key.1, &[m]);
                    }
                    if this.find(&key.2).is_some_and(|(_, m)| has_file(&m)) {
                        this.open(&key.2);
                    }
                }
                Err(e) => {
                    if let Some(this) = weak.upgrade() {
                        audio::tell_failed_fetch(&this.toast, &e);
                    }
                }
            }
        });
    }

    /// Takes in what the service reported about messages.
    pub fn messages(&self, account: &str, chat: &str, messages: &[Message]) {
        if self.place.0 != account || self.place.1 != chat {
            return;
        }
        for (tab, m) in self.tabs.iter().flat_map(|tab| messages.iter().map(move |m| (tab, m))) {
            let what = change(&tab.messages.borrow(), m, tab.kind.has(m), tab.back.borrow().is_ended());
            match what {
                Change::Replace(at) => {
                    tab.remove(at);
                    tab.insert(at, &self.build(tab.kind, m));
                    tab.messages.borrow_mut()[at] = m.clone();
                }
                Change::Insert(at) => {
                    tab.insert(at, &self.build(tab.kind, m));
                    tab.messages.borrow_mut().insert(at, m.clone());
                    tab.pages.set_visible_child_name("items");
                }
                Change::Remove(at) => self.take_off(tab, at),
                Change::Nothing => {}
            }
        }
    }

    /// Files were deleted in bulk: what is shown of them is not here any
    /// more. A message that plays keeps its form until it is over.
    pub fn media_removed(&self) {
        for tab in &self.tabs {
            let gone: Vec<(usize, Message)> = {
                let (messages, with_file) = (tab.messages.borrow(), self.with_file.borrow());
                let lost = |m: &Message| {
                    with_file.contains(&m.id) && !has_file(m) && !self.context.player.holds(&transfers::key_of(m))
                };
                messages.iter().enumerate().filter(|(_, m)| lost(m)).map(|(at, m)| (at, m.clone())).collect()
            };
            for (at, m) in gone {
                tab.remove(at);
                tab.insert(at, &self.build(tab.kind, &m));
            }
        }
    }

    fn take_off(&self, tab: &Tab, at: usize) {
        tab.remove(at);
        tab.messages.borrow_mut().remove(at);
        if tab.messages.borrow().is_empty() && tab.back.borrow().is_ended() {
            tab.pages.set_visible_child_name("none");
        }
    }

    /// A message was deleted.
    pub fn forget(&self, id: &str) {
        for tab in &self.tabs {
            let at = tab.messages.borrow().iter().position(|m| m.id == id);
            if let Some(at) = at {
                self.take_off(tab, at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, ts: Timestamp, kind: MediaKind) -> Message {
        let content = Content::Media(Media { kind, ..Default::default() });
        Message { id: id.into(), ts, content, ..Default::default() }
    }

    #[test]
    fn every_kind_of_media_but_stickers_has_its_tab() {
        for (kind, tab) in [
            (MediaKind::Image, Some(Kind::Looks)),
            (MediaKind::Video, Some(Kind::Looks)),
            (MediaKind::File, Some(Kind::Files)),
            (MediaKind::Voice, Some(Kind::Sounds)),
            (MediaKind::Audio, Some(Kind::Sounds)),
            (MediaKind::Sticker, None),
        ] {
            let m = message("m", 1, kind);
            assert_eq!(TABS.into_iter().find(|tab| tab.has(&m)), tab, "{kind:?}");
        }
        assert!(!Kind::Looks.has(&Message { content: Content::Deleted, ..Default::default() }));
    }

    #[test]
    fn what_is_reported_goes_to_its_place_newest_first() {
        let list = [message("c", 30, MediaKind::File), message("local-1", 20, MediaKind::File), message("a", 10, MediaKind::File)];
        let new = |ts| message("n", ts, MediaKind::File);
        assert_eq!(change(&list, &new(40), true, false), Change::Insert(0));
        assert_eq!(change(&list, &new(15), true, false), Change::Insert(2));
        // Older than all of them: with its page, unless there is none.
        assert_eq!(change(&list, &new(5), true, false), Change::Nothing);
        assert_eq!(change(&list, &new(5), true, true), Change::Insert(3));
        assert_eq!(change(&[], &new(5), true, true), Change::Insert(0));
        // One that is there changed, was sent, or has nothing in it now.
        assert_eq!(change(&list, &message("a", 10, MediaKind::File), true, false), Change::Replace(2));
        let sent = Message { replaces: Some("local-1".into()), ..new(21) };
        assert_eq!(change(&list, &sent, true, false), Change::Replace(1));
        assert_eq!(change(&list, &message("c", 30, MediaKind::File), false, false), Change::Remove(0));
        assert_eq!(change(&list, &new(40), false, false), Change::Nothing);
    }
}
