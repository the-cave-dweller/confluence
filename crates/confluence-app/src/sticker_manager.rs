//! The sticker manager: the whole library, by network and by pack or folder,
//! with the means to add stickers to a network, take them out of one, delete
//! them, and to keep every network holding the same stickers.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::{Request, feature};
use confluence_core::model::{Account, Protocol, Sticker, StickerGrouping, StickerSyncStatus};
use gtk::{gdk, gio, glib};

use crate::client::Client;
use crate::empty_state::Empty;
use crate::i18n::{tr, trf, trn};
use crate::sticker_library::{self, Loader};
use crate::sticker_panel::GROUPINGS;
use crate::sticker_preview;
use crate::sticker_shelf::{Source, View, reachable};
use crate::sticker_sync::SyncRow;
use crate::sticker_view::{Manner, StickerView};
use crate::toasts::{self, Toast};
use crate::{ask, fit, motion, network, sheet, sticker_files};

/// Side of a sticker in the grid.
const CELL: i32 = 96;

struct State {
    accounts: Vec<Account>,
    source: Source,
    grouping: StickerGrouping,
    official: bool,
    /// Those that are selected, while some can be.
    selected: Option<HashSet<String>>,
}

pub struct StickerManager {
    dialog: adw::Dialog,
    sync: Rc<SyncRow>,
    sources: gtk::Box,
    select: gtk::ToggleButton,
    /// How the stickers are grouped, where that can be chosen.
    ways: gtk::Box,
    view: Rc<StickerView>,
    bar: gtk::Revealer,
    bar_line: gtk::Box,
    count: gtk::Label,
    export: gio::SimpleAction,
    whatsapp_pack: gio::SimpleAction,
    /// Packs that WhatsApp was not asked about yet.
    waits: adw::Banner,
    select_all: gio::SimpleAction,
    client: Client,
    toast: Toast,
    loader: Rc<Loader>,
    state: RefCell<State>,
    /// Set while the program itself moves the controls.
    filling: Cell<bool>,
    me: Weak<StickerManager>,
}

/// The requests that add the selected stickers to a network: one for each
/// that is not there yet. A sticker the network already holds is the
/// user's own there, and asking for it again would make it a copy of the
/// sync, one of those that "Remove the copies" takes off the network.
fn additions(all: &[Rc<Sticker>], selected: &HashSet<String>, network: Protocol) -> Vec<Request> {
    all.iter()
        .filter(|s| selected.contains(&s.id) && !s.networks.contains(&network))
        .map(|s| Request::FileSticker { sticker: s.id.clone(), network, favorite: false })
        .collect()
}

// WhatsApp's Android provider measures names in UTF-16 code units.
fn valid_pack_name(name: &str) -> bool {
    (1..=128).contains(&name.trim().encode_utf16().count())
}

fn pack_title<'a>(all: &'a [Rc<Sticker>], ids: &[String]) -> Result<&'a str, &'static str> {
    let wanted: HashSet<_> = ids.iter().collect();
    if !(3..=30).contains(&wanted.len()) || wanted.len() != ids.len() {
        return Err(tr("Select 3 to 30 different stickers for one WhatsApp pack."));
    }
    let stickers: Vec<_> = all.iter().filter(|s| wanted.contains(&s.id)).collect();
    let missing = stickers.iter().any(|s| {
        let path = Path::new(&s.path);
        !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("webp")) || !path.is_file()
    });
    if stickers.len() != ids.len() || missing {
        return Err(tr("Some stickers are unavailable. Wait for the WebP files to download or select other stickers."));
    }
    let first = stickers[0];
    if stickers.iter().any(|s| s.animated != first.animated) {
        return Err(tr("Select only static stickers or only animated stickers for each WhatsApp pack."));
    }
    let shared = first.pack.as_deref().filter(|s| !s.trim().is_empty() && stickers.iter().all(|other| other.pack == first.pack));
    Ok(shared.unwrap_or("Confluence"))
}

/// Something to do with the selection: its icon and its name under it.
fn act(icon: &str, name: &str) -> gtk::Button {
    let label = gtk::Label::new(Some(name));
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.add_css_class("caption");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.append(&gtk::Image::from_icon_name(icon));
    content.append(&label);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.set_hexpand(true);
    button.add_css_class("flat");
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}

impl StickerManager {
    /// `behind` shows a text in the window, for what ends after the dialog was
    /// closed.
    pub fn new(client: Client, accounts: &[Account], grouping: StickerGrouping, official: bool, behind: Toast) -> Rc<StickerManager> {
        let sync_list = gtk::ListBox::new();
        sync_list.set_selection_mode(gtk::SelectionMode::None);
        sync_list.add_css_class("boxed-list");

        // What is shown.
        let sources = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        // There may be more networks than fit on a phone.
        let source_scroll = gtk::ScrolledWindow::new();
        source_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        source_scroll.set_hexpand(true);
        source_scroll.set_child(Some(&sources));
        let select = gtk::ToggleButton::with_label(tr("Select"));
        let filters = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        filters.append(&source_scroll);
        filters.append(&select);
        let ways = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        for class in ["linked", "ways"] {
            ways.add_css_class(class);
        }

        let empty = Empty::new(
            "confluence-sticker-symbolic",
            tr("No stickers here"),
            Some(tr("Save the ones you receive, or import pictures and packs from the sticker panel.")),
        );
        let empty = empty.scrolling();

        // What can be done with the selection.
        let count = gtk::Label::new(None);
        count.set_hexpand(true);
        count.set_margin_start(12);
        let add_to = act("emblem-synchronizing-symbolic", tr("Sync to…"));
        add_to.set_tooltip_text(Some(tr("Sync selected stickers to a network")));
        let take_out = act("list-remove-symbolic", tr("Take out of…"));
        let delete = act("user-trash-symbolic", tr("Delete"));
        delete.set_tooltip_text(Some(tr("Delete from the library")));
        delete.add_css_class("error");
        let acts = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        acts.set_homogeneous(true);
        for button in [&add_to, &take_out, &delete] {
            acts.append(button);
        }
        let bar_line = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar_line.add_css_class("toolbar");
        bar_line.append(&count);
        bar_line.append(&acts);
        let bar = gtk::Revealer::new();
        bar.set_child(Some(&bar_line));
        bar.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        bar.set_transition_duration(motion::NORMAL);

        let import = gio::SimpleAction::new("import", None);
        let import_folder = gio::SimpleAction::new("import-folder", None);
        let export = gio::SimpleAction::new("export", None);
        let whatsapp_pack = gio::SimpleAction::new("whatsapp-pack", None);
        let select_all = gio::SimpleAction::new("select-all", None);
        let adding = gio::Menu::new();
        adding.append(Some(tr("Import pictures or packs…")), Some("stickers.import"));
        adding.append(Some(tr("Import a folder…")), Some("stickers.import-folder"));
        let menu = gio::Menu::new();
        menu.append(Some(tr("Export to a file…")), Some("stickers.export"));
        let pack = gio::MenuItem::new(Some(tr("Add pack to WhatsApp…")), Some("stickers.whatsapp-pack"));
        pack.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
        menu.append_item(&pack);
        menu.append(Some(tr("Select all shown")), Some("stickers.select-all"));
        let copies = gio::MenuItem::new(Some(tr("Remove the copies")), Some("stickers.remove-copies"));
        copies.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
        menu.append_item(&copies);
        let menu_button = |icon: &str, tip: &str, menu: &gio::Menu| {
            let button = gtk::MenuButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(tip));
            button.set_menu_model(Some(menu));
            button
        };
        let header = adw::HeaderBar::new();
        header.pack_start(&menu_button("list-add-symbolic", tr("Add stickers"), &adding));
        header.pack_end(&menu_button("view-more-symbolic", tr("Menu"), &menu));

        let dialog = adw::Dialog::new();
        dialog.set_title(tr("Sticker manager"));
        dialog.set_content_width(560);
        dialog.set_content_height(640);
        let overlay = adw::ToastOverlay::new();
        dialog.set_child(Some(&overlay));
        let toast = toasts::over(&overlay, toasts::USUAL, behind);
        let sync = SyncRow::new(client.clone(), accounts, toast.clone());
        sync_list.append(&sync.row);

        let waits = adw::Banner::new("");
        waits.set_button_label(Some(tr("Add in WhatsApp…")));

        let this = Rc::new_cyclic(|me: &Weak<StickerManager>| {
            let with = |f: fn(&StickerManager, &Rc<Sticker>)| {
                let weak = me.clone();
                Box::new(move |sticker: &Rc<Sticker>| {
                    if let Some(this) = weak.upgrade() {
                        f(&this, sticker);
                    }
                })
            };
            let weak = me.clone();
            let manner = Manner {
                sides: (CELL, CELL),
                all_networks: true,
                tapped: with(StickerManager::tapped),
                held: with(|this, sticker| this.turn(&sticker.id)),
                moved: Box::new(|_| {}),
                select: Some(Box::new(move |stickers| {
                    if let Some(this) = weak.upgrade() {
                        let mut selected = this.state.borrow().selected.clone().unwrap_or_default();
                        selected.extend(stickers);
                        this.select(Some(selected));
                    }
                })),
            };
            let undoable = toasts::undoable(&overlay, toasts::USUAL);
            let view = StickerView::new(client.clone(), toast.clone(), undoable, &empty, manner);
            let weak = me.clone();
            let loader = Loader::new(client.clone(), toast.clone(), move || {
                if let Some(this) = weak.upgrade() {
                    this.loaded();
                }
            });
            StickerManager {
                dialog,
                sync,
                sources,
                select,
                ways,
                view,
                bar,
                bar_line,
                count,
                export,
                whatsapp_pack,
                waits,
                select_all,
                client,
                toast,
                loader,
                state: RefCell::new(State { accounts: accounts.to_vec(), source: Source::All, grouping, official, selected: None }),
                filling: Cell::new(false),
                me: me.clone(),
            }
        });

        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        body.add_css_class("sticker-manager");
        for part in [sync_list.upcast_ref::<gtk::Widget>(), this.sync.progress.upcast_ref(), filters.upcast_ref(), this.ways.upcast_ref()] {
            body.append(part);
        }
        this.view.root.set_vexpand(true);
        body.append(&this.view.root);
        let page = adw::ToolbarView::new();
        page.add_top_bar(&header);
        page.add_top_bar(&this.waits);
        let weak = this.me.clone();
        this.waits.connect_button_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                crate::official::approve(&this.dialog, "");
            }
        });
        page.set_content(Some(&body));
        page.add_bottom_bar(&this.bar);
        overlay.set_child(Some(&page));

        let actions = gio::SimpleActionGroup::new();
        for action in [&import, &import_folder, &this.export, &this.whatsapp_pack, &this.select_all, &this.sync.undo] {
            actions.add_action(action);
        }
        this.dialog.insert_action_group("stickers", Some(&actions));
        let run = |action: &gio::SimpleAction, f: fn(&StickerManager)| {
            let weak = this.me.clone();
            action.connect_activate(move |_, _| {
                if let Some(this) = weak.upgrade() {
                    f(&this);
                }
            });
        };
        run(&import, |this| sticker_files::import_files(&this.dialog, &this.client, &this.toast));
        run(&import_folder, |this| sticker_files::import_folder(&this.dialog, &this.client, &this.toast));
        run(&this.export, StickerManager::export);
        run(&this.whatsapp_pack, StickerManager::add_whatsapp_pack);
        run(&this.select_all, StickerManager::select_all);

        let mut first: Option<gtk::ToggleButton> = None;
        for (grouping, _, name) in GROUPINGS {
            let label = gtk::Label::new(Some(tr(name)));
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let button = gtk::ToggleButton::new();
            button.set_child(Some(&label));
            button.set_hexpand(true);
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
        this.select.connect_toggled(move |select| {
            if let Some(this) = weak.upgrade().filter(|this| !this.filling.get()) {
                this.select(select.is_active().then(HashSet::new));
            }
        });
        // One step back is out of the selection, and only then out of here.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = this.me.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(this) = weak.upgrade().filter(|_| key == gdk::Key::Escape) else { return glib::Propagation::Proceed };
            if this.state.borrow().selected.is_none() {
                return glib::Propagation::Proceed;
            }
            this.select(None);
            glib::Propagation::Stop
        });
        this.dialog.add_controller(keys);
        let weak = this.me.clone();
        add_to.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.choose_network(button, true);
            }
        });
        let weak = this.me.clone();
        take_out.connect_clicked(move |button| {
            if let Some(this) = weak.upgrade() {
                this.choose_network(button, false);
            }
        });
        let weak = this.me.clone();
        delete.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.confirm_delete();
            }
        });

        this.refit();
        this.rebuild(true);
        this.loader.reload();
        this
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.dialog.connect_closed(move |_| f());
    }

    pub fn present(&self, parent: &impl IsA<gtk::Widget>) {
        self.dialog.present(Some(parent));
    }

    /// The daemon reported a change in the library.
    pub fn changed(&self) {
        self.loader.reload();
    }

    pub fn set_official(&self, official: bool) {
        self.state.borrow_mut().official = official;
        self.whatsapp_pack.set_enabled(official && self.export.is_enabled());
    }

    pub fn set_accounts(&self, accounts: &[Account]) {
        self.state.borrow_mut().accounts = accounts.to_vec();
        self.sync.set_accounts(accounts);
        self.rebuild(false);
    }

    /// The grouping that is kept, which may have been chosen somewhere else.
    pub fn set_grouping(&self, grouping: StickerGrouping) {
        if std::mem::replace(&mut self.state.borrow_mut().grouping, grouping) == grouping {
            return;
        }
        self.rebuild(true);
    }

    /// The daemon reported the state of the sticker sync.
    pub fn status(&self, status: StickerSyncStatus) {
        self.sync.show(status);
    }

    /// The window became a phone's, or no longer is one.
    pub fn refit(&self) {
        // On a phone the number has a line of its own.
        let wide = fit::is_wide();
        self.bar_line.set_orientation(if wide { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical });
        self.count.set_xalign(if wide { 0.0 } else { 0.5 });
        self.view.refit();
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

    /// There is another library.
    fn loaded(&self) {
        self.rebuild(false);
        self.sync.ask();
    }

    /// Shows what the library has now. `anew` when something else is looked at,
    /// from its beginning.
    fn rebuild(&self, anew: bool) {
        let library = self.loader.library();
        let (accounts, source, grouping) = {
            let mut state = self.state.borrow_mut();
            if !library.sources(&state.accounts).contains(&state.source) {
                state.source = Source::All;
            }
            (state.accounts.clone(), state.source.clone(), state.grouping)
        };
        let sources = library.sources(&accounts);
        while let Some(child) = self.sources.first_child() {
            self.sources.remove(&child);
        }
        let mut group: Option<gtk::ToggleButton> = None;
        // With a single source there is nothing to tell apart.
        for item in sources.iter().filter(|_| sources.len() > 1) {
            let (icon, name) = item.face(&accounts);
            let button = gtk::ToggleButton::new();
            button.set_icon_name(icon);
            button.set_tooltip_text(Some(name));
            button.add_css_class("flat");
            button.set_group(group.as_ref());
            button.set_active(*item == source);
            let (weak, target) = (self.me.clone(), item.clone());
            button.connect_toggled(move |button| {
                if let Some(this) = weak.upgrade().filter(|_| button.is_active()) {
                    this.state.borrow_mut().source = target.clone();
                    this.show(true);
                }
            });
            self.sources.append(&button);
            group.get_or_insert(button);
        }
        self.ways.set_visible(self.client.has(feature::PACKS) && self.client.has(feature::SETTINGS));
        let mut next = self.ways.first_child();
        for (one, ..) in GROUPINGS {
            let Some(button) = next.and_downcast::<gtk::ToggleButton>() else { break };
            button.set_active(one == grouping);
            next = button.next_sibling();
        }
        self.show(anew);
    }

    fn show(&self, anew: bool) {
        let library = self.loader.library();
        let (accounts, source, grouping) = {
            let state = self.state.borrow();
            (state.accounts.clone(), state.source.clone(), state.grouping)
        };
        let view = View { source: &source, grouping, filter: None, query: "", accounts: &accounts, managing: true };
        self.view.show(&library, &view, library.sources(&accounts).len() > 1, anew);
        // A selection follows a change of grouping, but never includes
        // stickers hidden by another network filter or removed meanwhile.
        let visible: HashSet<_> = self.view.stickers().into_iter().collect();
        let is_empty = visible.is_empty();
        let selected = self.state.borrow().selected.clone();
        if let Some(mut selected) = selected {
            selected.retain(|id| visible.contains(id));
            self.select((!is_empty).then_some(selected));
        }
        let waiting = if self.state.borrow().official { library.waiting() } else { 0 };
        if waiting > 0 {
            self.waits.set_title(&trn("{} pack waits for your approval in WhatsApp", "{} packs wait for your approval in WhatsApp", waiting));
        }
        self.waits.set_revealed(waiting > 0);
        self.export.set_enabled(!is_empty);
        self.whatsapp_pack.set_enabled(!is_empty && self.state.borrow().official);
        self.select_all.set_enabled(!is_empty);
        self.select.set_visible(!is_empty);
    }

    // The selection.

    fn tapped(&self, sticker: &Rc<Sticker>) {
        if self.state.borrow().selected.is_some() {
            return self.turn(&sticker.id);
        }
        let accounts = self.state.borrow().accounts.clone();
        let about = sticker_preview::About {
            client: &self.client,
            toast: &self.toast,
            accounts: &accounts,
            small: self.view.thumb(&sticker.id),
            official: self.state.borrow().official,
            send: None,
        };
        sticker_preview::open(&self.dialog, sticker, about);
    }

    /// Selects a sticker, or no longer.
    fn turn(&self, id: &str) {
        let mut selected = self.state.borrow().selected.clone().unwrap_or_default();
        if !selected.remove(id) {
            selected.insert(id.to_string());
        }
        self.select(Some(selected));
    }

    /// Has these selected, or no selection at all.
    fn select(&self, selected: Option<HashSet<String>>) {
        let count = selected.as_ref().map_or(0, HashSet::len);
        self.filling.set(true);
        self.select.set_active(selected.is_some());
        self.filling.set(false);
        self.bar.set_reveal_child(count > 0);
        if count > 0 {
            self.count.set_text(&trf("{} selected", &count.to_string()));
        }
        self.view.select(selected.clone());
        self.state.borrow_mut().selected = selected;
    }

    /// Selects all there is on show, or nothing when it already is.
    fn select_all(&self) {
        let shown = self.view.stickers();
        let mut selected = self.state.borrow().selected.clone().unwrap_or_default();
        if shown.iter().all(|id| selected.contains(id)) {
            return self.select(None);
        }
        selected.extend(shown);
        self.select(Some(selected));
    }

    fn selected(&self) -> Vec<String> {
        self.state.borrow().selected.iter().flatten().cloned().collect()
    }

    /// Writes the selection, or everything shown when nothing is selected,
    /// to a pack file the user names.
    fn export(&self) {
        let selected = self.selected();
        let ids = if selected.is_empty() { self.view.stickers() } else { selected };
        let name = match self.state.borrow().source {
            Source::Network(protocol) => format!("stickers-{}.zip", protocol.as_str()),
            Source::Own => "stickers-own.zip".to_string(),
            Source::All => "stickers.zip".to_string(),
        };
        sticker_files::export(&self.dialog, &self.client, &self.toast, ids, &name);
    }

    /// Preserve the order in the grid, including when selection came from a set.
    fn add_whatsapp_pack(&self) {
        let mut ids = self.view.stickers();
        if let Some(picked) = self.state.borrow().selected.as_ref().filter(|s| !s.is_empty()) {
            ids.retain(|id| picked.contains(id));
        }
        let library = self.loader.library();
        let name = match pack_title(library.stickers(), &ids) {
            Ok(name) => name,
            Err(message) => return (self.toast)(message.to_string()),
        };
        let weak = self.me.clone();
        crate::sticker_view::ask_name_checked(
            &self.dialog,
            &trf("Add {} stickers to WhatsApp", &ids.len().to_string()),
            tr("Pack name (1–128 characters)"),
            name,
            tr("Continue"),
            valid_pack_name,
            move |name| {
                if let Some(this) = weak.upgrade() {
                    if this.state.borrow().official {
                        crate::official::add_pack(&this.dialog, &name, ids.clone());
                    } else {
                        (this.toast)(tr("Choose the matching WhatsApp connection in Settings").to_string());
                    }
                }
            },
        );
    }

    /// Asks which network the selection goes to, or is taken out of.
    fn choose_network(&self, button: &gtk::Button, add: bool) {
        let accounts = self.state.borrow().accounts.clone();
        // Only a linked network can take a sticker in.
        let mut networks = if add { network::for_stickers(&accounts) } else { self.loader.library().networks(&accounts) };
        networks.retain(|n| *n != Protocol::Whatsapp || network::for_stickers(&accounts).contains(n));
        if networks.is_empty() {
            return (self.toast)(tr("No linked network is available for this action").to_string());
        }
        let choices: Vec<_> = networks.iter().map(|&n| (network::icon(n), network::name_for(n, &accounts).to_string(), false)).collect();
        let weak = self.me.clone();
        sheet::choose(button, &choices, move |at| {
            let Some(this) = weak.upgrade() else { return };
            let network = networks[at];
            if !add {
                let requests = this.selected().into_iter().map(|sticker| Request::UnfileSticker { sticker, network }).collect();
                return this.apply(requests);
            }
            if !reachable(&this.state.borrow().accounts, network) {
                // The selection stays, to try again once it is.
                return (this.toast)(trf("{} is not connected: the stickers were not added", network::name_for(network, &accounts)));
            }
            let selected = this.selected().into_iter().collect();
            let requests = additions(this.loader.library().stickers(), &selected, network);
            if requests.is_empty() {
                return (this.toast)(tr("These stickers are already on this network").to_string());
            }
            this.apply(requests);
        });
    }

    fn confirm_delete(&self) {
        let ids = self.selected();
        if ids.is_empty() {
            return;
        }
        let body = trn(
            "{} sticker will be deleted from the library and from the networks where it can be removed.",
            "{} stickers will be deleted from the library and from the networks where they can be removed.",
            ids.len(),
        );
        let alert = adw::AlertDialog::new(Some(tr("Delete the stickers?")), Some(&body));
        alert.add_response("cancel", tr("Cancel"));
        alert.add_response("delete", tr("Delete"));
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(Some("delete"), move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.apply(ids.iter().map(|id| Request::RemoveSticker { sticker: id.clone() }).collect());
            }
        });
        ask::present(&alert, &self.dialog);
    }

    /// Sends one request per selected sticker, and then nothing is selected.
    fn apply(&self, requests: Vec<Request>) {
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            let mut failed = 0;
            for request in requests {
                if let Err(e) = client.request(request).await {
                    log::warn!("[ui] managing stickers: {e:#}");
                    failed += 1;
                }
            }
            if failed > 0 {
                toast(trn("{} sticker could not be changed", "{} stickers could not be changed", failed));
            }
            if let Some(this) = weak.upgrade() {
                this.select(None);
                this.loader.reload();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: &str, networks: &[Protocol]) -> Rc<Sticker> {
        let networks: Vec<&str> = networks.iter().map(|n| n.as_str()).collect();
        serde_json::from_value(serde_json::json!({ "id": id, "path": format!("/stickers/{id}.webp"), "networks": networks }))
            .map(Rc::new)
            .unwrap()
    }

    #[test]
    fn whatsapp_pack_name_fits_an_android_string() {
        assert!(!valid_pack_name("   "));
        assert!(valid_pack_name("  A "));
        assert!(valid_pack_name(&"a".repeat(128)));
        assert!(valid_pack_name(&"🌍".repeat(64)));
        assert!(!valid_pack_name(&"🌍".repeat(65)));
    }

    #[test]
    fn whatsapp_pack_requires_distinct_available_stickers_of_one_kind() {
        let path = Path::new("/var/tmp").join(format!("confluence-pack-{}.webp", std::process::id()));
        let ids = ["1", "2", "3"].map(String::from);
        let mut all = ids.each_ref().map(|id| {
            let mut item = sticker(id, &[]);
            let s = Rc::get_mut(&mut item).unwrap();
            s.path = path.to_string_lossy().into_owned();
            s.pack = Some("Faces".into());
            item
        });
        // Only file availability is checked by the UI. Conversion checks the actual bytes.
        std::fs::File::create_new(&path).unwrap();
        let name = pack_title(&all, &ids).map(str::to_owned);
        let too_few = pack_title(&all, &ids[..2]).is_err();
        let duplicate = pack_title(&all, &["1".into(), "1".into(), "2".into()]).is_err();
        Rc::get_mut(&mut all[1]).unwrap().pack = Some("Other".into());
        let combined = pack_title(&all, &ids).map(str::to_owned);
        Rc::get_mut(&mut all[2]).unwrap().animated = true;
        let mixed = pack_title(&all, &ids).is_err();
        std::fs::remove_file(&path).unwrap();
        Rc::get_mut(&mut all[2]).unwrap().animated = false;
        assert!(pack_title(&all, &ids).is_err());
        assert_eq!(name.as_deref(), Ok("Faces"));
        assert_eq!(combined.as_deref(), Ok("Confluence"));
        assert!(too_few && duplicate && mixed);
    }

    #[test]
    fn a_sticker_already_in_the_network_is_not_added_again() {
        let all = [
            sticker("native", &[Protocol::Telegram]),
            sticker("elsewhere", &[Protocol::Whatsapp]),
            sticker("imported", &[]),
            sticker("unselected", &[]),
        ];
        let selected: HashSet<String> = ["native", "elsewhere", "imported", "gone"].into_iter().map(String::from).collect();
        let asked: Vec<String> = additions(&all, &selected, Protocol::Telegram)
            .into_iter()
            .map(|request| match request {
                Request::FileSticker { sticker, network: Protocol::Telegram, favorite: false } => sticker,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        // The one Telegram already holds stays the user's own there.
        assert_eq!(asked, ["elsewhere", "imported"]);
    }
}
