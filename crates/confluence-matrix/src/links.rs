//! Small index of the relations between events.
//!
//! The daemon stores finished messages only. This keeps what is needed to
//! rebuild them when a related event arrives later or after a restart:
//! who reacted (so a redacted reaction can be subtracted), edits that arrive
//! before their original, own messages nobody has read yet and messages that
//! wait for their decryption key.
//!
//! It also remembers which stickers of the account's packs went to the
//! library, so that one deleted there does not come back, the holes that
//! limited syncs left in the chats, until they are filled, and which event each
//! message sent from here became, so that none is sent twice. And it puts
//! together what several events tell of one call, and keeps for how long the
//! messages that disappear once they are read have to wait.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use confluence_core::backend::SendFailed;
use confluence_core::model::{Content, Reaction, TextEntity, Timestamp};
use tokio::sync::Notify;

use crate::mapping::Report;
use crate::people::Person;
use crate::pins::PINS;

/// How long the word of a bridge waits for the event it speaks of.
const EARLY: Duration = Duration::from_secs(30);

pub struct Links {
    db: Mutex<Connection>,
    early: Mutex<Vec<(Instant, Report)>>,
    /// Tells of every report that comes, for who waits for one, and of the end
    /// of a room that is being deleted.
    pub told: Notify,
    /// The messages being sent, by the id they have here, and why a bridge has
    /// failed with one if it has.
    sending: Mutex<HashMap<String, Option<SendFailed>>>,
}

/// A send that has not returned. What becomes of its message meanwhile is the
/// answer of the send, and not news to tell apart.
pub struct Sending<'a> {
    links: &'a Links,
    local_id: &'a str,
}

impl Sending<'_> {
    /// Ends it. Returns why a bridge failed with its message, if one has.
    pub fn end(self) -> Option<SendFailed> {
        self.links.sending().remove(self.local_id).flatten()
    }
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        self.links.sending().remove(self.local_id);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReactionRow {
    pub id: String,
    pub target: String,
    pub sender: String,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    /// Id of the edit itself. Empty for one stored before the ids were kept.
    pub id: String,
    pub target: String,
    pub sender: String,
    pub ts: Timestamp,
    pub content: Content,
    /// The formatting of the new text. Nothing for an edit stored before it
    /// was read.
    pub entities: Option<Vec<TextEntity>>,
    /// The message is not to be shown as edited.
    pub quiet: bool,
}

/// What the events of a call have told of it so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    /// The message that shows it, once it has come.
    pub entry: Option<String>,
    /// Until when it can be declined from here, 0 when it cannot.
    pub until: Timestamp,
    pub answered: Option<Timestamp>,
    pub ended: Option<Timestamp>,
    /// How it went, in the words of `Content::Call`.
    pub result: Option<String>,
}

/// Until where somebody has read a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadUpTo {
    pub user: String,
    pub event: String,
    /// When they read it.
    pub ts: Timestamp,
    /// The time of the event.
    pub at: Timestamp,
}

/// Newest event of a room that others have received and read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Marks {
    pub delivered: Timestamp,
    pub read: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FavoriteState {
    /// Added here; the server has not sent the changed pack yet.
    Added = 0,
    /// Seen in the pack, so its absence means that somebody removed it.
    Seen = 1,
    /// Removed here; the stored pack may still have it for a moment.
    Removed = 2,
    /// Seen under only one of the two names that the pack has.
    Half = 3,
}

/// A sticker this program keeps in the user's pack.
#[derive(Debug, Clone, PartialEq)]
pub struct Favorite {
    pub mxc: String,
    pub hash: String,
    pub state: FavoriteState,
}

/// A stretch of a chat that a limited sync left out.
#[derive(Debug, Clone, PartialEq)]
pub struct Gap {
    pub chat: String,
    /// Time of the newest message stored before it.
    pub since: Timestamp,
    /// Newest event the sync brought after it; empty when it brought none.
    pub head: String,
    /// When that sync arrived, which tells it from a later one in the chat.
    pub opened: Timestamp,
}

/// A message sent from this device.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    /// The id it had before the server gave it one.
    pub local_id: String,
    pub chat: String,
    pub event_id: String,
    /// Its bridge said that it did not reach the other network.
    pub failed: bool,
    /// How many times it was sent again after that.
    pub tries: u32,
}

/// The newest events of a chat by the order of a Beeper server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Order {
    /// Of those shown in the chat, and which one it is.
    pub shown: Option<i64>,
    pub shown_event: Option<String>,
    /// Of those that bring an archived chat back.
    pub counted: Option<i64>,
    pub counted_ts: Option<Timestamp>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS reactions (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, target TEXT NOT NULL,
    sender TEXT NOT NULL, key TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS reactions_target ON reactions (chat, target);
CREATE TABLE IF NOT EXISTS edits2 (
    chat TEXT NOT NULL, target TEXT NOT NULL, sender TEXT NOT NULL,
    id TEXT NOT NULL DEFAULT '', ts INTEGER NOT NULL, content TEXT NOT NULL,
    quiet INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat, target, sender, id));
CREATE INDEX IF NOT EXISTS edits2_id ON edits2 (id);
CREATE TABLE IF NOT EXISTS unread_own (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, ts INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS unread_own_chat ON unread_own (chat, ts);
CREATE TABLE IF NOT EXISTS marks (
    chat TEXT PRIMARY KEY, delivered INTEGER NOT NULL, read INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS undecrypted (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, session TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS pack_images (
    mxc TEXT PRIMARY KEY, hash TEXT, tries INTEGER NOT NULL DEFAULT 0, done INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS pack_images_hash ON pack_images (hash);
CREATE TABLE IF NOT EXISTS pack_facts (
    hash TEXT NOT NULL, fact TEXT NOT NULL, PRIMARY KEY (hash, fact));
CREATE TABLE IF NOT EXISTS pack_favorites (
    mxc TEXT PRIMARY KEY, hash TEXT NOT NULL, state INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS packs (id TEXT PRIMARY KEY, position INTEGER NOT NULL, facts TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS received_packs (url TEXT PRIMARY KEY, network TEXT NOT NULL, ts INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS mirrored (pack TEXT PRIMARY KEY, remote TEXT NOT NULL, hash TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS gaps (
    chat TEXT PRIMARY KEY, since INTEGER NOT NULL, head TEXT NOT NULL, opened INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS places (chat TEXT PRIMARY KEY, first INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS flags (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS notes (name TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sent (
    local_id TEXT PRIMARY KEY, chat TEXT NOT NULL, event_id TEXT NOT NULL,
    ts INTEGER NOT NULL, failed INTEGER NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS sent_event ON sent (event_id);
CREATE TABLE IF NOT EXISTS superseded (
    event_id TEXT PRIMARY KEY, by_id TEXT NOT NULL, chat TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS redactions (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, target TEXT NOT NULL, ts INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS orders (
    chat TEXT PRIMARY KEY, shown INTEGER, shown_event TEXT, counted INTEGER, counted_ts INTEGER);
CREATE TABLE IF NOT EXISTS replaced (room TEXT PRIMARY KEY, chat TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS windows (id TEXT PRIMARY KEY, chat TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS people (
    user TEXT PRIMARY KEY, name TEXT, network TEXT, remote_id TEXT, phone TEXT, username TEXT, email TEXT,
    bot INTEGER NOT NULL DEFAULT 0, seen INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS receipts (
    chat TEXT NOT NULL, user TEXT NOT NULL, event TEXT NOT NULL, ts INTEGER NOT NULL, at INTEGER NOT NULL,
    PRIMARY KEY (chat, user));
CREATE TABLE IF NOT EXISTS delivered (
    event TEXT NOT NULL, user TEXT NOT NULL, chat TEXT NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY (event, user));
CREATE INDEX IF NOT EXISTS delivered_chat ON delivered (chat);
CREATE TABLE IF NOT EXISTS calls (
    chat TEXT NOT NULL, call TEXT NOT NULL, entry TEXT, until INTEGER NOT NULL DEFAULT 0,
    answered INTEGER, ended INTEGER, result TEXT, PRIMARY KEY (chat, call));
CREATE INDEX IF NOT EXISTS calls_entry ON calls (entry);
CREATE TABLE IF NOT EXISTS timers (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, ts INTEGER NOT NULL, length INTEGER NOT NULL, own INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS timers_chat ON timers (chat, own, ts);
CREATE TABLE IF NOT EXISTS emoji_uses (
    id TEXT NOT NULL, address TEXT NOT NULL, chat TEXT NOT NULL, PRIMARY KEY (id, address));
CREATE INDEX IF NOT EXISTS emoji_uses_address ON emoji_uses (address);
CREATE INDEX IF NOT EXISTS emoji_uses_chat ON emoji_uses (chat);
";

/// Tables with a row for each event of a chat, which go along when the chat
/// becomes another one. What is kept for the chat as a whole does not.
const OF_EVENTS: &[&str] = &[
    "reactions",
    "edits2",
    "sent",
    "superseded",
    "redactions",
    "windows",
    "delivered",
    "calls",
    "timers",
    "emoji_uses",
];

/// Packs of stickers that somebody sent which are remembered.
const RECEIVED_PACKS: u32 = 50;

impl Links {
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn with(db: Connection) -> Result<Self> {
        // WAL with NORMAL does not wait for the disk on every small write.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch(SCHEMA)?;
        carry_edits_over(&db)?;
        add_column(&db, "edits2", "entities", "TEXT")?;
        Ok(Self { db: Mutex::new(db), early: Mutex::default(), told: Notify::new(), sending: Mutex::default() })
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Losing a row here only degrades a detail of one message, so failures
    /// are logged instead of stopping the sync.
    fn run<T: Default>(&self, work: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> T {
        work(&self.db()).unwrap_or_else(|e| {
            log::warn!("[matrix] relation index: {e}");
            T::default()
        })
    }

    pub fn flag(&self, name: &str) -> bool {
        self.run(|db| db.query_row("SELECT 1 FROM flags WHERE name = ?1", [name], |_| Ok(true)).optional())
            .unwrap_or(false)
    }

    pub fn set_flag(&self, name: &str) {
        self.run(|db| db.execute("INSERT OR IGNORE INTO flags VALUES (?1)", [name]));
    }

    pub fn clear_flag(&self, name: &str) {
        self.run(|db| db.execute("DELETE FROM flags WHERE name = ?1", [name]));
    }

    /// A small value kept between runs.
    pub fn note(&self, name: &str) -> Option<String> {
        self.run(|db| db.query_row("SELECT value FROM notes WHERE name = ?1", [name], |r| r.get(0)).optional())
    }

    pub fn set_note(&self, name: &str, value: &str) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO notes VALUES (?1, ?2)", [name, value]));
    }

    /// Forgets a note and returns what it said.
    pub fn take_note(&self, name: &str) -> Option<String> {
        self.run(|db| {
            db.query_row("DELETE FROM notes WHERE name = ?1 RETURNING value", [name], |r| r.get(0)).optional()
        })
    }

    /// Records a hole. One already open in the chat reaches further back, so
    /// its start is kept.
    pub fn open_gap(&self, gap: &Gap) {
        self.run(|db| {
            db.execute(
                "INSERT INTO gaps VALUES (?1, ?2, ?3, ?4) ON CONFLICT(chat) DO UPDATE SET
                 since = MIN(since, excluded.since), head = excluded.head, opened = excluded.opened",
                params![gap.chat, gap.since, gap.head, gap.opened],
            )
        });
    }

    /// The holes still to fill, the oldest first.
    pub fn gaps(&self) -> Vec<Gap> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT chat, since, head, opened FROM gaps ORDER BY opened, chat")?;
            let rows = query
                .query_map([], |r| Ok(Gap { chat: r.get(0)?, since: r.get(1)?, head: r.get(2)?, opened: r.get(3)? }))?;
            rows.collect()
        })
    }

    /// Time of the newest message stored before the hole of a chat, if it has
    /// one.
    pub fn gap_start(&self, chat: &str) -> Option<Timestamp> {
        self.run(|db| db.query_row("SELECT since FROM gaps WHERE chat = ?1", [chat], |r| r.get(0)).optional())
    }

    /// Forgets a filled hole, unless another sync has opened the chat's again
    /// since it was read.
    pub fn close_gap(&self, gap: &Gap) {
        self.run(|db| {
            db.execute("DELETE FROM gaps WHERE chat = ?1 AND opened = ?2", params![gap.chat, gap.opened])
        });
    }

    /// The first of `count` places in a row, all before the ones given out in
    /// the chat so far, which start below 0.
    pub fn places_before(&self, chat: &str, count: usize) -> i64 {
        let count = count as i64;
        self.run(|db| {
            db.query_row(
                "INSERT INTO places VALUES (?1, -?2) ON CONFLICT DO UPDATE SET first = first - ?2 RETURNING first",
                params![chat, count],
                |r| r.get(0),
            )
        })
    }

    pub fn add_reaction(&self, chat: &str, row: &ReactionRow) {
        self.run(|db| {
            db.execute(
                "INSERT OR REPLACE INTO reactions VALUES (?1, ?2, ?3, ?4, ?5)",
                params![row.id, chat, row.target, row.sender, row.key],
            )
        });
    }

    /// The reactions to a message in their order: their events, who made them
    /// and with what.
    pub fn reactions_to(&self, chat: &str, target: &str) -> Vec<(String, String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT id, sender, key FROM reactions WHERE chat = ?1 AND target = ?2 ORDER BY rowid",
            )?;
            let rows = query.query_map([chat, target], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
    }

    /// Forgets a reaction and returns the message it belonged to.
    pub fn remove_reaction(&self, id: &str) -> Option<String> {
        self.run(|db| {
            db.query_row("DELETE FROM reactions WHERE id = ?1 RETURNING target", [id], |r| r.get(0)).optional()
        })
    }

    /// The reactions to a message. An emoji is the same one with and without
    /// the character that asks for its coloured form, and is shown with it.
    pub fn reactions(&self, chat: &str, target: &str, me: &str) -> Vec<Reaction> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT MAX(key), COUNT(DISTINCT sender), MAX(sender = ?3) FROM reactions
                 WHERE chat = ?1 AND target = ?2 GROUP BY REPLACE(key, char(65039), '') ORDER BY MIN(rowid)",
            )?;
            let rows = query.query_map(params![chat, target, me], |r| {
                Ok(Reaction { emoji: r.get(0)?, count: r.get(1)?, mine: r.get(2)?, ..Default::default() })
            })?;
            rows.collect()
        })
    }

    /// Ids and emoji of one user's reactions to a message, the oldest first.
    pub fn reactions_by(&self, chat: &str, target: &str, sender: &str) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT id, key FROM reactions WHERE chat = ?1 AND target = ?2 AND sender = ?3 ORDER BY rowid",
            )?;
            let rows = query.query_map(params![chat, target, sender], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// The messages somebody put this reaction on, each with its chat.
    pub fn reacted_with(&self, key: &str) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT DISTINCT chat, target FROM reactions WHERE key = ?1")?;
            let rows = query.query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Who put a reaction, and where.
    pub fn reaction(&self, id: &str) -> Option<ReactionRow> {
        self.run(|db| {
            db.query_row("SELECT id, target, sender, key FROM reactions WHERE id = ?1", [id], |r| {
                Ok(ReactionRow { id: r.get(0)?, target: r.get(1)?, sender: r.get(2)?, key: r.get(3)? })
            })
            .optional()
        })
    }

    pub fn clear_reactions(&self, chat: &str, target: &str) {
        self.run(|db| db.execute("DELETE FROM reactions WHERE chat = ?1 AND target = ?2", [chat, target]));
    }

    /// Keeps an edit of a message. Returns false when it is not the newest,
    /// which happens when history is read backwards, or was taken back.
    pub fn save_edit(&self, chat: &str, edit: &Edit) -> bool {
        let Ok(content) = serde_json::to_string(&edit.content) else { return false };
        let entities = edit.entities.as_ref().and_then(|entities| serde_json::to_string(entities).ok());
        self.run(|db| {
            // The same one, stored before the ids were kept.
            db.execute(
                "DELETE FROM edits2 WHERE chat = ?1 AND target = ?2 AND sender = ?3 AND id = '' AND ts = ?4",
                params![chat, edit.target, edit.sender, edit.ts],
            )?;
            db.execute(
                "INSERT INTO edits2 (chat, target, sender, id, ts, content, quiet, entities)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT DO UPDATE SET ts = excluded.ts,
                 content = excluded.content, quiet = excluded.quiet, entities = excluded.entities
                 WHERE edits2.content != ''",
                params![chat, edit.target, edit.sender, edit.id, edit.ts, content, edit.quiet, entities],
            )
        });
        self.edits_of(chat, &edit.target, &edit.sender).last().is_some_and(|newest| newest.id == edit.id)
    }

    /// The edits somebody made of a message, the oldest first.
    pub fn edits_of(&self, chat: &str, target: &str, sender: &str) -> Vec<Edit> {
        type Row = (String, Timestamp, String, bool, Option<String>);
        let rows: Vec<Row> = self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT id, ts, content, quiet, entities FROM edits2
                 WHERE chat = ?1 AND target = ?2 AND sender = ?3 AND content != '' ORDER BY ts, rowid",
            )?;
            let rows = query.query_map([chat, target, sender], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect()
        });
        let read = |(id, ts, content, quiet, entities): Row| {
            let content = serde_json::from_str(&content).ok()?;
            let entities = entities.and_then(|entities| serde_json::from_str(&entities).ok());
            Some(Edit { id, target: target.into(), sender: sender.into(), ts, content, entities, quiet })
        };
        rows.into_iter().filter_map(read).collect()
    }

    /// What the edits of a message leave: the newest, which is quiet only when
    /// all of them are.
    pub fn edit(&self, chat: &str, target: &str, sender: &str) -> Option<Edit> {
        let mut edits = self.edits_of(chat, target, sender);
        let quiet = edits.iter().all(|edit| edit.quiet);
        edits.pop().map(|newest| Edit { quiet, ..newest })
    }

    /// The message an event is an edit of, and who made it. Also of one that
    /// was taken back.
    pub fn edit_target(&self, chat: &str, id: &str) -> Option<(String, String)> {
        self.run(|db| {
            let query = "SELECT target, sender FROM edits2 WHERE id = ?2 AND chat = ?1 AND id != ''";
            db.query_row(query, [chat, id], |r| Ok((r.get(0)?, r.get(1)?))).optional()
        })
    }

    /// Takes an edit back. Its id stays, so that what is left of the event is
    /// not taken for a message. False when that was done before.
    pub fn remove_edit(&self, chat: &str, id: &str) -> bool {
        let query = "UPDATE edits2 SET content = '' WHERE chat = ?1 AND id = ?2 AND content != ''";
        self.run(|db| db.execute(query, [chat, id])) > 0
    }

    pub fn clear_edits(&self, chat: &str, target: &str) {
        self.run(|db| db.execute("DELETE FROM edits2 WHERE chat = ?1 AND target = ?2", [chat, target]));
    }

    pub fn call(&self, chat: &str, call: &str) -> Call {
        self.run(|db| {
            let query = "SELECT entry, until, answered, ended, result FROM calls WHERE chat = ?1 AND call = ?2";
            db.query_row(query, [chat, call], |r| {
                Ok(Call {
                    entry: r.get(0)?,
                    until: r.get(1)?,
                    answered: r.get(2)?,
                    ended: r.get(3)?,
                    result: r.get(4)?,
                })
            })
            .optional()
        })
        .unwrap_or_default()
    }

    pub fn save_call(&self, chat: &str, id: &str, call: &Call) {
        self.run(|db| {
            db.execute(
                "INSERT OR REPLACE INTO calls VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![chat, id, call.entry, call.until, call.answered, call.ended, call.result],
            )
        });
    }

    /// The call that a message shows.
    pub fn call_of(&self, chat: &str, entry: &str) -> Option<String> {
        self.run(|db| {
            let query = "SELECT call FROM calls WHERE entry = ?2 AND chat = ?1";
            db.query_row(query, [chat, entry], |r| r.get(0)).optional()
        })
    }

    /// The calls that can still be declined, or could when that was last looked
    /// at: their chats, and until when.
    pub fn open_calls(&self) -> Vec<(String, String, Timestamp)> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT chat, call, until FROM calls WHERE until > 0")?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
    }

    /// Keeps for how long a message stays once it was read: by the account, or
    /// by somebody else when it is its own.
    pub fn save_timer(&self, chat: &str, id: &str, ts: Timestamp, length: i64, own: bool) {
        self.run(|db| {
            db.execute("INSERT OR REPLACE INTO timers VALUES (?1, ?2, ?3, ?4, ?5)", params![id, chat, ts, length, own])
        });
    }

    /// The messages up to a time whose timers start now, which are not told
    /// again.
    pub fn take_timers(&self, chat: &str, ts: Timestamp, own: bool) -> Vec<(String, i64)> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "DELETE FROM timers WHERE chat = ?1 AND own = ?3 AND ts <= ?2 RETURNING id, length",
            )?;
            let rows = query.query_map(params![chat, ts, own], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    pub fn forget_timer(&self, id: &str) {
        self.run(|db| db.execute("DELETE FROM timers WHERE id = ?1", [id]));
    }

    /// Notes that the text of a message has an emoji whose picture is not here.
    pub fn add_emoji_use(&self, chat: &str, id: &str, address: &str) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO emoji_uses VALUES (?1, ?2, ?3)", [id, address, chat]));
    }

    /// The pictures that the texts of a chat lack, those of the newest messages
    /// first.
    pub fn emoji_wanted(&self, chat: &str, limit: usize) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT address FROM emoji_uses WHERE chat = ?1 GROUP BY address ORDER BY MAX(rowid) DESC LIMIT ?2",
            )?;
            let rows = query.query_map(params![chat, limit as i64], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// The messages that waited for a picture, each with its chat. They are not
    /// told again.
    pub fn take_emoji_uses(&self, address: &str) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached("DELETE FROM emoji_uses WHERE address = ?1 RETURNING chat, id")?;
            let rows = query.query_map([address], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Notes messages that the library does not keep.
    pub fn add_window(&self, chat: &str, ids: &[String]) {
        for id in ids {
            self.run(|db| db.execute("INSERT OR IGNORE INTO windows VALUES (?1, ?2)", [id, chat]));
        }
    }

    pub fn window(&self, chat: &str) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT id FROM windows WHERE chat = ?1")?;
            let rows = query.query_map([chat], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// The chat that a room became part of when another one took its place.
    pub fn replaced(&self, room: &str) -> Option<String> {
        self.run(|db| db.query_row("SELECT chat FROM replaced WHERE room = ?1", [room], |r| r.get(0)).optional())
    }

    /// Makes a room, and those it had replaced, part of the chat of another.
    pub fn save_replaced(&self, room: &str, chat: &str) {
        self.run(|db| {
            db.execute("UPDATE replaced SET chat = ?2 WHERE chat = ?1", [room, chat])?;
            db.execute("INSERT OR REPLACE INTO replaced VALUES (?1, ?2)", [room, chat])
        });
        for table in OF_EVENTS {
            let query = format!("UPDATE OR REPLACE {table} SET chat = ?2 WHERE chat = ?1");
            self.run(|db| db.execute(&query, [room, chat]));
        }
        // Whoever has read something in the new room has read the old one.
        self.run(|db| {
            db.execute("UPDATE OR IGNORE receipts SET chat = ?2 WHERE chat = ?1", [room, chat])?;
            db.execute("DELETE FROM receipts WHERE chat = ?1", [room])
        });
    }

    /// The rooms that are part of a chat besides its own.
    pub fn rooms_of(&self, chat: &str) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT room FROM replaced WHERE chat = ?1")?;
            let rows = query.query_map([chat], |r| r.get(0))?;
            rows.collect()
        })
    }

    pub fn add_unread_own(&self, chat: &str, id: &str, ts: Timestamp) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO unread_own VALUES (?1, ?2, ?3)", params![id, chat, ts]));
    }

    pub fn unread_own_until(&self, chat: &str, ts: Timestamp) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT id FROM unread_own WHERE chat = ?1 AND ts <= ?2")?;
            let rows = query.query_map(params![chat, ts], |r| r.get(0))?;
            rows.collect()
        })
    }

    pub fn forget_unread_own_until(&self, chat: &str, ts: Timestamp) {
        self.run(|db| db.execute("DELETE FROM unread_own WHERE chat = ?1 AND ts <= ?2", params![chat, ts]));
    }

    pub fn marks(&self, chat: &str) -> Marks {
        self.run(|db| {
            db.query_row("SELECT delivered, read FROM marks WHERE chat = ?1", [chat], |r| {
                Ok(Marks { delivered: r.get(0)?, read: r.get(1)? })
            })
            .optional()
        })
        .unwrap_or_default()
    }

    /// Moves the marks forward, never back.
    pub fn raise_marks(&self, chat: &str, marks: Marks) {
        self.run(|db| {
            db.execute(
                "INSERT INTO marks VALUES (?1, ?2, ?3) ON CONFLICT DO UPDATE SET
                 delivered = MAX(delivered, excluded.delivered), read = MAX(read, excluded.read)",
                params![chat, marks.delivered, marks.read],
            )
        });
    }

    pub fn add_undecrypted(&self, chat: &str, id: &str, session: &str) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO undecrypted VALUES (?1, ?2, ?3)", [id, chat, session]));
    }

    pub fn remove_undecrypted(&self, id: &str) {
        self.run(|db| db.execute("DELETE FROM undecrypted WHERE id = ?1", [id]));
    }

    /// The events of a room that wait for the key of a session.
    pub fn waiting_for(&self, room: &str, session: &str) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT id FROM undecrypted WHERE chat = ?1 AND session = ?2")?;
            let rows = query.query_map([room, session], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// Newest `(room, session)` pairs that still miss their key.
    pub fn undecrypted_sessions(&self, limit: u32) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT chat, session FROM undecrypted WHERE session != ''
                 GROUP BY chat, session ORDER BY MAX(rowid) DESC LIMIT ?1",
            )?;
            let rows = query.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Whether the library has this file with all of these facts about it, or
    /// will never have it.
    pub fn pack_image_known(&self, mxc: &str, facts: &[String]) -> bool {
        let row: Option<Option<String>> = self.run(|db| {
            db.query_row("SELECT hash FROM pack_images WHERE mxc = ?1 AND done", [mxc], |r| r.get(0)).optional()
        });
        row.is_some_and(|hash| hash.is_none_or(|hash| self.pack_facts_known(&hash, facts)))
    }

    pub fn pack_facts_known(&self, hash: &str, facts: &[String]) -> bool {
        let known: Vec<String> = self.run(|db| {
            let mut query = db.prepare_cached("SELECT fact FROM pack_facts WHERE hash = ?1")?;
            let rows = query.query_map([hash], |r| r.get(0))?;
            rows.collect()
        });
        facts.iter().all(|fact| known.contains(fact))
    }

    /// Forgets what the library was told about a file that starts like this.
    pub fn forget_pack_facts(&self, hash: &str, start: &str) {
        self.run(|db| {
            db.execute("DELETE FROM pack_facts WHERE hash = ?1 AND substr(fact, 1, length(?2)) = ?2", [hash, start])
        });
    }

    /// Records what the library was told about a file.
    pub fn add_pack_facts(&self, hash: &str, facts: &[String]) {
        for fact in facts {
            self.run(|db| db.execute("INSERT OR IGNORE INTO pack_facts VALUES (?1, ?2)", [hash, fact]));
        }
    }

    /// Records a file as handled. `hash` identifies its content; a file the
    /// library cannot hold has none.
    pub fn set_pack_image(&self, mxc: &str, hash: Option<&str>) {
        self.run(|db| {
            db.execute(
                "INSERT INTO pack_images (mxc, hash, done) VALUES (?1, ?2, 1)
                 ON CONFLICT DO UPDATE SET hash = excluded.hash, done = 1",
                params![mxc, hash],
            )
        });
    }

    /// Counts a failure, and gives the file up after `limit` of them.
    pub fn pack_image_failed(&self, mxc: &str, limit: u32) {
        self.run(|db| {
            db.execute(
                "INSERT INTO pack_images (mxc, tries) VALUES (?1, 1)
                 ON CONFLICT DO UPDATE SET tries = tries + 1, done = tries + 1 >= ?2",
                params![mxc, limit],
            )
        });
    }

    /// Whether the library will never have this file: it has a format the
    /// library does not take, or the server did not give it in all its tries.
    pub fn pack_image_unusable(&self, mxc: &str) -> bool {
        self.run(|db| {
            db.query_row("SELECT 1 FROM pack_images WHERE mxc = ?1 AND done AND hash IS NULL", [mxc], |_| Ok(true))
                .optional()
        })
        .unwrap_or(false)
    }

    /// Addresses of the files that the library has.
    pub fn held_pack_images(&self) -> HashSet<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT mxc FROM pack_images WHERE done AND hash IS NOT NULL")?;
            let rows = query.query_map([], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// The packs the daemon was told of, also by an earlier run.
    pub fn known_packs(&self) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT id FROM packs ORDER BY position")?;
            let rows = query.query_map([], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// Keeps what the daemon was told of a pack.
    pub fn save_pack(&self, id: &str, position: u32, facts: &str) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO packs VALUES (?1, ?2, ?3)", params![id, position, facts]));
    }

    pub fn forget_pack(&self, id: &str) {
        self.run(|db| db.execute("DELETE FROM packs WHERE id = ?1", [id]));
    }

    /// Notes the address of the pack of a sticker that came in a chat. Only the
    /// last ones are kept. Returns whether it is news.
    pub fn save_received_pack(&self, url: &str, network: &str, ts: Timestamp) -> bool {
        let before = self.received_packs();
        self.run(|db| {
            db.execute(
                "INSERT INTO received_packs VALUES (?1, ?2, ?3)
                 ON CONFLICT DO UPDATE SET ts = MAX(ts, excluded.ts)",
                params![url, network, ts],
            )?;
            db.execute(
                "DELETE FROM received_packs WHERE url NOT IN
                 (SELECT url FROM received_packs ORDER BY ts DESC, rowid DESC LIMIT ?1)",
                [RECEIVED_PACKS],
            )
        });
        // An older one than all that are kept is none.
        let is_there = |packs: &[(String, String)]| packs.iter().any(|(one, _)| one == url);
        !is_there(&before) && is_there(&self.received_packs())
    }

    /// `(address, network)` of those packs, the newest first.
    pub fn received_packs(&self) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT url, network FROM received_packs ORDER BY ts DESC, rowid DESC")?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    pub fn forget_received_pack(&self, url: &str) {
        self.run(|db| db.execute("DELETE FROM received_packs WHERE url = ?1", [url]));
    }

    /// Where the copy of a pack of the library is, and what was written there.
    pub fn mirrored(&self, pack: &str) -> Option<(String, String)> {
        self.run(|db| {
            let query = "SELECT remote, hash FROM mirrored WHERE pack = ?1";
            db.query_row(query, [pack], |r| Ok((r.get(0)?, r.get(1)?))).optional()
        })
    }

    /// The copies there are, each with the pack of the library that it is of.
    pub fn mirrored_packs(&self) -> HashMap<String, String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT remote, pack FROM mirrored")?;
            let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    pub fn save_mirrored(&self, pack: &str, remote: &str, hash: &str) {
        self.run(|db| db.execute("INSERT OR REPLACE INTO mirrored VALUES (?1, ?2, ?3)", [pack, remote, hash]));
    }

    pub fn forget_mirrored(&self, remote: &str) {
        self.run(|db| db.execute("DELETE FROM mirrored WHERE remote = ?1", [remote]));
    }

    /// Addresses of the files with this content.
    pub fn pack_images_with(&self, hash: &str) -> Vec<String> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT mxc FROM pack_images WHERE hash = ?1 ORDER BY rowid")?;
            let rows = query.query_map([hash], |r| r.get(0))?;
            rows.collect()
        })
    }

    pub fn favorites(&self) -> Vec<Favorite> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT mxc, hash, state FROM pack_favorites")?;
            let rows = query.query_map([], |r| {
                let state = match r.get(2)? {
                    0 => FavoriteState::Added,
                    1 => FavoriteState::Seen,
                    3 => FavoriteState::Half,
                    _ => FavoriteState::Removed,
                };
                Ok(Favorite { mxc: r.get(0)?, hash: r.get(1)?, state })
            })?;
            rows.collect()
        })
    }

    pub fn set_favorite(&self, mxc: &str, hash: &str, state: FavoriteState) {
        self.run(|db| {
            db.execute("INSERT OR REPLACE INTO pack_favorites VALUES (?1, ?2, ?3)", params![mxc, hash, state as i64])
        });
    }

    pub fn forget_favorite(&self, mxc: &str) {
        self.run(|db| db.execute("DELETE FROM pack_favorites WHERE mxc = ?1", [mxc]));
    }

    /// Records which event a message became. Sent again, it is another one. The
    /// same event keeps what a bridge has said of it.
    pub fn save_sent(&self, local_id: &str, chat: &str, event_id: &str, ts: Timestamp, tries: u32) {
        self.run(|db| {
            db.execute(
                "INSERT INTO sent (local_id, chat, event_id, ts, tries) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(local_id) DO UPDATE SET chat = excluded.chat, event_id = excluded.event_id,
                 ts = excluded.ts, tries = excluded.tries, failed = failed AND event_id = excluded.event_id",
                params![local_id, chat, event_id, ts, tries],
            )
        });
    }

    pub fn sent(&self, local_id: &str) -> Option<Sent> {
        self.find_sent("local_id", local_id)
    }

    pub fn sent_by_event(&self, event_id: &str) -> Option<Sent> {
        self.find_sent("event_id", event_id)
    }

    fn find_sent(&self, column: &str, id: &str) -> Option<Sent> {
        let query = format!("SELECT local_id, chat, event_id, failed, tries FROM sent WHERE {column} = ?1");
        self.run(|db| {
            db.query_row(&query, [id], |r| {
                Ok(Sent {
                    local_id: r.get(0)?,
                    chat: r.get(1)?,
                    event_id: r.get(2)?,
                    failed: r.get(3)?,
                    tries: r.get(4)?,
                })
            })
            .optional()
        })
    }

    pub fn mark_sent_failed(&self, event_id: &str, failed: bool) {
        self.run(|db| db.execute("UPDATE sent SET failed = ?2 WHERE event_id = ?1", params![event_id, failed]));
    }

    /// Keeps what a bridge said for a moment, since it can come before the
    /// event it speaks of is known here.
    pub fn keep_report(&self, report: Report) {
        let mut early = self.early.lock().unwrap_or_else(PoisonError::into_inner);
        early.retain(|(at, kept)| at.elapsed() < EARLY && kept.target != report.target);
        early.push((Instant::now(), report));
        self.told.notify_waiters();
    }

    /// What a bridge said of an event. `take`: nobody has to be told it again.
    pub fn report(&self, target: &str, take: bool) -> Option<Report> {
        let mut early = self.early.lock().unwrap_or_else(PoisonError::into_inner);
        let i = early.iter().position(|(at, kept)| at.elapsed() < EARLY && kept.target == target)?;
        Some(if take { early.remove(i).1 } else { early[i].1.clone() })
    }

    fn sending(&self) -> MutexGuard<'_, HashMap<String, Option<SendFailed>>> {
        self.sending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start_sending<'a>(&'a self, local_id: &'a str) -> Sending<'a> {
        self.sending().insert(local_id.to_string(), None);
        Sending { links: self, local_id }
    }

    /// Leaves what became of a message to the send that has not returned.
    /// False when there is none.
    pub fn answer_send(&self, local_id: &str, failed: Option<&SendFailed>) -> bool {
        let mut sending = self.sending();
        let Some(answer) = sending.get_mut(local_id) else { return false };
        *answer = failed.cloned();
        true
    }

    /// Forgets what was sent and deleted before a time, about which no bridge
    /// has anything more to say.
    pub fn forget_sent_before(&self, ts: Timestamp) {
        for table in ["sent", "redactions"] {
            self.run(|db| db.execute(&format!("DELETE FROM {table} WHERE ts < ?1"), [ts]));
        }
    }

    pub fn forget_reached_before(&self, ts: Timestamp) {
        self.run(|db| db.execute("DELETE FROM delivered WHERE ts < ?1", [ts]));
    }

    /// Records that one event took the place of another, or of what had taken
    /// it already, which is then returned. Nothing when it was known.
    pub fn save_superseded(&self, chat: &str, old: &str, new: &str) -> Option<String> {
        let last = self.latest(old);
        if last == new || self.latest(new) != new {
            return None;
        }
        self.run(|db| db.execute("INSERT OR REPLACE INTO superseded VALUES (?1, ?2, ?3)", [&last, new, chat]));
        Some(last)
    }

    /// The event that took the place of this one.
    pub fn superseded(&self, event_id: &str) -> Option<String> {
        self.run(|db| {
            db.query_row("SELECT by_id FROM superseded WHERE event_id = ?1", [event_id], |r| r.get(0)).optional()
        })
    }

    /// The last of those that took the place of an event one after another; the
    /// event itself when none did.
    pub fn latest(&self, event_id: &str) -> String {
        let mut last = event_id.to_string();
        while let Some(next) = self.superseded(&last) {
            last = next;
        }
        last
    }

    /// The first of the events that this one is another try of.
    pub fn first_try(&self, event_id: &str) -> String {
        let mut first = event_id.to_string();
        while let Some(before) = self.run(|db| {
            db.query_row("SELECT event_id FROM superseded WHERE by_id = ?1", [&first], |r| r.get(0)).optional()
        }) {
            first = before;
        }
        first
    }

    /// Records a redaction of the account, in case its bridge fails with it.
    pub fn save_redaction(&self, chat: &str, id: &str, target: &str, ts: Timestamp) {
        self.run(|db| {
            db.execute("INSERT OR REPLACE INTO redactions VALUES (?1, ?2, ?3, ?4)", params![id, chat, target, ts])
        });
    }

    /// The event that a redaction of the account took away.
    pub fn redacted_by(&self, id: &str) -> Option<String> {
        self.run(|db| db.query_row("SELECT target FROM redactions WHERE id = ?1", [id], |r| r.get(0)).optional())
    }

    pub fn order(&self, chat: &str) -> Order {
        self.run(|db| {
            let query = "SELECT shown, shown_event, counted, counted_ts FROM orders WHERE chat = ?1";
            db.query_row(query, [chat], |r| {
                Ok(Order { shown: r.get(0)?, shown_event: r.get(1)?, counted: r.get(2)?, counted_ts: r.get(3)? })
            })
            .optional()
        })
        .unwrap_or_default()
    }

    /// Moves the newest events of a chat forward, never back.
    pub fn raise_order(&self, chat: &str, new: Order) {
        let mut order = self.order(chat);
        if new.shown > order.shown {
            (order.shown, order.shown_event) = (new.shown, new.shown_event);
        }
        if new.counted > order.counted {
            (order.counted, order.counted_ts) = (new.counted, new.counted_ts);
        }
        self.run(|db| {
            db.execute(
                "INSERT OR REPLACE INTO orders VALUES (?1, ?2, ?3, ?4, ?5)",
                params![chat, order.shown, order.shown_event, order.counted, order.counted_ts],
            )
        });
    }

    /// Keeps what the server said of somebody, and when.
    pub fn save_person(&self, person: &Person, seen: Timestamp) {
        let bot = u8::from(person.bridge_bot) | u8::from(person.network_bot) << 1;
        self.run(|db| {
            db.execute(
                "INSERT OR REPLACE INTO people VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    person.id,
                    person.name,
                    person.network,
                    person.remote_id,
                    person.phone,
                    person.username,
                    person.email,
                    bot,
                    seen
                ],
            )
        });
    }

    pub fn person(&self, user: &str) -> Option<(Person, Timestamp)> {
        self.run(|db| {
            let columns = "name, network, remote_id, phone, username, email, bot, seen";
            db.query_row(&format!("SELECT {columns} FROM people WHERE user = ?1"), [user], |r| {
                let bot: u8 = r.get(6)?;
                let person = Person {
                    id: user.to_string(),
                    name: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    network: r.get(1)?,
                    remote_id: r.get(2)?,
                    phone: r.get(3)?,
                    username: r.get(4)?,
                    email: r.get(5)?,
                    bridge_bot: bot & 1 != 0,
                    network_bot: bot & 2 != 0,
                };
                Ok((person, r.get(7)?))
            })
            .optional()
        })
    }

    pub fn forget_chat(&self, chat: &str) {
        let of_chat = ["unread_own", "marks", "undecrypted", "gaps", "places", "orders", "replaced", "receipts"];
        for table in OF_EVENTS.iter().chain(&of_chat) {
            self.run(|db| db.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [chat]));
        }
        self.take_note(&format!("{PINS}{chat}"));
    }

    /// Keeps up to where some people have read a chat. An older receipt does
    /// not take the place of a newer one.
    pub fn save_readers(&self, chat: &str, read: &[ReadUpTo]) {
        if read.is_empty() {
            return;
        }
        self.run(|db| {
            let all = db.unchecked_transaction()?;
            for ReadUpTo { user, event, ts, at } in read {
                all.execute(
                    "INSERT INTO receipts VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (chat, user) DO UPDATE SET
                     event = excluded.event, ts = excluded.ts, at = excluded.at WHERE excluded.at >= at",
                    params![chat, user, event, ts, at],
                )?;
            }
            all.commit()
        });
    }

    /// Who has read a chat at least up to a time, and when they did.
    pub fn readers(&self, chat: &str, at: Timestamp) -> Vec<(String, Timestamp)> {
        self.run(|db| {
            let mut query = db.prepare_cached("SELECT user, ts FROM receipts WHERE chat = ?1 AND at >= ?2")?;
            let rows = query.query_map(params![chat, at], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    /// Keeps whom a bridge says that a message reached.
    pub fn save_reached(&self, chat: &str, event: &str, users: &[String], ts: Timestamp) {
        self.run(|db| {
            let all = db.unchecked_transaction()?;
            for user in users {
                all.execute("INSERT OR IGNORE INTO delivered VALUES (?1, ?2, ?3, ?4)", params![event, user, chat, ts])?;
            }
            all.commit()
        });
    }

    pub fn reached(&self, chat: &str, event: &str) -> Vec<String> {
        self.run(|db| {
            let mut query =
                db.prepare_cached("SELECT user FROM delivered WHERE event = ?2 AND chat = ?1 ORDER BY ts, user")?;
            let rows = query.query_map([chat, event], |r| r.get(0))?;
            rows.collect()
        })
    }

    /// Whether the bridge of a chat has told whom any message of it reached.
    pub fn tells_reached(&self, chat: &str) -> bool {
        let known = "SELECT 1 FROM delivered WHERE chat = ?1 LIMIT 1";
        self.run(|db| db.query_row(known, [chat], |_| Ok(true)).optional()).unwrap_or(false)
    }
}

/// Moves the edits out of the table that kept only the newest of each message.
fn carry_edits_over(db: &Connection) -> rusqlite::Result<()> {
    let old = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'edits'";
    if db.query_row(old, [], |_| Ok(())).optional()?.is_some() {
        db.execute_batch(
            "BEGIN;
             INSERT OR IGNORE INTO edits2 (chat, target, sender, ts, content)
             SELECT chat, target, sender, ts, content FROM edits;
             DROP TABLE edits;
             COMMIT;",
        )?;
    }
    Ok(())
}

/// Adds a column to a table of an earlier version.
fn add_column(db: &Connection, table: &str, column: &str, kind: &str) -> rusqlite::Result<()> {
    let known = "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2";
    if db.query_row(known, [table, column], |_| Ok(())).optional()?.is_none() {
        db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, sender: &str, key: &str) -> ReactionRow {
        ReactionRow { id: id.into(), target: "$m".into(), sender: sender.into(), key: key.into() }
    }

    #[test]
    fn reactions_are_counted_per_sender() {
        let links = Links::in_memory();
        links.add_reaction("!r", &row("$1", "@a:x", "👍"));
        links.add_reaction("!r", &row("$2", "@me:x", "👍"));
        links.add_reaction("!r", &row("$2", "@me:x", "👍"));
        links.add_reaction("!r", &row("$3", "@a:x", "❤️"));
        assert_eq!(
            links.reactions("!r", "$m", "@me:x"),
            vec![
                Reaction { emoji: "👍".into(), count: 2, mine: true, ..Default::default() },
                Reaction { emoji: "❤️".into(), count: 1, mine: false, ..Default::default() },
            ]
        );
        assert_eq!(links.reactions_by("!r", "$m", "@me:x"), vec![("$2".to_string(), "👍".to_string())]);
        assert_eq!(links.remove_reaction("$2").as_deref(), Some("$m"));
        assert_eq!(links.remove_reaction("$2"), None);
        assert!(!links.reactions("!r", "$m", "@me:x")[0].mine);
    }

    #[test]
    fn older_edits_do_not_win() {
        let links = Links::in_memory();
        assert!(links.save_edit("!r", &edit("$2", 20, "new")));
        assert!(!links.save_edit("!r", &edit("$1", 10, "old")));
        assert_eq!(links.edit("!r", "$m", "@a:x"), Some(edit("$2", 20, "new")));
        assert_eq!(links.edit("!r", "$m", "@b:x"), None);
    }

    fn edit(id: &str, ts: Timestamp, body: &str) -> Edit {
        let content = Content::Text { body: body.into() };
        Edit { id: id.into(), target: "$m".into(), sender: "@a:x".into(), ts, content, entities: None, quiet: false }
    }

    #[test]
    fn only_the_last_received_packs_are_kept() {
        let links = Links::in_memory();
        for i in 0..60 {
            assert!(links.save_received_pack(&format!("https://x/{i}"), "telegram", i));
        }
        let packs = links.received_packs();
        assert_eq!((packs.len(), packs[0].0.as_str()), (50, "https://x/59"));
        // Seen again, it is no news but goes first; a very old one is not kept.
        assert!(!links.save_received_pack("https://x/20", "telegram", 100));
        assert_eq!(links.received_packs()[0].0, "https://x/20");
        assert!(!links.save_received_pack("https://x/old", "telegram", 1));
        links.forget_received_pack("https://x/20");
        assert_eq!(links.received_packs().len(), 49);
    }

    #[test]
    fn edits_are_all_kept() {
        let links = Links::in_memory();
        let (one, two, three) = (edit("$1", 10, "a"), edit("$2", 20, "b"), edit("$3", 30, "c"));
        for edit in [&three, &one, &two, &one] {
            links.save_edit("!r", edit);
        }
        assert_eq!(links.edits_of("!r", "$m", "@a:x"), [one, two.clone(), three.clone()]);
        assert_eq!(links.edit_target("!r", "$2"), Some(("$m".into(), "@a:x".into())));
        assert_eq!((links.edit_target("!r", "$4"), links.edit_target("!s", "$2")), (None, None));

        // One that was taken back leaves the one before, and does not return.
        assert!(links.remove_edit("!r", "$3") && !links.remove_edit("!r", "$3"));
        assert!(!links.save_edit("!r", &three));
        assert_eq!(links.edit("!r", "$m", "@a:x"), Some(two));
        assert!(links.edit_target("!r", "$3").is_some());

        // Told of one edit, the message counts as edited.
        assert!(links.save_edit("!r", &Edit { quiet: true, ..edit("$5", 50, "e") }));
        assert!(!links.edit("!r", "$m", "@a:x").unwrap().quiet);
        links.clear_edits("!r", "$m");
        assert!(links.save_edit("!r", &Edit { quiet: true, ..edit("$5", 50, "e") }));
        assert!(links.edit("!r", "$m", "@a:x").unwrap().quiet);
    }

    #[test]
    fn old_edits_table_is_carried_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("links.db");
        let db = Connection::open(&path).unwrap();
        let content = serde_json::to_string(&Content::Text { body: "new".into() }).unwrap();
        db.execute_batch(
            "CREATE TABLE edits (chat TEXT NOT NULL, target TEXT NOT NULL, sender TEXT NOT NULL,
             ts INTEGER NOT NULL, content TEXT NOT NULL, PRIMARY KEY (chat, target, sender));",
        )
        .unwrap();
        db.execute("INSERT INTO edits VALUES ('!r', '$m', '@a:x', 20, ?1)", [content]).unwrap();
        drop(db);
        for _ in 0..2 {
            let links = Links::open(&path).unwrap();
            assert_eq!(links.edit("!r", "$m", "@a:x"), Some(edit("", 20, "new")));
        }
        // Read again, it has its id and is not a second one.
        let links = Links::open(&path).unwrap();
        assert!(links.save_edit("!r", &edit("$2", 20, "new")));
        assert_eq!(links.edits_of("!r", "$m", "@a:x"), [edit("$2", 20, "new")]);
    }

    #[test]
    fn a_replaced_room_goes_along_with_its_chat() {
        let links = Links::in_memory();
        links.add_reaction("!a", &row("$1", "@a:x", "👍"));
        links.save_edit("!a", &edit("$2", 20, "new"));
        links.add_undecrypted("!a", "$u", "session");
        links.save_replaced("!a", "!b");
        assert_eq!(links.reactions("!b", "$m", "@me:x").len(), 1);
        assert!(links.edit("!b", "$m", "@a:x").is_some());
        // Replaced again, both are part of the last.
        links.save_replaced("!b", "!c");
        assert_eq!((links.replaced("!a").as_deref(), links.replaced("!b").as_deref()), (Some("!c"), Some("!c")));
        assert_eq!(links.reactions("!c", "$m", "@me:x").len(), 1);
        // The key is still asked for by the room of the event.
        assert_eq!(links.waiting_for("!a", "session"), ["$u"]);
        links.forget_chat("!c");
        assert!(links.rooms_of("!c").is_empty() && links.reactions("!c", "$m", "@me:x").is_empty());
    }

    #[test]
    fn the_newest_receipt_of_somebody_counts() {
        let links = Links::in_memory();
        let read = |user: &str, event: &str, ts, at| ReadUpTo { user: user.into(), event: event.into(), ts, at };
        links.save_readers("!b", &[read("@a:x", "$2", 25, 20), read("@b:x", "$1", 15, 10)]);
        links.save_readers("!b", &[read("@a:x", "$1", 30, 10)]);
        links.save_readers("!a", &[read("@b:x", "$0", 6, 5), read("@c:x", "$0", 7, 5)]);
        assert_eq!(links.readers("!b", 11), [("@a:x".to_string(), 25)]);
        // Of the room before only the ones who did not come along are left.
        links.save_replaced("!a", "!b");
        let mut all = links.readers("!b", 0);
        all.sort();
        assert_eq!(all, [("@a:x", 25), ("@b:x", 15), ("@c:x", 7)].map(|(user, ts)| (user.to_string(), ts)));

        links.save_reached("!b", "$1", &["@a:x".to_string(), "@b:x".to_string()], 100);
        links.save_reached("!b", "$1", &["@a:x".to_string()], 200);
        assert_eq!(links.reached("!b", "$1"), ["@a:x", "@b:x"]);
        links.forget_reached_before(150);
        assert!(!links.tells_reached("!b"));
        links.forget_chat("!b");
        assert!(links.readers("!b", 0).is_empty());
    }

    #[test]
    fn the_same_emoji_with_and_without_selector() {
        let links = Links::in_memory();
        links.add_reaction("!r", &row("$1", "@a:x", "❤"));
        links.add_reaction("!r", &row("$2", "@me:x", "❤\u{fe0f}"));
        let both = Reaction { emoji: "❤\u{fe0f}".into(), count: 2, mine: true, ..Default::default() };
        assert_eq!(links.reactions("!r", "$m", "@me:x"), [both]);
    }

    #[test]
    fn pack_files_are_handled_once() {
        let links = Links::in_memory();
        let facts = |facts: &[&str]| facts.iter().map(|fact| fact.to_string()).collect::<Vec<_>>();
        for _ in 0..2 {
            links.pack_image_failed("mxc://x/a", 3);
            assert!(!links.pack_image_known("mxc://x/a", &[]));
        }
        links.pack_image_failed("mxc://x/a", 3);
        assert!(links.pack_image_known("mxc://x/a", &facts(&["word:new"])));
        assert!(links.pack_image_unusable("mxc://x/a"));

        links.set_pack_image("mxc://x/b", Some("hash"));
        links.add_pack_facts("hash", &facts(&["pack:P", "word:a"]));
        assert_eq!(links.pack_images_with("hash"), ["mxc://x/b"]);
        assert!(links.pack_image_known("mxc://x/b", &facts(&["pack:P"])));
        assert!(!links.pack_image_known("mxc://x/b", &facts(&["pack:P", "word:b"])));
        assert!(!links.pack_image_known("mxc://x/c", &[]));
        assert!(!links.pack_image_unusable("mxc://x/b"));
        assert!(!links.pack_image_unusable("mxc://x/c"));
    }

    #[test]
    fn failures_that_may_pass_have_more_tries() {
        let links = Links::in_memory();
        for _ in 0..4 {
            links.pack_image_failed("mxc://x/a", 20);
        }
        assert!(!links.pack_image_unusable("mxc://x/a"));
        // A refusal after them counts against the smaller number.
        links.pack_image_failed("mxc://x/a", 5);
        assert!(links.pack_image_unusable("mxc://x/a"));
    }

    #[test]
    fn gaps_stay_until_they_are_closed() {
        let links = Links::in_memory();
        let gap = |chat: &str, since, head: &str, opened| Gap { chat: chat.into(), since, head: head.into(), opened };
        links.open_gap(&gap("!b", 50, "$b", 2));
        links.open_gap(&gap("!a", 70, "$a1", 1));
        assert_eq!(links.gaps(), vec![gap("!a", 70, "$a1", 1), gap("!b", 50, "$b", 2)]);

        // A second hole in a chat keeps the start of the first.
        let read = links.gaps().remove(0);
        links.open_gap(&gap("!a", 90, "$a2", 3));
        assert_eq!(links.gaps(), vec![gap("!b", 50, "$b", 2), gap("!a", 70, "$a2", 3)]);
        assert_eq!((links.gap_start("!a"), links.gap_start("!c")), (Some(70), None));
        // The one read before it opened again is not the one to close.
        links.close_gap(&read);
        assert_eq!(links.gaps().len(), 2);
        links.close_gap(&gap("!a", 70, "$a2", 3));
        links.forget_chat("!b");
        assert!(links.gaps().is_empty());
    }

    #[test]
    fn places_go_back() {
        let links = Links::in_memory();
        assert_eq!(links.places_before("!r", 3), -3);
        assert_eq!(links.places_before("!r", 2), -5);
        assert_eq!(links.places_before("!other", 1), -1);
        links.forget_chat("!r");
        assert_eq!(links.places_before("!r", 1), -1);
    }

    #[test]
    fn what_was_sent_is_known_by_both_ids() {
        let links = Links::in_memory();
        links.save_sent("local-1", "!r", "$1", 10, 0);
        let sent = links.sent("local-1").unwrap();
        assert_eq!((sent.event_id.as_str(), sent.failed, sent.tries), ("$1", false, 0));
        links.mark_sent_failed("$1", true);
        // The answer of the server may come after what the bridge says.
        links.save_sent("local-1", "!r", "$1", 11, 0);
        assert!(links.sent_by_event("$1").unwrap().failed);
        // Sent again it is another event, which has not failed.
        links.save_sent("local-1", "!r", "$2", 20, 1);
        assert_eq!(links.sent_by_event("$1"), None);
        let sent = links.sent("local-1").unwrap();
        assert_eq!((sent.event_id.as_str(), sent.failed, sent.tries), ("$2", false, 1));

        links.save_redaction("!r", "$x", "$2", 5);
        assert_eq!(links.redacted_by("$x").as_deref(), Some("$2"));
        links.forget_sent_before(20);
        assert!(links.sent("local-1").is_some() && links.redacted_by("$x").is_none());
        links.forget_sent_before(21);
        assert_eq!(links.sent("local-1"), None);
    }

    #[test]
    fn what_becomes_of_a_message_is_the_answer_of_its_send() {
        let links = Links::in_memory();
        let failed = SendFailed { code: "x", detail: None, retry_at: None };
        assert!(!links.answer_send("local-1", Some(&failed)));
        let sending = links.start_sending("local-1");
        assert!(links.answer_send("local-1", Some(&failed)) && !links.answer_send("local-2", None));
        assert_eq!(sending.end().map(|failed| failed.code), Some("x"));
        // The last word counts, and a send that was given up is no longer there.
        let sending = links.start_sending("local-1");
        assert!(links.answer_send("local-1", Some(&failed)) && links.answer_send("local-1", None));
        assert!(sending.end().is_none());
        drop(links.start_sending("local-1"));
        assert!(!links.answer_send("local-1", None));
    }

    #[test]
    fn a_message_tried_often_leads_to_its_last_event() {
        let links = Links::in_memory();
        links.save_superseded("!r", "$1", "$2");
        // The first one is named whatever came in between.
        links.save_superseded("!r", "$1", "$3");
        assert_eq!((links.latest("$1").as_str(), links.latest("$2").as_str()), ("$3", "$3"));
        assert_eq!((links.first_try("$3").as_str(), links.latest("$4").as_str()), ("$1", "$4"));
        // Seen again, neither leads back.
        links.save_superseded("!r", "$1", "$2");
        links.save_superseded("!r", "$1", "$3");
        links.save_superseded("!r", "$3", "$1");
        assert_eq!((links.latest("$1").as_str(), links.superseded("$3")), ("$3", None));
        links.forget_chat("!r");
        assert_eq!(links.superseded("$1"), None);
    }

    #[test]
    fn the_newest_events_only_move_forward() {
        let links = Links::in_memory();
        let order = |shown, event: &str, counted| Order {
            shown: Some(shown),
            shown_event: Some(event.into()),
            counted,
            counted_ts: counted.map(|order| order * 10),
        };
        assert_eq!(links.order("!r"), Order::default());
        links.raise_order("!r", order(-5, "$a", None));
        links.raise_order("!r", order(7, "$b", Some(6)));
        links.raise_order("!r", order(3, "$c", Some(3)));
        assert_eq!(links.order("!r"), order(7, "$b", Some(6)));
        links.raise_order("!r", order(8, "$d", None));
        assert_eq!(links.order("!r"), order(8, "$d", Some(6)));
        links.forget_chat("!r");
        assert_eq!(links.order("!r"), Order::default());
    }

    #[test]
    fn flags_and_notes() {
        let links = Links::in_memory();
        assert!(!links.flag("f"));
        links.set_flag("f");
        links.set_flag("f");
        assert!(links.flag("f"));
        links.clear_flag("f");
        assert!(!links.flag("f"));

        assert_eq!(links.note("n"), None);
        links.set_note("n", "1");
        links.set_note("n", "2");
        assert_eq!(links.note("n").as_deref(), Some("2"));
    }

    #[test]
    fn marks_only_move_forward() {
        let links = Links::in_memory();
        links.raise_marks("!r", Marks { delivered: 5, read: 3 });
        links.raise_marks("!r", Marks { delivered: 2, read: 4 });
        assert_eq!(links.marks("!r"), Marks { delivered: 5, read: 4 });
        links.add_unread_own("!r", "$1", 4);
        links.add_unread_own("!r", "$2", 9);
        assert_eq!(links.unread_own_until("!r", 4), vec!["$1".to_string()]);
        links.forget_chat("!r");
        assert_eq!(links.marks("!r"), Marks::default());
        assert!(links.unread_own_until("!r", 99).is_empty());
    }
}
