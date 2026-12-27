//! The panel under the composer, with emoji and stickers. The library of these
//! lives in the daemon and is shared by every account; here it is scrolled
//! through by pack, by folder or all together, for one network or for all of
//! them, or searched.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use confluence_core::ipc::feature;
use confluence_core::model::{Account, Sticker, StickerGrouping};
use gtk::glib;
use gtk::prelude::*;

use crate::client::Client;
use crate::emoji::EmojiGrid;
use crate::i18n::tr;
use crate::sticker_library::{self, Loader};
use crate::sticker_preview;
use crate::sticker_shelf::{Filter, Icon, Key, MOODS, Source, View, settle_source};
use crate::sticker_view::{Manner, StickerView};
use crate::toasts::{Toast, Undoable};
use crate::{fit, sheet, sticker_files};

/// Side of a sticker on a phone, where four go in a line, and where there is
/// more room.
const CELLS: (i32, i32) = (84, 72);
/// Height of all of it on a phone, close to that of the keyboard it takes the
/// place of, and where there is more room.
const HEIGHTS: (i32, i32) = (320, 260);
/// The icon of a pack in the strip.
const STRIP_ICON: i32 = 32;
/// Pixels a notch of the wheel moves the strip.
const STEP: f64 = 60.0;

/// The ways the stickers are grouped, with their icons and names.
pub const GROUPINGS: [(StickerGrouping, &str, &str); 3] = [
    (StickerGrouping::Pack, "view-list-symbolic", "By pack"),
    (StickerGrouping::Folder, "folder-symbolic", "By folder"),
    (StickerGrouping::All, "view-grid-symbolic", "All together"),
];

/// Something in the strip.
#[derive(Clone, PartialEq, Debug)]
enum Tab {
    Emoji,
    /// Goes to a section.
    Section(Key),
    /// Shows only these.
    Only(Filter),
}

#[derive(Clone, PartialEq, Debug)]
enum Face {
    Icon(Icon),
    Text(&'static str),
}

#[derive(Default)]
struct State {
    accounts: Vec<Account>,
    source: Option<Source>,
    /// The user picked `source`; otherwise it is only where the panel
    /// opened, and follows the library as it grows.
    source_chosen: bool,
    grouping: StickerGrouping,
    filter: Option<Filter>,
    query: String,
    /// The emoji are on show. Undecided until the library is known.
    emoji: Option<bool>,
}

pub struct StickerPanel {
    pub root: gtk::Box,
    search: gtk::SearchEntry,
    /// How the stickers are grouped: a button for each way or, on a phone, one
    /// that asks.
    ways: gtk::Box,
    way: gtk::Button,
    strip: gtk::Box,
    strip_scroll: gtk::ScrolledWindow,
    tabs: RefCell<Vec<(Tab, Face, gtk::Button)>>,
    /// The network whose stickers are on show, where there are several.
    source: gtk::Button,
    source_icon: gtk::Image,
    source_name: gtk::Label,
    view: Rc<StickerView>,
    empty: gtk::Label,
    emoji: Rc<EmojiGrid>,
    pages: gtk::Stack,
    loader: Rc<Loader>,
    client: Client,
    toast: Toast,
    on_pick: Rc<dyn Fn(String)>,
    state: RefCell<State>,
    /// It was opened once, and the library changed since while it was closed.
    loaded: Cell<bool>,
    stale: Cell<bool>,
    me: Weak<StickerPanel>,
}

/// What the strip offers for these sections. `moods` are those some sticker is
/// of, and `favorites` tells whether there are any.
fn strip(grouping: StickerGrouping, sections: &[(Key, Icon, String)], moods: &[usize], favorites: bool) -> Vec<(Tab, Face, String)> {
    let named = |icon| Face::Icon(Icon::Name(icon));
    let mut tabs = vec![(Tab::Emoji, named("face-smile-symbolic"), tr("Emoji").to_string())];
    let section = |(key, icon, title): &(Key, Icon, String)| (Tab::Section(key.clone()), Face::Icon(icon.clone()), title.clone());
    let is_first = |(key, ..): &&(Key, Icon, String)| matches!(key, Key::Recent | Key::Favorites);
    if grouping == StickerGrouping::Folder {
        tabs.extend(sections.iter().map(section));
        return tabs;
    }
    tabs.extend(sections.iter().filter(is_first).map(section));
    if grouping == StickerGrouping::All && favorites {
        tabs.push((Tab::Only(Filter::Favorites), named("starred-symbolic"), tr("Favourites").to_string()));
    }
    tabs.extend(moods.iter().map(|&mood| (Tab::Only(Filter::Mood(mood)), Face::Text(MOODS[mood].0), tr(MOODS[mood].1).to_string())));
    if grouping == StickerGrouping::Pack {
        tabs.extend(sections.iter().filter(|one| !is_first(one)).map(section));
    }
    tabs
}

impl StickerPanel {
    /// `on_pick` receives the id of the sticker to send, and `on_emoji` the
    /// emoji to write.
    pub fn new(
        client: Client,
        toast: Toast,
        undoable: Undoable,
        on_pick: Rc<dyn Fn(String)>,
        on_emoji: impl Fn(&str) + 'static,
    ) -> Rc<StickerPanel> {
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(tr("Emoji, pack or word")));
        search.set_hexpand(true);
        let ways = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        ways.add_css_class("linked");
        let way = gtk::Button::new();
        way.set_tooltip_text(Some(tr("Group the stickers")));
        way.add_css_class("flat");
        let import = gtk::Button::from_icon_name("list-add-symbolic");
        import.set_tooltip_text(Some(tr("Add stickers")));
        import.add_css_class("flat");
        let first_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        first_row.add_css_class("sticker-search");
        for part in [search.upcast_ref::<gtk::Widget>(), ways.upcast_ref(), way.upcast_ref(), import.upcast_ref()] {
            first_row.append(part);
        }

        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        // There are more packs than fit in a line.
        let strip_scroll = gtk::ScrolledWindow::new();
        strip_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        strip_scroll.set_child(Some(&strip));
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let adjustment = strip_scroll.hadjustment();
        wheel.connect_scroll(move |wheel, _, dy| {
            if dy == 0.0 || adjustment.upper() <= adjustment.page_size() {
                return glib::Propagation::Proceed;
            }
            let step = if wheel.unit() == gtk::gdk::ScrollUnit::Wheel { STEP } else { 1.0 };
            adjustment.set_value(adjustment.value() + dy * step);
            glib::Propagation::Stop
        });
        strip_scroll.add_controller(wheel);

        let source_icon = gtk::Image::new();
        let source_name = gtk::Label::new(None);
        source_name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let source_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        source_content.append(&source_icon);
        source_content.append(&source_name);
        source_content.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
        let source = gtk::Button::new();
        source.set_child(Some(&source_content));
        source.add_css_class("flat");
        source.add_css_class("sticker-source");

        let empty = gtk::Label::new(None);
        empty.set_wrap(true);
        empty.set_justify(gtk::Justification::Center);
        empty.add_css_class("dim-label");
        empty.set_margin_start(24);
        empty.set_margin_end(24);
        let emoji = EmojiGrid::new(on_emoji);

        let this = Rc::new_cyclic(|me: &Weak<StickerPanel>| {
            let with = |f: fn(&StickerPanel, &Rc<Sticker>)| {
                let weak = me.clone();
                Box::new(move |sticker: &Rc<Sticker>| {
                    if let Some(this) = weak.upgrade() {
                        f(&this, sticker);
                    }
                })
            };
            let weak = me.clone();
            let manner = Manner {
                sides: CELLS,
                all_networks: false,
                tapped: with(|this, sticker| (this.on_pick)(sticker.id.clone())),
                held: with(StickerPanel::preview),
                moved: Box::new(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.mark_tab();
                    }
                }),
                select: None,
            };
            let view = StickerView::new(client.clone(), toast.clone(), undoable, &empty, manner);
            let weak = me.clone();
            let loader = Loader::new(client.clone(), toast.clone(), move || {
                if let Some(this) = weak.upgrade() {
                    this.refresh(false);
                }
            });
            StickerPanel {
                root: gtk::Box::new(gtk::Orientation::Vertical, 0),
                search,
                ways,
                way,
                strip,
                strip_scroll,
                tabs: RefCell::default(),
                source,
                source_icon,
                source_name,
                view,
                empty,
                emoji,
                pages: gtk::Stack::new(),
                loader,
                client,
                toast,
                on_pick,
                state: RefCell::default(),
                loaded: Cell::new(false),
                stale: Cell::new(false),
                me: me.clone(),
            }
        });
        this.view.top.append(&this.source);
        this.pages.add_named(&this.view.root, Some("stickers"));
        this.pages.add_named(&this.emoji.root, Some("emoji"));
        this.pages.set_vexpand(true);
        this.root.add_css_class("sticker-panel");
        this.root.append(&first_row);
        this.root.append(&this.strip_scroll);
        this.root.append(&this.pages);

        let weak = this.me.clone();
        this.search.connect_search_changed(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            let query = entry.text().trim().to_lowercase();
            let before = std::mem::replace(&mut this.state.borrow_mut().query, query);
            if this.state.borrow().query != before {
                this.refresh(true);
            }
        });
        let weak = this.me.clone();
        this.source.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.choose_source(button);
            }
        });
        let mut first: Option<gtk::ToggleButton> = None;
        for (grouping, icon, name) in GROUPINGS {
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(tr(name)));
            button.set_group(first.as_ref());
            let weak = this.me.clone();
            button.connect_clicked(move |button| {
                if let Some(this) = weak.upgrade().filter(|_| button.is_active()) {
                    this.group(grouping);
                }
            });
            this.ways.append(&button);
            first.get_or_insert(button);
        }
        let weak = this.me.clone();
        this.way.connect_clicked(move |button| {
            let Some(this) = weak.upgrade() else { return };
            let current = this.state.borrow().grouping;
            let choices = GROUPINGS.map(|(grouping, icon, name)| (icon, tr(name).to_string(), grouping == current));
            let weak = this.me.clone();
            sheet::choose(button, &choices, move |at| {
                if let Some(this) = weak.upgrade() {
                    this.group(GROUPINGS[at].0);
                }
            });
        });
        let weak = this.me.clone();
        import.connect_clicked(move |button| {
            let choices = [
                ("document-open-symbolic", tr("Import pictures or packs…").to_string(), false),
                ("folder-open-symbolic", tr("Import a folder…").to_string(), false),
            ];
            let weak = weak.clone();
            sheet::choose(button, &choices, move |at| {
                let Some(this) = weak.upgrade() else { return };
                let import = if at == 0 { sticker_files::import_files } else { sticker_files::import_folder };
                import(&this.root, &this.client, &this.toast);
            });
        });
        this.refit();
        this
    }

    /// Loads the library the first time the panel is shown, when it changed
    /// since the last time, and when it could not be had then.
    pub fn ensure_loaded(&self) {
        let is_new = !self.loaded.replace(true);
        if is_new {
            self.refresh(true);
        }
        let is_stale = self.stale.replace(false);
        if is_new || is_stale || self.loader.has_failed() {
            self.loader.reload();
        }
    }

    /// The daemon reported a change in the library.
    pub fn changed(&self) {
        if !self.loaded.get() {
            return;
        }
        if self.root.is_mapped() { self.loader.reload() } else { self.stale.set(true) }
    }

    /// The linked accounts changed: they decide which networks are offered.
    pub fn set_accounts(&self, accounts: &[Account]) {
        if self.state.borrow().accounts == accounts {
            return;
        }
        self.state.borrow_mut().accounts = accounts.to_vec();
        if self.loaded.get() {
            self.refresh(false);
        }
    }

    /// The grouping that is kept, which may have been chosen somewhere else.
    pub fn set_grouping(&self, grouping: StickerGrouping) {
        if self.state.borrow().grouping == grouping {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.grouping = grouping;
            state.filter = None;
        }
        if self.loaded.get() {
            self.refresh(true);
        }
    }

    /// The window became a phone's, or no longer is one.
    pub fn refit(&self) {
        let wide = fit::is_wide();
        self.root.set_height_request(if wide { HEIGHTS.1 } else { HEIGHTS.0 });
        self.source_name.set_visible(wide);
        self.show_grouping();
        self.view.refit();
    }

    /// Goes back one step within the panel. False when there is nothing to go
    /// back from.
    pub fn back(&self) -> bool {
        let is_searching = !self.search.text().is_empty();
        if is_searching {
            self.search.set_text("");
        }
        is_searching
    }

    /// Runs `f` when Escape is pressed in the search.
    pub fn on_stop(&self, f: impl Fn() + 'static) {
        self.search.connect_stop_search(move |_| f());
    }

    /// Shows how the stickers are grouped, where that can be chosen.
    fn show_grouping(&self) {
        let can = self.client.has(feature::PACKS) && self.client.has(feature::SETTINGS);
        let (wide, grouping) = (fit::is_wide(), self.state.borrow().grouping);
        self.ways.set_visible(can && wide);
        self.way.set_visible(can && !wide);
        let mut next = self.ways.first_child();
        for (one, icon, name) in GROUPINGS {
            let Some(button) = next.and_downcast::<gtk::ToggleButton>() else { return };
            button.set_active(one == grouping);
            if one == grouping {
                self.way.set_icon_name(icon);
                self.way.set_tooltip_text(Some(&format!("{}: {}", tr("Group the stickers"), tr(name))));
            }
            next = button.next_sibling();
        }
    }

    fn group(&self, grouping: StickerGrouping) {
        let before = self.state.borrow().grouping;
        if before == grouping {
            return;
        }
        self.set_grouping(grouping);
        let weak = self.me.clone();
        sticker_library::keep_grouping(&self.client, grouping, &self.toast, move || {
            if let Some(this) = weak.upgrade() {
                this.set_grouping(before);
            }
        });
    }

    fn choose_source(&self, button: &gtk::Button) {
        let (sources, accounts, current) = {
            let state = self.state.borrow();
            (self.loader.library().sources(&state.accounts), state.accounts.clone(), state.source.clone())
        };
        let choices: Vec<(&str, String, bool)> = sources
            .iter()
            .map(|source| {
                let (icon, name) = source.face(&accounts);
                (icon, name.to_string(), Some(source) == current.as_ref())
            })
            .collect();
        let weak = self.me.clone();
        sheet::choose(button, &choices, move |at| {
            let Some(this) = weak.upgrade() else { return };
            {
                let mut state = this.state.borrow_mut();
                state.source = Some(sources[at].clone());
                state.source_chosen = true;
                state.filter = None;
            }
            this.refresh(true);
        });
    }

    /// Shows what the library has now. `anew` when something else is looked at,
    /// from its beginning.
    fn refresh(&self, anew: bool) {
        let library = self.loader.library();
        let mut state = self.state.borrow_mut();
        let sources = library.sources(&state.accounts);
        let settled = settle_source(state.source.as_ref(), state.source_chosen, &sources);
        if settled != state.source {
            state.source = settled;
            state.source_chosen = false;
        }
        let source = state.source.clone().unwrap_or(Source::All);
        let moods = library.moods(&source);
        if matches!(state.filter, Some(Filter::Mood(mood)) if !moods.contains(&mood)) {
            state.filter = None;
        }
        if library.is_known() && state.emoji.is_none() {
            // There is nothing else to begin with.
            state.emoji = Some(library.stickers().is_empty());
        }
        let is_emoji = state.emoji.unwrap_or(false);
        let grouping = if library.has_packs() { state.grouping } else { StickerGrouping::Pack };
        let (query, accounts, filter) = (state.query.clone(), state.accounts.clone(), state.filter);
        drop(state);

        // Where a sticker comes from only needs marking among several networks.
        let badges = sources.len() > 1 && source == Source::All;
        let (icon, name) = source.face(&accounts);
        self.source_icon.set_icon_name(Some(icon));
        self.source_name.set_text(name);
        self.source.set_tooltip_text(Some(name));
        self.source.update_property(&[gtk::accessible::Property::Label(name)]);
        self.source.set_visible(sources.len() > 1);
        self.empty.set_text(if query.is_empty() {
            tr("No stickers yet. Save the ones you receive, or import pictures and packs with +.")
        } else {
            tr("No sticker matches.")
        });
        let view = |query, filter| View { source: &source, grouping, filter, query, accounts: &accounts, managing: false };
        self.view.show(&library, &view(&query, filter), badges, anew);
        self.show_grouping();

        // The strip stays as it is while something is looked for, or only some
        // are shown.
        let favorites = library.stickers().iter().any(|sticker| sticker.favorite && source.holds(sticker));
        let sections = library.sections(&view("", None));
        let sections: Vec<_> =
            sections.into_iter().filter(|s| s.key != Key::Loading).map(|s| (s.key, s.icon, s.title)).collect();
        self.show_strip(strip(grouping, &sections, &moods, favorites));
        if is_emoji {
            self.emoji.look_for(&query);
        }
        self.pages.set_visible_child_name(if is_emoji { "emoji" } else { "stickers" });
        self.mark_tab();
    }

    fn show_strip(&self, wanted: Vec<(Tab, Face, String)>) {
        let same = {
            let tabs = self.tabs.borrow();
            tabs.len() == wanted.len() && tabs.iter().zip(&wanted).all(|((tab, face, _), (other, looks, _))| tab == other && face == looks)
        };
        if !same {
            let had_focus = self.strip.focus_child().is_some();
            for (_, _, button) in self.tabs.take() {
                self.strip.remove(&button);
            }
            for (tab, face, _) in &wanted {
                let button = gtk::Button::new();
                match face {
                    Face::Text(text) => button.set_label(text),
                    Face::Icon(icon) => {
                        let image = gtk::Image::new();
                        if matches!(icon, Icon::File(_)) {
                            image.set_pixel_size(STRIP_ICON);
                        }
                        self.view.show_icon(icon, &image);
                        button.set_child(Some(&image));
                    }
                }
                button.add_css_class("flat");
                button.add_css_class("sticker-tab");
                let (weak, target) = (self.me.clone(), tab.clone());
                button.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.turn_to(&target);
                    }
                });
                self.strip.append(&button);
                self.tabs.borrow_mut().push((tab.clone(), face.clone(), button));
            }
            if had_focus && let Some((_, _, button)) = self.tabs.borrow().first() {
                button.grab_focus();
            }
        }
        for ((_, _, button), (_, _, name)) in self.tabs.borrow().iter().zip(&wanted) {
            button.set_tooltip_text(Some(name));
            button.update_property(&[gtk::accessible::Property::Label(name)]);
        }
    }

    fn turn_to(&self, tab: &Tab) {
        // The rest of what is written is no longer looked for.
        let was_searching = !self.state.borrow().query.is_empty() && *tab != Tab::Emoji;
        let was_emoji = self.state.borrow().emoji == Some(true);
        {
            let mut state = self.state.borrow_mut();
            state.emoji = Some(*tab == Tab::Emoji);
            if was_searching {
                state.query.clear();
            }
        }
        if was_searching {
            self.search.set_text("");
        }
        match tab {
            Tab::Emoji => self.refresh(false),
            Tab::Only(filter) => {
                {
                    let mut state = self.state.borrow_mut();
                    // Again, it is taken off.
                    state.filter = Some(*filter).filter(|filter| was_emoji || state.filter != Some(*filter));
                }
                self.refresh(true);
            }
            Tab::Section(key) => {
                // One with nothing among those shown is gone to all the same.
                let is_hidden = !was_searching && !self.view.has(key) && self.state.borrow_mut().filter.take().is_some();
                if was_searching || was_emoji || is_hidden {
                    self.refresh(was_searching || is_hidden);
                }
                self.view.go_to(key);
            }
        }
    }

    /// Underlines what is in sight, in the strip.
    fn mark_tab(&self) {
        let (is_emoji, filter) = {
            let state = self.state.borrow();
            (state.emoji == Some(true), state.filter.filter(|_| state.query.is_empty()))
        };
        let current = self.view.current();
        let mut seen = None;
        for (tab, _, button) in self.tabs.borrow().iter() {
            let is_on = match tab {
                Tab::Emoji => is_emoji,
                Tab::Section(key) => !is_emoji && current.as_ref() == Some(key),
                Tab::Only(only) => !is_emoji && filter == Some(*only),
            };
            let class = if matches!(tab, Tab::Only(_)) { "chosen" } else { "on" };
            if is_on { button.add_css_class(class) } else { button.remove_css_class(class) }
            button.update_state(&[gtk::accessible::State::Selected(Some(is_on))]);
            if is_on && class == "on" {
                seen = Some(button.clone());
            }
        }
        let bounds = seen.and_then(|button| button.compute_bounds(&self.strip));
        if let Some(bounds) = bounds.filter(|bounds| bounds.width() > 0.0) {
            let (left, right) = (bounds.x() as f64, (bounds.x() + bounds.width()) as f64);
            self.strip_scroll.hadjustment().clamp_page(left, right);
        }
    }

    /// The sticker seen large, with what can be done with it.
    fn preview(&self, sticker: &Rc<Sticker>) {
        let (on_pick, id) = (self.on_pick.clone(), sticker.id.clone());
        let accounts = self.state.borrow().accounts.clone();
        let about = sticker_preview::About {
            client: &self.client,
            toast: &self.toast,
            accounts: &accounts,
            small: self.view.thumb(&sticker.id),
            official: false,
            send: Some(Box::new(move || on_pick(id.clone()))),
        };
        sticker_preview::open(&self.root, sticker, about);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_offers_what_the_grouping_shows() {
        let icon = || Icon::Name("folder-symbolic");
        let one = |key: Key| (key, icon(), String::new());
        let sections = [one(Key::Recent), one(Key::Favorites), one(Key::Pack("a".into())), one(Key::Loose)];
        let tabs = |grouping, sections: &[_], favorites| {
            strip(grouping, sections, &[1], favorites).into_iter().map(|(tab, ..)| tab).collect::<Vec<_>>()
        };
        let to = |key: Key| Tab::Section(key);
        let mood = Tab::Only(Filter::Mood(1));
        let by_pack = [Tab::Emoji, to(Key::Recent), to(Key::Favorites), mood.clone(), to(Key::Pack("a".into())), to(Key::Loose)];
        assert_eq!(tabs(StickerGrouping::Pack, &sections, true), by_pack);
        // Folders are all there is to go to.
        let folders = [one(Key::Favorites), one(Key::Folder("mine".into()))];
        assert_eq!(tabs(StickerGrouping::Folder, &folders, true), [Tab::Emoji, to(Key::Favorites), to(Key::Folder("mine".into()))]);
        // All together the favourites have no section: only they are shown.
        let all = [one(Key::Recent), one(Key::Everything)];
        assert_eq!(tabs(StickerGrouping::All, &all, true), [Tab::Emoji, to(Key::Recent), Tab::Only(Filter::Favorites), mood.clone()]);
        assert_eq!(tabs(StickerGrouping::All, &all, false), [Tab::Emoji, to(Key::Recent), mood]);
    }
}
