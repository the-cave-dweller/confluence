//! The switch that keeps every network holding the same stickers, for the
//! sticker manager and for the settings: what the sync is doing, the question
//! before it is turned on, and the way to take its copies back.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::{Reply, Request};
use confluence_core::model::{Account, StickerSyncStatus};
use gtk::glib;

use crate::client::Client;
use crate::i18n::{tr, tr_dyn, trf, trn};
use crate::network;
use crate::toasts::Toast;

pub struct SyncRow {
    pub row: adw::SwitchRow,
    /// Takes the copies back. There while there are any.
    pub undo: gtk::Button,
    client: Client,
    toast: Toast,
    accounts: RefCell<Vec<Account>>,
    status: RefCell<StickerSyncStatus>,
    /// Set while the program itself moves the switch.
    filling: Cell<bool>,
    /// The sync was switched off here while it was copying: what it still
    /// does is finish that copy.
    stopping: Cell<bool>,
    me: Weak<SyncRow>,
}

/// Whether the sync is taking its copies back rather than making them. It
/// works with the switch off in two cases: while it removes the copies,
/// and while it ends the copy it was making when the switch was turned
/// off, which `stopped_here` tells apart when that was done in this window.
fn removing(status: &StickerSyncStatus, stopped_here: bool) -> bool {
    status.running && !status.enabled && !stopped_here
}

impl SyncRow {
    pub fn new(client: Client, accounts: &[Account], toast: Toast) -> Rc<SyncRow> {
        let row = adw::SwitchRow::new();
        row.set_title(tr("Keep all networks alike"));
        let undo = gtk::Button::with_label(tr("Remove the copies"));
        undo.set_visible(false);
        let this = Rc::new_cyclic(|me| SyncRow {
            row,
            undo,
            client,
            toast,
            accounts: RefCell::new(accounts.to_vec()),
            status: RefCell::default(),
            filling: Cell::new(false),
            stopping: Cell::new(false),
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
        this.undo.connect_clicked(move |_| {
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
        let accounts = self.accounts.borrow().clone();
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
        self.row.set_subtitle(&text);
        self.undo.set_visible(status.copied > 0 && !status.running);
        self.filling.set(true);
        self.row.set_active(status.enabled);
        self.filling.set(false);
        *self.status.borrow_mut() = status;
    }

    fn set_sync(&self, enabled: bool) {
        if !enabled && self.status.borrow().running {
            self.stopping.set(true);
        }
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
                    toast(tr_dyn(&format!("{e:#}")));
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
        alert.present(Some(&self.row));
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
        alert.set_close_response("cancel");
        let weak = self.me.clone();
        alert.connect_response(Some("undo"), move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.stopping.set(false);
                this.request(Request::UndoStickerSync);
            }
        });
        alert.present(Some(&self.row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
