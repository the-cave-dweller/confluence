//! Small index of the relations between events.
//!
//! The daemon stores finished messages only. This keeps what is needed to
//! rebuild them when a related event arrives later or after a restart:
//! who reacted (so a redacted reaction can be subtracted), edits that arrive
//! before their original, own messages nobody has read yet and messages that
//! wait for their decryption key.
//!
//! It also remembers which stickers of the account's packs went to the
//! library, so that one deleted there does not come back, and the holes that
//! limited syncs left in the chats, until they are filled.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use confluence_core::model::{Content, Reaction, Timestamp};

pub struct Links {
    db: Mutex<Connection>,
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
    pub target: String,
    pub sender: String,
    pub ts: Timestamp,
    pub content: Content,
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

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS reactions (
    id TEXT PRIMARY KEY, chat TEXT NOT NULL, target TEXT NOT NULL,
    sender TEXT NOT NULL, key TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS reactions_target ON reactions (chat, target);
CREATE TABLE IF NOT EXISTS edits (
    chat TEXT NOT NULL, target TEXT NOT NULL, sender TEXT NOT NULL,
    ts INTEGER NOT NULL, content TEXT NOT NULL,
    PRIMARY KEY (chat, target, sender));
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
CREATE TABLE IF NOT EXISTS gaps (
    chat TEXT PRIMARY KEY, since INTEGER NOT NULL, head TEXT NOT NULL, opened INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS places (chat TEXT PRIMARY KEY, first INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS flags (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS notes (name TEXT PRIMARY KEY, value TEXT NOT NULL);
";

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
        Ok(Self { db: Mutex::new(db) })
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

    /// Forgets a reaction and returns the message it belonged to.
    pub fn remove_reaction(&self, id: &str) -> Option<String> {
        self.run(|db| {
            db.query_row("DELETE FROM reactions WHERE id = ?1 RETURNING target", [id], |r| r.get(0)).optional()
        })
    }

    pub fn reactions(&self, chat: &str, target: &str, me: &str) -> Vec<Reaction> {
        self.run(|db| {
            let mut query = db.prepare_cached(
                "SELECT key, COUNT(DISTINCT sender), MAX(sender = ?3) FROM reactions
                 WHERE chat = ?1 AND target = ?2 GROUP BY key ORDER BY MIN(rowid)",
            )?;
            let rows = query.query_map(params![chat, target, me], |r| {
                Ok(Reaction { emoji: r.get(0)?, count: r.get(1)?, mine: r.get(2)?, ..Default::default() })
            })?;
            rows.collect()
        })
    }

    /// Ids and emoji of one user's reactions to a message.
    pub fn reactions_by(&self, chat: &str, target: &str, sender: &str) -> Vec<(String, String)> {
        self.run(|db| {
            let mut query =
                db.prepare_cached("SELECT id, key FROM reactions WHERE chat = ?1 AND target = ?2 AND sender = ?3")?;
            let rows = query.query_map(params![chat, target, sender], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    pub fn clear_reactions(&self, chat: &str, target: &str) {
        self.run(|db| db.execute("DELETE FROM reactions WHERE chat = ?1 AND target = ?2", [chat, target]));
    }

    /// Keeps the newest edit of a message. Returns false for an outdated one,
    /// which happens when history is read backwards.
    pub fn save_edit(&self, chat: &str, edit: &Edit) -> bool {
        let Ok(content) = serde_json::to_string(&edit.content) else { return false };
        self.run(|db| {
            db.execute(
                "INSERT INTO edits VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO UPDATE SET ts = excluded.ts, content = excluded.content
                 WHERE excluded.ts >= edits.ts",
                params![chat, edit.target, edit.sender, edit.ts, content],
            )
        }) > 0
    }

    pub fn edit(&self, chat: &str, target: &str, sender: &str) -> Option<Content> {
        let json: Option<String> = self.run(|db| {
            db.query_row(
                "SELECT content FROM edits WHERE chat = ?1 AND target = ?2 AND sender = ?3",
                [chat, target, sender],
                |r| r.get(0),
            )
            .optional()
        });
        serde_json::from_str(&json?).ok()
    }

    pub fn clear_edits(&self, chat: &str, target: &str) {
        self.run(|db| db.execute("DELETE FROM edits WHERE chat = ?1 AND target = ?2", [chat, target]));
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

    /// Newest `(chat, session)` pairs that still miss their key.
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

    pub fn forget_chat(&self, chat: &str) {
        for table in ["reactions", "edits", "unread_own", "marks", "undecrypted", "gaps", "places"] {
            self.run(|db| db.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [chat]));
        }
    }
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
        let edit = |ts, body: &str| Edit {
            target: "$m".into(),
            sender: "@a:x".into(),
            ts,
            content: Content::Text { body: body.into() },
        };
        assert!(links.save_edit("!r", &edit(20, "new")));
        assert!(!links.save_edit("!r", &edit(10, "old")));
        assert_eq!(links.edit("!r", "$m", "@a:x"), Some(Content::Text { body: "new".into() }));
        assert_eq!(links.edit("!r", "$m", "@b:x"), None);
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
