//! `daemon.json`, where the service keeps what the user chose: the settings,
//! under `settings`, and the switch of the sticker sync, `sticker_sync`.
//!
//! A write changes one of the two and leaves the rest of the file as it is:
//! a newer version may have put keys there that this one does not know.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Result, bail};
use confluence_core::model::Settings;
use serde_json::{Map, Value};

use crate::hub::lock;

const SETTINGS: &str = "settings";
const STICKER_SYNC: &str = "sticker_sync";

static NULL: Value = Value::Null;

pub struct SettingsFile {
    path: PathBuf,
    /// Held from reading the file to writing it, so that two changes do not
    /// undo each other.
    turn: Mutex<()>,
}

/// What the file holds.
enum Found {
    Nothing,
    Keys(Map<String, Value>),
    /// Something that is not a JSON object.
    Broken,
}

impl SettingsFile {
    /// The file in the given folder, which need not exist.
    pub fn new(folder: &Path) -> Self {
        SettingsFile { path: folder.join("daemon.json"), turn: Mutex::new(()) }
    }

    fn read(&self) -> io::Result<Found> {
        let text = match fs::read(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(e) => return Err(e),
        };
        Ok(match serde_json::from_slice(&text) {
            Ok(Value::Object(keys)) => Found::Keys(keys),
            _ => Found::Broken,
        })
    }

    /// The settings, and whether the sticker sync is on. What the file does
    /// not say, or says in a way this version cannot read, has its default.
    pub fn load(&self) -> (Settings, bool) {
        let keys = match self.read() {
            Ok(Found::Keys(keys)) => keys,
            Ok(Found::Nothing) => Map::new(),
            Ok(Found::Broken) => {
                log::warn!("[settings] {} cannot be read, starting with the defaults", self.path.display());
                Map::new()
            }
            Err(e) => {
                log::warn!("[settings] reading {}: {e}", self.path.display());
                Map::new()
            }
        };
        let (settings, unread) = keys.get(SETTINGS).map(understood).unwrap_or_default();
        for (path, _) in unread {
            log::warn!("[settings] {} has a value this version does not know", path.join("."));
        }
        (settings, keys.get(STICKER_SYNC).and_then(Value::as_bool).unwrap_or(false))
    }

    /// Writes the settings, which were `old` until now.
    pub fn save_settings(&self, old: &Settings, new: &Settings) -> io::Result<()> {
        let (old, new) = (serde_json::to_value(old)?, serde_json::to_value(new)?);
        self.change(|keys| {
            let stored = keys.entry(SETTINGS).or_insert(Value::Null);
            let (held, unread) = understood(stored);
            // Compared with the file, not with `old`: an entry that went away
            // while the file could not be written goes now.
            merge(stored, &serde_json::to_value(held)?, &new);
            // A choice only a newer version knows is not lost because this
            // one shows its default: it goes when the user changes it here.
            for (path, value) in unread {
                if at(&old, &path) == at(&new, &path) {
                    put(stored, &path, value);
                }
            }
            Ok(true)
        })
    }

    /// Takes what is kept for one account out of the file, whatever it says.
    /// A file that has nothing of it is not written.
    pub fn forget_account(&self, account: &str) -> io::Result<()> {
        self.change(|keys| {
            let mut found = false;
            for (group, map) in [("notifications", "accounts"), ("accounts", "connect")] {
                let entries = keys.get_mut(SETTINGS).and_then(|s| s.get_mut(group)?.get_mut(map)?.as_object_mut());
                found |= entries.is_some_and(|entries| entries.remove(account).is_some());
            }
            Ok(found)
        })
    }

    pub fn save_sticker_sync(&self, enabled: bool) -> io::Result<()> {
        self.change(|keys| {
            keys.insert(STICKER_SYNC.into(), enabled.into());
            Ok(true)
        })
    }

    /// Changes keys of the file, and writes it if `change` says that there is
    /// something to write. When this fails, the file is as it was.
    fn change(&self, change: impl FnOnce(&mut Map<String, Value>) -> io::Result<bool>) -> io::Result<()> {
        let _turn = lock(&self.turn);
        let (mut keys, broken) = match self.read()? {
            Found::Keys(keys) => (keys, false),
            Found::Nothing => (Map::new(), false),
            Found::Broken => (Map::new(), true),
        };
        if !change(&mut keys)? {
            return Ok(());
        }
        if let Some(folder) = self.path.parent() {
            crate::private_dir(folder);
        }
        let part = self.path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&Value::Object(keys))?;
        let written = write_private(&part, text.as_bytes()).and_then(|()| {
            if broken {
                let kept = self.path.with_extension("json.bad");
                log::warn!("[settings] what could not be read is kept in {}", kept.display());
                fs::rename(&self.path, kept)?;
            }
            fs::rename(&part, &self.path)
        });
        if written.is_err() {
            let _ = fs::remove_file(&part);
        }
        written
    }
}

/// Writes a file only its owner can read, down to the disk.
fn write_private(path: &Path, text: &[u8]) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(text)?;
    file.write_all(b"\n")?;
    file.sync_all()
}

/// The settings with a change applied: an object that holds only the keys to
/// set. `null` takes an entry out of a map and gives anything else its
/// default back. Keys this version does not know are ignored; a value that
/// does not fit its key refuses the whole change.
pub fn merged(current: &Settings, changes: &Value) -> Result<Settings> {
    let Value::Object(changes) = changes else { bail!("the changes are not an object") };
    let defaults = serde_json::to_value(Settings::default())?;
    let mut all = serde_json::to_value(current)?;
    if let Value::Object(all) = &mut all {
        apply(all, changes, &defaults)?;
    }
    Ok(serde_json::from_value::<Settings>(all)?.normalized())
}

fn apply(target: &mut Map<String, Value>, changes: &Map<String, Value>, defaults: &Value) -> Result<()> {
    for (key, change) in changes {
        let default = defaults.get(key);
        match (target.get_mut(key), change) {
            (_, Value::Null) => {
                match default {
                    Some(default) => target.insert(key.clone(), default.clone()),
                    None => target.remove(key),
                };
            }
            (Some(Value::Object(group)), Value::Object(changes)) => apply(group, changes, default.unwrap_or(&NULL))?,
            (Some(Value::Object(_)), _) => bail!("{key} takes an object"),
            _ => {
                target.insert(key.clone(), change.clone());
            }
        }
    }
    Ok(())
}

/// A value of the file and the keys that lead to it.
type Leaf = (Vec<String>, Value);

/// The settings a file holds, and the values in it this version cannot read.
fn understood(stored: &Value) -> (Settings, Vec<Leaf>) {
    if !stored.is_object() {
        return Default::default();
    }
    if let Ok(settings) = serde_json::from_value::<Settings>(stored.clone()) {
        return (settings.normalized(), Vec::new());
    }
    // One value that is not understood must not cost the user the others.
    let mut found = Vec::new();
    leaves(stored, &mut Vec::new(), &mut found);
    let (mut good, mut settings) = (Value::Object(Map::new()), Settings::default());
    found.retain(|(path, value)| {
        let mut tried = good.clone();
        put(&mut tried, path, value.clone());
        match serde_json::from_value(tried.clone()) {
            Ok(read) => {
                (good, settings) = (tried, read);
                false
            }
            Err(_) => true,
        }
    });
    (settings.normalized(), found)
}

fn leaves(value: &Value, path: &mut Vec<String>, out: &mut Vec<Leaf>) {
    match value {
        Value::Object(keys) if !keys.is_empty() => {
            for (key, value) in keys {
                path.push(key.clone());
                leaves(value, path, out);
                path.pop();
            }
        }
        _ => out.push((path.clone(), value.clone())),
    }
}

/// The value the keys lead to, or the last one on the way there that has no
/// keys itself.
fn at<'a>(mut value: &'a Value, path: &[String]) -> &'a Value {
    for key in path {
        let Value::Object(keys) = value else { return value };
        value = keys.get(key).unwrap_or(&NULL);
    }
    value
}

fn put(into: &mut Value, path: &[String], value: Value) {
    let Some((key, rest)) = path.split_first() else {
        *into = value;
        return;
    };
    if !into.is_object() {
        *into = Value::Object(Map::new());
    }
    if let Value::Object(keys) = into {
        put(keys.entry(key.clone()).or_insert(Value::Null), rest, value);
    }
}

/// Brings what the file holds up to date, key by key. `old` is what this
/// version reads in it: of that, what the new settings do not have goes away,
/// which is an entry of a map. The rest is of a newer version, and stays.
fn merge(stored: &mut Value, old: &Value, new: &Value) {
    match (stored, new) {
        (Value::Object(stored), Value::Object(new)) => {
            stored.retain(|key, _| new.contains_key(key) || old.get(key).is_none());
            for (key, value) in new {
                merge(stored.entry(key.clone()).or_insert(Value::Null), old.get(key).unwrap_or(&NULL), value);
            }
        }
        (stored, new) => *stored = new.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::stickers::tests::{Folder, folder};

    fn file(dir: &Folder, text: &str) -> SettingsFile {
        let file = SettingsFile::new(dir);
        fs::write(&file.path, text).unwrap();
        file
    }

    fn stored(file: &SettingsFile) -> Value {
        serde_json::from_slice(&fs::read(&file.path).unwrap()).unwrap()
    }

    fn change(file: &SettingsFile, changes: Value) -> Settings {
        let old = file.load().0;
        let new = merged(&old, &changes).unwrap();
        file.save_settings(&old, &new).unwrap();
        new
    }

    #[test]
    fn writing_settings_keeps_sticker_sync_and_unknown_keys() {
        let dir = folder("settings-keep");
        // As 0.1.0 wrote it.
        let file = file(&dir, r#"{"sticker_sync":true}"#);
        assert_eq!(file.load(), (Settings::default(), true));
        change(&file, json!({"playback": {"speed": 150}}));
        let mut all = stored(&file);
        assert_eq!(all["sticker_sync"], json!(true));
        // The whole of the settings is there, for whoever reads the file.
        let mut expected = Settings::default();
        expected.playback.speed = 150;
        assert_eq!(all["settings"], serde_json::to_value(&expected).unwrap());

        // Keys of a newer version, at every depth.
        all["later"] = json!([1, 2]);
        all["settings"]["later"] = json!({"x": 1});
        all["settings"]["storage"]["later"] = json!("y");
        fs::write(&file.path, all.to_string()).unwrap();
        change(&file, json!({"storage": {"images_days": 7}, "accounts": {"connect": {"demo-1": false}}}));
        all["settings"]["storage"]["images_days"] = json!(7);
        all["settings"]["accounts"]["connect"] = json!({"demo-1": false});
        assert_eq!(stored(&file), all);
        // An entry that is taken out of a map leaves the file too.
        change(&file, json!({"accounts": {"connect": {"demo-1": null}}}));
        all["settings"]["accounts"]["connect"] = json!({});
        assert_eq!(stored(&file), all);
    }

    #[test]
    fn writing_sticker_sync_keeps_settings() {
        let dir = folder("settings-sync");
        let file = SettingsFile::new(&dir.join("not").join("there"));
        assert_eq!(file.load(), (Settings::default(), false));
        file.save_sticker_sync(true).unwrap();
        // Only what was set.
        assert_eq!(stored(&file), json!({"sticker_sync": true}));
        let set = change(&file, json!({"storage": {"max_mb": 500}}));
        file.save_sticker_sync(false).unwrap();
        assert_eq!(file.load(), (set, false));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&file.path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!file.path.with_extension("json.tmp").exists());
    }

    #[test]
    fn broken_file_gives_defaults_and_is_kept_as_bad() {
        for broken in [r#"{"sticker_sync": tru"#, "[1]", ""] {
            let dir = folder("settings-broken");
            let file = file(&dir, broken);
            assert_eq!(file.load(), (Settings::default(), false));
            // Reading does not touch it.
            assert_eq!(fs::read_to_string(&file.path).unwrap(), broken);
            let set = change(&file, json!({"playback": {"speed": 200}}));
            assert_eq!(fs::read_to_string(file.path.with_extension("json.bad")).unwrap(), broken);
            assert_eq!(file.load(), (set, false));
        }
    }

    #[test]
    fn a_value_only_a_newer_version_knows_costs_nothing_else() {
        let dir = folder("settings-newer");
        let newer = json!({"settings": {
            "stickers": {"grouping": "by_mood", "import": false},
            "storage": {"images_days": 7},
            "playback": "fast",
            "calls": {"rotation": {"back": 1, "front": "left"}},
        }});
        let file = file(&dir, &newer.to_string());
        let mut expected = Settings::default();
        expected.stickers.import = false;
        expected.storage.images_days = 7;
        expected.calls.rotation.insert("back".into(), 1);
        assert_eq!(file.load().0, expected);

        // It is still there after a change of something else.
        change(&file, json!({"storage": {"files_days": 30}}));
        let all = stored(&file);
        assert_eq!(all["settings"]["stickers"]["grouping"], json!("by_mood"));
        assert_eq!(all["settings"]["calls"]["rotation"], json!({"back": 1, "front": "left"}));
        assert_eq!(all["settings"]["storage"]["files_days"], json!(30));
        // And gives way to what the user chooses here.
        change(&file, json!({"stickers": {"grouping": "folder"}, "playback": {"speed": 150}}));
        let all = stored(&file);
        assert_eq!(all["settings"]["stickers"]["grouping"], json!("folder"));
        assert_eq!(all["settings"]["playback"]["speed"], json!(150));
    }

    #[test]
    fn what_is_kept_for_an_account_leaves_the_file() {
        let dir = folder("settings-forget");
        let file = SettingsFile::new(&dir.join("config"));
        // Nothing there: nothing is written.
        file.forget_account("demo-1").unwrap();
        assert!(!dir.join("config").exists());

        let mut all = json!({
            "sticker_sync": true,
            "settings": {
                "later": 1,
                "notifications": {"accounts": {"demo-1": false, "demo-2": false}, "later": {"demo-1": 1}},
                // The second as only a newer version writes it.
                "accounts": {"connect": {"demo-1": "at_night", "demo-2": "at_night"}},
            },
        });
        file.save_sticker_sync(true).unwrap();
        fs::write(&file.path, all.to_string()).unwrap();
        file.forget_account("demo-1").unwrap();
        all["settings"]["notifications"]["accounts"] = json!({"demo-2": false});
        all["settings"]["accounts"]["connect"] = json!({"demo-2": "at_night"});
        assert_eq!(stored(&file), all);

        // Without anything of the account, the file is left as it is.
        for text in [all.to_string(), r#"{"settings": {"notifications": 1}}"#.into(), "[1]".into()] {
            fs::write(&file.path, &text).unwrap();
            file.forget_account("demo-1").unwrap();
            assert_eq!(fs::read_to_string(&file.path).unwrap(), text);
        }
    }

    #[test]
    fn an_entry_that_could_not_be_taken_out_goes_with_the_next_write() {
        let dir = folder("settings-late");
        let file = file(&dir, r#"{"settings": {"accounts": {"connect": {"demo-1": false, "demo-2": false}}}}"#);
        let mut now = file.load().0;
        now.accounts.connect.remove("demo-1");
        // Not written; then something else changes.
        let old = now.clone();
        now.playback.speed = 150;
        file.save_settings(&old, &now).unwrap();
        assert_eq!(file.load().0, now);
        assert_eq!(stored(&file)["settings"]["accounts"]["connect"], json!({"demo-2": false}));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_written_over() {
        let dir = folder("settings-unread");
        let file = SettingsFile::new(&dir);
        fs::create_dir(&file.path).unwrap();
        assert_eq!(file.load(), (Settings::default(), false));
        assert!(file.save_sticker_sync(true).is_err());
        assert!(file.path.is_dir());
    }
}
