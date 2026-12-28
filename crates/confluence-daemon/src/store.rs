//! The daemon's database: accounts, chats, message history and small secrets.
//!
//! Chats and messages are kept as JSON next to the few columns queries need,
//! so the model can grow without migrations.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use rusqlite::{Connection, OptionalExtension, Rows, ToSql, params};
use confluence_core::model::*;

use crate::fold::fold;
use crate::outbox::{Part, Row};
use crate::schema;

/// What the id of a message that was made here begins with, until its network
/// gives it one.
pub const LOCAL: &str = "local-";

/// The same of a column with ids, found by the index: `.` comes after `-`.
macro_rules! is_local {
    ($column:literal) => {
        concat!("(", $column, " >= 'local-' AND ", $column, " < 'local.')")
    };
}

/// A chat that is counted by itself: a topic is counted with its forum.
const NO_TOPIC: &str = "CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.shape'), '') != 'topic' END";

/// Answers to a message keep pointing at it when it gets another id. It runs
/// with every message that is sent: `messages_reply` finds them.
const FOLLOW: &str = "UPDATE messages SET data = json_set(data, '$.reply_to', ?4), reply_to = ?4
     WHERE account = ?1 AND chat = ?2 AND reply_to = ?3";

pub struct Store {
    db: Connection,
    /// Its file; none for one in memory.
    path: Option<PathBuf>,
}

/// An account as stored: the live state is not persisted.
pub struct StoredAccount {
    pub id: String,
    pub protocol: Protocol,
    pub label: String,
    pub display_name: Option<String>,
    /// What it could do and how far, and its chat with itself, as its backend
    /// said last.
    pub caps: Vec<String>,
    pub limits: AccountLimits,
    pub saved_chat: Option<String>,
    /// `Features::copies_apart` as its backend said last; nothing when none
    /// ever did.
    pub copies_apart: Option<bool>,
}

/// A pack of stickers as it is kept.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct StoredPack {
    /// As it was told, so that `folder` and `have` are what its account says
    /// of them, and `on` is empty.
    pub pack: StickerPack,
    /// The folder the user put it in.
    pub folder: Option<String>,
    /// No account has it any more.
    pub gone: bool,
}

/// How a pack is on a network, and how the user wants it there.
#[derive(Clone, PartialEq, Debug)]
pub struct PackOn {
    pub pack: String,
    pub network: Protocol,
    /// `Working`: something is still to be done there, and nothing else.
    pub state: PackState,
    /// The last word of the user, when there was one.
    pub wanted: Option<bool>,
    pub count: u32,
    pub reason: Option<String>,
    /// The copies that were made of it as a pack, by their ids there.
    pub remote: Vec<String>,
    /// The account that has them.
    pub account: Option<String>,
    /// When it was copied, and whether it is another one since then.
    pub made: Timestamp,
    pub stale: bool,
    /// Whose turn it is: what was asked for first has the lowest.
    pub turn: i64,
}

impl PackOn {
    /// Nothing is there and nobody said anything about it.
    pub fn new(pack: &str, network: Protocol) -> Self {
        PackOn {
            pack: pack.to_string(),
            network,
            state: PackState::Absent,
            wanted: None,
            count: 0,
            reason: None,
            remote: Vec::new(),
            account: None,
            made: 0,
            stale: false,
            turn: 0,
        }
    }
}

/// A sticker in a pack.
#[derive(Clone, PartialEq, Debug)]
pub struct Member {
    pub pack: String,
    pub sticker: String,
    pub position: u32,
}

/// A sticker that is still to be taken off an account.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Removal {
    pub sticker: String,
    pub account: String,
    pub network: Protocol,
    /// The file, which names the sticker to its network. It stays until then,
    /// also when the sticker has left the library.
    pub path: String,
    /// The copy that was made there is to go.
    pub copy: bool,
    /// The favourite is to go.
    pub favorite: bool,
    /// Only because the user wants all copies gone, which ends when the sticker
    /// sync is turned on again.
    pub undo: bool,
}

/// Where a page of a list that goes back in time begins: at the messages before
/// this time and, with an id, also those of this very time whose ids sort before
/// that one. Several messages may share a time.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Before {
    pub ts: Timestamp,
    pub id: Option<String>,
}

impl Default for Before {
    fn default() -> Self {
        Before { ts: Timestamp::MAX, id: None }
    }
}

/// Reads a place in a list that goes back in time, `<ts>:<id>`, as the page
/// before it gave it.
#[allow(dead_code)]
pub fn parse_cursor(cursor: &str) -> Result<(Timestamp, String)> {
    let place = cursor.split_once(':').and_then(|(ts, id)| Some((ts.parse().ok()?, id.to_string())));
    place.ok_or_else(|| anyhow!("Bad cursor"))
}

/// What became of a message that was to get another id.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Renamed {
    /// It has it, and is where it was.
    Moved,
    /// Another row was there under that id: that one stays and this one is
    /// gone.
    Folded,
    /// No such message. Its name leads to the other id from now on.
    Missing,
}

/// A message that has a file on this device, or had it: it is not looked for
/// here.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MediaFile {
    pub account: String,
    pub chat: String,
    pub id: String,
    pub ts: Timestamp,
    pub kind: MediaKind,
    pub outgoing: bool,
    pub status: Delivery,
    pub path: String,
}

/// A message as it is kept: without what is worked out each time it is handed
/// out, and without which one it took the place of, which is told once.
pub fn for_store(m: &Message) -> Cow<'_, Message> {
    if m.actions.is_empty() && m.edit_until.is_none() && m.delete_until.is_none() && m.replaces.is_none() {
        return Cow::Borrowed(m);
    }
    Cow::Owned(Message { actions: Vec::new(), edit_until: None, delete_until: None, replaces: None, ..m.clone() })
}

/// The same for a chat.
pub fn chat_for_store(c: &Chat) -> Cow<'_, Chat> {
    match &c.replaces {
        Some(_) => Cow::Owned(Chat { replaces: None, ..c.clone() }),
        None => Cow::Borrowed(c),
    }
}

/// A phase as its column says it, which is how it goes to the interfaces.
fn name_of_phase(phase: SendPhase) -> Result<String> {
    let name = serde_json::to_value(phase)?;
    Ok(name.as_str().unwrap_or_default().to_string())
}

/// Reads a row of what is to be sent.
fn row_of(r: &rusqlite::Row) -> Result<Row> {
    let text = |at: usize| -> Result<String> { Ok(r.get(at)?) };
    let origin: Option<String> = r.get(7)?;
    Ok(Row {
        account: r.get(0)?,
        chat: r.get(1)?,
        local_id: r.get(2)?,
        seq: r.get(3)?,
        item: serde_json::from_str(&text(4)?)?,
        options: serde_json::from_str(&text(5)?)?,
        parts: serde_json::from_str::<Vec<Part>>(&text(6)?)?,
        origin: origin.map(|origin| serde_json::from_str(&origin)).transpose()?,
        phase: serde_json::from_value(serde_json::Value::String(text(8)?))?,
        code: r.get(9)?,
        detail: r.get(10)?,
        retry: r.get(11)?,
        attempts: r.get(12)?,
        created: r.get(13)?,
        at: r.get(14)?,
        remote: r.get(15)?,
        done: r.get(16)?,
        forward: r.get(17)?,
        again: r.get(18)?,
    })
}

/// Goes through rows of `data, ts, album` and takes `limit` of them, and then
/// those that belong with the last one: of its time or, right behind it, of its
/// album. Says too whether there are more.
fn page_of(mut rows: Rows, limit: usize) -> Result<(Vec<Message>, bool)> {
    let (mut out, mut taken) = (Vec::new(), 0);
    let mut last: (Timestamp, Option<String>) = Default::default();
    while let Some(row) = rows.next()? {
        let (ts, album): (Timestamp, Option<String>) = (row.get(1)?, row.get(2)?);
        if taken >= limit && ts != last.0 && (album.is_none() || album != last.1) {
            return Ok((out, true));
        }
        if let Ok(m) = serde_json::from_str(row.get_ref(0)?.as_str()?) {
            out.push(m);
        }
        (last, taken) = ((ts, album), taken + 1);
    }
    Ok((out, false))
}

/// What the chat `new` is once everything of `old` was moved into it.
fn joined(old: Chat, new: Option<Chat>, id: &str, prefix: &str) -> Chat {
    let pinned_message = old.pinned_message.clone().map(|m| format!("{prefix}{m}"));
    let Some(new) = new else { return Chat { id: id.into(), pinned_message, replaces: None, ..old } };
    let newest = if old.last_ts > new.last_ts { &old } else { &new };
    let ends = |c: &Chat| c.muted.then(|| c.muted_until.unwrap_or(Timestamp::MAX));
    let muted = ends(&old).max(ends(&new));
    Chat {
        unread: old.unread.saturating_add(new.unread),
        mentions: old.mentions.saturating_add(new.mentions),
        last_ts: newest.last_ts,
        preview: newest.preview.clone(),
        last_outgoing: newest.last_outgoing,
        last_status: newest.last_status,
        muted: muted.is_some(),
        muted_until: muted.filter(|end| *end != Timestamp::MAX),
        muted_here: old.muted_here || new.muted_here,
        pinned: old.pinned || new.pinned,
        archived: old.archived || new.archived,
        marked_unread: old.marked_unread || new.marked_unread,
        keep_media: old.keep_media || new.keep_media,
        locked: old.locked || new.locked,
        transcribe: old.transcribe || new.transcribe,
        draft: new.draft.filter(|d| !d.is_empty()).or(old.draft),
        pinned_message: new.pinned_message.or(pinned_message),
        replaces: None,
        ..new
    }
}

/// A pattern of `LIKE` that no text without `query` in it gets past. The
/// database tells upper from lower case in letters like `é`: anything may
/// stand in the place of those.
fn pattern(query: &str) -> String {
    let mut out = String::from("%");
    for c in query.chars() {
        match c {
            '%' | '_' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii() => out.push(c),
            _ if out.ends_with('%') && !out.ends_with("\\%") => {}
            _ => out.push('%'),
        }
    }
    out.push('%');
    out
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        schema::prepare(&mut db, Some(path))?;
        if let Err(e) = schema::drop_old_copy(&db, path, crate::hub::now_ms()) {
            log::warn!("[store] removing the copy of the database: {e:#}");
        }
        Ok(Store { db, path: Some(path.to_path_buf()) })
    }

    /// Does several things to the database: all of them or, when one fails,
    /// none.
    pub fn together<T>(&self, work: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        if !self.db.is_autocommit() {
            // A part of something larger.
            return work(self);
        }
        let tx = self.db.unchecked_transaction()?;
        let out = work(self)?;
        tx.commit()?;
        Ok(out)
    }

    /// The messages that a query for `data` finds.
    fn found(&self, query: &str, params: &[&dyn ToSql]) -> Result<Vec<Message>> {
        let mut st = self.db.prepare_cached(query)?;
        let mut rows = st.query(params)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.extend(serde_json::from_str::<Message>(row.get_ref(0)?.as_str()?));
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        schema::prepare(&mut db, None).unwrap();
        Store { db, path: None }
    }

    /// The rows that were second copies: the id each had, the one that stayed,
    /// and why.
    #[cfg(test)]
    pub fn kept_aside(&self, account: &str) -> Result<Vec<(String, String, String)>> {
        let mut st = self.db.prepare("SELECT id, kept, why FROM repaired WHERE account=? ORDER BY rowid")?;
        let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Nothing can be written from now on, as with a full disk, or it can again.
    #[cfg(test)]
    pub fn only_read(&self, only: bool) {
        self.db.pragma_update(None, "query_only", only).unwrap();
    }

    /// The tables that hold something of an account.
    #[cfg(test)]
    pub fn tables_with(&self, account: &str) -> Result<Vec<String>> {
        let mut st = self.db.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")?;
        let names: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for name in names {
            let column: Option<String> = self
                .db
                .query_row("SELECT name FROM pragma_table_info(?) WHERE name='account'", [&name], |r| r.get(0))
                .optional()?;
            let column = if name == "accounts" { Some("id".to_string()) } else { column };
            let Some(column) = column else { continue };
            let count = format!("SELECT count(*) FROM \"{name}\" WHERE \"{column}\"=?");
            if self.db.query_row(&count, [account], |r| r.get::<_, i64>(0))? > 0 {
                out.push(name);
            }
        }
        Ok(out)
    }

    /// A fact about the database that is kept in it: how far a job that goes
    /// through it has come, or that it is done.
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        schema::meta(&self.db, key)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        schema::set_meta(&self.db, key, value)
    }

    /// Removes the copy of the database that was kept when it was upgraded.
    /// It holds the messages of every account of that time.
    pub fn drop_copy(&self) -> Result<()> {
        match &self.path {
            Some(path) => schema::drop_copy(&self.db, path),
            None => Ok(()),
        }
    }

    /// The same once it has served its time.
    pub fn drop_old_copy(&self, now: Timestamp) -> Result<()> {
        match &self.path {
            Some(path) => schema::drop_old_copy(&self.db, path, now),
            None => Ok(()),
        }
    }

    pub fn accounts(&self) -> Result<Vec<StoredAccount>> {
        let mut st = self.db.prepare(
            "SELECT id, protocol, label, display_name, saved_chat, caps, limits, copies_apart FROM accounts ORDER BY rowid",
        )?;
        let mut rows = st.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            // An account of a protocol this build does not know is left alone.
            if let Some(protocol) = Protocol::parse(row.get_ref(1)?.as_str()?) {
                out.push(StoredAccount {
                    id: row.get(0)?,
                    protocol,
                    label: row.get(2)?,
                    display_name: row.get(3)?,
                    caps: serde_json::from_str(row.get_ref(5)?.as_str()?).unwrap_or_default(),
                    limits: serde_json::from_str(row.get_ref(6)?.as_str()?).unwrap_or_default(),
                    saved_chat: row.get(4)?,
                    copies_apart: row.get(7)?,
                });
            }
        }
        Ok(out)
    }

    pub fn save_account(&self, a: &Account) -> Result<()> {
        self.db.execute(
            "INSERT INTO accounts(id, protocol, label, display_name) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET label = ?3, display_name = ?4",
            params![a.id, a.protocol.as_str(), a.label, a.display_name],
        )?;
        Ok(())
    }

    /// Keeps what an account can do, so that the interfaces know it before its
    /// backend has connected.
    pub fn save_account_caps(&self, account: &str, caps: &[String], limits: &AccountLimits, saved_chat: Option<&str>) -> Result<()> {
        self.db.execute(
            "UPDATE accounts SET caps = ?2, limits = ?3, saved_chat = ?4 WHERE id = ?1",
            params![account, serde_json::to_string(caps)?, serde_json::to_string(limits)?, saved_chat],
        )?;
        Ok(())
    }

    /// Keeps whether its network tells the copies made there from the
    /// favourites, for the time an account has no backend to be asked.
    pub fn save_copies_apart(&self, account: &str, apart: bool) -> Result<()> {
        self.db.execute("UPDATE accounts SET copies_apart = ?2 WHERE id = ?1", params![account, apart])?;
        Ok(())
    }

    pub fn delete_account(&self, account: &str) -> Result<()> {
        self.together(|s| {
            const TABLES: [&str; 12] = [
                "messages",
                "chats",
                "secrets",
                "aliases",
                "hidden",
                "chat_local",
                "repaired",
                "outbox",
                "sticker_removals",
                "starred_copies",
                "pack_accounts",
                "pack_on",
            ];
            for table in TABLES {
                s.db.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account])?;
            }
            s.db.execute("DELETE FROM accounts WHERE id = ?1", params![account])?;
            Ok(())
        })
    }

    /// Gives what is stored of account `from` to account `into`, the same
    /// person linked anew, and leaves nothing of `from`. A message both have
    /// stays as `into` has it, with the file it may have fetched; a chat both
    /// have is as `from` saw it last. `dirs` are the folders of their files,
    /// each with its last slash: the rows that move name them.
    pub fn join_account(&self, from: &str, into: &str, dirs: (&str, &str)) -> Result<()> {
        self.together(|s| {
            for (table, how) in [("messages", "IGNORE"), ("chats", "REPLACE")] {
                let mut columns = s.db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
                let columns = columns.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let names: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
                let values: Vec<String> = columns
                    .iter()
                    .map(|c| match c.as_str() {
                        "account" => "?2".into(),
                        "data" => {
                            "CASE WHEN json_valid(data) THEN replace(json_set(data, '$.account', ?2), ?3, ?4) ELSE data END".into()
                        }
                        other => format!("\"{other}\""),
                    })
                    .collect();
                s.db.execute(
                    &format!(
                        "INSERT OR {how} INTO {table}({}) SELECT {} FROM {table} WHERE account = ?1",
                        names.join(", "),
                        values.join(", ")
                    ),
                    params![from, into, dirs.0, dirs.1],
                )?;
            }
            // What `into` has of these stands; its network says the rest anew.
            const KEPT: [&str; 7] =
                ["aliases", "hidden", "chat_local", "repaired", "sticker_removals", "starred_copies", "pack_accounts"];
            for table in KEPT {
                s.db.execute(&format!("UPDATE OR IGNORE {table} SET account = ?2 WHERE account = ?1"), params![from, into])?;
            }
            // The session that works is the one of `from`.
            s.db.execute("UPDATE OR REPLACE secrets SET account = ?2 WHERE account = ?1", params![from, into])?;
            s.db.execute("UPDATE pack_on SET account = ?2 WHERE account = ?1", params![from, into])?;
            s.delete_account(from)
        })
    }

    pub fn chats(&self, account: Option<&str>) -> Result<Vec<Chat>> {
        let mut out = Vec::new();
        let mut push = |data: String| {
            if let Ok(chat) = serde_json::from_str::<Chat>(&data) {
                out.push(chat);
            }
        };
        match account {
            Some(a) => {
                let mut st = self.db.prepare("SELECT data FROM chats WHERE account = ?1 ORDER BY last_ts DESC")?;
                for row in st.query_map(params![a], |r| r.get::<_, String>(0))? {
                    push(row?);
                }
            }
            None => {
                let mut st = self.db.prepare("SELECT data FROM chats ORDER BY last_ts DESC")?;
                for row in st.query_map([], |r| r.get::<_, String>(0))? {
                    push(row?);
                }
            }
        }
        Ok(out)
    }

    pub fn chat(&self, account: &str, chat: &str) -> Result<Option<Chat>> {
        let data: Option<String> = self
            .db
            .query_row("SELECT data FROM chats WHERE account = ?1 AND id = ?2", params![account, chat], |r| r.get(0))
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn save_chat(&self, chat: &Chat) -> Result<()> {
        // What lists and counts are asked by stands beside it once more.
        let muted_until = chat.muted.then(|| chat.muted_until.unwrap_or(0));
        self.db
            .prepare_cached(
                "INSERT INTO chats(account, id, last_ts, data, archived, pinned, marked_unread, unread, muted_until, name)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(account, id) DO UPDATE SET last_ts = ?3, data = ?4, archived = ?5, pinned = ?6, marked_unread = ?7,
                     unread = ?8, muted_until = ?9, name = ?10",
            )?
            .execute(params![
                chat.account,
                chat.id,
                chat.last_ts,
                serde_json::to_string(&*chat_for_store(chat))?,
                chat.archived,
                chat.pinned,
                chat.marked_unread,
                chat.unread,
                muted_until,
                fold(&chat.name),
            ])?;
        Ok(())
    }

    /// Up to `limit` chats of an account, or of all, with `folded` in their
    /// name (see `fold`), the one with the newest message first.
    #[allow(dead_code)]
    pub fn find_chats(&self, account: Option<&str>, folded: &str, limit: u32) -> Result<Vec<Chat>> {
        let mut st = self.db.prepare_cached(
            "SELECT data FROM chats WHERE (?1 IS NULL OR account = ?1) AND name LIKE ?2 ESCAPE '\\'
             ORDER BY last_ts DESC, rowid LIMIT ?3",
        )?;
        let mut wanted = String::from("%");
        for c in folded.chars() {
            if matches!(c, '%' | '_' | '\\') {
                wanted.push('\\');
            }
            wanted.push(c);
        }
        wanted.push('%');
        let rows = st.query_map(params![account, wanted, limit], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.iter().filter_map(|data| serde_json::from_str(data).ok()).collect())
    }

    /// The chats with something unread, or marked so: the account, the chat,
    /// whether it is archived and whether it is muted at `now`. A number for
    /// all of them counts those that are neither. A topic is not among them,
    /// its forum is, and a locked chat is nowhere.
    #[allow(dead_code)]
    pub fn unread_chats(&self, account: Option<&str>, now: Timestamp) -> Result<Vec<(String, String, bool, bool)>> {
        let mut st = self.db.prepare_cached(&format!(
            "SELECT account, id, archived, muted_until IS NOT NULL AND (muted_until = 0 OR muted_until > ?2) FROM chats
             WHERE (?1 IS NULL OR account = ?1) AND (unread > 0 OR marked_unread) AND {NO_TOPIC}
                 AND CASE WHEN json_valid(data) THEN COALESCE(json_extract(data, '$.locked'), 0) = 0 END
             ORDER BY last_ts DESC, rowid"
        ))?;
        let row = |r: &rusqlite::Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
        Ok(st.query_map(params![account, now], row)?.collect::<rusqlite::Result<_>>()?)
    }

    /// How many chats of an account are pinned in its list. The archived ones
    /// have a list of their own, and so do the topics of a forum.
    pub fn pinned_chats(&self, account: &str) -> Result<u32> {
        let sql = format!("SELECT COUNT(*) FROM chats WHERE account = ?1 AND pinned AND NOT archived AND {NO_TOPIC}");
        Ok(self.db.query_row(&sql, params![account], |r| r.get(0))?)
    }

    /// The newest message of a chat that a notification may tell of.
    pub fn last_told(&self, account: &str, chat: &str) -> Result<Option<Message>> {
        let mut st = self.db.prepare_cached(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 ORDER BY ts DESC, ord DESC, rowid DESC",
        )?;
        let mut rows = st.query(params![account, chat])?;
        while let Some(row) = rows.next()? {
            if let Ok(m) = serde_json::from_str::<Message>(row.get_ref(0)?.as_str()?)
                && !m.outgoing
                && !matches!(m.content, Content::Deleted | Content::Service(_) | Content::Notice { .. })
            {
                return Ok(Some(m));
            }
        }
        Ok(None)
    }

    /// The mutes with an end that are kept on this device alone: the account,
    /// the chat, and when they are over.
    pub fn mutes_kept_here(&self) -> Result<Vec<(String, String, Timestamp)>> {
        let mut st = self.db.prepare(
            "SELECT account, id, json_extract(data, '$.muted_until') FROM chats
             WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.muted_here') = 1
                 AND json_type(data, '$.muted_until') = 'integer' END",
        )?;
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Only the portal metadata is needed on startup, before any account
    /// connects or the outgoing queue resumes. Avoid loading entire chats.
    pub fn whatsapp_portals(&self) -> Result<HashMap<String, HashSet<String>>> {
        let mut st = self.db.prepare(
            "SELECT account, id, json_extract(data,'$.network'), json_extract(data,'$.mirror.network')
             FROM chats WHERE CASE WHEN json_valid(data) THEN
             json_type(data,'$.network') = 'text' OR json_type(data,'$.mirror.network') = 'text' END",
        )?;
        let mut rows = st.query([])?;
        let mut portals: HashMap<String, HashSet<String>> = HashMap::new();
        while let Some(row) = rows.next()? {
            let is_whatsapp = |at| row.get::<_, String>(at).is_ok_and(|id| confluence_core::network::normalize(&id) == "whatsapp");
            if is_whatsapp(2) || is_whatsapp(3) {
                portals.entry(row.get(0)?).or_default().insert(row.get(1)?);
            }
        }
        Ok(portals)
    }

    /// The networks that the chats of each account say they are of.
    pub fn networks(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut st = self.db.prepare(
            "SELECT DISTINCT account, CASE WHEN json_valid(data) THEN json_extract(data, '$.network') END FROM chats",
        )?;
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes a chat with its messages. What was taken off this device in it
    /// stays so when the network brings the chat back.
    pub fn delete_chat(&self, account: &str, chat: &str) -> Result<()> {
        self.together(|s| {
            for table in ["messages", "aliases", "repaired", "outbox"] {
                s.db.execute(&format!("DELETE FROM {table} WHERE account = ?1 AND chat = ?2"), params![account, chat])?;
            }
            s.db.execute("DELETE FROM chats WHERE account = ?1 AND id = ?2", params![account, chat])?;
            Ok(())
        })
    }

    /// Deletes the messages of a chat until that time and returns their ids.
    /// Those that were not sent yet stay and, when that is wanted, the starred
    /// ones too.
    pub fn clear_chat(&self, account: &str, chat: &str, until: Timestamp, keep_starred: bool) -> Result<Vec<String>> {
        self.together(|s| {
            let mut st = s.db.prepare(concat!(
                "DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND ts <= ?3 AND NOT ",
                is_local!("id"),
                " AND NOT (?4 AND starred) RETURNING id",
            ))?;
            let gone =
                st.query_map(params![account, chat, until, keep_starred], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            // Nor does anything of them stay readable elsewhere.
            s.db.execute(
                "DELETE FROM repaired WHERE account = ?1 AND chat = ?2 AND NOT EXISTS(
                     SELECT 1 FROM messages AS m WHERE m.account = ?1 AND m.chat = ?2 AND m.id = kept)",
                params![account, chat],
            )?;
            s.outbox_drop_orphans(account, chat)?;
            Ok(gone)
        })
    }

    /// Until when a chat was cleared on this device; 0 when it was not.
    pub fn cleared_before(&self, account: &str, chat: &str) -> Result<Timestamp> {
        let mut st = self.db.prepare_cached("SELECT cleared_before FROM chat_local WHERE account = ?1 AND chat = ?2")?;
        Ok(st.query_row(params![account, chat], |r| r.get(0)).optional()?.unwrap_or(0))
    }

    pub fn set_cleared_before(&self, account: &str, chat: &str, ts: Timestamp) -> Result<()> {
        self.db.execute(
            "INSERT INTO chat_local(account, chat, cleared_before) VALUES(?1, ?2, ?3)
             ON CONFLICT(account, chat) DO UPDATE SET cleared_before = ?3",
            params![account, chat, ts],
        )?;
        Ok(())
    }

    /// The user is back in a chat: its history may come again. The messages
    /// that were taken off this device one by one may not.
    pub fn reopen(&self, account: &str, chat: &str) -> Result<()> {
        self.db.execute("UPDATE chat_local SET cleared_before = 0 WHERE account = ?1 AND chat = ?2", params![account, chat])?;
        Ok(())
    }

    /// Everything of the chat `old` goes on in `new`, which may be there
    /// already: of a message that both have, that of `new` stays. With a
    /// prefix the ids of `old` say nothing in `new`: they get it, and nothing
    /// can be done to those messages any more. Returns what `new` is then, or
    /// nothing when there was no chat `old`.
    pub fn rename_chat(&self, account: &str, old: &str, new: &str, prefix: Option<&str>) -> Result<Option<Chat>> {
        if old == new {
            return Ok(None);
        }
        self.together(|s| {
            let (was, is) = (s.chat(account, old)?, s.chat(account, new)?);
            if let Some(prefix) = prefix {
                s.set_apart(account, old, prefix)?;
            }
            s.outbox_move(account, old, new, prefix.unwrap_or_default())?;
            // Replies from other chats still find what they answer.
            s.db.execute(
                &format!(
                    "UPDATE messages SET reply_to = ?4 || reply_to,
                         data = json_set(data, '$.reply.chat', ?3, '$.reply_to', ?4 || reply_to)
                     WHERE account = ?1 AND reply_to IS NOT NULL AND NOT {}
                         AND CASE WHEN json_valid(data) THEN json_extract(data, '$.reply.chat') = ?2 END",
                    is_local!("reply_to"),
                ),
                params![account, old, new, prefix.unwrap_or_default()],
            )?;
            let cleared = s.cleared_before(account, old)?.max(s.cleared_before(account, new)?);
            s.db.execute(
                "UPDATE OR IGNORE messages SET chat = ?3,
                     data = CASE WHEN json_valid(data) THEN json_set(data, '$.chat', ?3) ELSE data END
                 WHERE account = ?1 AND chat = ?2",
                params![account, old, new],
            )?;
            for table in ["aliases", "hidden", "repaired"] {
                let sql = format!("UPDATE OR IGNORE {table} SET chat = ?3 WHERE account = ?1 AND chat = ?2");
                s.db.execute(&sql, params![account, old, new])?;
            }
            for table in ["messages", "aliases", "hidden", "chat_local", "repaired"] {
                let left = s.db.execute(&format!("DELETE FROM {table} WHERE account = ?1 AND chat = ?2"), params![account, old])?;
                if left > 0 && table == "messages" {
                    log::info!("[store] {account}: {left} messages of {old} were in {new} already");
                }
            }
            // What one of the two still has was not taken off this device.
            s.db.execute(
                "DELETE FROM hidden WHERE account = ?1 AND chat = ?2
                     AND id IN (SELECT id FROM messages WHERE account = ?1 AND chat = ?2)",
                params![account, new],
            )?;
            // A name that led to a name leads to its end.
            s.db.execute(
                "UPDATE aliases SET id = next.id FROM aliases AS next
                 WHERE aliases.account = ?1 AND aliases.chat = ?2
                     AND next.account = ?1 AND next.chat = ?2 AND next.alias = aliases.id AND next.id <> aliases.alias",
                params![account, new],
            )?;
            if cleared > 0 {
                s.set_cleared_before(account, new, cleared)?;
            }
            let Some(was) = was else { return Ok(None) };
            let chat = joined(was, is, new, prefix.unwrap_or_default());
            s.save_chat(&chat)?;
            s.db.execute("DELETE FROM chats WHERE account = ?1 AND id = ?2", params![account, old])?;
            Ok(Some(chat))
        })
    }

    /// Gives the messages of a chat ids that none of another chat has, and says
    /// that they stay as they are. What was not sent yet has one of its own.
    fn set_apart(&self, account: &str, chat: &str, prefix: &str) -> Result<()> {
        let here = params![account, chat, prefix];
        for sql in [
            concat!(
                "UPDATE messages SET reply_to = ?3 || reply_to, data = json_set(data, '$.reply_to', ?3 || reply_to)
                 WHERE account = ?1 AND chat = ?2 AND reply_to IS NOT NULL AND NOT ",
                is_local!("reply_to"),
                " AND CASE WHEN json_valid(data) THEN json_extract(data, '$.reply.chat') IS NULL END",
            ),
            concat!(
                "UPDATE messages SET album = ?3 || album, data = json_set(data, '$.album', ?3 || album)
                 WHERE account = ?1 AND chat = ?2 AND album IS NOT NULL AND json_valid(data) AND NOT ",
                is_local!("id"),
            ),
            concat!(
                "UPDATE OR REPLACE messages SET id = ?3 || id,
                     data = CASE WHEN json_valid(data) THEN json_set(data, '$.id', ?3 || id, '$.frozen', json('true')) ELSE data END
                 WHERE account = ?1 AND chat = ?2 AND NOT ",
                is_local!("id"),
            ),
            concat!("UPDATE OR REPLACE hidden SET id = ?3 || id WHERE account = ?1 AND chat = ?2 AND NOT ", is_local!("id")),
            "UPDATE repaired SET id = ?3 || id, kept = ?3 || kept WHERE account = ?1 AND chat = ?2",
        ] {
            self.db.execute(sql, here)?;
        }
        // Another message has those names in the other chat.
        self.db.execute("DELETE FROM aliases WHERE account = ?1 AND chat = ?2", params![account, chat])?;
        Ok(())
    }

    /// Where the files are that the messages of a chat have: what was sent, the
    /// film of a photo, and the small pictures of these, of what is answered
    /// and of a page on the web.
    pub fn paths_of(&self, account: &str, chat: &str) -> Result<Vec<String>> {
        let mut st = self.db.prepare(
            "SELECT DISTINCT file.value FROM messages, json_each(CASE WHEN json_valid(data) THEN json_extract(data,
                 '$.content.path', '$.content.motion_path', '$.content.thumbnail', '$.reply.thumbnail', '$.preview.image') END) AS file
             WHERE account = ?1 AND chat = ?2 AND file.type = 'text'",
        )?;
        Ok(st.query_map(params![account, chat], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Goes through every text with `part` in it that the messages and the
    /// chats hold, in whatever field it is.
    pub fn each_text_with(&self, part: &str, mut found: impl FnMut(&str)) -> Result<()> {
        for table in ["messages", "chats"] {
            let mut st = self.db.prepare(&format!(
                "SELECT field.atom FROM {table}, json_tree(CASE WHEN instr(data, ?1) AND json_valid(data) THEN data END) AS field
                 WHERE field.type = 'text' AND instr(field.atom, ?1)",
            ))?;
            let mut rows = st.query(params![part])?;
            while let Some(row) = rows.next()? {
                found(row.get_ref(0)?.as_str()?);
            }
        }
        Ok(())
    }

    pub fn message(&self, account: &str, chat: &str, id: &str) -> Result<Option<Message>> {
        Ok(self.found("SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3", &[&account, &chat, &id])?.pop())
    }

    /// The message with that id, or the one that id is another name of.
    pub fn message_called(&self, account: &str, chat: &str, id: &str) -> Result<Option<Message>> {
        let id = self.name_of(account, chat, id)?;
        self.message(account, chat, &id)
    }

    pub fn save_message(&self, m: &Message) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO messages(account, chat, id, ts, ord, data, album, starred, pinned, expires, reply_to)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(account, chat, id) DO UPDATE SET ts = ?4, ord = ?5, data = ?6, album = ?7, starred = ?8, pinned = ?9,
                     expires = ?10, reply_to = ?11",
            )?
            .execute(params![
                m.account,
                m.chat,
                m.id,
                m.ts,
                m.order,
                serde_json::to_string(&*for_store(m))?,
                m.album,
                m.starred,
                m.pinned,
                m.expires,
                m.reply_to
            ])?;
        if m.content == Content::Deleted {
            self.forget_repaired(&m.account, &m.chat, &m.id)?;
            if m.outgoing {
                self.outbox_drop_orphans(&m.account, &m.chat)?;
            }
        }
        Ok(())
    }

    /// All of them or none.
    pub fn save_messages(&self, messages: &[Message]) -> Result<()> {
        self.together(|s| messages.iter().try_for_each(|m| s.save_message(m)))
    }

    /// The id that this one is another name of.
    pub fn alias(&self, account: &str, chat: &str, alias: &str) -> Result<Option<String>> {
        let mut st = self.db.prepare_cached("SELECT id FROM aliases WHERE account = ?1 AND chat = ?2 AND alias = ?3")?;
        Ok(st.query_row(params![account, chat, alias], |r| r.get(0)).optional()?)
    }

    /// What a message is stored under that is called `id`: that id, unless it
    /// is another name.
    pub fn name_of(&self, account: &str, chat: &str, id: &str) -> Result<String> {
        Ok(self.alias(account, chat, id)?.unwrap_or_else(|| id.to_string()))
    }

    /// From now on `alias` is another name of `id`, and so is every name
    /// `alias` had: no name leads to a name.
    pub fn set_alias(&self, account: &str, chat: &str, alias: &str, id: &str, now: Timestamp) -> Result<()> {
        self.together(|s| {
            let id = s.name_of(account, chat, id)?;
            if alias == id {
                return Ok(());
            }
            s.db.prepare_cached("UPDATE aliases SET id = ?4 WHERE account = ?1 AND chat = ?2 AND id = ?3")?
                .execute(params![account, chat, alias, id])?;
            s.db.prepare_cached("INSERT OR REPLACE INTO aliases(account, chat, alias, id, ts) VALUES(?1, ?2, ?3, ?4, ?5)")?
                .execute(params![account, chat, alias, id, now])?;
            Ok(())
        })
    }

    /// Forgets the ids made here that messages had before `before`: nobody asks
    /// for them any more.
    pub fn drop_local_aliases(&self, before: Timestamp) -> Result<usize> {
        Ok(self.db.execute("DELETE FROM aliases WHERE alias LIKE 'local-%' AND ts < ?1", params![before])?)
    }

    /// Gives a message another id: it stays where it is, answers to it follow,
    /// and its old id is another name of it. When there is a message under
    /// the new id already, that one stays, as it is, and this one goes.
    pub fn rename_message(&self, account: &str, chat: &str, old: &str, new: &str, now: Timestamp) -> Result<Renamed> {
        let is_there = |s: &Store, id: &str| -> Result<bool> {
            let mut st = s.db.prepare_cached("SELECT 1 FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3")?;
            Ok(st.exists(params![account, chat, id])?)
        };
        if old == new {
            return Ok(if is_there(self, old)? { Renamed::Moved } else { Renamed::Missing });
        }
        self.together(|s| {
            let names = params![account, chat, old, new];
            let outcome = match (is_there(s, old)?, is_there(s, new)?) {
                (false, _) => Renamed::Missing,
                (true, false) => {
                    s.db.prepare_cached(
                        "UPDATE messages SET id = ?4, data = CASE WHEN json_valid(data) THEN json_set(data, '$.id', ?4) ELSE data END
                         WHERE account = ?1 AND chat = ?2 AND id = ?3",
                    )?
                    .execute(names)?;
                    Renamed::Moved
                }
                (true, true) => {
                    s.db.execute("DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3", params![account, chat, old])?;
                    Renamed::Folded
                }
            };
            if outcome != Renamed::Missing {
                // There is a message of that name: it is not another one's.
                s.db.execute("DELETE FROM aliases WHERE account = ?1 AND chat = ?2 AND alias = ?3", params![account, chat, new])?;
            }
            s.set_alias(account, chat, old, new, now)?;
            // What is still here under one of its names was not taken off this
            // device, and is told of again.
            s.db.prepare_cached(if is_there(s, new)? {
                "DELETE FROM hidden WHERE account = ?1 AND chat = ?2 AND id IN (?3, ?4)"
            } else {
                "UPDATE OR REPLACE hidden SET id = ?4 WHERE account = ?1 AND chat = ?2 AND id = ?3"
            })?
            .execute(names)?;
            s.db.prepare_cached("UPDATE repaired SET kept = ?4 WHERE account = ?1 AND chat = ?2 AND kept = ?3")?.execute(names)?;
            s.db.prepare_cached(FOLLOW)?.execute(names)?;
            s.outbox_follow(account, chat, old, new)?;
            Ok(outcome)
        })
    }

    /// Remembers that a message was taken off this device: its network does
    /// not bring it back.
    pub fn hide(&self, account: &str, chat: &str, id: &str, now: Timestamp) -> Result<()> {
        self.together(|s| {
            s.db.execute("INSERT OR REPLACE INTO hidden(account, chat, id, ts) VALUES(?1, ?2, ?3, ?4)", params![account, chat, id, now])?;
            s.forget_repaired(account, chat, id)
        })
    }

    pub fn is_hidden(&self, account: &str, chat: &str, id: &str) -> Result<bool> {
        let mut st = self.db.prepare_cached("SELECT 1 FROM hidden WHERE account = ?1 AND chat = ?2 AND id = ?3")?;
        Ok(st.exists(params![account, chat, id])?)
    }

    /// Every message of a chat that was taken off this device.
    #[allow(dead_code)]
    pub fn hidden_in(&self, account: &str, chat: &str) -> Result<HashSet<String>> {
        let mut st = self.db.prepare("SELECT id FROM hidden WHERE account = ?1 AND chat = ?2")?;
        Ok(st.query_map(params![account, chat], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps aside a row that was a second copy of the message `kept`, and says
    /// how that was known.
    pub fn keep_aside(&self, m: &Message, kept: &str, why: &str, now: Timestamp) -> Result<()> {
        self.db.execute(
            "INSERT INTO repaired(account, chat, id, kept, why, ts, data) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![m.account, m.chat, m.id, kept, why, now, serde_json::to_string(&*for_store(m))?],
        )?;
        Ok(())
    }

    /// Deletes the rows that were kept aside before `before`.
    pub fn drop_repaired(&self, before: Timestamp) -> Result<usize> {
        Ok(self.db.execute("DELETE FROM repaired WHERE ts < ?1", params![before])?)
    }

    /// Deletes what was kept aside of a message that is gone.
    fn forget_repaired(&self, account: &str, chat: &str, kept: &str) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM repaired WHERE account = ?1 AND chat = ?2 AND kept = ?3")?
            .execute(params![account, chat, kept])?;
        Ok(())
    }

    /// The messages of a chat that were made here and have no id of their
    /// network yet, whether they are on their way or failed, oldest first.
    pub fn unsent(&self, account: &str, chat: &str) -> Result<Vec<Message>> {
        self.found(
            concat!("SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND ", is_local!("id"), " ORDER BY ts, rowid"),
            &[&account, &chat],
        )
    }

    /// The same of every chat, each chat's oldest first.
    pub fn all_unsent(&self) -> Result<Vec<Message>> {
        self.found("SELECT data FROM messages WHERE id LIKE 'local-%' ORDER BY account, chat, ts, rowid", &[])
    }

    /// The messages of a chat between two times, both included, oldest first.
    pub fn between(&self, account: &str, chat: &str, from: Timestamp, to: Timestamp) -> Result<Vec<Message>> {
        self.found(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND ts >= ?3 AND ts <= ?4 ORDER BY ts, ord, rowid",
            &[&account, &chat, &from, &to],
        )
    }

    /// The messages that are stored under another name of a message that is
    /// stored too, with the id of that one.
    pub fn stored_twice(&self) -> Result<Vec<(Message, String)>> {
        let mut st = self.db.prepare(
            "SELECT second.data, aliases.id FROM aliases
             JOIN messages AS second ON second.account = aliases.account AND second.chat = aliases.chat AND second.id = aliases.alias
             JOIN messages AS first ON first.account = aliases.account AND first.chat = aliases.chat AND first.id = aliases.id
             ORDER BY second.account, second.chat, second.ts, second.rowid",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter_map(|(data, id)| Some((serde_json::from_str(&data).ok()?, id))).collect())
    }

    /// The parts of an album, oldest first.
    pub fn album(&self, account: &str, chat: &str, album: &str) -> Result<Vec<Message>> {
        self.found(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND album = ?3 ORDER BY ts, ord, rowid",
            &[&account, &chat, &album],
        )
    }

    /// Up to `limit` starred messages of an account and a chat, or of all,
    /// newest first, from those before `cursor` on, and whether there are more.
    #[allow(dead_code)]
    pub fn starred(
        &self,
        account: Option<&str>,
        chat: Option<&str>,
        cursor: Option<(Timestamp, String)>,
        limit: u32,
    ) -> Result<(Vec<Message>, bool)> {
        // Said this way, those of one account are found by the index.
        let whose = if account.is_some() { "account = ?1" } else { "?1 IS NULL" };
        let (ts, id) = cursor.map_or((Timestamp::MAX, None), |(ts, id)| (ts, Some(id)));
        let mut found = self.found(
            &format!(
                "SELECT data FROM messages WHERE starred = 1 AND {whose} AND (?2 IS NULL OR chat = ?2)
                 AND ts <= ?3 AND (ts < ?3 OR id < ?4) ORDER BY ts DESC, id DESC LIMIT ?5",
            ),
            &[&account, &chat, &ts, &id, &(i64::from(limit) + 1)],
        )?;
        let more = found.len() > limit as usize;
        found.truncate(limit as usize);
        Ok((found, more))
    }

    /// The pinned messages of a chat, newest first.
    #[allow(dead_code)]
    pub fn pinned(&self, account: &str, chat: &str) -> Result<Vec<Message>> {
        self.found(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND pinned = 1 ORDER BY ts DESC, ord DESC, rowid DESC",
            &[&account, &chat],
        )
    }

    /// Up to `limit` messages whose time was over at `now`.
    #[allow(dead_code)]
    pub fn expired(&self, now: Timestamp, limit: u32) -> Result<Vec<Message>> {
        self.found(
            "SELECT data FROM messages WHERE expires IS NOT NULL AND expires <= ?1 ORDER BY expires, rowid LIMIT ?2",
            &[&now, &limit],
        )
    }

    /// When the time of the next message is over.
    #[allow(dead_code)]
    pub fn next_expiry(&self) -> Result<Option<Timestamp>> {
        Ok(self.db.query_row("SELECT MIN(expires) FROM messages WHERE expires IS NOT NULL", [], |r| r.get(0))?)
    }

    /// The message with that id, or the place at that time when it is not
    /// here, with up to `before` older ones and `after` newer ones around it,
    /// oldest first, and whether there are more on each side. Neither end cuts
    /// an album or the messages of one time.
    #[allow(dead_code)]
    pub fn window(
        &self,
        account: &str,
        chat: &str,
        ts: Timestamp,
        id: &str,
        before: u32,
        after: u32,
    ) -> Result<(Vec<Message>, bool, bool)> {
        let place = self
            .db
            .query_row("SELECT ts, ord, rowid FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3", params![account, chat, id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
            })
            .optional()?;
        let after = after as usize + usize::from(place.is_some());
        let (ts, ord, row) = place.unwrap_or((ts, i64::MIN, i64::MIN));
        let from = params![account, chat, ts, ord, row];
        let mut st = self.db.prepare(
            "SELECT data, ts, album FROM messages WHERE account = ?1 AND chat = ?2 AND (ts, ord, rowid) < (?3, ?4, ?5)
             ORDER BY ts DESC, ord DESC, rowid DESC",
        )?;
        let (mut out, more_before) = page_of(st.query(from)?, before as usize)?;
        out.reverse();
        let mut st = self.db.prepare(
            "SELECT data, ts, album FROM messages WHERE account = ?1 AND chat = ?2 AND (ts, ord, rowid) >= (?3, ?4, ?5)
             ORDER BY ts, ord, rowid",
        )?;
        let (newer, more_after) = page_of(st.query(from)?, after)?;
        out.extend(newer);
        Ok((out, more_before, more_after))
    }

    /// Up to `limit` messages whose text or caption contains `query`, newest
    /// first, of one chat or of the whole account, and whether there are more.
    #[cfg(test)]
    pub fn search(
        &self,
        account: &str,
        chat: Option<&str>,
        query: &str,
        before: &Before,
        limit: usize,
    ) -> Result<(Vec<Message>, bool)> {
        self.search_visible(account, chat, query, before, limit, |_| true)
    }

    /// Exclude inactive portals before counting the results for this page.
    pub fn search_visible(
        &self,
        account: &str,
        chat: Option<&str>,
        query: &str,
        before: &Before,
        limit: usize,
        visible: impl Fn(&str) -> bool,
    ) -> Result<(Vec<Message>, bool)> {
        // Said this way, one chat is found by the index.
        let place = if chat.is_some() { "chat = ?2" } else { "?2 IS NULL" };
        let mut st = self.db.prepare(&format!(
            "SELECT data FROM messages
             WHERE account = ?1 AND {place} AND (ts < ?3 OR (ts = ?3 AND id < ?4))
             AND CASE WHEN json_valid(data) THEN CASE json_extract(data, '$.content.type')
                 WHEN 'text' THEN json_extract(data, '$.content.body') LIKE ?5 ESCAPE '\\'
                 WHEN 'media' THEN json_extract(data, '$.content.caption') LIKE ?5 ESCAPE '\\' END END
             ORDER BY ts DESC, id DESC",
        ))?;
        let wanted = query.to_lowercase();
        let mut rows = st.query(params![account, chat, before.ts, before.id, pattern(query)])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let Ok(m) = serde_json::from_str::<Message>(row.get_ref(0)?.as_str()?) else { continue };
            let text = match &m.content {
                Content::Text { body } => Some(body),
                Content::Media(media) => media.caption.as_ref(),
                _ => None,
            };
            if !text.is_some_and(|text| text.to_lowercase().contains(&wanted)) || !visible(&m.chat) {
                continue;
            }
            if out.len() == limit {
                return Ok((out, true));
            }
            out.push(m);
        }
        Ok((out, false))
    }

    /// Up to `limit` messages of a chat that carry a file of one of these
    /// kinds, or of any when none is named, newest first, and whether there are
    /// more.
    pub fn list_media(
        &self,
        account: &str,
        chat: &str,
        kinds: &[MediaKind],
        before: &Before,
        limit: usize,
    ) -> Result<(Vec<Message>, bool)> {
        let mut st = self.db.prepare(
            "SELECT data FROM messages
             WHERE account = ?1 AND chat = ?2 AND (ts < ?3 OR (ts = ?3 AND id < ?4))
             AND CASE WHEN json_valid(data) THEN json_extract(data, '$.content.type') = 'media'
                 AND (?5 = '[]' OR json_extract(data, '$.content.kind') IN (SELECT value FROM json_each(?5))) END
             ORDER BY ts DESC, id DESC LIMIT ?6",
        )?;
        let kinds = serde_json::to_string(kinds)?;
        // One extra row tells whether there is more.
        let page = params![account, chat, before.ts, before.id, kinds, limit as i64 + 1];
        let rows = st.query_map(page, |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > limit;
        Ok((rows.iter().take(limit).filter_map(|data| serde_json::from_str(data).ok()).collect(), more))
    }

    pub fn delete_message(&self, account: &str, chat: &str, id: &str) -> Result<()> {
        self.together(|s| {
            s.db.execute("DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3", params![account, chat, id])?;
            s.outbox_drop_orphans(account, chat)?;
            s.forget_repaired(account, chat, id)
        })
    }

    /// Up to `limit` messages older than `before`, oldest first, and whether
    /// the store holds more before them. Among those of one time their
    /// `order` counts, and then which was stored first.
    ///
    /// A time is all a client has to ask for the next page with, and several
    /// messages may share one (some networks count in whole seconds). Those
    /// are never split between two pages, and neither are the pictures of an
    /// album, so a page can hold more than `limit`.
    pub fn messages(&self, account: &str, chat: &str, before: Option<Timestamp>, limit: u32) -> Result<(Vec<Message>, bool)> {
        // No limit: the rows are read one by one, and no more than are needed.
        let mut st = self.db.prepare_cached(
            "SELECT data, ts, album FROM messages WHERE account = ?1 AND chat = ?2 AND ts < ?3
             ORDER BY ts DESC, ord DESC, rowid DESC",
        )?;
        let rows = st.query(params![account, chat, before.unwrap_or(Timestamp::MAX)])?;
        let (mut out, more) = page_of(rows, limit.max(1) as usize)?;
        out.reverse();
        Ok((out, more))
    }

    /// The messages that have a file.
    pub fn media_files(&self) -> Result<Vec<MediaFile>> {
        let mut st = self.db.prepare(
            "SELECT data FROM messages
             WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.content.path') IS NOT NULL END",
        )?;
        let mut out = Vec::new();
        for row in st.query_map([], |r| r.get::<_, String>(0))? {
            if let Ok(m) = serde_json::from_str::<Message>(&row?)
                && let Content::Media(Media { kind, path: Some(path), .. }) = m.content
            {
                let Message { account, chat, id, ts, outgoing, status, .. } = m;
                out.push(MediaFile { account, chat, id, ts, kind, outgoing, status, path });
            }
        }
        Ok(out)
    }

    /// The files that still have to leave, each with the message it was given
    /// for, which may show another one.
    pub fn files_to_send(&self) -> Result<Vec<MediaFile>> {
        let mut out = Vec::new();
        for row in self.outbox_open()? {
            for (local, file) in row.files() {
                out.push(MediaFile {
                    account: row.account.clone(),
                    chat: row.chat.clone(),
                    id: local.to_string(),
                    ts: row.created,
                    kind: file.kind,
                    outgoing: true,
                    status: Delivery::Pending,
                    path: file.path.clone(),
                });
            }
        }
        Ok(out)
    }

    /// The small pictures the interfaces show: those that stand for a file
    /// that is not here, and those of the chats.
    pub fn pictures(&self) -> Result<Vec<String>> {
        let mut st = self.db.prepare(
            "SELECT json_extract(data, '$.content.thumbnail') FROM messages
             WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.content.thumbnail') IS NOT NULL END
             UNION SELECT json_extract(data, '$.avatar') FROM chats
             WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.avatar') IS NOT NULL END",
        )?;
        Ok(st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes the paths of deleted files off their messages, which can then
    /// have them again. One that got another file meanwhile keeps it.
    pub fn clear_paths(&self, files: &[MediaFile]) -> Result<()> {
        let mut changed = Vec::new();
        for file in files {
            if let Some(mut m) = self.message(&file.account, &file.chat, &file.id)?
                && let Content::Media(media) = &mut m.content
                && media.path.as_ref() == Some(&file.path)
            {
                (media.path, media.state) = (None, MediaState::Remote);
                changed.push(m);
            }
        }
        self.save_messages(&changed)
    }

    /// Writes down what is to be sent, and the messages that stand for it: all
    /// of it or nothing. The rows get their places, after everything else.
    pub fn outbox_push(&self, rows: &mut [Row], messages: &[Message]) -> Result<()> {
        self.together(|s| {
            // Reserve consecutive positions under the same transaction.
            let mut seq: i64 = s.db.query_row("SELECT COALESCE(MAX(seq), 0) FROM outbox", [], |r| r.get(0))?;
            for row in rows {
                seq += 1;
                row.seq = seq;
                s.outbox_save(row)?;
            }
            s.save_messages(messages)
        })
    }

    pub fn outbox_save(&self, row: &Row) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO outbox(account, chat, local_id, seq, item, options, parts, origin, phase, code, detail, retry, attempts,
                     created, at, remote, done, forward, again)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                 ON CONFLICT(account, chat, local_id) DO UPDATE SET seq = ?4, item = ?5, options = ?6, parts = ?7, origin = ?8,
                     phase = ?9, code = ?10, detail = ?11, retry = ?12, attempts = ?13, created = ?14, at = ?15, remote = ?16,
                     done = ?17, forward = ?18, again = ?19",
            )?
            .execute(params![
                row.account,
                row.chat,
                row.local_id,
                row.seq,
                serde_json::to_string(&row.item)?,
                serde_json::to_string(&row.options)?,
                serde_json::to_string(&row.parts)?,
                row.origin.as_ref().map(serde_json::to_string).transpose()?,
                name_of_phase(row.phase)?,
                row.code,
                row.detail,
                row.retry,
                row.attempts,
                row.created,
                row.at,
                row.remote,
                row.done,
                row.forward,
                row.again
            ])?;
        Ok(())
    }

    /// The rows that a condition finds, in their order. One that this version
    /// does not understand is left out.
    fn outbox_found(&self, condition: &str, params: &[&dyn ToSql]) -> Result<Vec<Row>> {
        let mut st = self.db.prepare_cached(&format!(
            "SELECT account, chat, local_id, seq, item, options, parts, origin, phase, code, detail, retry, attempts, created, at,
                 remote, done, forward, again
             FROM outbox WHERE {condition}"
        ))?;
        let mut rows = st.query(params)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            match row_of(row) {
                Ok(row) => out.push(row),
                Err(e) => log::warn!("[store] a row of what is to be sent, {}, is not understood: {e:#}", row.get::<_, String>(2)?),
            }
        }
        Ok(out)
    }

    /// The row of the message `id`, whichever of its names that is, also when
    /// it is a part of an album.
    pub fn outbox_row(&self, account: &str, chat: &str, id: &str) -> Result<Option<Row>> {
        let found = self.outbox_found(
            "account = ?1 AND chat = ?2 AND (local_id = ?3 OR remote = ?3 OR EXISTS(
                 SELECT 1 FROM json_each(outbox.parts)
                 WHERE json_extract(value, '$.local') = ?3 OR json_extract(value, '$.remote') = ?3))
             ORDER BY local_id = ?3 DESC, seq DESC LIMIT 1",
            &[&account, &chat, &id],
        )?;
        Ok(found.into_iter().next())
    }

    /// What is to leave next for a chat.
    pub fn outbox_next(&self, account: &str, chat: &str) -> Result<Option<Row>> {
        let mut st = self.db.prepare_cached(
            "SELECT local_id FROM outbox WHERE account = ?1 AND chat = ?2 AND done IS NULL AND phase NOT IN ('failed', 'scheduled')
             ORDER BY seq",
        )?;
        let ids = st.query_map(params![account, chat], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            if let Some(row) = self.outbox_row(account, chat, &id)? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// The first `n` of what an account still has to send that carry files and
    /// that nothing was done for yet.
    pub fn outbox_media_ahead(&self, account: &str, n: u32) -> Result<Vec<Row>> {
        self.outbox_found(
            "account = ?1 AND done IS NULL AND phase = 'queued' AND json_extract(item, '$.type') IN ('media', 'album') ORDER BY seq LIMIT ?2",
            &[&account, &n],
        )
    }

    /// The chats that something waits to be sent to.
    pub fn outbox_chats(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.db.prepare_cached(
            "SELECT account, chat FROM outbox WHERE done IS NULL AND phase NOT IN ('failed', 'scheduled')
             GROUP BY account, chat ORDER BY MIN(seq)",
        )?;
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether there is a row for the message `id`, also one that this version
    /// does not understand.
    pub fn outbox_holds(&self, account: &str, chat: &str, id: &str) -> Result<bool> {
        let mut st = self.db.prepare_cached("SELECT 1 FROM outbox WHERE account = ?1 AND chat = ?2 AND local_id = ?3")?;
        Ok(st.exists(params![account, chat, id])?)
    }

    /// The row that was made with that id, whatever its chat has become.
    pub fn outbox_made(&self, account: &str, local_id: &str) -> Result<Option<Row>> {
        Ok(self.outbox_found("account = ?1 AND local_id = ?2 LIMIT 1", &[&account, &local_id])?.into_iter().next())
    }

    /// Whether something is on its way, or goes by itself before `until`.
    pub fn outbox_is_busy(&self, until: Timestamp) -> Result<bool> {
        let mut st = self.db.prepare_cached(
            "SELECT 1 FROM outbox WHERE done IS NULL AND (phase IN ('uploading', 'sending') OR (phase = 'waiting' AND at <= ?1))",
        )?;
        Ok(st.exists(params![until])?)
    }

    /// How many messages show the file `path`.
    pub fn files_named(&self, path: &str) -> Result<u32> {
        let mut st = self.db.prepare_cached(
            "SELECT COUNT(*) FROM messages WHERE CASE WHEN json_valid(data) THEN json_extract(data, '$.content.path') END = ?1",
        )?;
        Ok(st.query_row(params![path], |r| r.get(0))?)
    }

    /// Everything that is not settled, in its order.
    pub fn outbox_open(&self) -> Result<Vec<Row>> {
        self.outbox_found("done IS NULL ORDER BY seq", &[])
    }

    /// What of a chat is not settled.
    pub fn outbox_open_in(&self, account: &str, chat: &str) -> Result<Vec<Row>> {
        self.outbox_found("account = ?1 AND chat = ?2 AND done IS NULL ORDER BY seq", &[&account, &chat])
    }

    /// The place before everything that is not settled.
    pub fn outbox_front(&self) -> Result<i64> {
        Ok(self.db.query_row("SELECT COALESCE(MIN(seq), 1) - 1 FROM outbox WHERE done IS NULL", [], |r| r.get(0))?)
    }

    pub fn outbox_remove(&self, account: &str, chat: &str, local_id: &str) -> Result<()> {
        self.db.execute("DELETE FROM outbox WHERE account = ?1 AND chat = ?2 AND local_id = ?3", params![account, chat, local_id])?;
        Ok(())
    }

    /// Removes what was settled before `before`, and returns it.
    pub fn outbox_forget(&self, before: Timestamp) -> Result<Vec<Row>> {
        self.together(|s| {
            let old = s.outbox_found("done < ?1 ORDER BY seq", &[&before])?;
            s.db.execute("DELETE FROM outbox WHERE done < ?1", params![before])?;
            Ok(old)
        })
    }

    /// Notes the id that a message has now which had, or was made with, `old`.
    fn outbox_follow(&self, account: &str, chat: &str, old: &str, new: &str) -> Result<()> {
        let Some(mut row) = self.outbox_row(account, chat, old)? else { return Ok(()) };
        if !row.is_named(old, new) {
            return Ok(());
        }
        self.outbox_save(&row)
    }

    /// The network has the message `id`: its row is settled, unless it stands
    /// for others too that it does not have yet.
    pub fn outbox_settle(&self, account: &str, chat: &str, id: &str, now: Timestamp) -> Result<()> {
        let Some(mut row) = self.outbox_row(account, chat, id)?.filter(|row| row.done.is_none()) else { return Ok(()) };
        if !row.is_whole() {
            return Ok(());
        }
        (row.phase, row.done) = (SendPhase::Sending, Some(now));
        (row.code, row.detail, row.retry, row.at) = (String::new(), None, false, None);
        self.outbox_save(&row)
    }

    /// What waits because of `code`, in one chat or in all, does so no longer
    /// than until then.
    pub fn outbox_lift(&self, account: &str, chat: Option<&str>, code: &str, until: Timestamp) -> Result<()> {
        self.db.execute(
            "UPDATE outbox SET at = NULL
             WHERE account = ?1 AND (?2 IS NULL OR chat = ?2) AND done IS NULL AND phase = 'waiting' AND code = ?3 AND at > ?4",
            params![account, chat, code, until],
        )?;
        Ok(())
    }

    /// The network holds the message `id` until `at`.
    pub fn outbox_hold(&self, account: &str, chat: &str, id: &str, at: Option<Timestamp>) -> Result<()> {
        let Some(mut row) = self.outbox_row(account, chat, id)?.filter(|row| row.done.is_none()) else { return Ok(()) };
        (row.phase, row.at) = (SendPhase::Scheduled, at);
        (row.code, row.detail, row.retry) = (String::new(), None, false);
        self.outbox_save(&row)
    }

    /// Nothing that was deleted is sent any more, or again: the rows go of
    /// which no message is left. What its network is being given now is marked
    /// as settled, whatever becomes of it.
    fn outbox_drop_orphans(&self, account: &str, chat: &str) -> Result<()> {
        for sql in [
            "UPDATE outbox SET done = created WHERE account = ?1 AND chat = ?2 AND done IS NULL AND phase = 'sending' AND NOT EXISTS(",
            "DELETE FROM outbox WHERE account = ?1 AND chat = ?2 AND NOT (phase = 'sending' AND done = created) AND NOT EXISTS(",
        ] {
            let sql = format!(
                "{sql} SELECT 1 FROM messages AS m WHERE m.account = ?1 AND m.chat = ?2
                     AND (m.id = outbox.local_id OR m.id = outbox.remote OR m.id IN (
                         SELECT json_extract(value, '$.local') FROM json_each(outbox.parts)
                         UNION SELECT json_extract(value, '$.remote') FROM json_each(outbox.parts)))
                     AND CASE WHEN json_valid(m.data) THEN json_extract(m.data, '$.content.type') END IS NOT 'deleted')"
            );
            self.db.prepare_cached(&sql)?.execute(params![account, chat])?;
        }
        Ok(())
    }

    /// What was to leave for `old` leaves for `new`, behind what waits there.
    fn outbox_move(&self, account: &str, old: &str, new: &str, prefix: &str) -> Result<()> {
        for mut row in self.outbox_found("account = ?1 AND chat = ?2 ORDER BY seq", &[&account, &old])? {
            self.outbox_remove(account, old, &row.local_id)?;
            row.chat = new.to_string();
            for id in row.parts.iter_mut().filter_map(|part| part.remote.as_mut()).chain(row.remote.as_mut()) {
                id.insert_str(0, prefix);
            }
            self.outbox_push(&mut [row], &[])?;
        }
        self.db.execute("DELETE FROM outbox WHERE account = ?1 AND chat = ?2", params![account, old])?;
        Ok(())
    }

    /// The newest message of a chat, for its list preview.
    pub fn newest_message(&self, account: &str, chat: &str) -> Result<Option<Message>> {
        let mut st = self.db.prepare_cached(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 ORDER BY ts DESC, ord DESC, rowid DESC",
        )?;
        let mut rows = st.query(params![account, chat])?;
        while let Some(row) = rows.next()? {
            if let Ok(m) = serde_json::from_str(row.get_ref(0)?.as_str()?) {
                return Ok(Some(m));
            }
        }
        Ok(None)
    }

    pub fn secret(&self, account: &str, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM secrets WHERE account = ?1 AND key = ?2", params![account, key], |r| r.get(0))
            .optional()?)
    }

    pub fn save_secret(&self, account: &str, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO secrets(account, key, value) VALUES(?1, ?2, ?3)
             ON CONFLICT(account, key) DO UPDATE SET value = ?3",
            params![account, key, value],
        )?;
        Ok(())
    }

    pub fn sticker(&self, id: &str) -> Result<Option<Sticker>> {
        let data: Option<String> =
            self.db.query_row("SELECT data FROM stickers WHERE id = ?1", params![id], |r| r.get(0)).optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn save_sticker(&self, sticker: &Sticker) -> Result<()> {
        self.db.execute(
            "INSERT INTO stickers(id, last_used, data) VALUES(?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET last_used = ?2, data = ?3",
            params![sticker.id, sticker.last_used, serde_json::to_string(sticker)?],
        )?;
        Ok(())
    }

    pub fn delete_sticker(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM stickers WHERE id = ?1", params![id])?;
        self.db.execute("DELETE FROM filed_stickers WHERE sticker = ?1", params![id])?;
        Ok(())
    }

    /// Remembers that the user removed a sticker, so that an account's
    /// next sync does not bring it back.
    pub fn set_sticker_removed(&self, id: &str, removed: bool) -> Result<()> {
        if removed {
            self.db.execute("INSERT OR IGNORE INTO removed_stickers(id) VALUES(?1)", params![id])?;
        } else {
            self.db.execute("DELETE FROM removed_stickers WHERE id = ?1", params![id])?;
        }
        Ok(())
    }

    pub fn sticker_removed(&self, id: &str) -> Result<bool> {
        Ok(self.db.query_row("SELECT 1 FROM removed_stickers WHERE id = ?1", params![id], |_| Ok(())).optional()?.is_some())
    }

    /// What is still to be taken off the accounts, of one sticker or of all,
    /// the oldest first.
    pub fn removals(&self, sticker: Option<&str>) -> Result<Vec<Removal>> {
        let mut st = self.db.prepare_cached(
            "SELECT sticker, account, network, path, copy, favorite, undo FROM sticker_removals
             WHERE ?1 IS NULL OR sticker = ?1 ORDER BY rowid",
        )?;
        let mut rows = st.query([sticker])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(network) = Protocol::parse(row.get_ref(2)?.as_str()?) {
                out.push(Removal {
                    sticker: row.get(0)?,
                    account: row.get(1)?,
                    network,
                    path: row.get(3)?,
                    copy: row.get(4)?,
                    favorite: row.get(5)?,
                    undo: row.get(6)?,
                });
            }
        }
        Ok(out)
    }

    /// Writes down what is still to be taken off an account, in place of what
    /// was. With nothing left to take it is over.
    pub fn save_removal(&self, r: &Removal) -> Result<()> {
        if !r.copy && !r.favorite {
            self.db.execute("DELETE FROM sticker_removals WHERE sticker = ?1 AND account = ?2", params![r.sticker, r.account])?;
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO sticker_removals(sticker, account, network, path, copy, favorite, undo) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(sticker, account) DO UPDATE SET path = ?4, copy = ?5, favorite = ?6, undo = ?7",
            params![r.sticker, r.account, r.network.as_str(), r.path, r.copy, r.favorite, r.undo],
        )?;
        Ok(())
    }

    /// Whether the copy an account has of a sticker is one that its network
    /// took for a favourite and still calls that, though it keeps those that
    /// are made now apart.
    pub fn is_starred_copy(&self, sticker: &str, account: &str) -> Result<bool> {
        let mut st = self.db.prepare_cached("SELECT 1 FROM starred_copies WHERE sticker = ?1 AND account = ?2")?;
        Ok(st.exists([sticker, account])?)
    }

    /// The copy an account had like that is gone, or, for all of them, the user
    /// made the sticker a favourite, which its entry is from then on.
    pub fn forget_starred_copy(&self, sticker: &str, account: Option<&str>) -> Result<()> {
        self.db.execute("DELETE FROM starred_copies WHERE sticker = ?1 AND (?2 IS NULL OR account = ?2)", params![sticker, account])?;
        Ok(())
    }

    /// The copies that were only to go because all of them were stay.
    pub fn keep_copies(&self) -> Result<()> {
        self.db.execute("DELETE FROM sticker_removals WHERE undo = 1", [])?;
        Ok(())
    }

    /// Remembers that the user put a sticker on a network, or that it is not
    /// there by that any more.
    pub fn set_filed(&self, sticker: &str, network: Protocol, filed: bool) -> Result<()> {
        let change = if filed {
            "INSERT OR IGNORE INTO filed_stickers(sticker, network) VALUES(?1, ?2)"
        } else {
            "DELETE FROM filed_stickers WHERE sticker = ?1 AND network = ?2"
        };
        self.db.execute(change, params![sticker, network.as_str()])?;
        Ok(())
    }

    pub fn filed(&self) -> Result<HashSet<(String, Protocol)>> {
        let mut st = self.db.prepare_cached("SELECT sticker, network FROM filed_stickers")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter_map(|(sticker, network)| Some((sticker, Protocol::parse(&network)?))).collect())
    }

    /// The packs, those in front first.
    pub fn packs(&self) -> Result<Vec<StoredPack>> {
        let mut st = self.db.prepare_cached("SELECT data, folder, gone FROM packs ORDER BY position, rowid")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (data, folder, gone) = row?;
            if let Ok(pack) = serde_json::from_str(&data) {
                out.push(StoredPack { pack, folder, gone });
            }
        }
        Ok(out)
    }

    pub fn pack(&self, id: &str) -> Result<Option<StoredPack>> {
        let mut st = self.db.prepare_cached("SELECT data, folder, gone FROM packs WHERE id = ?1")?;
        let row = st.query_row([id], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))).optional()?;
        Ok(row.and_then(|(data, folder, gone)| Some(StoredPack { pack: serde_json::from_str(&data).ok()?, folder, gone })))
    }

    pub fn save_pack(&self, StoredPack { pack, folder, gone }: &StoredPack) -> Result<()> {
        self.db.execute(
            "INSERT INTO packs(id, data, position, folder, gone) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET data = ?2, position = ?3, folder = ?4, gone = ?5",
            params![pack.id, serde_json::to_string(pack)?, pack.position, folder, gone],
        )?;
        Ok(())
    }

    /// Local names live outside the network's pack data. A refresh cannot
    /// overwrite them, and they never become the titles of remote copies.
    pub fn pack_aliases(&self) -> Result<HashMap<String, String>> {
        let mut st = self.db.prepare_cached("SELECT substr(key, length('pack-alias:') + 1), value FROM meta WHERE key GLOB 'pack-alias:*'")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every fact whose name begins like this, by the rest of its name.
    pub fn metas(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let mut st = self.db.prepare_cached("SELECT substr(key, length(?1) + 1), value FROM meta WHERE substr(key, 1, length(?1)) = ?1")?;
        let rows = st.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn drop_meta(&self, key: &str) -> Result<()> {
        self.db.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn set_pack_alias(&self, pack: &str, name: Option<&str>) -> Result<()> {
        let key = format!("pack-alias:{pack}");
        if let Some(name) = name {
            return self.set_meta(&key, name);
        }
        self.db.execute("DELETE FROM meta WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Forgets the packs that are nowhere: those no account has, and those that
    /// were imported, once none of their stickers is in the library and no
    /// network has a copy. Returns whether anything changed.
    pub fn tidy_packs(&self) -> Result<bool> {
        self.together(|s| {
            let mut changed = s.db.execute(
                "UPDATE packs SET gone = 1 WHERE gone = 0 AND json_extract(data, '$.origin') IS NOT NULL
                     AND NOT EXISTS(SELECT 1 FROM pack_accounts WHERE pack = packs.id)",
                [],
            )?;
            let mut st = s.db.prepare_cached(
                "SELECT id FROM packs WHERE (gone = 1 OR json_extract(data, '$.origin') IS NULL)
                     AND NOT EXISTS(SELECT 1 FROM pack_stickers JOIN stickers ON stickers.id = sticker WHERE pack = packs.id)
                     AND NOT EXISTS(SELECT 1 FROM pack_on WHERE pack = packs.id AND (state = 'working' OR remote != '[]'))",
            )?;
            let nowhere = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
            for pack in &nowhere {
                for table in ["pack_stickers", "pack_accounts", "pack_on"] {
                    s.db.execute(&format!("DELETE FROM {table} WHERE pack = ?1"), [pack])?;
                }
                s.set_pack_alias(pack, None)?;
                s.db.execute("DELETE FROM packs WHERE id = ?1", [pack])?;
            }
            changed += nowhere.len();
            Ok(changed > 0)
        })
    }

    /// Who is in each pack, or in one, in their order.
    pub fn members(&self, pack: Option<&str>) -> Result<Vec<Member>> {
        let mut st = self.db.prepare_cached(
            "SELECT pack, sticker, position FROM pack_stickers WHERE ?1 IS NULL OR pack = ?1 ORDER BY pack, position, sticker",
        )?;
        let rows = st.query_map([pack], |r| Ok(Member { pack: r.get(0)?, sticker: r.get(1)?, position: r.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The packs a sticker is in.
    pub fn packs_of(&self, sticker: &str) -> Result<Vec<Member>> {
        let mut st = self.db.prepare_cached(
            "SELECT pack, sticker, position FROM pack_stickers
             WHERE sticker = ?1 AND pack IN (SELECT id FROM packs) ORDER BY pack",
        )?;
        let rows = st.query_map([sticker], |r| Ok(Member { pack: r.get(0)?, sticker: r.get(1)?, position: r.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Puts a sticker in its place in a pack. Returns whether that is news, and
    /// then the copies of the pack are not as it is any more.
    pub fn put_in_pack(&self, pack: &str, sticker: &str, position: u32) -> Result<bool> {
        let changed = self.db.execute(
            "INSERT INTO pack_stickers(pack, sticker, position) VALUES(?1, ?2, ?3)
             ON CONFLICT(pack, sticker) DO UPDATE SET position = ?3 WHERE position != ?3",
            params![pack, sticker, position],
        )?;
        if changed > 0 {
            self.pack_is_another(pack)?;
        }
        Ok(changed > 0)
    }

    /// Notes that the copies of a pack are not as it is any more.
    pub fn pack_is_another(&self, pack: &str) -> Result<()> {
        self.db.execute("UPDATE pack_on SET stale = 1 WHERE pack = ?1 AND state IN ('copied', 'working')", [pack])?;
        Ok(())
    }

    /// How many stickers of each pack the user took out of the library.
    pub fn removed_members(&self) -> Result<HashMap<String, u32>> {
        let mut st = self.db.prepare_cached("SELECT pack, count(*) FROM pack_stickers JOIN removed_stickers ON id = sticker GROUP BY pack")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The accounts that told of each pack, or of one, and whether it is
    /// theirs.
    pub fn pack_accounts(&self, pack: Option<&str>) -> Result<Vec<(String, String, bool)>> {
        let mut st =
            self.db.prepare_cached("SELECT pack, account, has FROM pack_accounts WHERE ?1 IS NULL OR pack = ?1 ORDER BY pack, account")?;
        let rows = st.query_map([pack], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Notes that an account told of a pack, or with nothing that it does not
    /// know it any more. Returns whether that is news.
    pub fn save_pack_account(&self, pack: &str, account: &str, has: Option<bool>) -> Result<bool> {
        let changed = match has {
            Some(has) => self.db.execute(
                "INSERT INTO pack_accounts(pack, account, has) VALUES(?1, ?2, ?3)
                 ON CONFLICT(pack, account) DO UPDATE SET has = ?3 WHERE has != ?3",
                params![pack, account, has],
            )?,
            None => self.db.execute("DELETE FROM pack_accounts WHERE pack = ?1 AND account = ?2", params![pack, account])?,
        };
        Ok(changed > 0)
    }

    /// How the packs, or one of them, are on the networks, in the order in
    /// which something was asked for there.
    pub fn packs_on(&self, pack: Option<&str>) -> Result<Vec<PackOn>> {
        let mut st = self.db.prepare_cached(
            "SELECT pack, network, state, wanted, count, reason, remote, account, made, stale, turn FROM pack_on
             WHERE ?1 IS NULL OR pack = ?1 ORDER BY turn, rowid",
        )?;
        let mut rows = st.query([pack])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let Some(network) = Protocol::parse(r.get_ref(1)?.as_str()?) else { continue };
            out.push(PackOn {
                pack: r.get(0)?,
                network,
                state: serde_json::from_value(serde_json::Value::String(r.get(2)?))?,
                wanted: r.get(3)?,
                count: r.get(4)?,
                reason: r.get(5)?,
                remote: serde_json::from_str(r.get_ref(6)?.as_str()?)?,
                account: r.get(7)?,
                made: r.get(8)?,
                stale: r.get(9)?,
                turn: r.get(10)?,
            });
        }
        Ok(out)
    }

    /// The same of one pack on one network.
    pub fn pack_on(&self, pack: &str, network: Protocol) -> Result<PackOn> {
        let known = self.packs_on(Some(pack))?.into_iter().find(|on| on.network == network);
        Ok(known.unwrap_or_else(|| PackOn::new(pack, network)))
    }

    /// Keeps that, for as long as there is something to be kept.
    pub fn save_pack_on(&self, on: &PackOn) -> Result<()> {
        if *on == (PackOn { made: on.made, stale: on.stale, turn: on.turn, count: on.count, ..PackOn::new(&on.pack, on.network) }) {
            self.db.execute("DELETE FROM pack_on WHERE pack = ?1 AND network = ?2", params![on.pack, on.network.as_str()])?;
            return Ok(());
        }
        let state = serde_json::to_value(on.state)?;
        self.db.execute(
            "INSERT INTO pack_on(pack, network, state, wanted, count, reason, remote, account, made, stale, turn)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(pack, network) DO UPDATE SET
                 state = ?3, wanted = ?4, count = ?5, reason = ?6, remote = ?7, account = ?8, made = ?9, stale = ?10, turn = ?11",
            params![
                on.pack,
                on.network.as_str(),
                state.as_str(),
                on.wanted,
                on.count,
                on.reason,
                serde_json::to_string(&on.remote)?,
                on.account,
                on.made,
                on.stale,
                on.turn
            ],
        )?;
        Ok(())
    }

    /// The turn of what is asked for now.
    pub fn next_turn(&self) -> Result<i64> {
        Ok(self.db.query_row("SELECT COALESCE(max(turn), 0) + 1 FROM pack_on", [], |r| r.get(0))?)
    }

    /// The last account of a network is gone: what was wanted there begins anew
    /// with the next one, but for what was to stay out.
    pub fn forget_network(&self, network: Protocol) -> Result<()> {
        let network = network.as_str();
        self.db.execute("DELETE FROM pack_on WHERE network = ?1 AND wanted IS NOT 0", [network])?;
        self.db.execute(
            "UPDATE pack_on SET state = 'excluded', reason = NULL, remote = '[]', account = NULL WHERE network = ?1",
            [network],
        )?;
        self.db.execute("DELETE FROM filed_stickers WHERE network = ?1", [network])?;
        Ok(())
    }

    /// The folders of the user: the id and the name of each, in their order.
    pub fn sticker_folders(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.db.prepare_cached("SELECT n, name FROM sticker_folders ORDER BY position, n")?;
        let rows = st.query_map([], |r| Ok((format!("user:{}", r.get::<_, i64>(0)?), r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_sticker_folder(&self, name: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO sticker_folders(name, position) VALUES(?1, (SELECT COALESCE(max(position), -1) + 1 FROM sticker_folders))",
            [name],
        )?;
        Ok(())
    }

    /// Gives a folder of the user another name, or removes it: its packs are in
    /// their own ones again. Returns whether there is one.
    pub fn change_sticker_folder(&self, id: &str, name: Option<&str>) -> Result<bool> {
        let Some(n) = id.strip_prefix("user:").and_then(|n| n.parse::<i64>().ok()) else { return Ok(false) };
        self.together(|s| {
            let Some(name) = name else {
                s.db.execute("UPDATE packs SET folder = NULL WHERE folder = ?1", [id])?;
                return Ok(s.db.execute("DELETE FROM sticker_folders WHERE n = ?1", [n])? > 0);
            };
            Ok(s.db.execute("UPDATE sticker_folders SET name = ?2 WHERE n = ?1", params![n, name])? > 0)
        })
    }

    /// The whole library, most recently used first, then in the order added.
    pub fn stickers(&self) -> Result<Vec<Sticker>> {
        let mut st = self.db.prepare("SELECT data FROM stickers ORDER BY last_used DESC, rowid")?;
        let mut out = Vec::new();
        for row in st.query_map([], |r| r.get::<_, String>(0))? {
            if let Ok(sticker) = serde_json::from_str(&row?) {
                out.push(sticker);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, ts: i64) -> Message {
        Message {
            account: "a".into(),
            chat: "c".into(),
            id: id.into(),
            sender: "s".into(),
            sender_name: "S".into(),
            outgoing: false,
            ts,
            content: Content::Text { body: format!("body {id}") },
            reply_to: None,
            reactions: vec![],
            status: Delivery::Sent,
            edited: false,
            played: false,
            error: None,
            mention: false,
            order: 0,
            replaces: None,
            ..Default::default()
        }
    }

    #[test]
    fn pages_messages_oldest_first() {
        let s = Store::in_memory();
        let all: Vec<Message> = (1..=5).map(|i| msg(&format!("m{i}"), i * 10)).collect();
        s.save_messages(&all).unwrap();

        let (page, more) = s.messages("a", "c", None, 2).unwrap();
        assert_eq!(page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["m4", "m5"]);
        assert!(more);

        let (page, more) = s.messages("a", "c", Some(40), 10).unwrap();
        assert_eq!(page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["m1", "m2", "m3"]);
        assert!(!more);
    }

    #[test]
    fn messages_of_one_time_stay_on_one_page() {
        let s = Store::in_memory();
        // Two pairs sent within the same second, as albums are.
        let times = [10, 20, 20, 30, 40, 40, 50];
        let all: Vec<Message> = times.iter().enumerate().map(|(i, ts)| msg(&format!("m{}", i + 1), *ts)).collect();
        s.save_messages(&all).unwrap();
        let ids = |page: &[Message]| page.iter().map(|m| m.id.clone()).collect::<Vec<_>>();

        // The limit falls between m5 and m6: both come.
        let (page, more) = s.messages("a", "c", None, 2).unwrap();
        assert_eq!(ids(&page), ["m5", "m6", "m7"]);
        assert!(more);
        // Paging by the time of the oldest message shown loses nothing.
        let mut seen = ids(&page);
        let mut before = page[0].ts;
        loop {
            let (page, more) = s.messages("a", "c", Some(before), 2).unwrap();
            seen.splice(0..0, ids(&page));
            if !more {
                break;
            }
            before = page[0].ts;
        }
        assert_eq!(seen, ["m1", "m2", "m3", "m4", "m5", "m6", "m7"]);

        // A page that ends exactly on a pair is not said to have more than it has.
        let (page, more) = s.messages("a", "c", Some(30), 2).unwrap();
        assert_eq!(ids(&page), ["m2", "m3"]);
        assert!(more);
        let (page, more) = s.messages("a", "c", Some(30), 3).unwrap();
        assert_eq!(ids(&page), ["m1", "m2", "m3"]);
        assert!(!more);
        // The newest of a pair is the one stored last.
        s.delete_message("a", "c", "m7").unwrap();
        assert_eq!(s.newest_message("a", "c").unwrap().unwrap().id, "m6");
    }

    #[test]
    fn batches_of_one_second_keep_the_order_of_their_network() {
        let s = Store::in_memory();
        let batch = |orders: &[i64]| orders.iter().map(|n| Message { order: *n, ..msg(&format!("m{n}"), 10) }).collect::<Vec<_>>();
        // A page of history cut within one second: its newer half comes first.
        s.save_messages(&batch(&[13, 14, 15])).unwrap();
        s.save_messages(&batch(&[11, 12])).unwrap();
        s.save_message(&msg("later", 20)).unwrap();
        s.save_message(&msg("earlier", 5)).unwrap();
        let ids = |before, limit| s.messages("a", "c", before, limit).unwrap().0.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(None, 10), ["earlier", "m11", "m12", "m13", "m14", "m15", "later"]);
        // Also where a page would end among them, which it does not.
        assert_eq!(ids(None, 3), ["m11", "m12", "m13", "m14", "m15", "later"]);
        assert_eq!(ids(Some(10), 3), ["earlier"]);
        s.delete_message("a", "c", "later").unwrap();
        assert_eq!(s.newest_message("a", "c").unwrap().unwrap().id, "m15");
        // A message that comes again, now with its number, takes its place.
        s.save_message(&msg("m0", 10)).unwrap();
        assert_eq!(ids(None, 1)[0], "m0");
        s.save_message(&Message { order: 16, ..msg("m0", 10) }).unwrap();
        assert_eq!(ids(None, 1).last().unwrap(), "m0");
    }

    #[test]
    fn finds_media_paths_with_json_extract() {
        let s = Store::in_memory();
        let with = |id: &str, media: Media| Message { content: Content::Media(media), ..msg(id, 10) };
        let kind = MediaKind::Video;
        s.save_message(&with("here", Media { kind, path: Some("/a.mp4".into()), thumbnail: Some("/a.jpg".into()), ..Default::default() })).unwrap();
        s.save_message(&with("not-here", Media { kind, thumbnail: Some("/b.jpg".into()), ..Default::default() })).unwrap();
        // What a message says is not taken for what it has.
        s.save_message(&Message { content: Content::Text { body: r#""path":"/c.mp4""#.into() }, ..msg("text", 10) }).unwrap();
        s.db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('a', 'c', 'broken', 1, '{')", []).unwrap();
        s.save_chat(&Chat { account: "a".into(), id: "c".into(), avatar: Some("/face.jpg".into()), ..Default::default() }).unwrap();
        s.save_chat(&Chat { account: "a".into(), id: "d".into(), ..Default::default() }).unwrap();
        let found = s.media_files().unwrap();
        assert_eq!(found.len(), 1);
        let expected = MediaFile {
            account: "a".into(),
            chat: "c".into(),
            id: "here".into(),
            ts: 10,
            kind,
            outgoing: false,
            status: Delivery::Sent,
            path: "/a.mp4".into(),
        };
        assert_eq!(found[0], expected);
        assert_eq!(s.pictures().unwrap(), ["/a.jpg", "/b.jpg", "/face.jpg"]);
    }

    #[test]
    fn every_file_of_a_chat_is_found_and_whoever_names_it() {
        let s = Store::in_memory();
        let named = |path: &str| Some(format!("/cache/media/a/{path}"));
        let media = Media { path: named("a.jpg"), thumbnail: named("thumb-a.jpg"), motion_path: named("a.mp4"), ..Default::default() };
        let reply = Some(ReplyPreview { thumbnail: named("thumb-b.jpg"), ..Default::default() });
        s.save_message(&Message { content: Content::Media(media), reply, ..msg("m1", 1) }).unwrap();
        let preview = Some(LinkPreview { image: named("thumb-page.jpg"), ..Default::default() });
        s.save_message(&Message { preview, ..msg("m2", 2) }).unwrap();
        s.save_message(&msg("m3", 3)).unwrap();
        s.db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('a', 'c', 'broken', 4, '{/media/')", []).unwrap();
        let elsewhere = Content::Media(Media { thumbnail: named("thumb-a.jpg"), ..Default::default() });
        s.save_message(&Message { chat: "d".into(), content: elsewhere, ..msg("m4", 5) }).unwrap();
        s.save_chat(&Chat { account: "a".into(), id: "d".into(), avatar: named("face.jpg"), ..Default::default() }).unwrap();

        let of = |names: &[&str]| names.iter().filter_map(|name| named(name)).collect::<Vec<_>>();
        let mut paths = s.paths_of("a", "c").unwrap();
        paths.sort();
        let all = ["a.jpg", "a.mp4", "thumb-a.jpg", "thumb-b.jpg", "thumb-page.jpg"];
        assert_eq!(paths, of(&all));
        assert_eq!(s.paths_of("a", "d").unwrap(), of(&["thumb-a.jpg"]));
        let mut found = Vec::new();
        s.each_text_with("/media/", |text| found.push(text.to_string())).unwrap();
        found.sort();
        assert_eq!(found, of(&["a.jpg", "a.mp4", "face.jpg", "thumb-a.jpg", "thumb-a.jpg", "thumb-b.jpg", "thumb-page.jpg"]));
    }

    fn ids(found: &[Message]) -> Vec<&str> {
        found.iter().map(|m| m.id.as_str()).collect()
    }

    fn attached(id: &str, ts: i64, kind: MediaKind, caption: Option<&str>) -> Message {
        let media = Media { kind, caption: caption.map(str::to_string), file_name: Some("sunset.jpg".into()), ..Default::default() };
        Message { content: Content::Media(media), ..msg(id, ts) }
    }

    #[test]
    fn search_matches_text_and_captions_not_keys() {
        let s = Store::in_memory();
        let says = |id: &str, ts, body: &str| Message { content: Content::Text { body: body.into() }, ..msg(id, ts) };
        s.save_messages(&[
            says("m1", 10, "The Sunset was red"),
            says("m2", 20, "It is 100% sure"),
            attached("m3", 30, MediaKind::Image, Some("SUNSET from the roof")),
            attached("m4", 40, MediaKind::File, None),
            says("m5", 50, "La CANCIÓN de los niños"),
            Message { content: Content::Notice { body: "sunset".into() }, ..msg("m6", 60) },
            Message { chat: "d".into(), ..says("m7", 70, "sunset elsewhere") },
            Message { account: "b".into(), ..says("m8", 80, "sunset of another account") },
        ])
        .unwrap();
        s.db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('a', 'c', 'broken', 1, '{')", []).unwrap();
        let find = |chat: Option<&str>, query: &str| s.search("a", chat, query, &Before::default(), 10).unwrap().0;
        assert_eq!(ids(&find(Some("c"), "sunset")), ["m3", "m1"]);
        assert_eq!(ids(&find(None, "sunset")), ["m7", "m3", "m1"]);
        // Letters that are not plain ones have two forms too.
        for query in ["canción", "CANCIÓN", "Ión de los NIÑ"] {
            assert_eq!(ids(&find(Some("c"), query)), ["m5"], "{query}");
        }
        assert!(find(None, "cancion").is_empty());
        // What is around the text is not a part of it, nor is a file's name.
        for query in ["body", "caption", "content", "media", "jpg", "\"", "{", "_unset", "s%t", "red\\"] {
            assert!(find(None, query).is_empty(), "{query}");
        }
        assert_eq!(ids(&find(None, "0% S")), ["m2"]);

        let page = |before: Before| s.search("a", None, "sunset", &before, 2).unwrap();
        let (first, more) = page(Before::default());
        assert_eq!((ids(&first), more), (vec!["m7", "m3"], true));
        let (second, more) = page(Before { ts: 30, id: Some("m3".into()) });
        assert_eq!((ids(&second), more), (vec!["m1"], false));
    }

    #[test]
    fn list_media_filters_by_kind_and_pages() {
        use MediaKind::*;
        let s = Store::in_memory();
        let kinds = [Image, Voice, Video, Image, File, Audio, Image, Sticker];
        let all: Vec<_> = kinds.iter().zip(1i64..).map(|(kind, n)| attached(&format!("m{n}"), n * 10, *kind, None)).collect();
        s.save_messages(&all).unwrap();
        s.save_message(&msg("text", 100)).unwrap();
        s.save_message(&Message { chat: "d".into(), ..attached("other", 5, Image, None) }).unwrap();
        let list = |kinds: &[MediaKind], before: Before, limit| {
            let (found, more) = s.list_media("a", "c", kinds, &before, limit).unwrap();
            (ids(&found).join(" "), more)
        };
        let from_the_end = Before::default;
        assert_eq!(list(&[], from_the_end(), 20), ("m8 m7 m6 m5 m4 m3 m2 m1".into(), false));
        assert_eq!(list(&[Voice, Audio], from_the_end(), 20), ("m6 m2".into(), false));
        assert_eq!(list(&[Image, Video], from_the_end(), 2), ("m7 m4".into(), true));
        assert_eq!(list(&[Image, Video], Before { ts: 40, id: None }, 2), ("m3 m1".into(), false));
    }

    #[test]
    fn paging_does_not_skip_messages_of_one_second() {
        let s = Store::in_memory();
        let all: Vec<_> = (1..=5).map(|n| attached(&format!("m{n}"), 1000, MediaKind::Image, Some("album"))).collect();
        s.save_messages(&all).unwrap();
        type Page<'a> = &'a dyn Fn(&Before) -> (Vec<Message>, bool);
        let media: Page = &|before| s.list_media("a", "c", &[MediaKind::Image], before, 2).unwrap();
        let found: Page = &|before| s.search("a", Some("c"), "album", before, 2).unwrap();
        for page in [media, found] {
            let (mut seen, mut before) = (Vec::new(), Before::default());
            loop {
                let (messages, more) = page(&before);
                assert!(messages.len() <= 2);
                let last = messages.last().unwrap();
                before = Before { ts: last.ts, id: Some(last.id.clone()) };
                seen.extend(messages);
                if !more {
                    break;
                }
            }
            assert_eq!(ids(&seen), ["m5", "m4", "m3", "m2", "m1"]);
            // The time alone goes past all of them.
            assert_eq!(page(&Before { ts: 1000, id: None }), (Vec::new(), false));
        }
    }

    #[test]
    fn what_a_message_replaces_is_not_kept_and_goes_with_it() {
        let s = Store::in_memory();
        let mine = |id: &str, ts| Message { outgoing: true, ..msg(id, ts) };
        s.save_messages(&[mine("local-2", 20), mine("local-1", 10), mine("locals", 5), msg("m1", 1)]).unwrap();
        assert_eq!(ids(&s.unsent("a", "c").unwrap()), ["local-1", "local-2"]);
        assert!(s.unsent("a", "d").unwrap().is_empty());
        let settled = Message { replaces: Some("local-1".into()), ..mine("m2", 11) };
        assert_eq!(s.rename_message("a", "c", "local-1", "m2", 1).unwrap(), Renamed::Moved);
        s.save_message(&settled).unwrap();
        assert_eq!(ids(&s.unsent("a", "c").unwrap()), ["local-2"]);
        assert_eq!(s.message("a", "c", "m2").unwrap().unwrap(), mine("m2", 11));
        s.save_message(&settled).unwrap();
        assert_eq!(s.message("a", "c", "m2").unwrap().unwrap().replaces, None);
    }

    #[test]
    fn upsert_replaces_and_account_delete_clears() {
        let s = Store::in_memory();
        s.save_message(&msg("m1", 10)).unwrap();
        let mut edited = msg("m1", 10);
        edited.edited = true;
        s.save_message(&edited).unwrap();
        assert!(s.message("a", "c", "m1").unwrap().unwrap().edited);
        assert_eq!(s.messages("a", "c", None, 10).unwrap().0.len(), 1);

        s.save_secret("a", "k", "v").unwrap();
        assert_eq!(s.secret("a", "k").unwrap().as_deref(), Some("v"));
        s.set_meta("job", "5").unwrap();
        s.set_meta("job", "6").unwrap();
        s.delete_account("a").unwrap();
        assert!(s.secret("a", "k").unwrap().is_none());
        assert_eq!((s.meta("job").unwrap().as_deref(), s.meta("none").unwrap()), (Some("6"), None));
        assert!(s.messages("a", "c", None, 10).unwrap().0.is_empty());
    }

    fn chat(id: &str) -> Chat {
        Chat { account: "a".into(), id: id.into(), ..Default::default() }
    }

    /// What the columns of a row say.
    fn columns<T: rusqlite::types::FromSql>(s: &Store, table: &str, columns: &[&str], id: &str) -> Vec<T> {
        let sql = format!("SELECT {} FROM {table} WHERE id = ?1", columns.join(", "));
        s.db.query_row(&sql, params![id], |r| (0..columns.len()).map(|n| r.get(n)).collect()).unwrap()
    }

    fn count(s: &Store, table: &str) -> i64 {
        s.db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }

    const OF_CHATS: [&str; 5] = ["archived", "pinned", "marked_unread", "unread", "muted_until"];

    #[test]
    fn chat_columns_follow_the_chat() {
        let s = Store::in_memory();
        let ana = Chat { name: "Peña Ñandú".into(), pinned: true, unread: 3, muted: true, muted_until: Some(70), ..chat("ana") };
        s.save_chat(&ana).unwrap();
        let of = |id: &str| (columns::<Option<i64>>(&s, "chats", &OF_CHATS, id), columns::<String>(&s, "chats", &["name"], id).remove(0));
        assert_eq!(of("ana"), (vec![Some(0), Some(1), Some(0), Some(3), Some(70)], "pena nandu".into()));
        // For good, archived, and with a mark; and which one it took over from
        // is told once.
        let changed = Chat { archived: true, marked_unread: true, unread: 0, muted_until: None, replaces: Some("x".into()), ..ana };
        s.save_chat(&changed).unwrap();
        assert_eq!(of("ana").0, [Some(1), Some(1), Some(1), Some(0), Some(0)]);
        assert_eq!(s.chat("a", "ana").unwrap().unwrap(), Chat { replaces: None, ..changed.clone() });
        // The end of a mute that is off says nothing.
        s.save_chat(&Chat { muted: false, muted_until: Some(9), name: "Ana".into(), ..changed }).unwrap();
        assert_eq!((of("ana").0[4], of("ana").1), (None, "ana".into()));

        // Who has something unread, and whether a mute still holds.
        s.save_chat(&chat("read")).unwrap();
        s.save_chat(&Chat { unread: 1, muted: true, muted_until: Some(50), last_ts: 5, ..chat("over") }).unwrap();
        s.save_chat(&Chat { unread: 1, muted: true, last_ts: 6, account: "b".into(), ..chat("always") }).unwrap();
        let unread = |account| s.unread_chats(account, 60).unwrap();
        let row = |account: &str, id: &str, archived, muted| (account.to_string(), id.to_string(), archived, muted);
        assert_eq!(unread(None), [row("b", "always", false, true), row("a", "over", false, false), row("a", "ana", true, false)]);
        assert_eq!(unread(Some("b")).len(), 1);
    }

    /// The unread chats of an account, those that are archived and those that
    /// are muted with a mark each.
    fn unread(s: &Store) -> Vec<String> {
        let marked = |(_, id, archived, muted)| format!("{id}{}{}", if archived { " archived" } else { "" }, if muted { " muted" } else { "" });
        s.unread_chats(None, 60).unwrap().into_iter().map(marked).collect()
    }

    #[test]
    fn unread_chats_reports_archived_apart() {
        let s = Store::in_memory();
        let of = |id, last_ts, unread, marked_unread, archived, muted| Chat { unread, marked_unread, archived, muted, last_ts, ..chat(id) };
        for chat in [
            of("read", 9, 0, false, false, false),
            of("new", 8, 1, false, false, false),
            of("marked", 7, 0, true, false, false),
            of("away", 6, 2, false, true, false),
            of("away and silent", 5, 0, true, true, true),
            of("silent", 4, 1, false, false, true),
        ] {
            s.save_chat(&chat).unwrap();
        }
        assert_eq!(unread(&s), ["new", "marked", "away archived", "away and silent archived muted", "silent muted"]);
    }

    #[test]
    fn a_topic_does_not_count_twice() {
        let s = Store::in_memory();
        s.save_chat(&Chat { unread: 2, shape: "forum".into(), pinned: true, ..chat("forum") }).unwrap();
        s.save_chat(&Chat { unread: 2, shape: "topic".into(), pinned: true, ..chat("topic") }).unwrap();
        assert_eq!((unread(&s), s.pinned_chats("a").unwrap()), (vec!["forum".to_string()], 1));
    }

    #[test]
    fn a_locked_chat_is_in_no_count() {
        let s = Store::in_memory();
        s.save_chat(&Chat { unread: 2, locked: true, ..chat("locked") }).unwrap();
        s.save_chat(&Chat { unread: 2, ..chat("open") }).unwrap();
        assert_eq!(unread(&s), ["open"]);
    }

    #[test]
    fn push_is_all_or_nothing() {
        let s = Store::in_memory();
        s.db.execute_batch("CREATE TRIGGER no BEFORE INSERT ON messages WHEN NEW.id = 'local-2' BEGIN SELECT RAISE(ABORT, 'no'); END").unwrap();
        let of = |id: &str| Row::new("a", "c", id, Outgoing::Text { body: id.into(), entities: Vec::new() }, SendOptions::default(), 1);
        let told = |id: &str| Message { outgoing: true, ..msg(id, 1) };
        assert!(s.outbox_push(&mut [of("local-1"), of("local-2")], &[told("local-1"), told("local-2")]).is_err());
        assert!(s.outbox_open().unwrap().is_empty() && s.message("a", "c", "local-1").unwrap().is_none());
        s.outbox_push(&mut [of("local-1")], &[told("local-1")]).unwrap();
        assert!(s.outbox_open().unwrap().len() == 1 && s.message("a", "c", "local-1").unwrap().is_some());
    }

    #[test]
    fn find_chats_escapes_wildcards() {
        let s = Store::in_memory();
        for (id, name, last_ts) in [("1", "100%", 1), ("2", "Canción de cuna", 2), ("3", "a_b", 3), ("4", "Cancionero", 4), ("5", "c:\\x", 5)] {
            s.save_chat(&Chat { name: name.into(), last_ts, ..chat(id) }).unwrap();
        }
        s.save_chat(&Chat { name: "Canción ajena".into(), account: "b".into(), last_ts: 9, ..chat("6") }).unwrap();
        let find = |account, query: &str, limit| {
            s.find_chats(account, &fold(query), limit).unwrap().iter().map(|c| c.id.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(find(None, "100%", 10), "1");
        assert_eq!(find(None, "%", 10), "1");
        assert_eq!(find(None, "_", 10), "3");
        assert_eq!(find(None, "\\", 10), "5");
        assert_eq!(find(None, "CANCION", 10), "6 4 2");
        assert_eq!((find(Some("a"), "canción", 10).as_str(), find(None, "canción", 1).as_str()), ("4 2", "6"));
        assert_eq!(find(Some("a"), "", 2), "5 4");
    }

    #[test]
    fn what_an_account_can_do_is_kept() {
        let s = Store::in_memory();
        let about = r#"{"id":"a","protocol":"demo","label":"A","display_name":null,"state":{"state":"online"}}"#;
        let account: Account = serde_json::from_str(about).unwrap();
        s.save_account(&account).unwrap();
        let of = |s: &Store| s.accounts().unwrap().remove(0);
        assert!(of(&s).caps.is_empty() && of(&s).limits == AccountLimits::default() && of(&s).saved_chat.is_none());
        let limits = AccountLimits { pinned_chats: Some(3), ..Default::default() };
        s.save_account_caps("a", &["chat.pin".into(), "msg.star".into()], &limits, Some("me")).unwrap();
        // Another name of the account does not take it away.
        s.save_account(&Account { label: "B".into(), ..account }).unwrap();
        let now = of(&s);
        assert_eq!((now.label.as_str(), now.caps.join(" ").as_str()), ("B", "chat.pin msg.star"));
        assert_eq!((now.limits, now.saved_chat.as_deref()), (limits, Some("me")));
    }

    #[test]
    fn transient_fields_are_not_stored() {
        let s = Store::in_memory();
        let kept = Message { album: Some("al".into()), starred: true, expires: Some(99), reply_to: Some("m0".into()), ..msg("m1", 10) };
        let handed_out = Message {
            actions: vec!["edit".into()],
            edit_until: Some(1),
            delete_until: Some(2),
            replaces: Some("local-1".into()),
            ..kept.clone()
        };
        s.save_messages(std::slice::from_ref(&handed_out)).unwrap();
        assert_eq!(s.message("a", "c", "m1").unwrap().unwrap(), kept);
        assert_eq!(*for_store(&handed_out), kept);
        assert_eq!(columns::<Option<String>>(&s, "messages", &["album", "reply_to"], "m1"), [Some("al".into()), Some("m0".into())]);
        assert_eq!(columns::<Option<i64>>(&s, "messages", &["starred", "pinned", "expires"], "m1"), [Some(1), Some(0), Some(99)]);
        // The columns follow a change.
        s.save_message(&Message { pinned: true, ..msg("m1", 10) }).unwrap();
        assert_eq!(columns::<Option<String>>(&s, "messages", &["album", "reply_to"], "m1"), [None, None]);
        assert_eq!(columns::<Option<i64>>(&s, "messages", &["starred", "pinned", "expires"], "m1"), [Some(0), Some(1), None]);
    }

    fn part(id: &str, ts: i64, album: &str) -> Message {
        Message { album: Some(album.into()), ..attached(id, ts, MediaKind::Image, None) }
    }

    #[test]
    fn a_page_never_cuts_an_album() {
        let s = Store::in_memory();
        s.save_messages(&[
            msg("m1", 1),
            part("p1", 10, "al"),
            part("p2", 11, "al"),
            part("p3", 12, "al"),
            part("p4", 13, "al"),
            msg("m2", 20),
        ])
        .unwrap();
        let page = |before, limit| {
            let (messages, more) = s.messages("a", "c", before, limit).unwrap();
            (ids(&messages).join(" "), more)
        };
        assert_eq!(page(None, 2), ("p1 p2 p3 p4 m2".into(), true));
        assert_eq!(page(None, 1), ("m2".into(), true));
        assert_eq!(page(Some(10), 2), ("m1".into(), false));
        // One that ends with an album is not said to have more than it has.
        s.delete_message("a", "c", "m1").unwrap();
        assert_eq!(page(None, 3), ("p1 p2 p3 p4 m2".into(), false));
        // Two albums one after the other are two.
        s.save_messages(&[part("q1", 5, "other"), part("q2", 6, "other")]).unwrap();
        assert_eq!(page(None, 2), ("p1 p2 p3 p4 m2".into(), true));
        assert_eq!(ids(&s.album("a", "c", "al").unwrap()), ["p1", "p2", "p3", "p4"]);
        assert!(s.album("a", "c", "none").unwrap().is_empty() && s.album("b", "c", "al").unwrap().is_empty());
        // Reading a page takes the index, not a sort of the whole chat.
        let plan = |sql: &str| -> String {
            let mut st = s.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let steps = st.query_map([], |r| r.get::<_, String>(3)).unwrap().map(Result::unwrap);
            steps.collect::<Vec<_>>().join("; ")
        };
        let page = plan("SELECT data, ts, album FROM messages WHERE account = 'a' AND chat = 'c' AND ts < 9 ORDER BY ts DESC, ord DESC, rowid DESC");
        assert!(page.contains("messages_by_time") && !page.contains("TEMP"), "{page}");
        for order in ["<", ">="] {
            let page = plan(&format!(
                "SELECT data, ts, album FROM messages WHERE account = 'a' AND chat = 'c' AND (ts, ord, rowid) {order} (9, 0, 0) ORDER BY ts, ord, rowid"
            ));
            assert!(page.contains("messages_by_time") && !page.contains("TEMP"), "{page}");
        }
    }

    #[test]
    fn starred_pages_by_time_and_id() {
        let s = Store::in_memory();
        let starred = |id: &str, ts| Message { starred: true, ..msg(id, ts) };
        let mut all: Vec<_> = (1..=5).map(|n| starred(&format!("m{n}"), 1000)).collect();
        all.extend([msg("plain", 1000), Message { chat: "d".into(), ..starred("d1", 1000) }]);
        all.push(Message { account: "b".into(), ..starred("b1", 2000) });
        s.save_messages(&all).unwrap();
        let pages = |account, chat| {
            let (mut seen, mut cursor) = (Vec::new(), None);
            loop {
                let (page, more) = s.starred(account, chat, cursor, 2).unwrap();
                assert!(page.len() <= 2);
                let last = page.last().unwrap();
                // As it travels to an interface and back.
                cursor = Some(parse_cursor(&format!("{}:{}", last.ts, last.id)).unwrap());
                seen.extend(page.iter().map(|m| m.id.clone()));
                if !more {
                    return seen.join(" ");
                }
            }
        };
        assert_eq!(pages(Some("a"), Some("c")), "m5 m4 m3 m2 m1");
        assert_eq!(pages(Some("a"), None), "m5 m4 m3 m2 m1 d1");
        assert_eq!(pages(None, None), "b1 m5 m4 m3 m2 m1 d1");
        // An id may hold what stands between the two.
        assert_eq!(parse_cursor("12:$a:server").unwrap(), (12, "$a:server".into()));
        for bad in ["", "12", "x:m1", ":m1"] {
            assert_eq!(parse_cursor(bad).unwrap_err().to_string(), "Bad cursor", "{bad}");
        }
    }

    #[test]
    fn pins_and_what_disappears_are_found() {
        let s = Store::in_memory();
        assert_eq!(s.next_expiry().unwrap(), None);
        let all = [("m1", 1, true, Some(50)), ("m2", 2, false, Some(40)), ("m3", 3, true, None), ("m4", 4, false, Some(60))];
        s.save_messages(&all.map(|(id, ts, pinned, expires)| Message { pinned, expires, ..msg(id, ts) })).unwrap();
        assert_eq!(ids(&s.pinned("a", "c").unwrap()), ["m3", "m1"]);
        assert!(s.pinned("a", "d").unwrap().is_empty());
        assert_eq!(s.next_expiry().unwrap(), Some(40));
        assert_eq!(ids(&s.expired(50, 10).unwrap()), ["m2", "m1"]);
        assert_eq!(ids(&s.expired(50, 1).unwrap()), ["m2"]);
        assert!(s.expired(39, 10).unwrap().is_empty());
    }

    #[test]
    fn window_returns_both_sides_and_flags() {
        let s = Store::in_memory();
        s.save_messages(&(1..=9).map(|n| msg(&format!("m{n}"), n * 10)).collect::<Vec<_>>()).unwrap();
        let window = |ts, id: &str, before, after| {
            let (found, older, newer) = s.window("a", "c", ts, id, before, after).unwrap();
            (ids(&found).join(" "), older, newer)
        };
        assert_eq!(window(50, "m5", 2, 1), ("m3 m4 m5 m6".into(), true, true));
        assert_eq!(window(50, "m5", 4, 4), ("m1 m2 m3 m4 m5 m6 m7 m8 m9".into(), false, false));
        assert_eq!(window(50, "m5", 0, 0), ("m5".into(), true, true));
        assert_eq!(window(10, "m1", 3, 1), ("m1 m2".into(), false, true));
        // A message that is not here stands for its time.
        assert_eq!(window(55, "gone", 1, 1), ("m5 m6".into(), true, true));
        assert_eq!(window(5, "gone", 1, 1), ("m1".into(), false, true));
        // One time holds together, and so does an album, on both sides.
        let s = Store::in_memory();
        s.save_messages(&[msg("a1", 1), part("p1", 2, "al"), part("p2", 3, "al"), msg("x", 4), msg("y", 4), msg("z", 4), msg("b1", 5)]).unwrap();
        let (found, older, newer) = s.window("a", "c", 4, "y", 1, 1).unwrap();
        assert_eq!((ids(&found).join(" "), older, newer), ("x y z".into(), true, true));
        let (found, older, _) = s.window("a", "c", 4, "x", 1, 0).unwrap();
        assert_eq!((ids(&found)[..2].join(" "), older), ("p1 p2".into(), true));
    }

    #[test]
    fn rename_keeps_the_rowid_and_the_order() {
        let s = Store::in_memory();
        s.save_messages(&[msg("m1", 10), msg("local-1", 10), msg("m3", 10)]).unwrap();
        let row = |id: &str| columns::<i64>(&s, "messages", &["rowid"], id)[0];
        let place = row("local-1");
        assert_eq!(s.rename_message("a", "c", "local-1", "$new:'\"server", 5).unwrap(), Renamed::Moved);
        assert_eq!(ids(&s.messages("a", "c", None, 10).unwrap().0), ["m1", "$new:'\"server", "m3"]);
        assert_eq!(row("$new:'\"server"), place);
        assert_eq!(s.alias("a", "c", "local-1").unwrap().as_deref(), Some("$new:'\"server"));
        assert_eq!(s.message_called("a", "c", "local-1").unwrap().unwrap().id, "$new:'\"server");
        // Once more there is nothing under the old id, and nothing changes.
        assert_eq!(s.rename_message("a", "c", "local-1", "$new:'\"server", 6).unwrap(), Renamed::Missing);
        assert_eq!(s.rename_message("a", "c", "m1", "m1", 6).unwrap(), Renamed::Moved);
        assert_eq!((count(&s, "messages"), count(&s, "aliases")), (3, 1));
    }

    #[test]
    fn rename_onto_an_existing_row_folds() {
        let s = Store::in_memory();
        s.save_messages(&[msg("local-1", 10), msg("m2", 11)]).unwrap();
        assert_eq!(s.rename_message("a", "c", "local-1", "m2", 5).unwrap(), Renamed::Folded);
        assert_eq!(s.messages("a", "c", None, 10).unwrap().0, [msg("m2", 11)]);
        assert_eq!(s.name_of("a", "c", "local-1").unwrap(), "m2");
        // What is not here gets its other name all the same.
        assert_eq!(s.rename_message("a", "c", "x", "y", 5).unwrap(), Renamed::Missing);
        assert_eq!(s.name_of("a", "c", "x").unwrap(), "y");
        // The names of one chat are not those of another.
        assert_eq!(s.name_of("a", "d", "x").unwrap(), "x");
    }

    #[test]
    fn alias_chains_are_flattened() {
        let s = Store::in_memory();
        s.set_alias("a", "c", "a", "b", 1).unwrap();
        s.set_alias("a", "c", "b", "c", 2).unwrap();
        assert_eq!(["a", "b", "c"].map(|id| s.name_of("a", "c", id).unwrap()), ["c", "c", "c"]);
        // Also when the name that is given leads on already.
        s.set_alias("a", "c", "z", "a", 3).unwrap();
        assert_eq!(s.name_of("a", "c", "z").unwrap(), "c");
        // No message is another name of itself, not even in a circle.
        s.set_alias("a", "c", "c", "c", 4).unwrap();
        s.set_alias("a", "c", "c", "a", 4).unwrap();
        assert!(s.alias("a", "c", "c").unwrap().is_none());
        // Unless the names change places: the one that is stored counts.
        s.save_message(&msg("c", 1)).unwrap();
        s.rename_message("a", "c", "c", "a", 5).unwrap();
        assert_eq!(["a", "b", "c", "z"].map(|id| s.name_of("a", "c", id).unwrap()), ["a", "a", "a", "a"]);
    }

    #[test]
    fn local_aliases_expire_and_others_stay() {
        let s = Store::in_memory();
        s.set_alias("a", "c", "local-1", "m1", 10).unwrap();
        s.set_alias("a", "c", "local-2", "m2", 20).unwrap();
        s.set_alias("a", "c", "child", "m1", 10).unwrap();
        assert_eq!(s.drop_local_aliases(20).unwrap(), 1);
        assert_eq!(["local-1", "local-2", "child"].map(|id| s.name_of("a", "c", id).unwrap()), ["local-1", "m2", "m1"]);
        s.delete_chat("a", "c").unwrap();
        assert_eq!(count(&s, "aliases"), 0);
    }

    #[test]
    fn replies_follow_a_rename() {
        let s = Store::in_memory();
        let answer = |id: &str, to: &str| Message { reply_to: Some(to.into()), ..msg(id, 20) };
        s.save_messages(&[msg("local-1", 10), answer("m2", "local-1"), answer("local-3", "local-1"), answer("m4", "m2")]).unwrap();
        s.save_message(&Message { chat: "d".into(), ..answer("m5", "local-1") }).unwrap();
        s.rename_message("a", "c", "local-1", "m1", 5).unwrap();
        let to = |chat: &str, id: &str| s.message("a", chat, id).unwrap().unwrap().reply_to.unwrap();
        assert_eq!([to("c", "m2"), to("c", "local-3"), to("c", "m4"), to("d", "m5")], ["m1", "m1", "m2", "local-1"]);
        assert_eq!(columns::<Option<String>>(&s, "messages", &["reply_to"], "m2"), [Some("m1".to_string())]);
    }

    #[test]
    fn a_rename_uses_the_index() {
        let s = Store::in_memory();
        let mut st = s.db.prepare(&format!("EXPLAIN QUERY PLAN {FOLLOW}")).unwrap();
        let plan: Vec<String> = st.query_map(["a", "c", "x", "y"], |r| r.get(3)).unwrap().map(Result::unwrap).collect();
        assert!(plan.iter().any(|step| step.contains("messages_reply")), "{plan:?}");
        assert!(!plan.iter().any(|step| step.starts_with("SCAN")), "{plan:?}");
    }

    #[test]
    fn hidden_rows_survive_a_chat_delete() {
        let s = Store::in_memory();
        s.save_chat(&chat("c")).unwrap();
        s.save_message(&msg("m1", 1)).unwrap();
        s.hide("a", "c", "m0", 5).unwrap();
        s.hide("a", "c", "m0", 6).unwrap();
        s.set_cleared_before("a", "c", 70).unwrap();
        s.delete_chat("a", "c").unwrap();
        assert!(s.is_hidden("a", "c", "m0").unwrap() && !s.is_hidden("a", "c", "m1").unwrap() && !s.is_hidden("a", "d", "m0").unwrap());
        assert_eq!(s.hidden_in("a", "c").unwrap(), HashSet::from(["m0".to_string()]));
        assert_eq!((s.cleared_before("a", "c").unwrap(), s.cleared_before("a", "d").unwrap()), (70, 0));
        // Coming back shows the history, but not what was taken out of it.
        s.reopen("a", "c").unwrap();
        assert!(s.cleared_before("a", "c").unwrap() == 0 && s.is_hidden("a", "c", "m0").unwrap());
        // A tombstone follows its message to another id.
        s.rename_message("a", "c", "m0", "m9", 7).unwrap();
        assert!(s.is_hidden("a", "c", "m9").unwrap() && !s.is_hidden("a", "c", "m0").unwrap());
        // One that is here under its other name is here.
        s.save_message(&msg("m1", 1)).unwrap();
        s.rename_message("a", "c", "m9", "m1", 8).unwrap();
        assert_eq!(count(&s, "hidden"), 0);
        s.hide("a", "c", "m2", 9).unwrap();
        s.save_message(&Message { chat: "d".into(), ..msg("m2", 2) }).unwrap();
        s.hide("a", "c", "m3", 9).unwrap();
        s.save_chat(&chat("c")).unwrap();
        s.rename_chat("a", "c", "d", None).unwrap();
        assert_eq!(s.hidden_in("a", "d").unwrap(), HashSet::from(["m3".to_string()]));
        s.delete_account("a").unwrap();
        assert_eq!((count(&s, "hidden"), count(&s, "chat_local")), (0, 0));
    }

    #[test]
    fn clear_keeps_starred_when_asked() {
        let s = Store::in_memory();
        let all = [Message { starred: true, ..msg("star", 1) }, msg("m1", 2), msg("local-1", 3), msg("later", 90)];
        s.save_messages(&all).unwrap();
        assert_eq!(s.clear_chat("a", "c", 50, true).unwrap(), ["m1"]);
        assert_eq!(ids(&s.messages("a", "c", None, 9).unwrap().0), ["star", "local-1", "later"]);
        assert_eq!(s.clear_chat("a", "c", 50, false).unwrap(), ["star"]);
    }

    #[test]
    fn clear_returns_what_it_removed() {
        let s = Store::in_memory();
        s.save_messages(&[msg("m1", 1), msg("m2", 2)]).unwrap();
        s.save_message(&Message { chat: "d".into(), ..msg("d1", 1) }).unwrap();
        s.db.execute("INSERT INTO messages(account, chat, id, ts, data) VALUES('a', 'c', 'broken', 1, '{')", []).unwrap();
        let mut gone = s.clear_chat("a", "c", 50, false).unwrap();
        gone.sort();
        assert_eq!(gone, ["broken", "m1", "m2"]);
        assert!(s.clear_chat("a", "c", 50, false).unwrap().is_empty());
        assert_eq!(count(&s, "messages"), 1);
    }

    #[test]
    fn repaired_rows_go_after_a_month() {
        let s = Store::in_memory();
        s.save_messages(&[msg("m1", 1), msg("m2", 2)]).unwrap();
        s.keep_aside(&msg("copy", 1), "m1", "alias", 100).unwrap();
        s.keep_aside(&msg("other", 1), "m2", "alias", 200).unwrap();
        assert_eq!(s.drop_repaired(200).unwrap(), 1);
        assert_eq!(columns::<String>(&s, "repaired", &["kept", "why"], "other"), ["m2", "alias"]);
    }

    #[test]
    fn a_deleted_message_takes_its_repaired_copy_along() {
        let s = Store::in_memory();
        let aside = || {
            s.save_messages(&[msg("m1", 1), msg("m2", 2)]).unwrap();
            for kept in ["m1", "m2"] {
                s.keep_aside(&msg(&format!("copy-{kept}"), 1), kept, "alias", 100).unwrap();
            }
        };
        let left = || {
            let left = count(&s, "repaired");
            s.db.execute("DELETE FROM repaired", []).unwrap();
            left
        };
        // Deleted for everybody, taken off this device, and hidden there.
        aside();
        s.save_message(&Message { content: Content::Deleted, ..msg("m1", 1) }).unwrap();
        assert_eq!(left(), 1);
        aside();
        s.delete_message("a", "c", "m1").unwrap();
        assert_eq!(left(), 1);
        aside();
        s.hide("a", "c", "m1", 5).unwrap();
        assert_eq!(left(), 1);
        // With the chat, cleared or gone, and with the account.
        aside();
        s.clear_chat("a", "c", 1, false).unwrap();
        assert_eq!(left(), 1);
        aside();
        s.delete_chat("a", "c").unwrap();
        assert_eq!(left(), 0);
        aside();
        s.delete_account("a").unwrap();
        assert_eq!(left(), 0);
        // One that got another id is still the one that is kept.
        aside();
        s.rename_message("a", "c", "m1", "m3", 5).unwrap();
        s.delete_message("a", "c", "m3").unwrap();
        assert_eq!(left(), 1);
    }

    #[test]
    fn together_is_all_or_nothing() {
        let s = Store::in_memory();
        let failed: Result<()> = s.together(|s| {
            s.save_messages(&[msg("m1", 1)])?;
            s.together(|s| s.save_message(&msg("m2", 2)))?;
            Err(anyhow!("no"))
        });
        assert!(failed.is_err());
        assert_eq!(count(&s, "messages"), 0);
        s.together(|s| s.save_message(&msg("m2", 2))).unwrap();
        assert_eq!(count(&s, "messages"), 1);
    }

    #[test]
    fn a_chat_goes_on_under_another_id() {
        let s = Store::in_memory();
        let old = Chat { muted: true, muted_until: Some(9), draft: Some("hi".into()), unread: 2, last_ts: 30, preview: "old".into(), ..chat("c") };
        let new = Chat { muted: true, muted_until: Some(5), unread: 1, last_ts: 10, preview: "new".into(), name: "New".into(), ..chat("d") };
        s.save_chat(&old).unwrap();
        s.save_chat(&new).unwrap();
        s.save_messages(&[msg("m1", 10), msg("m2", 20)]).unwrap();
        s.save_message(&Message { chat: "d".into(), edited: true, ..msg("m2", 20) }).unwrap();
        s.set_alias("a", "c", "child", "m1", 1).unwrap();
        s.set_alias("a", "d", "m1", "m2", 1).unwrap();
        s.hide("a", "c", "m0", 1).unwrap();
        s.set_cleared_before("a", "c", 7).unwrap();
        let from_there = Message { chat: "e".into(), reply_to: Some("m1".into()), ..msg("e1", 40) };
        let reply = Some(ReplyPreview { chat: Some("c".into()), ..Default::default() });
        s.save_message(&Message { reply, ..from_there }).unwrap();

        let chat = s.rename_chat("a", "c", "d", None).unwrap().unwrap();
        assert_eq!((chat.id.as_str(), chat.name.as_str(), chat.unread, chat.preview.as_str()), ("d", "New", 3, "old"));
        assert_eq!((chat.last_ts, chat.muted_until, chat.draft.as_deref()), (30, Some(9), Some("hi")));
        assert_eq!(s.chat("a", "d").unwrap().unwrap(), chat);
        assert!(s.chat("a", "c").unwrap().is_none());
        // Of a message in both, that of the new chat stays.
        let there = s.messages("a", "d", None, 10).unwrap().0;
        assert_eq!(there.iter().map(|m| (m.id.as_str(), m.chat.as_str(), m.edited)).collect::<Vec<_>>(), [("m1", "d", false), ("m2", "d", true)]);
        assert_eq!(s.name_of("a", "d", "child").unwrap(), "m2");
        assert!(s.is_hidden("a", "d", "m0").unwrap());
        assert_eq!((s.cleared_before("a", "d").unwrap(), s.cleared_before("a", "c").unwrap()), (7, 0));
        assert_eq!(s.message("a", "e", "e1").unwrap().unwrap().reply.unwrap().chat.as_deref(), Some("d"));
        for table in ["messages", "aliases", "hidden", "chat_local", "repaired"] {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE chat = 'c'");
            assert_eq!(s.db.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0, "{table}");
        }
        // There is no such chat any more, and none goes on in itself.
        assert!(s.rename_chat("a", "c", "d", None).unwrap().is_none() && s.rename_chat("a", "d", "d", None).unwrap().is_none());
        // Without an end is later than any end.
        s.save_chat(&Chat { muted: true, muted_until: None, ..old }).unwrap();
        assert_eq!(s.rename_chat("a", "c", "d", None).unwrap().map(|c| (c.muted, c.muted_until)), Some((true, None)));
    }

    #[test]
    fn a_prefix_moves_the_references() {
        let s = Store::in_memory();
        s.save_chat(&Chat { pinned_message: Some("1".into()), ..chat("c") }).unwrap();
        let answer = |id: &str, to: &str| Message { reply_to: Some(to.into()), ..msg(id, 20) };
        s.save_messages(&[part("1", 1, "al"), part("2", 2, "al"), answer("3", "1"), answer("local-4", "2"), answer("5", "local-4")]).unwrap();
        // An answer to a message of a third chat.
        let elsewhere = Some(ReplyPreview { chat: Some("e".into()), ..Default::default() });
        s.save_message(&Message { reply: elsewhere, ..answer("6", "1") }).unwrap();
        s.save_message(&Message { chat: "d".into(), ..answer("1", "9") }).unwrap();
        let of_old = Some(ReplyPreview { chat: Some("c".into()), ..Default::default() });
        s.save_message(&Message { chat: "e".into(), reply: of_old, ..answer("e1", "2") }).unwrap();
        s.set_alias("a", "c", "7", "1", 1).unwrap();
        s.hide("a", "c", "8", 1).unwrap();
        s.keep_aside(&msg("0", 1), "1", "alias", 1).unwrap();

        let chat = s.rename_chat("a", "c", "d", Some("g")).unwrap().unwrap();
        assert_eq!(chat.pinned_message.as_deref(), Some("g1"));
        let all = s.messages("a", "d", None, 20).unwrap().0;
        let told: Vec<_> = all.iter().map(|m| (m.id.as_str(), m.reply_to.as_deref(), m.album.as_deref(), m.frozen)).collect();
        assert_eq!(told, [
            ("g1", None, Some("gal"), true),
            ("g2", None, Some("gal"), true),
            ("g3", Some("g1"), None, true),
            // What was not sent keeps its id and can still be sent.
            ("local-4", Some("g2"), None, false),
            ("g5", Some("local-4"), None, true),
            ("g6", Some("1"), None, true),
            ("1", Some("9"), None, false),
        ]);
        assert_eq!(columns::<Option<String>>(&s, "messages", &["reply_to", "album"], "g3"), [Some("g1".into()), None]);
        assert_eq!(s.message("a", "e", "e1").unwrap().unwrap().reply_to.as_deref(), Some("g2"));
        // A name of the old chat is another message's in the new one.
        assert_eq!(s.name_of("a", "d", "7").unwrap(), "7");
        assert!(s.is_hidden("a", "d", "g8").unwrap() && !s.is_hidden("a", "d", "8").unwrap());
        assert_eq!(columns::<String>(&s, "repaired", &["chat", "kept"], "g0"), ["d", "g1"]);
    }

    #[test]
    fn a_prefix_keeps_two_messages_with_one_number_apart() {
        let s = Store::in_memory();
        s.save_chat(&chat("c")).unwrap();
        s.save_message(&msg("57", 1)).unwrap();
        s.save_message(&Message { chat: "d".into(), edited: true, ..msg("57", 2) }).unwrap();
        s.rename_chat("a", "c", "d", Some("g")).unwrap();
        let all = s.messages("a", "d", None, 9).unwrap().0;
        assert_eq!(all.iter().map(|m| (m.id.as_str(), m.edited, m.frozen)).collect::<Vec<_>>(), [("g57", false, true), ("57", true, false)]);
    }

    #[test]
    fn without_a_prefix_nothing_is_frozen() {
        let s = Store::in_memory();
        s.save_chat(&chat("c")).unwrap();
        s.save_message(&msg("57", 1)).unwrap();
        s.rename_chat("a", "c", "d", None).unwrap();
        assert_eq!(s.messages("a", "d", None, 9).unwrap().0, [Message { chat: "d".into(), ..msg("57", 1) }]);
    }
}
