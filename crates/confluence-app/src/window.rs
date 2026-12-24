//! The main window: chat list on one side, conversation on the other; on a
//! phone-sized window the two become pages of one stack.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use confluence_core::ipc::{Event, Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::network::GENERIC_ICON;

use crate::audio::{PlayState, Player};
use crate::call::CallScreen;
use crate::chat_view::ChatView;
use crate::client::{Client, Standing};
use crate::i18n::{tr, trf};
use crate::login::{self, LoginListener};
use crate::tab_bar::{Pick, TabBar};
use crate::tabs::{self, Choice, Overview, Trouble};
use crate::toasts::{self, Toast};
use crate::transfers::Transfers;
use crate::viewer::Viewer;
use crate::{fit, forward, mpris, network, player_bar, settings, stage};

type Key = (String, String);

/// Separates account and chat in a row's widget name.
const KEY_SEPARATOR: char = '\u{1f}';
/// Longest that events wait for the lists. A daemon that leaves a request
/// without an answer must not keep them back for good.
const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);
/// How long the program stays for something paused after its window was
/// closed. The controls of the shell can still have it go on.
const PAUSED_LIMIT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// How long the daemon has to come up before the list says that it is not
/// there.
const REACH_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);
/// How long the first lists wait for the settings, which say what is shown of
/// them. The daemon looks for programs before it tells those.
const SETTINGS_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);

struct ChatRow {
    row: gtk::ListBoxRow,
    avatar: adw::Avatar,
    name: gtk::Label,
    preview: gtk::Label,
    time: gtk::Label,
    badge: gtk::Label,
    /// Through which account it comes, where that is not plain to see.
    via: gtk::Label,
    /// The network it belongs to, on its picture and at the edge of the row:
    /// the look the user chose shows one of the two.
    mark: gtk::Image,
    edge: gtk::Box,
    marked: RefCell<Option<String>>,
    avatar_path: RefCell<Option<String>>,
}

impl ChatRow {
    /// Shows the network of its chat, or none.
    fn mark(&self, network: Option<&str>) {
        self.mark.set_visible(network.is_some());
        self.edge.set_visible(network.is_some());
        let Some(id) = network else { return };
        let before = self.marked.replace(Some(id.to_string()));
        if before.as_deref() == Some(id) {
            return;
        }
        self.mark.set_icon_name(Some(network::icon_of(id)));
        for widget in [self.mark.upcast_ref::<gtk::Widget>(), self.edge.upcast_ref()] {
            if let Some(before) = &before {
                widget.remove_css_class(&network::class_of(before));
            }
            widget.add_css_class(&network::class_of(id));
        }
    }
}

/// The name of the program in the header, and under it how the connections
/// are. Of that, the names are cut when there is no room, and never the word
/// that says what is wrong with them.
struct Heading {
    root: gtk::Box,
    line: gtk::Box,
    names: gtk::Label,
    state: gtk::Label,
}

impl Heading {
    fn new() -> Heading {
        let label = |text: &str, class: &str| {
            let label = gtk::Label::new(Some(text));
            label.add_css_class(class);
            label.set_single_line_mode(true);
            label
        };
        let title = label("Confluence", "title");
        title.set_ellipsize(pango::EllipsizeMode::End);
        let (names, state) = (label("", "subtitle"), label("", "subtitle"));
        names.set_ellipsize(pango::EllipsizeMode::End);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.add_css_class("connections");
        line.set_halign(gtk::Align::Center);
        line.set_visible(false);
        line.append(&names);
        line.append(&state);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_valign(gtk::Align::Center);
        root.append(&title);
        root.append(&line);
        Heading { root, line, names, state }
    }

    fn show(&self, trouble: &Trouble) {
        let all = trouble.names.is_empty();
        self.names.set_text(&format!("{}:", trouble.names));
        self.names.set_visible(!all);
        self.state.set_text(&if all { trouble.state.to_string() } else { format!(" {}", trouble.state) });
        self.line.set_visible(!trouble.state.is_empty());
        self.line.set_tooltip_text(Some(trouble.text().as_str()).filter(|text| !text.is_empty()));
    }
}

pub struct MainWindow {
    pub window: adw::ApplicationWindow,
    /// Shows a text over the conversation, or over the list when there is
    /// none on screen.
    toast: Toast,
    split: adw::NavigationSplitView,
    heading: Heading,
    sidebar_view: adw::ToolbarView,
    sidebar: gtk::Stack,
    empty: adw::StatusPage,
    /// What the list says when a toggle leaves nothing in it.
    nothing: adw::StatusPage,
    list: gtk::ListBox,
    list_scroll: gtk::ScrolledWindow,
    tab_bar: Rc<TabBar>,
    /// The networks that have chats.
    overview: RefCell<Overview>,
    /// Which of the chats the list shows.
    choice: RefCell<Choice>,
    /// Whether it is no longer the one the program starts with: the one
    /// remembered is there, or the user chose already.
    chosen: Cell<bool>,
    /// The one the settings hold, once that is known. The one on screen can
    /// be another, where the program went by itself.
    kept: RefCell<Option<Choice>>,
    /// The chat that was opened last. It stays among the unread ones when it
    /// is read by that, until the user chooses what to see again.
    stays: RefCell<Option<Key>>,
    search: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    banner: adw::Banner,
    chat_view: Rc<ChatView>,
    call_screen: Rc<CallScreen>,
    player: Rc<Player>,
    transfers: Rc<Transfers>,
    viewer: Rc<Viewer>,
    /// Keeps the program going while something plays with the window closed.
    background: RefCell<Option<gio::ApplicationHoldGuard>>,
    /// Counts the times that something that plays there was paused or went
    /// on.
    paused: Cell<u64>,
    client: Client,
    accounts: RefCell<Vec<Account>>,
    /// The sticker manager, while its dialog is open.
    sticker_manager: RefCell<Option<Rc<crate::sticker_manager::StickerManager>>>,
    chats: Rc<RefCell<HashMap<Key, Chat>>>,
    rows: RefCell<HashMap<Key, ChatRow>>,
    linked: Cell<bool>,
    /// Whether the accounts and the chats were told once.
    loaded: Cell<bool>,
    /// The daemon has had time enough to come up, and did not.
    out_of_reach: Cell<bool>,
    /// Counts the times it was waited for.
    waits: Cell<u64>,
    /// Whether what the sidebar shows is about to be worked out again.
    stale: Cell<bool>,
    login_listener: RefCell<Option<LoginListener>>,
    /// Rebuilds the accounts dialog while it is open.
    accounts_refresh: RefCell<Option<Rc<dyn Fn()>>>,
    /// Chat to open once the lists are loaded (from a notification click).
    pending_open: RefCell<Option<Key>>,
    /// What the daemon reports while the lists are being fetched.
    held: Held,
    /// Counts the fetches of the lists, one per connection to the daemon.
    fetch: Cell<u64>,
    /// Set when the daemon is of a version that lacks what is needed here,
    /// or speaks another protocol, and could not be replaced.
    mismatch: Cell<bool>,
    me: Weak<MainWindow>,
}

/// Events kept back while the lists are fetched. A list is the state at
/// the moment the daemon answered; an event that arrived before the list
/// was applied would be overwritten by it, so events wait and are applied
/// after the lists, in the order they came. Each one carries the whole
/// account, chat or call, so the last word is always the newest.
#[derive(Default)]
struct Held(RefCell<Option<Vec<Event>>>);

impl Held {
    /// Starts keeping events back. The ones still kept are of an earlier
    /// connection, older than the lists about to be fetched: they go.
    fn start(&self) {
        *self.0.borrow_mut() = Some(Vec::new());
    }

    /// Keeps the event when events are being kept back; gives it back to
    /// be applied right away otherwise.
    fn keep(&self, event: Event) -> Option<Event> {
        match self.0.borrow_mut().as_mut() {
            Some(held) => {
                held.push(event);
                None
            }
            None => Some(event),
        }
    }

    /// Stops keeping events back and returns the ones kept, oldest first.
    fn release(&self) -> Vec<Event> {
        self.0.borrow_mut().take().unwrap_or_default()
    }
}

/// What to do with a program whose window is closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unseen {
    /// Something plays, or is about to.
    Stays,
    /// It is paused: it stays for a while.
    Waits,
    Ends,
}

fn unseen(state: &PlayState) -> Unseen {
    match (&state.track, state.playing) {
        (None, _) => Unseen::Ends,
        (Some(_), true) => Unseen::Stays,
        (Some(_), false) => Unseen::Waits,
    }
}

/// What the sidebar shows under its header.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Loading,
    OutOfReach,
    NoAccounts,
    NoChats,
    /// There are chats, and a toggle hides all of them.
    Nothing,
    List,
}

/// What that depends on.
#[derive(Clone, Copy, Default)]
struct Known {
    chats: bool,
    accounts: bool,
    loaded: bool,
    out_of_reach: bool,
    hidden: bool,
}

fn side(known: Known) -> Side {
    match known {
        Known { chats: true, hidden: true, .. } => Side::Nothing,
        // What was told once stays, also while the daemon is away.
        Known { chats: true, .. } => Side::List,
        Known { out_of_reach: true, .. } => Side::OutOfReach,
        Known { loaded: false, .. } => Side::Loading,
        Known { accounts: true, .. } => Side::NoChats,
        _ => Side::NoAccounts,
    }
}

/// Where a key takes the tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    /// To the one at this place, from zero.
    To(usize),
    /// To the one after this one, or the one before.
    Beside { forward: bool },
}

fn turn(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<Turn> {
    use gdk::ModifierType as M;
    let held = modifiers & (M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK | M::HYPER_MASK | M::META_MASK);
    let shift = held.contains(M::SHIFT_MASK);
    if held - M::SHIFT_MASK != M::CONTROL_MASK {
        return None;
    }
    match key {
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab => Some(Turn::Beside { forward: !shift }),
        _ => {
            let digit = key.to_unicode()?.to_digit(10).filter(|digit| *digit > 0 && !shift)?;
            Some(Turn::To(digit as usize - 1))
        }
    }
}

/// Rows without anything in them yet, for as long as there is nothing to say.
fn placeholders() -> gtk::ScrolledWindow {
    let part = |class: &str, width, height| {
        let part = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        part.add_css_class(class);
        part.set_size_request(width, height);
        part.set_halign(gtk::Align::Start);
        part.set_valign(gtk::Align::Center);
        part
    };
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.add_css_class("placeholders");
    for _ in 0..5 {
        let lines = gtk::Box::new(gtk::Orientation::Vertical, 10);
        lines.set_valign(gtk::Align::Center);
        lines.append(&part("line", 120, 10));
        lines.append(&part("line", 200, 10));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(&part("face", 44, 44));
        row.append(&lines);
        list.append(&row);
    }
    // They ask for no room: what a low window has none for is cut off.
    let cut = gtk::ScrolledWindow::new();
    cut.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
    cut.set_can_target(false);
    cut.set_child(Some(&list));
    cut
}

fn row_key(row: &gtk::ListBoxRow) -> Option<Key> {
    let name = row.widget_name();
    let (account, chat) = name.split_once(KEY_SEPARATOR)?;
    Some((account.to_string(), chat.to_string()))
}

/// Time of the last message as the chat list shows it.
fn list_time(ts: Timestamp) -> String {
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

fn state_text(state: &AccountState) -> String {
    match state {
        AccountState::Offline => tr("Offline").to_string(),
        AccountState::Connecting => tr("Connecting…").to_string(),
        AccountState::Online => tr("Online").to_string(),
        AccountState::NeedsLogin => tr("Needs to be linked again").to_string(),
        AccountState::Error { message } => message.clone(),
    }
}

impl MainWindow {
    pub fn new(app: &adw::Application, client: Client) -> Rc<MainWindow> {
        let everywhere = adw::ToastOverlay::new();
        let conversation = adw::ToastOverlay::new();
        let over_viewer = adw::ToastOverlay::new();
        let lasting = |seconds| {
            let beneath = toasts::over(&conversation, seconds, toasts::on(&everywhere, seconds));
            toasts::over(&over_viewer, seconds, beneath)
        };
        let toast = lasting(toasts::USUAL);
        let player = Player::new(client.clone(), toast.clone());
        let transfers = Transfers::new(client.clone());
        let viewer =
            Viewer::new(client.clone(), player.clone(), transfers.clone(), toast.clone(), &over_viewer, &everywhere);
        let chat_view = ChatView::new(
            client.clone(),
            player.clone(),
            transfers.clone(),
            viewer.clone(),
            &conversation,
            toast.clone(),
        );
        let call_screen = CallScreen::new(client.clone(), toast.clone(), lasting(toasts::BRIEF));

        // Sidebar: header, banner, search, list.
        let menu = gio::Menu::new();
        menu.append(Some(tr("Add account")), Some("app.add-account"));
        menu.append(Some(tr("Accounts")), Some("app.accounts"));
        menu.append(Some(tr("Sticker manager")), Some("app.stickers"));
        menu.append(Some(tr("Settings")), Some("app.settings"));
        menu.append(Some(tr("About Confluence")), Some("app.about"));
        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("open-menu-symbolic");
        menu_button.set_tooltip_text(Some(tr("Menu")));
        menu_button.set_menu_model(Some(&menu));
        menu_button.set_primary(true);
        let search_button = gtk::ToggleButton::new();
        search_button.set_icon_name("system-search-symbolic");
        search_button.set_tooltip_text(Some(tr("Search")));
        let heading = Heading::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&heading.root));
        header.pack_start(&search_button);
        header.pack_end(&menu_button);

        let search = gtk::SearchEntry::new();
        search.set_hexpand(true);
        search.set_placeholder_text(Some(tr("Search")));
        let search_bar = gtk::SearchBar::new();
        search_bar.set_child(Some(&search));
        search_bar.connect_entry(&search);
        search_button.bind_property("active", &search_bar, "search-mode-enabled").bidirectional().sync_create().build();

        let banner = adw::Banner::new("");
        // It shows account names and the networks' own error texts.
        banner.set_use_markup(false);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.add_css_class("navigation-sidebar");
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&list));

        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("chat-message-new-symbolic"));
        let add = gtk::Button::with_label(tr("Add account"));
        add.add_css_class("pill");
        add.add_css_class("suggested-action");
        add.set_halign(gtk::Align::Center);
        add.set_action_name(Some("app.add-account"));
        empty.set_child(Some(&add));

        let nothing = adw::StatusPage::new();
        nothing.add_css_class("compact");
        let show_all = gtk::Button::with_label(tr("Show all"));
        show_all.add_css_class("pill");
        show_all.set_halign(gtk::Align::Center);
        nothing.set_child(Some(&show_all));

        let away = adw::StatusPage::new();
        away.add_css_class("compact");
        away.set_icon_name(Some("network-offline-symbolic"));
        away.set_title(tr("Confluence is not running"));
        let try_again = gtk::Button::with_label(tr("Try again"));
        try_again.add_css_class("pill");
        try_again.set_halign(gtk::Align::Center);
        away.set_child(Some(&try_again));

        let sidebar = gtk::Stack::new();
        // The first one is what it starts with.
        sidebar.add_named(&placeholders(), Some("loading"));
        sidebar.add_named(&away, Some("away"));
        sidebar.add_named(&empty, Some("empty"));
        sidebar.add_named(&nothing, Some("nothing"));
        sidebar.add_named(&scroll, Some("list"));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&banner);
        body.append(&search_bar);
        body.append(&sidebar);
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&header);
        sidebar_view.set_content(Some(&body));
        let sidebar_page = adw::NavigationPage::new(&sidebar_view, "Confluence");
        sidebar_page.set_tag(Some("list"));

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&sidebar_page));
        split.set_content(Some(&chat_view.page));
        split.set_min_sidebar_width(280.0);
        split.set_max_sidebar_width(380.0);
        split.set_vexpand(true);
        // What plays has its bar over both the list and the conversation.
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&split);
        everywhere.set_child(Some(&content));

        let window = adw::ApplicationWindow::new(app);
        window.set_title(Some("Confluence"));
        window.set_default_size(400, 720);
        window.set_size_request(300, 360);
        window.set_content(Some(&viewer.root));
        viewer.listen_to(&window);
        // Below tablet width the list and the conversation take turns.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            640.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));

        let this = Rc::new_cyclic(|me: &Weak<MainWindow>| MainWindow {
            window,
            toast,
            split,
            heading,
            sidebar_view,
            sidebar,
            empty,
            nothing,
            list,
            list_scroll: scroll,
            tab_bar: {
                let weak = me.clone();
                TabBar::new(move |pick| {
                    let Some(this) = weak.upgrade() else { return };
                    this.choose(|choice| match pick {
                        Pick::Tab(tab) => (choice.tab, choice.account) = (tab, None),
                        Pick::Account(account) => choice.account = account,
                        Pick::Unread(on) => choice.unread = on,
                        Pick::Groups(on) => choice.groups = on,
                    });
                })
            },
            overview: RefCell::new(Overview::default()),
            choice: RefCell::new(Choice::default()),
            chosen: Cell::new(false),
            kept: RefCell::new(None),
            stays: RefCell::new(None),
            search,
            search_bar,
            banner,
            chat_view,
            call_screen,
            player,
            transfers,
            viewer,
            background: RefCell::new(None),
            paused: Cell::new(0),
            client,
            accounts: RefCell::new(Vec::new()),
            sticker_manager: RefCell::new(None),
            chats: Rc::new(RefCell::new(HashMap::new())),
            rows: RefCell::new(HashMap::new()),
            linked: Cell::new(false),
            loaded: Cell::new(false),
            out_of_reach: Cell::new(false),
            waits: Cell::new(0),
            stale: Cell::new(false),
            login_listener: RefCell::new(None),
            accounts_refresh: RefCell::new(None),
            pending_open: RefCell::new(None),
            held: Held::default(),
            fetch: Cell::new(0),
            mismatch: Cell::new(false),
            me: me.clone(),
        });

        let weak = this.me.clone();
        narrow.connect_apply(move |_| {
            if let Some(this) = weak.upgrade() {
                this.set_wide(false);
            }
        });
        let weak = this.me.clone();
        narrow.connect_unapply(move |_| {
            if let Some(this) = weak.upgrade() {
                this.set_wide(true);
            }
        });
        this.window.add_breakpoint(narrow);
        this.place_tabs(true);
        this.listen_to_keys();
        let weak = this.me.clone();
        show_all.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.choose(|choice| (choice.unread, choice.groups) = (false, false));
            }
        });
        let weak = this.me.clone();
        try_again.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.client.try_again();
                this.await_service();
                this.refresh_status();
            }
        });
        this.play_along(app, &content);
        let weak = this.me.clone();
        this.chat_view.on_forward(move |message| {
            let Some(this) = weak.upgrade() else { return };
            let chats = this.chats.borrow().values().cloned().collect();
            let accounts = this.accounts.borrow();
            forward::show(&this.window, this.client.clone(), &accounts, chats, message, this.toast.clone());
        });

        // Pinned chats first, then the most recent.
        let chats = this.chats.clone();
        this.list.set_sort_func(move |a, b| {
            let chats = chats.borrow();
            let rank = |row: &gtk::ListBoxRow| {
                row_key(row).and_then(|k| chats.get(&k).map(|c| (c.pinned, c.last_ts))).unwrap_or((false, 0))
            };
            rank(b).cmp(&rank(a)).into()
        });
        let weak = this.me.clone();
        this.list.set_filter_func(move |row| weak.upgrade().is_some_and(|this| this.is_listed(row)));
        let weak = this.me.clone();
        this.search.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.refresh_list();
            }
        });

        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            if let (Some(this), Some(key)) = (weak.upgrade(), row_key(row)) {
                this.open_chat(&key);
            }
        });
        // Notifications stay quiet only for the chat that is really on screen.
        let weak = this.me.clone();
        this.window.connect_is_active_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.report_focus();
            }
        });
        // Nothing plays in a window nobody sees.
        this.window.connect_suspended_notify(|_| stage::moved());
        let weak = this.me.clone();
        this.split.connect_show_content_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.report_focus();
                this.conversation_shown();
            }
        });
        let weak = this.me.clone();
        this.split.connect_collapsed_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.conversation_shown();
            }
        });
        let weak = this.me.clone();
        this.banner.connect_button_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            // A locked account goes straight to its recovery key; anything
            // else is sorted out in the accounts list.
            let reconnect = this.accounts.borrow().iter().any(|a| a.state == AccountState::NeedsLogin);
            let locked = this.accounts.borrow().iter().find(|a| a.needs_verification).map(|a| a.id.clone());
            match locked {
                Some(account) if !reconnect => this.ask_recovery_key(&this.window, &account, this.toast.clone()),
                _ => this.show_accounts(),
            }
        });
        let weak = this.me.clone();
        gio::NetworkMonitor::default().connect_network_metered_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.hint_network();
            }
        });
        this.await_service();
        this.refresh_status();
        this
    }

    /// For sizes that suit a finger and would be too much on a desktop, and
    /// the other way round.
    fn set_wide(&self, wide: bool) {
        if wide {
            self.window.remove_css_class("narrow");
        } else {
            self.window.add_css_class("narrow");
        }
        fit::set_wide(wide);
        self.place_tabs(wide);
        self.chat_view.refit();
        self.viewer.refit();
    }

    /// The tabs are under the header on a desktop, and on a phone at the
    /// bottom, where the thumb is.
    fn place_tabs(&self, wide: bool) {
        let bar = &self.tab_bar.root;
        if bar.parent().is_some() {
            self.sidebar_view.remove(bar);
        }
        if wide {
            self.sidebar_view.add_top_bar(bar);
        } else {
            self.sidebar_view.add_bottom_bar(bar);
        }
        self.tab_bar.moved();
    }

    /// The keys that go from tab to tab. They come before the field with the
    /// focus, which would take some of them.
    fn listen_to_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let (Some(this), Some(turn)) = (weak.upgrade(), turn(key, modifiers)) else { return glib::Propagation::Proceed };
            let on_screen = !this.split.is_collapsed() || !this.split.shows_content();
            if !on_screen || this.viewer.is_open() || this.window.visible_dialog().is_some() || !this.overview.borrow().has_tabs() {
                return glib::Propagation::Proceed;
            }
            let to = {
                let (overview, choice) = (this.overview.borrow(), this.choice.borrow());
                match turn {
                    Turn::To(place) => overview.at(place),
                    Turn::Beside { forward } => Some(overview.beside(choice.tab.as_deref(), forward)),
                }
            };
            if let Some(tab) = to {
                // A search looks in every tab.
                this.search_bar.set_search_mode(false);
                this.choose(|choice| if choice.tab != tab { (choice.tab, choice.account) = (tab, None) });
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    /// Whether the list shows a row now.
    fn is_listed(&self, row: &gtk::ListBoxRow) -> bool {
        let chats = self.chats.borrow();
        let Some(key) = row_key(row) else { return false };
        let Some(chat) = chats.get(&key) else { return false };
        let query = self.search.text().to_lowercase();
        if !query.is_empty() {
            // It looks in every network, and among the archived ones.
            return chat.name.to_lowercase().contains(&query);
        }
        let network = tabs::network_of(chat, &self.accounts.borrow());
        self.choice.borrow().shows(chat, network.as_deref(), self.stays(&key))
    }

    fn stays(&self, key: &Key) -> bool {
        self.stays.borrow().as_ref() == Some(key)
    }

    /// The user chose which chats to see. That is what is remembered, and not
    /// where the program went by itself.
    fn choose(&self, change: impl FnOnce(&mut Choice)) {
        self.chosen.set(true);
        let before = self.choice.borrow().clone();
        let mut next = before.clone();
        change(&mut next);
        if next != before {
            self.stays.take();
            *self.choice.borrow_mut() = next.clone();
            self.refresh_list();
            self.list_scroll.vadjustment().set_value(0.0);
        }
        if !self.client.has(feature::SETTINGS) {
            return;
        }
        let changes = next.changes(&before, self.kept.borrow().as_ref());
        if let Some(changes) = changes {
            *self.kept.borrow_mut() = Some(next);
            self.client.send(Request::SetSettings { changes });
        }
    }

    /// Shows the chats that were chosen the last time, once.
    fn restore(&self, settings: &InterfaceSettings) {
        if self.chosen.replace(true) {
            return;
        }
        *self.choice.borrow_mut() = Choice::remembered(settings);
        // One that a notification opened has to be in the list.
        if let Some(key) = self.chat_view.key() {
            self.reveal(&key);
        }
        self.refresh_list();
    }

    /// Has the list show a chat that is opened from outside of it.
    fn reveal(&self, key: &Key) {
        let next = {
            let chats = self.chats.borrow();
            let Some(chat) = chats.get(key) else { return };
            let network = tabs::network_of(chat, &self.accounts.borrow());
            self.choice.borrow().clone().revealing(chat, network.as_deref(), self.stays(key))
        };
        if *self.choice.borrow() != next {
            *self.choice.borrow_mut() = next;
            self.refresh_list();
        }
    }

    /// Everything around the player: its bar on top of `content`, the
    /// controls of the system, and playing on with the window closed.
    fn play_along(&self, app: &adw::Application, content: &gtk::Box) {
        let weak = self.me.clone();
        let bar = player_bar::build(&self.player, move |(account, chat, message)| {
            let Some(this) = weak.upgrade() else { return };
            let key = (account, chat);
            this.reveal(&key);
            this.open_chat(&key);
            if this.chat_view.key() == Some(key) {
                this.chat_view.scroll_to(&message);
            }
        });
        content.prepend(&bar);
        if let Some(connection) = app.dbus_connection() {
            let weak = self.me.clone();
            mpris::publish(connection, &self.player, move || {
                if let Some(this) = weak.upgrade() {
                    this.window.present();
                }
            });
        }

        let (weak, of) = (self.me.clone(), app.downgrade());
        self.window.connect_close_request(move |window| {
            let (Some(this), Some(app)) = (weak.upgrade(), of.upgrade()) else { return glib::Propagation::Proceed };
            this.viewer.close();
            if unseen(&this.player.state()) != Unseen::Stays {
                return glib::Propagation::Proceed;
            }
            // No microphone stays open in a window nobody sees.
            this.chat_view.finish_recording();
            *this.background.borrow_mut() = Some(app.hold());
            window.set_visible(false);
            this.report_focus();
            log::info!("[ui] the window is closed and playing goes on");
            glib::Propagation::Stop
        });
        let weak = self.me.clone();
        self.viewer.on_cover(move || {
            if let Some(this) = weak.upgrade() {
                this.report_focus();
            }
        });
        let weak = self.me.clone();
        self.window.connect_show(move |_| {
            if let Some(this) = weak.upgrade() {
                this.background.borrow_mut().take();
            }
        });
        let (weak, of) = (self.me.clone(), app.downgrade());
        let last = Cell::new(Unseen::Ends);
        self.player.listen(move |state| {
            let Some(this) = weak.upgrade() else { return false };
            let now = unseen(state);
            if last.replace(now) == now {
                return true;
            }
            let turn = this.paused.get() + 1;
            this.paused.set(turn);
            let after = match now {
                Unseen::Stays => return true,
                Unseen::Waits => PAUSED_LIMIT,
                Unseen::Ends => std::time::Duration::ZERO,
            };
            let (weak, of) = (weak.clone(), of.clone());
            // Not from in here: the player is in the middle of telling.
            glib::timeout_add_local_once(after, move || {
                let (Some(this), Some(app)) = (weak.upgrade(), of.upgrade()) else { return };
                if this.paused.get() == turn && this.background.borrow().is_some() {
                    log::info!("[ui] nothing plays any more and no window is open");
                    app.quit();
                }
            });
            true
        });
    }

    /// Tells the daemon whether this connection costs money, for when it
    /// cannot find out by itself.
    fn hint_network(&self) {
        if self.linked.get() && self.client.has(feature::SETTINGS) {
            let metered = gio::NetworkMonitor::default().is_network_metered();
            self.client.send(Request::NetworkHint { metered });
        }
    }

    /// Called when the conversation page comes into view or leaves it. A
    /// recording under way ends when it leaves: the recorder row is the
    /// only sign that the microphone is open.
    fn conversation_shown(&self) {
        if self.split.is_collapsed() && !self.split.shows_content() {
            self.chat_view.finish_recording();
        }
    }

    /// Tells the daemon which chat the user is looking at, if any.
    fn report_focus(&self) {
        let seen = self.window.is_active() && self.window.is_visible() && !self.viewer.is_open();
        let visible = seen && (!self.split.is_collapsed() || self.split.shows_content());
        let chat = self.chat_view.key().filter(|_| visible);
        if let Some((account, chat)) = chat.clone() {
            let unread = self.chats.borrow().get(&(account.clone(), chat.clone())).is_some_and(|c| c.unread > 0);
            if unread {
                self.client.send(Request::MarkRead { account, chat });
            }
        }
        if self.linked.get() {
            self.client.send(Request::Focus { chat });
        }
    }

    /// Gives the daemon some time to come up, from now on.
    fn await_service(&self) {
        self.out_of_reach.set(false);
        let turn = self.waits.get() + 1;
        self.waits.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local_once(REACH_LIMIT, move || {
            if let Some(this) = weak.upgrade()
                && this.waits.get() == turn
                && !this.linked.get()
            {
                log::info!("[ui] nobody answers as the service");
                this.out_of_reach.set(true);
                this.refresh_status();
            }
        });
    }

    /// Called when the connection to the daemon comes up or goes down.
    pub fn link_changed(&self, up: bool) {
        self.linked.set(up);
        self.out_of_reach.set(false);
        if !up {
            self.mismatch.set(false);
            self.await_service();
            self.refresh_status();
            // Nothing controls a call from here until the daemon is back,
            // and its screen cannot be closed by hand.
            self.call_screen.close();
            return;
        }
        self.refresh_status();
        let fetch = self.fetch.get() + 1;
        self.fetch.set(fetch);
        self.held.start();
        let weak = self.me.clone();
        glib::timeout_add_local_once(HOLD_LIMIT, move || {
            if let Some(this) = weak.upgrade()
                && this.fetch.get() == fetch
            {
                for event in this.held.release() {
                    this.apply(event);
                }
            }
        });
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let hello = client.request(Client::hello()).await;
            let mut settings = None;
            if let Some(this) = weak.upgrade()
                && this.fetch.get() == fetch
            {
                // Lists that are on screen already do not wait for them.
                settings = this.ask_settings().filter(|_| !this.loaded.get());
            }
            let accounts = client.request(Request::ListAccounts).await;
            let chats = client.request(Request::ListChats { account: None }).await;
            // So that they come up as they were left the last time.
            if let Some(settings) = settings
                && glib::future_with_timeout(SETTINGS_LIMIT, settings).await.is_err()
            {
                log::info!("[ui] the lists do not wait any longer for the settings");
            }
            if let Some(this) = weak.upgrade()
                && this.fetch.get() == fetch
            {
                // At once: what is still to be asked may take its time.
                if let Ok(Reply::Accounts { accounts }) = accounts {
                    *this.accounts.borrow_mut() = accounts;
                }
                if let Ok(Reply::Chats { chats, .. }) = chats {
                    this.replace_chats(chats);
                }
                this.loaded.set(this.loaded.get() || this.linked.get());
                this.refresh_status();
            }
            let calls = client.request(Request::ListCalls).await;
            // What an earlier connection told of downloads is over, also
            // with a daemon that does not know of them.
            let transfers = match client.has(feature::TRANSFERS) {
                true => client.request(Request::ListTransfers).await,
                false => Ok(Reply::Transfers { transfers: Vec::new() }),
            };
            let Some(this) = weak.upgrade() else { return };
            if this.fetch.get() != fetch {
                // The daemon went and came back meanwhile: the lists asked
                // for since then are the ones that count.
                return;
            }
            let mut replace = false;
            match hello {
                Ok(reply) => {
                    if let Some(problem) = crate::client::version_problem(&reply) {
                        log::error!("[client] {problem}");
                    }
                    let under_way = match &calls {
                        Ok(Reply::Calls { calls }) => Some(calls.len()),
                        _ => None,
                    };
                    match client.standing(&reply, under_way) {
                        Standing::Fits => {}
                        Standing::Replace => replace = true,
                        Standing::Unfit => {
                            log::warn!("[client] the daemon is of another version and stays");
                            this.mismatch.set(true);
                        }
                    }
                }
                Err(e) => log::warn!("[client] asking the daemon for its version: {e:#}"),
            }
            if let Ok(Reply::Calls { calls }) = calls {
                this.call_screen.replace(&this.window, calls);
            }
            if let Ok(Reply::Transfers { transfers }) = transfers {
                this.transfers.replace(transfers);
            }
            if replace {
                this.await_next_daemon();
                return;
            }
            this.hint_network();
            // What was on screen may have changed while the daemon was out
            // of reach, and none of it was reported.
            this.chat_view.reload();
            for event in this.held.release() {
                this.apply(event);
            }
            this.refresh_status();
            this.refresh_accounts_dialog();
            let pending = this.pending_open.borrow_mut().take();
            if let Some(key) = pending {
                this.reveal(&key);
                this.open_chat(&key);
            }
            this.report_focus();
        });
    }

    /// Asks for the settings that count here. Gives what ends once they are
    /// in place, with a daemon that has any.
    fn ask_settings(&self) -> Option<glib::JoinHandle<()>> {
        if !self.client.has(feature::SETTINGS) {
            return None;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        Some(glib::spawn_future_local(async move {
            match client.request(Request::GetSettings).await {
                Ok(Reply::Settings { settings, .. }) => {
                    if let Some(this) = weak.upgrade() {
                        this.settings_are(&settings);
                        this.restore(&settings.interface);
                    }
                }
                Ok(_) => {}
                Err(e) => log::warn!("[ui] asking for the settings: {e:#}"),
            }
        }))
    }

    fn settings_are(&self, settings: &Settings) {
        self.player.settings(&settings.playback);
        *self.kept.borrow_mut() = Some(Choice::remembered(&settings.interface));
    }

    /// Shows what the daemon told and has it end, so that the one installed
    /// takes its place. A chat still to be opened waits for that one: this
    /// one has no more answers to give.
    fn await_next_daemon(&self) {
        for event in self.held.release() {
            match event {
                Event::OpenChat { account, chat } => {
                    *self.pending_open.borrow_mut() = Some((account, chat));
                    self.window.present();
                }
                event => self.apply(event),
            }
        }
        self.refresh_status();
        self.refresh_accounts_dialog();
        self.client.replace_daemon();
    }

    fn replace_chats(&self, chats: Vec<Chat>) {
        let keep: std::collections::HashSet<Key> = chats.iter().map(|c| (c.account.clone(), c.id.clone())).collect();
        let gone: Vec<Key> = self.rows.borrow().keys().filter(|k| !keep.contains(*k)).cloned().collect();
        for key in gone {
            self.remove_chat(&key);
        }
        for chat in chats {
            self.upsert_chat(chat);
        }
    }

    fn upsert_chat(&self, chat: Chat) {
        let key = (chat.account.clone(), chat.id.clone());
        self.chats.borrow_mut().insert(key.clone(), chat.clone());
        let mut rows = self.rows.borrow_mut();
        let row = rows.entry(key.clone()).or_insert_with(|| {
            let avatar = adw::Avatar::new(44, None, true);
            let mark = gtk::Image::new();
            mark.set_pixel_size(11);
            mark.set_halign(gtk::Align::End);
            mark.set_valign(gtk::Align::End);
            mark.add_css_class("network-badge");
            let face = gtk::Overlay::new();
            face.set_valign(gtk::Align::Center);
            face.set_child(Some(&avatar));
            face.add_overlay(&mark);
            let name = gtk::Label::new(None);
            name.set_xalign(0.0);
            name.set_hexpand(true);
            name.set_ellipsize(pango::EllipsizeMode::End);
            name.add_css_class("heading");
            let time = gtk::Label::new(None);
            time.add_css_class("caption");
            time.add_css_class("dim-label");
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let via = gtk::Label::new(None);
            via.set_ellipsize(pango::EllipsizeMode::End);
            via.set_max_width_chars(16);
            via.add_css_class("caption");
            via.add_css_class("dim-label");
            top.append(&name);
            top.append(&time);
            top.append(&via);
            let preview = gtk::Label::new(None);
            preview.set_xalign(0.0);
            preview.set_hexpand(true);
            preview.set_ellipsize(pango::EllipsizeMode::End);
            preview.set_single_line_mode(true);
            preview.add_css_class("dim-label");
            let badge = gtk::Label::new(None);
            badge.add_css_class("unread-badge");
            badge.set_valign(gtk::Align::Center);
            let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            bottom.append(&preview);
            bottom.append(&badge);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_valign(gtk::Align::Center);
            text.append(&top);
            text.append(&bottom);
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            content.set_margin_top(8);
            content.set_margin_bottom(8);
            content.append(&face);
            content.append(&text);
            let edge = gtk::Box::new(gtk::Orientation::Vertical, 0);
            edge.set_halign(gtk::Align::Start);
            edge.add_css_class("network-edge");
            let whole = gtk::Overlay::new();
            whole.set_child(Some(&content));
            whole.add_overlay(&edge);
            let row = gtk::ListBoxRow::new();
            row.set_widget_name(&format!("{}{KEY_SEPARATOR}{}", key.0, key.1));
            row.set_child(Some(&whole));
            self.list.append(&row);
            let (marked, avatar_path) = (RefCell::new(None), RefCell::new(None));
            ChatRow { row, avatar, name, preview, time, badge, via, mark, edge, marked, avatar_path }
        });
        row.name.set_text(&chat.name);
        row.avatar.set_text(Some(&chat.name));
        row.preview.set_text(&chat.preview);
        row.time.set_text(&list_time(chat.last_ts));
        row.badge.set_text(&if chat.unread > 99 { "99+".to_string() } else { chat.unread.to_string() });
        row.badge.set_visible(chat.unread > 0);
        if chat.muted {
            row.badge.add_css_class("muted");
        } else {
            row.badge.remove_css_class("muted");
        }
        if *row.avatar_path.borrow() != chat.avatar {
            let texture = chat.avatar.as_deref().and_then(|p| gdk::Texture::from_filename(p).ok());
            row.avatar.set_custom_image(texture.as_ref());
            *row.avatar_path.borrow_mut() = chat.avatar.clone();
        }
        row.row.changed();
        drop(rows);
        self.chat_view.update_header(&chat);
        self.refresh_status();
    }

    fn remove_chat(&self, key: &Key) {
        self.chats.borrow_mut().remove(key);
        if let Some(row) = self.rows.borrow_mut().remove(key) {
            self.list.remove(&row.row);
        }
        if self.stays(key) {
            self.stays.take();
        }
        if self.chat_view.key().as_ref() == Some(key) {
            self.chat_view.close();
            self.split.set_show_content(false);
        }
        self.refresh_status();
    }

    /// Brings the window to the front on a chat, as a notification asks.
    pub fn show_chat(&self, key: &Key) {
        // A call has its own screen, and the daemon asks for the caller's
        // chat only to bring the app up: the conversation under the screen
        // stays the one the user was in.
        if !self.call_screen.is_for(&key.0, &key.1) {
            self.reveal(key);
            self.open_chat(key);
        }
        self.window.present();
    }

    /// Shows a chat, or remembers it until the chat list has arrived.
    pub fn open_chat(&self, key: &Key) {
        let Some(chat) = self.chats.borrow().get(key).cloned() else {
            *self.pending_open.borrow_mut() = Some(key.clone());
            return;
        };
        // The last chat asked for is the one that counts.
        self.pending_open.borrow_mut().take();
        if self.stays.replace(Some(key.clone())).as_ref() != Some(key) {
            // The one before may have been there for that alone.
            self.refresh_status();
        }
        self.viewer.close();
        if self.chat_view.key().as_ref() != Some(key) {
            let accounts = self.accounts.borrow();
            self.chat_view.open(chat, accounts.iter().find(|a| a.id == key.0));
        } else {
            self.chat_view.show_messages();
        }
        if let Some(row) = self.rows.borrow().get(key) {
            self.list.select_row(Some(&row.row));
        }
        self.split.set_show_content(true);
        self.report_focus();
    }

    /// Shows the current state everywhere. The sidebar follows in a moment,
    /// and once for all that is told until then.
    fn refresh_status(&self) {
        self.chat_view.set_accounts(&self.accounts.borrow());
        if let Some(manager) = self.sticker_manager.borrow().as_ref() {
            manager.set_accounts(&self.accounts.borrow());
        }
        if self.stale.replace(true) {
            return;
        }
        let weak = self.me.clone();
        // Before anything is drawn.
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(this) = weak.upgrade()
                && this.stale.get()
            {
                this.refresh_list();
            }
            glib::ControlFlow::Break
        });
    }

    /// Works out what there is to choose from in the list, and shows what is
    /// chosen of it.
    fn refresh_list(&self) {
        self.stale.set(false);
        let (accounts, chats) = (self.accounts.borrow(), self.chats.borrow());
        let overview = Overview::of(&accounts, chats.values());
        let mut choice = self.choice.borrow().clone();
        if self.loaded.get() {
            choice = overview.settle(choice);
        }
        *self.choice.borrow_mut() = choice.clone();
        let searching = !self.search.text().is_empty();

        self.tab_bar.root.set_visible(overview.has_toggles() && !searching);
        self.tab_bar.show(&overview, &choice, &accounts);
        let marks = overview.marks(&choice, searching);
        let shared = !searching && !overview.sharing(choice.tab.as_deref()).is_empty();
        let mut hidden = !searching && (choice.unread || choice.groups);
        for (key, row) in self.rows.borrow().iter() {
            let Some(chat) = chats.get(key) else { continue };
            let network = tabs::network_of(chat, &accounts);
            hidden &= !choice.shows(chat, network.as_deref(), self.stays(key));
            row.mark(network.as_deref().filter(|_| marks));
            let through = accounts.iter().find(|a| shared && a.id == key.0 && tabs::is_bridged(chat, &accounts));
            if let Some(account) = through {
                row.via.set_text(&trf("via {}", &network::short_label(account, &accounts)));
            }
            row.via.set_visible(through.is_some());
        }
        self.list.invalidate_filter();

        self.nothing.set_icon_name(Some(choice.tab.as_deref().map_or(GENERIC_ICON, network::icon_of)));
        self.nothing.set_title(&glib::markup_escape_text(&choice.nothing()));
        let side = side(Known {
            chats: !chats.is_empty(),
            accounts: !accounts.is_empty(),
            loaded: self.loaded.get(),
            out_of_reach: self.out_of_reach.get(),
            hidden,
        });
        *self.overview.borrow_mut() = overview;
        self.show_side(side, &accounts);
    }

    /// Shows a page of the sidebar, and what the header and the banner say.
    fn show_side(&self, side: Side, accounts: &[Account]) {
        if matches!(side, Side::NoAccounts | Side::NoChats) {
            if accounts.is_empty() {
                self.empty.set_title(tr("No accounts yet"));
                self.empty.set_description(Some(tr("Link a Matrix or WhatsApp account to start.")));
            } else {
                self.empty.set_title(tr("No chats yet"));
                self.empty.set_description(Some(tr("Chats appear here as they sync.")));
            }
            if let Some(button) = self.empty.child() {
                button.set_visible(accounts.is_empty());
            }
        }
        self.turn_to(match side {
            Side::Loading => "loading",
            Side::OutOfReach => "away",
            Side::NoAccounts | Side::NoChats => "empty",
            Side::Nothing => "nothing",
            Side::List => "list",
        });
        // What is known of the accounts is of when the daemon was there.
        self.heading.show(&if self.linked.get() { tabs::trouble(accounts) } else { Trouble::default() });

        let (title, button) = if !self.linked.get() {
            // The page says it, or it is still early to say so.
            let told = matches!(side, Side::Loading | Side::OutOfReach);
            (if told { String::new() } else { tr("Background service not reachable").to_string() }, None)
        } else if self.mismatch.get() {
            (tr("The background service is from another version of Confluence. Restart it or the device.").to_string(), None)
        } else if let Some(a) = accounts.iter().find(|a| a.state == AccountState::NeedsLogin) {
            (format!("{} · {}", a.label, tr("Needs to be linked again")), Some(tr("Accounts")))
        } else if accounts.iter().any(|a| a.needs_verification) {
            (tr("Encrypted history is locked").to_string(), Some(tr("Unlock")))
        } else if let Some(AccountState::Error { message }) = accounts.iter().map(|a| &a.state).find(|s| matches!(s, AccountState::Error { .. })) {
            (message.clone(), Some(tr("Accounts")))
        } else {
            (String::new(), None)
        };
        self.banner.set_title(&title);
        self.banner.set_button_label(button);
        self.banner.set_revealed(!title.is_empty());
    }

    /// Turns the sidebar to a page. The focus goes to it from the one before:
    /// left alone it would go on to the first tab, and the row of tabs with it,
    /// away from the one that is on.
    fn turn_to(&self, page: &str) {
        if self.sidebar.visible_child_name().as_deref() == Some(page) {
            return;
        }
        let focus = gtk::prelude::RootExt::focus(&self.window);
        let had_focus = focus.is_some_and(|focus| focus.is_ancestor(&self.sidebar));
        self.sidebar.set_visible_child_name(page);
        if let Some(page) = self.sidebar.visible_child().filter(|_| had_focus) {
            page.child_focus(gtk::DirectionType::TabForward);
            // A row that gets it is selected with it, and only the chat that is
            // open is to be.
            let open = self.chat_view.key().and_then(|key| self.rows.borrow().get(&key).map(|row| row.row.clone()));
            self.list.select_row(open.as_ref());
        }
    }

    pub fn handle(&self, event: Event) {
        if let Some(event) = self.held.keep(event) {
            self.apply(event);
        }
    }

    fn apply(&self, event: Event) {
        settings::on_event(&event);
        match event {
            Event::Account { account } => {
                {
                    let mut accounts = self.accounts.borrow_mut();
                    match accounts.iter_mut().find(|a| a.id == account.id) {
                        Some(a) => *a = account,
                        None => accounts.push(account),
                    }
                }
                self.refresh_status();
                self.refresh_accounts_dialog();
            }
            Event::AccountRemoved { account } => {
                self.accounts.borrow_mut().retain(|a| a.id != account);
                let gone: Vec<Key> = self.rows.borrow().keys().filter(|k| k.0 == account).cloned().collect();
                for key in gone {
                    self.remove_chat(&key);
                }
                self.refresh_status();
                self.refresh_accounts_dialog();
            }
            Event::Chat { chat } => self.upsert_chat(chat),
            Event::ChatRemoved { account, chat } => self.remove_chat(&(account, chat)),
            Event::Messages { account, chat, messages } => {
                let incoming = messages.iter().any(|m| !m.outgoing);
                self.player.messages(&account, &chat, &messages);
                self.viewer.messages(&account, &chat, &messages);
                self.chat_view.messages(&account, &chat, messages);
                if incoming && self.chat_view.key() == Some((account, chat)) {
                    // Read as it arrives when the chat is on screen.
                    self.report_focus();
                }
            }
            Event::MessageRemoved { account, chat, message } => {
                self.player.forget(&account, &chat, &message);
                self.viewer.forget(&account, &chat, &message);
                self.chat_view.remove(&account, &chat, &message);
            }
            Event::Transfer { transfer } => self.transfers.update(transfer),
            Event::MediaRemoved { .. } => self.chat_view.media_removed(),
            Event::Settings { settings, .. } => self.settings_are(&settings),
            Event::Typing { account, chat, users } => self.chat_view.typing(&account, &chat, users),
            Event::Recording { account, chat, users } => self.chat_view.recording(&account, &chat, users),
            Event::Login { flow, step } => {
                let listener = self.login_listener.borrow().clone();
                if let Some(listener) = listener {
                    listener(flow, &step);
                }
            }
            Event::Call { call } => {
                if !matches!(call.state, CallState::Ended { .. }) {
                    // The call takes the microphone and covers the recorder.
                    self.chat_view.finish_recording();
                    self.player.pause();
                    self.viewer.pause();
                }
                self.call_screen.update(&self.window, call);
            }
            Event::Stickers => {
                self.chat_view.stickers_changed();
                if let Some(manager) = self.sticker_manager.borrow().as_ref() {
                    manager.changed();
                }
            }
            Event::StickerSync { status } => {
                if let Some(manager) = self.sticker_manager.borrow().as_ref() {
                    manager.status(status);
                }
            }
            Event::OpenChat { account, chat } => self.show_chat(&(account, chat)),
            _ => {}
        }
    }

    pub fn show_login(&self) {
        if self.login_listener.borrow().is_some() {
            return;
        }
        let weak = self.me.clone();
        let listener = login::present(&self.window, self.client.clone(), self.toast.clone(), move || {
            if let Some(this) = weak.upgrade() {
                *this.login_listener.borrow_mut() = None;
            }
        });
        *self.login_listener.borrow_mut() = Some(listener);
    }

    fn refresh_accounts_dialog(&self) {
        let refresh = self.accounts_refresh.borrow().clone();
        if let Some(refresh) = refresh {
            refresh();
        }
    }

    pub fn show_stickers(&self) {
        let manager = crate::sticker_manager::StickerManager::new(self.client.clone(), &self.accounts.borrow(), self.toast.clone());
        let weak = self.me.clone();
        manager.on_closed(move || {
            if let Some(this) = weak.upgrade() {
                this.sticker_manager.borrow_mut().take();
            }
        });
        manager.present(&self.window);
        *self.sticker_manager.borrow_mut() = Some(manager);
    }

    pub fn show_accounts(&self) {
        if self.accounts_refresh.borrow().is_some() {
            return;
        }
        let dialog = adw::Dialog::new();
        dialog.set_title(tr("Accounts"));
        dialog.set_content_width(440);
        dialog.set_content_height(520);
        let group_holder = adw::Clamp::new();
        group_holder.set_maximum_size(420);
        group_holder.set_margin_top(12);
        group_holder.set_margin_bottom(12);
        group_holder.set_margin_start(12);
        group_holder.set_margin_end(12);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&group_holder));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&scroll));
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&view));
        dialog.set_child(Some(&overlay));
        let toast = toasts::over(&overlay, toasts::USUAL, self.toast.clone());

        let weak = self.me.clone();
        let holder = group_holder.clone();
        // The buttons below live inside the dialog: holding it from their
        // handlers would keep the closed dialog and all its rows alive.
        let parent = dialog.downgrade();
        let refresh: Rc<dyn Fn()> = Rc::new(move || {
            let Some(this) = weak.upgrade() else { return };
            let column = gtk::Box::new(gtk::Orientation::Vertical, 18);
            let group = adw::PreferencesGroup::new();
            for account in this.accounts.borrow().iter() {
                let row = adw::ActionRow::new();
                // Names and error texts are the networks': not markup.
                row.set_use_markup(false);
                row.set_title(account.display_name.as_deref().filter(|n| !n.is_empty()).unwrap_or(&account.label));
                row.set_subtitle(&format!(
                    "{} · {} · {}",
                    network::name(account.protocol),
                    account.label,
                    state_text(&account.state)
                ));
                row.set_subtitle_lines(2);
                if account.needs_verification {
                    let unlock = gtk::Button::with_label(tr("Unlock"));
                    unlock.set_valign(gtk::Align::Center);
                    unlock.add_css_class("suggested-action");
                    let (weak, id, parent, toast) = (this.me.clone(), account.id.clone(), parent.clone(), toast.clone());
                    unlock.connect_clicked(move |_| {
                        if let (Some(this), Some(parent)) = (weak.upgrade(), parent.upgrade()) {
                            this.ask_recovery_key(&parent, &id, toast.clone());
                        }
                    });
                    row.add_suffix(&unlock);
                }
                let remove = gtk::Button::from_icon_name("user-trash-symbolic");
                remove.set_tooltip_text(Some(tr("Remove")));
                remove.set_valign(gtk::Align::Center);
                remove.add_css_class("flat");
                let (weak, id, parent, toast) = (this.me.clone(), account.id.clone(), parent.clone(), toast.clone());
                remove.connect_clicked(move |_| {
                    if let (Some(this), Some(parent)) = (weak.upgrade(), parent.upgrade()) {
                        this.confirm_remove(&parent, &id, toast.clone());
                    }
                });
                row.add_suffix(&remove);
                group.add(&row);
            }
            if !this.accounts.borrow().is_empty() {
                column.append(&group);
            }
            let add = gtk::Button::with_label(tr("Add account"));
            add.add_css_class("pill");
            add.set_halign(gtk::Align::Center);
            let (weak, parent) = (this.me.clone(), parent.clone());
            add.connect_clicked(move |_| {
                if let Some(parent) = parent.upgrade() {
                    parent.close();
                }
                if let Some(this) = weak.upgrade() {
                    this.show_login();
                }
            });
            column.append(&add);
            holder.set_child(Some(&column));
        });
        refresh();
        *self.accounts_refresh.borrow_mut() = Some(refresh);
        let weak = self.me.clone();
        dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade() {
                *this.accounts_refresh.borrow_mut() = None;
            }
        });
        dialog.present(Some(&self.window));
    }

    fn confirm_remove(&self, parent: &adw::Dialog, account: &str, toast: Toast) {
        let alert = adw::AlertDialog::new(
            Some(tr("Remove account?")),
            Some(tr("This signs the account out here and deletes its messages from this device.")),
        );
        alert.add_responses(&[("cancel", tr("Cancel")), ("remove", tr("Remove"))]);
        alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let (client, account) = (self.client.clone(), account.to_string());
        alert.connect_response(None, move |_, response| {
            if response != "remove" {
                return;
            }
            let (client, account, toast) = (client.clone(), account.clone(), toast.clone());
            glib::spawn_future_local(async move {
                if let Err(e) = client.request(Request::RemoveAccount { account }).await {
                    toast(format!("{e:#}"));
                }
            });
        });
        alert.present(Some(parent));
    }

    fn ask_recovery_key(&self, parent: &impl IsA<gtk::Widget>, account: &str, toast: Toast) {
        let alert = adw::AlertDialog::new(
            Some(tr("Unlock encrypted history")),
            Some(tr("Enter the account's recovery key to read encrypted messages on this device.")),
        );
        let entry = adw::PasswordEntryRow::new();
        entry.set_title(tr("Recovery key"));
        let group = adw::PreferencesGroup::new();
        group.add(&entry);
        alert.set_extra_child(Some(&group));
        alert.add_responses(&[("cancel", tr("Cancel")), ("unlock", tr("Unlock"))]);
        alert.set_response_appearance("unlock", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("unlock"));
        alert.set_close_response("cancel");
        let (client, account) = (self.client.clone(), account.to_string());
        alert.connect_response(None, move |_, response| {
            let recovery_key = entry.text().trim().to_string();
            if response != "unlock" || recovery_key.is_empty() {
                return;
            }
            let (client, account, toast) = (client.clone(), account.clone(), toast.clone());
            glib::spawn_future_local(async move {
                if let Err(e) = client.request(Request::Verify { account, recovery_key }).await {
                    toast(format!("{e:#}"));
                }
            });
        });
        alert.present(Some(parent));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(chat: &str) -> Event {
        Event::ChatRemoved { account: "a".into(), chat: chat.into() }
    }

    fn chat_of(event: &Event) -> &str {
        match event {
            Event::ChatRemoved { chat, .. } => chat,
            _ => "",
        }
    }

    #[test]
    fn a_program_without_a_window_stays_for_what_plays() {
        use crate::audio::Track;
        let voice = Content::Media(Media { kind: MediaKind::Voice, ..Default::default() });
        let track = Track::of(&Message { id: "m".into(), content: voice, ..Default::default() });
        assert_eq!(unseen(&PlayState::default()), Unseen::Ends);
        let mut state = PlayState { track, playing: true, ..PlayState::default() };
        assert_eq!(unseen(&state), Unseen::Stays);
        // The next one is still on its way.
        state.waiting = true;
        assert_eq!(unseen(&state), Unseen::Stays);
        state.playing = false;
        assert_eq!(unseen(&state), Unseen::Waits);
    }

    #[test]
    fn the_list_says_what_is_known_so_far() {
        let known = Known::default();
        assert_eq!(side(known), Side::Loading);
        // Accounts may be told of before the lists are in.
        assert_eq!(side(Known { accounts: true, ..known }), Side::Loading);
        assert_eq!(side(Known { out_of_reach: true, ..known }), Side::OutOfReach);
        let known = Known { loaded: true, ..known };
        assert_eq!(side(known), Side::NoAccounts);
        assert_eq!(side(Known { accounts: true, ..known }), Side::NoChats);
        assert_eq!(side(Known { out_of_reach: true, ..known }), Side::OutOfReach);
        // With chats to show, these stay whatever happens to the daemon.
        let known = Known { chats: true, accounts: true, ..known };
        assert_eq!(side(known), Side::List);
        assert_eq!(side(Known { out_of_reach: true, ..known }), Side::List);
        assert_eq!(side(Known { hidden: true, ..known }), Side::Nothing);
    }

    #[test]
    fn keys_go_from_tab_to_tab() {
        use gdk::{Key as K, ModifierType as M};
        let (control, both) = (M::CONTROL_MASK, M::CONTROL_MASK | M::SHIFT_MASK);
        assert_eq!(turn(K::_1, control), Some(Turn::To(0)));
        assert_eq!(turn(K::_9, control | M::LOCK_MASK), Some(Turn::To(8)));
        assert_eq!(turn(K::KP_2, control), Some(Turn::To(1)));
        assert_eq!(turn(K::Tab, control), Some(Turn::Beside { forward: true }));
        assert_eq!(turn(K::ISO_Left_Tab, both), Some(Turn::Beside { forward: false }));
        for (key, held) in [(K::_0, control), (K::_1, M::empty()), (K::_1, both), (K::_1, control | M::ALT_MASK), (K::Tab, M::empty()), (K::q, control)] {
            assert_eq!(turn(key, held), None, "{key:?} {held:?}");
        }
    }

    #[test]
    fn events_wait_for_the_lists_and_keep_their_order() {
        let held = Held::default();
        // Nothing is being fetched: an event is applied as it comes.
        assert!(held.keep(removed("zero")).is_some());

        held.start();
        assert!(held.keep(removed("one")).is_none());
        assert!(held.keep(removed("two")).is_none());
        assert!(held.keep(removed("three")).is_none());
        let kept = held.release();
        assert_eq!(kept.iter().map(chat_of).collect::<Vec<_>>(), ["one", "two", "three"]);

        // The daemon went away and came back before the lists were in: what
        // was kept is older than the lists of the new connection.
        held.start();
        assert!(held.keep(removed("old")).is_none());
        held.start();
        assert!(held.keep(removed("new")).is_none());
        assert_eq!(held.release().iter().map(chat_of).collect::<Vec<_>>(), ["new"]);

        // The lists are in: events are applied as they come again.
        assert!(held.keep(removed("four")).is_some());
        assert!(held.release().is_empty());
    }
}
