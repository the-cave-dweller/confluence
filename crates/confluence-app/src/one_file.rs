//! What can be done with the file of one message: a copy of it kept elsewhere,
//! another application, and taking it off this device.

use std::path::Path;

use gtk::prelude::*;
use gtk::{gio, glib};
use confluence_core::ipc::Request;
use confluence_core::model::*;
use confluence_core::paths;

use crate::client::Client;
use crate::explain::explain;
use crate::i18n::tr;
use crate::toasts::Toast;
use crate::transfers::Key;
use crate::viewer;

/// Whether a file lies where the service keeps the ones of messages. Any
/// other is the user's own, who sent it from there.
fn lies_in(folder: &Path, file: &Path) -> bool {
    let (Ok(folder), Ok(file)) = (folder.canonicalize(), file.canonicalize()) else { return false };
    file.starts_with(folder)
}

pub fn is_ours(path: &str) -> bool {
    lies_in(&paths::cache_dir().join("media"), Path::new(path))
}

/// Whether the file of a message may be kept elsewhere, opened with another
/// program or sent on. What its sender or its chat protects, and what is to be
/// looked at once, stays in here.
pub fn may_leave(m: &Message) -> bool {
    !m.protected && matches!(&m.content, Content::Media(media) if !media.view_once)
}

/// The name a copy of the file is given at first: its own, or else one for
/// what it is and when it was sent.
fn copy_name(m: &Message, media: &Media) -> String {
    // A name comes from the network and is not to lead into other folders.
    let own = media.file_name.as_deref().map(|name| name.replace(['/', '\0'], "_"));
    if let Some(name) = own.filter(|name| !name.trim_matches(['.', ' ']).is_empty()) {
        return name;
    }
    let what = match media.kind {
        MediaKind::Image => tr("Photo"),
        MediaKind::Video => tr("Video"),
        MediaKind::Voice => tr("Voice message"),
        MediaKind::Audio => tr("Audio"),
        MediaKind::Sticker => tr("Sticker"),
        MediaKind::File => tr("File"),
    };
    let when = glib::DateTime::from_unix_local(m.ts / 1000).and_then(|d| d.format("%Y-%m-%d %H.%M.%S"));
    let extension = media.path.as_deref().and_then(|path| Path::new(path).extension()).and_then(|e| e.to_str());
    let end = extension.map(|e| format!(".{e}")).unwrap_or_default();
    format!("{what} {}{end}", when.map(|w| w.to_string()).unwrap_or_default())
}

/// Asks where to and copies the file of a message there.
pub fn save_copy(m: &Message, over: &impl IsA<gtk::Widget>, toast: &Toast) {
    let Content::Media(media) = &m.content else { return };
    let Some(path) = &media.path else { return };
    let from = gio::File::for_path(path);
    let dialog = gtk::FileDialog::new();
    dialog.set_title(tr("Save a copy…"));
    dialog.set_initial_name(Some(&copy_name(m, media)));
    if let Some(downloads) = glib::user_special_dir(glib::UserDirectory::Downloads) {
        dialog.set_initial_folder(Some(&gio::File::for_path(downloads)));
    }
    let window = over.root().and_downcast::<gtk::Window>();
    let toast = toast.clone();
    glib::spawn_future_local(async move {
        let to = match dialog.save_future(window.as_ref()).await {
            Ok(to) => to,
            Err(e) if e.matches(gtk::DialogError::Dismissed) => return,
            Err(e) => {
                log::warn!("[ui] choosing where to save a file: {e}");
                return toast(tr("Could not save the file").to_string());
            }
        };
        // The user was asked about a file that is there already. The copy
        // belongs to the user like any other file, not to this program alone.
        let flags = gio::FileCopyFlags::OVERWRITE | gio::FileCopyFlags::TARGET_DEFAULT_PERMS;
        if let Err(e) = from.copy_future(&to, flags, glib::Priority::DEFAULT).0.await {
            log::warn!("[ui] saving a file: {:?}", e.kind::<gio::IOErrorEnum>());
            toast(tr("Could not save the file").to_string());
        }
    });
}

/// Has the user choose the application for the file of a message.
pub fn open_with(m: &Message, over: &impl IsA<gtk::Widget>, toast: &Toast) {
    if let Content::Media(Media { path: Some(path), .. }) = &m.content {
        viewer::launch(path, true, over, toast);
    }
}

/// Takes the file of a message off this device. The message stays, and a tap
/// on it fetches the file again. Returns whether it went.
pub async fn drop_file(client: &Client, (account, chat, message): Key, toast: &Toast) -> bool {
    match client.request(Request::DropMedia { account, chat, message }).await {
        Ok(_) => true,
        Err(e) => {
            toast(explain(&e, "Could not delete the file"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_the_service_keeps_are_its_own() {
        let dir = std::env::temp_dir().join(format!("confluence-one-file-{}", std::process::id()));
        let (media, home) = (dir.join("media"), dir.join("home"));
        std::fs::create_dir_all(media.join("a")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        for file in [media.join("a/x.png"), home.join("x.png")] {
            std::fs::write(file, b"x").unwrap();
        }
        std::os::unix::fs::symlink(home.join("x.png"), media.join("a/link.png")).unwrap();
        assert!(lies_in(&media, &media.join("a/x.png")));
        assert!(lies_in(&media, &media.join("a/../a/x.png")));
        assert!(!lies_in(&media, &home.join("x.png")));
        assert!(!lies_in(&media, &media.join("../home/x.png")));
        // What it points at is the user's.
        assert!(!lies_in(&media, &media.join("a/link.png")));
        // Not there: nothing to take away.
        assert!(!lies_in(&media, &media.join("a/gone.png")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_copy_has_the_name_of_the_file_or_one_that_says_what_it_is() {
        let m = Message { ts: 1_800_000_000_000, ..Default::default() };
        let named = |name: Option<&str>, path: &str| {
            let media = Media {
                kind: MediaKind::Image,
                file_name: name.map(str::to_string),
                path: Some(path.into()),
                ..Default::default()
            };
            copy_name(&m, &media)
        };
        assert_eq!(named(Some("Report.pdf"), "/c/1"), "Report.pdf");
        assert_eq!(named(Some("../../.bashrc"), "/c/1"), ".._.._.bashrc");
        let made = named(None, "/c/a1b2.jpg");
        assert!(made.starts_with(tr("Photo")) && made.ends_with(".jpg") && made.contains("2027-01-1"), "{made}");
        assert!(!named(Some(".."), "/c/a1b2").contains(".."));
    }
}
