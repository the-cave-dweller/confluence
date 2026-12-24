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

    pub fn delete_chat(&self, account: &str, chat: &str) -> Result<()> {
        self.db.execute("DELETE FROM messages WHERE account = ?1 AND chat = ?2", params![account, chat])?;
        self.db.execute("DELETE FROM chats WHERE account = ?1 AND id = ?2", params![account, chat])?;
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
        self.db.execute(
            "INSERT INTO messages(account, chat, id, ts, ord, data) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(account, chat, id) DO UPDATE SET ts = ?4, ord = ?5, data = ?6",
            params![m.account, m.chat, m.id, m.ts, m.order, serde_json::to_string(m)?],
        )?;
        Ok(())
    }

    pub fn save_messages(&mut self, messages: &[Message]) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut st = tx.prepare(
                "INSERT INTO messages(account, chat, id, ts, ord, data) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(account, chat, id) DO UPDATE SET ts = ?4, ord = ?5, data = ?6",
            )?;
            for m in messages {
                st.execute(params![m.account, m.chat, m.id, m.ts, m.order, serde_json::to_string(m)?])?;
            }
        }
        tx.commit()?;
        Ok(())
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
                    unsent.push(Message { status: Delivery::Failed, error: Some(STOPPED.into()), ..m });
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
