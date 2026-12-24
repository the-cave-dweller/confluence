//! The sticker manager: the whole library, by network and pack, with the
//! means to add stickers to a network, take them out of one, delete them,
//! and to keep every network holding the same stickers.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, AccountState, Protocol, Sticker, StickerSyncStatus};

use crate::client::Client;
use crate::i18n::{tr, trf, trn};
use crate::toasts::{self, Toast};
use crate::{network, pictures};

/// Side of a sticker in the grid, in pixels.
const CELL: i32 = 68;
const THUMB: u32 = 136;

#[derive(Clone, PartialEq)]
enum Source {
    All,
    Network(Protocol),
    /// Imported by the user; no network holds them.
    Own,
}

#[derive(Default)]
struct State {
    all: Vec<Sticker>,
    accounts: Vec<Account>,
    source: Option<Source>,
    pack: Option<String>,
    /// Pack names in the order the drop-down lists them.
    packs: Vec<String>,
    selected: HashSet<String>,
    thumbs: HashMap<String, gdk::Texture>,
    status: StickerSyncStatus,
}

pub struct StickerManager {
    dialog: adw::Dialog,
    sync_row: adw::SwitchRow,
    undo: gtk::Button,
    sources: gtk::Box,
    packs: gtk::DropDown,
    grid: gtk::FlowBox,
    pages: gtk::Stack,
    bar: gtk::ActionBar,
    count: gtk::Label,
    add_box: gtk::Box,
    remove_box: gtk::Box,
    client: Client,
    toast: Toast,
    state: RefCell<State>,
    /// Set while the program itself moves the controls.
    filling: Cell<bool>,
    reloading: Cell<bool>,
    stale: Cell<bool>,
    /// The sync was switched off here while it was copying: what it still
    /// does is finish that copy.
    stopping: Cell<bool>,
    me: Weak<StickerManager>,
}

/// Whether the sync is taking its copies back rather than making them. It
/// works with the switch off in two cases: while it removes the copies,
/// and while it ends the copy it was making when the switch was turned
/// off, which `stopped_here` tells apart when that was done in this window.
fn removing(status: &StickerSyncStatus, stopped_here: bool) -> bool {
    status.running && !status.enabled && !stopped_here
}

/// Whether a network has an account that can take a sticker in right now.
/// The daemon answers that it will copy and copies afterwards, without a
/// word when that fails: a copy that cannot even start is told here.
fn reachable(accounts: &[Account], network: Protocol) -> bool {
    accounts.iter().any(|a| a.protocol == network && a.state == AccountState::Online)
}

/// The requests that add the selected stickers to a network: one for each
/// that is not there yet. A sticker the network already holds is the
/// user's own there, and asking for it again would make it a copy of the
/// sync, one of those that "Remove the copies" takes off the network.
fn additions(all: &[Sticker], selected: &HashSet<String>, network: Protocol) -> Vec<Request> {
    all.iter()
        .filter(|s| selected.contains(&s.id) && !s.networks.contains(&network))
        .map(|s| Request::FileSticker { sticker: s.id.clone(), network, favorite: false })
        .collect()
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

fn menu_button(label: &str, content: &gtk::Box) -> gtk::MenuButton {
    let popover = gtk::Popover::new();
    popover.set_child(Some(content));
    let button = gtk::MenuButton::new();
    button.set_label(label);
    button.set_popover(Some(&popover));
    button.set_direction(gtk::ArrowType::Up);
    button
}

impl StickerManager {
    /// `behind` shows a text in the window, for what ends after the dialog was
    /// closed.
    pub fn new(client: Client, accounts: &[Account], behind: Toast) -> Rc<StickerManager> {
        // Keeping the networks alike.
        let sync_row = adw::SwitchRow::new();
        sync_row.set_title(tr("Keep all networks alike"));
        let undo = gtk::Button::with_label(tr("Remove the copies"));
        undo.set_valign(gtk::Align::Center);
        undo.add_css_class("flat");
        sync_row.add_suffix(&undo);
        let sync_list = gtk::ListBox::new();
        sync_list.set_selection_mode(gtk::SelectionMode::None);
        sync_list.add_css_class("boxed-list");
        sync_list.append(&sync_row);

        // What is shown.
        let sources = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        sources.set_hexpand(true);
        let packs = gtk::DropDown::from_strings(&[tr("All packs")]);
        let select_all = gtk::Button::from_icon_name("edit-select-all-symbolic");
        select_all.set_tooltip_text(Some(tr("Select all shown")));
        select_all.add_css_class("flat");
        let filters = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        filters.append(&sources);
        filters.append(&packs);
        filters.append(&select_all);

        let grid = gtk::FlowBox::new();
        grid.set_selection_mode(gtk::SelectionMode::None);
        grid.set_homogeneous(true);
        grid.set_min_children_per_line(3);
        grid.set_max_children_per_line(16);
        grid.set_valign(gtk::Align::Start);
        let grid_scroll = gtk::ScrolledWindow::new();
        grid_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        grid_scroll.set_vexpand(true);
        grid_scroll.set_child(Some(&grid));
        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("confluence-sticker-symbolic"));
        empty.set_title(tr("No stickers here"));
        empty.set_description(Some(tr("Save the ones you receive, or import pictures and packs from the sticker panel.")));
        empty.add_css_class("compact");
        let pages = gtk::Stack::new();
        pages.add_named(&grid_scroll, Some("grid"));
        pages.add_named(&empty, Some("empty"));
        pages.set_vexpand(true);

        // What can be done with the selection.
        let count = gtk::Label::new(None);
        count.add_css_class("caption");
        let add_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let remove_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let delete = gtk::Button::from_icon_name("user-trash-symbolic");
        delete.set_tooltip_text(Some(tr("Delete from the library")));
        delete.add_css_class("destructive-action");
        let bar = gtk::ActionBar::new();
        bar.pack_start(&count);
        bar.pack_end(&delete);
        bar.pack_end(&menu_button(tr("Take out of…"), &remove_box));
        bar.pack_end(&menu_button(tr("Add to…"), &add_box));
        bar.set_revealed(false);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        body.set_margin_top(10);
        body.set_margin_start(10);
        body.set_margin_end(10);
        body.append(&sync_list);
        body.append(&filters);
        body.append(&pages);

        let import = gtk::Button::from_icon_name("document-open-symbolic");
        import.set_tooltip_text(Some(tr("Import pictures or packs…")));
        let export = gtk::Button::from_icon_name("document-save-symbolic");
        export.set_tooltip_text(Some(tr("Export to a file…")));
        let header = adw::HeaderBar::new();
        header.pack_start(&import);
        header.pack_start(&export);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&body));
        view.add_bottom_bar(&bar);
        let dialog = adw::Dialog::new();
        dialog.set_title(tr("Sticker manager"));
        dialog.set_content_width(560);
        dialog.set_content_height(640);
        let overlay = adw::ToastOverlay::new();
        overlay.set_child(Some(&view));
        dialog.set_child(Some(&overlay));
        let toast = toasts::over(&overlay, toasts::USUAL, behind);

        let this = Rc::new_cyclic(|me| StickerManager {
            dialog,
            sync_row,
            undo,
            sources,
            packs,
            grid,
            pages,
            bar,
            count,
            add_box,
            remove_box,
            client,
            toast,
            state: RefCell::new(State { accounts: accounts.to_vec(), ..State::default() }),
            filling: Cell::new(false),
            reloading: Cell::new(false),
            stopping: Cell::new(false),
            stale: Cell::new(false),
            me: me.clone(),
        });

        let weak = this.me.clone();
        this.sync_row.connect_active_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.filling.get() {
                return;
            }
            if row.is_active() {
                this.confirm_sync();
            } else {
                this.set_sync(false);
            }
        });
        let weak = this.me.clone();
        this.undo.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.confirm_undo();
            }
        });
        let weak = this.me.clone();
        this.packs.connect_selected_notify(move |list| {
            let Some(this) = weak.upgrade() else { return };
            if this.filling.get() {
                return;
            }
            let chosen = (list.selected() as usize).checked_sub(1).and_then(|i| this.state.borrow().packs.get(i).cloned());
            this.state.borrow_mut().pack = chosen;
            this.fill();
        });
        let weak = this.me.clone();
        select_all.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let shown: Vec<String> = this.shown().into_iter().map(|s| s.id).collect();
            {
                let mut st = this.state.borrow_mut();
                // A second press with everything selected clears the selection.
                if shown.iter().all(|id| st.selected.contains(id)) {
                    st.selected.clear();
                } else {
                    st.selected.extend(shown);
                }
            }
            this.fill();
        });
        let weak = this.me.clone();
        delete.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.confirm_delete();
            }
        });

        let weak = this.me.clone();
        import.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.import();
            }
        });
        let weak = this.me.clone();
        export.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.export();
            }
        });

        this.reload();
        let (client, weak) = (this.client.clone(), this.me.clone());
        glib::spawn_future_local(async move {
            if let (Ok(Reply::StickerSync { status }), Some(this)) = (client.request(Request::StickerSyncStatus).await, weak.upgrade()) {
                this.status(status);
            }
        });
        this
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.dialog.connect_closed(move |_| f());
    }

    /// Writes the selection, or everything shown when nothing is selected,
    /// to a pack file the user names.
    fn export(&self) {
        let ids: Vec<String> = {
            let st = self.state.borrow();
            if st.selected.is_empty() { None } else { Some(st.selected.iter().cloned().collect()) }
        }
        .unwrap_or_else(|| self.shown().into_iter().map(|s| s.id).collect());
        if ids.is_empty() {
            (self.toast)(tr("No stickers here").to_string());
            return;
        }
        let name = match self.state.borrow().source.clone() {
            Some(Source::Network(protocol)) => format!("stickers-{}.zip", protocol.as_str()),
            Some(Source::Own) => "stickers-own.zip".to_string(),
            _ => "stickers.zip".to_string(),
        };
        let dialog = gtk::FileDialog::new();
        dialog.set_initial_name(Some(&name));
        let window = self.dialog.root().and_downcast::<gtk::Window>();
        let (client, toast) = (self.client.clone(), self.toast.clone());
        dialog.save(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let Some(path) = result.ok().and_then(|f| f.path()) else { return };
            let request = Request::ExportStickers { stickers: ids.clone(), path: path.to_string_lossy().into_owned() };
            let (client, toast) = (client.clone(), toast.clone());
            glib::spawn_future_local(async move {
                match client.request(request).await {
                    Ok(Reply::Imported { count }) => toast(trf("Stickers exported: {}", &count.to_string())),
                    Ok(_) => {}
                    Err(e) => {
                        log::warn!("[ui] exporting stickers: {e:#}");
                        toast(tr("Could not export the stickers").to_string());
                    }
                }
            });
        });
    }

    /// Imports pictures and pack files the user picks.
    fn import(&self) {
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
        let window = self.dialog.root().and_downcast::<gtk::Window>();
        let (client, toast) = (self.client.clone(), self.toast.clone());
        dialog.open_multiple(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let Ok(files) = result else { return };
            let paths: Vec<String> = (0..files.n_items())
                .filter_map(|i| files.item(i).and_downcast::<gio::File>())
                .filter_map(|f| f.path())
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            let (client, toast) = (client.clone(), toast.clone());
            glib::spawn_future_local(async move {
                let mut total = 0;
                for path in paths {
                    match client.request(Request::ImportStickers { path }).await {
                        Ok(Reply::Imported { count }) => total += count,
                        Ok(_) => {}
                        Err(e) => log::warn!("[ui] importing stickers: {e:#}"),
                    }
                }
                if total > 0 {
                    toast(trf("Stickers added: {}", &total.to_string()));
                } else {
                    toast(tr("No stickers found there").to_string());
                }
            });
        });
    }

    pub fn present(&self, parent: &impl IsA<gtk::Widget>) {
        self.dialog.present(Some(parent));
    }

    /// The daemon reported a change in the library.
    pub fn changed(&self) {
        self.reload();
    }

    pub fn set_accounts(&self, accounts: &[Account]) {
        self.state.borrow_mut().accounts = accounts.to_vec();
        self.rebuild();
    }

    /// The daemon reported the state of the sticker sync.
    pub fn status(&self, status: StickerSyncStatus) {
        let accounts = self.state.borrow().accounts.clone();
        let left: u32 = status.pending.iter().map(|p| p.count).sum();
        let removing = removing(&status, self.stopping.get());
        if !status.running {
            self.stopping.set(false);
        }
        let mut text = if removing {
            // The copies still in place are the ones left to remove.
            trf("Removing the copies… {} left", &status.copied.to_string())
        } else if status.running {
            trf("Copying… {} left", &left.to_string())
        } else if left == 0 {
            if status.enabled { tr("Up to date").to_string() } else { tr("Every network already has every sticker").to_string() }
        } else {
            let parts: Vec<String> = status
                .pending
                .iter()
                .filter(|p| p.count > 0)
                .map(|p| format!("{} {}", network::name_for(p.network, &accounts), p.count))
                .collect();
            trf("Missing: {}", &parts.join(", "))
        };
        if status.failed > 0 {
            text = format!("{text} · {}", trf("{} could not be copied", &status.failed.to_string()));
        }
        self.sync_row.set_subtitle(&text);
        self.undo.set_visible(status.copied > 0 && !status.running);
        self.filling.set(true);
        self.sync_row.set_active(status.enabled);
        self.filling.set(false);
        self.state.borrow_mut().status = status;
    }

    fn set_sync(&self, enabled: bool) {
        if !enabled && self.state.borrow().status.running {
            self.stopping.set(true);
        }
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            match client.request(Request::SetStickerSync { enabled }).await {
                Ok(Reply::StickerSync { status }) => {
                    if let Some(this) = weak.upgrade() {
                        this.status(status);
                    }
                }
                Ok(_) => {}
                Err(e) => toast(format!("{e:#}")),
            }
        });
    }

    /// Says what turning the sync on will copy and where, and asks.
    fn confirm_sync(&self) {
        let (status, accounts) = {
            let st = self.state.borrow();
            (st.status.clone(), st.accounts.clone())
        };
        let lines: Vec<String> = status
            .pending
            .iter()
            .filter(|p| p.count > 0)
            .map(|p| format!("{}: {}", network::name_for(p.network, &accounts), p.count))
            .collect();
        let mut body = if lines.is_empty() {
            tr("Nothing is missing right now.").to_string()
        } else {
            format!("{}\n{}", tr("Stickers that will be copied:"), lines.join("\n"))
        };
        body = format!(
            "{body}\n\n{}",
            tr("From then on new stickers are copied on their own, each only once. On networks without packs of your own the copies show among your favourites.")
        );
        let alert = adw::AlertDialog::new(Some(tr("Keep all networks alike?")), Some(&body));
        alert.add_response("cancel", tr("Cancel"));
        alert.add_response("sync", tr("Synchronise"));
        alert.set_response_appearance("sync", adw::ResponseAppearance::Suggested);
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(None, move |_, response| {
            let Some(this) = weak.upgrade() else { return };
            if response == "sync" {
                this.set_sync(true);
            } else {
                this.filling.set(true);
                this.sync_row.set_active(false);
                this.filling.set(false);
            }
        });
        alert.present(Some(&self.dialog));
    }

    fn confirm_undo(&self) {
        let copied = self.state.borrow().status.copied;
        let body = trn(
            "The copy made by the sync will be removed from the networks. The stickers stay in the library.",
            "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.",
            copied as usize,
        );
        let alert = adw::AlertDialog::new(Some(tr("Remove the copies?")), Some(&body));
        alert.add_response("cancel", tr("Cancel"));
        alert.add_response("undo", tr("Remove the copies"));
        alert.set_response_appearance("undo", adw::ResponseAppearance::Destructive);
        alert.set_close_response("cancel");
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        alert.connect_response(Some("undo"), move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.stopping.set(false);
            }
            let (client, weak, toast) = (client.clone(), weak.clone(), toast.clone());
            glib::spawn_future_local(async move {
                match client.request(Request::UndoStickerSync).await {
                    Ok(Reply::StickerSync { status }) => {
                        if let Some(this) = weak.upgrade() {
                            this.status(status);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => toast(format!("{e:#}")),
                }
            });
        });
        alert.present(Some(&self.dialog));
    }

    fn confirm_delete(&self) {
        let ids: Vec<String> = self.state.borrow().selected.iter().cloned().collect();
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
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(Some("delete"), move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.apply(ids.iter().map(|id| Request::RemoveSticker { sticker: id.clone() }).collect());
            }
        });
        alert.present(Some(&self.dialog));
    }

    /// Sends one request per selected sticker, then clears the selection.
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
                this.state.borrow_mut().selected.clear();
                this.reload();
            }
        });
    }

    fn reload(&self) {
        if self.reloading.replace(true) {
            self.stale.set(true);
            return;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(Request::ListStickers).await;
            let status = client.request(Request::StickerSyncStatus).await;
            let Some(this) = weak.upgrade() else { return };
            this.reloading.set(false);
            if this.stale.replace(false) {
                this.reload();
                return;
            }
            if let Ok(Reply::Stickers { stickers }) = reply {
                {
                    let mut st = this.state.borrow_mut();
                    st.thumbs.retain(|id, _| stickers.iter().any(|s| s.id == *id));
                    st.selected.retain(|id| stickers.iter().any(|s| s.id == *id));
                    st.all = stickers;
                }
                this.rebuild();
            }
            if let Ok(Reply::StickerSync { status }) = status {
                this.status(status);
            }
        });
    }

    /// Every network that is linked or has stickers.
    fn networks(&self) -> Vec<Protocol> {
        let st = self.state.borrow();
        let mut networks = network::linked(&st.accounts);
        for protocol in st.all.iter().flat_map(|s| s.networks.iter()) {
            if !networks.contains(protocol) {
                networks.push(*protocol);
            }
        }
        networks
    }

    fn in_source(&self) -> Vec<Sticker> {
        let st = self.state.borrow();
        let source = st.source.clone().unwrap_or(Source::All);
        st.all
            .iter()
            .filter(|s| match &source {
                Source::All => true,
                Source::Network(protocol) => s.networks.contains(protocol),
                Source::Own => s.networks.is_empty(),
            })
            .cloned()
            .collect()
    }

    fn shown(&self) -> Vec<Sticker> {
        let pack = self.state.borrow().pack.clone();
        self.in_source().into_iter().filter(|s| pack.is_none() || s.pack == pack).collect()
    }

    fn rebuild(&self) {
        let networks = self.networks();
        let accounts = self.state.borrow().accounts.clone();
        let mut list = vec![Source::All];
        list.extend(networks.iter().map(|n| Source::Network(*n)));
        if self.state.borrow().all.iter().any(|s| s.networks.is_empty()) {
            list.push(Source::Own);
        }
        let source = {
            let mut st = self.state.borrow_mut();
            if !st.source.as_ref().is_some_and(|s| list.contains(s)) {
                st.source = Some(Source::All);
            }
            st.source.clone().unwrap_or(Source::All)
        };
        while let Some(child) = self.sources.first_child() {
            self.sources.remove(&child);
        }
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
                        st.pack = None;
                    }
                    this.rebuild_packs();
                }
            });
            self.sources.append(&button);
            group.get_or_insert(button);
        }

        // The menus of the selection name the networks.
        for (holder, add) in [(&self.add_box, true), (&self.remove_box, false)] {
            while let Some(child) = holder.first_child() {
                holder.remove(&child);
            }
            // Only a linked network can take a sticker in.
            let offered = if add { network::linked(&accounts) } else { networks.clone() };
            for protocol in offered {
                let entry = flat_entry(network::icon(protocol), network::name_for(protocol, &accounts));
                let weak = self.me.clone();
                entry.connect_clicked(move |button| {
                    if let Some(popover) = button.ancestor(gtk::Popover::static_type()).and_downcast::<gtk::Popover>() {
                        popover.popdown();
                    }
                    let Some(this) = weak.upgrade() else { return };
                    let requests = if add {
                        let st = this.state.borrow();
                        if !reachable(&st.accounts, protocol) {
                            // The selection stays, to try again once it is.
                            let name = network::name_for(protocol, &st.accounts);
                            (this.toast)(trf("{} is not connected: the stickers were not added", name));
                            return;
                        }
                        additions(&st.all, &st.selected, protocol)
                    } else {
                        let ids: Vec<String> = this.state.borrow().selected.iter().cloned().collect();
                        ids.into_iter().map(|sticker| Request::UnfileSticker { sticker, network: protocol }).collect()
                    };
                    this.apply(requests);
                });
                holder.append(&entry);
            }
        }
        self.rebuild_packs();
    }

    fn rebuild_packs(&self) {
        let mut packs: Vec<String> = Vec::new();
        for pack in self.in_source().iter().filter_map(|s| s.pack.as_ref()) {
            if !packs.contains(pack) {
                packs.push(pack.clone());
            }
        }
        packs.sort_by_key(|p| p.to_lowercase());
        let selected = {
            let mut st = self.state.borrow_mut();
            if !st.pack.as_ref().is_some_and(|p| packs.contains(p)) {
                st.pack = None;
            }
            let index = st.pack.as_ref().and_then(|p| packs.iter().position(|q| q == p)).map_or(0, |i| i + 1);
            st.packs = packs.clone();
            index
        };
        let mut names = vec![tr("All packs").to_string()];
        names.extend(packs);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.filling.set(true);
        self.packs.set_model(Some(&gtk::StringList::new(&names)));
        self.packs.set_selected(selected as u32);
        self.filling.set(false);
        self.fill();
    }

    fn fill(&self) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let stickers = self.shown();
        self.pages.set_visible_child_name(if stickers.is_empty() { "empty" } else { "grid" });
        for sticker in stickers {
            self.grid.insert(&self.cell(&sticker), -1);
        }
        self.selection_changed();
    }

    fn selection_changed(&self) {
        let selected = self.state.borrow().selected.len();
        self.bar.set_revealed(selected > 0);
        self.count.set_text(&trf("{} selected", &selected.to_string()));
    }

    fn cell(&self, sticker: &Sticker) -> gtk::Widget {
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
        // The networks that hold it, as small marks under the picture.
        let marks = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        marks.set_halign(gtk::Align::Center);
        for protocol in &sticker.networks {
            let mark = gtk::Image::from_icon_name(network::icon(*protocol));
            mark.set_pixel_size(12);
            marks.append(&mark);
        }
        if sticker.networks.is_empty() {
            let mark = gtk::Image::from_icon_name("folder-pictures-symbolic");
            mark.set_pixel_size(12);
            marks.append(&mark);
        }
        if sticker.favorite {
            let star = gtk::Image::from_icon_name("starred-symbolic");
            star.set_pixel_size(12);
            marks.append(&star);
        }
        marks.add_css_class("dim-label");
        let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
        column.append(&picture);
        column.append(&marks);

        let toggle = gtk::ToggleButton::new();
        toggle.set_child(Some(&column));
        toggle.add_css_class("flat");
        toggle.add_css_class("sticker-pick");
        toggle.set_active(self.state.borrow().selected.contains(&sticker.id));
        let (weak, id) = (self.me.clone(), sticker.id.clone());
        toggle.connect_toggled(move |t| {
            let Some(this) = weak.upgrade() else { return };
            {
                let mut st = this.state.borrow_mut();
                if t.is_active() {
                    st.selected.insert(id.clone());
                } else {
                    st.selected.remove(&id);
                }
            }
            this.selection_changed();
        });
        toggle.upcast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: &str, networks: &[Protocol]) -> Sticker {
        let networks: Vec<&str> = networks.iter().map(|n| n.as_str()).collect();
        serde_json::from_value(serde_json::json!({ "id": id, "path": format!("/stickers/{id}.webp"), "networks": networks }))
            .unwrap()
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

    #[test]
    fn stickers_are_only_added_to_a_network_that_is_connected() {
        let account = |protocol, state| Account {
            id: "a".into(),
            protocol,
            label: "a".into(),
            display_name: None,
            state,
            needs_verification: false,
            calls: false,
            features: Default::default(),
            bridges: Vec::new(),
            caps: Vec::new(),
            limits: Default::default(),
            send_wait: None,
            saved_chat: None,
            proxy: false,
            sync: None,
        };
        let accounts = [
            account(Protocol::Telegram, AccountState::Online),
            account(Protocol::Whatsapp, AccountState::Offline),
            account(Protocol::Whatsapp, AccountState::NeedsLogin),
            account(Protocol::Demo, AccountState::Error { message: "no route".into() }),
        ];
        assert!(reachable(&accounts, Protocol::Telegram));
        assert!(!reachable(&accounts, Protocol::Whatsapp));
        assert!(!reachable(&accounts, Protocol::Demo));
        assert!(!reachable(&accounts, Protocol::Matrix));
        // One connected account of several is enough.
        let both = [account(Protocol::Whatsapp, AccountState::Connecting), account(Protocol::Whatsapp, AccountState::Online)];
        assert!(reachable(&both, Protocol::Whatsapp));
        assert!(!reachable(&both[..1], Protocol::Whatsapp));
    }

    #[test]
    fn taking_the_copies_back_is_told_from_making_them() {
        let status = |enabled, running| StickerSyncStatus { enabled, running, copied: 3, ..StickerSyncStatus::default() };
        // Copying, with the sync on.
        assert!(!removing(&status(true, true), false));
        // "Remove the copies" switches the sync off and works on.
        assert!(removing(&status(false, true), false));
        // The switch was turned off here in the middle of a copy.
        assert!(!removing(&status(false, true), true));
        // Nothing going on.
        assert!(!removing(&status(false, false), false));
        assert!(!removing(&status(true, false), false));
    }
}
