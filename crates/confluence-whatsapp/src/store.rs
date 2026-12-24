//! Side store: what the protocol needs to remember about each message and the
//! daemon's archive has no place for, such as who to send receipts to, media
//! keys, who reacted with what, and which addresses are the same person.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use confluence_core::model::{Delivery, Reaction, Timestamp};

use crate::stickers::Record;

/// Marker used for the account's own user in `reactions.sender`.
pub const ME: &str = "me";

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Entry {
    pub chat: String,
    pub id: String,
    /// Chat address as it was on the wire; receipts and keys must repeat it.
    pub wire_chat: String,
    /// Sender address as it was on the wire.
    pub sender: String,
    pub from_me: bool,
    pub ts: Timestamp,
    pub unread: bool,
    /// Encoded message with its media keys, for media messages only.
    pub proto: Option<Vec<u8>>,
    /// Place among the messages of the chat with the same `ts`, larger later;
    /// zero when it is not known.
    pub order: i64,
}

/// Unread messages that share one receipt stanza.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptGroup {
    pub wire_chat: String,
    pub sender: String,
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Names {
    pub contact: Option<String>,
    pub push: Option<String>,
}

pub struct SideStore {
    db: Mutex<Connection>,
    /// lid → phone number address; read for every message.
    lids: Mutex<HashMap<String, String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS msgs(
    chat TEXT NOT NULL, id TEXT NOT NULL, wire_chat TEXT NOT NULL, sender TEXT NOT NULL,
    from_me INTEGER NOT NULL, ts INTEGER NOT NULL,
    unread INTEGER NOT NULL DEFAULT 0,
    proto BLOB, ord INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(chat, id));
CREATE INDEX IF NOT EXISTS msgs_ts ON msgs(chat, ts);
CREATE INDEX IF NOT EXISTS msgs_unread ON msgs(chat) WHERE unread != 0;
CREATE TABLE IF NOT EXISTS reactions(
    chat TEXT NOT NULL, id TEXT NOT NULL, sender TEXT NOT NULL, emoji TEXT NOT NULL,
    PRIMARY KEY(chat, id, sender));
CREATE TABLE IF NOT EXISTS receipts(
    chat TEXT NOT NULL, id TEXT NOT NULL, user TEXT NOT NULL, level INTEGER NOT NULL,
    PRIMARY KEY(chat, id, user));
CREATE TABLE IF NOT EXISTS names(jid TEXT PRIMARY KEY, contact TEXT, push TEXT);
CREATE TABLE IF NOT EXISTS groups(jid TEXT PRIMARY KEY, subject TEXT, size INTEGER);
CREATE TABLE IF NOT EXISTS timers(jid TEXT PRIMARY KEY, seconds INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS lids(lid TEXT PRIMARY KEY, pn TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS avatars(jid TEXT PRIMARY KEY, picture TEXT, checked INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS stickers(
    hash TEXT PRIMARY KEY, proto BLOB NOT NULL,
    favorite INTEGER NOT NULL DEFAULT 0, used_ts INTEGER NOT NULL DEFAULT 0,
    path TEXT, tries INTEGER NOT NULL DEFAULT 0,
    unsent INTEGER NOT NULL DEFAULT 0,
    keywords TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS packs(
    hash TEXT PRIMARY KEY, proto BLOB NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0, done INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS done(what TEXT PRIMARY KEY);
";

/// Entry of `done`: favourites synced before stickers were kept came again.
pub const FAVORITES_REPLAYED: &str = "favorites replayed";

/// Downloads of a sticker or pack before giving up on it.
const STICKER_TRIES: i64 = 5;

/// `msgs.unread`: 0 read, 1 unread, 2 read here but the receipt is not sent yet.
const RECEIPT_PENDING: i64 = 2;

impl SideStore {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        Self::with(db)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn with(db: Connection) -> Result<Self> {
        let existed = db.table_exists(None, "msgs")?;
        db.execute_batch(SCHEMA)?;
        if !db.column_exists(None, "stickers", "keywords")? {
            db.execute_batch("ALTER TABLE stickers ADD COLUMN keywords TEXT NOT NULL DEFAULT ''")?;
        }
        if !db.column_exists(None, "msgs", "ord")? {
            db.execute_batch("ALTER TABLE msgs ADD COLUMN ord INTEGER NOT NULL DEFAULT 0")?;
        }
        // Not part of the schema, which runs before an older store has the column.
        db.execute_batch("CREATE INDEX IF NOT EXISTS msgs_ord ON msgs(chat, ord)")?;
        if !existed {
            // The first sync of a new account brings everything anyway.
            db.execute("INSERT OR IGNORE INTO done(what) VALUES(?1)", [FAVORITES_REPLAYED])?;
        }
        let lids = db
            .prepare("SELECT lid, pn FROM lids")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(SideStore { db: Mutex::new(db), lids: Mutex::new(lids) })
    }

    // Addresses

    /// The phone-number address of a lid, or the address itself.
    pub fn canonical(&self, bare: &str) -> String {
        lock(&self.lids).get(bare).cloned().unwrap_or_else(|| bare.to_string())
    }

    /// Records a pair; returns whether it is news.
    pub fn learn_lid(&self, lid: &str, pn: &str) -> Result<bool> {
        if lock(&self.lids).get(lid).is_some_and(|known| known == pn) {
            return Ok(false);
        }
        lock(&self.db).execute("INSERT OR REPLACE INTO lids(lid, pn) VALUES(?1, ?2)", [lid, pn])?;
        lock(&self.lids).insert(lid.to_string(), pn.to_string());
        Ok(true)
    }

    /// Moves everything known about `from` to `to` and returns the ids of the
    /// messages that moved.
    pub fn rename_chat(&self, from: &str, to: &str) -> Result<Vec<String>> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let ids = tx
            .prepare("SELECT id FROM msgs WHERE chat = ?1 ORDER BY ts, ord, rowid")?
            .query_map([from], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for table in ["msgs", "reactions", "receipts"] {
            // A row already filed under the new address wins.
            tx.execute(&format!("UPDATE OR IGNORE {table} SET chat = ?2 WHERE chat = ?1"), [from, to])?;
            tx.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [from])?;
        }
        tx.execute(
            "INSERT INTO names(jid, contact, push) SELECT ?2, contact, push FROM names WHERE jid = ?1
             ON CONFLICT(jid) DO UPDATE SET contact = coalesce(contact, excluded.contact),
                                            push = coalesce(push, excluded.push)",
            [from, to],
        )?;
        for table in ["names", "timers", "avatars"] {
            tx.execute(&format!("UPDATE OR IGNORE {table} SET jid = ?2 WHERE jid = ?1"), [from, to])?;
            tx.execute(&format!("DELETE FROM {table} WHERE jid = ?1"), [from])?;
        }
        tx.commit()?;
        Ok(ids)
    }

    // Messages

    /// Records messages, leaving known ones untouched, and returns whether
    /// each one is new.
    pub fn add(&self, entries: &[Entry]) -> Result<Vec<bool>> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let mut fresh = Vec::with_capacity(entries.len());
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO msgs(chat, id, wire_chat, sender, from_me, ts, unread, proto, ord)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for e in entries {
                let n = st.execute(params![
                    e.chat, e.id, e.wire_chat, e.sender, e.from_me, e.ts, e.unread, e.proto, e.order
                ])?;
                fresh.push(n > 0);
            }
        }
        tx.commit()?;
        Ok(fresh)
    }

    fn read_entry(r: &rusqlite::Row) -> rusqlite::Result<Entry> {
        Ok(Entry {
            chat: r.get(0)?,
            id: r.get(1)?,
            wire_chat: r.get(2)?,
            sender: r.get(3)?,
            from_me: r.get(4)?,
            ts: r.get(5)?,
            unread: r.get::<_, i64>(6)? == 1,
            proto: r.get(7)?,
            order: r.get(8)?,
        })
    }

    pub fn entry(&self, chat: &str, id: &str) -> Result<Option<Entry>> {
        Ok(lock(&self.db)
            .query_row(
                "SELECT chat, id, wire_chat, sender, from_me, ts, unread, proto, ord FROM msgs
                 WHERE chat = ?1 AND id = ?2",
                [chat, id],
                Self::read_entry,
            )
            .optional()?)
    }

    pub fn has(&self, chat: &str, id: &str) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT 1 FROM msgs WHERE chat = ?1 AND id = ?2", [chat, id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn oldest(&self, chat: &str) -> Result<Option<Entry>> {
        Ok(lock(&self.db)
            .query_row(
                "SELECT chat, id, wire_chat, sender, from_me, ts, unread, proto, ord FROM msgs
                 WHERE chat = ?1 ORDER BY ts, ord, rowid LIMIT 1",
                [chat],
                Self::read_entry,
            )
            .optional()?)
    }

    /// Numbers a page of history, oldest first, that has only the order of its
    /// own list. A second can be split between two pages, and the one that
    /// comes later is the older one: its messages go before those the chat has
    /// of that second. Known ones keep their number.
    pub fn place_before(&self, page: &mut [Entry]) -> Result<()> {
        let db = lock(&self.db);
        let mut stored = db.prepare_cached("SELECT id, ord FROM msgs WHERE chat = ?1 AND ts = ?2")?;
        for second in page.chunk_by_mut(|a, b| a.ts == b.ts) {
            let known: HashMap<String, i64> = stored
                .query_map(params![second[0].chat, second[0].ts], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let Some(mut lowest) = known.values().min().copied() else { continue };
            for e in second.iter_mut().rev() {
                e.order = known.get(&e.id).copied().unwrap_or_else(|| {
                    lowest -= 1;
                    lowest
                });
            }
        }
        Ok(())
    }

    /// `Entry::order` of a message that arrives now: after everything the
    /// chat has, or where it is when it was recorded before.
    pub fn order_of(&self, chat: &str, id: &str) -> Result<i64> {
        Ok(lock(&self.db).query_row(
            "SELECT coalesce((SELECT ord FROM msgs WHERE chat = ?1 AND id = ?2),
                             (SELECT max(ord) + 1 FROM msgs WHERE chat = ?1), 1)",
            [chat, id],
            |r| r.get(0),
        )?)
    }

    pub fn set_proto(&self, chat: &str, id: &str, proto: &[u8]) -> Result<()> {
        lock(&self.db).execute("UPDATE msgs SET proto = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, proto])?;
        Ok(())
    }

    pub fn ids(&self, chat: &str) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT id FROM msgs WHERE chat = ?1")?
            .query_map([chat], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_message(&self, chat: &str, id: &str) -> Result<()> {
        let db = lock(&self.db);
        for table in ["msgs", "reactions", "receipts"] {
            db.execute(&format!("DELETE FROM {table} WHERE chat = ?1 AND id = ?2"), [chat, id])?;
        }
        Ok(())
    }

    pub fn delete_chat(&self, chat: &str) -> Result<()> {
        let db = lock(&self.db);
        for table in ["msgs", "reactions", "receipts"] {
            db.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [chat])?;
        }
        Ok(())
    }

    // Read state

    /// Marks the chat's unread messages up to `until` as read here. With
    /// `receipts` they stay queued for `take_receipts`.
    pub fn mark_read(&self, chat: &str, until: Timestamp, receipts: bool) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE msgs SET unread = ?3 WHERE chat = ?1 AND unread = 1 AND ts <= ?2",
            params![chat, until, if receipts { RECEIPT_PENDING } else { 0 }],
        )?;
        Ok(())
    }

    pub fn unread_count(&self, chat: &str) -> Result<u32> {
        Ok(lock(&self.db).query_row("SELECT count(*) FROM msgs WHERE chat = ?1 AND unread = 1", [chat], |r| r.get(0))?)
    }

    /// Messages read here whose senders have not been told yet.
    pub fn pending_receipts(&self) -> Result<Vec<ReceiptGroup>> {
        let db = lock(&self.db);
        let mut st =
            db.prepare("SELECT wire_chat, sender, id FROM msgs WHERE unread = 2 ORDER BY wire_chat, sender, ts")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut groups: Vec<ReceiptGroup> = Vec::new();
        for row in rows {
            let (wire_chat, sender, id) = row?;
            match groups.last_mut() {
                Some(g) if g.wire_chat == wire_chat && g.sender == sender => g.ids.push(id),
                _ => groups.push(ReceiptGroup { wire_chat, sender, ids: vec![id] }),
            }
        }
        Ok(groups)
    }

    pub fn receipts_sent(&self, group: &ReceiptGroup) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for id in &group.ids {
            tx.execute(
                "UPDATE msgs SET unread = 0 WHERE wire_chat = ?1 AND id = ?2 AND unread = 2",
                [&group.wire_chat, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // Delivery of own messages

    /// Records how far a message got with one recipient and returns how far it
    /// got with all `recipients`.
    pub fn receipt(&self, chat: &str, id: &str, user: &str, level: Delivery, recipients: u32) -> Result<Delivery> {
        lock(&self.db).execute(
            "INSERT INTO receipts(chat, id, user, level) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(chat, id, user) DO UPDATE SET level = max(level, excluded.level)",
            params![chat, id, user, rank(level)],
        )?;
        self.delivery(chat, id, recipients)
    }

    /// How far a sent message got with all `recipients`.
    pub fn delivery(&self, chat: &str, id: &str, recipients: u32) -> Result<Delivery> {
        let db = lock(&self.db);
        let at_least = |level: Delivery| -> rusqlite::Result<u32> {
            db.query_row(
                "SELECT count(*) FROM receipts WHERE chat = ?1 AND id = ?2 AND level >= ?3",
                params![chat, id, rank(level)],
                |r| r.get(0),
            )
        };
        let recipients = recipients.max(1);
        Ok(if at_least(Delivery::Read)? >= recipients {
            Delivery::Read
        } else if at_least(Delivery::Delivered)? >= recipients {
            Delivery::Delivered
        } else {
            Delivery::Sent
        })
    }

    // Reactions

    /// Sets or, with an empty emoji, removes one person's reaction.
    pub fn react(&self, chat: &str, id: &str, sender: &str, emoji: &str) -> Result<()> {
        let db = lock(&self.db);
        if emoji.is_empty() {
            db.execute("DELETE FROM reactions WHERE chat = ?1 AND id = ?2 AND sender = ?3", [chat, id, sender])?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO reactions(chat, id, sender, emoji) VALUES(?1, ?2, ?3, ?4)",
                [chat, id, sender, emoji],
            )?;
        }
        Ok(())
    }

    /// Reactions of a message, most used first.
    pub fn reactions(&self, chat: &str, id: &str) -> Result<Vec<Reaction>> {
        Ok(lock(&self.db)
            .prepare_cached(
                "SELECT emoji, count(*), max(sender = ?3) FROM reactions WHERE chat = ?1 AND id = ?2
                 GROUP BY emoji ORDER BY count(*) DESC, min(rowid)",
            )?
            .query_map([chat, id, ME], |r| {
                Ok(Reaction { emoji: r.get(0)?, count: r.get(1)?, mine: r.get(2)?, ..Default::default() })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    // Names and groups

    /// Records names, keeping the known ones where `None` is given. Returns
    /// whether anything changed.
    pub fn set_names(&self, jid: &str, contact: Option<&str>, push: Option<&str>) -> Result<bool> {
        let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty() && *s != "-").map(str::to_string);
        let (contact, push) = (clean(contact), clean(push));
        if contact.is_none() && push.is_none() {
            return Ok(false);
        }
        let known = self.names(jid)?;
        let next =
            Names { contact: contact.or_else(|| known.contact.clone()), push: push.or_else(|| known.push.clone()) };
        if next == known {
            return Ok(false);
        }
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO names(jid, contact, push) VALUES(?1, ?2, ?3)",
            params![jid, next.contact, next.push],
        )?;
        Ok(true)
    }

    pub fn names(&self, jid: &str) -> Result<Names> {
        Ok(lock(&self.db)
            .query_row("SELECT contact, push FROM names WHERE jid = ?1", [jid], |r| {
                Ok(Names { contact: r.get(0)?, push: r.get(1)? })
            })
            .optional()?
            .unwrap_or_default())
    }

    pub fn set_group(&self, jid: &str, subject: Option<&str>, size: Option<u32>) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO groups(jid, subject, size) VALUES(?1, ?2, ?3)
             ON CONFLICT(jid) DO UPDATE SET subject = coalesce(?2, subject), size = coalesce(?3, size)",
            params![jid, subject.filter(|s| !s.is_empty()), size],
        )?;
        Ok(())
    }

    /// Applies a membership change to a known group size.
    pub fn resize_group(&self, jid: &str, change: i64) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE groups SET size = max(1, size + ?2) WHERE jid = ?1 AND size IS NOT NULL", params![jid, change])?;
        Ok(())
    }

    /// Subject and member count of a group, as far as known.
    pub fn group(&self, jid: &str) -> Result<(Option<String>, Option<u32>)> {
        Ok(lock(&self.db)
            .query_row("SELECT subject, size FROM groups WHERE jid = ?1", [jid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .unwrap_or_default())
    }

    /// Disappearing-message timer of a chat, in seconds; zero is off.
    pub fn set_timer(&self, jid: &str, seconds: u32) -> Result<()> {
        lock(&self.db).execute("INSERT OR REPLACE INTO timers(jid, seconds) VALUES(?1, ?2)", params![jid, seconds])?;
        Ok(())
    }

    pub fn timer(&self, jid: &str) -> Result<u32> {
        Ok(lock(&self.db)
            .query_row("SELECT seconds FROM timers WHERE jid = ?1", [jid], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    // Avatars

    /// Chats whose picture or member count was never fetched, newest first.
    pub fn not_looked_up(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare(
                "SELECT chat FROM msgs WHERE chat NOT IN (SELECT jid FROM avatars)
                    OR chat IN (SELECT jid FROM groups WHERE size IS NULL)
                 GROUP BY chat ORDER BY max(ts) DESC",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn avatar_checked(&self, jid: &str, picture: Option<&str>, now: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO avatars(jid, picture, checked) VALUES(?1, ?2, ?3)",
            params![jid, picture, now],
        )?;
        Ok(())
    }

    /// Picture id and time of the last look, if there was one.
    pub fn avatar(&self, jid: &str) -> Result<Option<(Option<String>, Timestamp)>> {
        Ok(lock(&self.db)
            .query_row("SELECT picture, checked FROM avatars WHERE jid = ?1", [jid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    // Stickers

    /// Adds what a record says to what is known: stars are only set, the last
    /// use only moves forward, keywords add up and newer keys win. Returns
    /// whether the sticker got a star, a later use or a keyword.
    pub fn note_sticker(&self, r: &Record) -> Result<bool> {
        let known = self.sticker(&r.hash)?.unwrap_or_default();
        let mut keywords = known.keywords.clone();
        for word in &r.keywords {
            if !keywords.contains(word) {
                keywords.push(word.clone());
            }
        }
        lock(&self.db).execute(
            "INSERT INTO stickers(hash, proto, favorite, used_ts, path, keywords) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(hash) DO UPDATE SET
                 tries = CASE WHEN proto = excluded.proto THEN tries ELSE 0 END,
                 proto = excluded.proto, favorite = max(favorite, excluded.favorite),
                 used_ts = max(used_ts, excluded.used_ts), path = coalesce(excluded.path, path), keywords = excluded.keywords",
            params![r.hash, r.proto, r.favorite, r.used_ts, r.path, keywords.join("\n")],
        )?;
        Ok((r.favorite && !known.favorite) || r.used_ts > known.used_ts || keywords.len() > known.keywords.len())
    }

    pub fn sticker(&self, hash: &str) -> Result<Option<Record>> {
        Ok(lock(&self.db)
            .query_row("SELECT hash, proto, favorite, used_ts, path, keywords FROM stickers WHERE hash = ?1", [hash], |r| {
                Ok(Record {
                    hash: r.get(0)?,
                    proto: r.get(1)?,
                    favorite: r.get(2)?,
                    used_ts: r.get(3)?,
                    path: r.get(4)?,
                    keywords: r.get::<_, String>(5)?.lines().map(str::to_string).collect(),
                })
            })
            .optional()?)
    }

    pub fn set_sticker_path(&self, hash: &str, path: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET path = ?2, tries = 0 WHERE hash = ?1", [hash, path])?;
        Ok(())
    }

    pub fn sticker_tried(&self, hash: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET tries = tries + 1 WHERE hash = ?1", [hash])?;
        Ok(())
    }

    /// Stickers of the library still to be downloaded, favourites first.
    pub fn stickers_to_fetch(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare(
                "SELECT hash FROM stickers WHERE path IS NULL AND (favorite OR used_ts > 0) AND tries < ?1
                 ORDER BY favorite DESC, used_ts DESC",
            )?
            .query_map([STICKER_TRIES], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Stars or unstars a known sticker, with `unsent` when the server has yet
    /// to be told. Returns whether the sticker is known.
    pub fn star_sticker(&self, hash: &str, favorite: bool, unsent: bool) -> Result<bool> {
        let n = lock(&self.db).execute(
            "UPDATE stickers SET favorite = ?2, unsent = ?3 WHERE hash = ?1",
            params![hash, favorite, unsent],
        )?;
        Ok(n > 0)
    }

    /// Stars a file WhatsApp has never seen. Its keys come with the upload.
    pub fn star_unknown_sticker(&self, hash: &str, path: &str) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR IGNORE INTO stickers(hash, proto, favorite, path, unsent) VALUES(?1, x'', 1, ?2, 1)",
            [hash, path],
        )?;
        Ok(())
    }

    pub fn set_sticker_proto(&self, hash: &str, proto: &[u8]) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET proto = ?2 WHERE hash = ?1", params![hash, proto])?;
        Ok(())
    }

    pub fn sticker_unsent(&self, hash: &str) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT unsent FROM stickers WHERE hash = ?1", [hash], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// Records that the server knows about this state of the star.
    pub fn star_sent(&self, hash: &str, favorite: bool) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET unsent = 0 WHERE hash = ?1 AND favorite = ?2", params![hash, favorite])?;
        Ok(())
    }

    pub fn unsent_stars(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT hash FROM stickers WHERE unsent")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Records a pack of stickers; returns whether it is news.
    pub fn note_pack(&self, hash: &str, proto: &[u8]) -> Result<bool> {
        let n = lock(&self.db)
            .execute("INSERT OR IGNORE INTO packs(hash, proto) VALUES(?1, ?2)", params![hash, proto])?;
        Ok(n > 0)
    }

    /// The message of a pack not unpacked yet.
    pub fn pack(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        Ok(lock(&self.db)
            .query_row("SELECT proto FROM packs WHERE hash = ?1 AND NOT done", [hash], |r| r.get(0))
            .optional()?)
    }

    pub fn pack_tried(&self, hash: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE packs SET tries = tries + 1 WHERE hash = ?1", [hash])?;
        Ok(())
    }

    pub fn pack_done(&self, hash: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE packs SET done = 1 WHERE hash = ?1", [hash])?;
        Ok(())
    }

    pub fn packs_to_fetch(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT hash FROM packs WHERE NOT done AND tries < ?1")?
            .query_map([STICKER_TRIES], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // One-off work

    pub fn is_done(&self, what: &str) -> Result<bool> {
        Ok(lock(&self.db).query_row("SELECT 1 FROM done WHERE what = ?1", [what], |_| Ok(())).optional()?.is_some())
    }

    pub fn set_done(&self, what: &str) -> Result<()> {
        lock(&self.db).execute("INSERT OR IGNORE INTO done(what) VALUES(?1)", [what])?;
        Ok(())
    }

    /// Takes a sticker off the recents unless it was used after `until`.
    pub fn forget_sticker_use(&self, hash: &str, until: Timestamp) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET used_ts = 0 WHERE hash = ?1 AND used_ts <= ?2", params![hash, until])?;
        Ok(())
    }
}

/// Order of delivery states; a later receipt never lowers it.
pub fn rank(d: Delivery) -> i64 {
    match d {
        Delivery::Failed => 0,
        Delivery::Pending => 1,
        Delivery::Sent => 2,
        Delivery::Delivered => 3,
        Delivery::Read => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(chat: &str, id: &str, sender: &str, ts: i64, unread: bool) -> Entry {
        Entry {
            chat: chat.into(),
            id: id.into(),
            wire_chat: format!("wire-{chat}"),
            sender: sender.into(),
            ts,
            unread,
            ..Entry::default()
        }
    }

    #[test]
    fn add_reports_only_new_messages() {
        let s = SideStore::in_memory();
        assert_eq!(s.add(&[entry("c", "1", "a", 10, true)]).unwrap(), [true]);
        assert_eq!(s.add(&[entry("c", "1", "a", 99, false), entry("c", "2", "a", 5, false)]).unwrap(), [false, true]);
        let kept = s.entry("c", "1").unwrap().unwrap();
        assert!(kept.unread && kept.ts == 10);
        assert_eq!(s.oldest("c").unwrap().unwrap().id, "2");
        assert!(s.oldest("other").unwrap().is_none());
    }

    #[test]
    fn messages_of_one_time_have_an_order() {
        let s = SideStore::in_memory();
        assert_eq!(s.order_of("c", "2").unwrap(), 1);
        let at = |id: &str, order| Entry { order, ..entry("c", id, "a", 10, false) };
        s.add(&[at("2", 6), at("1", 5)]).unwrap();
        assert_eq!(s.oldest("c").unwrap().unwrap().id, "1");
        assert_eq!((s.order_of("c", "1").unwrap(), s.order_of("c", "3").unwrap()), (5, 7));
        assert_eq!(s.order_of("other", "3").unwrap(), 1);
        assert_eq!(s.rename_chat("c", "d").unwrap(), ["1", "2"]);
        assert_eq!(s.entry("d", "2").unwrap().unwrap().order, 6);
    }

    #[test]
    fn older_stores_learn_the_order() {
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(
            "CREATE TABLE msgs(
                 chat TEXT NOT NULL, id TEXT NOT NULL, wire_chat TEXT NOT NULL, sender TEXT NOT NULL,
                 from_me INTEGER NOT NULL, ts INTEGER NOT NULL,
                 unread INTEGER NOT NULL DEFAULT 0,
                 proto BLOB, PRIMARY KEY(chat, id));
             INSERT INTO msgs(chat, id, wire_chat, sender, from_me, ts) VALUES('c', '1', 'c', 'a', 0, 10);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        assert_eq!(s.entry("c", "1").unwrap().unwrap().order, 0);
        assert_eq!((s.order_of("c", "1").unwrap(), s.order_of("c", "2").unwrap()), (0, 1));
        // Opening it again finds the column there.
        let s = SideStore::with(s.db.into_inner().unwrap()).unwrap();
        s.add(&[Entry { order: 3, ..entry("c", "2", "a", 10, false) }]).unwrap();
        assert_eq!(s.order_of("c", "3").unwrap(), 4);
    }

    #[test]
    fn receipts_are_grouped_and_survive_until_sent() {
        let s = SideStore::in_memory();
        s.add(&[
            entry("g", "1", "a", 1, true),
            entry("g", "2", "b", 2, true),
            entry("g", "3", "a", 3, true),
            entry("g", "4", "a", 9, true),
        ])
        .unwrap();
        s.mark_read("g", 5, true).unwrap();
        assert_eq!(s.unread_count("g").unwrap(), 1);
        let groups = s.pending_receipts().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].ids, ["1", "3"]);
        s.receipts_sent(&groups[0]).unwrap();
        assert_eq!(s.pending_receipts().unwrap().len(), 1);
        // Read on another device: nothing to send.
        s.mark_read("g", i64::MAX, false).unwrap();
        assert_eq!(s.pending_receipts().unwrap().len(), 1);
        assert_eq!(s.unread_count("g").unwrap(), 0);
    }

    #[test]
    fn group_delivery_needs_everyone() {
        let s = SideStore::in_memory();
        assert_eq!(s.receipt("g", "1", "a", Delivery::Read, 2).unwrap(), Delivery::Sent);
        assert_eq!(s.receipt("g", "1", "b", Delivery::Delivered, 2).unwrap(), Delivery::Delivered);
        assert_eq!(s.receipt("g", "1", "a", Delivery::Delivered, 2).unwrap(), Delivery::Delivered);
        assert_eq!(s.receipt("g", "1", "b", Delivery::Read, 2).unwrap(), Delivery::Read);
        assert_eq!(s.receipt("d", "1", "a", Delivery::Read, 0).unwrap(), Delivery::Read);
    }

    #[test]
    fn reactions_aggregate_and_replace() {
        let s = SideStore::in_memory();
        s.react("c", "1", "a", "👍").unwrap();
        s.react("c", "1", ME, "👍").unwrap();
        s.react("c", "1", "b", "🎉").unwrap();
        let got = s.reactions("c", "1").unwrap();
        assert_eq!(got[0], Reaction { emoji: "👍".into(), count: 2, mine: true, ..Default::default() });
        assert_eq!(got[1], Reaction { emoji: "🎉".into(), count: 1, mine: false, ..Default::default() });
        s.react("c", "1", ME, "🎉").unwrap();
        s.react("c", "1", "a", "").unwrap();
        let both = Reaction { emoji: "🎉".into(), count: 2, mine: true, ..Default::default() };
        assert_eq!(s.reactions("c", "1").unwrap(), [both]);
    }

    #[test]
    fn lids_rename_chats() {
        let s = SideStore::in_memory();
        s.add(&[entry("9@lid", "1", "9@lid", 1, true), entry("9@lid", "2", "9@lid", 2, false)]).unwrap();
        s.add(&[entry("34@s.whatsapp.net", "2", "x", 2, false)]).unwrap();
        s.react("9@lid", "1", "a", "👍").unwrap();
        s.set_names("9@lid", None, Some("Ana")).unwrap();
        s.set_names("34@s.whatsapp.net", Some("Ana López"), None).unwrap();
        assert!(s.learn_lid("9@lid", "34@s.whatsapp.net").unwrap());
        assert!(!s.learn_lid("9@lid", "34@s.whatsapp.net").unwrap());
        assert_eq!(s.canonical("9@lid"), "34@s.whatsapp.net");
        assert_eq!(s.canonical("8@lid"), "8@lid");
        assert_eq!(s.rename_chat("9@lid", "34@s.whatsapp.net").unwrap(), ["1", "2"]);
        assert!(s.ids("9@lid").unwrap().is_empty());
        assert_eq!(s.ids("34@s.whatsapp.net").unwrap().len(), 2);
        assert_eq!(s.reactions("34@s.whatsapp.net", "1").unwrap().len(), 1);
        let names = s.names("34@s.whatsapp.net").unwrap();
        assert_eq!((names.contact.as_deref(), names.push.as_deref()), (Some("Ana López"), Some("Ana")));
    }

    #[test]
    fn names_ignore_blanks() {
        let s = SideStore::in_memory();
        assert!(!s.set_names("a", Some(" "), Some("-")).unwrap());
        assert!(s.set_names("a", None, Some("Ana")).unwrap());
        assert!(!s.set_names("a", None, Some("Ana")).unwrap());
        assert!(s.set_names("a", Some("Ana López"), None).unwrap());
        assert_eq!(s.names("a").unwrap().push.as_deref(), Some("Ana"));
    }

    #[test]
    fn chats_wait_for_a_look_up() {
        let s = SideStore::in_memory();
        s.add(&[entry("a", "1", "a", 1, false), entry("b", "1", "b", 2, false)]).unwrap();
        assert_eq!(s.not_looked_up().unwrap(), ["b", "a"]);
        s.avatar_checked("b", None, 5).unwrap();
        assert_eq!(s.not_looked_up().unwrap(), ["a"]);
        assert_eq!(s.avatar("b").unwrap(), Some((None, 5)));
    }

    #[test]
    fn keywords_add_up_and_count_as_news() {
        let s = SideStore::in_memory();
        let r = |words: &[&str]| Record {
            hash: "a".into(),
            used_ts: 1,
            keywords: words.iter().map(|w| w.to_string()).collect(),
            ..Record::default()
        };
        assert!(s.note_sticker(&r(&[])).unwrap());
        assert!(s.note_sticker(&r(&["😂", "a cat"])).unwrap());
        assert!(!s.note_sticker(&r(&["a cat"])).unwrap());
        assert!(!s.note_sticker(&r(&[])).unwrap());
        assert_eq!(s.sticker("a").unwrap().unwrap().keywords, ["😂", "a cat"]);
    }

    #[test]
    fn unknown_stickers_wait_for_their_upload() {
        let s = SideStore::in_memory();
        s.star_unknown_sticker("a", "/library/a.webp").unwrap();
        assert_eq!(s.unsent_stars().unwrap(), ["a"]);
        // The file is here already.
        assert!(s.stickers_to_fetch().unwrap().is_empty());
        let known = s.sticker("a").unwrap().unwrap();
        assert!(known.favorite && known.proto.is_empty());
        s.set_sticker_proto("a", &[1]).unwrap();
        s.star_sent("a", true).unwrap();
        assert!(s.unsent_stars().unwrap().is_empty());
        assert_eq!(s.sticker("a").unwrap().unwrap().proto, [1]);
    }

    #[test]
    fn only_older_accounts_replay_favorites() {
        assert!(SideStore::in_memory().is_done(FAVORITES_REPLAYED).unwrap());
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(&SCHEMA.split_inclusive(';').take(3).collect::<String>()).unwrap();
        let s = SideStore::with(old).unwrap();
        assert!(!s.is_done(FAVORITES_REPLAYED).unwrap());
        s.set_done(FAVORITES_REPLAYED).unwrap();
        assert!(s.is_done(FAVORITES_REPLAYED).unwrap());
    }

    #[test]
    fn stickers_are_fetched_once_and_stars_wait_for_the_server() {
        let s = SideStore::in_memory();
        let r = |hash: &str, favorite, used_ts| Record {
            hash: hash.into(),
            proto: vec![1],
            favorite,
            used_ts,
            ..Record::default()
        };
        assert!(s.note_sticker(&r("a", false, 10)).unwrap());
        assert!(!s.note_sticker(&r("a", false, 9)).unwrap());
        assert!(s.note_sticker(&r("b", true, 0)).unwrap());
        assert!(!s.note_sticker(&r("b", true, 0)).unwrap());
        // Seen in a chat only: its keys are kept, its file is not wanted.
        assert!(!s.note_sticker(&r("c", false, 0)).unwrap());
        assert_eq!(s.stickers_to_fetch().unwrap(), ["b", "a"]);
        s.set_sticker_path("b", "/b").unwrap();
        for _ in 0..STICKER_TRIES {
            s.sticker_tried("a").unwrap();
        }
        assert!(s.stickers_to_fetch().unwrap().is_empty());
        // New keys are a new chance.
        s.note_sticker(&Record { proto: vec![2], ..r("a", false, 0) }).unwrap();
        assert_eq!(s.stickers_to_fetch().unwrap(), ["a"]);
        s.forget_sticker_use("a", 9).unwrap();
        assert_eq!(s.stickers_to_fetch().unwrap(), ["a"]);
        s.forget_sticker_use("a", 10).unwrap();
        assert!(s.stickers_to_fetch().unwrap().is_empty());

        assert!(!s.star_sticker("unknown", true, true).unwrap());
        assert!(s.star_sticker("c", true, true).unwrap());
        assert_eq!(s.unsent_stars().unwrap(), ["c"]);
        // Unstarred while the star was on its way.
        s.star_sticker("c", false, true).unwrap();
        s.star_sent("c", true).unwrap();
        assert!(s.sticker_unsent("c").unwrap());
        s.star_sent("c", false).unwrap();
        assert!(s.unsent_stars().unwrap().is_empty());
        assert_eq!(s.sticker("b").unwrap().unwrap().path.as_deref(), Some("/b"));
    }

    #[test]
    fn groups_keep_what_is_not_given() {
        let s = SideStore::in_memory();
        s.set_group("g", Some("Family"), Some(5)).unwrap();
        s.set_group("g", None, Some(6)).unwrap();
        s.resize_group("g", -2).unwrap();
        assert_eq!(s.group("g").unwrap(), (Some("Family".into()), Some(4)));
    }
}
