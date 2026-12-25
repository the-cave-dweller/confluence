//! The conversation page: message list, composer and voice recorder.

mod acts;
mod adding;
mod rows;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;

use crate::album;
use crate::audio::{self, Player, Queue, Recorder, Recording, Track};
use crate::bubbles::{self, Action};
use crate::chat_search::ChatSearch;
use crate::client::Client;
use crate::i18n::{tr, tr_dyn, trf};
use crate::shared_media::SharedMedia;
use crate::sticker_panel::StickerPanel;
use crate::toasts::Toast;
use crate::transfers::{self, Key, Transfers, View};
use crate::viewer::{self, Viewer};
use crate::{fit, motion, pictures, stage};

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
/// Longest voice message: at this length a recording stops by itself.
const RECORDING_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How often the others are told that a voice message is being recorded: what
/// they show of it goes by itself after a few seconds.
const RECORDING_NOTICE: Duration = Duration::from_secs(4);

/// What waits in the entry of a chat that was left.
#[derive(Default)]
struct Draft {
    text: String,
    /// A message that was being changed, and the text it had by then.
    edit: Option<(Message, String)>,
}

/// A message whose text is being changed in the entry.
struct Editing {
    message: Message,
    /// What was being written before, which comes back afterwards.
    before: String,
}

/// Asks where to forward a message.
type ToForward = Rc<dyn Fn(Key)>;

struct Item {
    msg: Message,
    /// Holds the optional day header and the bubble. That of a message shown
    /// in the bubble of another one is hidden.
    row: gtk::Box,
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
    loading: bool,
    /// The first page is on its way; what the daemon reports waits in `early`.
    opening: bool,
    early: Vec<Early>,
    /// The last failure to load history that was shown, so the same one is
    /// not repeated every time the list is scrolled.
    history_error: Option<String>,
    /// Failed tries in a row of the history asked for on opening the chat.
    history_tries: u32,
    reply_to: Option<Message>,
    editing: Option<Editing>,
    recorder: Option<Recorder>,
    /// A finished recording that waits in the recorder row to be sent or
    /// discarded: one the daemon did not take, or one that reached the limit.
    unsent: Option<OutgoingMedia>,
    /// A message to go to that is not loaded yet.
    target: Option<Hunt>,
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
    drafts: HashMap<(String, String), Draft>,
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
    fn renamed(&mut self, old: &str, chat: &Chat) -> Option<Draft> {
        let key = |id: &str| (chat.account.clone(), id.to_string());
        let (before, now) = (key(old), key(&chat.id));
        self.moved.remove(&now);
        self.moved.insert(before.clone(), now.clone());
        if let Some(left) = self.drafts.remove(&before) {
            let there = self.drafts.entry(now.clone()).or_default();
            there.text = unsent_first(&left.text, &there.text);
            if there.edit.is_none() {
                there.edit = left.edit;
            }
        }
        for (_, edit) in self.drafts.iter_mut().filter(|(key, _)| **key == now) {
            edit.edit.iter_mut().for_each(|(m, _)| m.chat = now.1.clone());
        }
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
        let mut left = self.drafts.remove(&now).unwrap_or_default();
        if let Some(editing) = self.editing.as_mut() {
            // While a message is being changed the entry has its text.
            editing.before = unsent_first(&left.text, &editing.before);
            left = Draft::default();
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
    stack: gtk::Stack,
    view: adw::ToolbarView,
    header: adw::HeaderBar,
    title: adw::WindowTitle,
    /// Its field takes the place of the title.
    search: Rc<ChatSearch>,
    leave_search: gtk::Button,
    /// The messages, or what was found in them.
    body: gtk::Stack,
    /// Says that a message is being looked for.
    hunting: gtk::Box,
    drop_frame: gtk::Box,
    drop_label: gtk::Label,
    call_voice: gtk::Button,
    call_video: gtk::Button,
    /// Whether this chat can be called.
    calls: Cell<bool>,
    more: gtk::MenuButton,
    /// The entries of the menu. One the service cannot do is not in there.
    show_media: gio::SimpleAction,
    show_search: gio::SimpleAction,
    keep_media: gio::SimpleAction,
    scroller: gtk::ScrolledWindow,
    list: gtk::Box,
    entry: gtk::TextView,
    action: gtk::Button,
    composer: gtk::Stack,
    record_dot: gtk::Label,
    record_time: gtk::Label,
    record_level: gtk::LevelBar,
    reply_bar: gtk::Box,
    reply_label: gtk::Label,
    sticker_toggle: gtk::ToggleButton,
    sticker_reveal: gtk::Revealer,
    stickers: Rc<StickerPanel>,
    client: Client,
    player: Rc<Player>,
    transfers: Rc<Transfers>,
    viewer: Rc<Viewer>,
    /// The page with the media of this chat, while it is open.
    shared: RefCell<Option<Rc<SharedMedia>>>,
    /// Lets the user choose where to forward a message.
    on_forward: RefCell<Option<ToForward>>,
    toast: Toast,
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
        let title = adw::WindowTitle::new("", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        let call_voice = icon_button("call-start-symbolic", tr("Voice call"));
        let call_video = icon_button("camera-video-symbolic", tr("Video call"));
        let menu = gio::Menu::new();
        for (label, action) in [
            (tr("Media"), "chat.media"),
            (tr("Search in this chat"), "chat.search"),
            (tr("Keep the media of this conversation"), "chat.keep-media"),
        ] {
            let item = gio::MenuItem::new(Some(label), Some(action));
            item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
            menu.append_item(&item);
        }
        let more = gtk::MenuButton::new();
        more.set_icon_name("view-more-symbolic");
        more.set_tooltip_text(Some(tr("Menu")));
        more.set_menu_model(Some(&menu));
        more.set_visible(false);
        header.pack_end(&more);
        header.pack_end(&call_voice);
        header.pack_end(&call_video);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        list.set_margin_top(8);
        list.set_margin_bottom(8);
        list.set_margin_start(8);
        list.set_margin_end(8);
        list.set_valign(gtk::Align::End);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(760);
        clamp.set_child(Some(&list));
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&clamp));
        scroller.add_css_class("chat-background");
        follow_focus(&scroller);
        let hunting = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hunting.append(&motion::busy(20));
        hunting.add_css_class("hunting");
        hunting.set_halign(gtk::Align::Center);
        hunting.set_valign(gtk::Align::Start);
        hunting.set_can_target(false);
        hunting.set_visible(false);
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
        let over = gtk::Overlay::new();
        over.set_child(Some(&body));
        over.add_overlay(&hunting);
        over.add_overlay(&drop_frame);
        toasts.set_child(Some(&over));

        // Composer: reply bar on top, then either the text row or the recorder.
        let reply_label = gtk::Label::new(None);
        reply_label.set_xalign(0.0);
        reply_label.set_hexpand(true);
        reply_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        reply_label.add_css_class("caption");
        let reply_close = gtk::Button::from_icon_name("window-close-symbolic");
        reply_close.add_css_class("flat");
        reply_close.set_tooltip_text(Some(tr("Cancel")));
        let reply_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        reply_bar.add_css_class("reply-bar");
        reply_bar.append(&reply_label);
        reply_bar.append(&reply_close);
        reply_bar.set_visible(false);

        let attach = icon_button("mail-attachment-symbolic", tr("Attach a file"));
        attach.add_css_class("flat");
        let entry = gtk::TextView::new();
        entry.set_wrap_mode(gtk::WrapMode::WordChar);
        entry.set_accepts_tab(false);
        entry.set_top_margin(8);
        entry.set_bottom_margin(8);
        entry.set_left_margin(10);
        entry.set_right_margin(10);
        entry.set_tooltip_text(Some(tr("Message")));
        let entry_scroll = gtk::ScrolledWindow::new();
        entry_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        entry_scroll.set_propagate_natural_height(true);
        entry_scroll.set_max_content_height(140);
        entry_scroll.set_hexpand(true);
        entry_scroll.set_child(Some(&entry));
        entry_scroll.add_css_class("composer-entry");
        let action = icon_button("audio-input-microphone-symbolic", tr("Record a voice message"));
        action.add_css_class("circular");
        action.add_css_class("suggested-action");
        let sticker_toggle = gtk::ToggleButton::new();
        sticker_toggle.set_icon_name("confluence-sticker-symbolic");
        sticker_toggle.set_tooltip_text(Some(tr("Stickers")));
        sticker_toggle.set_valign(gtk::Align::End);
        sticker_toggle.add_css_class("flat");
        let text_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        text_row.append(&attach);
        text_row.append(&sticker_toggle);
        text_row.append(&entry_scroll);
        text_row.append(&action);

        let discard = icon_button("user-trash-symbolic", tr("Discard recording"));
        discard.add_css_class("flat");
        let dot = gtk::Label::new(Some("●"));
        dot.add_css_class("error");
        dot.add_css_class("recording-dot");
        let record_time = gtk::Label::new(Some("0:00"));
        record_time.add_css_class("numeric");
        let record_level = gtk::LevelBar::for_interval(0.0, 100.0);
        record_level.set_hexpand(true);
        record_level.set_valign(gtk::Align::Center);
        let record_send = icon_button("mail-send-symbolic", tr("Send recording"));
        record_send.add_css_class("circular");
        record_send.add_css_class("suggested-action");
        let record_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        record_row.set_valign(gtk::Align::Center);
        record_row.append(&discard);
        record_row.append(&dot);
        record_row.append(&record_time);
        record_row.append(&record_level);
        record_row.append(&record_send);

        let composer = gtk::Stack::new();
        composer.set_vhomogeneous(false);
        composer.add_named(&text_row, Some("text"));
        composer.add_named(&record_row, Some("record"));
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 4);
        bottom.add_css_class("composer");
        bottom.append(&reply_bar);
        bottom.append(&composer);
        let sticker_reveal = gtk::Revealer::new();
        sticker_reveal.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        sticker_reveal.set_transition_duration(motion::NORMAL);
        bottom.append(&sticker_reveal);
        let bottom_clamp = adw::Clamp::new();
        bottom_clamp.set_maximum_size(760);
        bottom_clamp.set_child(Some(&bottom));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(toasts));
        view.add_bottom_bar(&bottom_clamp);

        // Shown in the wide layout while no chat is selected.
        let placeholder = adw::ToolbarView::new();
        let placeholder_header = adw::HeaderBar::new();
        placeholder_header.set_show_title(false);
        placeholder.add_top_bar(&placeholder_header);
        let status = adw::StatusPage::new();
        status.set_icon_name(Some("chat-message-new-symbolic"));
        status.set_title(tr("Select a chat"));
        placeholder.set_content(Some(&status));
        let stack = gtk::Stack::new();
        stack.add_named(&placeholder, Some("empty"));
        stack.add_named(&view, Some("chat"));
        let page = adw::NavigationPage::new(&stack, tr("Chats"));
        page.set_tag(Some("chat"));
        let show_media = gio::SimpleAction::new("media", None);
        let show_search = gio::SimpleAction::new("search", None);
        let keep_media = gio::SimpleAction::new_stateful("keep-media", None, &false.to_variant());
        let actions = gio::SimpleActionGroup::new();
        for action in [&show_media, &show_search, &keep_media] {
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
                Rc::new(move |sticker| {
                    if let Some(view) = target.borrow().upgrade() {
                        view.send_sticker(sticker);
                    }
                }),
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
        body.add_named(&scroller, Some("messages"));
        body.add_named(&search.root, Some("search"));
        let leave_search = gtk::Button::from_icon_name("window-close-symbolic");
        leave_search.set_tooltip_text(Some(tr("Close")));
        leave_search.set_visible(false);
        header.pack_end(&leave_search);

        let this = Rc::new_cyclic(|me| ChatView {
            page,
            stack,
            view,
            header,
            title,
            search,
            leave_search,
            body,
            hunting,
            drop_frame,
            drop_label,
            call_voice,
            call_video,
            calls: Cell::new(false),
            more,
            show_media,
            show_search,
            keep_media,
            scroller,
            list,
            entry,
            action,
            composer,
            record_dot: dot,
            record_time,
            record_level,
            reply_bar,
            reply_label,
            sticker_toggle,
            sticker_reveal,
            stickers,
            client,
            player,
            transfers,
            viewer,
            shared: RefCell::new(None),
            on_forward: RefCell::new(None),
            toast,
            state: RefCell::new(State::default()),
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
            if open {
                this.stickers.ensure_loaded();
                // Takes the focus off the entry so an on-screen keyboard
                // makes room for the panel.
                toggle.grab_focus();
            }
        });
        let weak = this.me.clone();
        this.action.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            if this.state.borrow().editing.is_some() || !this.text().trim().is_empty() {
                this.send_text();
            } else {
                this.start_recording();
            }
        });
        let weak = this.me.clone();
        this.entry.buffer().connect_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.text_changed();
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = this.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let enter = key == gdk::Key::Return || key == gdk::Key::KP_Enter;
            // Shift+Enter keeps its meaning of a new line.
            if enter && !modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                if let Some(this) = weak.upgrade() {
                    this.send_text();
                }
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::Escape
                && let Some(this) = weak.upgrade().filter(|this| this.reply_bar.is_visible())
            {
                this.leave_bar();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        this.entry.add_controller(keys);

        let weak = this.me.clone();
        attach.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.attach(button);
            }
        });
        this.take_files();
        let weak = this.me.clone();
        reply_close.connect_clicked(move |_| {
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
        this.show_search.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.start_search();
            }
        });
        let weak = this.me.clone();
        this.show_media.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.open_shared();
            }
        });
        let weak = this.me.clone();
        discard.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop_recording(false);
            }
        });
        let weak = this.me.clone();
        record_send.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.stop_recording(true);
            }
        });
        for (button, video) in [(&this.call_voice, false), (&this.call_video, true)] {
            let weak = this.me.clone();
            button.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                let Some((account, chat)) = this.key() else { return };
                let (client, toast) = (this.client.clone(), this.toast.clone());
                glib::spawn_future_local(async move {
                    let action = CallAction::Start { chat, video };
                    if let Err(e) = client.request(Request::Call { account, action }).await {
                        toast(format!("{e:#}"));
                    }
                });
            });
        }

        let weak = this.me.clone();
        this.keep_media.connect_activate(move |action, _| {
            let Some(this) = weak.upgrade() else { return };
            let Some((account, chat)) = this.key() else { return };
            let keep = !action.state().and_then(|state| state.get::<bool>()).unwrap_or(false);
            // The mark changes when the daemon says that the chat did.
            let (client, toast) = (this.client.clone(), this.toast.clone());
            glib::spawn_future_local(async move {
                if let Err(e) = client.request(Request::SetChatKeepMedia { account, chat, keep }).await {
                    toast(tr_dyn(&format!("{e:#}")));
                }
            });
        });

        let adjustment = this.scroller.vadjustment();
        let weak = this.me.clone();
        adjustment.connect_value_changed(move |adj| {
            stage::moved();
            let Some(this) = weak.upgrade() else { return };
            this.stick.set(adj.value() + adj.page_size() >= adj.upper() - STICK_MARGIN);
            // Only a list taller than the view can be scrolled towards its start.
            if adj.value() < 200.0 && adj.upper() > adj.page_size() {
                this.load_older(true);
            }
        });
        let weak = this.me.clone();
        adjustment.connect_changed(move |adj| {
            stage::moved();
            let Some(this) = weak.upgrade() else { return };
            this.look_at_width();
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
                adj.set_value(to.unwrap_or(adj.upper() - adj.page_size()));
                if let Some(this) = weak.upgrade() {
                    this.moving.set(this.moving.get() - 1);
                }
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
        Rc::new(bubbles::Context {
            client: self.client.clone(),
            player: self.player.clone(),
            transfers: self.transfers.clone(),
            avatar: self.face(),
            group: self.state.borrow().chat.as_ref().is_some_and(|c| c.kind != ChatKind::Direct),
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
            return;
        }
        let ctx = self.context();
        let bubbles: Vec<gtk::Widget> = {
            let st = self.state.borrow();
            let all = st.messages();
            let build = |run: &std::ops::Range<usize>| {
                let parts = &all[run.clone()];
                let answered = parts.iter().find_map(|m| m.reply_to.as_ref());
                let quoted = answered.and_then(|id| all.iter().find(|m| m.id == *id)).copied();
                bubbles::build(parts, &ctx, quoted)
            };
            runs.iter().map(build).collect()
        };
        for (run, bubble) in runs.into_iter().zip(bubbles) {
            let first = run.start;
            self.hold_above(&self.state.borrow().items[first].row);
            let mut st = self.state.borrow_mut();
            let parts = st.items[run.clone()].iter().map(|i| i.msg.id.clone()).collect();
            for (at, item) in st.items[run].iter_mut().enumerate() {
                if let Some(old) = item.bubble.take() {
                    item.row.remove(&old.widget);
                }
                item.row.set_visible(at == 0);
                item.has_file = bubbles::has_file(&item.msg);
                item.stale = false;
            }
            st.items[first].row.append(&bubble);
            st.items[first].bubble = Some(Bubble { widget: bubble, parts });
        }
    }

    /// Keeps what is on screen where it is when a row above it is about to
    /// change its height.
    fn hold_above(&self, row: &gtk::Box) {
        let top = row.compute_bounds(&self.list).filter(|place| place.height() > 0.0).map(|place| place.y());
        if row.is_mapped() && top.is_some_and(|top| ((top as f64) + (self.list.margin_top() as f64)) < self.scroller.vadjustment().value()) {
            self.hold_place();
        }
    }

    /// Whether what comes after these items goes above everything on screen:
    /// the last of them that has a place ends there, or none has one. What goes
    /// further down moves only what is under it.
    fn is_out_above(&self, items: &[Item]) -> bool {
        let place = |item: &Item| item.row.compute_bounds(&self.list).filter(|place| item.row.get_visible() && place.height() > 0.0);
        let end = items.iter().rev().find_map(place).map(|place| (place.y() + place.height()) as f64);
        end.is_none_or(|end| end + (self.list.margin_top() as f64) <= self.scroller.vadjustment().value())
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

    /// The window changed between phone and desktop: pictures take another
    /// size.
    pub fn refit(&self) {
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
        self.stop_recording(false);
        self.stop_typing();
        self.clear();
        let written = self.text();
        let draft = {
            let mut st = self.state.borrow_mut();
            // What was being written stays with its chat and comes back
            // with it.
            let left = match st.editing.take() {
                Some(editing) => Draft { text: editing.before, edit: Some((editing.message, written)) },
                None => Draft { text: written, edit: None },
            };
            if let Some(key) = st.chat.as_ref().map(|c| (c.account.clone(), c.id.clone())) {
                if left.text.trim().is_empty() && left.edit.is_none() {
                    st.drafts.remove(&key);
                } else {
                    st.drafts.insert(key, left);
                }
            }
            st.chat = Some(chat.clone());
            st.store_more = false;
            st.net_more = true;
            st.history_error = None;
            st.history_tries = 0;
            st.reply_to = None;
            st.target = None;
            st.typing_users.clear();
            st.recording_users.clear();
            let key = (chat.account.clone(), chat.id.clone());
            st.moved.remove(&key);
            st.drafts.remove(&key).unwrap_or_default()
        };
        self.stack.set_visible_child_name("chat");
        self.sticker_toggle.set_active(false);
        self.reply_bar.set_visible(false);
        self.hunting.set_visible(false);
        self.fill_entry(&draft.text);
        if let Some((message, text)) = draft.edit {
            self.start_edit(message, &text);
        }
        self.dress_action();
        self.stick.set(true);
        self.prepend_from.set(None);
        self.calls.set(can_call(account, &chat));
        self.update_header(&chat);
        self.load_newest();
    }

    /// Loads the chat on screen again from the store. After the daemon was
    /// out of reach its events were missed, and with them new messages and
    /// the changes to the ones shown.
    pub fn reload(&self) {
        if self.state.borrow().chat.is_some() {
            self.load_newest();
        }
    }

    /// The chat `old` is this one from now on. When it is on screen it stays
    /// there, with what is being written or recorded; its messages, which may
    /// go by other ids as well, come again in their place.
    pub fn renamed(&self, old: &str, chat: &Chat, account: Option<&Account>) {
        let left = self.state.borrow_mut().renamed(old, chat);
        let Some(left) = left else { return };
        log::info!("[ui] the conversation goes on under another id");
        self.calls.set(can_call(account, chat));
        self.update_header(chat);
        if !left.text.trim().is_empty() {
            let written = self.text();
            self.fill_entry(&unsent_first(&left.text, &written));
        }
        if let Some((message, text)) = left.edit {
            self.start_edit(message, &text);
        }
        self.search.renamed((chat.account.clone(), chat.id.clone()));
        let (loaded, opening) = {
            let st = self.state.borrow();
            (st.items.len() as u32, st.opening)
        };
        self.load(loaded.max(PAGE), !opening);
        if self.shared.borrow().is_some() {
            self.open_shared();
        }
    }

    /// The messages came again after their chat was renamed: what is being
    /// answered, changed or looked at goes by the ids they have now. `before`
    /// are those that were here.
    fn follow_ids(&self, before: &[Message]) {
        let moved: Vec<Message> = {
            let mut st = self.state.borrow_mut();
            let now: Vec<Message> = st.items.iter().map(|i| i.msg.clone()).collect();
            let State { reply_to, editing, target, .. } = &mut *st;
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
    fn take_off(&self, row: &gtk::Box) {
        let mut next = row.first_child();
        while let Some(child) = next {
            next = child.next_sibling();
            if let Some(popover) = child.downcast_ref::<gtk::Popover>() {
                popover.popdown();
                popover.unparent();
            }
        }
        self.list.remove(row);
    }

    /// Asks the store for the newest messages of the chat.
    fn load_newest(&self) {
        self.load(PAGE, false);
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
            st.opening = true;
            st.early.clear();
            st.generation += 1;
            (request, st.generation)
        };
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
                    let before = this.clear();
                    {
                        let mut st = this.state.borrow_mut();
                        st.store_more = more;
                        // What the network said of its own is still so.
                        st.net_more |= !again;
                        st.history_error = None;
                        st.history_tries = 0;
                    }
                    if again {
                        this.hold_place();
                    } else {
                        this.stick.set(true);
                        this.prepend_from.set(None);
                    }
                    this.add_page(messages);
                    if again {
                        let before: Vec<Message> = before.iter().map(|i| i.msg.clone()).collect();
                        this.follow_ids(&before);
                    }
                    short
                }
                Ok(_) => false,
                Err(e) => {
                    (this.toast)(tr_dyn(&format!("{e:#}")));
                    false
                }
            };
            let early = {
                let mut st = this.state.borrow_mut();
                st.loading = false;
                st.opening = false;
                std::mem::take(&mut st.early)
            };
            for reported in early {
                match reported {
                    Early::Messages(messages) => this.report(messages),
                    Early::Removed(id) => this.forget(&id),
                }
            }
            this.look_for_target();
            if short {
                // Little or nothing stored yet: ask the network right away.
                this.load_older(false);
            }
        });
    }

    /// Forgets the chat, e.g. when it was removed.
    pub fn close(&self) {
        self.show_messages();
        self.stop_recording(false);
        self.leave_bar();
        self.hunting.set_visible(false);
        self.stack.set_visible_child_name("empty");
        self.page.set_title(tr("Chats"));
        self.clear();
        let mut st = self.state.borrow_mut();
        st.chat = None;
        st.target = None;
        st.opening = false;
        st.early.clear();
        st.generation += 1;
    }

    /// Ends a recording under way and keeps it in the recorder row. Called
    /// when the conversation goes out of sight, when a call takes the
    /// microphone and at the longest length: nothing keeps recording unseen
    /// or without end, and nothing recorded is lost either.
    pub fn finish_recording(&self) {
        let Some(recorder) = self.state.borrow_mut().recorder.take() else { return };
        self.end_recording_notice();
        match recorder.finish() {
            Ok(Some(recording)) => self.hold_recording(voice(recording)),
            Ok(None) => self.too_short(),
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                self.composer.set_visible_child_name("text");
            }
        }
    }

    fn too_short(&self) {
        self.composer.set_visible_child_name("text");
        (self.toast)(tr("Recording too short").to_string());
    }

    pub fn update_header(&self, chat: &Chat) {
        if !self.is_current(&chat.account, &chat.id) {
            return;
        }
        self.title.set_title(&chat.name);
        self.keep_media.set_state(&chat.keep_media.to_variant());
        self.dress_buttons();
        self.page.set_title(if chat.name.is_empty() { tr("Chats") } else { &chat.name });
        let typing = {
            let mut st = self.state.borrow_mut();
            st.chat = Some(chat.clone());
            bubbles::activity_text(&st.typing_users, &st.recording_users, chat.kind != ChatKind::Direct)
        };
        let subtitle = if typing.is_empty() { chat.network.clone().unwrap_or_default() } else { typing };
        self.title.set_subtitle(&subtitle);
    }

    /// The buttons of the header, for what the chat and the service can do.
    fn dress_buttons(&self) {
        let searching = self.is_searching();
        for button in [&self.call_voice, &self.call_video] {
            button.set_visible(self.calls.get() && !searching);
        }
        let entries = [
            (&self.show_media, feature::SEARCH),
            (&self.show_search, feature::SEARCH),
            (&self.keep_media, feature::STORAGE),
        ];
        for (action, needs) in entries {
            action.set_enabled(self.client.has(needs));
        }
        self.leave_search.set_visible(searching);
        self.more.set_visible(!searching && entries.iter().any(|(action, _)| action.is_enabled()));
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
        let current = {
            let mut st = self.state.borrow_mut();
            note(&mut st);
            st.chat.clone()
        };
        if let Some(chat) = current {
            self.update_header(&chat);
        }
    }

    /// The linked accounts changed.
    pub fn set_accounts(&self, accounts: &[Account]) {
        self.state.borrow_mut().accounts = accounts.to_vec();
        self.stickers.set_accounts(accounts);
    }

    /// The sticker library changed in the daemon.
    pub fn stickers_changed(&self) {
        self.stickers.changed();
    }

    /// Applies new or changed messages reported by the daemon.
    pub fn messages(&self, account: &str, chat: &str, messages: Vec<Message>) {
        if !self.is_current(account, chat) {
            return;
        }
        if let Some(shared) = self.shared.borrow().as_ref() {
            shared.messages(account, chat, &messages);
        }
        if self.state.borrow().opening {
            self.state.borrow_mut().early.push(Early::Messages(messages));
            return;
        }
        self.report(messages);
    }

    pub fn remove(&self, account: &str, chat: &str, id: &str) {
        if !self.is_current(account, chat) {
            return;
        }
        self.search.forget(id);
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
    /// loaded window: those come, as they are by then, with their page.
    fn report(&self, messages: Vec<Message>) {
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
                self.place(m, Way::Reported);
            }
        }
        self.draw();
    }

    /// Takes a message off the list.
    fn forget(&self, id: &str) {
        self.drop_item(id);
        self.draw();
    }

    /// The same, with the bubbles still to be drawn.
    fn drop_item(&self, id: &str) {
        self.leave_edit_of(id);
        let mut st = self.state.borrow_mut();
        if let Some(pos) = st.items.iter().position(|i| i.msg.id == id) {
            let item = st.items.remove(pos);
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
    /// row.
    fn place(&self, m: Message, way: Way) {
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
                self.insert(at, m, has_file);
                self.requote(&id);
                return;
            }
            Put::Stays(at) => (at, at),
            Put::Moves { from, to } => (from, to),
        };
        {
            let st = self.state.borrow();
            // A download ends with the very same message: only its file has come.
            if st.items[from].msg == m && st.items[from].has_file == has_file {
                return;
            }
        }
        {
            let mut st = self.state.borrow_mut();
            let mut item = st.items.remove(from);
            (item.msg, item.stale) = (m, true);
            if from != to {
                let after = to.checked_sub(1).map(|at| st.items[at].row.clone());
                self.list.reorder_child_after(&item.row, after.as_ref());
            }
            st.items.insert(to, item);
        }
        for at in [from, from + 1, to, to + 1] {
            self.fix_header(at);
        }
        self.requote(&id);
    }

    /// Gives a new message its row.
    fn insert(&self, at: usize, m: Message, has_file: bool) {
        let row = gtk::Box::new(gtk::Orientation::Vertical, 6);
        row.add_css_class("message");
        {
            let mut st = self.state.borrow_mut();
            if at < st.items.len() && self.is_out_above(&st.items[..at]) {
                self.hold_place();
            }
            let after = at.checked_sub(1).map(|at| st.items[at].row.clone());
            self.list.insert_child_after(&row, after.as_ref());
            st.items.insert(at, Item { msg: m, row, header: None, bubble: None, has_file, stale: true });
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
                label.add_css_class("caption");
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
        let (request, from_store, generation) = {
            let mut st = self.state.borrow_mut();
            let Some(chat) = st.chat.clone() else { return };
            if st.loading || !(st.store_more || st.net_more) {
                return;
            }
            st.loading = true;
            let request = if st.store_more {
                let oldest = st.oldest();
                let loaded = st.items.iter().filter(|i| Some(i.msg.ts) == oldest).count();
                let (before, limit) = rows::older_page(oldest, loaded);
                Request::GetMessages { account: chat.account, chat: chat.id, before, limit }
            } else {
                Request::LoadOlder { account: chat.account, chat: chat.id }
            };
            (request, st.store_more, st.generation)
        };
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let Some(this) = weak.upgrade() else { return };
            if this.state.borrow().generation != generation {
                return;
            }
            let (pause, again) = match reply {
                Ok(Reply::Messages { messages, more }) => {
                    if from_store {
                        this.state.borrow_mut().store_more = more;
                        this.add_page(messages);
                    } else {
                        // What the network returned went into the store. It
                        // also arrives as an event, but this answer may come
                        // before that, and then the event is not shown.
                        let mut st = this.state.borrow_mut();
                        st.net_more = more;
                        st.store_more = more;
                    }
                    let mut st = this.state.borrow_mut();
                    st.history_error = None;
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
                    // What the user wanted to go to cannot be reached now.
                    let hunted = this.state.borrow_mut().target.take().is_some();
                    this.hunting.set_visible(false);
                    if by_user || hunted {
                        // Scrolling up again asks again.
                        let repeated = this.state.borrow_mut().history_error.replace(text.clone()).as_ref() == Some(&text);
                        if !repeated || hunted {
                            (this.toast)(tr_dyn(&text));
                        }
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
            glib::timeout_future(pause).await;
            {
                let mut st = this.state.borrow_mut();
                if st.generation != generation {
                    return;
                }
                st.loading = false;
            }
            this.look_for_target();
            if again {
                this.load_older(by_user);
            }
        });
    }

    /// Puts text in the entry without it counting as the user typing.
    fn fill_entry(&self, text: &str) {
        self.filling.set(true);
        self.entry.buffer().set_text(text);
        self.filling.set(false);
    }

    /// The button beside the entry: it records, sends or changes a message.
    fn dress_action(&self) {
        let empty = self.text().trim().is_empty();
        let editing = self.state.borrow().editing.is_some();
        let (icon, tip) = if editing {
            ("object-select-symbolic", tr("Edit"))
        } else if empty {
            ("audio-input-microphone-symbolic", tr("Record a voice message"))
        } else {
            ("mail-send-symbolic", tr("Send"))
        };
        self.action.set_icon_name(icon);
        self.action.set_tooltip_text(Some(tip));
        // A message cannot be changed into nothing.
        self.action.set_sensitive(!(editing && empty));
    }

    fn text_changed(&self) {
        self.dress_action();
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

    /// Shows over the entry what is done with it: a title and the text of the
    /// message it is about.
    fn show_bar(&self, title: &str, about: &Message) {
        self.reply_label.set_text(&format!("{title}\n{}", bubbles::one_line(&bubbles::summary(about))));
        self.reply_bar.set_visible(true);
        if self.composer.visible_child_name().as_deref() == Some("text") {
            self.entry.grab_focus();
        }
    }

    /// Leaves the message that is answered, or the one that is changed.
    fn leave_bar(&self) {
        self.stop_edit();
        self.set_reply(None);
    }

    fn set_reply(&self, message: Option<Message>) {
        match &message {
            Some(m) => {
                self.stop_edit();
                let who = if m.outgoing { tr("You").to_string() } else { m.sender_name.clone() };
                self.show_bar(&trf("Replying to {}", &who), m);
            }
            None => self.reply_bar.set_visible(false),
        }
        self.state.borrow_mut().reply_to = message;
    }

    /// The message that is answered, for what is sent now. The bar goes.
    fn take_reply(&self) -> Option<Message> {
        let replied = self.state.borrow_mut().reply_to.take()?;
        self.reply_bar.set_visible(false);
        Some(replied)
    }

    /// Answers a message again when what was sent did not leave, unless the
    /// user went on to something else.
    fn reply_again(&self, key: &(String, String), replied: Option<Message>) {
        let free = {
            let st = self.state.borrow();
            st.reply_to.is_none() && st.editing.is_none()
        };
        if replied.is_some() && free && self.is_still_current(key) {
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
        self.stick.set(true);
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::SendText { account: account.clone(), chat: chat.clone(), body: body.clone(), reply_to };
            let Err(e) = client.request(request).await else { return };
            let Some(this) = weak.upgrade() else { return };
            (this.toast)(tr_dyn(&format!("{e:#}")));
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
            let mut st = self.state.borrow_mut();
            let key = st.called_now(key);
            let draft = st.drafts.entry(key).or_default();
            draft.text = unsent_first(body, &draft.text);
            return;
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
        self.stick.set(true);
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let request = Request::SendMedia { account: account.clone(), chat: chat.clone(), media: media.clone() };
            let Err(e) = client.request(request).await else { return };
            log::warn!("[ui] sending a recording: {e:#}");
            let Some(this) = weak.upgrade() else { return };
            (this.toast)(tr("Could not send the file").to_string());
            let free = {
                let st = this.state.borrow();
                st.recorder.is_none() && st.unsent.is_none()
            };
            let key = (account, chat);
            if free && this.is_still_current(&key) {
                this.hold_recording(media);
                this.reply_again(&key, replied);
            } else {
                // Nothing refers to the file and there is nowhere to offer it.
                let _ = std::fs::remove_file(&media.path);
            }
        });
    }

    /// Keeps a finished recording in the recorder row, where it can be sent
    /// or discarded.
    fn hold_recording(&self, media: OutgoingMedia) {
        // The dot tells of a microphone that is open.
        self.record_dot.set_visible(false);
        self.record_time.set_text(&bubbles::duration(media.duration_ms.unwrap_or(0)));
        self.record_level.set_value(0.0);
        self.composer.set_visible_child_name("record");
        self.state.borrow_mut().unsent = Some(media);
    }

    fn send_sticker(&self, sticker: String) {
        let Some((account, chat)) = self.key() else { return };
        let replied = self.take_reply();
        let reply_to = self.quoted_by_media(&account, replied.as_ref());
        self.stick.set(true);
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

    fn start_recording(&self) {
        let Some((account, _)) = self.key() else { return };
        {
            let st = self.state.borrow();
            if st.recorder.is_some() || st.unsent.is_some() {
                return;
            }
        }
        if !audio::can_record() {
            (self.toast)(tr("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base).").to_string());
            return;
        }
        // Playback would leak into the recording.
        self.player.pause();
        match Recorder::start(&account) {
            Ok(recorder) => {
                self.state.borrow_mut().recorder = Some(recorder);
                self.record_dot.set_visible(true);
                self.record_time.set_text("0:00");
                self.record_level.set_value(0.0);
                self.composer.set_visible_child_name("record");
                self.tell_recording();
                let weak = self.me.clone();
                glib::timeout_add_local(Duration::from_millis(100), move || {
                    let Some(this) = weak.upgrade() else { return glib::ControlFlow::Break };
                    let shown = this.state.borrow().recorder.as_ref().map(|r| (r.elapsed(), r.level()));
                    let Some((elapsed, level)) = shown else { return glib::ControlFlow::Break };
                    if elapsed >= RECORDING_LIMIT {
                        this.finish_recording();
                        return glib::ControlFlow::Break;
                    }
                    this.record_time.set_text(&bubbles::duration(elapsed.as_millis() as u64));
                    this.record_level.set_value(level as f64);
                    this.tell_recording();
                    glib::ControlFlow::Continue
                });
            }
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                (self.toast)(tr("Could not record audio").to_string());
            }
        }
    }

    /// Tells the others in the chat, every few seconds, that a voice message
    /// is being recorded, where the network has that.
    fn tell_recording(&self) {
        let Some((account, chat)) = self.key() else { return };
        if !self.client.has(feature::RECORDING) || !self.features(&account).recording {
            return;
        }
        {
            let mut st = self.state.borrow_mut();
            if st.recording_told.as_ref().is_some_and(|(_, at)| at.elapsed() < RECORDING_NOTICE) {
                return;
            }
            st.recording_told = Some(((account.clone(), chat.clone()), Instant::now()));
        }
        self.client.send(Request::Typing { account, chat, active: true, voice: true });
    }

    fn end_recording_notice(&self) {
        let told = self.state.borrow_mut().recording_told.take();
        if let Some(((account, chat), _)) = told {
            self.client.send(Request::Typing { account, chat, active: false, voice: true });
        }
    }

    /// Ends the recording, sending it or throwing it away. The same goes
    /// for a finished one that waits in the recorder row.
    fn stop_recording(&self, send: bool) {
        let (recorder, unsent) = {
            let mut st = self.state.borrow_mut();
            (st.recorder.take(), st.unsent.take())
        };
        self.end_recording_notice();
        self.composer.set_visible_child_name("text");
        if let Some(media) = unsent {
            if send {
                self.send_voice(media);
            } else {
                let _ = std::fs::remove_file(&media.path);
            }
        }
        let Some(recorder) = recorder else { return };
        if !send {
            recorder.cancel();
            return;
        }
        match recorder.finish() {
            Ok(Some(recording)) => self.send_voice(voice(recording)),
            Ok(None) => self.too_short(),
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                (self.toast)(tr("Could not record audio").to_string());
            }
        }
    }
}

/// A finished recording as the voice message to send.
fn voice(recording: Recording) -> OutgoingMedia {
    OutgoingMedia {
        kind: MediaKind::Voice,
        path: recording.path.to_string_lossy().into_owned(),
        mime: Some("audio/ogg; codecs=opus".into()),
        caption: None,
        duration_ms: Some(recording.duration_ms),
        waveform: recording.waveform,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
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
        let draft = |text: &str| Draft { text: text.into(), edit: None };
        let mut state = State { chat: Some(chat("old")), reply_to: Some(of("old", "m")), ..Default::default() };
        state.editing = Some(Editing { message: of("old", "n"), before: "half".into() });
        state.recording_told = Some((key("old"), Instant::now()));
        state.drafts = HashMap::from([(key("other"), draft("later"))]);

        assert!(state.renamed("old", &chat("new")).is_some());
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("new"));
        assert_eq!(state.reply_to.as_ref().map(|m| m.chat.as_str()), Some("new"));
        assert_eq!(state.editing.as_ref().map(|e| (e.message.chat.as_str(), e.before.as_str())), Some(("new", "half")));
        assert_eq!(state.recording_told.as_ref().map(|told| &told.0), Some(&key("new")));
        assert_eq!(state.drafts.keys().collect::<Vec<_>>(), [&key("other")]);
        // What comes back for the old id belongs to the new one, also when it
        // changes once more and back.
        assert_eq!(state.called_now(&key("old")), key("new"));
        assert_eq!(state.called_now(&key("other")), key("other"));
        assert!(state.renamed("new", &chat("newer")).is_some() && state.called_now(&key("old")) == key("newer"));
        assert!(state.renamed("newer", &chat("new")).is_some() && state.called_now(&key("old")) == key("new"));

        // One that is not on screen has its draft.
        assert!(state.renamed("other", &chat("another")).is_none());
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("new"));
        assert_eq!(state.drafts.remove(&key("another")).map(|d| d.text).as_deref(), Some("later"));
        // Of two that are one now, what was written in both.
        state.drafts = HashMap::from([(key("one"), draft("first")), (key("two"), draft("second"))]);
        assert!(state.renamed("one", &chat("two")).is_none());
        assert_eq!(state.drafts.remove(&key("two")).map(|d| d.text).as_deref(), Some("first\nsecond"));
        // The one on screen takes another one in: its messages are more now.
        assert!(state.renamed("three", &chat("new")).is_some());
    }

    #[test]
    fn what_was_left_in_a_chat_goes_on_in_the_open_one_that_it_is_now() {
        let key = |id: &str| ("a".to_string(), id.to_string());
        let chat = |id: &str| Chat { account: "a".into(), id: id.into(), ..Chat::default() };
        let of = |chat: &str, id: &str| Message { account: "a".into(), chat: chat.into(), id: id.into(), ..Default::default() };
        let left = |text: &str, edit: Option<&str>| Draft { text: text.into(), edit: edit.map(|text| (of("luis", "m"), text.into())) };
        let open = |id: &str, drafts: Vec<(&str, Draft)>| State {
            chat: Some(chat(id)),
            drafts: drafts.into_iter().map(|(id, draft)| (key(id), draft)).collect(),
            ..Default::default()
        };
        // Luis turns out to be Ana, whose conversation is open.
        let mut state = open("ana", vec![("luis", left("for Luis", Some("changed")))]);
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert_eq!(goes_on.text, "for Luis");
        let (message, text) = goes_on.edit.unwrap();
        assert_eq!((message.id.as_str(), message.chat.as_str(), text.as_str()), ("m", "ana", "changed"));
        assert!(state.drafts.is_empty());

        // His is the one that is open, and hers was left.
        let mut state = open("luis", vec![("ana", left("for Ana", None))]);
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert_eq!((goes_on.text.as_str(), goes_on.edit.is_none()), ("for Ana", true));
        assert_eq!(state.chat.as_ref().map(|c| c.id.as_str()), Some("ana"));
        assert!(state.drafts.is_empty());
        // It is told of once more.
        let again = state.renamed("luis", &chat("ana")).unwrap();
        assert!(again.text.is_empty() && again.edit.is_none());

        // The entry has the text of a message that is being changed: the rest
        // comes after that.
        let mut state = open("ana", vec![("luis", left("for Luis", Some("changed")))]);
        state.editing = Some(Editing { message: of("ana", "n"), before: "for Ana".into() });
        let goes_on = state.renamed("luis", &chat("ana")).unwrap();
        assert!(goes_on.text.is_empty() && goes_on.edit.is_none());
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
