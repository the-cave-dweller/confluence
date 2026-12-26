//! Stickers from files and into them: pictures, packs and folders to import,
//! and the pack file the library is written to.

use confluence_core::ipc::{Reply, Request};
use gtk::prelude::*;
use gtk::{gio, glib};

use crate::client::Client;
use crate::i18n::{tr, trf};
use crate::toasts::Toast;

fn window_of(from: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    from.root().and_downcast()
}

/// Asks the daemon to import each path and reports the total.
fn import(client: Client, toast: Toast, paths: Vec<String>) {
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

/// Imports the pictures and pack files the user picks.
pub fn import_files(from: &impl IsA<gtk::Widget>, client: &Client, toast: &Toast) {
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
    let (client, toast) = (client.clone(), toast.clone());
    dialog.open_multiple(window_of(from).as_ref(), gio::Cancellable::NONE, move |result| {
        let Ok(files) = result else { return };
        let paths: Vec<String> = (0..files.n_items())
            .filter_map(|i| files.item(i).and_downcast::<gio::File>())
            .filter_map(|f| f.path())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if !paths.is_empty() {
            import(client.clone(), toast.clone(), paths);
        }
    });
}

/// Imports what is in a folder the user picks.
pub fn import_folder(from: &impl IsA<gtk::Widget>, client: &Client, toast: &Toast) {
    let (client, toast) = (client.clone(), toast.clone());
    gtk::FileDialog::new().select_folder(window_of(from).as_ref(), gio::Cancellable::NONE, move |result| {
        if let Some(path) = result.ok().and_then(|folder| folder.path()) {
            import(client.clone(), toast.clone(), vec![path.to_string_lossy().into_owned()]);
        }
    });
}

/// Writes stickers to a pack file the user names.
pub fn export(from: &impl IsA<gtk::Widget>, client: &Client, toast: &Toast, stickers: Vec<String>, name: &str) {
    let dialog = gtk::FileDialog::new();
    dialog.set_initial_name(Some(name));
    let (client, toast) = (client.clone(), toast.clone());
    dialog.save(window_of(from).as_ref(), gio::Cancellable::NONE, move |result| {
        let Some(path) = result.ok().and_then(|f| f.path()) else { return };
        let request = Request::ExportStickers { stickers: stickers.clone(), path: path.to_string_lossy().into_owned() };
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
