//! The daemon's database: accounts, chats, message history and small secrets.
//!
//! Chats and messages are kept as JSON next to the few columns queries need,
//! so the model can grow without migrations.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use confluence_core::model::*;

use crate::schema;

/// Why a message that the last run was still sending was not sent.
pub const STOPPED: &str = "The service stopped before this was sent";

/// What the id of a message that was made here begins with, until its network
/// gives it one.
pub const LOCAL: &str = "local-";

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

/// How a message is written down. Which one it took the place of is told once,
/// and is not a part of it.
fn written(m: &Message) -> Result<String> {
    Ok(match &m.replaces {
        Some(_) => serde_json::to_string(&Message { replaces: None, ..m.clone() })?,
        None => serde_json::to_string(m)?,
    })
}

fn save_all(db: &Connection, messages: &[Message]) -> Result<()> {
    let mut st = db.prepare(
        "INSERT INTO messages(account, chat, id, ts, ord, data) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(account, chat, id) DO UPDATE SET ts = ?4, ord = ?5, data = ?6",
    )?;
    for m in messages {
        st.execute(params![m.account, m.chat, m.id, m.ts, m.order, written(m)?])?;
    }
    Ok(())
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

    #[cfg(test)]
    pub fn in_memory() -> Self {
        let mut db = Connection::open_in_memory().unwrap();
        schema::prepare(&mut db, None).unwrap();
        Store { db, path: None }
    }

    /// A fact about the database that is kept in it: how far a job that goes
    /// through it has come, or that it is done.
    #[allow(dead_code)]
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        schema::meta(&self.db, key)
    }

    #[allow(dead_code)]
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

    pub fn accounts(&self) -> Result<Vec<StoredAccount>> {
        let mut st = self.db.prepare("SELECT id, protocol, label, display_name FROM accounts ORDER BY rowid")?;
        let rows = st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, protocol, label, display_name) = row?;
            // An account of a protocol this build does not know is left alone.
            if let Some(protocol) = Protocol::parse(&protocol) {
                out.push(StoredAccount { id, protocol, label, display_name });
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

    pub fn delete_account(&self, account: &str) -> Result<()> {
        for table in ["messages", "chats", "secrets"] {
            self.db.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account])?;
        }
        self.db.execute("DELETE FROM accounts WHERE id = ?1", params![account])?;
        Ok(())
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
        self.db.execute(
            "INSERT INTO chats(account, id, last_ts, data) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(account, id) DO UPDATE SET last_ts = ?3, data = ?4",
            params![chat.account, chat.id, chat.last_ts, serde_json::to_string(chat)?],
        )?;
        Ok(())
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

    /// The networks that the chats of each account say they are of.
    pub fn networks(&self) -> Result<Vec<(String, Option<String>)>> {
        let mut st = self.db.prepare(
            "SELECT DISTINCT account, CASE WHEN json_valid(data) THEN json_extract(data, '$.network') END FROM chats",
        )?;
        Ok(st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_chat(&self, account: &str, chat: &str) -> Result<()> {
        self.db.execute("DELETE FROM messages WHERE account = ?1 AND chat = ?2", params![account, chat])?;
        self.db.execute("DELETE FROM chats WHERE account = ?1 AND id = ?2", params![account, chat])?;
        Ok(())
    }

    /// Deletes the messages of a chat until that time and returns their ids.
    /// Those that were not sent yet stay and, when that is wanted, the starred
    /// ones too.
    pub fn clear_chat(&self, account: &str, chat: &str, until: Timestamp, keep_starred: bool) -> Result<Vec<String>> {
        // What was not sent yet is told by its id as in `unsent`.
        let mut st = self.db.prepare(
            "DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND ts <= ?3 AND NOT (id >= 'local-' AND id < 'local.')
             AND NOT (?4 AND CASE WHEN json_valid(data) THEN coalesce(json_extract(data, '$.starred'), 0) ELSE 0 END)
             RETURNING id",
        )?;
        Ok(st.query_map(params![account, chat, until, keep_starred], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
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
        let data: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3",
                params![account, chat, id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    pub fn save_message(&self, m: &Message) -> Result<()> {
        save_all(&self.db, std::slice::from_ref(m))
    }

    pub fn save_messages(&mut self, messages: &[Message]) -> Result<()> {
        self.settle(messages, &[])
    }

    /// Stores messages and deletes those whose place they take, all of it or
    /// nothing.
    pub fn settle(&mut self, messages: &[Message], replaced: &[Message]) -> Result<()> {
        let tx = self.db.transaction()?;
        for m in replaced {
            tx.execute("DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3", params![m.account, m.chat, m.id])?;
        }
        save_all(&tx, messages)?;
        tx.commit()?;
        Ok(())
    }

    /// The messages of a chat that were made here and have no id of their
    /// network yet, whether they are on their way or failed, oldest first.
    pub fn unsent(&self, account: &str, chat: &str) -> Result<Vec<Message>> {
        // As `LIKE 'local-%'`, but found by the index: `.` comes after `-`.
        let mut st = self.db.prepare(
            "SELECT data FROM messages WHERE account = ?1 AND chat = ?2 AND id >= 'local-' AND id < 'local.'
             ORDER BY ts, rowid",
        )?;
        let rows = st.query_map(params![account, chat], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.iter().filter_map(|data| serde_json::from_str(data).ok()).collect())
    }

    /// Up to `limit` messages whose text or caption contains `query`, newest
    /// first, of one chat or of the whole account, and whether there are more.
    pub fn search(
        &self,
        account: &str,
        chat: Option<&str>,
        query: &str,
        before: &Before,
        limit: usize,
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
            if !text.is_some_and(|text| text.to_lowercase().contains(&wanted)) {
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
        self.db.execute(
            "DELETE FROM messages WHERE account = ?1 AND chat = ?2 AND id = ?3",
            params![account, chat, id],
        )?;
        Ok(())
    }

    /// Up to `limit` messages older than `before`, oldest first, and whether
    /// the store holds more before them. Among those of one time their
    /// `order` counts, and then which was stored first.
    ///
    /// A time is all a client has to ask for the next page with, and several
    /// messages may share one (some networks count in whole seconds). Those
    /// are never split between two pages, so a page can hold more than
    /// `limit`.
    pub fn messages(&self, account: &str, chat: &str, before: Option<Timestamp>, limit: u32) -> Result<(Vec<Message>, bool)> {
        let before = before.unwrap_or(Timestamp::MAX);
        let limit = limit.max(1) as usize;
        let row = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, Timestamp>(1)?));
        let mut st = self.db.prepare(
            "SELECT data, ts FROM messages WHERE account = ?1 AND chat = ?2 AND ts < ?3
             ORDER BY ts DESC, ord DESC, rowid DESC LIMIT ?4",
        )?;
        // One extra row tells whether there is more.
        let mut rows =
            st.query_map(params![account, chat, before, limit as i64 + 1], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut more = rows.len() > limit;
        if more {
            let oldest = rows[limit - 1].1;
            if rows[limit].1 == oldest {
                // The page would end among messages of one time: all of them go in.
                rows.retain(|(_, ts)| *ts > oldest);
                let mut st = self.db.prepare(
                    "SELECT data, ts FROM messages WHERE account = ?1 AND chat = ?2 AND ts = ?3 ORDER BY ord DESC, rowid DESC",
                )?;
                for same in st.query_map(params![account, chat, oldest], row)? {
                    rows.push(same?);
                }
                more = self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE account = ?1 AND chat = ?2 AND ts < ?3)",
                    params![account, chat, oldest],
                    |r| r.get(0),
                )?;
            } else {
                rows.truncate(limit);
            }
        }
        let mut out: Vec<Message> = rows.iter().filter_map(|(data, _)| serde_json::from_str(data).ok()).collect();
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
    pub fn clear_paths(&mut self, files: &[MediaFile]) -> Result<()> {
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

    /// Marks as failed the outgoing messages a previous run of the daemon
    /// was still sending when it ended, and says why: nothing is sending them
    /// any more. Returns them.
    pub fn fail_pending(&mut self) -> Result<Vec<Message>> {
        let mut unsent = Vec::new();
        {
            // Messages on their way carry an id made here until the network gives them one.
            let mut st = self.db.prepare("SELECT data FROM messages WHERE id LIKE 'local-%'")?;
            for row in st.query_map([], |r| r.get::<_, String>(0))? {
                if let Ok(m) = serde_json::from_str::<Message>(&row?)
                    && m.status == Delivery::Pending
                {
                    let send = SendState { phase: SendPhase::Failed, code: fail::UNCONFIRMED.into(), retry: true, ..Default::default() };
                    unsent.push(Message { status: Delivery::Failed, error: Some(STOPPED.into()), send: Some(send), ..m });
                }
            }
        }
        self.save_messages(&unsent)?;
        Ok(unsent)
    }

    /// The newest message of a chat, for its list preview.
    pub fn newest_message(&self, account: &str, chat: &str) -> Result<Option<Message>> {
        Ok(self.messages(account, chat, None, 1)?.0.pop())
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

    pub fn delete_secret(&self, account: &str, key: &str) -> Result<()> {
        self.db.execute("DELETE FROM secrets WHERE account = ?1 AND key = ?2", params![account, key])?;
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
        let mut s = Store::in_memory();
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
        let mut s = Store::in_memory();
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
        let mut s = Store::in_memory();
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
    fn fail_pending_sets_the_reason() {
        let mut s = Store::in_memory();
        let pending = |id: &str| Message { outgoing: true, status: Delivery::Pending, ..msg(id, 10) };
        s.save_message(&pending("local-1700000000000-4")).unwrap();
        let refused = Message { status: Delivery::Failed, error: Some("no".into()), ..pending("local-1700000000000-5") };
        s.save_message(&refused).unwrap();
        s.save_message(&msg("m1", 20)).unwrap();

        assert_eq!(s.fail_pending().unwrap().iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["local-1700000000000-4"]);
        let unsent = s.message("a", "c", "local-1700000000000-4").unwrap().unwrap();
        assert_eq!(unsent.status, Delivery::Failed);
        assert_eq!(unsent.error.as_deref(), Some("The service stopped before this was sent"));
        let send = unsent.send.clone().unwrap();
        assert_eq!((send.phase, send.code.as_str(), send.retry, send.at), (SendPhase::Failed, "unconfirmed", true, None));
        assert_eq!(unsent.content, Content::Text { body: "body local-1700000000000-4".into() });
        // One that had failed before keeps its own reason.
        assert_eq!(s.message("a", "c", &refused.id).unwrap().unwrap(), refused);
        assert_eq!(s.message("a", "c", "m1").unwrap().unwrap().status, Delivery::Sent);
        assert!(s.fail_pending().unwrap().is_empty());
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
        let mut s = Store::in_memory();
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
        let mut s = Store::in_memory();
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
        let mut s = Store::in_memory();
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
        let mut s = Store::in_memory();
        let mine = |id: &str, ts| Message { outgoing: true, ..msg(id, ts) };
        s.save_messages(&[mine("local-2", 20), mine("local-1", 10), mine("locals", 5), msg("m1", 1)]).unwrap();
        assert_eq!(ids(&s.unsent("a", "c").unwrap()), ["local-1", "local-2"]);
        assert!(s.unsent("a", "d").unwrap().is_empty());
        let settled = Message { replaces: Some("local-1".into()), ..mine("m2", 11) };
        s.settle(std::slice::from_ref(&settled), &[mine("local-1", 10)]).unwrap();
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
        s.save_secret("a", "gone", "v").unwrap();
        s.delete_secret("a", "gone").unwrap();
        assert!(s.secret("a", "gone").unwrap().is_none());
        s.delete_account("a").unwrap();
        assert!(s.secret("a", "k").unwrap().is_none());
        assert_eq!((s.meta("job").unwrap().as_deref(), s.meta("none").unwrap()), (Some("6"), None));
        assert!(s.messages("a", "c", None, 10).unwrap().0.is_empty());
    }
}
