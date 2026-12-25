//! The files on this device: what they take, and deleting those that can be
//! downloaded again. Only downloaded files, and what was made to be sent, ever
//! go; everything here blocks and runs off the async threads.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use anyhow::{Result, anyhow, bail};
use confluence_core::model::*;
use confluence_core::paths;

use crate::hub::lock;
use crate::links;
use crate::store::{MediaFile, Store};
use crate::transfers::{NO_FILE, NO_MESSAGE};

/// Conversations told apart in the usage.
const CHATS: usize = 50;
/// A file used within this time is not deleted by itself, nor one made to be
/// sent that no message has yet.
const IN_USE: Duration = Duration::from_secs(600);
/// Age of what was made to be sent, and never was, when it goes.
const NEVER_SENT: Duration = Duration::from_secs(7 * 86_400);
/// Age of a file that was being written when it is taken to be left behind.
const LEFT_BEHIND: Duration = Duration::from_secs(3600);
/// Where, in an account's folder, the files made to be sent are.
pub const OUTGOING: &str = "outgoing";

const NOT_OURS: &str = "This file cannot be deleted from here";

/// The folders this is about.
pub struct Roots {
    /// Holds a folder per account.
    pub media: PathBuf,
    /// Holds what pages say of themselves.
    pub links: PathBuf,
    pub library: PathBuf,
    /// Everything that is kept, the library included.
    pub data: PathBuf,
}

impl Roots {
    pub fn of_this_user() -> Self {
        let data = paths::data_dir();
        Roots { media: paths::cache_dir().join("media"), links: links::dir(), library: data.join("stickers"), data }
    }
}

/// What was deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Removed {
    pub freed: u64,
    pub files: u32,
}

/// What the user wants deleted now.
pub struct Order {
    pub classes: Vec<StorageClass>,
    /// Only files last used at least that long ago.
    pub older_than_days: u32,
    pub account: Option<String>,
}

/// What a file in the media folders is there for.
enum Role {
    /// The messages that show it.
    Media(Vec<MediaFile>),
    /// A small picture, or something a backend keeps for itself.
    Preview,
    /// Being written, or left behind when that was cut short: a download, or
    /// something that is made to be sent.
    Part { to_send: bool },
    /// Made to be sent, and in no message.
    Unsent,
    /// In no message.
    Loose,
    /// The preview of a link, or its picture.
    Link,
}

struct Found {
    path: PathBuf,
    /// Whose folder it is in.
    account: String,
    bytes: u64,
    used: SystemTime,
    role: Role,
}

impl Found {
    fn class(&self) -> StorageClass {
        match &self.role {
            Role::Media(messages) => newest(messages).map_or(StorageClass::Other, |m| class_of(m.kind)),
            Role::Preview => StorageClass::Previews,
            Role::Part { .. } | Role::Unsent | Role::Loose | Role::Link => StorageClass::Other,
        }
    }

    fn age(&self) -> Duration {
        self.used.elapsed().unwrap_or_default()
    }
}

/// The files the backends keep for themselves in the media folders, by their
/// names. They do not fetch them again, so none is deleted to make room.
pub fn protected_name(name: &str) -> bool {
    ["sticker-", "pack-", "thumb-", "avatar-"].iter().any(|start| name.starts_with(start)) || name.ends_with("-preview")
}

/// A file with a name that the user gave says nothing by it.
fn is_protected(path: &Path) -> bool {
    path.file_name().is_some_and(|name| protected_name(&name.to_string_lossy())) && own_folder(path).is_none()
}

/// One of those that came with a message. It shows what was sent, and goes with
/// the last message that has it.
fn is_small_picture(path: &Path) -> bool {
    path.file_name().map(OsStr::to_string_lossy).is_some_and(|name| name.starts_with("thumb-") || name.ends_with("-preview"))
}

/// The folder that a file made to be sent has for itself, to be in it under
/// the name it had before. The others are together, under made up names.
fn own_folder(path: &Path) -> Option<&Path> {
    let folder = path.parent()?;
    (folder.parent()?.file_name()? == OUTGOING).then_some(folder)
}

/// Whether a file was downloaded for an account, or made to be shown, and is
/// not one the user sent.
pub fn is_download(account: &str, path: &str) -> bool {
    let folder = paths::cache_dir().join("media").join(account);
    Path::new(path).strip_prefix(&folder).is_ok_and(|inside| !inside.starts_with(OUTGOING))
}

/// Deletes one file, and the folder it had for itself.
pub fn delete(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)?;
    drop_folder_of(path);
    Ok(())
}

/// Deletes the folder that such a file had for itself, unless there is
/// something in it.
pub fn drop_folder_of(path: &Path) {
    if let Some(folder) = own_folder(path) {
        let _ = std::fs::remove_dir(folder);
    }
}

fn class_of(kind: MediaKind) -> StorageClass {
    match kind {
        MediaKind::Image => StorageClass::Images,
        MediaKind::Video => StorageClass::Videos,
        MediaKind::Voice | MediaKind::Audio => StorageClass::Voice,
        MediaKind::File => StorageClass::Files,
        MediaKind::Sticker => StorageClass::Stickers,
    }
}

fn newest(messages: &[MediaFile]) -> Option<&MediaFile> {
    messages.iter().max_by_key(|m| m.ts)
}

/// The message may still have to be sent, for which it needs its file.
fn is_unsent(m: &MediaFile) -> bool {
    matches!(m.status, Delivery::Pending | Delivery::Failed)
}

fn days(n: u32) -> Duration {
    Duration::from_secs(u64::from(n) * 86_400)
}

/// Where a file really is, when that is inside the media folders.
fn inside(media: &Path, file: &Path) -> Option<PathBuf> {
    let (media, file) = (media.canonicalize().ok()?, file.canonicalize().ok()?);
    (file != media && file.starts_with(&media)).then_some(file)
}

/// Marks a downloaded file as used now. Others are not touched.
pub fn touch(roots: &Roots, file: &Path) {
    let Some(file) = inside(&roots.media, file) else { return };
    if let Err(e) = std::fs::File::open(&file).and_then(|f| f.set_modified(SystemTime::now())) {
        log::debug!("[storage] marking {} as used: {e}", file.display());
    }
}

/// The free bytes where downloads are stored.
pub fn free_space() -> Option<u64> {
    // The folder itself may not be there yet.
    let cache = paths::cache_dir();
    let there = cache.ancestors().find(|dir| dir.exists())?;
    let path = CString::new(there.as_os_str().as_bytes()).ok()?;
    let mut about = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends in a zero, and the struct is only read when the
    // call says that it filled it in.
    let about = unsafe {
        if libc::statvfs(path.as_ptr(), about.as_mut_ptr()) != 0 {
            return None;
        }
        about.assume_init()
    };
    // These are narrower than 64 bits on some systems.
    #[allow(clippy::unnecessary_cast)]
    Some((about.f_bavail as u64).saturating_mul(about.f_frsize as u64))
}

/// Every file below a folder. Links are not followed, nor counted.
fn files_below(dir: &Path, found: &mut Vec<(PathBuf, std::fs::Metadata)>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::debug!("[storage] reading {}: {e}", dir.display());
            }
            return;
        }
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            files_below(&entry.path(), found);
        } else if kind.is_file()
            && let Ok(about) = entry.metadata()
        {
            found.push((entry.path(), about));
        }
    }
}

/// The files in the media folders, and what each is there for, and what is
/// kept of links.
fn look(store: &Mutex<Store>, roots: &Roots) -> Result<Vec<Found>> {
    let used = |about: &std::fs::Metadata| about.modified().unwrap_or_else(|_| SystemTime::now());
    let mut files = Vec::new();
    files_below(&roots.links, &mut files);
    let of_link = |(path, about): (PathBuf, std::fs::Metadata)| {
        Found { account: String::new(), bytes: about.len(), used: used(&about), role: Role::Link, path }
    };
    let links: Vec<Found> = files.drain(..).map(of_link).collect();
    let Ok(media) = roots.media.canonicalize() else { return Ok(links) };
    files_below(&media, &mut files);
    // After the folders: a download that ends meanwhile has its message then,
    // and is not taken for a file nobody wants.
    let (messages, waiting, pictures) = {
        let store = lock(store);
        (store.media_files()?, store.files_to_send()?, store.pictures()?)
    };
    let mut shown: HashMap<PathBuf, Vec<MediaFile>> = HashMap::new();
    for m in messages {
        if let Some(path) = inside(&media, Path::new(&m.path)) {
            shown.entry(path).or_default().push(m);
        }
    }
    // What was made for a network alone is in no message, and still needed.
    for m in waiting {
        if let Some(path) = inside(&media, Path::new(&m.path)) {
            shown.entry(path).or_insert_with(|| vec![m]);
        }
    }
    let pictures: HashSet<PathBuf> = pictures.iter().filter_map(|path| inside(&media, Path::new(path))).collect();
    let found = files.into_iter().map(|(path, about)| {
        let within: Vec<_> = path.strip_prefix(&media).unwrap_or(&path).iter().collect();
        let account = if within.len() > 1 { within[0].to_string_lossy().into_owned() } else { String::new() };
        let to_send = within.get(1).is_some_and(|dir| *dir == OUTGOING) && within.len() > 2;
        let role = if is_protected(&path) {
            Role::Preview
        } else if let Some(messages) = shown.remove(&path) {
            Role::Media(messages)
        } else if pictures.contains(&path) {
            Role::Preview
        } else if path.extension().is_some_and(|e| e == "part") {
            Role::Part { to_send }
        } else if to_send {
            Role::Unsent
        } else {
            Role::Loose
        };
        Found { account, bytes: about.len(), used: used(&about), role, path }
    });
    Ok(found.chain(links).collect())
}

/// What the files on this device take, and which conversations take the most.
pub fn usage(store: &Mutex<Store>, roots: &Roots) -> Result<StorageUsage> {
    use StorageClass::*;
    let classes = [
        (Images, true),
        (Videos, true),
        (Voice, true),
        (Files, true),
        (Stickers, true),
        (Other, true),
        (Previews, false),
        (Library, false),
        (History, false),
    ];
    let mut items = classes.map(|(class, clearable)| StorageItem { class, bytes: 0, files: 0, clearable });
    let mut count = |class: StorageClass, bytes: u64| {
        if let Some(item) = items.iter_mut().find(|item| item.class == class) {
            item.bytes += bytes;
            item.files += 1;
        }
    };
    let mut chats: HashMap<(String, String), (u64, u32)> = HashMap::new();
    for file in look(store, roots)? {
        count(file.class(), file.bytes);
        if let Role::Media(messages) = &file.role
            && let Some(m) = newest(messages)
        {
            let (bytes, files) = chats.entry((m.account.clone(), m.chat.clone())).or_default();
            *bytes += file.bytes;
            *files += 1;
        }
    }
    let mut kept = Vec::new();
    files_below(&roots.data, &mut kept);
    for (path, about) in kept {
        count(if path.starts_with(&roots.library) { Library } else { History }, about.len());
    }
    let mut chats: Vec<ChatStorage> =
        chats.into_iter().map(|((account, chat), (bytes, files))| ChatStorage { account, chat, bytes, files }).collect();
    chats.sort_by(|a, b| (b.bytes, b.files, &a.account, &a.chat).cmp(&(a.bytes, a.files, &b.account, &b.chat)));
    chats.truncate(CHATS);
    Ok(StorageUsage { items: items.to_vec(), free: free_space(), chats })
}

/// Deletes what the user wants deleted. `downloading` tells whether an account
/// has a download running.
pub fn clear(store: &Mutex<Store>, roots: &Roots, order: &Order, downloading: impl Fn(&str) -> bool) -> Result<Removed> {
    let mut files = look(store, roots)?;
    let age = days(order.older_than_days);
    let other = order.classes.contains(&StorageClass::Other);
    files.retain(|file| {
        let mine = order.account.as_ref().is_none_or(|account| file.account == *account);
        let role = match &file.role {
            // Every message that shows it has to be among what is cleared.
            Role::Media(messages) => messages.iter().all(|m| {
                order.classes.contains(&class_of(m.kind))
                    && !is_unsent(m)
                    && order.account.as_ref().is_none_or(|account| m.account == *account)
            }),
            Role::Preview => false,
            // Perhaps it is about to be sent.
            Role::Unsent | Role::Part { to_send: true } if file.age() < IN_USE => false,
            Role::Part { .. } => other && !downloading(&file.account),
            Role::Unsent | Role::Loose | Role::Link => other,
        };
        mine && role && file.age() >= age
    });
    remove(store, files)
}

/// Deletes what the settings want deleted by itself.
pub fn pass(store: &Mutex<Store>, roots: &Roots, settings: &StorageSettings) -> Result<Removed> {
    let files = look(store, roots)?;
    let kept: HashSet<(String, String)> =
        lock(store).chats(None)?.into_iter().filter(|c| c.keep_media).map(|c| (c.account, c.id)).collect();
    // Of a class that is not here none goes by its age.
    let limit = |class: StorageClass| match class {
        StorageClass::Images => settings.images_days,
        StorageClass::Videos => settings.videos_days,
        StorageClass::Voice => settings.voice_days,
        StorageClass::Files => settings.files_days,
        _ => 0,
    };
    let mut clearable: u64 = files.iter().filter(|file| file.class() != StorageClass::Previews).map(|file| file.bytes).sum();
    let (mut going, mut staying) = (Vec::new(), Vec::new());
    for file in files {
        let age = file.age();
        match &file.role {
            Role::Media(messages) => {
                let spared = age < IN_USE
                    || messages.iter().any(|m| {
                        is_unsent(m)
                            || (m.outgoing && !settings.include_sent)
                            || kept.contains(&(m.account.clone(), m.chat.clone()))
                    });
                let old = messages.iter().map(|m| limit(class_of(m.kind))).all(|limit| limit > 0 && age >= days(limit));
                if spared {
                    continue;
                }
                if old { going.push(file) } else { staying.push(file) }
            }
            Role::Part { .. } if age > LEFT_BEHIND => going.push(file),
            Role::Unsent if age > NEVER_SENT => going.push(file),
            Role::Link if age > links::KEPT => going.push(file),
            _ => {}
        }
    }
    clearable -= going.iter().map(|file| file.bytes).sum::<u64>();
    let ceiling = u64::from(settings.max_mb) << 20;
    if ceiling > 0 && clearable > ceiling {
        staying.sort_by_key(|file| file.used);
        for file in staying {
            if clearable <= ceiling / 10 * 9 {
                break;
            }
            clearable -= file.bytes;
            going.push(file);
        }
    }
    remove(store, going)
}

/// Deletes the file of one message, which does not get it back by itself.
pub fn drop_media(store: &Mutex<Store>, roots: &Roots, account: &str, chat: &str, id: &str) -> Result<Removed> {
    let stored = lock(store).message(account, chat, id)?.ok_or_else(|| anyhow!(NO_MESSAGE))?;
    let Content::Media(media) = &stored.content else { bail!(NO_FILE) };
    let Some(path) = media.path.as_ref().map(PathBuf::from).filter(|path| path.exists()) else {
        return Ok(Removed::default());
    };
    let path = inside(&roots.media, &path).filter(|path| path.is_file() && !is_protected(path));
    let path = path.ok_or_else(|| anyhow!(NOT_OURS))?;
    let mut messages = lock(store).media_files()?;
    messages.retain(|m| inside(&roots.media, Path::new(&m.path)).is_some_and(|other| other == path));
    if messages.iter().any(is_unsent) {
        bail!(NOT_OURS);
    }
    let about = path.metadata()?;
    let used = about.modified()?;
    remove(store, vec![Found { account: account.into(), bytes: about.len(), used, role: Role::Media(messages), path }])
}

/// Deletes a file that was made to be sent when its message, `of`, goes, unless
/// another message has it. It may be one the user recorded. Any other file is
/// left alone.
pub fn drop_sent(store: &Mutex<Store>, roots: &Roots, path: &str, of: (&str, &str, &str)) -> Result<Removed> {
    let made = |file: &PathBuf| {
        let media = roots.media.canonicalize().ok()?;
        // Below the folder of an account.
        (file.is_file() && file.strip_prefix(media).ok()?.components().nth(1)?.as_os_str() == OUTGOING).then_some(())
    };
    let Some(path) = inside(&roots.media, Path::new(path)).filter(|file| made(file).is_some()) else { return Ok(Removed::default()) };
    let mut messages = lock(store).media_files()?;
    messages.retain(|m| {
        let other = Path::new(&m.path);
        other.file_name() == path.file_name() && inside(&roots.media, other).is_some_and(|other| other == path)
    });
    if messages.iter().any(|m| (m.account.as_str(), m.chat.as_str(), m.id.as_str()) != of) {
        return Ok(Removed::default());
    }
    let about = path.metadata()?;
    remove(store, vec![Found { account: of.0.into(), bytes: about.len(), used: about.modified()?, role: Role::Media(messages), path }])
}

/// Deletes the files that messages had which are gone by now, small pictures
/// too, unless a message or a chat still names them in any way: an answer in
/// another chat has the picture of what it answers. Those outside the media
/// folders are the user's, and what else a backend keeps for itself stays too.
pub fn drop_unshown(store: &Mutex<Store>, roots: &Roots, paths: &[String]) -> Result<Removed> {
    let files = paths.iter().filter_map(|path| inside(&roots.media, Path::new(path)));
    let may_go = |path: &PathBuf| path.is_file() && (!is_protected(path) || is_small_picture(path));
    let mut files: HashSet<PathBuf> = files.filter(may_go).collect();
    if files.is_empty() {
        return Ok(Removed::default());
    }
    let names: HashSet<_> = files.iter().filter_map(|path| path.file_name()).map(OsStr::to_os_string).collect();
    let folder = format!("/{}/", roots.media.file_name().unwrap_or_default().to_string_lossy());
    lock(store).each_text_with(&folder, |text| {
        let named = Path::new(text);
        if named.file_name().is_some_and(|name| names.contains(name))
            && let Some(shown) = inside(&roots.media, named)
        {
            files.remove(&shown);
        }
    })?;
    let found = files.into_iter().filter_map(|path| {
        let about = path.metadata().ok()?;
        Some(Found { account: String::new(), bytes: about.len(), used: about.modified().ok()?, role: Role::Loose, path })
    });
    remove(store, found.collect())
}

/// Deletes files and takes their paths off the messages.
fn remove(store: &Mutex<Store>, files: Vec<Found>) -> Result<Removed> {
    let mut removed = Removed::default();
    let mut without = Vec::new();
    for file in files {
        // One that was used, or written again, since it was looked at stays.
        let as_seen = std::fs::symlink_metadata(&file.path).and_then(|about| about.modified()).is_ok_and(|at| at == file.used);
        if !as_seen {
            continue;
        }
        if let Err(e) = delete(&file.path) {
            log::warn!("[storage] deleting {}: {e}", file.path.display());
            continue;
        }
        removed.freed += file.bytes;
        removed.files += 1;
        if let Role::Media(messages) = file.role {
            without.extend(messages);
        }
    }
    lock(store).clear_paths(&without)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stickers::tests::{Folder, folder};
    use StorageClass::*;

    const DAY: Duration = Duration::from_secs(86_400);
    const YEAR: Duration = Duration::from_secs(365 * 86_400);
    const EVERY: [StorageClass; 9] = [Images, Videos, Voice, Files, Stickers, Other, Previews, Library, History];

    /// The folders of a user, and the messages that show what is in them.
    struct Disk {
        store: Mutex<Store>,
        roots: Roots,
        dir: Folder,
    }

    impl Disk {
        fn new(name: &str) -> Self {
            let dir = folder(name);
            let data = dir.join("data");
            let cache = dir.join("cache");
            let roots = Roots { media: cache.join("media"), links: cache.join("links"), library: data.join("stickers"), data };
            Disk { store: Mutex::new(Store::in_memory()), roots, dir }
        }

        /// A file in the media folders, last used that long ago.
        fn file(&self, name: &str, bytes: usize, age: Duration) -> PathBuf {
            let path = self.roots.media.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![1; bytes]).unwrap();
            std::fs::File::open(&path).unwrap().set_modified(SystemTime::now() - age).unwrap();
            path
        }

        fn says(&self, id: &str, kind: MediaKind, path: &Path, change: impl FnOnce(&mut Message)) {
            let media = Media { kind, path: Some(path.to_string_lossy().into_owned()), ..Default::default() };
            let mut m = Message {
                account: "demo-1".into(),
                chat: "ana".into(),
                id: id.into(),
                ts: 1000,
                content: Content::Media(media),
                ..Default::default()
            };
            change(&mut m);
            lock(&self.store).save_message(&m).unwrap();
        }

        /// A file with a message of the same name that shows it.
        fn shown(&self, name: &str, kind: MediaKind, age: Duration) -> PathBuf {
            let path = self.file(&format!("demo-1/{name}"), 100, age);
            self.says(name, kind, &path, |_| {});
            path
        }

        fn media(&self, id: &str) -> Media {
            match lock(&self.store).message("demo-1", "ana", id).unwrap().unwrap().content {
                Content::Media(media) => media,
                other => panic!("{other:?}"),
            }
        }

        fn clear(&self, classes: &[StorageClass]) -> Removed {
            let order = Order { classes: classes.to_vec(), older_than_days: 0, account: None };
            clear(&self.store, &self.roots, &order, |_| false).unwrap()
        }

        fn pass(&self, settings: StorageSettings) -> Removed {
            pass(&self.store, &self.roots, &settings).unwrap()
        }

        fn usage(&self) -> StorageUsage {
            usage(&self.store, &self.roots).unwrap()
        }

        fn item(&self, class: StorageClass) -> (u64, u32) {
            let items = self.usage().items;
            let item = items.iter().find(|item| item.class == class).unwrap();
            (item.bytes, item.files)
        }

        fn chats(&self) -> Vec<(String, u64, u32)> {
            self.usage().chats.into_iter().map(|c| (c.chat, c.bytes, c.files)).collect()
        }
    }

    /// Everything as old as a day goes.
    fn daily() -> StorageSettings {
        StorageSettings { images_days: 1, videos_days: 1, voice_days: 1, files_days: 1, max_mb: 0, include_sent: true }
    }

    #[test]
    fn age_rule_deletes_only_old_files_of_its_class() {
        let disk = Disk::new("storage-age");
        let old = disk.shown("old.jpg", MediaKind::Image, 8 * DAY);
        let recent = disk.shown("recent.jpg", MediaKind::Image, 6 * DAY);
        let video = disk.shown("old.mp4", MediaKind::Video, YEAR);
        let song = disk.shown("old.mp3", MediaKind::Audio, 40 * DAY);
        let note = disk.shown("old.ogg", MediaKind::Voice, 40 * DAY);
        assert_eq!(disk.pass(StorageSettings::default()), Removed::default());
        let removed = disk.pass(StorageSettings { images_days: 7, ..Default::default() });
        assert_eq!(removed, Removed { freed: 100, files: 1 });
        assert!(!old.exists() && recent.exists() && video.exists());
        assert_eq!((disk.media("old.jpg").path, disk.media("old.jpg").state), (None, MediaState::Remote));
        assert!(disk.media("recent.jpg").path.is_some());
        // One rule for voice messages and audio files.
        assert_eq!(disk.pass(StorageSettings { voice_days: 30, ..Default::default() }).files, 2);
        assert!(!song.exists() && !note.exists() && video.exists());
        // A file shown as two things goes when both rules let it.
        let both = disk.shown("both.jpg", MediaKind::Image, 8 * DAY);
        disk.says("as-file", MediaKind::File, &both, |_| {});
        disk.pass(StorageSettings { images_days: 7, ..Default::default() });
        disk.pass(StorageSettings { images_days: 7, files_days: 9, ..Default::default() });
        assert!(both.exists());
        disk.pass(StorageSettings { images_days: 7, files_days: 8, ..Default::default() });
        assert!(!both.exists() && disk.media("both.jpg").path.is_none() && disk.media("as-file").path.is_none());
    }

    #[test]
    fn what_is_kept_of_links_is_counted_and_goes_after_a_week() {
        let disk = Disk::new("storage-links");
        let link = |name: &str, age: Duration| {
            let path = disk.roots.links.join(name);
            std::fs::create_dir_all(&disk.roots.links).unwrap();
            std::fs::write(&path, [0; 10]).unwrap();
            std::fs::File::open(&path).unwrap().set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let (old, new) = (link("a.json", 8 * DAY), link("b.jpg", 6 * DAY));
        // There need not be another file.
        assert!(!disk.roots.media.exists());
        assert_eq!(disk.item(Other), (20, 2));
        assert_eq!(disk.pass(StorageSettings::default()), Removed { freed: 10, files: 1 });
        assert!(!old.exists() && new.exists());
        let of = |account: Option<&str>| Order { classes: vec![Other], older_than_days: 0, account: account.map(Into::into) };
        assert_eq!(disk.clear(&[Images]).files, 0);
        // They are of no account.
        assert_eq!(clear(&disk.store, &disk.roots, &of(Some("demo-1")), |_| false).unwrap().files, 0);
        assert_eq!(clear(&disk.store, &disk.roots, &of(None), |_| false).unwrap().files, 1);
        assert_eq!(disk.item(Other), (0, 0));
    }

    #[test]
    fn stickers_have_no_age_rule() {
        let disk = Disk::new("storage-stickers");
        let sticker = disk.shown("s.webp", MediaKind::Sticker, YEAR);
        assert_eq!(disk.pass(daily()), Removed::default());
        assert!(sticker.exists());
        assert_eq!(disk.clear(&[Stickers]).files, 1);
        assert!(!sticker.exists());
    }

    #[test]
    fn never_outside_the_roots() {
        let disk = Disk::new("storage-roots");
        let mine = disk.dir.join("holiday.jpg");
        std::fs::write(&mine, "mine").unwrap();
        disk.says("sent", MediaKind::Image, &mine, |m| m.outgoing = true);
        // In the folder by its name only.
        std::fs::create_dir_all(disk.roots.media.join("demo-1")).unwrap();
        let link = disk.roots.media.join("demo-1").join("link.jpg");
        std::os::unix::fs::symlink(&mine, &link).unwrap();
        disk.says("link", MediaKind::Image, &link, |_| {});
        let around = disk.roots.media.join("demo-1").join("..").join("..").join("..").join("holiday.jpg");
        disk.says("around", MediaKind::Image, &around, |_| {});
        // A folder elsewhere, too.
        let elsewhere = disk.dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("a.part"), "x").unwrap();
        std::os::unix::fs::symlink(&elsewhere, disk.roots.media.join("demo-1").join("dir")).unwrap();
        let before = std::fs::metadata(&mine).unwrap().modified().unwrap() - YEAR;
        std::fs::File::open(&mine).unwrap().set_modified(before).unwrap();

        assert_eq!(disk.clear(&EVERY), Removed::default());
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, ..daily() }), Removed::default());
        for id in ["sent", "link", "around"] {
            assert!(drop_media(&disk.store, &disk.roots, "demo-1", "ana", id).is_err(), "{id}");
            assert!(disk.media(id).path.is_some());
        }
        touch(&disk.roots, &mine);
        touch(&disk.roots, &link);
        assert!(mine.exists() && link.exists() && elsewhere.join("a.part").exists());
        assert_eq!(std::fs::metadata(&mine).unwrap().modified().unwrap(), before);
        assert_eq!(disk.item(Images), (0, 0));
    }

    #[test]
    fn pending_and_failed_are_kept() {
        let disk = Disk::new("storage-unsent");
        for (name, status) in [("pending.jpg", Delivery::Pending), ("failed.jpg", Delivery::Failed), ("sent.jpg", Delivery::Sent)] {
            let path = disk.file(&format!("demo-1/outgoing/{name}"), 10, YEAR);
            disk.says(name, MediaKind::Image, &path, |m| (m.outgoing, m.status) = (true, status));
        }
        assert_eq!(disk.pass(StorageSettings { include_sent: true, ..daily() }).files, 1);
        assert_eq!(disk.clear(&EVERY).files, 0);
        assert!(disk.media("pending.jpg").path.is_some() && disk.media("failed.jpg").path.is_some());
        assert!(disk.media("sent.jpg").path.is_none());
        assert!(drop_media(&disk.store, &disk.roots, "demo-1", "ana", "failed.jpg").is_err());
        // Not even when another message that shows it was sent.
        let path = PathBuf::from(disk.media("failed.jpg").path.unwrap());
        disk.says("again", MediaKind::Image, &path, |m| m.outgoing = true);
        assert_eq!((disk.pass(daily()).files, disk.clear(&EVERY).files), (0, 0));
        assert!(path.exists());
    }

    #[test]
    fn sent_files_need_include_sent() {
        let disk = Disk::new("storage-sent");
        let path = disk.file("demo-1/outgoing/voice-1.ogg", 10, YEAR);
        disk.says("mine", MediaKind::Voice, &path, |m| m.outgoing = true);
        assert_eq!(disk.pass(StorageSettings { include_sent: false, max_mb: 1, ..daily() }).files, 0);
        assert_eq!(disk.pass(daily()).files, 1);
        // What the user orders needs no switch.
        let path = disk.file("demo-1/outgoing/voice-2.ogg", 10, YEAR);
        disk.says("mine", MediaKind::Voice, &path, |m| m.outgoing = true);
        assert_eq!(disk.clear(&[Voice]).files, 1);
        assert!(!path.exists());
    }

    #[test]
    fn keep_media_spares_the_chat_but_clear_now_does_not() {
        let disk = Disk::new("storage-keep");
        let chat = |id: &str, keep_media| Chat { account: "demo-1".into(), id: id.into(), keep_media, ..Default::default() };
        lock(&disk.store).save_chat(&chat("ana", true)).unwrap();
        lock(&disk.store).save_chat(&chat("luis", false)).unwrap();
        let hers = disk.shown("hers.jpg", MediaKind::Image, YEAR);
        let his = disk.file("demo-1/his.jpg", 10, YEAR);
        disk.says("his", MediaKind::Image, &his, |m| m.chat = "luis".into());
        // Of both: it stays as long as one wants it.
        let shared = disk.shown("shared.jpg", MediaKind::Image, YEAR);
        disk.says("too", MediaKind::Image, &shared, |m| m.chat = "luis".into());
        assert_eq!(disk.pass(daily()).files, 1);
        assert!(hers.exists() && shared.exists() && !his.exists());
        assert_eq!(disk.clear(&[Images]).files, 2);
        assert!(!hers.exists() && !shared.exists());
    }

    #[test]
    fn backend_caches_are_never_deleted() {
        let disk = Disk::new("storage-caches");
        let mut kept: Vec<PathBuf> = ["sticker-ab.webp", "pack-ab.zip", "thumb-doc-1.webp", "avatar-1-2.jpg", "x-preview"]
            .iter()
            .map(|name| disk.file(&format!("demo-1/{name}"), 1 << 20, YEAR))
            .collect();
        // Also when it is what a message shows.
        kept.push(disk.shown("sticker-9.webp", MediaKind::Sticker, YEAR));
        // And whatever stands for a message, or a chat, under another name.
        let pictures = [disk.file("demo-1/small.jpg", 10, YEAR), disk.file("demo-1/face.jpg", 10, YEAR)];
        disk.says("m", MediaKind::Video, Path::new("/nonexistent"), |m| {
            m.content = Content::Media(Media { thumbnail: Some(pictures[0].to_string_lossy().into()), ..Default::default() });
        });
        let face = Some(pictures[1].to_string_lossy().into());
        lock(&disk.store).save_chat(&Chat { account: "demo-1".into(), id: "ana".into(), avatar: face, ..Default::default() }).unwrap();
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, ..daily() }), Removed::default());
        assert_eq!(disk.clear(&EVERY), Removed::default());
        assert!(drop_media(&disk.store, &disk.roots, "demo-1", "ana", "sticker-9.webp").is_err());
        assert!(kept.iter().chain(&pictures).all(|path| path.exists()));
        assert_eq!(disk.item(Previews), ((5 << 20) + 120, 8));
        assert_eq!(disk.item(Stickers), (0, 0));
        for (name, is) in [("sticker-1.webp", true), ("a-preview", true), ("photo.jpg", false), ("my-sticker-1.webp", false), ("preview", false)] {
            assert_eq!(protected_name(name), is, "{name}");
        }
    }

    #[test]
    fn unreferenced_files_in_media_survive_a_pass() {
        let disk = Disk::new("storage-loose");
        let loose = disk.file("demo-1/leftover.jpg", 2 << 20, YEAR);
        // They count for the ceiling all the same.
        let shown = disk.shown("shown.jpg", MediaKind::Image, DAY);
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, ..Default::default() }).files, 1);
        assert!(loose.exists() && !shown.exists());
        assert_eq!(disk.pass(daily()).files, 0);
        assert_eq!(disk.item(Other), (2 << 20, 1));
        assert_eq!(disk.clear(&[Images, Videos, Voice, Files, Stickers]).files, 0);
        assert_eq!(disk.clear(&[Other]), Removed { freed: 2 << 20, files: 1 });
        assert!(!loose.exists());
    }

    #[test]
    fn old_orphans_in_outgoing_are_removed() {
        let disk = Disk::new("storage-orphans");
        let old = disk.file("demo-1/outgoing/voice-1.ogg", 10, 8 * DAY);
        let recent = disk.file("demo-1/outgoing/voice-2.ogg", 10, 6 * DAY);
        let sent = disk.file("demo-1/outgoing/voice-3.ogg", 10, 8 * DAY);
        disk.says("sent", MediaKind::Voice, &sent, |m| m.outgoing = true);
        assert_eq!(disk.item(Other), (20, 2));
        assert_eq!(disk.pass(StorageSettings::default()).files, 1);
        assert!(!old.exists() && recent.exists() && sent.exists());
    }

    #[test]
    fn a_converted_file_goes_whatever_its_name_and_its_folder_with_it() {
        let disk = Disk::new("storage-named");
        // As a file of a backend is called, but it was the user's.
        let sent = disk.file("demo-1/outgoing/local-1/thumb-song.ogg", 10, YEAR);
        disk.says("sent", MediaKind::Audio, &sent, |m| m.outgoing = true);
        let orphan = disk.file("demo-1/outgoing/local-2/Tone.ogg", 10, 8 * DAY);
        let dropped = disk.file("demo-1/outgoing/local-3/avatar-1.ogg", 10, DAY);
        disk.says("dropped", MediaKind::Audio, &dropped, |m| m.outgoing = true);
        assert_eq!((disk.item(Voice), disk.item(Other), disk.item(Previews)), ((20, 2), (10, 1), (0, 0)));
        assert_eq!(disk.pass(StorageSettings::default()).files, 1);
        assert!(sent.exists() && !orphan.parent().unwrap().exists());
        assert_eq!(drop_media(&disk.store, &disk.roots, "demo-1", "ana", "dropped").unwrap().files, 1);
        assert!(!dropped.parent().unwrap().exists());
        assert_eq!(disk.clear(&[Voice]).files, 1);
        assert!(!sent.parent().unwrap().exists() && disk.roots.media.join("demo-1/outgoing").exists());
    }

    #[test]
    fn stale_part_files_are_removed() {
        let disk = Disk::new("storage-part");
        let stale = disk.file("demo-1/a.jpg.12.part", 10, Duration::from_secs(3700));
        let running = disk.file("demo-1/b.jpg.13.part", 10, Duration::from_secs(3500));
        let making = disk.file("demo-1/outgoing/c.ogg.part", 10, Duration::from_secs(3700));
        assert_eq!(disk.item(Other), (30, 3));
        assert_eq!(disk.pass(StorageSettings::default()).files, 2);
        assert!(!stale.exists() && running.exists() && !making.exists());
    }

    #[test]
    fn running_part_is_spared() {
        let disk = Disk::new("storage-running");
        let running = disk.file("demo-1/a.jpg.12.part", 10, YEAR);
        let other = disk.file("demo-2/a.jpg.12.part", 10, YEAR);
        let recording = disk.file("demo-1/outgoing/voice-1.ogg", 10, Duration::from_secs(60));
        let forgotten = disk.file("demo-1/outgoing/voice-2.ogg", 10, Duration::from_secs(660));
        let order = Order { classes: vec![Other], older_than_days: 0, account: None };
        assert_eq!(clear(&disk.store, &disk.roots, &order, |account| account == "demo-1").unwrap().files, 2);
        assert!(running.exists() && !other.exists() && recording.exists() && !forgotten.exists());
        assert_eq!(disk.clear(&[Other]).files, 1);
        assert!(!running.exists() && recording.exists());
        // Nor what is being made to be sent, under a name of the moment.
        let making = disk.file("demo-1/outgoing/voice-3.ogg.part", 10, Duration::from_secs(60));
        let given_up = disk.file("demo-1/outgoing/voice-4.ogg.part", 10, Duration::from_secs(660));
        let download = disk.file("demo-1/b.jpg.13.part", 10, Duration::from_secs(60));
        assert_eq!(disk.clear(&[Images, Voice]).files, 0);
        assert_eq!(disk.clear(&[Other]).files, 2);
        assert!(making.exists() && recording.exists() && !given_up.exists() && !download.exists());
    }

    #[test]
    fn played_or_opened_files_count_as_new() {
        let disk = Disk::new("storage-used");
        let path = disk.shown("a.ogg", MediaKind::Voice, YEAR);
        touch(&disk.roots, &path);
        assert_eq!(disk.pass(daily()).files, 0);
        // Nor does the ceiling take what is in use.
        disk.file("demo-1/leftover", 2 << 20, YEAR);
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, ..Default::default() }).files, 0);
        assert!(path.exists());
    }

    #[test]
    fn what_was_used_since_it_was_looked_at_stays() {
        let disk = Disk::new("storage-meanwhile");
        let path = disk.shown("a.jpg", MediaKind::Image, YEAR);
        let files = look(&disk.store, &disk.roots).unwrap();
        touch(&disk.roots, &path);
        assert_eq!(remove(&disk.store, files).unwrap(), Removed::default());
        assert!(path.exists() && disk.media("a.jpg").path.is_some());
    }

    #[test]
    fn clearing_takes_only_what_was_ordered() {
        let disk = Disk::new("storage-order");
        let mine = disk.shown("mine.jpg", MediaKind::Image, 10 * DAY);
        let new = disk.shown("new.jpg", MediaKind::Image, DAY);
        let video = disk.shown("video.mp4", MediaKind::Video, 10 * DAY);
        let other = disk.file("demo-2/other.jpg", 10, 10 * DAY);
        disk.says("other", MediaKind::Image, &other, |m| m.account = "demo-2".into());
        // Shown by both accounts: neither is alone with it.
        let both = disk.shown("both.jpg", MediaKind::Image, 10 * DAY);
        disk.says("both", MediaKind::Image, &both, |m| m.account = "demo-2".into());
        let order = |classes: &[StorageClass], older_than_days, account: Option<&str>| {
            let order = Order { classes: classes.to_vec(), older_than_days, account: account.map(str::to_string) };
            clear(&disk.store, &disk.roots, &order, |_| false).unwrap().files
        };
        assert_eq!(order(&[Images], 11, None), 0);
        assert_eq!(order(&[Previews, Library, History], 0, None), 0);
        assert_eq!(order(&[Images], 7, Some("demo-1")), 1);
        assert!(!mine.exists() && new.exists() && video.exists() && other.exists() && both.exists());
        assert_eq!(order(&[Images], 0, None), 3);
        assert!(video.exists());
        assert_eq!(order(&[], 0, None), 0);
    }

    #[test]
    fn usage_lists_every_class_once() {
        let disk = Disk::new("storage-usage");
        let empty = disk.usage();
        assert_eq!(empty.items.iter().map(|item| item.class).collect::<Vec<_>>(), EVERY);
        assert!(empty.items.iter().all(|item| item.bytes == 0 && item.files == 0) && empty.chats.is_empty());
        assert_eq!(empty.items.iter().map(|item| item.clearable).collect::<Vec<_>>(), [true, true, true, true, true, true, false, false, false]);

        for (name, kind) in [
            ("a.jpg", MediaKind::Image),
            ("a.mp4", MediaKind::Video),
            ("a.ogg", MediaKind::Voice),
            ("a.mp3", MediaKind::Audio),
            ("a.pdf", MediaKind::File),
            ("a.webp", MediaKind::Sticker),
        ] {
            disk.shown(name, kind, DAY);
        }
        // What is not there is not counted.
        disk.says("lost", MediaKind::Image, &disk.roots.media.join("demo-1/lost.jpg"), |_| {});
        disk.file("demo-1/leftover", 10, DAY);
        disk.file("demo-1/avatar-1.jpg", 20, DAY);
        for (name, bytes) in [("stickers/one.webp", 30), ("confluence.db", 40), ("accounts/demo-1/session", 50)] {
            let path = disk.roots.data.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![1; bytes]).unwrap();
        }
        let items: Vec<_> = disk.usage().items.iter().map(|item| (item.bytes, item.files)).collect();
        assert_eq!(items, [(100, 1), (100, 1), (200, 2), (100, 1), (100, 1), (10, 1), (20, 1), (30, 1), (90, 2)]);
    }

    #[test]
    fn free_space_is_known_here() {
        assert!(free_space().is_some_and(|free| free > 0));
    }

    #[test]
    fn chats_are_listed_by_what_their_files_take() {
        let disk = Disk::new("storage-chats");
        disk.shown("a.jpg", MediaKind::Image, DAY);
        disk.shown("b.pdf", MediaKind::File, DAY);
        let luis = disk.file("demo-1/c.mp4", 500, DAY);
        disk.says("c", MediaKind::Video, &luis, |m| m.chat = "luis".into());
        disk.says("text", MediaKind::Image, Path::new("/nonexistent"), |m| {
            (m.chat, m.content) = ("family".into(), Content::Text { body: "x".into() });
        });
        // What cannot be cleared does not count.
        disk.shown("sticker-1.webp", MediaKind::Sticker, DAY);
        assert_eq!(disk.chats(), [("luis".to_string(), 500, 1), ("ana".to_string(), 200, 2)]);
        // One that both show is of whoever got it last.
        disk.says("a-too", MediaKind::Image, &disk.roots.media.join("demo-1/a.jpg"), |m| (m.chat, m.ts) = ("luis".into(), 2000));
        assert_eq!(disk.chats(), [("luis".to_string(), 600, 2), ("ana".to_string(), 100, 1)]);
        // A file that was deleted leaves the list.
        assert_eq!(disk.clear(&[Files]).files, 1);
        assert_eq!(disk.chats(), [("luis".to_string(), 600, 2)]);
        // The fifty that take the most.
        for n in 0..60 {
            let path = disk.file(&format!("demo-1/n{n}"), 1000 + n, DAY);
            disk.says(&format!("n{n}"), MediaKind::File, &path, |m| m.chat = format!("chat-{n}"));
        }
        let chats = disk.chats();
        assert_eq!((chats.len(), chats[0].0.as_str(), chats[49].0.as_str()), (50, "chat-59", "chat-10"));
    }

    #[test]
    fn ceiling_removes_least_recently_used_first() {
        let disk = Disk::new("storage-ceiling");
        let mut paths = Vec::new();
        for n in 0..10u32 {
            let (name, kind) = if n == 2 { (format!("s{n}"), MediaKind::Sticker) } else { (format!("f{n}"), MediaKind::File) };
            let path = disk.file(&format!("demo-1/{name}"), 200 << 10, DAY * (20 - n));
            disk.says(&name, kind, &path, |_| {});
            paths.push(path);
        }
        // 2000 KiB in all, under 2 MiB.
        assert_eq!(disk.pass(StorageSettings { max_mb: 2, ..Default::default() }).files, 0);
        // Over 1 MiB: down to 921 KiB, which is four files.
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, ..Default::default() }).files, 6);
        assert_eq!(paths.iter().map(|path| path.exists()).collect::<Vec<_>>(), [vec![false; 6], vec![true; 4]].concat());
        // Those that go by their age count first.
        let old = disk.file("demo-1/old.jpg", 900 << 10, 9 * DAY);
        disk.says("old", MediaKind::Image, &old, |_| {});
        assert_eq!(disk.pass(StorageSettings { max_mb: 1, images_days: 8, ..Default::default() }).files, 1);
        assert!(!old.exists() && paths[6].exists());
    }

    #[test]
    fn clear_paths_updates_the_store() {
        let disk = Disk::new("storage-paths");
        let path = disk.shown("a.jpg", MediaKind::Image, DAY);
        disk.says("forwarded", MediaKind::Image, &path, |_| {});
        disk.says("another", MediaKind::Image, Path::new("/b.jpg"), |_| {});
        let files = lock(&disk.store).media_files().unwrap();
        assert_eq!(files.len(), 3);
        // Meanwhile one got another file.
        disk.says("forwarded", MediaKind::Image, Path::new("/new.jpg"), |_| {});
        let gone: Vec<_> = files.into_iter().filter(|f| f.path == path.to_string_lossy()).collect();
        lock(&disk.store).clear_paths(&gone).unwrap();
        assert_eq!((disk.media("a.jpg").path, disk.media("a.jpg").state), (None, MediaState::Remote));
        assert_eq!(disk.media("forwarded").path.as_deref(), Some("/new.jpg"));
        assert_eq!(disk.media("another").path.as_deref(), Some("/b.jpg"));
    }

    #[test]
    fn dropping_one_takes_it_from_all_that_show_it() {
        let disk = Disk::new("storage-drop");
        let path = disk.shown("a.jpg", MediaKind::Image, DAY);
        disk.says("too", MediaKind::Image, &path, |_| {});
        let drop = |id| drop_media(&disk.store, &disk.roots, "demo-1", "ana", id);
        assert_eq!(drop("a.jpg").unwrap(), Removed { freed: 100, files: 1 });
        assert!(!path.exists() && disk.media("a.jpg").path.is_none() && disk.media("too").path.is_none());
        // Nothing is left to do.
        assert_eq!(drop("a.jpg").unwrap(), Removed::default());
        assert!(drop("nobody").is_err());
    }
}
