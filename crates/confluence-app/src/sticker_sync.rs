//! The switch that keeps every network holding the same stickers, for the
//! sticker manager and for the settings: what the sync is doing, the question
//! before it is turned on, and the way to take its copies back.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, StickerSyncStatus};
use gtk::{gio, glib};

use crate::client::Client;
use crate::explain::explain;
use crate::i18n::{tr, trn};
use crate::{ask, network};
use crate::sticker_shelf::{self, Progress};
use crate::toasts::Toast;

pub struct SyncRow {
    pub row: adw::SwitchRow,
    /// How far it is with what it copies or removes. Hidden when that is
    /// nothing.
    pub progress: gtk::ProgressBar,
    /// Takes the copies back. Disabled while there are none.
    pub undo: gio::SimpleAction,
    client: Client,
    toast: Toast,
    accounts: RefCell<Vec<Account>>,
    status: RefCell<StickerSyncStatus>,
    /// Set while the program itself moves the switch.
    filling: Cell<bool>,
    gone: Cell<Progress>,
    me: Weak<SyncRow>,
}

impl SyncRow {
    pub fn new(client: Client, accounts: &[Account], toast: Toast) -> Rc<SyncRow> {
        let row = adw::SwitchRow::new();
        row.set_title(tr("Keep all networks alike"));
        let progress = gtk::ProgressBar::new();
        progress.add_css_class("osd");
        progress.set_visible(false);
        let undo = gio::SimpleAction::new("remove-copies", None);
        undo.set_enabled(false);
        let this = Rc::new_cyclic(|me| SyncRow {
            row,
            progress,
            undo,
            client,
            toast,
            accounts: RefCell::new(accounts.to_vec()),
            status: RefCell::default(),
            filling: Cell::new(false),
            gone: Cell::default(),
            me: me.clone(),
        });
        let weak = this.me.clone();
        this.row.connect_active_notify(move |row| {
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
        this.undo.connect_activate(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.confirm_undo();
            }
        });
        this.ask();
        this
    }

    /// Asks the daemon what the sync is doing.
    pub fn ask(&self) {
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            if let (Ok(Reply::StickerSync { status }), Some(this)) = (client.request(Request::StickerSyncStatus).await, weak.upgrade()) {
                this.show(status);
            }
        });
    }

    pub fn set_accounts(&self, accounts: &[Account]) {
        *self.accounts.borrow_mut() = accounts.to_vec();
    }

    /// The daemon reported the state of the sticker sync.
    pub fn show(&self, status: StickerSyncStatus) {
        self.row.set_subtitle(&sticker_shelf::sync_sentence(&status, &self.accounts.borrow()));
        let gone = self.gone.get().after(sticker_shelf::sync_left(&status));
        self.gone.set(gone);
        self.progress.set_visible(gone.fraction().is_some());
        self.progress.set_fraction(gone.fraction().unwrap_or_default());
        self.undo.set_enabled(sticker_shelf::can_remove_copies(&status));
        self.filling.set(true);
        self.row.set_active(status.enabled);
        self.filling.set(false);
        *self.status.borrow_mut() = status;
    }

    fn set_sync(&self, enabled: bool) {
        self.request(Request::SetStickerSync { enabled });
    }

    fn request(&self, request: Request) {
        let (client, weak, toast) = (self.client.clone(), self.me.clone(), self.toast.clone());
        glib::spawn_future_local(async move {
            let reply = client.request(request).await;
            let this = weak.upgrade();
            match reply {
                Ok(Reply::StickerSync { status }) => {
                    if let Some(this) = this {
                        this.show(status);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    toast(explain(&e, "Could not change the stickers"));
                    // The switch goes back to what is in force.
                    if let Some(this) = this {
                        let status = this.status.borrow().clone();
                        this.show(status);
                    }
                }
            }
        });
    }

    /// Says what turning the sync on will copy and where, and asks.
    fn confirm_sync(&self) {
        let (status, accounts) = (self.status.borrow().clone(), self.accounts.borrow().clone());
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
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(None, move |_, response| {
            let Some(this) = weak.upgrade() else { return };
            if response == "sync" {
                this.set_sync(true);
            } else {
                this.filling.set(true);
                this.row.set_active(false);
                this.filling.set(false);
            }
        });
        ask::present(&alert, &self.row);
    }

    fn confirm_undo(&self) {
        let body = trn(
            "The copy made by the sync will be removed from the networks. The stickers stay in the library.",
            "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.",
            self.status.borrow().copied as usize,
        );
        let alert = adw::AlertDialog::new(Some(tr("Remove the copies?")), Some(&body));
        alert.add_response("cancel", tr("Cancel"));
        alert.add_response("undo", tr("Remove the copies"));
        alert.set_response_appearance("undo", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(Some("undo"), move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.request(Request::UndoStickerSync);
            }
        });
        ask::present(&alert, &self.row);
    }
}
