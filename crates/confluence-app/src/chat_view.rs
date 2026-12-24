//! The conversation page: message list, composer and voice recorder.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::*;

use crate::audio::{self, Player, Queue, Recorder, Recording, Track};
use crate::bubbles::{self, Action};
use crate::client::Client;
use crate::i18n::{tr, tr_dyn, trf};
use crate::sticker_panel::StickerPanel;
use crate::toasts::Toast;
use crate::transfers::{self, Transfers, View};
use crate::viewer::{self, Viewer};
use crate::{fit, motion, pictures, stage};

/// Messages fetched from the store per page.
const PAGE: u32 = 40;
/// Distance from the bottom, in pixels, within which new messages keep the
/// view pinned to the end.
const STICK_MARGIN: f64 = 80.0;
/// Rest between two pages of history, for the list to settle.
const SETTLE: Duration = Duration::from_millis(300);
/// Rest after a page of history failed, before another one is asked for.
const RETRY_PAUSE: Duration = Duration::from_secs(5);
/// Longest rest between two tries of a page nobody scrolled for.
const RETRY_LIMIT: Duration = Duration::from_secs(60);
/// How often such a page is asked for again by itself. Every try may reach
/// the network, or the user's phone: it is not asked without end.
const RETRY_TRIES: u32 = 5;
/// Pages of the store looked through for a message to go to.
const TARGET_PAGES: u32 = 5;
/// How often a message to go to is looked at again until it has its place,
/// and how many times.
const PLACE_AGAIN: (Duration, u32) = (Duration::from_millis(60), 20);
/// Longest voice message: at this length a recording stops by itself.
const RECORDING_LIMIT: Duration = Duration::from_secs(30 * 60);

struct Item {
    msg: Message,
    /// Holds the optional day header and the bubble.
    row: gtk::Box,
    header: Option<gtk::Label>,
    bubble: gtk::Widget,
    /// Whether the media's file was there when the bubble was built.
    has_file: bool,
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
    /// Time of the oldest message shown as part of the loaded window: the
    /// next page of the store continues from it.
    cursor: Option<Timestamp>,
    /// The first page is on its way; what the daemon reports waits in `early`.
    opening: bool,
    early: Vec<Early>,
    /// The last failure to load history that was shown, so the same one is
    /// not repeated every time the list is scrolled.
    history_error: Option<String>,
    /// Failed tries in a row of the history asked for on opening the chat.
    history_tries: u32,
    reply_to: Option<Message>,
    recorder: Option<Recorder>,
    /// A finished recording that waits in the recorder row to be sent or
    /// discarded: one the daemon did not take, or one that reached the limit.
    unsent: Option<OutgoingMedia>,
    /// A message to go to, and how many older pages may still be looked
    /// through for it.
    target: Option<(String, u32)>,
    /// The picture of the chat, and the file it came from.
    face: Option<(String, gdk::Texture)>,
    typing_sent: bool,
    typing_users: Vec<String>,
    accounts: Vec<Account>,
    /// What was being written in the chats that were left, by account and
    /// chat. A chat can be left without the user asking for it, when a
    /// notification or a call brings another one up.
    drafts: HashMap<(String, String), String>,
    /// Bumped every time the chat is loaded so late replies are dropped.
    generation: u64,
}

/// What to ask the store for to go on before `cursor`, the time of the
/// oldest message of the loaded window. Several messages can share that
/// time (an album, a burst within one second) and only some of them may be
/// loaded, so the page starts at that time again and is made longer by the
/// `loaded` ones that come back with it.
fn older_page(cursor: Option<Timestamp>, loaded: usize) -> (Option<Timestamp>, u32) {
    match cursor {
        Some(ts) => (Some(ts.saturating_add(1)), PAGE.saturating_add(loaded as u32)),
        None => (None, PAGE),
    }
}

/// How long to rest after the history asked for on opening a chat failed
/// for the `tries`-th time in a row: longer every time, up to a limit.
fn retry_pause(tries: u32) -> Duration {
    RETRY_PAUSE.saturating_mul(1 << tries.saturating_sub(1).min(8)).min(RETRY_LIMIT)
}

/// Whether a message the daemon reports lies before the loaded window while
/// the store still has pages to give. It is left for the page that reaches
/// it: shown at once it would become the oldest message and paging would go
/// on from it, jumping over everything in between.
fn before_window(store_more: bool, cursor: Option<Timestamp>, ts: Timestamp) -> bool {
    store_more && cursor.is_some_and(|oldest| ts <= oldest)
}

/// Where a message of a store page goes among the loaded ones, given their
/// `times`. A page comes in the store's order, which times alone do not
/// give: the message follows the page's previous one (at `after`), and the
/// first of a page goes before the loaded ones of its own time.
fn page_slot(times: &[Timestamp], after: Option<usize>, ts: Timestamp) -> usize {
    let first = times.partition_point(|t| *t < ts);
    let last = times.partition_point(|t| *t <= ts);
    after.map_or(first, |after| (after + 1).clamp(first, last))
}

/// The text of an entry after a message that could not be sent is put
/// back in it: the message, and after it what was written since.
fn unsent_first(unsent: &str, written: &str) -> String {
    if written.trim().is_empty() { unsent.to_string() } else { format!("{unsent}\n{written}") }
}

/// Calls go to one person: the networks that have them do not place them
/// in groups or channels.
fn can_call(account: Option<&Account>, chat: &Chat) -> bool {
    account.is_some_and(|a| a.calls) && chat.kind == ChatKind::Direct
}

pub struct ChatView {
    pub page: adw::NavigationPage,
    stack: gtk::Stack,
    title: adw::WindowTitle,
    call_voice: gtk::Button,
    call_video: gtk::Button,
    more: gtk::MenuButton,
    /// The entry of the menu that keeps the files of this chat.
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
    toast: Toast,
    state: RefCell<State>,
    /// Counts the files opened, so that one that comes late does not open
    /// over something else.
    opened: Cell<u64>,
    /// Least width the messages asked for at the last look.
    least: Cell<i32>,
    stick: Cell<bool>,
    /// Height of the list before older messages were inserted above.
    prepend_from: Cell<Option<f64>>,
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
        menu.append(Some(tr("Keep the media of this conversation")), Some("chat.keep-media"));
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
        toasts.set_child(Some(&scroller));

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
        let keep_media = gio::SimpleAction::new_stateful("keep-media", None, &false.to_variant());
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&keep_media);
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

        let this = Rc::new_cyclic(|me| ChatView {
            page,
            stack,
            title,
            call_voice,
            call_video,
            more,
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
            toast,
            state: RefCell::new(State::default()),
            opened: Cell::new(0),
            least: Cell::new(0),
            stick: Cell::new(true),
            prepend_from: Cell::new(None),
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
            if this.text().trim().is_empty() {
                this.start_recording();
            } else {
                this.send_text();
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
            glib::Propagation::Proceed
        });
        this.entry.add_controller(keys);

        let weak = this.me.clone();
        attach.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.pick_file();
            }
        });
        let weak = this.me.clone();
        reply_close.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.set_reply(None);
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
            let adj = adj.clone();
            if this.stick.get() {
                // At the end, the end is what stays in view however the list grew.
                glib::idle_add_local_once(move || adj.set_value(adj.upper() - adj.page_size()));
            } else if let Some(before) = before {
                // Older messages grew the list upwards: stay on the same message.
                let target = adj.value() + (adj.upper() - before);
                glib::idle_add_local_once(move || adj.set_value(target));
            }
        });
        this
    }

    pub fn key(&self) -> Option<(String, String)> {
        self.state.borrow().chat.as_ref().map(|c| (c.account.clone(), c.id.clone()))
    }

    fn is_current(&self, account: &str, chat: &str) -> bool {
        self.state.borrow().chat.as_ref().is_some_and(|c| c.account == account && c.id == chat)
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
                    Action::Reply(m) => this.set_reply(Some(m)),
                    Action::Toast(text) => (this.toast)(text),
                    Action::Play { message, from } => this.play(&message, from),
                    Action::Open(id) => this.open_media(&id),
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
                let messages: Vec<Message> = self.state.borrow().items.iter().map(|i| i.msg.clone()).collect();
                self.viewer.open(messages, id);
            } else {
                viewer::launch(&path, &self.page, &self.toast);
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
        self.rebuild(id);
    }

    /// Gives a message a new bubble for what it is now.
    fn rebuild(&self, id: &str) {
        let Some(m) = self.message(id) else { return };
        let bubble = self.build_bubble(&m);
        let mut st = self.state.borrow_mut();
        if let Some(item) = st.items.iter_mut().find(|i| i.msg.id == id) {
            item.row.remove(&item.bubble);
            item.row.append(&bubble);
            item.bubble = bubble;
            item.has_file = bubbles::has_file(&m);
        }
    }

    /// Files were deleted in bulk: what is shown of them is not here any
    /// more. A message that plays keeps its form until it is over.
    pub fn media_removed(&self) {
        let gone: Vec<String> = {
            let st = self.state.borrow();
            let lost = |i: &&Item| i.has_file && !bubbles::has_file(&i.msg) && !self.player.holds(&transfers::key_of(&i.msg));
            st.items.iter().filter(lost).map(|i| i.msg.id.clone()).collect()
        };
        for id in gone {
            self.rebuild(&id);
        }
    }

    /// Goes to a message of the chat on screen, looking for it in a few
    /// older pages when it is not loaded.
    pub fn scroll_to(&self, message: &str) {
        self.state.borrow_mut().target = Some((message.to_string(), TARGET_PAGES));
        self.look_for_target();
    }

    fn look_for_target(&self) {
        let (id, row) = {
            let mut st = self.state.borrow_mut();
            // Whoever is loading looks again when that is done.
            if st.loading {
                return;
            }
            let Some((id, left)) = st.target.take() else { return };
            let row = st.items.iter().find(|i| i.msg.id == id).map(|i| i.row.clone());
            if row.is_none() && st.store_more && left > 0 {
                st.target = Some((id.clone(), left - 1));
            }
            (id, row)
        };
        match row {
            Some(row) => self.show_row(row, id, PLACE_AGAIN.1),
            None if self.state.borrow().target.is_some() => self.load_older(true),
            None => (self.toast)(tr("That message is too far back to show here").to_string()),
        }
    }

    /// Brings a row to the middle of the view once it has a place.
    fn show_row(&self, row: gtk::Box, id: String, tries: u32) {
        self.stick.set(false);
        let weak = self.me.clone();
        glib::timeout_add_local_once(PLACE_AGAIN.0, move || {
            let Some(this) = weak.upgrade() else { return };
            let adjustment = this.scroller.vadjustment();
            let place = row.compute_bounds(&this.list).filter(|place| place.height() > 0.0 && row.is_mapped());
            let Some(place) = place else {
                if tries > 0 {
                    this.show_row(row, id, tries - 1);
                }
                return;
            };
            let middle = (place.y() + place.height() / 2.0) as f64 + this.list.margin_top() as f64;
            adjustment.set_value(middle - adjustment.page_size() / 2.0);
            let st = this.state.borrow();
            if let Some(item) = st.items.iter().find(|i| i.msg.id == id) {
                motion::flash(&item.bubble);
            }
        });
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
        self.stop_recording(false);
        self.stop_typing();
        self.clear();
        let unsent = self.text();
        let draft = {
            let mut st = self.state.borrow_mut();
            // What was being written stays with its chat and comes back
            // with it.
            if let Some(left) = st.chat.as_ref().map(|c| (c.account.clone(), c.id.clone())) {
                if unsent.trim().is_empty() {
                    st.drafts.remove(&left);
                } else {
                    st.drafts.insert(left, unsent);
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
            st.drafts.remove(&(chat.account.clone(), chat.id.clone())).unwrap_or_default()
        };
        self.stack.set_visible_child_name("chat");
        self.sticker_toggle.set_active(false);
        self.reply_bar.set_visible(false);
        self.fill_entry(&draft);
        self.stick.set(true);
        self.prepend_from.set(None);
        let calls = can_call(account, &chat);
        self.call_voice.set_visible(calls);
        self.call_video.set_visible(calls);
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

    /// Takes every message off the list.
    fn clear(&self) {
        let mut st = self.state.borrow_mut();
        for item in st.items.drain(..) {
            self.list.remove(&item.row);
        }
        st.cursor = None;
    }

    /// Asks the store for the newest messages of the chat. They replace
    /// whatever is on the list; what the daemon reports until they are in
    /// is applied after them.
    fn load_newest(&self) {
        let (request, generation) = {
            let mut st = self.state.borrow_mut();
            let Some(chat) = st.chat.as_ref() else { return };
            let request = Request::GetMessages { account: chat.account.clone(), chat: chat.id.clone(), before: None, limit: PAGE };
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
                    this.clear();
                    {
                        let mut st = this.state.borrow_mut();
                        st.store_more = more;
                        st.net_more = true;
                        st.history_error = None;
                        st.history_tries = 0;
                    }
                    this.stick.set(true);
                    this.prepend_from.set(None);
                    this.add_page(messages);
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
        self.stop_recording(false);
        self.stack.set_visible_child_name("empty");
        self.page.set_title(tr("Chats"));
        self.clear();
        let mut st = self.state.borrow_mut();
        st.chat = None;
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
        self.more.set_visible(self.client.has(feature::STORAGE));
        self.keep_media.set_state(&chat.keep_media.to_variant());
        self.page.set_title(if chat.name.is_empty() { tr("Chats") } else { &chat.name });
        let typing = {
            let mut st = self.state.borrow_mut();
            st.chat = Some(chat.clone());
            bubbles::typing_text(&st.typing_users, chat.kind != ChatKind::Direct)
        };
        let subtitle = if typing.is_empty() { chat.network.clone().unwrap_or_default() } else { typing };
        self.title.set_subtitle(&subtitle);
    }

    pub fn typing(&self, account: &str, chat: &str, users: Vec<String>) {
        if !self.is_current(account, chat) {
            return;
        }
        let current = {
            let mut st = self.state.borrow_mut();
            st.typing_users = users;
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
                before_window(st.store_more, st.cursor, m.ts) && !st.items.iter().any(|i| i.msg.id == m.id)
            };
            if !outside {
                self.upsert(m);
            }
        }
    }

    /// Takes a message off the list.
    fn forget(&self, id: &str) {
        let mut st = self.state.borrow_mut();
        if let Some(pos) = st.items.iter().position(|i| i.msg.id == id) {
            let item = st.items.remove(pos);
            self.list.remove(&item.row);
            drop(st);
            self.fix_header(pos);
        }
    }

    fn build_bubble(&self, m: &Message) -> gtk::Widget {
        let ctx = self.context();
        let st = self.state.borrow();
        let quoted = m.reply_to.as_ref().and_then(|id| st.items.iter().find(|i| i.msg.id == *id)).map(|i| &i.msg);
        bubbles::build(m, &ctx, quoted)
    }

    /// Shows a message the daemon reported just now.
    fn upsert(&self, m: Message) {
        let ts = m.ts;
        // After every message that is not newer, so equal times keep arrival order.
        self.place(m, |times| times.partition_point(|t| *t <= ts));
    }

    /// Shows a page of the store, which comes oldest first in the store's
    /// own order.
    fn add_page(&self, messages: Vec<Message>) {
        let mut previous = None;
        for m in messages {
            let (after, ts) = (previous, m.ts);
            previous = Some(self.place(m, move |times| page_slot(times, after, ts)));
        }
    }

    /// Shows a message and returns its position. One that is already loaded
    /// gets a new bubble where it is; a new one goes where `slot` says,
    /// given the times of the loaded ones.
    fn place(&self, m: Message, slot: impl FnOnce(&[Timestamp]) -> usize) -> usize {
        let has_file = bubbles::has_file(&m);
        let existing = self.state.borrow().items.iter().position(|i| i.msg.id == m.id);
        if let Some(pos) = existing {
            let same = {
                let st = self.state.borrow();
                // A download ends with the very same message: only its file has come.
                st.items[pos].msg == m && st.items[pos].has_file == has_file
            };
            if same {
                return pos;
            }
            let bubble = self.build_bubble(&m);
            let mut st = self.state.borrow_mut();
            let item = &mut st.items[pos];
            item.row.remove(&item.bubble);
            item.row.append(&bubble);
            item.bubble = bubble;
            item.msg = m;
            item.has_file = has_file;
            return pos;
        }

        let bubble = self.build_bubble(&m);
        let row = gtk::Box::new(gtk::Orientation::Vertical, 6);
        row.append(&bubble);
        let pos = {
            let mut st = self.state.borrow_mut();
            let times: Vec<Timestamp> = st.items.iter().map(|i| i.msg.ts).collect();
            let pos = slot(&times).min(times.len());
            if pos < st.items.len() {
                // Not at the end: keep what is on screen where it is.
                self.prepend_from.set(Some(self.scroller.vadjustment().upper()));
            }
            let after = pos.checked_sub(1).map(|p| st.items[p].row.clone());
            self.list.insert_child_after(&row, after.as_ref());
            st.cursor = Some(st.cursor.map_or(m.ts, |oldest| oldest.min(m.ts)));
            st.items.insert(pos, Item { msg: m, row, header: None, bubble, has_file });
            pos
        };
        self.fix_header(pos);
        self.fix_header(pos + 1);
        pos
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
            (true, Some(h)) => item.header = Some(h),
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
                let loaded = st.items.iter().filter(|i| Some(i.msg.ts) == st.cursor).count();
                let (before, limit) = older_page(st.cursor, loaded);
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
                    (SETTLE, !from_store && st.store_more)
                }
                Ok(_) => (SETTLE, false),
                Err(e) => {
                    // Not for good: the account may still be connecting or
                    // the phone asleep, so there may be more all the same.
                    let text = format!("{e:#}");
                    log::warn!("[ui] loading history: {text}");
                    if by_user {
                        // Scrolling up again asks again.
                        let repeated = this.state.borrow_mut().history_error.replace(text.clone()).as_ref() == Some(&text);
                        if !repeated {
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

    fn text_changed(&self) {
        let empty = self.text().trim().is_empty();
        if empty {
            self.action.set_icon_name("audio-input-microphone-symbolic");
            self.action.set_tooltip_text(Some(tr("Record a voice message")));
            self.stop_typing();
        } else {
            self.action.set_icon_name("mail-send-symbolic");
            self.action.set_tooltip_text(Some(tr("Send")));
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

    fn set_reply(&self, message: Option<Message>) {
        match &message {
            Some(m) => {
                let who = if m.outgoing { tr("You").to_string() } else { m.sender_name.clone() };
                self.reply_label.set_text(&format!("{}\n{}", trf("Replying to {}", &who), bubbles::summary(m)));
                self.reply_bar.set_visible(true);
                self.entry.grab_focus();
            }
            None => self.reply_bar.set_visible(false),
        }
        self.state.borrow_mut().reply_to = message;
    }

    fn send_text(&self) {
        let body = self.text().trim().to_string();
        let Some((account, chat)) = self.key() else { return };
        if body.is_empty() {
            return;
        }
        let replied = self.state.borrow_mut().reply_to.take();
        let reply_to = replied.as_ref().map(|m| m.id.clone());
        self.reply_bar.set_visible(false);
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
            if !this.is_current(&account, &chat) {
                // That chat was left meanwhile: it waits there as its draft.
                let mut st = this.state.borrow_mut();
                let draft = st.drafts.entry((account, chat)).or_default();
                *draft = unsent_first(&body, draft);
                return;
            }
            let written = this.text();
            this.fill_entry(&unsent_first(&body, &written));
            if replied.is_some() && this.state.borrow().reply_to.is_none() {
                this.set_reply(replied);
            }
        });
    }

    /// Sends a file to the given account and chat.
    fn send_media(&self, (account, chat): (String, String), media: OutgoingMedia) {
        if self.is_current(&account, &chat) {
            self.stick.set(true);
        }
        let (client, toast) = (self.client.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(Request::SendMedia { account, chat, media }).await {
                log::warn!("[ui] sending a file: {e:#}");
                toast(tr("Could not send the file").to_string());
            }
        });
    }

    /// Sends a finished recording to the chat on screen. One the daemon
    /// does not take goes back to the recorder row.
    fn send_voice(&self, media: OutgoingMedia) {
        let Some((account, chat)) = self.key() else { return };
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
            if free && this.is_current(&account, &chat) {
                this.hold_recording(media);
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
        self.stick.set(true);
        let (client, toast) = (self.client.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            if let Err(e) = client.request(Request::SendSticker { account, chat, sticker, reply_to: None }).await {
                log::warn!("[ui] sending a sticker: {e:#}");
                toast(tr("Could not send the sticker").to_string());
            }
        });
    }

    fn pick_file(&self) {
        // The file is for the chat the dialog was opened from, whichever
        // one is on screen by the time the user has chosen.
        let Some(target) = self.key() else { return };
        let window = self.page.root().and_downcast::<gtk::Window>();
        let weak = self.me.clone();
        gtk::FileDialog::new().open(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let (Some(this), Ok(file)) = (weak.upgrade(), result) else { return };
            let Some(path) = file.path() else { return };
            let (content_type, _) = gio::content_type_guess(Some(&path), None::<&[u8]>);
            let mime = gio::content_type_get_mime_type(&content_type).map(|m| m.to_string());
            let kind = match mime.as_deref() {
                Some(m) if m.starts_with("image/") => MediaKind::Image,
                Some(m) if m.starts_with("video/") => MediaKind::Video,
                Some(m) if m.starts_with("audio/") => MediaKind::Audio,
                _ => MediaKind::File,
            };
            let media = OutgoingMedia {
                kind,
                path: path.to_string_lossy().into_owned(),
                mime,
                caption: None,
                duration_ms: None,
                waveform: Vec::new(),
                ..Default::default()
            };
            this.send_media(target, media);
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
                    glib::ControlFlow::Continue
                });
            }
            Err(e) => {
                log::warn!("[audio] recording: {e:#}");
                (self.toast)(tr("Could not record audio").to_string());
            }
        }
    }

    /// Ends the recording, sending it or throwing it away. The same goes
    /// for a finished one that waits in the recorder row.
    fn stop_recording(&self, send: bool) {
        let (recorder, unsent) = {
            let mut st = self.state.borrow_mut();
            (st.recorder.take(), st.unsent.take())
        };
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

    /// A message of the store: its id and its time.
    type Stored = (u32, Timestamp);

    /// What the daemon's store answers to `GetMessages`: the `limit` newest
    /// messages before `before`, oldest first, and whether there are more.
    fn store_page(store: &[Stored], before: Option<Timestamp>, limit: u32) -> (Vec<Stored>, bool) {
        let older: Vec<Stored> = store.iter().copied().filter(|m| before.is_none_or(|b| m.1 < b)).collect();
        let from = older.len().saturating_sub(limit as usize);
        (older[from..].to_vec(), from > 0)
    }

    /// What `add_page` does to the list, without the widgets.
    fn merge(items: &mut Vec<Stored>, page: &[Stored]) {
        let mut previous = None;
        for m in page {
            let pos = items.iter().position(|i| i.0 == m.0).unwrap_or_else(|| {
                let times: Vec<Timestamp> = items.iter().map(|i| i.1).collect();
                let pos = page_slot(&times, previous, m.1);
                items.insert(pos, *m);
                pos
            });
            previous = Some(pos);
        }
    }

    /// Pages the whole store in the way the view does, starting from `items`.
    fn page_all(store: &[Stored], items: &mut Vec<Stored>, mut more: bool) {
        let mut rounds = 0;
        while more {
            let cursor = items.iter().map(|i| i.1).min();
            let loaded = items.iter().filter(|i| Some(i.1) == cursor).count();
            let (before, limit) = older_page(cursor, loaded);
            let (page, rest) = store_page(store, before, limit);
            merge(items, &page);
            more = rest;
            rounds += 1;
            assert!(rounds < 100, "paging does not advance");
        }
    }

    #[test]
    fn paging_keeps_messages_that_share_the_time_of_the_oldest_one() {
        // Sixty messages a second apart, except an album of ten sent within
        // one second that the first page cuts in two.
        let store: Vec<Stored> = (0..60).map(|i| (i, if (15..25).contains(&i) { 15_000 } else { i as Timestamp * 1000 })).collect();
        let (first, more) = store_page(&store, None, PAGE);
        assert_eq!(first.first(), Some(&(20, 15_000)), "the album is split by the first page");
        let mut items = Vec::new();
        merge(&mut items, &first);
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn paging_goes_on_when_one_time_fills_more_than_a_page() {
        let store: Vec<Stored> = (0..150).map(|i| (i, if i < 130 { 7000 } else { 8000 + i as Timestamp })).collect();
        let (first, more) = store_page(&store, None, PAGE);
        let mut items = Vec::new();
        merge(&mut items, &first);
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn the_first_page_is_asked_for_without_a_time() {
        assert_eq!(older_page(None, 0), (None, PAGE));
        assert_eq!(older_page(Some(5000), 3), (Some(5001), PAGE + 3));
        assert_eq!(older_page(Some(Timestamp::MAX), 1), (Some(Timestamp::MAX), PAGE + 1));
    }

    #[test]
    fn a_message_before_the_window_waits_for_its_page() {
        // The window reaches back to 5000 and the store has more before it.
        assert!(before_window(true, Some(5000), 1000));
        assert!(before_window(true, Some(5000), 5000));
        assert!(!before_window(true, Some(5000), 5001));
        // With the whole store loaded the message is the network's next one.
        assert!(!before_window(false, Some(5000), 1000));
        // Nothing loaded yet: there is no window to be before of.
        assert!(!before_window(true, None, 1000));
    }

    #[test]
    fn an_old_message_reported_early_does_not_hide_what_lies_between() {
        let store: Vec<Stored> = (0..100).map(|i| (i, i as Timestamp * 1000)).collect();
        let (first, more) = store_page(&store, None, PAGE);
        let mut items = Vec::new();
        merge(&mut items, &first);
        // A reaction to message 3 is reported while 60 to 99 are shown: it
        // is not part of the window, so paging goes on from message 60.
        let cursor = items.iter().map(|i| i.1).min();
        assert!(before_window(more, cursor, store[3].1));
        page_all(&store, &mut items, more);
        assert_eq!(items, store);
    }

    #[test]
    fn a_page_keeps_the_order_of_the_store_among_equal_times() {
        // 2 and 3 share a time; only 3 is shown.
        let mut items = vec![(3, 20), (4, 30)];
        merge(&mut items, &[(1, 10), (2, 20), (3, 20)]);
        assert_eq!(items, [(1, 10), (2, 20), (3, 20), (4, 30)]);
        // The other half shown: the new one goes after it.
        let mut items = vec![(2, 20), (4, 30)];
        merge(&mut items, &[(1, 10), (2, 20), (3, 20)]);
        assert_eq!(items, [(1, 10), (2, 20), (3, 20), (4, 30)]);
        // A page that starts among equal times goes before the loaded ones.
        let mut items = vec![(3, 20)];
        merge(&mut items, &[(2, 20), (3, 20)]);
        assert_eq!(items, [(2, 20), (3, 20)]);
        assert_eq!(page_slot(&[], None, 5), 0);
        assert_eq!(page_slot(&[10, 20, 30], Some(0), 25), 2);
    }

    #[test]
    fn a_message_that_was_not_sent_comes_back_before_what_was_written_since() {
        assert_eq!(unsent_first("see you at 8", ""), "see you at 8");
        assert_eq!(unsent_first("see you at 8", "  \n"), "see you at 8");
        assert_eq!(unsent_first("see you at 8", "or at 9"), "see you at 8\nor at 9");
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
