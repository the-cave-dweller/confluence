//! The main window: chat list on one side, conversation on the other; on a
//! phone-sized window the two become pages of one stack.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene, pango};
use confluence_core::ipc::{Event, Reply, Request, feature};
use confluence_core::model::*;
use confluence_core::network::{GENERIC_ICON, display_name};
use confluence_core::paths::state_dir;

use crate::appearance::Theme;
use crate::audio::{PlayState, Player};
use crate::call::{About, CallScreen};
use crate::chat_row::{self, ArchiveRow, ChatRow, Measure};
use crate::chat_view::ChatView;
use crate::client::{Client, Standing};
use crate::empty_state::Empty;
use crate::i18n::{tr, trf};
use crate::login::{self, At, LoginListener};
use crate::new_chat::{self, NewChat};
use crate::search::{self, Found, Hit, Links, Place};
use crate::settings::Page;
use crate::tab_bar::{Pick, TabBar};
use crate::tabs::{self, Choice, Overview, Trouble};
use crate::sticker_manager::StickerManager;
use crate::toasts::{self, Repeatable, Toast};
use crate::transfers::Transfers;
use crate::viewer::Viewer;
use crate::window_file::{self, WindowSize};
use crate::{ask, chat_menu, crossfade, fit, forward, motion, mpris, network, player_bar, settings, shortcuts, stage, welcome};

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
/// How long a chat that was removed may take to be there again: one that is
/// emptied goes and comes back.
const BACK_LIMIT: std::time::Duration = std::time::Duration::from_millis(500);
/// Room under the last row, so that the round button does not lie on it.
const UNDER_ROUND: i32 = 88;
/// From this width on the page about a chat is beside the conversation.
const VERY_WIDE: f64 = 1200.0;

/// The name of the program in the header, and under it how the connections
/// are. Of that, the names are cut when there is no room, and never the word
/// that says what is wrong with them.
struct Heading {
    root: gtk::Box,
    title: gtk::Label,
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
        Heading { root, title, line, names, state }
    }

    /// What the list is at when it is not the whole of it, and under it which
    /// part of that.
    fn show_page(&self, page: &str, part: &str) {
        self.title.set_text(page);
        self.names.set_text(part);
        self.names.set_visible(true);
        self.state.set_text("");
        self.line.set_visible(!part.is_empty());
        self.line.set_tooltip_text(None);
    }

    fn show(&self, trouble: &Trouble) {
        self.title.set_text("Confluence");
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
    /// The same for something that can be tried once more.
    repeatable: Repeatable,
    /// The chats, or the welcome while there is no account.
    whole: gtk::Stack,
    split: adw::NavigationSplitView,
    menu: gio::Menu,
    heading: Heading,
    sidebar_view: adw::ToolbarView,
    sidebar: gtk::Stack,
    /// What the list says when a toggle leaves nothing in it.
    nothing: Empty,
    /// And when a search does.
    not_found: Empty,
    list: gtk::ListBox,
    list_scroll: gtk::ScrolledWindow,
    /// What scrolls: the chats, and what else a search finds.
    lists: gtk::Box,
    /// Stands over the chats that a search found.
    chats_heading: gtk::Label,
    found: Rc<Found>,
    /// What is searched for, as it is compared, and where that is found.
    wanted: RefCell<String>,
    hits: Rc<RefCell<HashMap<Key, Hit>>>,
    /// Leads to the archived chats.
    archive_row: ArchiveRow,
    has_archived: Cell<bool>,
    /// Whether the list shows those.
    in_archive: Cell<bool>,
    /// Goes back from there.
    back: gtk::Button,
    /// How large the rows are now.
    measure: Cell<Measure>,
    /// Begin a conversation: in the header, and on a phone over the list.
    new_button: gtk::Button,
    round_button: gtk::Button,
    new_chat: RefCell<Option<Rc<NewChat>>>,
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
    /// The accounts whose need of being linked again the user has seen in the
    /// accounts: the banner does not say it again, until it happens again.
    relink_seen: RefCell<std::collections::HashSet<String>>,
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
    sticker_manager: RefCell<Option<Rc<StickerManager>>>,
    chats: Rc<RefCell<HashMap<Key, Chat>>>,
    rows: RefCell<HashMap<Key, Rc<ChatRow>>>,
    linked: Cell<bool>,
    /// Whether the accounts and the chats were told once.
    loaded: Cell<bool>,
    /// The daemon has had time enough to come up, and did not tell the lists.
    out_of_reach: Cell<bool>,
    /// Whether it is still waited for, and counts the times it was.
    awaited: Cell<bool>,
    waits: Cell<u64>,
    /// Whether what the sidebar shows is about to be worked out again.
    stale: Cell<bool>,
    login_listener: RefCell<Option<LoginListener>>,
    /// The settings, while their dialog is open.
    settings: RefCell<Option<Rc<settings::Dialog>>>,
    /// What the daemon told last of them.
    told: RefCell<Option<(Settings, ServiceStatus)>>,
    theme: Rc<Theme>,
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

    /// The chats that got another id meanwhile: the old one, and what they are
    /// now. The events stay.
    fn renames(&self) -> Vec<(String, Chat)> {
        let of = |event: &Event| match event {
            Event::ChatRenamed { old, chat, .. } => Some((old.clone(), chat.clone())),
            Event::Chat { chat } => chat.replaces.clone().map(|old| (old, chat.clone())),
            _ => None,
        };
        self.0.borrow().iter().flatten().filter_map(of).collect()
    }
}

/// A list of chats with the names they got while it was on its way: it may
/// have been made before that.
fn as_named_now(mut chats: Vec<Chat>, renames: &[(String, Chat)]) -> Vec<Chat> {
    let is = |c: &Chat, account: &str, id: &str| c.account == account && c.id == id;
    for (old, chat) in renames {
        chats.retain(|c| !is(c, &chat.account, old));
        if !chats.iter().any(|c| is(c, &chat.account, &chat.id)) {
            chats.push(chat.clone());
        }
    }
    chats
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
    /// A search found nothing at all.
    NotFound,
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
    not_found: bool,
}

fn side(known: Known) -> Side {
    match known {
        Known { chats: true, not_found: true, .. } => Side::NotFound,
        Known { chats: true, hidden: true, .. } => Side::Nothing,
        // What was told once stays, also while the daemon is away.
        Known { chats: true, .. } => Side::List,
        Known { out_of_reach: true, .. } => Side::OutOfReach,
        Known { loaded: false, .. } => Side::Loading,
        Known { accounts: true, .. } => Side::NoChats,
        _ => Side::NoAccounts,
    }
}

/// Moves what is kept of a chat to the id it has now. What is there under that
/// one already stays: both were told of, and are one. Gives back what has no
/// place then.
fn move_key<T>(kept: &mut HashMap<Key, T>, old: &Key, new: &Key) -> Option<T> {
    let moved = kept.remove(old)?;
    if kept.contains_key(new) {
        return Some(moved);
    }
    kept.insert(new.clone(), moved);
    None
}

/// The same of a chat that is remembered.
fn follow(remembered: &RefCell<Option<Key>>, old: &Key, new: &Key) {
    if let Some(key) = remembered.borrow_mut().as_mut().filter(|key| *key == old) {
        *key = new.clone();
    }
}

fn name_row(row: &ChatRow, key: &Key) {
    row.row.set_widget_name(&format!("{}{KEY_SEPARATOR}{}", key.0, key.1));
}

/// Where a key takes the tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    /// To the one at this place, from zero.
    To(usize),
    /// To the one after this one, or the one before.
    Beside { forward: bool },
}

/// The keys that are held down with another one. The locks are not among them.
fn held(modifiers: gdk::ModifierType) -> gdk::ModifierType {
    use gdk::ModifierType as M;
    modifiers & (M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK | M::HYPER_MASK | M::META_MASK)
}

fn turn(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<Turn> {
    use gdk::ModifierType as M;
    let held = held(modifiers);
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

/// Whether a key asks for the search.
fn is_to_search(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    use gdk::Key as K;
    matches!(key, K::k | K::K | K::f | K::F) && held(modifiers) == gdk::ModifierType::CONTROL_MASK
}

/// Whether a key asks for the chat after the one that is open, or for the one
/// before.
fn is_to_neighbour(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<bool> {
    let forward = match key {
        gdk::Key::Down | gdk::Key::KP_Down => true,
        gdk::Key::Up | gdk::Key::KP_Up => false,
        _ => return None,
    };
    (held(modifiers) == gdk::ModifierType::ALT_MASK).then_some(forward)
}

/// The one beside `open` in a list. The first one when none of them is, and none
/// past the ends.
fn neighbour<'a, T: PartialEq>(listed: &'a [T], open: Option<&T>, forward: bool) -> Option<&'a T> {
    let Some(at) = open.and_then(|open| listed.iter().position(|key| key == open)) else { return listed.first() };
    if forward { listed.get(at + 1) } else { listed.get(at.checked_sub(1)?) }
}

/// How large the largest screen is.
fn screen() -> Option<(i32, i32)> {
    let monitors = gdk::Display::default()?.monitors();
    let sizes = monitors.iter::<gdk::Monitor>().filter_map(|monitor| monitor.ok().map(|m| (m.geometry().width(), m.geometry().height())));
    sizes.filter(|(width, height)| *width > 0 && *height > 0).max_by_key(|(width, height)| i64::from(*width) * i64::from(*height))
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

impl MainWindow {
    pub fn new(app: &adw::Application, client: Client, theme: Rc<Theme>) -> Rc<MainWindow> {
        let everywhere = adw::ToastOverlay::new();
        let conversation = adw::ToastOverlay::new();
        let over_viewer = adw::ToastOverlay::new();
        let lasting = |seconds| {
            let beneath = toasts::over(&conversation, seconds, toasts::on(&everywhere, seconds));
            toasts::over(&over_viewer, seconds, beneath)
        };
        let toast = lasting(toasts::USUAL);
        let repeatable = toasts::repeatable(&everywhere, toasts::USUAL, None);
        let repeatable = toasts::repeatable(&conversation, toasts::USUAL, Some(repeatable));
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
        menu.append(Some(tr("Settings")), Some("app.settings"));
        menu.append(Some(tr("WhatsApp")), Some("app.whatsapp"));
        menu.append(Some(tr("Sticker manager")), Some("app.stickers"));
        menu.append(Some(tr("About Confluence")), Some("app.about"));
        let menu_button = gtk::MenuButton::new();
        menu_button.set_icon_name("open-menu-symbolic");
        menu_button.set_tooltip_text(Some(tr("Menu")));
        menu_button.set_menu_model(Some(&menu));
        menu_button.set_primary(true);
        let search_button = gtk::ToggleButton::new();
        search_button.set_icon_name("system-search-symbolic");
        search_button.set_tooltip_text(Some(tr("Search")));
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some(tr("Back")));
        back.set_visible(false);
        let new_button = gtk::Button::from_icon_name("document-edit-symbolic");
        let round_button = gtk::Button::from_icon_name("document-edit-symbolic");
        for button in [&new_button, &round_button] {
            button.set_tooltip_text(Some(tr("New conversation")));
            button.set_action_name(Some("app.new-chat"));
            button.set_visible(false);
        }
        let heading = Heading::new();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&heading.root));
        header.pack_start(&back);
        header.pack_start(&search_button);
        header.pack_end(&menu_button);
        header.pack_end(&new_button);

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
        list.set_adjustment(Some(&scroll.vadjustment()));
        let chats_heading = search::heading(tr("Chats"));
        let lists = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lists.append(&chats_heading);
        lists.append(&list);
        scroll.set_child(Some(&lists));

        let empty = Empty::new("confluence-chat-symbolic", tr("No chats yet"), Some(tr("Chats appear here as they sync.")));
        let nothing = Empty::new(GENERIC_ICON, "", None);
        let show_all = nothing.offer(tr("Show all"));
        let not_found = Empty::new("edit-find-symbolic", "", None);
        let away = Empty::new("network-offline-symbolic", tr("Confluence is not running"), None);
        let try_again = away.offer(tr("Try again"));

        let sidebar = gtk::Stack::new();
        // The first one is what it starts with.
        sidebar.add_named(&placeholders(), Some("loading"));
        for (page, name) in [(&away, "away"), (&empty, "empty"), (&nothing, "nothing"), (&not_found, "not-found")] {
            sidebar.add_named(&page.scrolling(), Some(name));
        }
        sidebar.add_named(&scroll, Some("list"));
        // On a phone, above the tabs and in reach of the thumb.
        round_button.add_css_class("suggested-action");
        round_button.add_css_class("circular");
        round_button.add_css_class("round-new");
        round_button.set_halign(gtk::Align::End);
        round_button.set_valign(gtk::Align::End);
        let under_round = gtk::Overlay::new();
        under_round.set_child(Some(&sidebar));
        under_round.add_overlay(&round_button);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&banner);
        body.append(&search_bar);
        body.append(&under_round);
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&header);
        sidebar_view.set_content(Some(&body));
        let sidebar_page = adw::NavigationPage::new(&sidebar_view, "Confluence");
        sidebar_page.set_tag(Some("list"));

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&sidebar_page));
        split.set_content(Some(&chat_view.page));
        split.set_sidebar_width_fraction(0.32);
        split.set_min_sidebar_width(300.0);
        split.set_max_sidebar_width(420.0);
        let whole = gtk::Stack::new();
        whole.set_vexpand(true);
        whole.add_named(&split, Some("chats"));
        // What plays has its bar over both the list and the conversation.
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&whole);
        everywhere.set_child(Some(&content));

        let window = adw::ApplicationWindow::new(app);
        window.set_title(Some("Confluence"));
        let size = WindowSize::read(&state_dir().join(window_file::FILE)).within(screen());
        window.set_default_size(size.width, size.height);
        window.set_maximized(size.maximized);
        window.set_size_request(window_file::LEAST.0, window_file::LEAST.1);
        window.set_content(Some(&viewer.root));
        viewer.listen_to(&window);
        // Below tablet width the list and the conversation take turns.
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            640.0,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));

        let measure = chat_row::measure(fit::is_wide(), theme.is_compact());
        let this = Rc::new_cyclic(|me: &Weak<MainWindow>| MainWindow {
            found: Found::new(client.clone(), toast.clone(), &scroll, Self::search_links(me)),
            window,
            toast,
            repeatable,
            whole,
            split,
            menu,
            heading,
            sidebar_view,
            sidebar,
            nothing,
            not_found,
            list,
            list_scroll: scroll,
            lists,
            chats_heading,
            wanted: RefCell::default(),
            hits: Rc::default(),
            archive_row: ArchiveRow::new(measure),
            has_archived: Cell::new(false),
            in_archive: Cell::new(false),
            back,
            measure: Cell::new(measure),
            new_button,
            round_button,
            new_chat: RefCell::new(None),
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
            relink_seen: RefCell::default(),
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
            awaited: Cell::new(false),
            waits: Cell::new(0),
            stale: Cell::new(false),
            login_listener: RefCell::new(None),
            settings: RefCell::new(None),
            told: RefCell::new(None),
            theme,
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
        // Room for what there is to know of a chat, beside its conversation.
        let very_wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MinWidth,
            VERY_WIDE,
            adw::LengthUnit::Sp,
        ));
        for on in [true, false] {
            let weak = this.me.clone();
            let turn = move |_: &adw::Breakpoint| {
                if let Some(this) = weak.upgrade() {
                    this.chat_view.set_very_wide(on);
                }
            };
            if on {
                very_wide.connect_apply(turn);
            } else {
                very_wide.connect_unapply(turn);
            }
        }
        this.window.add_breakpoint(very_wide);
        let weak = this.me.clone();
        let first = welcome::page(&this.menu, &this.banner, move |network| {
            if let Some(this) = weak.upgrade() {
                this.link_account(&this.window, At::Network(network), this.toast.clone());
            }
        });
        this.whole.add_named(&first, Some("welcome"));
        this.offer_keys(true);
        this.place_tabs(true);
        this.lists.append(&this.found.root);
        this.list.append(&this.archive_row.row);
        this.search_bar.set_key_capture_widget(Some(&this.split));
        this.listen_to_keys();
        this.listen_to_menus();
        this.listen_to_pulling();
        let weak = this.me.clone();
        this.back.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.show_archive(false);
            }
        });
        let weak = this.me.clone();
        this.theme.on_changed(move || {
            if let Some(this) = weak.upgrade() {
                this.fit_rows();
                this.chat_view.set_manner(this.theme.manner());
            }
        });
        this.chat_view.set_manner(this.theme.manner());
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
        content.prepend(&this.call_screen.bar.root);
        let weak = this.me.clone();
        this.call_screen.on_about(move |call| weak.upgrade().map(|this| this.about(call)).unwrap_or_default());
        let weak = this.me.clone();
        this.chat_view.on_forward(move |message| {
            let Some(this) = weak.upgrade() else { return };
            let chats = this.chats.borrow().values().cloned().collect();
            let accounts = this.accounts.borrow();
            forward::show(&this.window, this.client.clone(), &accounts, chats, message, this.toast.clone());
        });

        let weak = this.me.clone();
        this.chat_view.on_choice(move |key, choice, toast| {
            if let Some(this) = weak.upgrade() {
                this.do_with(key, choice, &toast);
            }
        });
        let weak = this.me.clone();
        this.chat_view.on_chat(move |chat| {
            if let Some(this) = weak.upgrade() {
                this.go_to(chat);
            }
        });
        let weak = this.me.clone();
        this.chat_view.on_draft(move |key| {
            if let Some(this) = weak.upgrade() {
                this.show_draft(key);
            }
        });
        let weak = this.me.clone();
        app.connect_shutdown(move |_| {
            if let Some(this) = weak.upgrade() {
                this.chat_view.finish_recording();
                this.chat_view.write_drafts();
                this.keep_size();
            }
        });

        // The archive, then the pinned chats, then the most recent. Of what a
        // search finds, those with that name come first.
        let (chats, hits) = (this.chats.clone(), this.hits.clone());
        this.list.set_sort_func(move |a, b| {
            let (chats, hits) = (chats.borrow(), hits.borrow());
            let rank = |row: &gtk::ListBoxRow| match row_key(row) {
                Some(key) => {
                    let (pinned, ts) = chats.get(&key).map_or((false, 0), |c| (c.pinned, c.last_ts));
                    (false, hits.get(&key).copied(), pinned, ts)
                }
                None => (true, None, false, 0),
            };
            rank(b).cmp(&rank(a)).into()
        });
        let weak = this.me.clone();
        this.list.set_filter_func(move |row| weak.upgrade().is_some_and(|this| this.is_listed(row)));
        let weak = this.me.clone();
        this.search.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.look_for();
            }
        });

        let weak = this.me.clone();
        this.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            match row_key(row) {
                Some(key) => this.open_chat(&key),
                None => this.show_archive(true),
            }
        });
        let weak = this.me.clone();
        this.list.connect_row_selected(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.keep_selection();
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
                this.fit_selection();
            }
        });
        let weak = this.me.clone();
        this.banner.connect_button_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            // A locked account goes straight to its recovery key; anything
            // else is sorted out in the accounts list.
            let unlinked: Vec<String> =
                this.accounts.borrow().iter().filter(|a| a.state == AccountState::NeedsLogin).map(|a| a.id.clone()).collect();
            let reconnect = unlinked.iter().any(|id| !this.relink_seen.borrow().contains(id));
            let locked = this.accounts.borrow().iter().find(|a| a.needs_verification).map(|a| a.id.clone());
            match locked {
                Some(account) if !reconnect => settings::ask_recovery_key(&this.window, &this.client, &account, this.toast.clone()),
                _ => {
                    // The accounts say it from here on: the banner has done its part.
                    if reconnect {
                        this.relink_seen.borrow_mut().extend(unlinked);
                        this.refresh_status();
                    }
                    this.show_settings(Some(Page::Accounts));
                }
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
        self.offer_keys(wide);
        self.place_tabs(wide);
        self.fit_rows();
        // Where there is a keyboard, typing is searching.
        self.search_bar.set_key_capture_widget(wide.then_some(&self.split));
        self.refresh_status();
        self.chat_view.refit();
        if let Some(manager) = self.sticker_manager.borrow().as_ref() {
            manager.refit();
        }
        self.viewer.refit();
        self.call_screen.refit();
    }

    /// Who a call is with, as the list has them.
    fn about(&self, call: &CallInfo) -> About {
        let chat = self.chat(&call.account, &call.chat);
        let known = chat.clone().unwrap_or_else(|| Chat { account: call.account.clone(), ..Default::default() });
        let network = tabs::network_of(&known, &self.accounts.borrow());
        About {
            face: chat.and_then(|chat| chat.avatar),
            network: network.map(|id| (network::icon_of(&id), display_name(&id))),
        }
    }

    /// Keeps the size of the window for the next time. The one it has while it
    /// does not fill the screen, whatever it does now.
    fn keep_size(&self) {
        let (width, height) = self.window.default_size();
        WindowSize { width, height, maximized: self.window.is_maximized() }.write(&state_dir().join(window_file::FILE));
    }

    /// Has the menu lead to the list of the keys, where there is a keyboard.
    fn offer_keys(&self, wide: bool) {
        // After the settings and the stickers.
        const PLACE: i32 = 3;
        let is_there = self.menu.n_items() > PLACE + 1;
        if wide && !is_there {
            self.menu.insert(PLACE, Some(tr("Keyboard shortcuts")), Some("app.shortcuts"));
        } else if !wide && is_there {
            self.menu.remove(PLACE);
        }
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
            if is_to_search(key, modifiers) {
                let shown = weak.upgrade().is_some_and(|this| this.show_search());
                return if shown { glib::Propagation::Stop } else { glib::Propagation::Proceed };
            }
            if let Some(forward) = is_to_neighbour(key, modifiers) {
                let went = weak.upgrade().is_some_and(|this| this.go_beside(forward));
                return if went { glib::Propagation::Stop } else { glib::Propagation::Proceed };
            }
            let (Some(this), Some(turn)) = (weak.upgrade(), turn(key, modifiers)) else { return glib::Propagation::Proceed };
            let on_screen = !this.split.is_collapsed() || !this.split.shows_content();
            if !on_screen || this.is_covered() || !this.overview.borrow().has_tabs() {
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
                this.show_archive(false);
                this.choose(|choice| if choice.tab != tab { (choice.tab, choice.account) = (tab, None) });
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
        // What is left of Escape goes back to the whole list.
        let keys = gtk::EventControllerKey::new();
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(this) = weak.upgrade().filter(|_| key == gdk::Key::Escape) else { return glib::Propagation::Proceed };
            if this.search_bar.is_search_mode() {
                this.search_bar.set_search_mode(false);
            } else if this.in_archive.get() {
                this.show_archive(false);
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        self.sidebar_view.add_controller(keys);
        // From the conversation it closes what is open there first. After that,
        // the search of the list.
        let keys = gtk::EventControllerKey::new();
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(this) = weak.upgrade().filter(|_| key == gdk::Key::Escape) else { return glib::Propagation::Proceed };
            if this.split.is_collapsed() || !this.search_bar.is_search_mode() {
                return glib::Propagation::Proceed;
            }
            this.search_bar.set_search_mode(false);
            glib::Propagation::Stop
        });
        self.split.add_controller(keys);
    }

    /// Whether something lies over the chats: a picture, a dialog, or the page
    /// without any.
    fn is_covered(&self) -> bool {
        self.viewer.is_open() || self.window.visible_dialog().is_some() || self.is_first_run()
    }

    fn is_first_run(&self) -> bool {
        self.whole.visible_child_name().as_deref() == Some("welcome")
    }

    /// Opens the chat after the one that is open, in the order of the list, or
    /// the one before.
    fn go_beside(&self, forward: bool) -> bool {
        if self.is_covered() {
            return false;
        }
        let rows = (0..).map_while(|at| self.list.row_at_index(at));
        let listed: Vec<Key> = rows.filter(|row| self.is_listed(row)).filter_map(|row| row_key(&row)).collect();
        let open = self.chat_view.key();
        let Some(key) = neighbour(&listed, open.as_ref(), forward) else { return !listed.is_empty() };
        self.open_chat(key);
        // The row may be out of sight.
        let row = self.open_row();
        if let Some(place) = row.and_then(|row| row.compute_bounds(&self.lists)) {
            self.list_scroll.vadjustment().clamp_page(f64::from(place.y()), f64::from(place.y() + place.height()));
        }
        true
    }

    /// Brings up the search of the list, unless something lies over it.
    fn show_search(&self) -> bool {
        if self.is_covered() {
            return false;
        }
        // Side by side with the list, the conversation stays the page to be
        // seen when the window becomes narrow.
        if self.split.is_collapsed() {
            self.split.set_show_content(false);
        }
        self.search_bar.set_search_mode(true);
        self.search.grab_focus();
        true
    }

    /// Has a long press, the other button of a mouse and the menu key open the
    /// menu of a chat.
    fn listen_to_menus(&self) {
        let long_press = gtk::GestureLongPress::new();
        let weak = self.me.clone();
        long_press.connect_pressed(move |gesture, x, y| {
            if weak.upgrade().is_some_and(|this| this.menu_at(x, y)) {
                // Letting go afterwards must not open the chat.
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        self.list.add_controller(long_press);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        let weak = self.me.clone();
        right_click.connect_pressed(move |gesture, _, x, y| {
            if weak.upgrade().is_some_and(|this| this.menu_at(x, y)) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        self.list.add_controller(right_click);
        let keys = gtk::EventControllerKey::new();
        let weak = self.me.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let menu = key == gdk::Key::Menu || (key == gdk::Key::F10 && modifiers.contains(gdk::ModifierType::SHIFT_MASK));
            let Some(this) = weak.upgrade().filter(|_| menu) else { return glib::Propagation::Proceed };
            let row = gtk::prelude::RootExt::focus(&this.window).and_downcast::<gtk::ListBoxRow>();
            let place = row.and_then(|row| row.compute_bounds(&this.list));
            let Some(place) = place else { return glib::Propagation::Proceed };
            let middle = (f64::from(place.x() + place.width() / 2.0), f64::from(place.y() + place.height() / 2.0));
            if this.menu_at(middle.0, middle.1) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.list.add_controller(keys);
    }

    /// Opens the menu of the chat at a point of the list. False when there is
    /// nothing to show.
    fn menu_at(&self, x: f64, y: f64) -> bool {
        let Some(row) = self.list.row_at_y(y as i32) else { return false };
        let Some((key, chat)) = row_key(&row).and_then(|key| self.chats.borrow().get(&key).cloned().map(|chat| (key, chat))) else {
            return false;
        };
        let entries = match self.accounts.borrow().iter().find(|a| a.id == key.0) {
            Some(account) => chat_menu::entries(account, &chat, |name| self.client.has(name)),
            None => Vec::new(),
        };
        if entries.is_empty() {
            return false;
        }
        // It hangs on what stays when the row goes.
        let at = self.list.compute_point(&self.lists, &graphene::Point::new(x as f32, y as f32));
        let at = at.map_or((x, y), |at| (f64::from(at.x()), f64::from(at.y())));
        row.add_css_class("chosen");
        let (weak, marked) = (self.me.clone(), row.downgrade());
        chat_menu::show(
            &self.lists,
            at,
            &entries,
            move |choice| {
                if let Some(this) = weak.upgrade() {
                    this.do_with(&key, choice, &this.toast);
                }
            },
            move || {
                if let Some(row) = marked.upgrade() {
                    row.remove_css_class("chosen");
                }
            },
        );
        true
    }

    /// Does what was chosen for a chat, and asks first when something would be
    /// lost. The row shows it once the service tells of it.
    fn do_with(&self, key: &Key, choice: chat_menu::Choice, toast: &Toast) {
        // As it is by now.
        let Some(chat) = self.chats.borrow().get(key).cloned() else { return };
        let entry = match choice {
            chat_menu::Choice::Do(entry) => entry,
            chat_menu::Choice::Mute(span) => return self.request(chat_menu::mute(span, &chat, glib::real_time() / 1000), toast),
        };
        let question = {
            let accounts = self.accounts.borrow();
            let network = tabs::network_of(&chat, &accounts).map(|id| display_name(&id)).unwrap_or_default();
            accounts.iter().find(|a| a.id == key.0).and_then(|account| ask::about(entry, account, &chat, &network))
        };
        let Some(question) = question else {
            if let Some(request) = chat_menu::request(entry, &chat, false) {
                self.request(request, toast);
            }
            return;
        };
        let (weak, toast) = (self.me.clone(), toast.clone());
        ask::ask(&self.window, question, move |everyone| {
            if let (Some(this), Some(request)) = (weak.upgrade(), chat_menu::request(entry, &chat, everyone)) {
                this.request(request, &toast);
            }
        });
    }

    /// Asks the service for something that shows by itself once it is done.
    /// `toast` says why it does not do it. That of a page about the chat has no
    /// button for one more try.
    fn request(&self, request: Request, toast: &Toast) {
        let again = Rc::ptr_eq(toast, &self.toast).then_some(&self.repeatable);
        self.client.ask(request, "Could not change the chat", toast, again);
    }

    /// On a phone, pulling the list down brings up the search.
    fn listen_to_pulling(&self) {
        let weak = self.me.clone();
        self.list_scroll.connect_edge_overshot(move |_, edge| {
            if let Some(this) = weak.upgrade()
                && edge == gtk::PositionType::Top
                && !fit::is_wide()
                && !this.search_bar.is_search_mode()
            {
                this.search_bar.set_search_mode(true);
                this.search.grab_focus();
            }
        });
        // A list with room to spare does not scroll, and could not be pulled.
        let weak = self.me.clone();
        self.list_scroll.vadjustment().connect_changed(move |adjustment| {
            let Some(this) = weak.upgrade() else { return };
            let short = !fit::is_wide() && adjustment.upper() <= adjustment.page_size();
            let policy = if short { gtk::PolicyType::External } else { gtk::PolicyType::Automatic };
            if this.list_scroll.vscrollbar_policy() != policy {
                // Not while it is being laid out.
                glib::idle_add_local_once(move || this.list_scroll.set_vscrollbar_policy(policy));
            }
        });
    }

    /// What the search for messages needs from here.
    fn search_links(me: &Weak<MainWindow>) -> Links {
        let (place, measure, open, changed) = (me.clone(), me.clone(), me.clone(), me.clone());
        Links {
            place: Box::new(move |account, chat| {
                let this = place.upgrade()?;
                let chat = this.chat(account, chat)?;
                let marks = this.overview.borrow().marks(&this.choice.borrow(), true);
                let network = tabs::network_of(&chat, &this.accounts.borrow()).filter(|_| marks);
                Some(Place { chat, network })
            }),
            measure: Box::new(move || measure.upgrade().map_or(chat_row::measure(true, false), |this| this.measure.get())),
            open: Box::new(move |(account, chat, message)| {
                let Some(this) = open.upgrade() else { return };
                let key = (account, chat);
                this.open_chat(&key);
                if this.chat_view.key() == Some(key) {
                    this.chat_view.scroll_to(&message);
                }
            }),
            changed: Box::new(move || {
                if let Some(this) = changed.upgrade() {
                    this.refresh_list();
                }
            }),
        }
    }

    fn search_messages(&self, query: &str) {
        let told = self.told.borrow();
        let settings = told.as_ref().map(|(s, _)| s);
        let routes = self.client.has(feature::WHATSAPP_MODE);
        let enabled = self.client.has(feature::SEARCH);
        let accounts = self.accounts.borrow().iter()
            .filter(|a| enabled && search::includes(&a.id, a.protocol, routes, settings))
            .map(|a| a.id.clone()).collect::<Vec<_>>();
        drop(told);
        self.found.look_for(query, accounts);
    }

    fn refresh_search(&self) {
        let query = self.search.text();
        if !search::wanted(&query).is_empty() {
            self.search_messages(&query);
        }
    }

    /// Something else is searched for, or nothing any more.
    fn look_for(&self) {
        let query = self.search.text();
        *self.wanted.borrow_mut() = search::wanted(&query);
        let wanted = self.wanted.borrow().clone();
        *self.hits.borrow_mut() =
            self.chats.borrow().iter().filter_map(|(key, chat)| Some((key.clone(), search::hit(chat, &wanted)?))).collect();
        self.list.invalidate_sort();
        let query = if wanted.is_empty() { "" } else { query.as_str() };
        self.search_messages(query);
        self.refresh_list();
        self.list_scroll.vadjustment().set_value(0.0);
    }

    fn is_searching(&self) -> bool {
        !self.wanted.borrow().is_empty()
    }

    /// Goes to the archived chats, or back to the others.
    fn show_archive(&self, archive: bool) {
        if self.in_archive.replace(archive) == archive {
            return;
        }
        // The row with the focus goes from the list, and the focus is not to
        // look for a place of its own.
        self.back.set_visible(archive);
        if archive {
            self.back.grab_focus();
        } else {
            self.lists.child_focus(gtk::DirectionType::TabForward);
        }
        self.refresh_list();
        self.list_scroll.vadjustment().set_value(0.0);
        motion::fade(&self.lists);
    }

    /// Whether the list shows a row now.
    fn is_listed(&self, row: &gtk::ListBoxRow) -> bool {
        let Some(key) = row_key(row) else {
            return self.has_archived.get() && !self.in_archive.get() && !self.is_searching();
        };
        if self.is_searching() {
            // It looks in every network, and among the archived ones.
            return self.hits.borrow().contains_key(&key);
        }
        let chats = self.chats.borrow();
        let Some(chat) = chats.get(&key) else { return false };
        let network = tabs::network_of(chat, &self.accounts.borrow());
        self.has_place(&key, chat, network.as_deref())
    }

    /// Whether a chat is in the list, or in the archive while that is shown.
    fn has_place(&self, key: &Key, chat: &Chat, network: Option<&str>) -> bool {
        let choice = self.choice.borrow();
        if self.in_archive.get() { choice.archives(chat, network) } else { choice.shows(chat, network, self.stays(key)) }
    }

    /// The row of the chat that is open.
    fn open_row(&self) -> Option<gtk::ListBoxRow> {
        let key = self.chat_view.key()?;
        self.rows.borrow().get(&key).map(|row| row.row.clone())
    }

    /// Only the chat that is open looks selected. A row that gets the focus is
    /// selected with it, which says nothing.
    fn keep_selection(&self) {
        let open = self.open_row();
        if self.list.selection_mode() == gtk::SelectionMode::Single && self.list.selected_row() != open {
            self.list.select_row(open.as_ref());
        }
    }

    /// On a phone nothing is open while the list is on screen.
    fn fit_selection(&self) {
        let alone = self.split.is_collapsed();
        self.list.set_selection_mode(if alone { gtk::SelectionMode::None } else { gtk::SelectionMode::Single });
        self.keep_selection();
    }

    /// Gives the rows the size for this window and for what the user chose.
    fn fit_rows(&self) {
        let measure = chat_row::measure(fit::is_wide(), self.theme.is_compact());
        if self.measure.replace(measure) == measure {
            return;
        }
        for row in self.rows.borrow().values() {
            row.fit(measure);
        }
        self.archive_row.fit(measure);
        self.found.fit(measure);
    }

    /// The accounts a conversation can begin from.
    fn able<'a>(&self, accounts: &'a [Account]) -> Vec<&'a Account> {
        let told = self.told.borrow();
        new_chat::able(accounts, told.as_ref().map(|(settings, _)| settings), |name| self.client.has(name))
    }

    /// Opens the sheet to begin a conversation, when there is an account for
    /// that.
    pub fn show_new_chat(&self) {
        if self.new_chat.borrow().is_some() || self.window.visible_dialog().is_some() || !self.linked.get() {
            return;
        }
        let accounts: Vec<Account> = self.able(&self.accounts.borrow()).into_iter().cloned().collect();
        // Begin with an account of the tab.
        let start = {
            let (overview, choice) = (self.overview.borrow(), self.choice.borrow());
            let tab = overview.tabs.iter().find(|tab| Some(&tab.network) == choice.tab.as_ref());
            let there = |id: &&String| accounts.iter().any(|a| a.id == **id);
            choice.account.iter().chain(tab.iter().flat_map(|tab| &tab.accounts)).find(there).cloned()
        };
        let weak = self.me.clone();
        let sheet = NewChat::open(&self.window, self.client.clone(), accounts, start.as_deref(), move |chat| {
            if let Some(this) = weak.upgrade() {
                this.go_to(chat);
            }
        });
        if let Some(sheet) = &sheet {
            let weak = self.me.clone();
            sheet.on_closed(move || {
                if let Some(this) = weak.upgrade() {
                    this.new_chat.take();
                }
            });
        }
        *self.new_chat.borrow_mut() = sheet;
    }

    /// Opens a conversation that was begun.
    fn go_to(&self, chat: Chat) {
        let key = (chat.account.clone(), chat.id.clone());
        // Its event may still be on its way, and is the newer one if not.
        if !self.chats.borrow().contains_key(&key) {
            self.upsert_chat(chat);
        }
        self.search_bar.set_search_mode(false);
        self.show_archive(false);
        self.reveal(&key);
        self.open_chat(&key);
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
            crossfade::change(&self.sidebar, || {
                self.refresh_list();
                self.list_scroll.vadjustment().set_value(0.0);
            });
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
        let archived = self.chats.borrow().get(key).is_some_and(|chat| chat.archived);
        if !archived {
            self.show_archive(false);
        }
        let next = {
            let chats = self.chats.borrow();
            let Some(chat) = chats.get(key) else { return };
            let network = tabs::network_of(chat, &self.accounts.borrow());
            self.choice.borrow().clone().revealing(chat, network.as_deref(), self.stays(key))
        };
        if *self.choice.borrow() != next {
            *self.choice.borrow_mut() = next;
            crossfade::change(&self.sidebar, || self.refresh_list());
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
            if this.call_screen.keeps_window() {
                return glib::Propagation::Stop;
            }
            this.viewer.close();
            // No microphone stays open in a window nobody sees, and what was
            // recorded waits with the rest.
            this.chat_view.finish_recording();
            this.keep_size();
            if unseen(&this.player.state()) != Unseen::Stays {
                return glib::Propagation::Proceed;
            }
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
        if self.shows_list_alone() {
            self.chat_view.finish_recording();
            self.chat_view.leave();
        }
        if let Some(key) = self.chat_view.key() {
            self.show_draft(&key);
        }
    }

    /// Whether the conversation is out of sight: on a phone, while the list is
    /// on screen.
    fn shows_list_alone(&self) -> bool {
        self.split.is_collapsed() && !self.split.shows_content()
    }

    /// Has the row of a chat say what waits to be sent there. While the
    /// conversation is on screen its entry does.
    fn show_draft(&self, key: &Key) {
        let row = self.rows.borrow().get(key).cloned();
        if let Some(row) = row {
            let seen = self.chat_view.key().as_ref() == Some(key) && !self.shows_list_alone();
            row.draft(if seen { None } else { self.chat_view.draft_line(key) });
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

    /// Gives the daemon some time to come up, from now on. It runs until the
    /// lists were told: a connection alone does not end it, as a daemon may
    /// end right after each one.
    fn await_service(&self) {
        self.out_of_reach.set(false);
        self.awaited.set(true);
        let turn = self.waits.get() + 1;
        self.waits.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local_once(REACH_LIMIT, move || {
            if let Some(this) = weak.upgrade()
                && this.waits.get() == turn
                && this.awaited.get()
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
        if !up {
            self.mismatch.set(false);
            if !self.awaited.get() {
                self.await_service();
            }
            self.refresh_status();
            self.refresh_settings();
            // Nobody would say that they stopped.
            for row in self.rows.borrow().values() {
                row.typing(false);
            }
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
                    // One that has another id by now is not gone, and its
                    // conversation may be open.
                    let renames = this.held.renames();
                    for (old, chat) in &renames {
                        this.rename_chat(old, chat);
                    }
                    this.replace_chats(as_named_now(chats, &renames));
                }
                if this.client.is_up() {
                    this.loaded.set(true);
                    this.awaited.set(false);
                    this.out_of_reach.set(false);
                }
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
            this.apply(Event::Stickers);
            for event in this.held.release() {
                this.apply(event);
            }
            this.refresh_status();
            this.refresh_settings();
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
                Ok(Reply::Settings { settings, status }) => {
                    if let Some(this) = weak.upgrade() {
                        this.restore(&settings.interface);
                        this.settings_are(settings, status);
                    }
                }
                Ok(_) => {}
                Err(e) => log::warn!("[ui] asking for the settings: {e:#}"),
            }
        }))
    }

    fn settings_are(&self, settings: Settings, status: ServiceStatus) {
        let paused = |settings: &Settings| settings.accounts.connect.clone();
        let changed = self.told.borrow().as_ref().map(|(before, _)| paused(before)) != Some(paused(&settings));
        self.player.settings(&settings.playback);
        self.call_screen.settings(&settings.calls);
        self.chat_view.want_previews(settings.privacy.link_previews);
        self.chat_view.enter_sends(settings.composer.enter_sends);
        let route = |s: &Settings| (s.accounts.whatsapp, s.accounts.whatsapp_chats);
        let route_changed = self.told.borrow().as_ref().map(|(s, _)| route(s)) != Some(route(&settings));
        self.chat_view.group_stickers(settings.stickers.grouping);
        if let Some(manager) = self.sticker_manager.borrow().as_ref() {
            manager.set_grouping(settings.stickers.grouping);
            manager.set_official(settings.accounts.whatsapp == WhatsappMode::Arton);
        }
        *self.kept.borrow_mut() = Some(Choice::remembered(&settings.interface));
        *self.told.borrow_mut() = Some((settings, status));
        if route_changed {
            self.refresh_search();
        }
        if changed || route_changed {
            // No conversation begins from an account that is paused.
            self.refresh_status();
        }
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
        self.client.replace_daemon();
    }

    fn replace_chats(&self, chats: Vec<Chat>) {
        let keep: std::collections::HashSet<Key> = chats.iter().map(|c| (c.account.clone(), c.id.clone())).collect();
        let gone: Vec<Key> = self.rows.borrow().keys().filter(|k| !keep.contains(*k)).cloned().collect();
        for key in gone {
            self.remove_chat(&key, true);
        }
        for chat in chats {
            self.upsert_chat(chat);
        }
        // An account without any chat may still be fetching them.
        let (accounts, chats) = (self.accounts.borrow(), self.chats.borrow());
        let fetched = |account: &str| chats.keys().any(|key| key.0 == account);
        self.chat_view.keep_drafts(|key| accounts.iter().any(|a| a.id == key.0) && (chats.contains_key(key) || !fetched(&key.0)));
    }

    fn upsert_chat(&self, chat: Chat) {
        let key = (chat.account.clone(), chat.id.clone());
        self.chats.borrow_mut().insert(key.clone(), chat.clone());
        match search::hit(&chat, &self.wanted.borrow()) {
            Some(hit) => self.hits.borrow_mut().insert(key.clone(), hit),
            None => self.hits.borrow_mut().remove(&key),
        };
        let there = self.rows.borrow().get(&key).cloned();
        let row = there.unwrap_or_else(|| {
            let row = ChatRow::new(self.measure.get());
            name_row(&row, &key);
            self.rows.borrow_mut().insert(key.clone(), row.clone());
            self.list.append(&row.row);
            if self.chat_view.key().as_ref() == Some(&key) {
                // It went and is there again: it was emptied.
                self.chat_view.reload();
                self.keep_selection();
            }
            row
        });
        row.show(&chat);
        self.show_draft(&key);
        row.row.changed();
        self.chat_view.update_header(&chat);
        self.refresh_status();
    }

    /// The chat `old` is this one from now on: its row, its conversation and
    /// what is remembered of it go on under the new id. The service tells of
    /// it in more than one way, and only the first one does something.
    fn rename_chat(&self, old: &str, chat: &Chat) {
        let (old, new) = ((chat.account.clone(), old.to_string()), (chat.account.clone(), chat.id.clone()));
        let open = self.chat_view.key().as_ref() == Some(&old);
        if old == new || !open && !self.chats.borrow().contains_key(&old) {
            return;
        }
        move_key(&mut self.chats.borrow_mut(), &old, &new);
        move_key(&mut self.hits.borrow_mut(), &old, &new);
        let spare = move_key(&mut self.rows.borrow_mut(), &old, &new);
        if let Some(row) = spare {
            self.list.remove(&row.row);
        } else if let Some(row) = self.rows.borrow().get(&new) {
            name_row(row, &new);
        }
        follow(&self.stays, &old, &new);
        follow(&self.pending_open, &old, &new);
        self.found.look_again();
        self.player.renamed(&new.0, &old.1, &new.1);
        self.viewer.renamed(&new.0, &old.1, &new.1);
        let account = self.accounts.borrow().iter().find(|a| a.id == new.0).cloned();
        self.chat_view.renamed(&old.1, chat, account.as_ref());
        self.keep_selection();
        if open {
            self.report_focus();
        }
    }

    /// Takes a chat off the list. One that is not gone `for_good` may be there
    /// again in a moment.
    fn remove_chat(&self, key: &Key, for_good: bool) {
        self.chats.borrow_mut().remove(key);
        self.hits.borrow_mut().remove(key);
        let row = self.rows.borrow_mut().remove(key);
        if let Some(row) = row {
            self.list.remove(&row.row);
        }
        self.found.forget_chat(&key.0, &key.1);
        if self.stays(key) {
            self.stays.take();
        }
        if for_good {
            self.close_gone(key);
        } else {
            self.chat_view.emptied(key);
            let (weak, key) = (self.me.clone(), key.clone());
            glib::timeout_add_local_once(BACK_LIMIT, move || {
                if let Some(this) = weak.upgrade() {
                    this.close_gone(&key);
                }
            });
        }
        self.refresh_status();
    }

    /// Closes the conversation of a chat that is no longer there. What was
    /// being written in it goes with it.
    fn close_gone(&self, key: &Key) {
        if self.chats.borrow().contains_key(key) {
            return;
        }
        if self.chat_view.key().as_ref() == Some(key) {
            self.chat_view.close();
            self.split.set_show_content(false);
        }
        self.chat_view.forget_draft(key);
    }

    /// Brings the window to the front on a chat, as a notification asks.
    pub fn show_chat(&self, key: &Key) {
        // A call has its own screen, and a daemon may ask for the caller's
        // chat only to bring the app up: the conversation under the screen
        // stays the one the user was in.
        if !self.call_screen.stays_for(&key.0, &key.1) {
            self.call_screen.leave();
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
        let before = self.chat_view.key();
        if before.as_ref() != Some(key) {
            let accounts = self.accounts.borrow();
            self.chat_view.open(chat, accounts.iter().find(|a| a.id == key.0));
        } else {
            self.chat_view.show_messages();
            if self.shows_list_alone() {
                self.chat_view.come_back(chat.unread);
            }
        }
        for key in before.iter().chain([key]) {
            self.show_draft(key);
        }
        self.keep_selection();
        self.split.set_show_content(true);
        self.report_focus();
        // The mark made by hand is for the next time it is opened, which is
        // now. Coming back to the window does not take it away.
        let marked = self.chats.borrow().get(key).is_some_and(|chat| chat.marked_unread && chat.unread == 0);
        if marked {
            self.client.send(Request::MarkRead { account: key.0.clone(), chat: key.1.clone() });
        }
    }

    /// Shows the current state everywhere. The sidebar follows in a moment,
    /// and once for all that is told until then.
    fn refresh_status(&self) {
        let targets = self.sticker_accounts();
        self.chat_view.set_accounts(&self.accounts.borrow(), &targets);
        if let Some(manager) = self.sticker_manager.borrow().as_ref() {
            manager.set_accounts(&targets);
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
        let searching = self.is_searching();
        let archived = choice.archived(chats.values(), &accounts);
        self.has_archived.set(archived.chats > 0);
        self.archive_row.show(archived.unread);
        if archived.chats == 0 && self.loaded.get() {
            // The last one has left it.
            self.in_archive.set(false);
        }
        let in_archive = self.in_archive.get() && !searching;
        self.back.set_visible(in_archive);

        self.tab_bar.root.set_visible(overview.has_toggles() && !searching && !in_archive);
        self.tab_bar.show(&overview, &choice, &accounts);
        // The archive may have networks that have no tab.
        let marks = overview.marks(&choice, searching || (in_archive && choice.tab.is_none()));
        let shared = !searching && !overview.sharing(choice.tab.as_deref()).is_empty();
        let mut hidden = !searching && !in_archive && (choice.unread || choice.groups);
        for (key, row) in self.rows.borrow().iter() {
            let Some(chat) = chats.get(key) else { continue };
            let network = tabs::network_of(chat, &accounts);
            hidden &= !choice.shows(chat, network.as_deref(), self.stays(key));
            row.mark(network.as_deref().filter(|_| marks));
            let through = accounts.iter().find(|a| shared && a.id == key.0 && tabs::is_bridged(chat, &accounts));
            row.via(through.map(|account| trf("via {}", &network::short_label(account, &accounts))).as_deref());
            row.tag(searching && chat.archived);
        }
        self.list.invalidate_filter();
        let none = self.hits.borrow().is_empty();
        self.chats_heading.set_visible(searching && !none);

        self.nothing.set_icon(choice.tab.as_deref().map_or(GENERIC_ICON, network::icon_of));
        self.nothing.set_title(&choice.nothing());
        self.not_found.set_title(&trf("Nothing found for “{}”", self.search.text().trim()));
        let side = side(Known {
            chats: !chats.is_empty(),
            accounts: !accounts.is_empty(),
            loaded: self.loaded.get(),
            // While a connection stands it may only be slow.
            out_of_reach: self.out_of_reach.get() && !self.linked.get(),
            hidden,
            not_found: searching && none && self.found.is_empty() && !self.found.is_looking(),
        });
        *self.overview.borrow_mut() = overview;
        self.show_side(side, &accounts);
        self.show_new_buttons(side, &accounts, searching || in_archive);
    }

    /// Shows how to begin a conversation, where an account can. `elsewhere` is
    /// whether the list is at something else.
    fn show_new_buttons(&self, side: Side, accounts: &[Account], elsewhere: bool) {
        let able = self.linked.get() && !self.able(accounts).is_empty();
        let round = able && !fit::is_wide() && !elsewhere && matches!(side, Side::List | Side::Nothing | Side::NoChats);
        self.new_button.set_visible(able && fit::is_wide());
        self.round_button.set_visible(round);
        self.lists.set_margin_bottom(if round { UNDER_ROUND } else { 0 });
    }

    /// Shows a page of the sidebar, and what the header and the banner say.
    fn show_side(&self, side: Side, accounts: &[Account]) {
        self.welcome(side == Side::NoAccounts);
        self.turn_to(match side {
            Side::Loading => "loading",
            Side::OutOfReach => "away",
            Side::NoAccounts | Side::NoChats => "empty",
            Side::Nothing => "nothing",
            Side::NotFound => "not-found",
            Side::List => "list",
        });
        if self.in_archive.get() && !self.is_searching() {
            let tab = self.choice.borrow().tab.as_deref().map(display_name);
            self.heading.show_page(tr("Archived"), &tab.unwrap_or_default());
        } else {
            // What is known of the accounts is of when the daemon was there.
            self.heading.show(&if self.linked.get() { tabs::trouble(accounts) } else { Trouble::default() });
        }

        // One that is linked, or gone, is told of when it happens again.
        self.relink_seen.borrow_mut().retain(|id| accounts.iter().any(|a| a.id == *id && a.state == AccountState::NeedsLogin));
        let (title, button) = if !self.linked.get() {
            // The page says it, or it is still early to say so.
            let told = matches!(side, Side::Loading | Side::OutOfReach);
            (if told { String::new() } else { tr("Background service not reachable").to_string() }, None)
        } else if self.mismatch.get() {
            (tr("The background service is from another version of Confluence. Restart it or the device.").to_string(), None)
        } else if let Some(a) = accounts.iter().find(|a| a.state == AccountState::NeedsLogin && !self.relink_seen.borrow().contains(&a.id)) {
            (format!("{} · {}", a.label, tr("Needs to be linked again")), Some(tr("Accounts")))
        } else if accounts.iter().any(|a| a.needs_verification) {
            (tr("Encrypted history is locked").to_string(), Some(tr("Unlock")))
        } else if let Some(a) = accounts.iter().find(|a| matches!(a.state, AccountState::Error { .. })) {
            // What it is stands on its page.
            (trf("Problem with {}", &network::short_name(a, accounts)), Some(tr("Accounts")))
        } else {
            (String::new(), None)
        };
        self.banner.set_title(&title);
        self.banner.set_button_label(button);
        self.banner.set_revealed(!title.is_empty());
    }

    /// Shows the welcome over the whole window, or the chats.
    fn welcome(&self, first: bool) {
        if self.is_first_run() == first {
            return;
        }
        let focus = gtk::prelude::RootExt::focus(&self.window);
        let had_focus = focus.is_none_or(|focus| focus.is_ancestor(&self.whole));
        self.whole.set_visible_child_name(if first { "welcome" } else { "chats" });
        if let Some(page) = self.whole.visible_child().filter(|_| had_focus) {
            page.child_focus(gtk::DirectionType::TabForward);
        }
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
        }
    }

    pub fn handle(&self, event: Event) {
        if let Some(event) = self.held.keep(event) {
            self.apply(event);
        }
    }

    fn apply(&self, event: Event) {
        let open = self.settings.borrow().clone();
        if let Some(settings) = &open {
            settings.on_event(&event);
        }
        match event {
            Event::Account { account } => {
                {
                    let mut accounts = self.accounts.borrow_mut();
                    match accounts.iter_mut().find(|a| a.id == account.id) {
                        Some(a) => *a = account,
                        None => accounts.push(account),
                    }
                }
                self.accounts_changed(open);
            }
            Event::AccountRemoved { account } => {
                self.accounts.borrow_mut().retain(|a| a.id != account);
                let gone: Vec<Key> = self.rows.borrow().keys().filter(|k| k.0 == account).cloned().collect();
                for key in gone {
                    self.remove_chat(&key, true);
                }
                self.accounts_changed(open);
            }
            Event::Chat { chat } => {
                if let Some(old) = &chat.replaces {
                    self.rename_chat(old, &chat);
                }
                self.upsert_chat(chat);
                if let Some(settings) = open {
                    settings.chats_changed();
                }
            }
            Event::ChatRenamed { old, chat, .. } => {
                self.rename_chat(&old, &chat);
                self.upsert_chat(chat);
                if let Some(settings) = open {
                    settings.chats_changed();
                }
            }
            Event::ChatRemoved { account, chat } => self.remove_chat(&(account, chat), false),
            Event::Messages { account, chat, messages } => {
                let incoming = messages.iter().any(|m| !m.outgoing);
                self.player.messages(&account, &chat, &messages);
                self.viewer.messages(&account, &chat, &messages);
                self.found.messages(&account, &chat, &messages);
                self.chat_view.messages(&account, &chat, messages);
                if incoming && self.chat_view.key() == Some((account, chat)) {
                    // Read as it arrives when the chat is on screen.
                    self.report_focus();
                }
            }
            Event::MessageRemoved { account, chat, message } => {
                self.player.forget(&account, &chat, &message);
                self.viewer.forget(&account, &chat, &message);
                self.found.forget(&account, &chat, &message);
                self.chat_view.remove(&account, &chat, &message);
            }
            Event::Transfer { transfer } => self.transfers.update(transfer),
            Event::MediaRemoved { .. } => self.chat_view.media_removed(),
            Event::Settings { settings, status } => self.settings_are(settings, status),
            Event::Typing { account, chat, users } => {
                let row = self.rows.borrow().get(&(account.clone(), chat.clone())).cloned();
                if let Some(row) = row {
                    row.typing(!users.is_empty());
                }
                self.chat_view.typing(&account, &chat, users);
            }
            Event::Recording { account, chat, users } => self.chat_view.recording(&account, &chat, users),
            Event::Login { flow, step } => {
                let listener = self.login_listener.borrow().clone();
                if let Some(listener) = listener {
                    listener(flow, &step);
                }
            }
            Event::Call { call } => {
                if self.call_screen.takes(&call) {
                    // It takes the microphone, and its screen covers the
                    // recorder.
                    self.chat_view.finish_recording();
                    self.player.pause();
                    self.viewer.pause();
                }
                self.call_screen.update(&self.window, call);
            }
            Event::Stickers | Event::StickerPacks => {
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

    pub fn show_whatsapp(&self) {
        self.link_account(&self.window, At::Network("whatsapp"), self.toast.clone());
    }

    pub fn show_login(&self) {
        self.link_account(&self.window, At::Networks, self.toast.clone());
    }

    /// Opens the login over `parent`, `at` one of its pages. `toast` tells what
    /// is still to be told once it is closed.
    pub fn link_account(&self, parent: &impl IsA<gtk::Widget>, at: At, toast: Toast) {
        if self.login_listener.borrow().is_some() {
            return;
        }
        let (weak, of) = (self.me.clone(), self.me.clone());
        let known = move |id: &str| of.upgrade()?.accounts.borrow().iter().find(|a| a.id == id).cloned();
        let listener = login::present(parent, self.client.clone(), at, toast, known, move |linked| {
            let Some(this) = weak.upgrade() else { return };
            this.login_listener.take();
            if let Some(account) = linked {
                this.unlock_new(&account);
            }
        });
        *self.login_listener.borrow_mut() = Some(listener);
    }

    /// Asks for the recovery key of an account of Beeper that was just linked:
    /// its old messages are locked without it.
    fn unlock_new(&self, id: &str) {
        let locked = self.accounts.borrow().iter().any(|a| a.id == id && a.needs_verification && network::is_beeper(a));
        if !locked {
            return;
        }
        let (weak, id) = (self.me.clone(), id.to_string());
        // Not from in here: the dialog is still closing.
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade().filter(|this| this.window.visible_dialog().is_none()) {
                settings::ask_recovery_key(&this.window, &this.client, &id, this.toast.clone());
            }
        });
    }

    /// Shows the keys there are.
    pub fn show_shortcuts(&self) {
        shortcuts::show(&self.window);
    }

    fn accounts_changed(&self, settings: Option<Rc<settings::Dialog>>) {
        self.refresh_status();
        self.refresh_search();
        if let Some(settings) = settings {
            settings.set_accounts(&self.accounts.borrow());
        }
    }

    /// The connection came up or went down: the settings show what there is
    /// now.
    fn refresh_settings(&self) {
        let open = self.settings.borrow().clone();
        if let Some(settings) = open {
            settings.service_changed(&self.accounts.borrow());
        }
    }

    /// Opens the settings: on their index, or at a page. When they are open
    /// already they go there.
    pub fn show_settings(&self, page: Option<Page>) {
        let open = self.settings.borrow().clone();
        if let Some(settings) = open {
            return settings.go(page);
        }
        let Some(this) = self.me.upgrade() else { return };
        let told = self.told.borrow().clone();
        let (client, theme, accounts) = (self.client.clone(), self.theme.clone(), self.accounts.borrow().clone());
        let settings = settings::Dialog::open(&this, client, theme, &accounts, told, self.toast.clone(), page);
        let weak = self.me.clone();
        settings.on_closed(move || {
            if let Some(this) = weak.upgrade() {
                this.settings.take();
            }
        });
        *self.settings.borrow_mut() = Some(settings);
    }

    /// A chat as the list has it.
    pub fn chat(&self, account: &str, chat: &str) -> Option<Chat> {
        self.chats.borrow().get(&(account.to_string(), chat.to_string())).cloned()
    }

    /// A saved companion session is not a sync target while another route is active.
    fn sticker_accounts(&self) -> Vec<Account> {
        let told = self.told.borrow();
        let mode = told.as_ref().map(|(s, _)| s.accounts.whatsapp).unwrap_or_default();
        let direct = !self.client.has(feature::WHATSAPP_MODE) || mode == WhatsappMode::Bridge;
        // The one in ARTON takes packs, whether or not its chats are here.
        let takes = |a: &&Account| match a.protocol {
            Protocol::Whatsapp if a.id == NATIVE_WHATSAPP => mode == WhatsappMode::Arton,
            Protocol::Whatsapp => direct,
            _ => true,
        };
        self.accounts.borrow().iter().filter(takes).cloned().collect()
    }

    pub fn show_stickers(&self) {
        let grouping = self.told.borrow().as_ref().map(|(settings, _)| settings.stickers.grouping).unwrap_or_default();
        let official = self.told.borrow().as_ref().is_some_and(|(s, _)| s.accounts.whatsapp == WhatsappMode::Arton);
        let manager = StickerManager::new(self.client.clone(), &self.sticker_accounts(), grouping, official, self.toast.clone());
        let weak = self.me.clone();
        manager.on_closed(move || {
            if let Some(this) = weak.upgrade() {
                this.sticker_manager.borrow_mut().take();
            }
        });
        manager.present(&self.window);
        *self.sticker_manager.borrow_mut() = Some(manager);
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
        // A search says so, and not a toggle that it does not look at.
        assert_eq!(side(Known { hidden: true, not_found: true, ..known }), Side::NotFound);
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
    fn one_key_brings_up_the_search() {
        use gdk::{Key as K, ModifierType as M};
        assert!(is_to_search(K::k, M::CONTROL_MASK) && is_to_search(K::K, M::CONTROL_MASK | M::LOCK_MASK));
        assert!(!is_to_search(K::k, M::empty()) && !is_to_search(K::K, M::CONTROL_MASK | M::SHIFT_MASK));
        assert!(!is_to_search(K::j, M::CONTROL_MASK));
        assert!(is_to_search(K::f, M::CONTROL_MASK) && !is_to_search(K::f, M::ALT_MASK));
        assert_eq!(is_to_neighbour(K::Down, M::ALT_MASK), Some(true));
        assert_eq!(is_to_neighbour(K::Up, M::ALT_MASK | M::LOCK_MASK), Some(false));
        // With any other key, or none, the arrows are the field's.
        assert_eq!((is_to_neighbour(K::Up, M::empty()), is_to_neighbour(K::Up, M::ALT_MASK | M::SHIFT_MASK)), (None, None));
    }

    #[test]
    fn the_chat_beside_is_the_next_of_the_list() {
        let listed = ["a", "b", "c"];
        assert_eq!(neighbour(&listed, Some(&"b"), true), Some(&"c"));
        assert_eq!(neighbour(&listed, Some(&"b"), false), Some(&"a"));
        // It ends where the list does.
        assert_eq!((neighbour(&listed, Some(&"c"), true), neighbour(&listed, Some(&"a"), false)), (None, None));
        // One that is not listed has none beside it.
        assert_eq!((neighbour(&listed, None, true), neighbour(&listed, Some(&"z"), false)), (Some(&"a"), Some(&"a")));
        assert_eq!(neighbour::<&str>(&[], None, true), None);
    }

    #[test]
    fn a_renamed_chat_is_there_once() {
        let key = |id: &str| ("a".to_string(), id.to_string());
        let (old, new) = (key("old"), key("new"));
        let mut rows = HashMap::from([(old.clone(), 1), (key("other"), 2)]);
        assert_eq!(move_key(&mut rows, &old, &new), None);
        assert_eq!(rows, HashMap::from([(new.clone(), 1), (key("other"), 2)]));
        // It is told of again.
        assert_eq!(move_key(&mut rows, &old, &new), None);
        assert_eq!(rows.len(), 2);
        // Both were there: the one of the new id stays.
        rows.insert(old.clone(), 3);
        assert_eq!(move_key(&mut rows, &old, &new), Some(3));
        assert_eq!(rows, HashMap::from([(new.clone(), 1), (key("other"), 2)]));

        // What was to be opened, and what stays among the unread ones.
        let kept = RefCell::new(Some(old.clone()));
        follow(&kept, &old, &new);
        assert_eq!(kept.take(), Some(new.clone()));
        let kept = RefCell::new(Some(key("other")));
        follow(&kept, &old, &new);
        assert_eq!(kept.take(), Some(key("other")));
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

    #[test]
    fn a_chat_renamed_while_the_lists_come_is_not_gone() {
        let chat = |id: &str, name: &str| Chat { account: "a".into(), id: id.into(), name: name.into(), ..Chat::default() };
        let held = Held::default();
        assert!(held.renames().is_empty());
        held.start();
        assert!(held.keep(Event::Chat { chat: chat("other", "Other") }).is_none());
        assert!(held.keep(Event::ChatRenamed { account: "a".into(), old: "one".into(), chat: chat("two", "Two") }).is_none());
        assert!(held.keep(Event::Chat { chat: Chat { replaces: Some("two".into()), ..chat("three", "Three") } }).is_none());
        assert!(held.keep(removed("one")).is_none());
        let renames = held.renames();
        assert_eq!(renames.iter().map(|(old, chat)| (old.as_str(), chat.id.as_str())).collect::<Vec<_>>(), [("one", "two"), ("two", "three")]);
        // They are applied in their turn as well.
        assert_eq!(held.release().len(), 4);

        let named = |list: Vec<Chat>| as_named_now(list, &renames).iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        // The list was made before all that, in the middle of it, or after.
        assert_eq!(named(vec![chat("one", "One"), chat("other", "Other")]), ["Other", "Three"]);
        assert_eq!(named(vec![chat("two", "Two"), chat("other", "Other")]), ["Other", "Three"]);
        assert_eq!(named(vec![chat("three", "By now"), chat("other", "Other")]), ["By now", "Other"]);
        // A chat of another account may have the same id.
        assert_eq!(named(vec![Chat { account: "b".into(), ..chat("one", "Not that one") }]), ["Not that one", "Three"]);
    }
}
