//! The shape of the database, and how one made by an earlier version gets the
//! shape of this one.
//!
//! The version of a database is how many of the `STEPS` it has been through.

use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;

use crate::fold::fold;
use crate::packs;

/// What 0.1.0 made, which had no versions.
const FIRST: &str = "
    CREATE TABLE IF NOT EXISTS accounts(
        id TEXT PRIMARY KEY, protocol TEXT NOT NULL, label TEXT NOT NULL, display_name TEXT);
    CREATE TABLE IF NOT EXISTS chats(
        account TEXT NOT NULL, id TEXT NOT NULL, last_ts INTEGER NOT NULL, data TEXT NOT NULL,
        PRIMARY KEY(account, id));
    CREATE TABLE IF NOT EXISTS messages(
        account TEXT NOT NULL, chat TEXT NOT NULL, id TEXT NOT NULL, ts INTEGER NOT NULL,
        data TEXT NOT NULL, PRIMARY KEY(account, chat, id));
    CREATE INDEX IF NOT EXISTS messages_by_time ON messages(account, chat, ts);
    CREATE TABLE IF NOT EXISTS secrets(
        account TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
        PRIMARY KEY(account, key));
    CREATE TABLE IF NOT EXISTS stickers(
        id TEXT PRIMARY KEY, last_used INTEGER NOT NULL, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS removed_stickers(id TEXT PRIMARY KEY);";

type Step = fn(&Transaction) -> Result<()>;

/// The changes since then, in order. A new one goes at the end, and one that
/// is here stays as it is: databases that went through it do not do so again.
/// Each may meet a database that already has what it adds, and none deletes
/// anything a user would miss.
const STEPS: &[Step] = &[
    order_within_one_time,
    listened_to_before,
    own_last_messages,
    one_row_for_one_message,
    what_is_to_be_sent,
    stickers_of_each_account,
    packs_of_stickers,
];

/// Facts kept in `meta`. When the copy of the database was made, in
/// milliseconds.
const COPY_MADE: &str = "before_networks";
/// That the rows written by earlier versions were put right.
pub const REPAIRED: &str = "repair_v1";
/// How long the copy is kept.
const COPY_AGE: i64 = 7 * 86_400_000;

/// Facts about the database, and a place where the order of messages of one
/// time is kept (`Message::order`). Those stored before have none.
fn order_within_one_time(tx: &Transaction) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)")?;
    if !has_column(tx, "messages", "ord")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN ord INTEGER NOT NULL DEFAULT 0;
             DROP INDEX IF EXISTS messages_by_time;
             CREATE INDEX messages_by_time ON messages(account, chat, ts, ord);",
        )?;
    }
    Ok(())
}

/// Voice and audio messages received so far count as listened to: nobody kept
/// track of it, and otherwise every one of them would look new.
fn listened_to_before(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "UPDATE messages SET data = json_set(data, '$.played', json('true'))
         WHERE CASE WHEN json_valid(data) THEN
             json_extract(data, '$.outgoing') = 0
             AND json_extract(data, '$.content.type') = 'media'
             AND json_extract(data, '$.content.kind') IN ('voice', 'audio')
         END",
    )?;
    Ok(())
}

/// Chats whose last message is the account's own say so, and how far it got,
/// as they do from now on with every message. The others need nothing.
fn own_last_messages(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "UPDATE chats SET data = json_set(chats.data,
             '$.last_outgoing', json('true'),
             '$.last_status', COALESCE(json_extract(last.data, '$.status'), 'sent'))
         FROM messages AS last
         WHERE last.rowid = (
                 SELECT m.rowid FROM messages AS m
                 WHERE m.account = chats.account AND m.chat = chats.id AND json_valid(m.data)
                 ORDER BY m.ts DESC, m.ord DESC, m.rowid DESC LIMIT 1)
             AND CASE WHEN json_valid(chats.data) THEN json_extract(last.data, '$.outgoing') = 1 END",
    )?;
    Ok(())
}

/// What it takes for a message to be one row whatever it is called, and the
/// columns that lists and counts are asked by.
fn one_row_for_one_message(tx: &Transaction) -> Result<()> {
    // The other names a message goes by; those that were taken off this device
    // one by one; until when a chat was cleared; and the rows that were second
    // copies of another one, which nothing reads: they are the way back.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS aliases(
             account TEXT NOT NULL, chat TEXT NOT NULL, alias TEXT NOT NULL, id TEXT NOT NULL,
             ts INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(account, chat, alias));
         CREATE INDEX IF NOT EXISTS aliases_by_id ON aliases(account, chat, id);
         CREATE TABLE IF NOT EXISTS hidden(
             account TEXT NOT NULL, chat TEXT NOT NULL, id TEXT NOT NULL, ts INTEGER NOT NULL,
             PRIMARY KEY(account, chat, id));
         CREATE TABLE IF NOT EXISTS chat_local(
             account TEXT NOT NULL, chat TEXT NOT NULL, cleared_before INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(account, chat));
         CREATE TABLE IF NOT EXISTS repaired(
             account TEXT NOT NULL, chat TEXT NOT NULL, id TEXT NOT NULL, kept TEXT NOT NULL,
             why TEXT NOT NULL, ts INTEGER NOT NULL, data TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS repaired_by_kept ON repaired(account, chat, kept);",
    )?;
    for (table, column, of) in [
        ("accounts", "caps", "TEXT NOT NULL DEFAULT '[]'"),
        ("accounts", "limits", "TEXT NOT NULL DEFAULT '{}'"),
        ("accounts", "saved_chat", "TEXT"),
        ("chats", "archived", "INTEGER NOT NULL DEFAULT 0"),
        ("chats", "pinned", "INTEGER NOT NULL DEFAULT 0"),
        ("chats", "marked_unread", "INTEGER NOT NULL DEFAULT 0"),
        ("chats", "unread", "INTEGER NOT NULL DEFAULT 0"),
        // Nothing: not muted. 0: without an end.
        ("chats", "muted_until", "INTEGER"),
        ("chats", "name", "TEXT NOT NULL DEFAULT ''"),
        ("messages", "album", "TEXT"),
        ("messages", "starred", "INTEGER NOT NULL DEFAULT 0"),
        ("messages", "pinned", "INTEGER NOT NULL DEFAULT 0"),
        ("messages", "expires", "INTEGER"),
        ("messages", "reply_to", "TEXT"),
    ] {
        if !has_column(tx, table, column)? {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {of}"))?;
        }
    }
    tx.execute_batch(
        "UPDATE chats SET
             archived = COALESCE(json_extract(data, '$.archived'), 0),
             pinned = COALESCE(json_extract(data, '$.pinned'), 0),
             marked_unread = COALESCE(json_extract(data, '$.marked_unread'), 0),
             unread = COALESCE(json_extract(data, '$.unread'), 0),
             muted_until = CASE WHEN json_extract(data, '$.muted') THEN COALESCE(json_extract(data, '$.muted_until'), 0) END
         WHERE json_valid(data);
         UPDATE messages SET
             album = json_extract(data, '$.album'),
             starred = COALESCE(json_extract(data, '$.starred'), 0),
             pinned = COALESCE(json_extract(data, '$.pinned'), 0),
             expires = json_extract(data, '$.expires'),
             reply_to = json_extract(data, '$.reply_to')
         WHERE CASE WHEN json_valid(data) THEN
             COALESCE(json_extract(data, '$.album'), json_extract(data, '$.expires'), json_extract(data, '$.reply_to')) IS NOT NULL
             OR json_extract(data, '$.starred') OR json_extract(data, '$.pinned')
         END;
         CREATE INDEX IF NOT EXISTS messages_album ON messages(account, chat, album) WHERE album IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messages_starred ON messages(account, ts) WHERE starred = 1;
         CREATE INDEX IF NOT EXISTS messages_pinned ON messages(account, chat, ts) WHERE pinned = 1;
         CREATE INDEX IF NOT EXISTS messages_expiring ON messages(expires) WHERE expires IS NOT NULL;
         CREATE INDEX IF NOT EXISTS messages_reply ON messages(account, chat, reply_to) WHERE reply_to IS NOT NULL;",
    )?;
    let mut names = tx.prepare("SELECT rowid, json_extract(data, '$.name') FROM chats WHERE json_valid(data)")?;
    let names = names.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(i64, Option<String>)>>>()?;
    let mut folded = tx.prepare("UPDATE chats SET name = ?2 WHERE rowid = ?1")?;
    for (row, name) in names {
        folded.execute(params![row, fold(&name.unwrap_or_default())])?;
    }
    Ok(())
}

/// What waits to be sent, in the order it was written, and for a day what was:
/// a network may still refuse it.
fn what_is_to_be_sent(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS outbox(
             account TEXT NOT NULL, chat TEXT NOT NULL, local_id TEXT NOT NULL,
             -- The order; unique over the whole table.
             seq INTEGER NOT NULL,
             -- Outgoing and SendOptions as JSON. The first is null for what
             -- another column says.
             item TEXT NOT NULL, options TEXT NOT NULL,
             -- Of an album, in order: the id each message was made with, and
             -- the one its network gave it.
             parts TEXT NOT NULL DEFAULT '[]',
             -- Where each file was before it was copied; none before that.
             origin TEXT,
             phase TEXT NOT NULL, code TEXT NOT NULL DEFAULT '', detail TEXT, retry INTEGER NOT NULL DEFAULT 0,
             attempts INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL, at INTEGER,
             -- The id its network gave it, and when it was known to be there.
             remote TEXT, done INTEGER,
             forward TEXT,
             -- The one more try after a bridge was down has been made.
             again INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(account, chat, local_id));
         CREATE INDEX IF NOT EXISTS outbox_line ON outbox(account, chat, seq) WHERE done IS NULL;
         CREATE INDEX IF NOT EXISTS outbox_remote ON outbox(account, chat, remote) WHERE remote IS NOT NULL;",
    )?;
    Ok(())
}

/// Which account holds which sticker, and what is still to be taken off them.
/// Until now it was only known which network does, which said that all of its
/// accounts do, but for those that were noted to lack the copies made there.
fn stickers_of_each_account(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "accounts", "copies_apart")? {
        // Nothing: no backend has said so far.
        tx.execute_batch("ALTER TABLE accounts ADD COLUMN copies_apart INTEGER")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS sticker_removals(
             sticker TEXT NOT NULL, account TEXT NOT NULL, network TEXT NOT NULL,
             -- The file, which names the sticker to its network.
             path TEXT NOT NULL,
             -- What is to go: the copy, the favourite, or both.
             copy INTEGER NOT NULL, favorite INTEGER NOT NULL,
             -- Only because all copies are to go, which can be taken back.
             undo INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(sticker, account));
         -- Copies from when WhatsApp took them for favourites. It cannot tell
         -- them from those of the user, and goes on calling them that.
         CREATE TABLE IF NOT EXISTS starred_copies(
             sticker TEXT NOT NULL, account TEXT NOT NULL, PRIMARY KEY(sticker, account)) WITHOUT ROWID",
    )?;
    const OWED: &str = "sticker-copies-owed";
    let mut accounts = tx.prepare(
        "SELECT id, protocol, EXISTS(SELECT 1 FROM secrets WHERE account = accounts.id AND key = ?1) FROM accounts ORDER BY rowid",
    )?;
    let accounts = accounts.query_map([OWED], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let accounts = accounts.collect::<rusqlite::Result<Vec<(String, String, bool)>>>()?;
    let mut rows = tx.prepare("SELECT rowid, data FROM stickers WHERE json_valid(data)")?;
    let rows = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    let mut changed = tx.prepare("UPDATE stickers SET data = ?2 WHERE rowid = ?1")?;
    let mut starred = tx.prepare("INSERT OR IGNORE INTO starred_copies(sticker, account) VALUES(?1, ?2)")?;
    for (row, data) in rows {
        let mut sticker: Value = serde_json::from_str(&data)?;
        if ["accounts", "mirrored_accounts"].iter().any(|name| sticker[*name].as_array().is_some_and(|all| !all.is_empty())) {
            continue;
        }
        let lists = |name: &str, network: &str| sticker[name].as_array().is_some_and(|all| all.iter().any(|n| n == network));
        let (mut held, mut copied) = (Vec::new(), Vec::new());
        for (account, network, owed) in &accounts {
            let (holds, copy) = (lists("networks", network), lists("mirrored", network));
            // With nobody else there, it is the one the copies were made for.
            let lacks = *owed && copy && accounts.iter().any(|(_, other, owed)| other == network && !owed);
            if !lacks {
                held.extend(holds.then_some(account.as_str()));
                copied.extend(copy.then_some(account.as_str()));
                if copy && network == "whatsapp" {
                    starred.execute(params![sticker["id"].as_str(), account])?;
                }
            }
        }
        if !held.is_empty() || !copied.is_empty() {
            let (held, copied) = (Value::from(held), Value::from(copied));
            (sticker["accounts"], sticker["mirrored_accounts"]) = (held, copied);
            changed.execute(params![row, sticker.to_string()])?;
        }
    }
    tx.execute("DELETE FROM secrets WHERE key = ?1", [OWED])?;
    Ok(())
}

/// Packs of stickers as things of their own: what is in each, who has it, and
/// what the user wants of it on each network and in the panel. Of a pack that
/// was imported there has only been its name, with each of its stickers. Those
/// of a network are told by their accounts again.
fn packs_of_stickers(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS packs(
             id TEXT PRIMARY KEY, data TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0,
             -- Where the user put it: nothing is its fixed folder.
             folder TEXT,
             -- No account has it any more.
             gone INTEGER NOT NULL DEFAULT 0);
         -- The stickers of each, also those that are not in the library.
         CREATE TABLE IF NOT EXISTS pack_stickers(
             pack TEXT NOT NULL, sticker TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(pack, sticker)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS pack_stickers_by_sticker ON pack_stickers(sticker);
         -- The accounts that told of it, and whether it is theirs or was only
         -- looked at.
         CREATE TABLE IF NOT EXISTS pack_accounts(
             pack TEXT NOT NULL, account TEXT NOT NULL, has INTEGER NOT NULL,
             PRIMARY KEY(pack, account)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS pack_on(
             pack TEXT NOT NULL, network TEXT NOT NULL,
             -- 'working': something is still to be done there.
             state TEXT NOT NULL,
             -- The last word of the user: nothing was said, 1 on, 0 off.
             wanted INTEGER,
             count INTEGER NOT NULL DEFAULT 0, reason TEXT,
             -- The copies that were made of it as a pack, and who has them.
             remote TEXT NOT NULL DEFAULT '[]', account TEXT,
             -- When it was copied, and whether it is another one since then.
             made INTEGER NOT NULL DEFAULT 0, stale INTEGER NOT NULL DEFAULT 0,
             -- The order in which things were asked for.
             turn INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(pack, network));
         -- The stickers that the user put on a network one by one.
         CREATE TABLE IF NOT EXISTS filed_stickers(
             sticker TEXT NOT NULL, network TEXT NOT NULL, PRIMARY KEY(sticker, network)) WITHOUT ROWID;
         -- The folders of the user.
         CREATE TABLE IF NOT EXISTS sticker_folders(
             n INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0)",
    )?;
    let mut rows = tx.prepare("SELECT rowid, data FROM stickers WHERE json_valid(data) ORDER BY rowid")?;
    let rows = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
    let mut changed = tx.prepare("UPDATE stickers SET data = ?2 WHERE rowid = ?1")?;
    let mut made: Vec<(String, String, u32)> = Vec::new();
    for (row, data) in rows {
        let mut sticker: Value = serde_json::from_str(&data)?;
        let copied = |network: &Value| sticker["mirrored"].as_array().is_some_and(|all| all.contains(network));
        // One that a network has, and not as a copy, is of a pack of that, unless
        // it is WhatsApp: that has none, and the user saved it there.
        let is_theirs = sticker["networks"].as_array().is_some_and(|all| !all.iter().all(|n| n == "whatsapp" || copied(n)));
        let title = sticker["pack"].as_str().map(str::trim).filter(|title| !title.is_empty()).map(str::to_string);
        let (Some(title), Some(id)) = (title, sticker["id"].as_str().map(str::to_string)) else { continue };
        if is_theirs || sticker["pack_id"].is_string() {
            continue;
        }
        let at = made.iter().position(|(_, known, _)| *known == title).unwrap_or_else(|| {
            let pack = packs::local_id(&title, |id| made.iter().any(|(known, ..)| known == id));
            made.push((pack, title.clone(), 0));
            made.len() - 1
        });
        let (pack, _, count) = &mut made[at];
        tx.execute("INSERT OR IGNORE INTO pack_stickers(pack, sticker, position) VALUES(?1, ?2, ?3)", params![*pack, id, *count])?;
        (sticker["pack_id"], sticker["position"]) = (Value::from(pack.as_str()), Value::from(*count));
        changed.execute(params![row, sticker.to_string()])?;
        *count += 1;
    }
    for (at, (pack, title, _)) in made.iter().enumerate() {
        let data = serde_json::json!({ "id": pack, "title": title, "position": at, "kind": "stickers" });
        tx.execute("INSERT OR IGNORE INTO packs(id, data, position) VALUES(?1, ?2, ?3)", params![pack, data.to_string(), at as i64])?;
    }
    Ok(())
}

pub fn has_column(db: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut found = false;
    db.pragma(None, "table_info", table, |row| {
        found |= row.get::<_, String>(1)? == column;
        Ok(())
    })?;
    Ok(found)
}

fn version(db: &Connection) -> Result<usize> {
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(usize::try_from(version)?)
}

/// Gives a database that was just opened the shape of this version. `path` is
/// its file, or nothing for one in memory.
pub fn prepare(db: &mut Connection, path: Option<&Path>) -> Result<()> {
    climb(db, path, STEPS)
}

fn climb(db: &mut Connection, path: Option<&Path>, steps: &[Step]) -> Result<()> {
    let from = version(db)?;
    if from > steps.len() {
        bail!("this database was written by a newer version of the service");
    }
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "synchronous", "NORMAL")?;
    // Left by a start that ended while it was being written.
    if let Some(path) = path {
        remove(&part_of(path));
    }
    if from == steps.len() {
        return Ok(());
    }
    let is_new = db.query_row("SELECT 1 FROM sqlite_master WHERE name = 'messages'", [], |_| Ok(())).optional()?.is_none();
    if from == 0
        && !is_new
        && let Some(path) = path
        && let Err(e) = keep_copy(db, path)
    {
        // The steps delete nothing: they go on without it.
        log::warn!("[store] no copy of the database was made: {e:#}");
        remove(&part_of(path));
    }
    let upgrade = |db: &mut Connection| -> Result<()> {
        let tx = db.transaction()?;
        tx.execute_batch(FIRST)?;
        for step in &steps[from..] {
            step(&tx)?;
        }
        if let Some(made) = path.and_then(|path| made(&copy_of(path)))
            && meta(&tx, COPY_MADE)?.is_none()
        {
            set_meta(&tx, COPY_MADE, &made.to_string())?;
        }
        tx.pragma_update(None, "user_version", steps.len() as i64)?;
        tx.commit()?;
        Ok(())
    };
    upgrade(db).context("upgrading the database")?;
    if !is_new {
        log::info!("[store] the database went from version {from} to {}", steps.len());
    }
    Ok(())
}

/// Where the database is kept as the earlier version left it.
fn copy_of(path: &Path) -> PathBuf {
    path.with_added_extension("before-networks")
}

/// The same while it is being written.
fn part_of(path: &Path) -> PathBuf {
    copy_of(path).with_added_extension("part")
}

fn remove(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => {
            log::warn!("[store] removing {}: {e}", path.display());
            false
        }
    }
}

/// When a file was written, in milliseconds.
fn made(path: &Path) -> Option<i64> {
    let written = std::fs::metadata(path).ok()?.modified().ok()?;
    let since = written.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// Keeps the database as the earlier version left it, for whoever goes back
/// to that version. Not its secrets: a session kept twice is one too many.
fn keep_copy(db: &Connection, path: &Path) -> Result<()> {
    let copy = copy_of(path);
    if copy.exists() {
        return Ok(());
    }
    let part = part_of(path);
    // Nobody else can read it, from its first byte on. SQLite takes an empty
    // file for a new one.
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    let name = part.to_str().context("the folder's name is not text")?;
    // Not a copy of the file, which would lack what is still in the log.
    db.execute("VACUUM INTO ?1", [name])?;
    let poorer = Connection::open(&part)?;
    // No journal: it would hold the secrets, and a copy that is cut short
    // is thrown away.
    poorer.pragma_update(None, "journal_mode", "OFF")?;
    poorer.execute_batch("DELETE FROM secrets; VACUUM;")?;
    poorer.close().map_err(|(_, e)| e)?;
    std::fs::rename(&part, &copy)?;
    log::info!(
        "[store] the database is kept as it was in {}, without its sessions: an earlier version started with it asks to sign in again",
        copy.display()
    );
    Ok(())
}

/// Removes the copy of the database the upgrade kept.
pub fn drop_copy(db: &Connection, path: &Path) -> Result<()> {
    if remove(&copy_of(path)) {
        log::info!("[store] the copy of the database from before the upgrade is gone");
    }
    db.execute("DELETE FROM meta WHERE key = ?1", params![COPY_MADE])?;
    Ok(())
}

/// Removes that copy once it has served its time: a week after it was made,
/// and not before what earlier versions stored was put right.
pub fn drop_old_copy(db: &Connection, path: &Path, now: i64) -> Result<()> {
    let Some(made) = meta(db, COPY_MADE)? else { return Ok(()) };
    if meta(db, REPAIRED)?.is_some() && made.parse::<i64>().is_ok_and(|made| now - made >= COPY_AGE) {
        drop_copy(db, path)?;
    }
    Ok(())
}

pub fn meta(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0)).optional()?)
}

pub fn set_meta(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2", params![key, value])?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::store::Store;
    use crate::stickers::tests::{Folder, folder};

    const SECRET: &str = "a-session-key-nobody-else-may-have";

    /// A database as 0.1.0 made it, with an account, two chats, messages, a
    /// sticker and a secret.
    pub(crate) fn old_database(folder: &Folder) -> PathBuf {
        let path = folder.join("confluence.db");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        db.execute_batch(FIRST).unwrap();
        db.execute_batch(&format!(
            r#"INSERT INTO accounts VALUES('demo-1', 'demo', 'demo@localhost', 'Demo');
            INSERT INTO chats VALUES('demo-1', 'ana', 20,
                '{{"account":"demo-1","id":"ana","name":"Ana","kind":"direct","last_ts":20,"preview":"m3"}}');
            INSERT INTO chats VALUES('demo-1', 'luis', 5,
                '{{"account":"demo-1","id":"luis","name":"Luis","kind":"direct","last_ts":5}}');
            INSERT INTO stickers VALUES('s1', 0, '{{"id":"s1","path":"/s1.webp"}}');
            INSERT INTO secrets VALUES('demo-1', 'session', '{SECRET}');"#
        ))
        .unwrap();
        for (id, ts) in [("m1", 10), ("m2", 20), ("m3", 20)] {
            let data = format!(
                r#"{{"account":"demo-1","chat":"ana","id":"{id}","sender":"ana","sender_name":"Ana","outgoing":false,
                    "ts":{ts},"content":{{"type":"text","body":"{id}"}}}}"#
            );
            db.execute("INSERT INTO messages VALUES('demo-1', 'ana', ?1, ?2, ?3)", params![id, ts, data]).unwrap();
        }
        path
    }

    fn holds(file: &Path, text: &str) -> bool {
        std::fs::read(file).unwrap().windows(text.len()).any(|w| w == text.as_bytes())
    }

    fn check_rows(store: &Store) {
        assert_eq!(store.accounts().unwrap()[0].label, "demo@localhost");
        assert_eq!(store.chats(None).unwrap().iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["ana", "luis"]);
        let (page, more) = store.messages("demo-1", "ana", None, 1).unwrap();
        assert_eq!(page.iter().map(|m| (m.id.as_str(), m.order)).collect::<Vec<_>>(), [("m2", 0), ("m3", 0)]);
        assert!(more);
        assert_eq!(store.stickers().unwrap().len(), 1);
        assert_eq!(store.secret("demo-1", "session").unwrap().as_deref(), Some(SECRET));
    }

    #[test]
    fn a_database_of_0_1_0_opens_and_keeps_its_rows() {
        let dir = folder("old-database");
        let path = old_database(&dir);
        let store = Store::open(&path).unwrap();
        check_rows(&store);
        drop(store);
        let db = Connection::open(&path).unwrap();
        assert_eq!(version(&db).unwrap(), STEPS.len());
        assert!(has_column(&db, "messages", "ord").unwrap());
        assert!(copy_of(&path).is_file());
        assert!(meta(&db, COPY_MADE).unwrap().unwrap().parse::<i64>().unwrap() > 1_700_000_000_000);
    }

    #[test]
    fn opening_twice_changes_nothing() {
        let dir = folder("open-twice");
        let path = old_database(&dir);
        drop(Store::open(&path).unwrap());
        let shape = |path: &Path| -> Vec<String> {
            let db = Connection::open(path).unwrap();
            let mut st = db.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL UNION ALL SELECT key || value FROM meta").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        let before = (shape(&path), std::fs::metadata(copy_of(&path)).unwrap().modified().unwrap());
        // What a start that was cut short left behind goes away.
        std::fs::write(part_of(&path), "half").unwrap();
        check_rows(&Store::open(&path).unwrap());
        assert_eq!((shape(&path), std::fs::metadata(copy_of(&path)).unwrap().modified().unwrap()), before);
        assert!(!part_of(&path).exists());
    }

    #[test]
    fn a_new_database_needs_no_copy() {
        let dir = folder("new-database");
        let path = dir.join("confluence.db");
        let store = Store::open(&path).unwrap();
        assert!(store.accounts().unwrap().is_empty() && !copy_of(&path).exists());
    }

    #[test]
    fn a_newer_database_is_refused() {
        let dir = folder("newer-database");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", STEPS.len() as i64 + 1).unwrap();
        let error = Store::open(&path).err().unwrap();
        assert_eq!(format!("{error:#}"), "this database was written by a newer version of the service");
        // Nothing was touched.
        assert!(!has_column(&db, "messages", "ord").unwrap() && !copy_of(&path).exists());
    }

    #[test]
    fn a_failed_step_leaves_version_0() {
        let dir = folder("failed-step");
        let path = old_database(&dir);
        let mut db = Connection::open(&path).unwrap();
        let fails: Step = |tx| {
            tx.execute("DELETE FROM messages", [])?;
            bail!("no")
        };
        let error = climb(&mut db, Some(&path), &[order_within_one_time, fails]).unwrap_err();
        assert_eq!(format!("{error:#}"), "upgrading the database: no");
        assert_eq!(version(&db).unwrap(), 0);
        assert!(!has_column(&db, "messages", "ord").unwrap());
        drop(db);
        // The next start goes through all of it.
        check_rows(&Store::open(&path).unwrap());
        // A table of another shape under a new name stops it as well.
        let dir = folder("other-table");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE meta(other TEXT)").unwrap();
        assert!(Store::open(&path).is_err());
        assert!(version(&db).unwrap() == 0 && !has_column(&db, "messages", "ord").unwrap());
    }

    #[test]
    fn a_step_added_later_runs_alone() {
        let dir = folder("later-step");
        let path = old_database(&dir);
        drop(Store::open(&path).unwrap());
        drop_copy(&Connection::open(&path).unwrap(), &path).unwrap();
        let mut db = Connection::open(&path).unwrap();
        let not_again: Step = |_| bail!("this step was done");
        let later: Step = |tx| set_meta(tx, "later", "1");
        let mut steps = vec![not_again; STEPS.len()];
        steps.push(later);
        climb(&mut db, Some(&path), &steps).unwrap();
        assert_eq!((version(&db).unwrap(), meta(&db, "later").unwrap().as_deref()), (STEPS.len() + 1, Some("1")));
        // The copy is of what 0.1.0 left, not of what came later.
        assert!(!copy_of(&path).exists());
    }

    #[test]
    fn migration_marks_old_incoming_voice_as_played_once() {
        let dir = folder("listened");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        let add = |id: &str, kind: &str, outgoing: bool| {
            let data = format!(
                r#"{{"account":"demo-1","chat":"luis","id":"{id}","sender":"luis","sender_name":"Luis","outgoing":{outgoing},
                    "ts":30,"content":{{"type":"media","kind":"{kind}","mime":"x/y","caption":"¿Qué tal? 🙂","size":12345678901}}}}"#
            );
            db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', 'luis', ?1, 30, ?2)", params![id, data]).unwrap();
        };
        for (id, kind, outgoing) in
            [("voice", "voice", false), ("song", "audio", false), ("mine", "voice", true), ("photo", "image", false)]
        {
            add(id, kind, outgoing);
        }
        // Something that is not a message does not stop it.
        db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', 'luis', 'broken', 31, '{')", []).unwrap();
        let played = |store: &Store, id: &str| store.message("demo-1", "luis", id).unwrap().unwrap().played;
        let store = Store::open(&path).unwrap();
        assert_eq!(["voice", "song", "mine", "photo"].map(|id| played(&store, id)), [true, true, false, false]);
        assert!(!store.message("demo-1", "ana", "m1").unwrap().unwrap().played);
        // Nothing else of the message changed.
        let confluence_core::model::Content::Media(media) = store.message("demo-1", "luis", "voice").unwrap().unwrap().content else { panic!() };
        assert_eq!((media.caption.as_deref(), media.size), (Some("¿Qué tal? 🙂"), Some(12_345_678_901)));
        drop(store);
        // What arrives from then on is new until it is listened to.
        add("later", "voice", false);
        assert!(!played(&Store::open(&path).unwrap(), "later"));
    }

    #[test]
    fn chats_of_an_old_database_know_how_their_last_message_went() {
        use confluence_core::model::{Chat, Delivery};

        let dir = folder("last-of-old");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        let add = |chat: &str, id: &str, ts: i64, outgoing: bool, status: &str| {
            let data = format!(
                r#"{{"account":"demo-1","chat":"{chat}","id":"{id}","sender":"x","sender_name":"X","outgoing":{outgoing},
                    "ts":{ts},"content":{{"type":"text","body":"{id}"}},"status":"{status}"}}"#
            );
            db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', ?1, ?2, ?3, ?4)", params![chat, id, ts, data]).unwrap();
        };
        let chat = |id: &str, data: &str| {
            db.execute("INSERT INTO chats VALUES('demo-1', ?1, 1, ?2)", params![id, data]).unwrap();
        };
        // The user spoke last, though not at the end of the table.
        add("luis", "mine", 5, true, "read");
        add("luis", "hers", 4, false, "sent");
        db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', 'luis', 'broken', 6, '{')", []).unwrap();
        // Of two of one time the one stored last counts.
        chat("eva", r#"{"account":"demo-1","id":"eva","name":"Eva","kind":"direct","last_ts":9,"unread":2,"preview":"Two — 🙂"}"#);
        add("eva", "one", 9, false, "sent");
        add("eva", "two", 9, true, "delivered");
        chat("max", r#"{"account":"demo-1","id":"max","name":"Max","kind":"direct","last_ts":9}"#);
        add("max", "one", 9, true, "read");
        add("max", "two", 9, false, "sent");
        chat("empty", r#"{"account":"demo-1","id":"empty","name":"Empty","kind":"direct","last_ts":0}"#);
        chat("broken", "{");
        add("broken", "m", 9, true, "read");

        let store = Store::open(&path).unwrap();
        let find = |id: &str| store.chat("demo-1", id).unwrap().unwrap();
        let last = |id: &str| (find(id).last_outgoing, find(id).last_status);
        assert_eq!(last("luis"), (true, Delivery::Read));
        assert_eq!(last("eva"), (true, Delivery::Delivered));
        for id in ["ana", "max", "empty"] {
            assert_eq!(last(id), (false, Delivery::Sent), "{id}");
        }
        // Nothing else of the chat changed.
        let before: Chat = serde_json::from_str(
            r#"{"account":"demo-1","id":"eva","name":"Eva","kind":"direct","last_ts":9,"unread":2,"preview":"Two — 🙂"}"#,
        )
        .unwrap();
        assert_eq!(find("eva"), Chat { last_outgoing: true, last_status: Delivery::Delivered, ..before });
    }

    #[test]
    fn the_copy_has_no_secrets() {
        let dir = folder("copy");
        let path = old_database(&dir);
        assert!(holds(&path, SECRET));
        drop(Store::open(&path).unwrap());
        let copy = copy_of(&path);
        assert!(!holds(&copy, SECRET));
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        // It is alone, and a database of the earlier version otherwise.
        let files = std::fs::read_dir(&*dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        assert_eq!(files.filter(|name| name.contains("before-networks")).collect::<Vec<_>>(), ["confluence.db.before-networks"]);
        let db = Connection::open(&copy).unwrap();
        assert_eq!(version(&db).unwrap(), 0);
        let count = |table: &str| db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(["accounts", "chats", "messages", "stickers", "secrets"].map(count), [1, 2, 3, 1, 0]);
    }

    #[test]
    fn the_copy_goes_after_a_week() {
        let dir = folder("copy-age");
        let path = old_database(&dir);
        drop(Store::open(&path).unwrap());
        let db = Connection::open(&path).unwrap();
        let made: i64 = meta(&db, COPY_MADE).unwrap().unwrap().parse().unwrap();
        let there = |now: i64| {
            drop_old_copy(&db, &path, now).unwrap();
            copy_of(&path).exists()
        };
        // Not while there is something left to put right.
        assert!(there(made + COPY_AGE));
        set_meta(&db, REPAIRED, "1").unwrap();
        assert!(there(made + COPY_AGE - 1));
        assert!(!there(made + COPY_AGE));
        assert!(meta(&db, COPY_MADE).unwrap().is_none());
        // Each start looks.
        std::fs::write(copy_of(&path), "").unwrap();
        set_meta(&db, COPY_MADE, "1000").unwrap();
        drop(db);
        drop(Store::open(&path).unwrap());
        assert!(!copy_of(&path).exists());
    }

    #[test]
    fn backfill_reads_the_old_json() {
        let dir = folder("backfill");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        let chat = |id: &str, more: &str| {
            let data = format!(r#"{{"account":"demo-1","id":"{id}","name":"Ñandú {id}","kind":"group","last_ts":3{more}}}"#);
            db.execute("INSERT INTO chats VALUES('demo-1', ?1, 3, ?2)", params![id, data]).unwrap();
        };
        chat("all", r#","archived":true,"pinned":true,"unread":4,"marked_unread":true,"muted":true,"muted_until":77"#);
        chat("ever", r#","muted":true"#);
        chat("none", r#","muted":false,"muted_until":77"#);
        db.execute("INSERT INTO chats VALUES('demo-1', 'broken', 3, '{')", []).unwrap();
        let message = |id: &str, more: &str| {
            let data = format!(
                r#"{{"account":"demo-1","chat":"all","id":"{id}","sender":"x","sender_name":"X","outgoing":false,"ts":3,
                    "content":{{"type":"text","body":"x"}}{more}}}"#
            );
            db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', 'all', ?1, 3, ?2)", params![id, data]).unwrap();
        };
        message("answer", r#","reply_to":"plain""#);
        message("plain", r#","reply_to":null"#);
        message("rest", r#","album":"al","starred":true,"pinned":true,"expires":99"#);
        db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('demo-1', 'all', 'broken', 3, '{')", []).unwrap();
        drop(Store::open(&path).unwrap());

        let text = |sql: &str| -> String { db.query_row(sql, [], |r| r.get(0)).unwrap() };
        let of_chat = |id: &str| {
            text(&format!("SELECT concat_ws(' ', archived, pinned, unread, marked_unread, quote(muted_until), name) FROM chats WHERE id = '{id}'"))
        };
        assert_eq!(of_chat("all"), "1 1 4 1 77 nandu all");
        assert_eq!(of_chat("ever"), "0 0 0 0 0 nandu ever");
        assert_eq!(of_chat("none"), "0 0 0 0 NULL nandu none");
        assert_eq!(of_chat("broken").trim(), "0 0 0 0 NULL");
        let of_message = |id: &str| {
            text(&format!("SELECT concat_ws(' ', quote(reply_to), quote(album), starred, pinned, quote(expires)) FROM messages WHERE id = '{id}'"))
        };
        assert_eq!(of_message("answer"), "'plain' NULL 0 0 NULL");
        assert_eq!(of_message("plain"), "NULL NULL 0 0 NULL");
        assert_eq!(of_message("rest"), "NULL 'al' 1 1 99");
        assert_eq!(of_message("broken"), "NULL NULL 0 0 NULL");
        // Another run of the step finds everything there and leaves it so.
        let mut db = db;
        let tx = db.transaction().unwrap();
        one_row_for_one_message(&tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(db.query_row("SELECT reply_to FROM messages WHERE id = 'answer'", [], |r| r.get::<_, String>(0)).unwrap(), "plain");
    }

    #[test]
    fn stickers_of_a_network_are_of_each_of_its_accounts() {
        let dir = folder("sticker-accounts");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            r#"INSERT INTO accounts VALUES('demo-2', 'demo', '', NULL), ('whatsapp-1', 'whatsapp', '', NULL);
            INSERT INTO secrets VALUES('demo-2', 'sticker-copies-owed', '1'), ('whatsapp-1', 'sticker-copies-owed', '1');
            INSERT INTO stickers VALUES('own', 0, '{"id":"own","path":"/own.webp","networks":["demo"]}');
            INSERT INTO stickers VALUES('copy', 7,
                '{"id":"copy","path":"/copy.webp","networks":["matrix","demo","whatsapp"],"mirrored":["demo","whatsapp"],"favorite":true}');
            INSERT INTO stickers VALUES('broken', 0, 'not a sticker');"#,
        )
        .unwrap();
        drop(db);
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let check = || {
            let store = Store::open(&path).unwrap();
            let sticker = |id: &str| store.sticker(id).unwrap().unwrap();
            // Copied when the second account was not there: only that is known
            // of it. The one of WhatsApp was the only one that can have it.
            let copy = sticker("copy");
            assert_eq!((copy.accounts, copy.mirrored_accounts), (ids(&["demo-1", "whatsapp-1"]), ids(&["demo-1", "whatsapp-1"])));
            assert_eq!((copy.networks.len(), copy.mirrored.len(), copy.last_used, copy.favorite), (3, 2, 0, true));
            let own = sticker("own");
            assert_eq!((own.accounts, own.mirrored_accounts), (ids(&["demo-1", "demo-2"]), ids(&[])));
            assert!(sticker("s1").accounts.is_empty());
            assert!(store.secret("demo-2", "sticker-copies-owed").unwrap().is_none());
            assert_eq!(store.secret("demo-1", "session").unwrap().as_deref(), Some(SECRET));
            assert!(store.accounts().unwrap().iter().all(|a| a.copies_apart.is_none()) && store.removals(None).unwrap().is_empty());
            // Only there a copy was a favourite like any other.
            let starred = ["demo-1", "demo-2", "whatsapp-1"].map(|account| store.is_starred_copy("copy", account).unwrap());
            assert!(starred == [false, false, true] && !store.is_starred_copy("own", "whatsapp-1").unwrap());
        };
        check();
        // Another run of the step finds everything there and leaves it so.
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        stickers_of_each_account(&tx).unwrap();
        tx.commit().unwrap();
        drop(db);
        check();
        let store = Store::open(&path).unwrap();
        store.delete_account("whatsapp-1").unwrap();
        assert!(!store.is_starred_copy("copy", "whatsapp-1").unwrap());
    }

    #[test]
    fn imported_stickers_are_in_packs() {
        let dir = folder("imported-packs");
        let path = old_database(&dir);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            r#"INSERT INTO stickers VALUES('a', 0, '{"id":"a","path":"/a.webp","pack":"Día de campo"}');
            INSERT INTO stickers VALUES('b', 9,
                '{"id":"b","path":"/b.webp","pack":"Día de campo","favorite":true,"networks":["demo"],"mirrored":["demo"]}');
            INSERT INTO stickers VALUES('c', 0, '{"id":"c","path":"/c.webp","pack":" día  de campo!"}');
            INSERT INTO stickers VALUES('saved', 0, '{"id":"saved","path":"/s.webp","pack":"Día de campo","networks":["whatsapp"]}');
            INSERT INTO stickers VALUES('theirs', 0, '{"id":"theirs","path":"/t.webp","pack":"Cats","networks":["telegram","whatsapp"]}');
            INSERT INTO stickers VALUES('empty', 0, '{"id":"empty","path":"/e.webp","pack":" "}');
            INSERT INTO stickers VALUES('broken', 0, 'not a sticker'), ('number', 0, '3');"#,
        )
        .unwrap();
        drop(db);
        let check = || {
            let store = Store::open(&path).unwrap();
            let packs = store.packs().unwrap();
            let shown: Vec<_> = packs.iter().map(|p| (p.pack.id.as_str(), p.pack.title.as_str(), p.pack.position, p.folder.is_none())).collect();
            assert_eq!(shown, [("local:día-de-campo", "Día de campo", 0, true), ("local:día-de-campo-2", "día  de campo!", 1, true)]);
            assert!(packs.iter().all(|p| p.pack.kind == "stickers" && p.pack.origin.is_none() && !p.gone));
            let of = |id: &str| store.sticker(id).unwrap().map(|s| (s.pack_id, s.position));
            assert_eq!(of("a"), Some((Some("local:día-de-campo".into()), 0)));
            assert_eq!(of("b"), Some((Some("local:día-de-campo".into()), 1)));
            assert_eq!(of("c"), Some((Some("local:día-de-campo-2".into()), 0)));
            // Saved on WhatsApp by hand, it is of its pack all the same.
            assert_eq!(of("saved"), Some((Some("local:día-de-campo".into()), 2)));
            // Its account tells of that one again.
            assert_eq!((of("theirs"), of("empty"), of("s1")), (Some((None, 0)), Some((None, 0)), Some((None, 0))));
            assert_eq!(store.members(None).unwrap().len(), 4);
            // The rest of a sticker is as it was.
            let b = store.sticker("b").unwrap().unwrap();
            assert!(b.favorite && b.path == "/b.webp" && b.mirrored == [confluence_core::model::Protocol::Demo]);
            assert!(store.packs_on(None).unwrap().is_empty() && store.sticker_folders().unwrap().is_empty());
        };
        check();
        // Another run of the step finds everything there and leaves it so.
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        packs_of_stickers(&tx).unwrap();
        tx.commit().unwrap();
        drop(db);
        check();
    }
}
