//! The conversation page: message list, composer and voice recorder.

mod acts;
mod adding;
mod aside;
mod composer;
mod drafts;
mod faces;
pub mod head;
mod hold;
mod hover;
mod keeping;
mod linked;
mod menu;
mod places;
mod recording;
mod rows;
mod swipe;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::APP_ID;
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::paths::state_dir;

use crate::album;
use crate::appearance::Manner;
use crate::audio::{self, Player, Queue, Recorder, Track};
use crate::bubbles::{self, Action, Grouped, QuoteColor, Quoted};
use crate::chat_menu::{self, Span};
use crate::chat_search::ChatSearch;
use crate::client::Client;
use crate::empty_state::empty_state;
use crate::explain::explain;
use crate::i18n::{tr, trf};
use crate::previews::Previews;
use crate::shared_media::SharedMedia;
use crate::sticker_panel::StickerPanel;
use crate::toasts::{self, Repeatable, Toast};
use crate::transfers::{self, Key, Transfers, View};
use crate::viewer::{self, Viewer};
use crate::{fit, links, motion, pictures, stage};

use aside::{Aside, OnChat, OnChoice};
use composer::ReplyBar;
use drafts::Drafts;
use head::Head;
use hover::HoverBar;
use places::{NEAR_START, Places};
use recording::RecordRow;
use rows::{Hunt, PAGE, Put, Way};

/// Distance from the bottom, in pixels, within which new messages keep the
/// view pinned to the end.
const STICK_MARGIN: f64 = 80.0;
/// Rest between two pages of history, for the list to settle.
const SETTLE: Duration = Duration::from_millis(300);
/// The same while a message is looked for, which the user waits for.
const HUNT_SETTLE: Duration = Duration::from_millis(50);
/// Rest after a page of history failed, before another one is asked for.
const RETRY_PAUSE: Duration = Duration::from_secs(5);
/// Longest rest between two tries of a page nobody scrolled for.
const RETRY_LIMIT: Duration = Duration::from_secs(60);
/// How often such a page is asked for again by itself. Every try may reach
/// the network, or the user's phone: it is not asked without end.
const RETRY_TRIES: u32 = 5;
/// More messages than this that come at once are there without rising.
const RISE_AT_ONCE: usize = 3;
/// The list grows this soon after something came that it goes to smoothly.
const LANDS: Duration = Duration::from_millis(500);
/// The messages and the field are no wider than this.
const LIST_WIDTH: i32 = 860;
/// Holds what waits to be sent, in the folder with the state of the programs.
const DRAFTS: &str = "drafts-gtk.json";

/// A message whose text is being changed in the entry.
struct Editing {
    message: Message,
    /// What was being written before, which comes back afterwards.
    before: String,
}

/// Asks where to forward a message.
type ToForward = Rc<dyn Fn(Key)>;
/// Told of a chat, by account and id.
type OfChat = Rc<dyn Fn(&(String, String))>;

struct Item {
    msg: Message,
    /// Holds the optional day header and the bubble. That of a message shown
    /// in the bubble of another one is hidden.
    row: swipe::Row,
    /// What moves of it: the bubble, and not the day. It is the same one for as
    /// long as the row is, whichever bubble is in it.
    holder: adw::Bin,
    header: Option<gtk::Label>,
    bubble: Option<Bubble>,
    /// Whether the media's file was there when the bubble was built.
    has_file: bool,
    /// The message is another than when its bubble was built.
    stale: bool,
}

/// What a message is shown in, together with the rest of its album.
struct Bubble {
    widget: gtk::Widget,
    /// The ids of the messages in it.
    parts: Vec<String>,
    /// Where the face of who sent it goes, in a group.
    face: Option<adw::Bin>,
    /// The colour of what it quotes.
    quote: Option<QuoteColor>,
    /// What of it depends on those around it, unless it is a line.
    group: Option<Grouped>,
}

/// What the daemon reported while the first page of a chat was on its way.
enum Early {
    Messages(Vec<Message>),
    Removed(String),
}

#[derive(Default)]
struct State {
    chat: Option<Chat>,
    items: Vec<Item>,
    /// The daemon's store has older messages than the ones shown.
    store_more: bool,
    /// The network may have older messages than the store.
    net_more: bool,
    /// Nothing older is asked for: a page is on its way, or it is too early
    /// for the next one.
    loading: bool,
    /// Something is on its way now, and since when that is waited for.
    fetching: bool,
    waits_since: Option<Instant>,
    /// The last try to load messages failed.
    failed: bool,
    /// Counts the pages asked for: one that the user asks for does not wait
    /// for the rest after the one before.
    asked: u64,
    /// The first page is on its way; what the daemon reports waits in `early`.
    opening: bool,
    early: Vec<Early>,
    /// Failed tries in a row of the history asked for on opening the chat.
    history_tries: u32,
    /// Pages of the network in a row that brought nothing to an empty list.
    fruitless: u32,
    reply_to: Option<Message>,
    editing: Option<Editing>,
    recorder: Option<Recorder>,
    /// A finished recording that waits in the recorder row to be sent or
    /// discarded: one the daemon did not take, one that reached the limit, or
    /// one that was under way when the conversation was left.
    unsent: Option<OutgoingMedia>,
    /// A message to go to that is not loaded yet.
    target: Option<Hunt>,
    /// Received messages still to be counted, from the end, until the first
    /// one that is new, and the one that was found to be that so far.
    unread: u32,
    marked: Option<String>,
    /// Who is there, as far as the network tells.
    details: Option<ChatDetails>,
    /// The picture of the chat, and the file it came from.
    face: Option<(String, gdk::Texture)>,
    typing_sent: bool,
    typing_users: Vec<String>,
    recording_users: Vec<String>,
    /// The chat that was told of a recording, and when.
    recording_told: Option<((String, String), Instant)>,
    accounts: Vec<Account>,
    /// What was being written in the chats that were left, by account and
    /// chat. A chat can be left without the user asking for it, when a
    /// notification or a call brings another one up.
    drafts: Drafts,
    /// The chats that got another id, and which: something may still be on
    /// its way to one of them. A chat that is opened under an old id is
    /// another one.
    moved: HashMap<(String, String), (String, String)>,
    /// Bumped every time the chat is loaded so late replies are dropped.
    generation: u64,
}

impl State {
    fn oldest(&self) -> Option<Timestamp> {
        self.items.first().map(|i| i.msg.ts)
    }

    fn messages(&self) -> Vec<&Message> {
        self.items.iter().map(|i| &i.msg).collect()
    }

    /// Where the message is that the strip goes over, if it is here.
    fn marked_at(&self) -> Option<usize> {
        let id = self.marked.as_ref()?;
        self.items.iter().position(|item| item.msg.id == *id)
    }

    /// The id that a chat has now, given one it had.
    fn called_now(&self, key: &(String, String)) -> (String, String) {
        let mut key = key;
        while let Some(now) = self.moved.get(key) {
            key = now;
        }
        key.clone()
    }

    /// The chat `old` is this one from now on, with what was being written in
    /// it, answered and changed. When its messages are on screen, returns what
    /// waited in either of the two and goes in the entry now.
    fn renamed(&mut self, old: &str, chat: &Chat) -> Option<drafts::Draft> {
        let key = |id: &str| (chat.account.clone(), id.to_string());
        let (before, now) = (key(old), key(&chat.id));
        self.moved.remove(&now);
        self.moved.insert(before.clone(), now.clone());
        self.drafts.renamed(&before, &now);
        let shown = self.chat.as_ref().map(|c| (c.account.clone(), c.id.clone()));
        if shown.as_ref() == Some(&before) {
            self.chat = Some(chat.clone());
            let about = self.reply_to.iter_mut().chain(self.editing.iter_mut().map(|editing| &mut editing.message));
            about.for_each(|m| m.chat = now.1.clone());
            if let Some((told, _)) = self.recording_told.as_mut() {
                *told = now.clone();
            }
        } else if shown.as_ref() != Some(&now) {
            return None;
        }
        // The two may have been told of as two, and what was left in the one
        // that is not open would never be seen again.
        let mut left = self.drafts.take(&now).unwrap_or_default();
        if let Some(editing) = self.editing.as_mut() {
            // While a message is being changed the entry has its text.
            editing.before = unsent_first(&left.text, &editing.before);
            left = drafts::Draft { recording: left.recording.take(), ..Default::default() };
        }
        Some(left)
    }

    /// Whether the bubble of these items shows them all as they are now.
    fn is_drawn(&self, run: &std::ops::Range<usize>) -> bool {
        let items = &self.items[run.clone()];
        let Some(bubble) = &items[0].bubble else { return false };
        bubble.parts.iter().eq(items.iter().map(|i| &i.msg.id))
            && items.iter().all(|i| !i.stale)
            && items[1..].iter().all(|i| i.bubble.is_none())
    }
}

/// Whether the end of what is scrolled is in view, or close to it.
fn is_at_end(adjustment: &gtk::Adjustment) -> bool {
    adjustment.value() + adjustment.page_size() >= adjustment.upper() - STICK_MARGIN
}

/// How long to rest after the history asked for on opening a chat failed
/// for the `tries`-th time in a row: longer every time, up to a limit.
fn retry_pause(tries: u32) -> Duration {
    RETRY_PAUSE.saturating_mul(1 << tries.saturating_sub(1).min(8)).min(RETRY_LIMIT)
}

/// The text of an entry after a message that could not be sent is put
/// back in it: the message, and after it what was written since.
fn unsent_first(unsent: &str, written: &str) -> String {
    match (unsent.trim().is_empty(), written.trim().is_empty()) {
        (true, false) => written.to_string(),
        (_, true) => unsent.to_string(),
        (false, false) => format!("{unsent}\n{written}"),
    }
}

/// Whether two messages are the same one, told of under another id when its
/// chat changed its own.
fn is_same(a: &Message, b: &Message) -> bool {
    a.id == b.id || (a.ts, a.order, &a.sender, &a.content) == (b.ts, b.order, &b.sender, &b.content)
}

/// Calls go to one person: the networks that have them do not place them
/// in groups or channels.
fn can_call(account: Option<&Account>, chat: &Chat) -> bool {
    account.is_some_and(|a| a.calls) && chat.kind == ChatKind::Direct
}

pub struct ChatView {
    pub page: adw::NavigationPage,
    /// The conversation, and beside it the page about the chat where there is
    /// room for both.
    panes: adw::OverlaySplitView,
    side: adw::Bin,
    /// The messages, and what is opened over them.
    pages: adw::NavigationView,
    messages_page: adw::NavigationPage,
    stack: gtk::Stack,
    view: adw::ToolbarView,
    header: adw::HeaderBar,
    head: Head,
    /// Its field takes the place of the head.
    search: Rc<ChatSearch>,
    leave_search: gtk::Button,
    /// The messages, or what was found in them.
    body: gtk::Stack,
    /// The messages, with what lies over them.
    over: gtk::Overlay,
    places: Places,
    /// The circle beside a message that is pulled to be answered.
    reply_mark: gtk::Image,
    /// What is done most with the message under the pointer.
    hover: HoverBar,
    drop_frame: gtk::Box,
    drop_label: gtk::Label,
    call_voice: gtk::Button,
    call_video: gtk::Button,
    /// Whether this chat can be called.
    calls: Cell<bool>,
    more: gtk::MenuButton,
    /// What the menu has now.
    offers: Cell<Option<menu::Offers>>,
    keep_media: gio::SimpleAction,
    scroller: gtk::ScrolledWindow,
    /// All that is scrolled, and the messages in it.
    canvas: adw::Clamp,
    list: gtk::Box,
    /// Under the last message, somebody who is writing.
    writing: adw::Bin,
    glide: Rc<motion::Glide>,
    /// Something came at the end a moment ago, and the list glides there.
    smooth: Cell<Option<Instant>>,
    entry: gtk::TextView,
    action: gtk::Button,
    composer: gtk::Stack,
    /// All there is to write with, and what is there instead once a group was
    /// left.
    bottom: adw::Clamp,
    left: gtk::Label,
    record: RecordRow,
    reply_bar: ReplyBar,
    attach: gtk::Button,
    /// Whether Enter sends, as the user wants it.
    enter: Cell<EnterSends>,
    sticker_toggle: gtk::ToggleButton,
    sticker_reveal: gtk::Revealer,
    stickers: Rc<StickerPanel>,
    client: Client,
    player: Rc<Player>,
    transfers: Rc<Transfers>,
    viewer: Rc<Viewer>,
    /// The page with the media of this chat, while it is open.
    shared: RefCell<Option<Rc<SharedMedia>>>,
    /// The page about this chat, while it is open.
    aside: RefCell<Option<Aside>>,
    /// What was opened from it over all the rest, for as long as it is there.
    sheet: glib::WeakRef<adw::Dialog>,
    /// Whether the user wants it beside the conversation, and whether the
    /// window has room for that.
    pane: Cell<bool>,
    very_wide: Cell<bool>,
    /// Counts the times that was asked who is there.
    asked_details: Cell<u64>,
    /// The pictures of those who are there that were read so far, by their
    /// file.
    faces: RefCell<HashMap<String, Option<gdk::Texture>>>,
    /// What the links look like, and counts the times that those on screen
    /// were to be looked at.
    previews: Rc<RefCell<Previews>>,
    looks: Cell<u64>,
    /// How the user wants the bubbles.
    manner: Cell<Manner>,
    /// Lets the user choose where to forward a message.
    on_forward: RefCell<Option<ToForward>>,
    /// Told when what waits to be sent in a chat is another.
    on_draft: RefCell<Option<OfChat>>,
    /// Does something with the chat, and opens another one.
    on_choice: RefCell<Option<OnChoice>>,
    on_chat: RefCell<Option<OnChat>>,
    /// When something in the entry changed last that is in no file yet.
    changed: Cell<Option<Instant>>,
    toast: Toast,
    /// Tells of something that can be tried once more.
    repeatable: Repeatable,
    state: RefCell<State>,
    /// Counts the files opened, so that one that comes late does not open
    /// over something else.
    opened: Cell<u64>,
    /// Least width the messages asked for at the last look.
    least: Cell<i32>,
    stick: Cell<bool>,
    /// Height of the list before something changed above what is on screen.
    prepend_from: Cell<Option<f64>>,
    /// Counts those times.
    held: Cell<u64>,
    /// Movements of the list that are about to happen.
    moving: Cell<u32>,
    /// Set while the program itself puts text in the entry.
    filling: Cell<bool>,
    me: Weak<ChatView>,
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.set_valign(gtk::Align::End);
    button
}

/// Brings what has the focus into view, for who goes through the messages with
/// the keyboard. The viewport does that by itself, but also when the focus goes
/// from a message to what lies over the conversation, like the viewer or a
/// menu: it then scrolls to where that is, and the messages jump.
fn follow_focus(scroller: &gtk::ScrolledWindow) {
    let Some(viewport) = scroller.child().and_downcast::<gtk::Viewport>() else { return };
    viewport.set_scroll_to_focus(false);
    let heard: RefCell<Option<(glib::WeakRef<gtk::Window>, glib::SignalHandlerId)>> = RefCell::default();
    viewport.connect_root_notify(move |viewport| {
        if let Some((window, id)) = heard.take()
            && let Some(window) = window.upgrade()
        {
            window.disconnect(id);
        }
        let Some(window) = viewport.root().and_downcast::<gtk::Window>() else { return };
        let weak = viewport.downgrade();
        let id = window.connect_focus_widget_notify(move |window| {
            let Some(viewport) = weak.upgrade() else { return };
            if let Some(focused) = gtk::prelude::GtkWindowExt::focus(window).filter(|focused| focused.is_ancestor(&viewport)) {
                viewport.scroll_to(&focused, None);
            }
        });
        heard.replace(Some((window.downgrade(), id)));
    });
}

impl ChatView {
    /// `toasts` is put around the messages, above the composer; `toast` shows
    /// a text there.
    pub fn new(
        client: Client,
        player: Rc<Player>,
        transfers: Rc<Transfers>,
        viewer: Rc<Viewer>,
        toasts: &adw::ToastOverlay,
        toast: Toast,
    ) -> Rc<ChatView> {
        let head = Head::new();
        let header = adw::HeaderBar::new();
        // It begins where the buttons end. A title would be in the middle.
        header.pack_start(&head.root);
        header.set_show_title(false);
        let call_voice = icon_button("call-start-symbolic", tr("Voice call"));
        let call_video = icon_button("camera-video-symbolic", tr("Video call"));
        let more = gtk::MenuButton::new();
        more.set_icon_name("view-more-symbolic");
        more.set_tooltip_text(Some(tr("Menu")));
        header.pack_end(&more);
        header.pack_end(&call_voice);
        header.pack_end(&call_video);

        // Each row has the room above it that goes with who sent it.
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let places = Places::new();
        let whole = gtk::Box::new(gtk::Orientation::Vertical, 0);
        whole.set_margin_top(8);
        whole.set_margin_bottom(8);
        whole.set_margin_start(8);
        whole.set_margin_end(8);
        whole.set_valign(gtk::Align::End);
        let writing = adw::Bin::new();
        writing.set_visible(false);
        whole.append(&places.begins);
        whole.append(&list);
        whole.append(&writing);
        let canvas = adw::Clamp::new();
        canvas.set_maximum_size(LIST_WIDTH);
        canvas.set_child(Some(&whole));
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&canvas));
        scroller.add_css_class("chat-background");
        follow_focus(&scroller);
        let over = gtk::Overlay::new();
        over.set_child(Some(&scroller));
        let reply_mark = swipe::mark();
        over.add_overlay(&reply_mark);
        let hover = HoverBar::new();
        over.add_overlay(&hover.root);
        places.lie_over(&over);
        let drop_label = gtk::Label::new(None);
        drop_label.set_wrap(true);
        drop_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        drop_label.set_justify(gtk::Justification::Center);
        drop_label.set_hexpand(true);
        drop_label.add_css_class("title-4");
        let drop_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        drop_frame.append(&drop_label);
        drop_frame.add_css_class("drop-frame");
        drop_frame.set_can_target(false);
        drop_frame.set_visible(false);
        let body = gtk::Stack::new();
        let framed = gtk::Overlay::new();
        framed.set_child(Some(&body));
        framed.add_overlay(&drop_frame);
        toasts.set_child(Some(&framed));

        // The composer: a field in one piece, with what is answered on top and
        // either the text or the recorder under it, and at its right the button
        // that records and sends. That one stays where it is while the rest
        // changes: a finger may be on it.
        let reply_bar = ReplyBar::new();
        let sticker_toggle = gtk::ToggleButton::new();
        sticker_toggle.set_icon_name("confluence-sticker-symbolic");
        sticker_toggle.set_tooltip_text(Some(tr("Stickers")));
        composer::side(&sticker_toggle);
        let (field, entry) = composer::field();
        let attach = icon_button("mail-attachment-symbolic", tr("Attach a file"));
        composer::side(&attach);
        let text_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        text_row.append(&sticker_toggle);
        text_row.append(&field);
        text_row.append(&attach);
        let record = RecordRow::new();

        let composer = gtk::Stack::new();
        composer.set_vhomogeneous(false);
        composer.set_hhomogeneous(false);
        composer.set_transition_type(gtk::StackTransitionType::Crossfade);
        composer.set_transition_duration(motion::QUICK);
        composer.set_valign(gtk::Align::End);
        composer.add_named(&text_row, Some("text"));
        composer.add_named(&record.root, Some("record"));
        let pill = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pill.add_css_class("composer-pill");
        pill.set_hexpand(true);
        pill.set_valign(gtk::Align::End);
        pill.append(&reply_bar.root);
        pill.append(&composer);
        let action = icon_button("audio-input-microphone-symbolic", tr("Record a voice message"));
        for class in ["circular", "suggested-action", "action"] {
            action.add_css_class(class);
        }
        action.set_focus_on_click(false);
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        holder.set_valign(gtk::Align::End);
        holder.append(&action);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&pill);
        row.append(&holder);
        let lock = adw::Clamp::new();
        lock.set_maximum_size(LIST_WIDTH);
        lock.set_child(Some(&record.lock));
        lock.set_valign(gtk::Align::End);
        lock.set_can_target(false);
        over.add_overlay(&lock);
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bottom.add_css_class("composer");
        bottom.append(&row);
        let sticker_reveal = gtk::Revealer::new();
        sticker_reveal.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        sticker_reveal.set_transition_duration(motion::NORMAL);
        bottom.append(&sticker_reveal);
        let bottom_clamp = adw::Clamp::new();
        bottom_clamp.set_maximum_size(LIST_WIDTH);
        bottom_clamp.set_child(Some(&bottom));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(toasts));
        view.add_bottom_bar(&bottom_clamp);
        let left = gtk::Label::new(Some(tr("You left this group")));
        left.set_wrap(true);
        left.set_justify(gtk::Justification::Center);
        left.set_visible(false);
        for class in ["left-group", "dim-label"] {
            left.add_css_class(class);
        }
        view.add_bottom_bar(&left);

        // Shown in the wide layout while no chat is selected.
        let placeholder = adw::ToolbarView::new();
        let placeholder_header = adw::HeaderBar::new();
        placeholder_header.set_show_title(false);
        placeholder.add_top_bar(&placeholder_header);
        let icon = format!("{APP_ID}-symbolic");
        placeholder.set_content(Some(&empty_state(&icon, tr("Choose a chat to start"), Some(tr("Ctrl+K to search")))));
        let stack = gtk::Stack::new();
        stack.add_named(&placeholder, Some("empty"));
        stack.add_named(&view, Some("chat"));
        let messages_page = adw::NavigationPage::new(&stack, tr("Chats"));
        let pages = adw::NavigationView::new();
        pages.add(&messages_page);
        let side = adw::Bin::new();
        let panes = adw::OverlaySplitView::new();
        panes.set_sidebar_position(gtk::PackType::End);
        panes.set_min_sidebar_width(f64::from(aside::PANE));
        panes.set_max_sidebar_width(f64::from(aside::PANE));
        panes.set_sidebar_width_unit(adw::LengthUnit::Px);
        // It comes and goes with the header, and not under the finger that pulls
        // a message.
        panes.set_enable_show_gesture(false);
        panes.set_enable_hide_gesture(false);
        panes.set_show_sidebar(false);
        panes.set_sidebar(Some(&side));
        panes.set_content(Some(&pages));
        let page = adw::NavigationPage::new(&panes, tr("Chats"));
        page.set_tag(Some("chat"));
        let show_media = gio::SimpleAction::new("media", None);
        let show_search = gio::SimpleAction::new("search", None);
        let keep_media = gio::SimpleAction::new_stateful("keep-media", None, &false.to_variant());
        let mute = gio::SimpleAction::new("mute", Some(&i32::static_variant_type()));
        let unmute = gio::SimpleAction::new("unmute", None);
        let show_details = gio::SimpleAction::new("details", None);
        let actions = gio::SimpleActionGroup::new();
        for action in [&show_media, &show_search, &keep_media, &mute, &unmute, &show_details] {
            actions.add_action(action);
        }
        page.insert_action_group("chat", Some(&actions));

        // The panel is built before the view it reports to exists.
        let stickers = {
            let pick_target: Rc<RefCell<Weak<ChatView>>> = Rc::new(RefCell::new(Weak::new()));
            let target = pick_target.clone();
            let panel = StickerPanel::new(
                client.clone(),
                toast.clone(),
                toasts::undoable(toasts, toasts::USUAL),
                Rc::new(move |sticker| {
                    if let Some(view) = target.borrow().upgrade() {
                        view.send_sticker(sticker);
                    }
                }),
                {
                    let target = pick_target.clone();
                    move |emoji| {
                        if let Some(view) = target.borrow().upgrade() {
                            view.write_emoji(emoji);
                        }
                    }
                },
            );
            (panel, pick_target)
        };
        let (stickers, pick_target) = stickers;
        sticker_reveal.set_child(Some(&stickers.root));
        let target = pick_target.clone();
        let search = ChatSearch::new(client.clone(), toast.clone(), move |id| {
            if let Some(view) = target.borrow().upgrade() {
                view.scroll_to(id);
            }
        });
        body.add_named(&over, Some("messages"));
        body.add_named(&search.root, Some("search"));
        let leave_search = gtk::Button::from_icon_name("window-close-symbolic");
        leave_search.set_tooltip_text(Some(tr("Close")));
        leave_search.set_visible(false);
        header.pack_end(&leave_search);
        header.set_centering_policy(adw::CenteringPolicy::Loose);
        header.set_title_widget(Some(&search.entry));

        let this = Rc::new_cyclic(|me| ChatView {
            page,
            panes,
            side,
            pages,
            messages_page,
            stack,
            view,
            header,
            head,
            search,
            leave_search,
            body,
            over,
            places,
            reply_mark,
            hover,
            drop_frame,
            drop_label,
            call_voice,
            call_video,
            calls: Cell::new(false),
            more,
            offers: Cell::new(None),
            keep_media,
            scroller,
            canvas,
            list,
            writing,
            glide: motion::Glide::new(),
            smooth: Cell::new(None),
            entry,
            action,
            composer,
            bottom: bottom_clamp,
            left,
            record,
            reply_bar,
            attach,
            enter: Cell::default(),
            sticker_toggle,
            sticker_reveal,
            stickers,
            client,
            player,
            transfers,
            viewer,
            shared: RefCell::new(None),
            aside: RefCell::new(None),
            sheet: glib::WeakRef::new(),
            pane: Cell::new(false),
            very_wide: Cell::new(false),
            asked_details: Cell::new(0),
            faces: RefCell::default(),
            previews: Rc::default(),
            looks: Cell::new(0),
            manner: Cell::default(),
            on_forward: RefCell::new(None),
            on_draft: RefCell::new(None),
            on_choice: RefCell::new(None),
            on_chat: RefCell::new(None),
            changed: Cell::new(None),
            toast,
            repeatable: toasts::repeatable(toasts, toasts::USUAL, None),
            state: RefCell::new(State { drafts: Drafts::read(state_dir().join(DRAFTS)), ..Default::default() }),
            opened: Cell::new(0),
            least: Cell::new(0),
            stick: Cell::new(true),
            prepend_from: Cell::new(None),
            held: Cell::new(0),
            moving: Cell::new(0),
            filling: Cell::new(false),
            me: me.clone(),
        });

        *pick_target.borrow_mut() = this.me.clone();
        let weak = this.me.clone();
        this.sticker_toggle.connect_toggled(move |toggle| {
            let Some(this) = weak.upgrade() else { return };
            let open = toggle.is_active();
            this.sticker_reveal.set_reveal_child(open);
            motion::swap_icon(toggle, if open { "input-keyboard-symbolic" } else { "confluence-sticker-symbolic" });
            if open {
                this.stickers.ensure_loaded();
                // Takes the focus off the entry so an on-screen keyboard
                // makes room for the panel.
                toggle.grab_focus();
            }
        });
        let weak = this.me.clone();
        this.stickers.on_stop(move || {
            if let Some(this) = weak.upgrade() {
                this.leave_stickers();
            }
        });
        // The panel is closed before the conversation is left.
        let keys = gtk::EventControllerKey::new();
        let weak = this.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let is_back = match key {
                gdk::Key::Escape | gdk::Key::Back => true,
                gdk::Key::Left | gdk::Key::KP_Left => modifiers.contains(gdk::ModifierType::ALT_MASK),
                _ => false,
            };
            let leaves = |this: &Rc<ChatView>| {
                is_back && this.leave_stickers() || key == gdk::Key::Escape && this.leave_one()
            };
            glib::Propagation::from(weak.upgrade().as_ref().is_some_and(leaves))
        });
        this.view.add_controller(keys);
        // On a phone the way back is the arrow of the header, which leaves by
        // itself unless this takes the touch.
        let arrow = gtk::GestureClick::new();
        arrow.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = this.me.clone();
        arrow.connect_pressed(move |gesture, _, x, y| {
            let Some(this) = weak.upgrade().filter(|this| this.sticker_toggle.is_active()) else { return };
            let touched = this.header.pick(x, y, gtk::PickFlags::DEFAULT);
            let back = glib::Type::from_name("AdwBackButton").and_then(|back| touched?.ancestor(back));
            if back.is_some() {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                this.leave_stickers();
            }
        });
        this.header.add_controller(arrow);
        // Only when it is the user who goes back to the keyboard.
        let weak = this.me.clone();
        this.sticker_toggle.connect_clicked(move |toggle| {
            if let Some(this) = weak.upgrade().filter(|_| !toggle.is_active()) {
                this.go_to_entry();
            }
        });
        let weak = this.me.clone();
        this.action.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            if this.recording_look().is_some() {
                this.stop_recording(true);
            } else if this.state.borrow().editing.is_some() || !this.text().trim().is_empty() {
                this.send_text();
            } else {
                // From the keyboard: a finger or a mouse holds it.
                this.start_recording();
            }
        });
        this.listen_to_holding(&holder);
        this.listen_to_recorder();
        let weak = this.me.clone();
        this.entry.buffer().connect_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.text_changed();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = this.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            let enter = key == gdk::Key::Return || key == gdk::Key::KP_Enter;
            if enter && composer::enter_sends(this.enter.get(), fit::is_wide(), modifiers) {
                this.send_text();
                return glib::Propagation::Stop;
            }
            let up = matches!(key, gdk::Key::Up | gdk::Key::KP_Up);
            if up && composer::edits_last(modifiers, &this.text()) && !this.reply_bar.is_shown() {
                return this.edit_last().into();
            }
            glib::Propagation::Proceed
        });
        this.entry.add_controller(keys);

        let weak = this.me.clone();
        this.attach.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.attach(button);
            }
        });
        this.take_files();
        let weak = this.me.clone();
        this.reply_bar.close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.leave_bar();
            }
        });
        let weak = this.me.clone();
        this.leave_search.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop_search();
            }
        });
        let weak = this.me.clone();
        this.search.entry.connect_stop_search(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop_search();
            }
        });
        let weak = this.me.clone();
        show_search.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.start_search();
            }
        });
        let weak = this.me.clone();
        show_media.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.open_shared();
            }
        });
        let weak = this.me.clone();
        show_details.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.turn_aside();
            }
        });
        let weak = this.me.clone();
        this.pages.connect_popped(move |_, page| {
            if let Some(this) = weak.upgrade() {
                this.popped(page);
            }
        });
        let weak = this.me.clone();
        mute.connect_activate(move |_, span| {
            let span = span.and_then(|span| span.get::<i32>()).and_then(|at| Span::ALL.get(at as usize).copied());
            if let (Some(this), Some(span)) = (weak.upgrade(), span) {
                this.mute(Some(span));
            }
        });
        let weak = this.me.clone();
        unmute.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.mute(None);
            }
        });
        let weak = this.me.clone();
        this.places.failed.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.try_again();
            }
        });
        let weak = this.me.clone();
        this.places.button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.go_to_end();
            }
        });
        this.listen_to_swipes();
        this.listen_to_pointer();
        // While the messages are being laid out nothing else can change.
        let weak = this.me.clone();
        this.scroller.hadjustment().connect_page_size_notify(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = weak.upgrade() {
                    this.dress_attach();
                }
            });
        });
        for (button, video) in [(&this.call_voice, false), (&this.call_video, true)] {
            let weak = this.me.clone();
            button.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                let Some((account, chat)) = this.key() else { return };
                let action = CallAction::Start { chat, video };
                this.ask(Request::Call { account, action }, "Could not start the call");
            });
        }

        let weak = this.me.clone();
        this.keep_media.connect_activate(move |action, _| {
            let Some(this) = weak.upgrade() else { return };
            let Some((account, chat)) = this.key() else { return };
            let keep = !action.state().and_then(|state| state.get::<bool>()).unwrap_or(false);
            // The mark changes when the daemon says that the chat did.
            this.ask(Request::SetChatKeepMedia { account, chat, keep }, "Could not change the chat");
        });

        let adjustment = this.scroller.vadjustment();
        let weak = this.me.clone();
        adjustment.connect_value_changed(move |adj| {
            stage::moved();
            let Some(this) = weak.upgrade() else { return };
            // On its way to the end, the end is where it is.
            if !this.glide.is_own() {
                this.stick.set(is_at_end(adj));
            }
            this.look_at_end();
            // Only when it is the user who goes elsewhere.
            if this.moving.get() == 0 && !this.stick.get() {
                this.show_date();
            }
            // Only a list taller than the view can be scrolled towards its start.
            if adj.value() < NEAR_START && adj.upper() > adj.page_size() {
                this.load_older(true);
            }
            if this.state.borrow().failed {
                this.say();
            }
            this.look_at_links();
        });
        let weak = this.me.clone();
        adjustment.connect_changed(move |adj| {
            stage::moved();
            let Some(this) = weak.upgrade() else { return };
            this.look_at_width();
            this.look_at_end();
            this.look_at_links();
            let before = this.prepend_from.take();
            // This runs while the list is being laid out, when a new position
            // is not applied to what is on screen; move right after instead.
            let to = if this.stick.get() {
                // At the end, the end is what stays in view however the list grew.
                None
            } else if let Some(before) = before {
                // Older messages grew the list upwards: stay on the same message.
                Some(adj.value() + (adj.upper() - before))
            } else {
                return;
            };
            this.moving.set(this.moving.get() + 1);
            let (adj, weak) = (adj.clone(), weak.clone());
            glib::idle_add_local_once(move || {
                let Some(this) = weak.upgrade() else { return };
                if let Some(to) = to {
                    adj.set_value(to);
                } else {
                    // Whatever moved it since then, that is where it is to be.
                    this.stick.set(true);
                    this.look_at_end();
                    // One that is on its way goes on, to where the end is now.
                    let smooth = this.smooth.take().is_some_and(|since| since.elapsed() < LANDS) || this.glide.is_running();
                    this.glide.to_end(&this.scroller, smooth);
                }
                this.moving.set(this.moving.get() - 1);
            });
        });
        this
    }

    pub fn key(&self) -> Option<(String, String)> {
        self.state.borrow().chat.as_ref().map(|c| (c.account.clone(), c.id.clone()))
    }

    fn is_current(&self, account: &str, chat: &str) -> bool {
        self.state.borrow().chat.as_ref().is_some_and(|c| c.account == account && c.id == chat)
    }

    /// The same of a chat that something was asked for a moment ago, when it
    /// may have had another id.
    fn is_still_current(&self, key: &(String, String)) -> bool {
        self.key().is_some_and(|now| now == self.state.borrow().called_now(key))
    }

    fn text(&self) -> String {
        let buffer = self.entry.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    }

    /// The picture of the chat, read once.
    fn face(&self) -> Option<gdk::Texture> {
        let mut st = self.state.borrow_mut();
        let path = st.chat.as_ref().filter(|c| c.kind == ChatKind::Direct).and_then(|c| c.avatar.clone())?;
        if st.face.as_ref().is_none_or(|(of, _)| *of != path) {
            st.face = gdk::Texture::from_filename(&path).ok().map(|face| (path, face));
        }
        st.face.as_ref().map(|(_, face)| face.clone())
    }

    fn context(&self) -> Rc<bubbles::Context> {
        let weak = self.me.clone();
        let looks = self.me.clone();
        let kind = self.state.borrow().chat.as_ref().map(|c| c.kind);
        Rc::new(bubbles::Context {
            client: self.client.clone(),
            player: self.player.clone(),
            transfers: self.transfers.clone(),
            avatar: self.face(),
            group: kind.is_some_and(|kind| kind != ChatKind::Direct),
            // In a channel all comes from the same one, which the header shows.
            faces: kind == Some(ChatKind::Group),
            tails: self.manner.get().tails,
            face_of: Rc::new(move |sender| looks.upgrade()?.picture_of(sender)),
            previews: self.previews.clone(),
            accounts: self.state.borrow().accounts.clone(),
            on_action: Rc::new(move |action| {
                let Some(this) = weak.upgrade() else { return };
                match action {
                    Action::Menu { message, x, y } => this.show_menu(&message, (x, y)),
                    Action::Retry(id) => this.resend(&id, false),
                    Action::Quoted(id) => this.scroll_to(&id),
                    Action::Play { message, from } => this.play(&message, from),
                    Action::Open(id) => this.open_media(&id),
                    Action::Look(id) => this.look_at_media(&id),
                    Action::Unreadable(id) => this.unreadable(&id),
                    Action::React { message, emoji } => this.react_to(&message, &emoji),
                    Action::Link(link) => links::open(&link, &this.page, &this.toast),
                }
            }),
        })
    }

    /// Plays a message, and after a voice message those that came later.
    fn play(&self, id: &str, from: f64) {
        let found = {
            let st = self.state.borrow();
            let messages = || st.items.iter().map(|i| &i.msg);
            let track = messages().find(|m| m.id == id).and_then(Track::of);
            track.map(|track| (track, Queue::after(messages(), id)))
        };
        if let Some((track, queue)) = found {
            self.player.play(track, queue, from);
        }
    }

    fn message(&self, id: &str) -> Option<Message> {
        self.state.borrow().items.iter().find(|i| i.msg.id == id).map(|i| i.msg.clone())
    }

    /// Shows the picture of a message over the window, and from there the
    /// others of the conversation. One that is not here comes there.
    fn look_at_media(&self, id: &str) {
        let messages: Vec<Message> = self.state.borrow().messages().into_iter().cloned().collect();
        self.viewer.open(messages, id);
    }

    /// Opens the media of a message. One that is not here is asked for; a
    /// video and a file then open by themselves, once, unless the user went
    /// elsewhere meanwhile.
    fn open_media(&self, id: &str) {
        let Some(m) = self.message(id) else { return };
        let Content::Media(media) = &m.content else { return };
        self.opened.set(self.opened.get() + 1);
        let key = transfers::key_of(&m);
        let looks = matches!(media.kind, MediaKind::Image | MediaKind::Video);
        if self.transfers.view(&key, media) == View::Here {
            let Some(path) = media.path.clone() else { return };
            if looks && !pictures::is_refused(&path) {
                self.look_at_media(id);
            } else {
                viewer::launch(&path, false, &self.page, &self.toast);
            }
            return;
        }
        let opens = matches!(media.kind, MediaKind::Video | MediaKind::File);
        let turn = self.opened.get();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            // The view, for as long as the file is to be opened in it.
            let there = || {
                let this = weak.upgrade().filter(|_| opens)?;
                let looks_on = this.is_current(&key.0, &key.1) && this.list.is_mapped() && this.opened.get() == turn;
                looks_on.then_some(this)
            };
            let known = || there().is_none_or(|this| this.message(&key.2).is_some_and(|m| bubbles::has_file(&m)));
            match transfers::bring(&client, &key, m.ts, known).await {
                Ok(message) => {
                    let Some(this) = there() else { return };
                    if let Some(m) = message {
                        this.messages(&key.0, &key.1, vec![m]);
                    }
                    this.transfers.arrived(&key);
                    if this.message(&key.2).is_some_and(|m| bubbles::has_file(&m)) {
                        this.open_media(&key.2);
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

    /// Shows as a file a picture that cannot be drawn.
    fn unreadable(&self, id: &str) {
        let Some(m) = self.message(id) else { return };
        let Content::Media(Media { path: Some(path), .. }) = &m.content else { return };
        log::info!("[ui] a picture cannot be drawn and is shown as a file");
        pictures::refuse(path);
        for item in self.state.borrow_mut().items.iter_mut().filter(|i| i.msg.id == id) {
            item.stale = true;
        }
        self.draw();
    }

    /// Gives a new bubble to every message that is another by now, and one to
    /// all the messages of an album, in the row of the first.
    fn draw(&self) {
        let runs: Vec<_> = {
            let st = self.state.borrow();
            album::runs(&st.messages()).into_iter().filter(|run| !st.is_drawn(run)).collect()
        };
        if runs.is_empty() {
            self.fix_groups();
            self.fix_faces();
            self.fix_quotes();
            return self.fix_strip();
        }
        let ctx = self.context();
        let bubbles: Vec<bubbles::Shown> = {
            let st = self.state.borrow();
            let all = st.messages();
            let build = |run: &std::ops::Range<usize>| {
                let parts = &all[run.clone()];
                bubbles::build(parts, &ctx, &self.quoted_by(parts, &all))
            };
            runs.iter().map(build).collect()
        };
        for (run, bubble) in runs.into_iter().zip(bubbles) {
            let first = run.start;
            self.hold_above(&self.state.borrow().items[first].row);
            let mut st = self.state.borrow_mut();
            let parts = st.items[run.clone()].iter().map(|i| i.msg.id.clone()).collect();
            let bubbles::Shown { widget, face, quote, group } = bubble;
            let before = st.items[first].bubble.as_ref().and_then(|bubble| bubble.group.as_ref());
            if let (Some(group), Some(before)) = (&group, before) {
                group.follows(before);
            }
            for (at, item) in st.items[run].iter_mut().enumerate() {
                item.bubble = None;
                item.holder.set_child(gtk::Widget::NONE);
                item.row.set_visible(at == 0);
                item.has_file = bubbles::has_file(&item.msg);
                item.stale = false;
            }
            st.items[first].holder.set_child(Some(&widget));
            st.items[first].bubble = Some(Bubble { widget, parts, face, quote, group });
        }
        self.fix_groups();
        self.fix_faces();
        self.fix_quotes();
        self.fix_strip();
        self.look_at_links();
    }

    /// The message that one of these answers, among all that are here, and who
    /// wrote it.
    fn quoted_by<'a>(&self, parts: &[&Message], all: &[&'a Message]) -> Quoted<'a> {
        let Some(answer) = parts.iter().find(|m| m.reply_to.is_some()) else { return Quoted::default() };
        let message = all.iter().find(|m| Some(&m.id) == answer.reply_to.as_ref()).copied();
        let sender = match (message, &answer.reply) {
            (Some(m), _) => (!m.outgoing).then(|| m.sender.clone()),
            (None, Some(reply)) => self.sender_named(&reply.sender_name),
            (None, None) => None,
        };
        Quoted { message, sender }
    }

    /// Keeps what is on screen where it is when a row above it is about to
    /// change its height.
    fn hold_above(&self, row: &swipe::Row) {
        let top = self.place_in(row).map(|place| place.y() as f64);
        if row.is_mapped() && top.is_some_and(|top| top < self.scroller.vadjustment().value()) {
            self.hold_place();
        }
    }

    /// Whether what comes after these items goes above everything on screen:
    /// the last of them that has a place ends there, or none has one. What goes
    /// further down moves only what is under it.
    fn is_out_above(&self, items: &[Item]) -> bool {
        let place = |item: &Item| self.place_in(&item.row).filter(|_| item.row.get_visible());
        let end = items.iter().rev().find_map(place).map(|place| (place.y() + place.height()) as f64);
        end.is_none_or(|end| end <= self.scroller.vadjustment().value())
    }

    /// Keeps what is on screen where it is while the list changes above it. A
    /// change that leaves the list as high as it was tells nobody, so this is
    /// over by itself once the list was laid out.
    fn hold_place(&self) {
        let turn = self.held.get() + 1;
        self.held.set(turn);
        if self.prepend_from.get().is_none() {
            self.prepend_from.set(Some(self.scroller.vadjustment().upper()));
        }
        let (weak, frames) = (self.me.clone(), Cell::new(0));
        self.list.add_tick_callback(move |_, _| {
            let Some(this) = weak.upgrade().filter(|this| this.held.get() == turn) else { return glib::ControlFlow::Break };
            // The first one comes before the list is laid out.
            if frames.replace(frames.get() + 1) == 0 {
                return glib::ControlFlow::Continue;
            }
            this.prepend_from.set(None);
            glib::ControlFlow::Break
        });
    }

    /// Files were deleted in bulk: what is shown of them is not here any
    /// more. A message that plays keeps its form until it is over.
    pub fn media_removed(&self) {
        if let Some(shared) = self.shared.borrow().as_ref() {
            shared.media_removed();
        }
        for item in &mut self.state.borrow_mut().items {
            let lost = item.has_file && !bubbles::has_file(&item.msg);
            item.stale |= lost && !self.player.holds(&transfers::key_of(&item.msg));
        }
        self.draw();
    }

    /// The user wants the bubbles in another way.
    pub fn set_manner(&self, manner: Manner) {
        let before = self.manner.replace(manner);
        if before == manner {
            return;
        }
        if before.tails != manner.tails {
            // One that plays has another form once it is over.
            for item in &mut self.state.borrow_mut().items {
                item.stale |= !self.player.holds(&transfers::key_of(&item.msg));
            }
            self.writing.set_child(gtk::Widget::NONE);
            self.show_writing();
        }
        self.draw();
    }

    /// The window changed between phone and desktop: pictures take another
    /// size, and the page about the chat another place.
    pub fn refit(&self) {
        self.place_aside();
        self.stickers.refit();
        motion::each(self.list.upcast_ref(), fit::FIT, &mut |widget| widget.queue_resize());
    }

    /// Notes how much width the messages need at least. More than the window
    /// has would cut every one of them off at the right.
    fn look_at_width(&self) {
        let least = self.list.measure(gtk::Orientation::Horizontal, -1).0;
        if self.least.replace(least) != least {
            log::debug!("[ui] the messages need {least} px of width");
        }
    }

    /// Shows a chat, loading its newest messages from the daemon.
    pub fn open(&self, chat: Chat, account: Option<&Account>) {
        self.show_messages();
        self.finish_recording();
        self.stop_typing();
        self.drop_mark();
        self.clear();
        self.keep_draft();
        let draft = {
            let mut st = self.state.borrow_mut();
            st.chat = Some(chat.clone());
            st.store_more = false;
            st.net_more = true;
            st.failed = false;
            st.fetching = false;
            st.waits_since = None;
            st.history_tries = 0;
            st.fruitless = 0;
            st.target = None;
            st.details = None;
            self.faces.borrow_mut().clear();
            // Opening it is what makes them read.
            st.unread = chat.unread;
            st.typing_users.clear();
            st.recording_users.clear();
            let key = (chat.account.clone(), chat.id.clone());
            st.moved.remove(&key);
            st.drafts.take(&key).unwrap_or_default()
        };
        self.stack.set_visible_child_name("chat");
        self.sticker_toggle.set_active(false);
        self.fill_entry(&draft.text);
        self.go_on_with(draft);
        self.dress_action();
        self.write_drafts();
        self.rest_at_end();
        self.look_at_end();
        self.show_writing();
        self.calls.set(can_call(account, &chat));
        self.renew_aside();
        self.update_header(&chat);
        self.load_newest();
        self.ask_details();
    }

    /// Loads the chat on screen again from the store. After the daemon was
    /// out of reach its events were missed, and with them new messages and
    /// the changes to the ones shown.
    pub fn reload(&self) {
        if self.state.borrow().chat.is_some() {
            self.load_newest();
            self.ask_details();
        }
    }

    /// The chat `old` is this one from now on. When it is on screen it stays
    /// there, with what is being written or recorded; its messages, which may
    /// go by other ids as well, come again in their place.
    pub fn renamed(&self, old: &str, chat: &Chat, account: Option<&Account>) {
        let left = self.state.borrow_mut().renamed(old, chat);
        self.note_draft();
        let Some(left) = left else { return };
        log::info!("[ui] the conversation goes on under another id");
        self.calls.set(can_call(account, chat));
        self.update_header(chat);
        if !left.text.trim().is_empty() {
            let written = self.text();
            self.fill_entry(&unsent_first(&left.text, &written));
        }
        self.go_on_with(left);
        self.search.renamed((chat.account.clone(), chat.id.clone()));
        let (loaded, opening) = {
            let st = self.state.borrow();
            (st.items.len() as u32, st.opening)
        };
        self.load(loaded.max(PAGE), !opening);
        if self.shared.borrow().is_some() {
            // The page of the chat it had goes away unseen.
            self.pages.set_animate_transitions(false);
            self.pages.pop();
            self.push_shared();
            self.pages.set_animate_transitions(true);
        }
    }

    /// The messages came again after their chat was renamed: what is being
    /// answered, changed or looked at goes by the ids they have now. `before`
    /// are those that were here.
    fn follow_ids(&self, before: &[Message]) {
        let moved: Vec<Message> = {
            let mut st = self.state.borrow_mut();
            let now: Vec<Message> = st.items.iter().map(|i| i.msg.clone()).collect();
            let State { reply_to, editing, target, marked, .. } = &mut *st;
            for m in reply_to.iter_mut().chain(editing.iter_mut().map(|editing| &mut editing.message)) {
                if let Some(same) = now.iter().find(|now| is_same(m, now)) {
                    *m = same.clone();
                }
            }
            let named = |old: &Message| {
                let now = now.iter().find(|now| now.id != old.id && is_same(old, now))?;
                if let Some(hunt) = target.as_mut().filter(|hunt| hunt.id == old.id) {
                    hunt.id = now.id.clone();
                }
                if let Some(marked) = marked.as_mut().filter(|marked| **marked == old.id) {
                    *marked = now.id.clone();
                }
                Some(Message { replaces: Some(old.id.clone()), ..now.clone() })
            };
            before.iter().filter_map(named).collect()
        };
        if let Some((account, chat)) = self.key().filter(|_| !moved.is_empty()) {
            self.viewer.messages(&account, &chat, &moved);
            self.player.messages(&account, &chat, &moved);
        }
    }

    /// Takes every message off the list. Their widgets last as long as what
    /// is returned: those that come after them take over their pictures.
    fn clear(&self) -> Vec<Item> {
        let items = std::mem::take(&mut self.state.borrow_mut().items);
        for item in &items {
            self.take_off(&item.row);
        }
        items
    }

    /// Takes a row off the list, and what it has open with it.
    fn take_off(&self, row: &swipe::Row) {
        let mut next = row.first_child();
        while let Some(child) = next {
            next = child.next_sibling();
            if let Some(popover) = child.downcast_ref::<gtk::Popover>() {
                popover.popdown();
                popover.unparent();
            }
        }
        self.leave_focus(row);
        self.list.remove(row);
    }

    /// Nothing in there has the focus any more, before it is taken away. The
    /// toolkit would look for another place for it, anywhere in the list, and
    /// the list would go there.
    fn leave_focus(&self, within: &impl IsA<gtk::Widget>) {
        if let Some(root) = self.scroller.root()
            && root.focus().is_some_and(|focused| focused.is_ancestor(within))
        {
            root.set_focus(gtk::Widget::NONE);
        }
    }

    /// Asks the store for the newest messages of the chat, down to those that
    /// are new.
    fn load_newest(&self) {
        let unread = self.state.borrow().unread;
        self.load(places::first_page(unread), false);
    }

    /// Asks the store for the newest messages of the chat. They replace
    /// whatever is on the list; what the daemon reports until they are in
    /// is applied after them. `again`: they are the ones that are here, and
    /// what is on screen stays where it is.
    fn load(&self, limit: u32, again: bool) {
        let (request, generation) = {
            let mut st = self.state.borrow_mut();
            let Some(chat) = st.chat.as_ref() else { return };
            let request = Request::GetMessages { account: chat.account.clone(), chat: chat.id.clone(), before: None, limit };
            st.loading = true;
            st.fetching = true;
            st.opening = true;
            st.early.clear();
            st.generation += 1;
            (request, st.generation)
        };
        self.say();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade() else { return };
            if this.state.borrow().generation != generation {
                return;
            }
            let short = match reply {
                Ok(Reply::Messages { messages, more }) => {
                    let short = messages.len() < PAGE as usize && !more;
                    let first = !again && this.state.borrow().marked.is_none();
                    let before = this.clear();
                    {
                        let mut st = this.state.borrow_mut();
                        st.store_more = more;
                        // What the network said of its own is still so.
                        st.net_more |= !again;
                        st.failed = false;
                        st.history_tries = 0;
                    }
                    if again {
                        this.hold_place();
                    } else {
                        this.rest_at_end();
                    }
                    this.add_page(messages);
                    if again {
                        let before: Vec<Message> = before.iter().map(|i| i.msg.clone()).collect();
                        this.follow_ids(&before);
                    }
                    if this.mark_new() && first && this.state.borrow().target.is_none() {
                        this.go_to_new();
                    } else if before.is_empty() {
                        // The chat was opened: they come all together.
                        motion::fade(&this.list);
                    }
                    this.check_about();
                    short
                }
                Ok(_) => false,
                Err(e) => {
                    log::warn!("[ui] loading messages: {e:#}");
                    let empty = {
                        let mut st = this.state.borrow_mut();
                        st.failed = true;
                        st.items.is_empty()
                    };
                    if !empty {
                        // What is there may not be the newest any more.
                        (this.toast)(explain(&e, "Could not load the messages"));
                    }
                    false
                }
            };
            let early = {
                let mut st = this.state.borrow_mut();
                st.loading = false;
                st.fetching = false;
                st.opening = false;
                std::mem::take(&mut st.early)
            };
            for reported in early {
                match reported {
                    Early::Messages(messages) => this.report(messages, false),
                    Early::Removed(id) => this.forget(&id),
                }
            }
            this.look_for_target();
            if short {
                // Little or nothing stored yet: ask the network right away.
                this.load_older(false);
            }
            this.say();
        });
    }

    /// Leaves the chat, e.g. when it was removed. What was being written in it
    /// waits, for as long as nobody says that it is gone for good.
    pub fn close(&self) {
        self.show_messages();
        self.finish_recording();
        self.drop_mark();
        self.keep_draft();
        self.fill_entry("");
        self.stack.set_visible_child_name("empty");
        self.page.set_title(tr("Chats"));
        self.clear();
        {
            let mut st = self.state.borrow_mut();
            st.chat = None;
            st.typing_sent = false;
            st.target = None;
            st.fetching = false;
            st.failed = false;
            st.opening = false;
            st.early.clear();
            st.generation += 1;
        }
        self.rest_at_end();
        self.show_writing();
        self.renew_aside();
        self.say();
        self.dress_action();
        self.write_drafts();
    }

    pub fn update_header(&self, chat: &Chat) {
        if !self.is_current(&chat.account, &chat.id) {
            return;
        }
        let before = self.state.borrow_mut().chat.replace(chat.clone());
        self.keep_media.set_state(&chat.keep_media.to_variant());
        self.dress_buttons();
        for page in [&self.page, &self.messages_page] {
            page.set_title(if chat.name.is_empty() { tr("Chats") } else { &chat.name });
        }
        self.show_status();
        let writes = self.writes();
        if !writes && self.bottom.get_visible() {
            // What was being recorded or written waits there.
            self.finish_recording();
            self.sticker_toggle.set_active(false);
        }
        self.bottom.set_visible(writes);
        if self.is_text_only() {
            self.sticker_toggle.set_active(false);
        }
        self.sticker_toggle.set_visible(!self.is_text_only());
        if let Some(row) = self.sticker_toggle.parent() {
            row.set_margin_start(if self.is_text_only() { 12 } else { 0 });
        }
        self.dress_action();
        self.dress_attach();
        self.left.set_visible(!writes);
        if chat.membership != Membership::Member {
            self.leave_sheet();
        }
        if before.is_some_and(|before| aside::just_left(&before, chat)) {
            self.leave_aside();
            // There is one less.
            self.ask_details();
        }
        self.show_aside();
    }

    /// Shows whose chat it is, and what goes on there.
    fn show_status(&self) {
        let st = self.state.borrow();
        let Some(chat) = &st.chat else { return };
        let activity = bubbles::activity_text(&st.typing_users, &st.recording_users, chat.kind != ChatKind::Direct);
        self.head.show(chat, head::status(&activity, chat, &st.accounts, st.details.as_ref()));
    }

    /// The buttons of the header, for what the chat and the service can do.
    fn dress_buttons(&self) {
        let searching = self.is_searching();
        for button in [&self.call_voice, &self.call_video] {
            button.set_visible(self.calls.get() && !searching);
        }
        let muted = self.state.borrow().chat.as_ref().is_some_and(|chat| chat.muted);
        let details = self.has_details_page();
        self.head.set_opens(details);
        let offers = menu::Offers::of(muted, details, |feature| self.client.has(feature));
        // A menu that is open does not change under the finger for nothing.
        if self.offers.replace(Some(offers)) != Some(offers) {
            self.more.set_menu_model(Some(&menu::build(offers)));
        }
        self.leave_search.set_visible(searching);
        self.head.root.set_visible(!searching);
        self.header.set_show_title(searching);
        self.more.set_visible(!searching);
    }

    /// Mutes the chat for a time, or no more.
    fn mute(&self, span: Option<Span>) {
        let Some(chat) = self.state.borrow().chat.clone() else { return };
        let request = match span {
            Some(span) => Some(chat_menu::mute(span, &chat, glib::real_time() / 1000)),
            None => chat_menu::request(chat_menu::Entry::Unmute, &chat, false),
        };
        // The menu changes when the service says that the chat did.
        if let Some(request) = request {
            self.ask(request, "Could not change the chat");
        }
    }

    /// Who is writing in a chat now.
    pub fn typing(&self, account: &str, chat: &str, users: Vec<String>) {
        self.somebody(account, chat, |st| st.typing_users = users);
    }

    /// Who is recording a voice message in a chat now.
    pub fn recording(&self, account: &str, chat: &str, users: Vec<String>) {
        self.somebody(account, chat, |st| st.recording_users = users);
    }

    fn somebody(&self, account: &str, chat: &str, note: impl FnOnce(&mut State)) {
        if !self.is_current(account, chat) {
            return;
        }
        note(&mut self.state.borrow_mut());
        self.show_status();
        self.show_writing();
    }

    /// Somebody who writes has a bubble at the end, where what they write goes.
    /// Who that is stands in the header.
    fn show_writing(&self) {
        let writes = {
            let st = self.state.borrow();
            st.chat.is_some() && !st.typing_users.is_empty()
        };
        if writes == self.writing.child().is_some() {
            return;
        }
        if self.stick.get() {
            self.smooth.set(Some(Instant::now()));
        }
        // A new one each time: its dots do not move for ever.
        let bubble = writes.then(|| bubbles::writing(&self.context()));
        self.writing.set_child(bubble.as_ref());
        self.writing.set_visible(writes);
        if let Some(bubble) = &bubble {
            motion::arrive(bubble, false);
        }
    }

    /// The end is where the list is, without anything on its way there.
    fn rest_at_end(&self) {
        self.glide.stop();
        self.smooth.set(None);
        self.stick.set(true);
        self.prepend_from.set(None);
    }

    /// The linked accounts changed.
    pub fn set_accounts(&self, accounts: &[Account], sticker_targets: &[Account]) {
        self.state.borrow_mut().accounts = accounts.to_vec();
        self.stickers.set_accounts(sticker_targets);
        if self.key().is_some() {
            self.dress_buttons();
        }
        self.show_status();
        self.show_aside();
    }

    /// The sticker library changed in the daemon.
    pub fn stickers_changed(&self) {
        self.stickers.changed();
    }

    /// How the stickers are grouped, from the settings.
    pub fn group_stickers(&self, grouping: StickerGrouping) {
        self.stickers.set_grouping(grouping);
    }

    /// Leaves the message that is answered or changed, or else the search in the
    /// chat. False when there is neither.
    fn leave_one(&self) -> bool {
        if self.reply_bar.is_shown() {
            self.leave_bar();
        } else if self.is_searching() {
            self.stop_search();
        } else {
            return false;
        }
        true
    }

    /// Goes back one step in the sticker panel, or closes it. False when it is
    /// not open.
    fn leave_stickers(&self) -> bool {
        if !self.sticker_toggle.is_active() {
            return false;
        }
        if !self.stickers.back() {
            self.sticker_toggle.set_active(false);
            self.sticker_toggle.grab_focus();
        }
        true
    }

    /// Applies new or changed messages reported by the daemon.
    pub fn messages(&self, account: &str, chat: &str, messages: Vec<Message>) {
        if !self.is_current(account, chat) {
            self.state.borrow_mut().drafts.messages(account, chat, &messages);
            return;
        }
        self.search.messages(&messages);
        self.see_about(&messages);
        if let Some(shared) = self.shared.borrow().as_ref() {
            shared.messages(account, chat, &messages);
        }
        if self.state.borrow().opening {
            self.state.borrow_mut().early.push(Early::Messages(messages));
            return;
        }
        self.report(messages, true);
    }

    pub fn remove(&self, account: &str, chat: &str, id: &str) {
        if !self.is_current(account, chat) {
            self.state.borrow_mut().drafts.leave(&(account.to_string(), chat.to_string()), id);
            return;
        }
        self.search.forget(id);
        self.leave_reply_to(id);
        if let Some(shared) = self.shared.borrow().as_ref() {
            shared.forget(id);
        }
        if self.state.borrow().opening {
            self.state.borrow_mut().early.push(Early::Removed(id.to_string()));
            return;
        }
        self.forget(id);
    }

    /// Shows what the daemon reported, except messages that lie before the
    /// loaded window: those come, as they are by then, with their page. `live`:
    /// it happens in front of the user.
    fn report(&self, messages: Vec<Message>, live: bool) {
        let live = live && messages.len() <= RISE_AT_ONCE && {
            // The first ones on an empty list may be its history.
            let st = self.state.borrow();
            !(st.items.is_empty() && st.fetching)
        };
        let mut came = Vec::new();
        for m in messages {
            let outside = {
                let st = self.state.borrow();
                let known = st.items.iter().find(|i| i.msg.id == m.id || m.replaces.as_ref() == Some(&i.msg.id));
                // One that is there stays, unless its time is another now.
                let moved = known.is_none_or(|i| i.msg.ts != m.ts);
                moved && rows::before_window(st.store_more, st.oldest(), m.ts)
            };
            if outside {
                for id in [Some(&m.id), m.replaces.as_ref()].into_iter().flatten() {
                    self.forget(id);
                }
            } else {
                let id = m.id.clone();
                if self.place(m, Way::Reported) {
                    came.push(id);
                }
            }
        }
        self.draw();
        if live && !came.is_empty() && self.stick.get() {
            self.rise(&came);
        }
        self.say();
    }

    /// Has the messages rise that came at the end of the list, and the list
    /// glide there.
    fn rise(&self, came: &[String]) {
        self.smooth.set(Some(Instant::now()));
        let st = self.state.borrow();
        // One that joined an album is in a bubble that was there.
        for item in st.items.iter().filter(|item| item.bubble.is_some() && came.contains(&item.msg.id)) {
            motion::arrive(&item.holder, item.msg.outgoing);
        }
    }

    /// Takes a message off the list.
    fn forget(&self, id: &str) {
        let had = !self.state.borrow().items.is_empty();
        self.drop_item(id);
        self.draw();
        let reads_on = {
            let mut st = self.state.borrow_mut();
            let emptied = had && st.items.is_empty();
            if emptied {
                // The network would only bring again what was cleared.
                st.fruitless = rows::FRUITLESS;
            }
            emptied && st.store_more
        };
        if reads_on {
            // There are older ones, and nothing to scroll to get them.
            self.load_older(false);
        }
        self.say();
    }

    /// The same, with the bubbles still to be drawn.
    fn drop_item(&self, id: &str) {
        self.leave_edit_of(id);
        let mut st = self.state.borrow_mut();
        if let Some(pos) = st.items.iter().position(|i| i.msg.id == id) {
            let item = st.items.remove(pos);
            if st.marked.as_deref() == Some(id) {
                // The next one is the first new one now.
                st.marked = st.items[pos..].iter().find(|item| rows::is_received(&item.msg)).map(|item| item.msg.id.clone());
            }
            log::debug!("[ui] the list holds {} messages", st.items.len());
            drop(st);
            self.hold_above(&item.row);
            self.take_off(&item.row);
            self.fix_header(pos);
            self.requote(id);
        }
    }

    /// The messages that answer this one, which quote it, are to be drawn
    /// again.
    fn requote(&self, id: &str) {
        for item in &mut self.state.borrow_mut().items {
            item.stale |= item.msg.reply_to.as_deref() == Some(id);
        }
    }

    /// Shows a page of the store, which comes oldest first in the store's
    /// own order.
    fn add_page(&self, messages: Vec<Message>) {
        let mut previous: Option<String> = None;
        for m in messages {
            let id = m.id.clone();
            self.place(m, Way::Paged(previous.as_deref()));
            previous = Some(id);
        }
        self.draw();
    }

    /// Puts a message in the list, with its bubble still to be drawn. One that
    /// is loaded already, or that takes the place of a pending one, keeps its
    /// row. Returns whether it is a new one at the end.
    fn place(&self, m: Message, way: Way) -> bool {
        let (id, has_file) = (m.id.clone(), bubbles::has_file(&m));
        // Some networks keep a deleted message as a line that says so.
        if !acts::is_text(&m) {
            self.leave_edit_of(&id);
        }
        // Both the pending one and the sent one may be loaded, by a page that
        // was read in between: they are one message.
        if let Some(pending) = m.replaces.as_ref().filter(|_| self.state.borrow().items.iter().any(|i| i.msg.id == id)) {
            self.drop_item(pending);
        }
        let put = {
            let st = self.state.borrow();
            let places: Vec<(&str, rows::Place)> =
                st.items.iter().map(|i| (i.msg.id.as_str(), rows::place_of(&i.msg))).collect();
            rows::put(&places, &id, rows::place_of(&m), m.replaces.as_deref(), way)
        };
        let (from, to) = match put {
            Put::New(at) => {
                let last = at == self.state.borrow().items.len();
                let news = way == Way::Reported && rows::is_received(&m) && last;
                self.insert(at, m, has_file);
                self.requote(&id);
                if news {
                    self.came();
                }
                return last;
            }
            Put::Stays(at) => (at, at),
            Put::Moves { from, to } => (from, to),
        };
        let further = {
            let st = self.state.borrow();
            let item = &st.items[from];
            // A download ends with the very same message: only its file has come.
            if item.msg == m && item.has_file == has_file {
                return false;
            }
            item.has_file == has_file && bubbles::is_further(&item.msg, &m)
        };
        {
            let mut st = self.state.borrow_mut();
            let mut item = st.items.remove(from);
            item.msg = m;
            // Its bubble only gets another mark, with those around it.
            item.stale |= !further;
            if from != to {
                let after = to.checked_sub(1).map(|at| st.items[at].row.clone());
                self.list.reorder_child_after(&item.row, after.as_ref());
            }
            st.items.insert(to, item);
        }
        for at in [from, from + 1, to, to + 1] {
            self.fix_header(at);
        }
        if !further {
            self.requote(&id);
        }
        false
    }

    /// Gives a new message its row.
    fn insert(&self, at: usize, m: Message, has_file: bool) {
        let row = swipe::Row::new();
        row.add_css_class("message");
        let holder = adw::Bin::new();
        row.append(&holder);
        {
            let mut st = self.state.borrow_mut();
            if at < st.items.len() && self.is_out_above(&st.items[..at]) {
                self.hold_place();
            }
            let after = at.checked_sub(1).map(|at| st.items[at].row.clone());
            self.list.insert_child_after(&row, after.as_ref());
            st.items.insert(at, Item { msg: m, row, holder, header: None, bubble: None, has_file, stale: true });
            st.fruitless = 0;
            log::debug!("[ui] the list holds {} messages", st.items.len());
        }
        self.fix_header(at);
        self.fix_header(at + 1);
    }

    /// Gives the item at `pos` a day header exactly when it starts a new day.
    fn fix_header(&self, pos: usize) {
        let mut st = self.state.borrow_mut();
        if pos >= st.items.len() {
            return;
        }
        let day = bubbles::day_of(st.items[pos].msg.ts);
        let needed = pos == 0 || bubbles::day_of(st.items[pos - 1].msg.ts) != day;
        let item = &mut st.items[pos];
        match (needed, item.header.take()) {
            (true, Some(h)) => {
                h.set_text(&bubbles::day_label(item.msg.ts));
                item.header = Some(h);
            }
            (true, None) => {
                let label = gtk::Label::new(Some(&bubbles::day_label(item.msg.ts)));
                label.add_css_class("service-line");
                label.add_css_class("caption-heading");
                label.set_halign(gtk::Align::Center);
                item.row.prepend(&label);
                item.header = Some(label);
            }
            (false, Some(h)) => item.row.remove(&h),
            (false, None) => {}
        }
    }

    /// Pages older messages in: first from the daemon's store, then from
    /// the network. `by_user` tells a page asked for by scrolling from one
    /// asked for on opening the chat: only the first reports its failure.
    fn load_older(&self, by_user: bool) {
        let (request, from_store, turn) = {
            let mut st = self.state.borrow_mut();
            let Some(chat) = st.chat.clone() else { return };
            if st.loading || !(st.store_more || st.net_more) {
                return;
            }
            st.loading = true;
            st.fetching = true;
            st.asked += 1;
            let request = if st.store_more {
                let oldest = st.oldest();
                let loaded = st.items.iter().filter(|i| Some(i.msg.ts) == oldest).count();
                let (before, limit) = rows::older_page(oldest, loaded);
                Request::GetMessages { account: chat.account, chat: chat.id, before, limit }
            } else {
                Request::LoadOlder { account: chat.account, chat: chat.id }
            };
            (request, st.store_more, (st.generation, st.asked))
        };
        self.say();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade() else { return };
            let is_last = |st: &State| (st.generation, st.asked) == turn;
            if !is_last(&this.state.borrow()) {
                return;
            }
            this.state.borrow_mut().fetching = false;
            let (pause, again) = match reply {
                Ok(Reply::Messages { messages, more }) => {
                    if from_store {
                        this.state.borrow_mut().store_more = more;
                        this.add_page(messages);
                        this.mark_new();
                    } else {
                        // What the network returned went into the store. It
                        // also arrives as an event, but this answer may come
                        // before that, and then the event is not shown.
                        let mut st = this.state.borrow_mut();
                        st.net_more = more;
                        st.store_more = more;
                        st.fruitless += u32::from(st.items.is_empty());
                    }
                    let mut st = this.state.borrow_mut();
                    st.failed = false;
                    st.history_tries = 0;
                    // Hence the page is taken from the store at once: a chat
                    // with little on screen cannot be scrolled to ask for it.
                    (if st.target.is_some() { HUNT_SETTLE } else { SETTLE }, !from_store && st.store_more)
                }
                Ok(_) => (SETTLE, false),
                Err(e) => {
                    // Not for good: the account may still be connecting or
                    // the phone asleep, so there may be more all the same.
                    let text = format!("{e:#}");
                    log::warn!("[ui] loading history: {text}");
                    this.state.borrow_mut().failed = true;
                    // What the user wanted to go to cannot be reached now.
                    let hunted = this.state.borrow_mut().target.take().is_some();
                    if by_user || hunted {
                        if hunted {
                            (this.toast)(explain(&e, "Could not load the messages"));
                        }
                        // Scrolling up again asks again.
                        (RETRY_PAUSE, false)
                    } else {
                        // A chat with little on screen cannot be scrolled to
                        // ask again: this one is repeated by itself, a few
                        // times.
                        let mut st = this.state.borrow_mut();
                        st.history_tries += 1;
                        (retry_pause(st.history_tries), st.history_tries <= RETRY_TRIES)
                    }
                }
            };
            this.say();
            glib::timeout_future(pause).await;
            let goes_on = {
                let mut st = this.state.borrow_mut();
                if !is_last(&st) {
                    return;
                }
                st.loading = false;
                st.items.is_empty() && !st.failed && rows::goes_on(rows::next_page(st.store_more, st.net_more), st.fruitless)
            };
            this.look_for_target();
            if again || goes_on {
                this.load_older(by_user);
            }
        });
    }

    /// Asks again for what could not be loaded, because the user wants it.
    fn try_again(&self) {
        {
            let mut st = self.state.borrow_mut();
            if st.fetching {
                return;
            }
            st.loading = false;
            // A try that fails at once is to be seen as well.
            st.waits_since = Instant::now().checked_sub(places::LATE);
        }
        if self.state.borrow().items.is_empty() {
            self.load_newest();
        } else {
            self.load_older(true);
        }
    }

    /// Puts text in the entry without it counting as the user typing.
    fn fill_entry(&self, text: &str) {
        self.filling.set(true);
        self.entry.buffer().set_text(text);
        self.filling.set(false);
    }

    /// The button beside the field: it records, sends or changes a message.
    fn dress_action(&self) {
        let recording = self.recording_look();
        let empty = self.text().trim().is_empty();
        let editing = self.state.borrow().editing.is_some();
        let text_only = self.is_text_only();
        let microphone = ("audio-input-microphone-symbolic", tr("Record a voice message"));
        let send = "confluence-send-symbolic";
        let (icon, tip) = match recording {
            // It is the same one for as long as a finger is on it.
            Some(recording::Look::Held) => microphone,
            Some(_) => (send, tr("Send recording")),
            None if editing => ("object-select-symbolic", tr("Edit")),
            None if empty && !text_only => microphone,
            None => (send, tr("Send")),
        };
        motion::swap_icon(&self.action, icon);
        let held = recording == Some(recording::Look::Held);
        // It would lie over what tells where the finger can go.
        self.action.set_tooltip_text((!held).then_some(tip));
        if held {
            self.action.add_css_class("held");
        } else {
            self.action.remove_css_class("held");
        }
        // A message cannot be changed into nothing.
        self.action.set_sensitive(recording.is_some() || !((editing || text_only) && empty));
    }

    /// The button that attaches goes where the text needs its room.
    fn dress_attach(&self) {
        let written = self.entry.buffer().char_count() > 0;
        self.attach.set_visible(!self.is_text_only() && composer::shows_attach(written, self.scroller.width()));
    }

    fn text_changed(&self) {
        self.dress_action();
        self.dress_attach();
        self.note_draft();
        if self.text().trim().is_empty() {
            self.stop_typing();
        } else {
            if self.filling.get() {
                return;
            }
            let first = !std::mem::replace(&mut self.state.borrow_mut().typing_sent, true);
            if first && let Some((account, chat)) = self.key() {
                self.client.send(Request::Typing { account, chat, active: true, voice: false });
            }
        }
    }

    fn stop_typing(&self) {
        let was = std::mem::replace(&mut self.state.borrow_mut().typing_sent, false);
        if was && let Some((account, chat)) = self.key() {
            self.client.send(Request::Typing { account, chat, active: false, voice: false });
        }
    }

    /// Shows over the entry what is done with it: a title and the message it is
    /// about.
    fn show_bar(&self, title: &str, about: &Message) {
        self.reply_bar.show(title, about, (!about.outgoing).then_some(about.sender.as_str()));
    }

    /// The same for a message that is answered.
    fn show_reply(&self, m: &Message) {
        let who = if m.outgoing { tr("You") } else { &m.sender_name };
        self.show_bar(&trf("Replying to {}", who), m);
    }

    /// Has the user write.
    fn go_to_entry(&self) {
        if self.composer.visible_child_name().as_deref() == Some("text") {
            self.entry.grab_focus();
        }
    }

    /// Puts an emoji where the user writes. The keyboard of a phone stays away.
    fn write_emoji(&self, emoji: &str) {
        if self.composer.visible_child_name().as_deref() != Some("text") {
            return;
        }
        let buffer = self.entry.buffer();
        buffer.begin_user_action();
        buffer.delete_selection(true, true);
        buffer.insert_at_cursor(emoji);
        buffer.end_user_action();
        self.entry.scroll_mark_onscreen(&buffer.get_insert());
    }

    /// Leaves the message that is answered, or the one that is changed.
    fn leave_bar(&self) {
        self.stop_edit();
        self.set_reply(None);
    }

    /// Whether Enter sends, as the user wants it.
    pub fn enter_sends(&self, choice: EnterSends) {
        self.enter.set(choice);
    }

    fn set_reply(&self, message: Option<Message>) {
        match &message {
            Some(m) => {
                self.stop_edit();
                self.show_reply(m);
                self.go_to_entry();
            }
            None => self.reply_bar.hide(),
        }
        self.state.borrow_mut().reply_to = message;
        self.note_draft();
    }

    /// The message that is answered, for what is sent now. The bar goes.
    fn take_reply(&self) -> Option<Message> {
        let replied = self.state.borrow_mut().reply_to.take()?;
        self.reply_bar.hide();
        self.note_draft();
        Some(replied)
    }

    /// Answers a message again when what was sent did not leave, unless the
    /// user went on to something else.
    fn reply_again(&self, key: &(String, String), replied: Option<Message>) {
        let free = {
            let st = self.state.borrow();
            st.reply_to.is_none() && st.editing.is_none()
        };
        if !self.is_still_current(key) {
            // With its text, if that waits in the chat that was left.
            let mut st = self.state.borrow_mut();
            let key = st.called_now(key);
            st.drafts.answer(&key, replied);
        } else if replied.is_some() && free {
            self.set_reply(replied);
        }
    }

    /// What the network of an account can do.
    fn features(&self, account: &str) -> Features {
        self.state.borrow().accounts.iter().find(|a| a.id == account).map(|a| a.features).unwrap_or_default()
    }

    /// The id that a file or a sticker goes out with as the message it
    /// answers. Where that is not possible it leaves without.
    fn quoted_by_media(&self, account: &str, replied: Option<&Message>) -> Option<String> {
        let possible = self.client.has(feature::RESEND) && self.features(account).reply_media;
        replied.filter(|_| possible).map(|m| m.id.clone())
    }

    /// Something is sent from here: the end is where it goes, and what was new
    /// has been seen.
    fn sent(&self) {
        self.stick.set(true);
        self.drop_mark();
        self.look_at_end();
    }

    fn send_text(&self) {
        if self.state.borrow().editing.is_some() {
            return self.send_edit();
        }
        let body = self.text().trim().to_string();
        let Some((account, chat)) = self.key() else { return };
        if body.is_empty() {
            return;
        }
        let replied = self.take_reply();
        let reply_to = replied.as_ref().map(|m| m.id.clone());
        self.entry.buffer().set_text("");
        self.sent();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::SendText { account: account.clone(), chat: chat.clone(), body: body.clone(), reply_to };
            let Err(e) = client.request(request).await else { return };
            let Some(this) = weak.upgrade() else { return };
            (this.toast)(explain(&e, "Could not send the message"));
            // The daemon did not take the message, so it exists nowhere
            // else: it goes back to where it was written.
            this.put_back(&(account.clone(), chat.clone()), &body);
            this.reply_again(&(account, chat), replied);
        });
    }

    /// Puts a text that did not leave back where it was written, before what
    /// was written since.
    fn put_back(&self, key: &(String, String), body: &str) {
        if !self.is_still_current(key) {
            // That chat was left meanwhile: it waits there as its draft.
            let key = {
                let mut st = self.state.borrow_mut();
                let key = st.called_now(key);
                st.drafts.put_back(key.clone(), body);
                key
            };
            self.note_draft();
            return self.tell_draft(&key);
        }
        {
            // While a message is being changed the entry has its text.
            let mut st = self.state.borrow_mut();
            if let Some(editing) = st.editing.as_mut() {
                editing.before = unsent_first(body, &editing.before);
                return;
            }
        }
        let written = self.text();
        self.fill_entry(&unsent_first(body, &written));
    }

    /// Sends a finished recording to the chat on screen. One the daemon
    /// does not take goes back to the recorder row.
    fn send_voice(&self, mut media: OutgoingMedia) {
        let Some((account, chat)) = self.key() else { return };
        let replied = self.take_reply();
        media.reply_to = self.quoted_by_media(&account, replied.as_ref());
        self.sent();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::SendMedia { account: account.clone(), chat: chat.clone(), media: media.clone() };
            let Err(e) = client.request(request).await else { return };
            log::warn!("[ui] sending a recording: {e:#}");
            let Some(this) = weak.upgrade() else { return };
            (this.toast)(tr("Could not send the file").to_string());
            let key = (account, chat);
            if this.keep_recording(&key, media) {
                this.reply_again(&key, replied);
            }
        });
    }

    fn send_sticker(&self, sticker: String) {
        let Some((account, chat)) = self.key() else { return };
        let replied = self.take_reply();
        let reply_to = self.quoted_by_media(&account, replied.as_ref());
        self.sent();
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::SendSticker { account: account.clone(), chat: chat.clone(), sticker, reply_to };
            let Err(e) = client.request(request).await else { return };
            log::warn!("[ui] sending a sticker: {e:#}");
            if let Some(this) = weak.upgrade() {
                (this.toast)(tr("Could not send the sticker").to_string());
                this.reply_again(&(account, chat), replied);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::drafts::Draft;
    use super::*;

    #[test]
    fn a_message_that_was_not_sent_comes_back_before_what_was_written_since() {
        assert_eq!(unsent_first("see you at 8", ""), "see you at 8");
        assert_eq!(unsent_first("see you at 8", "  \n"), "see you at 8");
        assert_eq!(unsent_first("see you at 8", "or at 9"), "see you at 8\nor at 9");
        assert_eq!(unsent_first("", "or at 9"), "or at 9");
    }

    #[test]
    fn a_renamed_chat_keeps_the_open_conversation() {
        let key = |id: &str| ("a".to_string(), id.to_string());
        let chat = |id: &str| Chat { account: "a".into(), id: id.into(), name: id.into(), ..Chat::default() };
        let of = |chat: &str, id: &str| Message { account: "a".into(), chat: chat.into(), id: id.into(), ..Default::default() };
        let draft = |text: &str| Draft { text: text.into(), ..Default::default() };
        let mut state = State { chat: Some(chat("old")), reply_to: Some(of("old", "m")), ..Default::default() };
        state.editing = Some(Editing { message: of("old", "n"), before: "half".into() });
        state.recording_told = Some((key("old"), Instant::now()));
        state.drafts.put(key("other"), draft("later"));

        assert!(state.renamed("old", &chat("new")).is_some());
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("new"));
        assert_eq!(state.reply_to.as_ref().map(|m| m.chat.as_str()), Some("new"));
        assert_eq!(state.editing.as_ref().map(|e| (e.message.chat.as_str(), e.before.as_str())), Some(("new", "half")));
        assert_eq!(state.recording_told.as_ref().map(|told| &told.0), Some(&key("new")));
        assert_eq!(state.drafts.keys(), [key("other")]);
        // What comes back for the old id belongs to the new one, also when it
        // changes once more and back.
        assert_eq!(state.called_now(&key("old")), key("new"));
        assert_eq!(state.called_now(&key("other")), key("other"));
        assert!(state.renamed("new", &chat("newer")).is_some() && state.called_now(&key("old")) == key("newer"));
        assert!(state.renamed("newer", &chat("new")).is_some() && state.called_now(&key("old")) == key("new"));

        // One that is not on screen has its draft.
        assert!(state.renamed("other", &chat("another")).is_none());
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("new"));
        assert_eq!(state.drafts.take(&key("another")).map(|d| d.text).as_deref(), Some("later"));
        // Of two that are one now, what was written in both.
        state.drafts.put(key("one"), draft("first"));
        state.drafts.put(key("two"), draft("second"));
        assert!(state.renamed("one", &chat("two")).is_none());
        assert_eq!(state.drafts.take(&key("two")).map(|d| d.text).as_deref(), Some("first\nsecond"));
        // The one on screen takes another one in: its messages are more now.
        assert!(state.renamed("three", &chat("new")).is_some());
    }

    #[test]
    fn what_was_left_in_a_chat_goes_on_in_the_open_one_that_it_is_now() {
        let key = |id: &str| ("a".to_string(), id.to_string());
        let chat = |id: &str| Chat { account: "a".into(), id: id.into(), ..Chat::default() };
        let of = |chat: &str, id: &str| Message { account: "a".into(), chat: chat.into(), id: id.into(), ..Default::default() };
        let voice = |path: &str| OutgoingMedia { kind: MediaKind::Voice, path: path.into(), ..Default::default() };
        let left = |text: &str, edit: Option<&str>| {
            Draft { text: text.into(), edit: edit.map(|text| (of("luis", "m"), text.into())), ..Default::default() }
        };
        let open = |id: &str, drafts: Vec<(&str, Draft)>| {
            let mut state = State { chat: Some(chat(id)), ..Default::default() };
            drafts.into_iter().for_each(|(id, draft)| state.drafts.put(key(id), draft));
            state
        };
        // Luis turns out to be Ana, whose conversation is open.
        let mut state = open("ana", vec![("luis", left("for Luis", Some("changed")))]);
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert_eq!(goes_on.text, "for Luis");
        let (message, text) = goes_on.edit.unwrap();
        assert_eq!((message.id.as_str(), message.chat.as_str(), text.as_str()), ("m", "ana", "changed"));
        assert!(state.drafts.keys().is_empty());

        // His is the one that is open, and hers was left.
        let mut state = open("luis", vec![("ana", left("for Ana", None))]);
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert_eq!((goes_on.text.as_str(), goes_on.edit.is_none()), ("for Ana", true));
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("ana"));
        assert!(state.drafts.keys().is_empty());
        // It is told of once more.
        let again = state.renamed("luis", &chat("ana")).unwrap();
        assert!(again.text.is_empty() && again.edit.is_none());

        // The entry has the text of a message that is being changed: the rest
        // comes after that.
        let recorded = Draft { recording: Some(voice("/nowhere/voice.ogg")), ..left("for Luis", Some("changed")) };
        let mut state = open("ana", vec![("luis", recorded)]);
        state.editing = Some(Editing { message: of("ana", "n"), before: "for Ana".into() });
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert!(goes_on.text.is_empty() && goes_on.edit.is_none());
        assert_eq!(goes_on.recording, Some(voice("/nowhere/voice.ogg")));
        let editing = state.editing.unwrap();
        assert_eq!((editing.message.id.as_str(), editing.before.as_str()), ("n", "for Luis\nfor Ana"));
    }

    #[test]
    fn a_message_is_known_under_the_id_it_has_in_another_chat() {
        let text = |body: &str| Content::Text { body: body.into() };
        let m = |id: &str, ts, body: &str| Message { id: id.into(), sender: "ana".into(), ts, content: text(body), ..Default::default() };
        assert!(is_same(&m("57", 1000, "one"), &m("g57", 1000, "one")));
        assert!(is_same(&m("57", 1000, "one"), &m("57", 1000, "changed")));
        assert!(!is_same(&m("57", 1000, "one"), &m("g58", 1000, "two")));
        assert!(!is_same(&m("57", 1000, "one"), &m("g58", 2000, "one")));
    }

    #[test]
    fn history_is_asked_for_again_ever_more_slowly() {
        assert_eq!(retry_pause(1), RETRY_PAUSE);
        assert_eq!(retry_pause(2), RETRY_PAUSE * 2);
        assert_eq!(retry_pause(3), RETRY_PAUSE * 4);
        assert_eq!(retry_pause(5), RETRY_LIMIT);
        assert_eq!(retry_pause(1000), RETRY_LIMIT);
        assert_eq!(retry_pause(0), RETRY_PAUSE);
    }

    #[test]
    fn calls_are_offered_in_direct_chats_only() {
        let account = |calls| Account {
            id: "whatsapp-1".into(),
            protocol: Protocol::Whatsapp,
            label: "+1 555 0100".into(),
            display_name: None,
            state: AccountState::Online,
            needs_verification: false,
            calls,
            features: Features::default(),
            bridges: Vec::new(),
            caps: Vec::new(),
            limits: Default::default(),
            send_wait: None,
            saved_chat: None,
            proxy: false,
            sync: None,
        };
        let chat = |kind| Chat { account: "whatsapp-1".into(), id: "c".into(), kind, ..Chat::default() };
        assert!(can_call(Some(&account(true)), &chat(ChatKind::Direct)));
        assert!(!can_call(Some(&account(true)), &chat(ChatKind::Group)));
        assert!(!can_call(Some(&account(true)), &chat(ChatKind::Channel)));
        assert!(!can_call(Some(&account(false)), &chat(ChatKind::Direct)));
        assert!(!can_call(None, &chat(ChatKind::Direct)));
    }
}
