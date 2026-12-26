//! Asks the service for the stickers and their packs, again whenever they
//! change, and once more for all that changes while it is asked.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::StickerGrouping;
use gtk::glib;

use crate::client::Client;
use crate::explain::explain;
use crate::sticker_shelf::Library;
use crate::toasts::Toast;

/// How long it waits before it asks again for what changed meanwhile: while
/// stickers are copied something changes all the time.
const PAUSE: Duration = Duration::from_millis(500);

pub struct Loader {
    client: Client,
    toast: Toast,
    library: RefCell<Rc<Library>>,
    reloading: Cell<bool>,
    /// The library changed again while it was asked for.
    stale: Cell<bool>,
    /// The last time it could not be had.
    failed: Cell<bool>,
    /// Told that there is another library to show.
    changed: Box<dyn Fn()>,
    me: Weak<Loader>,
}

impl Loader {
    pub fn new(client: Client, toast: Toast, changed: impl Fn() + 'static) -> Rc<Loader> {
        Rc::new_cyclic(|me| Loader {
            client,
            toast,
            library: RefCell::default(),
            reloading: Cell::new(false),
            stale: Cell::new(false),
            failed: Cell::new(false),
            changed: Box::new(changed),
            me: me.clone(),
        })
    }

    pub fn library(&self) -> Rc<Library> {
        self.library.borrow().clone()
    }

    /// Whether what is here is not what there is, because it could not be had.
    pub fn has_failed(&self) -> bool {
        self.failed.get()
    }

    pub fn reload(&self) {
        if self.reloading.replace(true) {
            // One more reload after this one covers any number of changes.
            self.stale.set(true);
            return;
        }
        let (client, weak) = (self.client.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            loop {
                let told = ask(&client).await;
                let Some(this) = weak.upgrade() else { return };
                this.failed.set(told.is_err());
                match told {
                    // Also when it is no longer the last word: that may take
                    // long to come.
                    Ok(library) => {
                        *this.library.borrow_mut() = Rc::new(library);
                        (this.changed)();
                    }
                    Err(e) if this.stale.get() => log::info!("[ui] the stickers are asked for again: {e:#}"),
                    Err(e) => (this.toast)(explain(&e, "Could not load the stickers")),
                }
                if !this.stale.get() {
                    return this.reloading.set(false);
                }
                drop(this);
                glib::timeout_future(PAUSE).await;
                let Some(this) = weak.upgrade() else { return };
                // What changes from here on may not be in the next answer.
                this.stale.set(false);
            }
        });
    }
}

async fn ask(client: &Client) -> anyhow::Result<Library> {
    let packs = if client.has(feature::PACKS) {
        match client.request(Request::ListStickerPacks).await? {
            Reply::StickerPacks { packs, folders, .. } => Some((packs, folders)),
            _ => None,
        }
    } else {
        None
    };
    // After the packs: what came in between is in one that is known.
    match client.request(Request::ListStickers).await? {
        Reply::Stickers { stickers } => Ok(Library::new(stickers, packs)),
        _ => Ok(Library::new(Vec::new(), packs)),
    }
}

/// Has the service keep another grouping, which every place that shows stickers
/// follows then. One without settings keeps nothing.
pub fn keep_grouping(client: &Client, grouping: StickerGrouping, toast: &Toast, failed: impl FnOnce() + 'static) {
    if !client.has(feature::SETTINGS) {
        return;
    }
    let (client, toast) = (client.clone(), toast.clone());
    glib::spawn_future_local(async move {
        let changes = serde_json::json!({ "stickers": { "grouping": grouping } });
        if let Err(e) = client.request(Request::SetSettings { changes }).await {
            toast(explain(&e, "Could not save the settings"));
            failed();
        }
    });
}
