//! The panel under the composer, with emoji and stickers. The library of these
//! lives in the daemon and is shared by every account; here it is browsed by
//! the network each sticker comes from, by category and pack, or searched.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, Protocol, Sticker};

use crate::client::Client;
use crate::emoji::EmojiGrid;
use crate::i18n::{tr, trf};
use crate::toasts::Toast;
use crate::{motion, network, pictures, stage};

/// Side of a sticker in the grid, in pixels.
const CELL: i32 = 60;
/// Pixels decoded per thumbnail; twice the cell for dense screens.
const THUMB: u32 = 128;
/// Height of the grid: two rows and a hint of the third.
const GRID_HEIGHT: i32 = 164;
/// Side of the large view a held sticker opens.
const PREVIEW: i32 = 220;
/// Recently used stickers shown in their tab.
const RECENT_LIMIT: usize = 40;

/// Emotion categories, told by the emojis a sticker stands for. Each has
/// the emoji shown on its tab, its name and the emojis that belong to it.
const MOODS: [(&str, &str, &str); 6] = [
    ("❤", "Love", "❤😍🥰😘💕💖💗💓💞💘💝😻🫶💋♥🩷💜💙💚🧡💛🤍🖤💑💏"),
    ("😂", "Happy", "😀😃😄😁😆😂🤣😊🙂😉😎🤩😋😛😜🤪😺😸😹🙃☺😇🤭😅"),
    ("😢", "Sad", "😢😭😞😔😟🙁☹😿🥺😥😓😩😫💔😪🥲"),
    ("😠", "Angry", "😠😡🤬😤👿💢😾🙄😒🖕"),
    ("🎉", "Celebration", "🎉🥳🎊🎂🎈🍾🥂🎁🏆👏🙌💃🕺✨🎆🎇"),
    ("👋", "Greetings", "👋🤗🙏🤝👍🫡✌🤙💪😴🌙☀🌅🫂"),
];

#[derive(Clone, PartialEq, Debug)]
enum Source {
    All,
    Network(Protocol),
    /// Imported by the user; no network holds them.
    Own,
}

#[derive(Clone, PartialEq)]
enum Tab {
    Emoji,
    Recent,
    Favorites,
    Everything,
    Mood(usize),
    Pack(String),
}

#[derive(Default)]
struct State {
    all: Vec<Sticker>,
    accounts: Vec<Account>,
    source: Option<Source>,
    /// The user picked `source`; otherwise it is only where the panel
    /// opened, and follows the library as it grows.
    source_chosen: bool,
    tab: Option<Tab>,
    query: String,
    loaded: bool,
    thumbs: HashMap<String, gdk::Texture>,
}

pub struct StickerPanel {
    pub root: gtk::Box,
    sources: gtk::Box,
    tabs: gtk::Box,
    second_row: gtk::Stack,
    search: gtk::SearchEntry,
    grid: gtk::FlowBox,
    emoji: Rc<EmojiGrid>,
    pages: gtk::Stack,
    empty: gtk::Label,
    client: Client,
    toast: Toast,
    on_pick: Rc<dyn Fn(String)>,
    state: RefCell<State>,
    /// A reload is on its way.
    reloading: Cell<bool>,
    /// The library changed again while that reload was on its way.
    stale: Cell<bool>,
    /// Previews open right now. Each hangs from a cell of the grid.
    previews: Cell<u32>,
    /// The grid has to be filled again once the previews are closed.
    refill: Cell<bool>,
    me: Weak<StickerPanel>,
}

fn flat_entry(icon: &str, label: &str) -> gtk::Button {
    let content = adw::ButtonContent::new();
    content.set_icon_name(icon);
    content.set_label(label);
    content.set_halign(gtk::Align::Start);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button
}

/// Emojis compare without the variation selector and skin tone they may
/// carry, which networks add or leave out freely.
fn plain(text: &str) -> String {
    text.chars().filter(|c| *c != '\u{fe0f}' && !('\u{1f3fb}'..='\u{1f3ff}').contains(c)).collect()
}

fn in_mood(sticker: &Sticker, mood: usize) -> bool {
    let members = MOODS[mood].2;
    sticker.keywords.iter().any(|k| plain(k).chars().any(|c| members.contains(c)))
}

/// The source to show among `list`: the one the user picked while it is
/// still there, else the first, which is all of them when there are
/// several. A source that was never picked is not held on to: with one
/// network linked it is the only one, and the stickers imported later
/// would stay out of sight behind it.
fn settle_source(current: Option<&Source>, chosen: bool, list: &[Source]) -> Option<Source> {
    current.filter(|source| chosen && list.contains(source)).or(list.first()).cloned()
}

fn in_source(sticker: &Sticker, source: &Source) -> bool {
    match source {
        Source::All => true,
        Source::Network(protocol) => sticker.networks.contains(protocol),
        Source::Own => sticker.networks.is_empty(),
    }
}

impl StickerPanel {
    /// `on_pick` receives the id of the sticker to send, and `on_emoji` the
    /// emoji to write.
    pub fn new(client: Client, toast: Toast, on_pick: Rc<dyn Fn(String)>, on_emoji: impl Fn(&str) + 'static) -> Rc<StickerPanel> {
        let sources = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        // There may be more networks than fit on a phone.
        let source_scroll = gtk::ScrolledWindow::new();
        source_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        source_scroll.set_hexpand(true);
        source_scroll.set_child(Some(&sources));

        let search_toggle = gtk::ToggleButton::new();
        search_toggle.set_icon_name("system-search-symbolic");
        search_toggle.set_tooltip_text(Some(tr("Search stickers")));
        search_toggle.add_css_class("flat");

        let import_files = flat_entry("document-open-symbolic", tr("Import pictures or packs…"));
        let import_folder = flat_entry("folder-open-symbolic", tr("Import a folder…"));
        let import_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        import_box.append(&import_files);
        import_box.append(&import_folder);
        let import_menu = gtk::Popover::new();
        import_menu.set_child(Some(&import_box));
        let import = gtk::MenuButton::new();
        import.set_icon_name("list-add-symbolic");
        import.set_tooltip_text(Some(tr("Add stickers")));
        import.add_css_class("flat");
        import.set_popover(Some(&import_menu));

        let first_row = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        first_row.append(&source_scroll);
        first_row.append(&search_toggle);
        first_row.append(&import);

        // The second row holds the categories, or the search entry.
        let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let tab_scroll = gtk::ScrolledWindow::new();
        tab_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        tab_scroll.set_child(Some(&tabs));
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(tr("Emoji, pack or word")));
        search.set_hexpand(true);
        let second_row = gtk::Stack::new();
        second_row.add_named(&tab_scroll, Some("tabs"));
        second_row.add_named(&search, Some("search"));

        let grid = gtk::FlowBox::new();
        grid.set_selection_mode(gtk::SelectionMode::None);
        grid.set_homogeneous(true);
        grid.set_min_children_per_line(4);
        grid.set_max_children_per_line(16);
        grid.set_valign(gtk::Align::Start);
        grid.set_row_spacing(0);
        grid.set_column_spacing(0);
        let grid_scroll = gtk::ScrolledWindow::new();
        grid_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        grid_scroll.set_child(Some(&grid));

        let empty = gtk::Label::new(None);
        empty.set_wrap(true);
        empty.set_justify(gtk::Justification::Center);
        empty.add_css_class("dim-label");
        empty.set_margin_start(24);
        empty.set_margin_end(24);

        let pages = gtk::Stack::new();
        pages.add_named(&grid_scroll, Some("grid"));
        pages.add_named(&empty, Some("empty"));
        let emoji = EmojiGrid::new(on_emoji);
        pages.add_named(&emoji.root, Some("emoji"));
        pages.set_height_request(GRID_HEIGHT);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
        root.add_css_class("sticker-panel");
        root.append(&first_row);
        root.append(&second_row);
        root.append(&pages);

        let this = Rc::new_cyclic(|me| StickerPanel {
            root,
            sources,
            tabs,
            second_row,
            search,
            grid,
            emoji,
            pages,
            empty,
            client,
            toast,
            on_pick,
            state: RefCell::new(State::default()),
            reloading: Cell::new(false),
            stale: Cell::new(false),
            previews: Cell::new(0),
            refill: Cell::new(false),
            me: me.clone(),
        });

        let weak = this.me.clone();
        search_toggle.connect_toggled(move |toggle| {
            let Some(this) = weak.upgrade() else { return };
            if toggle.is_active() {
                this.second_row.set_visible_child_name("search");
                this.search.grab_focus();
            } else {
                this.second_row.set_visible_child_name("tabs");
                // Leaving the search shows the chosen category again.
                this.search.set_text("");
            }
        });
        let weak = this.me.clone();
        this.search.connect_search_changed(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.state.borrow_mut().query = entry.text().trim().to_lowercase();
                this.fill();
            }
        });
        this.search.connect_stop_search(move |_| search_toggle.set_active(false));

        let (weak, menu) = (this.me.clone(), import_menu.clone());
        import_files.connect_clicked(move |_| {
            menu.popdown();
            if let Some(this) = weak.upgrade() {
                this.pick_files();
            }
        });
        let weak = this.me.clone();
        import_folder.connect_clicked(move |_| {
            import_menu.popdown();
            if let Some(this) = weak.upgrade() {
                this.pick_folder();
            }
        });
        this
    }

    /// Loads the library the first time the panel is shown.
    pub fn ensure_loaded(&self) {
        if !self.state.borrow().loaded {
            self.reload();
        }
    }

    /// The daemon reported a change in the library.
    pub fn changed(&self) {
        if self.state.borrow().loaded {
            self.reload();
        }
    }

    /// The linked accounts changed: they decide which networks are offered.
    pub fn set_accounts(&self, accounts: &[Account]) {
        if self.state.borrow().accounts == accounts {
            return;
        }
        self.state.borrow_mut().accounts = accounts.to_vec();
        if self.state.borrow().loaded {
            self.rebuild();
        }
    }

    fn reload(&self) {
        if self.reloading.replace(true) {
            // One more reload after this one covers any number of changes.
            self.stale.set(true);
            return;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::ListStickers).await;
            let Some(this) = weak.upgrade() else { return };
            this.reloading.set(false);
            if this.stale.replace(false) {
                this.reload();
                return;
            }
            match reply {
                Ok(Reply::Stickers { stickers }) => {
                    {
                        let mut st = this.state.borrow_mut();
                        st.thumbs.retain(|id, _| stickers.iter().any(|s| s.id == *id));
                        st.all = stickers;
                        st.loaded = true;
                    }
                    this.rebuild();
                }
                Ok(_) => {}
                Err(e) => (this.toast)(format!("{e:#}")),
            }
        });
    }

    /// The sources worth a button: every network that is linked or has
    /// stickers, and the user's own imports when there are any.
    fn source_list(&self) -> Vec<Source> {
        let st = self.state.borrow();
        let mut networks = network::linked(&st.accounts);
        for protocol in st.all.iter().flat_map(|s| s.networks.iter()) {
            if !networks.contains(protocol) {
                networks.push(*protocol);
            }
        }
        let mut list: Vec<Source> = networks.into_iter().map(Source::Network).collect();
        if st.all.iter().any(|s| s.networks.is_empty()) {
            list.push(Source::Own);
        }
        // With a single source there is nothing to tell apart.
        if list.len() > 1 {
            list.insert(0, Source::All);
        }
        list
    }

    fn in_view(&self) -> Vec<Sticker> {
        let st = self.state.borrow();
        let source = st.source.clone().unwrap_or(Source::All);
        st.all.iter().filter(|s| in_source(s, &source)).cloned().collect()
    }

    fn matches(&self, sticker: &Sticker, query: &str) -> bool {
        let query = plain(query);
        if sticker.pack.as_ref().is_some_and(|p| p.to_lowercase().contains(&query)) {
            return true;
        }
        if sticker.keywords.iter().any(|k| plain(&k.to_lowercase()).contains(&query)) {
            return true;
        }
        // A category's name finds the stickers of that category.
        let by_mood = MOODS.iter().enumerate().any(|(i, (_, name, _))| {
            let named = name.to_lowercase().starts_with(&query) || tr(name).to_lowercase().starts_with(&query);
            named && in_mood(sticker, i)
        });
        let accounts = &self.state.borrow().accounts;
        by_mood || sticker.networks.iter().any(|n| network::name_for(*n, accounts).to_lowercase().starts_with(&query))
    }

    fn shown(&self) -> Vec<Sticker> {
        let view = self.in_view();
        let (tab, query) = {
            let st = self.state.borrow();
            (st.tab.clone().unwrap_or(Tab::Everything), st.query.clone())
        };
        if !query.is_empty() {
            return view.into_iter().filter(|s| self.matches(s, &query)).collect();
        }
        match tab {
            // The daemon lists the most recently used first.
            Tab::Recent => view.into_iter().filter(|s| s.last_used > 0).take(RECENT_LIMIT).collect(),
            Tab::Favorites => view.into_iter().filter(|s| s.favorite).collect(),
            Tab::Everything | Tab::Emoji => view,
            Tab::Mood(mood) => view.into_iter().filter(|s| in_mood(s, mood)).collect(),
            Tab::Pack(name) => view.into_iter().filter(|s| s.pack.as_ref() == Some(&name)).collect(),
        }
    }

    fn rebuild(&self) {
        let list = self.source_list();
        let source = {
            let mut st = self.state.borrow_mut();
            let settled = settle_source(st.source.as_ref(), st.source_chosen, &list);
            if settled != st.source {
                st.source = settled;
                st.source_chosen = false;
            }
            st.source.clone().unwrap_or(Source::All)
        };

        while let Some(child) = self.sources.first_child() {
            self.sources.remove(&child);
        }
        let accounts = self.state.borrow().accounts.clone();
        let mut group: Option<gtk::ToggleButton> = None;
        for item in &list {
            let (icon, tip) = match item {
                Source::All => ("view-app-grid-symbolic", tr("All networks")),
                Source::Network(protocol) => (network::icon(*protocol), network::name_for(*protocol, &accounts)),
                Source::Own => ("folder-pictures-symbolic", tr("My stickers")),
            };
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(tip));
            button.add_css_class("flat");
            button.set_group(group.as_ref());
            button.set_active(*item == source);
            let (weak, target) = (self.me.clone(), item.clone());
            button.connect_toggled(move |b| {
                if !b.is_active() {
                    return;
                }
                if let Some(this) = weak.upgrade() {
                    {
                        let mut st = this.state.borrow_mut();
                        st.source = Some(target.clone());
                        st.source_chosen = true;
                        // No emoji is of a network: these are its stickers.
                        st.tab.take_if(|tab| *tab == Tab::Emoji);
                    }
                    this.rebuild_tabs();
                }
            });
            self.sources.append(&button);
            group.get_or_insert(button);
        }
        self.sources.set_visible(list.len() > 1);
        self.rebuild_tabs();
    }

    fn rebuild_tabs(&self) {
        let view = self.in_view();
        let mut packs: Vec<String> = Vec::new();
        for pack in view.iter().filter_map(|s| s.pack.as_ref()) {
            if !packs.contains(pack) {
                packs.push(pack.clone());
            }
        }
        packs.sort_by_key(|p| p.to_lowercase());
        let moods: Vec<usize> = (0..MOODS.len()).filter(|m| view.iter().any(|s| in_mood(s, *m))).collect();

        let tab = {
            let mut st = self.state.borrow_mut();
            let keep = match &st.tab {
                Some(Tab::Pack(name)) => packs.contains(name),
                Some(Tab::Mood(mood)) => moods.contains(mood),
                Some(_) => true,
                None => false,
            };
            if !keep {
                // Open on what is most likely wanted and not empty.
                st.tab = Some(if view.iter().any(|s| s.last_used > 0) {
                    Tab::Recent
                } else if view.iter().any(|s| s.favorite) {
                    Tab::Favorites
                } else if view.is_empty() {
                    Tab::Emoji
                } else {
                    Tab::Everything
                });
            }
            st.tab.clone().unwrap_or(Tab::Everything)
        };

        while let Some(child) = self.tabs.first_child() {
            self.tabs.remove(&child);
        }
        let mut group: Option<gtk::ToggleButton> = None;
        let mut add = |button: gtk::ToggleButton, tip: &str, target: Tab| {
            button.add_css_class("flat");
            button.add_css_class("sticker-tab");
            button.set_tooltip_text(Some(tip));
            button.set_group(group.as_ref());
            button.set_active(target == tab);
            let weak = self.me.clone();
            button.connect_toggled(move |b| {
                if !b.is_active() {
                    return;
                }
                if let Some(this) = weak.upgrade() {
                    this.state.borrow_mut().tab = Some(target.clone());
                    this.fill();
                }
            });
            self.tabs.append(&button);
            group.get_or_insert(button);
        };
        for (icon, tip, target) in [
            ("face-smile-symbolic", tr("Emoji"), Tab::Emoji),
            ("document-open-recent-symbolic", tr("Recent"), Tab::Recent),
            ("starred-symbolic", tr("Favourites"), Tab::Favorites),
            ("view-grid-symbolic", tr("All stickers"), Tab::Everything),
        ] {
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            add(button, tip, target);
        }
        for mood in moods {
            add(gtk::ToggleButton::with_label(MOODS[mood].0), tr(MOODS[mood].1), Tab::Mood(mood));
        }
        for pack in packs {
            add(gtk::ToggleButton::with_label(&pack), &pack, Tab::Pack(pack.clone()));
        }
        self.fill();
    }

    fn fill(&self) {
        if self.previews.get() > 0 {
            // An open preview hangs from one of the cells: they stay until
            // it closes, and the grid is filled then.
            self.refill.set(true);
            return;
        }
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        if self.state.borrow().tab == Some(Tab::Emoji) {
            self.emoji.look_for(&self.state.borrow().query);
            self.pages.set_visible_child_name("emoji");
            return;
        }
        let stickers = self.shown();
        if stickers.is_empty() {
            let st = self.state.borrow();
            self.empty.set_text(if !st.query.is_empty() {
                tr("No sticker matches.")
            } else {
                match st.tab {
                    Some(Tab::Recent) => tr("The stickers you send appear here."),
                    Some(Tab::Favorites) => tr("Hold a sticker to add it to your favourites."),
                    _ => tr("No stickers yet. Save the ones you receive, or import pictures and packs with +."),
                }
            });
            self.pages.set_visible_child_name("empty");
            return;
        }
        self.pages.set_visible_child_name("grid");
        // Where a sticker comes from only needs marking among several networks.
        let badges = self.state.borrow().source == Some(Source::All);
        for sticker in stickers {
            self.grid.insert(&self.cell(&sticker, badges), -1);
        }
    }

    fn cell(&self, sticker: &Sticker, badge: bool) -> gtk::Widget {
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_size_request(CELL, CELL);
        let cached = self.state.borrow().thumbs.get(&sticker.id).cloned();
        match cached {
            Some(texture) => picture.set_paintable(Some(&texture)),
            None => {
                let (weak, shown, id, path) = (self.me.clone(), picture.downgrade(), sticker.id.clone(), sticker.path.clone());
                glib::spawn_future_local(async move {
                    let Some(texture) = pictures::thumbnail(path, THUMB).await else { return };
                    if let Some(shown) = shown.upgrade() {
                        shown.set_paintable(Some(&texture));
                    }
                    if let Some(this) = weak.upgrade() {
                        this.state.borrow_mut().thumbs.insert(id, texture);
                    }
                });
            }
        }
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&picture));
        if let Some(protocol) = sticker.networks.first().filter(|_| badge) {
            let mark = gtk::Image::from_icon_name(network::icon(*protocol));
            mark.set_pixel_size(12);
            mark.set_halign(gtk::Align::End);
            mark.set_valign(gtk::Align::End);
            mark.add_css_class("sticker-badge");
            overlay.add_overlay(&mark);
        }
        let button = gtk::Button::new();
        button.set_child(Some(&overlay));
        button.add_css_class("flat");
        button.add_css_class("sticker-cell");
        let (on_pick, id) = (self.on_pick.clone(), sticker.id.clone());
        button.connect_clicked(move |_| on_pick(id.clone()));

        // Holding or right-clicking opens the sticker's own menu.
        let long_press = gtk::GestureLongPress::new();
        let (weak, target, held) = (self.me.clone(), button.downgrade(), sticker.clone());
        long_press.connect_pressed(move |gesture, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let (Some(this), Some(button)) = (weak.upgrade(), target.upgrade()) {
                this.menu(&button, &held);
            }
        });
        button.add_controller(long_press);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        let (weak, target, held) = (self.me.clone(), button.downgrade(), sticker.clone());
        right_click.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let (Some(this), Some(button)) = (weak.upgrade(), target.upgrade()) {
                this.menu(&button, &held);
            }
        });
        button.add_controller(right_click);
        button.upcast()
    }

    /// The sticker seen large, animated if it is, with what can be done
    /// with it. It stays until an action is chosen or it is dismissed.
    fn menu(&self, parent: &gtk::Button, sticker: &Sticker) {
        let popover = gtk::Popover::new();
        popover.set_parent(parent);
        popover.set_position(gtk::PositionType::Top);
        popover.add_css_class("sticker-preview");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 4);

        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        // A picture asks for the size of its image; laid over a box of a
        // fixed size it takes that size instead.
        let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
        area.set_size_request(PREVIEW, PREVIEW);
        let frame = gtk::Overlay::new();
        frame.set_child(Some(&area));
        frame.add_overlay(&picture);
        frame.set_halign(gtk::Align::Center);
        // The small version shows at once; the full one replaces it.
        if let Some(texture) = self.state.borrow().thumbs.get(&sticker.id) {
            picture.set_paintable(Some(texture));
        }
        let (shown, path) = (picture.downgrade(), sticker.path.clone());
        glib::idle_add_local_once(move || {
            let Some(shown) = shown.upgrade() else { return };
            if let Some(texture) = pictures::load(&path) {
                shown.set_paintable(Some(&texture));
            }
            stage::animate(&shown, &path, stage::Role::Opened);
        });
        column.append(&frame);

        // What it stands for and where it comes from.
        let mut about: Vec<String> = sticker.keywords.iter().take(6).cloned().collect();
        if let Some(pack) = &sticker.pack {
            about.push(pack.clone());
        }
        if !about.is_empty() {
            let caption = gtk::Label::new(Some(&about.join("  ")));
            caption.add_css_class("caption");
            caption.add_css_class("dim-label");
            caption.set_wrap(true);
            caption.set_max_width_chars(28);
            caption.set_justify(gtk::Justification::Center);
            column.append(&caption);
        }

        let send = flat_entry("confluence-send-symbolic", tr("Send"));
        // The popover owns its buttons: holding it from them would keep it,
        // the picture and its animation alive after it closed.
        let (on_pick, pop, id) = (self.on_pick.clone(), popover.downgrade(), sticker.id.clone());
        send.connect_clicked(move |_| {
            if let Some(pop) = pop.upgrade() {
                pop.popdown();
            }
            on_pick(id.clone());
        });
        column.append(&send);

        let add = |button: gtk::Button, request: Request| {
            let (client, pop) = (self.client.clone(), popover.downgrade());
            button.connect_clicked(move |_| {
                if let Some(pop) = pop.upgrade() {
                    pop.popdown();
                }
                client.send(request.clone());
            });
            column.append(&button);
        };
        let favorite = if sticker.favorite {
            flat_entry("non-starred-symbolic", tr("Remove from favourites"))
        } else {
            flat_entry("starred-symbolic", tr("Add to favourites"))
        };
        add(favorite, Request::SetStickerFavorite { sticker: sticker.id.clone(), favorite: !sticker.favorite });
        // It can be kept in each linked network that does not hold it yet.
        let accounts = self.state.borrow().accounts.clone();
        for protocol in network::linked(&accounts).into_iter().filter(|p| !sticker.networks.contains(p)) {
            let label = trf("Save in {}", network::name_for(protocol, &accounts));
            let request = Request::FileSticker { sticker: sticker.id.clone(), network: protocol, favorite: true };
            add(flat_entry(network::icon(protocol), &label), request);
        }
        add(flat_entry("user-trash-symbolic", tr("Delete sticker")), Request::RemoveSticker { sticker: sticker.id.clone() });
        popover.set_child(Some(&column));
        self.previews.set(self.previews.get() + 1);
        let weak = self.me.clone();
        popover.connect_closed(move |p| {
            // A popover parented by hand has to be detached by hand too.
            p.unparent();
            let Some(this) = weak.upgrade() else { return };
            this.previews.set(this.previews.get().saturating_sub(1));
            if this.previews.get() == 0 && this.refill.replace(false) {
                // The library changed under the preview. The cell it hung
                // from is still handling this very signal: fill afterwards.
                let weak = this.me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(this) = weak.upgrade() {
                        this.fill();
                    }
                });
            }
        });
        motion::grow(&frame);
        popover.popup();
    }

    /// Asks the daemon to import each path and reports the total.
    fn import(&self, paths: Vec<String>) {
        let (client, toast) = (self.client.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            let mut total = 0;
            let mut failed = false;
            for path in paths {
                match client.request(Request::ImportStickers { path }).await {
                    Ok(Reply::Imported { count }) => total += count,
                    Ok(_) => {}
                    Err(e) => {
                        log::warn!("[ui] importing stickers: {e:#}");
                        failed = true;
                    }
                }
            }
            if total > 0 {
                toast(trf("Stickers added: {}", &total.to_string()));
            } else if failed {
                toast(tr("Could not import the stickers").to_string());
            } else {
                toast(tr("No stickers found there").to_string());
            }
        });
    }

    fn pick_files(&self) {
        let window = self.root.root().and_downcast::<gtk::Window>();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(tr("Pictures and sticker packs")));
        for pattern in ["*.webp", "*.png", "*.jpg", "*.jpeg", "*.gif", "*.wastickers", "*.zip"] {
            filter.add_pattern(pattern);
            filter.add_pattern(&pattern.to_uppercase());
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::new();
        dialog.set_filters(Some(&filters));
        let weak = self.me.clone();
        dialog.open_multiple(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let (Some(this), Ok(files)) = (weak.upgrade(), result) else { return };
            let paths: Vec<String> = (0..files.n_items())
                .filter_map(|i| files.item(i).and_downcast::<gio::File>())
                .filter_map(|f| f.path())
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            if !paths.is_empty() {
                this.import(paths);
            }
        });
    }

    fn pick_folder(&self) {
        let window = self.root.root().and_downcast::<gtk::Window>();
        let weak = self.me.clone();
        gtk::FileDialog::new().select_folder(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let (Some(this), Ok(folder)) = (weak.upgrade(), result) else { return };
            if let Some(path) = folder.path() {
                this.import(vec![path.to_string_lossy().into_owned()]);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_stickers_show_next_to_a_single_network() {
        let whatsapp = Source::Network(Protocol::Whatsapp);
        // One network linked: it is the only source and nobody picked it.
        let alone = [whatsapp.clone()];
        let opened = settle_source(None, false, &alone);
        assert_eq!(opened, Some(whatsapp.clone()));
        // Stickers are imported: there are sources to tell apart now, and
        // the panel moves to all of them instead of hiding the new ones.
        let with_own = [Source::All, whatsapp.clone(), Source::Own];
        assert_eq!(settle_source(opened.as_ref(), false, &with_own), Some(Source::All));
        // A source the user picked stays.
        assert_eq!(settle_source(Some(&whatsapp), true, &with_own), Some(whatsapp.clone()));
        assert_eq!(settle_source(Some(&Source::Own), true, &with_own), Some(Source::Own));
        // Until it is gone.
        assert_eq!(settle_source(Some(&Source::Own), true, &alone), Some(whatsapp));
        assert_eq!(settle_source(Some(&Source::All), true, &[]), None);
    }
}
