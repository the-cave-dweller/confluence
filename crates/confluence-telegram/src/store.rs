//! Side store: the session itself and what the protocol needs to remember
//! about chats, messages and stickers that the daemon's archive has no place
//! for.
//!
//! The file holds the account's authorization key, so only its owner may read
//! it.

use std::collections::HashMap;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result};
use grammers_session::SessionData;
use grammers_session::types::{DcOption, UpdatesState};
use rusqlite::{Connection, OptionalExtension, Row, params};
use sha2::{Digest, Sha256};
use confluence_core::model::Timestamp;

use crate::ids::MessageRef;
use crate::peers::{Kind, Peer, Status, flag};
use crate::stickers::Record;
use crate::words;

/// A message as the side store keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Entry {
    pub chat: i64,
    pub id: i32,
    pub out: bool,
    /// Encoded media with what a download needs, for media messages only.
    pub media: Option<Vec<u8>>,
    /// What else it carries, encoded: media that are no file, or the film of a
    /// photo that has one.
    pub body: Option<Vec<u8>>,
    /// Its buttons, encoded.
    pub markup: Option<Vec<u8>>,
    /// What it was sent together with.
    pub album: Option<i64>,
    /// See `bit`.
    pub flags: u32,
    /// The own reactions to it, the oldest first, with blanks between; `None`
    /// when what came does not say.
    pub chosen: Option<String>,
    /// When it was last edited, in seconds.
    pub edited: Option<i32>,
    /// How often a post was passed on.
    pub forwards: Option<i32>,
    /// From the group that the chat was before it became a supergroup, which
    /// numbered its messages apart.
    pub old: bool,
    /// Found by a search: what lies between it and the rest of what is here is
    /// not known.
    pub apart: bool,
}

/// What the server says about a message, as the bits of `Entry::flags`.
pub mod bit {
    /// Nobody has listened to it, or looked at it, yet.
    pub const UNOPENED: u32 = 1;
    /// Goes away once it was opened.
    pub const ONCE: u32 = 1 << 1;
    pub const VIA_BOT: u32 = 1 << 2;
    pub const FORWARDED: u32 = 1 << 3;
    pub const PROTECTED: u32 = 1 << 4;
    pub const COMMENTS: u32 = 1 << 5;
    /// Written in the name of a channel.
    pub const POST: u32 = 1 << 6;
    /// Who reacted to it may be asked for.
    pub const LISTED: u32 = 1 << 7;
    pub const PINNED: u32 = 1 << 8;
}

/// The group a supergroup was before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub peer: i64,
    /// Its last message, when that is known.
    pub last: Option<i32>,
}

/// What `info` asked about a peer, as it is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptFull {
    pub fetched: Timestamp,
    /// Whether it has changed since, as far as is known.
    pub stale: bool,
    pub body: Vec<u8>,
}

/// What the server says about a chat, besides what the daemon shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ChatState {
    /// Newest message read here and by the others.
    pub read_in: i32,
    pub read_out: i32,
    /// Newest message already part of the unread count the server gave.
    pub counted: i32,
    /// Both for the messages of the group it was before.
    pub old_read: i32,
    pub old_counted: i32,
    /// Messages after this one were missed and are still to be fetched.
    pub gap_from: Option<i32>,
    /// Profile picture on disk.
    pub avatar: Option<i64>,
    /// Whether the first page of history was fetched.
    pub filled: bool,
}

impl ChatState {
    /// The newest message read here and the newest one in the unread count,
    /// among the chat's own or among those of the group it was before.
    pub fn marks(&self, old: bool) -> (i32, i32) {
        if old { (self.old_read, self.old_counted) } else { (self.read_in, self.counted) }
    }
}

/// What the chat list says of a chat, as it was told last.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Listed {
    /// Unread messages that mention me, and reactions to mine I have not seen.
    pub mentions: u32,
    pub reactions: u32,
    /// Whether the user marked the chat as unread by hand.
    pub marked: bool,
    /// Place among the pinned chats of its folder.
    pub pin_order: Option<u32>,
    /// 1 for the archive.
    pub folder: i32,
    /// After how many seconds messages go away, 0 for never; `None` when
    /// nothing was said.
    pub ttl: Option<u32>,
    /// Encoded notification settings.
    pub notify: Option<Vec<u8>>,
    pub draft: Option<String>,
}

/// One line of the chat list, as an answer of the server has it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Line {
    /// The newest message and its date, when that came along.
    pub top: i32,
    pub top_date: Option<i32>,
    pub folder: i32,
    pub pinned: bool,
    pub marked: bool,
    pub mentions: u32,
    pub reactions: u32,
    pub ttl: u32,
    pub notify: Vec<u8>,
}

/// What was seen here and the server has not heard of yet, as bits.
pub mod seen {
    pub const MENTIONS: u32 = 1;
    pub const REACTIONS: u32 = 1 << 1;
    /// The mark set by hand.
    pub const MARK: u32 = 1 << 2;
}

/// An installed sticker set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub id: i64,
    pub access_hash: i64,
    pub title: String,
    /// Changes whenever the set does.
    pub version: i32,
}

/// A sticker set the account made for the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnSet {
    pub id: i64,
    pub access_hash: i64,
    /// Which one it is: "Confluence", "Confluence 2"…
    pub number: i32,
    pub count: i32,
}

/// The number under which something was sent, and what became of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Token {
    /// The daemon's name for the message, and which part of it this is.
    pub local_id: String,
    pub part: u32,
    pub random_id: i64,
    pub chat: String,
    /// When it was first about to leave.
    pub first_try: Timestamp,
    /// Whether it left, as far as this side can tell.
    pub left: bool,
    /// When it is to be delivered, unless that is at once.
    pub at: Option<Timestamp>,
    /// The message it became.
    pub sent_id: Option<String>,
}

pub struct SideStore {
    db: Mutex<Connection>,
    /// Whose it is, by the daemon's name.
    account: String,
    /// Read for every request.
    home_dc: Mutex<i32>,
    dcs: Mutex<HashMap<i32, DcOption>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS state(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dcs(id INTEGER PRIMARY KEY, ipv4 TEXT NOT NULL, ipv6 TEXT NOT NULL, auth_key BLOB);
CREATE TABLE IF NOT EXISTS peers(
    id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, hash INTEGER, name TEXT NOT NULL DEFAULT '',
    username TEXT, phone TEXT, photo INTEGER,
    bot INTEGER NOT NULL DEFAULT 0, me INTEGER NOT NULL DEFAULT 0, gone INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS chats(
    id INTEGER PRIMARY KEY, read_in INTEGER NOT NULL DEFAULT 0, read_out INTEGER NOT NULL DEFAULT 0,
    counted INTEGER NOT NULL DEFAULT 0, gap_from INTEGER, avatar INTEGER,
    filled INTEGER NOT NULL DEFAULT 0, unsent_read INTEGER, marked INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS msgs(
    chat INTEGER NOT NULL, id INTEGER NOT NULL, out INTEGER NOT NULL, media BLOB,
    PRIMARY KEY(chat, id));
CREATE INDEX IF NOT EXISTS msgs_id ON msgs(id);
CREATE TABLE IF NOT EXISTS packs(
    id INTEGER PRIMARY KEY, access_hash INTEGER NOT NULL, title TEXT NOT NULL,
    version INTEGER NOT NULL, synced INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS stickers(
    doc INTEGER PRIMARY KEY, access_hash INTEGER NOT NULL, reference BLOB NOT NULL,
    dc INTEGER NOT NULL, size INTEGER NOT NULL, mime TEXT NOT NULL, set_id INTEGER, set_hash INTEGER,
    favorite INTEGER NOT NULL DEFAULT 0, used_ts INTEGER NOT NULL DEFAULT 0, pack TEXT,
    keywords TEXT NOT NULL DEFAULT '',
    hash TEXT, path TEXT, tries INTEGER NOT NULL DEFAULT 0, unsent INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS stickers_hash ON stickers(hash);
CREATE TABLE IF NOT EXISTS own_sets(
    id INTEGER PRIMARY KEY, access_hash INTEGER NOT NULL, number INTEGER NOT NULL, count INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS set_names(number INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS mirrored(hash TEXT PRIMARY KEY, doc INTEGER NOT NULL, set_id INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS uploads(hash TEXT PRIMARY KEY, path TEXT NOT NULL);
";

/// What later versions of the program added, one entry each. A store counts the
/// entries it has seen in its `user_version`. An entry never changes once it
/// was in a release: what is still missing goes into a new one at the end.
const STEPS: &[&str] = &[
    // 1: the numbers messages are sent under.
    "CREATE TABLE IF NOT EXISTS tokens(
         local_id TEXT NOT NULL, part INTEGER NOT NULL, random_id INTEGER NOT NULL, chat TEXT NOT NULL,
         first_try INTEGER NOT NULL, \"left\" INTEGER NOT NULL DEFAULT 0, at INTEGER, sent_id TEXT,
         PRIMARY KEY(local_id, part));
     CREATE INDEX IF NOT EXISTS tokens_random ON tokens(random_id);
     CREATE INDEX IF NOT EXISTS tokens_sent ON tokens(sent_id)",
    // 2: what a peer allows and what is asked about it, and the group a
    // supergroup was before, whose messages have numbers of their own.
    "ALTER TABLE peers ADD COLUMN flags INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE peers ADD COLUMN admin INTEGER;
     ALTER TABLE peers ADD COLUMN banned INTEGER;
     ALTER TABLE peers ADD COLUMN banned_until INTEGER;
     ALTER TABLE peers ADD COLUMN default_banned INTEGER;
     ALTER TABLE peers ADD COLUMN members INTEGER;
     ALTER TABLE peers ADD COLUMN status_kind INTEGER;
     ALTER TABLE peers ADD COLUMN status_ts INTEGER;
     ALTER TABLE peers ADD COLUMN emoji_status INTEGER;
     ALTER TABLE peers ADD COLUMN emoji_until INTEGER;
     CREATE TABLE IF NOT EXISTS full(
         peer INTEGER PRIMARY KEY, fetched INTEGER NOT NULL, stale INTEGER NOT NULL DEFAULT 0, body BLOB NOT NULL);
     ALTER TABLE chats ADD COLUMN old_peer INTEGER;
     ALTER TABLE chats ADD COLUMN old_max INTEGER;
     ALTER TABLE chats ADD COLUMN old_read INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE chats ADD COLUMN old_counted INTEGER NOT NULL DEFAULT 0;
     CREATE INDEX IF NOT EXISTS chats_old ON chats(old_peer);
     ALTER TABLE msgs ADD COLUMN old INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE IF NOT EXISTS msgs_next(
         chat INTEGER NOT NULL, id INTEGER NOT NULL, out INTEGER NOT NULL, media BLOB,
         old INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(chat, old, id));
     INSERT OR IGNORE INTO msgs_next(chat, id, out, media, old) SELECT chat, id, out, media, old FROM msgs;
     DROP TABLE msgs;
     ALTER TABLE msgs_next RENAME TO msgs;
     CREATE INDEX IF NOT EXISTS msgs_id ON msgs(id)",
    // 3: the rest of what the chat list says, and the folders of the account.
    "ALTER TABLE chats ADD COLUMN mentions INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE chats ADD COLUMN reactions INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE chats ADD COLUMN pin_order INTEGER;
     ALTER TABLE chats ADD COLUMN folder INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE chats ADD COLUMN ttl INTEGER;
     ALTER TABLE chats ADD COLUMN top INTEGER;
     ALTER TABLE chats ADD COLUMN top_date INTEGER;
     ALTER TABLE chats ADD COLUMN notify BLOB;
     ALTER TABLE chats ADD COLUMN draft TEXT;
     ALTER TABLE chats ADD COLUMN draft_ts INTEGER;
     ALTER TABLE chats ADD COLUMN draft_saved INTEGER;
     ALTER TABLE chats ADD COLUMN unsent_seen INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE IF NOT EXISTS folders(
         id INTEGER PRIMARY KEY, position INTEGER NOT NULL, body BLOB NOT NULL)",
    // 4: what the page of a person or chat shows, messages that a search
    // brought, and whose a public name was when it was asked last.
    "ALTER TABLE peers ADD COLUMN first_name TEXT;
     ALTER TABLE peers ADD COLUMN last_name TEXT;
     ALTER TABLE peers ADD COLUMN names TEXT;
     ALTER TABLE peers ADD COLUMN created INTEGER;
     ALTER TABLE msgs ADD COLUMN apart INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE IF NOT EXISTS resolved(name TEXT PRIMARY KEY, peer INTEGER NOT NULL, at INTEGER NOT NULL)",
    // 5: what a message has besides its file, and the web pages the server was
    // still reading when their messages came.
    "ALTER TABLE msgs ADD COLUMN body BLOB;
     ALTER TABLE msgs ADD COLUMN markup BLOB;
     ALTER TABLE msgs ADD COLUMN album INTEGER;
     ALTER TABLE msgs ADD COLUMN flags INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE msgs ADD COLUMN chosen TEXT;
     ALTER TABLE msgs ADD COLUMN edited INTEGER;
     ALTER TABLE msgs ADD COLUMN forwards INTEGER;
     CREATE TABLE IF NOT EXISTS pages(
         id INTEGER NOT NULL, chat INTEGER NOT NULL, old INTEGER NOT NULL DEFAULT 0, msg INTEGER NOT NULL,
         at INTEGER NOT NULL, PRIMARY KEY(id, chat, old, msg))",
];

/// Takes the steps a store has not seen, all of them or none, and returns how
/// many that were. A store of a newer version is left as it is.
fn climb(db: &mut Connection, steps: &[&str]) -> Result<usize> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let new = steps.get(version as usize..).unwrap_or_default();
    if new.is_empty() {
        return Ok(0);
    }
    let tx = db.transaction()?;
    for statement in new.iter().flat_map(|step| step.split(';')) {
        match tx.execute_batch(statement) {
            // The store has it from somewhere else.
            Err(e) if e.to_string().contains("duplicate column name") => {}
            done => done?,
        }
    }
    tx.pragma_update(None, "user_version", steps.len() as i64)?;
    tx.commit()?;
    Ok(new.len())
}

/// Numbers of messages are forgotten this long after they were first tried, or
/// after their hour. Nothing that waits to be sent gets this old.
const TOKEN_LIFETIME: Timestamp = 30 * 24 * 3600 * 1000;
/// The server gives up on reading a web page long before that.
const PAGE_LIFETIME: Timestamp = 24 * 3600 * 1000;
const TOKEN: &str = "local_id, part, random_id, chat, first_try, \"left\", at, sent_id";

fn read_token(r: &Row) -> rusqlite::Result<Token> {
    Ok(Token {
        local_id: r.get(0)?,
        part: r.get(1)?,
        random_id: r.get(2)?,
        chat: r.get(3)?,
        first_try: r.get(4)?,
        left: r.get(5)?,
        at: r.get(6)?,
        sent_id: r.get(7)?,
    })
}

/// Downloads of a sticker before giving up on it.
const STICKER_TRIES: i64 = 5;
/// Hexadecimal digits of a file's hash that tell it from all others. A copy in
/// one of the account's own sets carries them as a keyword, and Telegram takes
/// 64 characters of keywords for a sticker.
pub const MARK: usize = 32;

/// The start of a file's hash, by which its copy on the account is known.
pub fn mark(hash: &str) -> &str {
    hash.get(..MARK).unwrap_or(hash)
}
const PEER: &str = "id, kind, hash, name, username, phone, photo, bot, me, gone, flags, admin, banned, banned_until, \
                    default_banned, members, status_kind, status_ts, emoji_status, emoji_until, first_name, \
                    last_name, names, created";
const STICKER: &str = "doc, access_hash, reference, dc, size, set_id, set_hash, favorite, used_ts, pack, keywords, hash, path, mime";

fn read_peer(r: &Row) -> rusqlite::Result<Peer> {
    Ok(Peer {
        id: r.get(0)?,
        kind: Kind::from_code(r.get(1)?),
        hash: r.get(2)?,
        name: r.get(3)?,
        username: r.get(4)?,
        phone: r.get(5)?,
        photo: r.get(6)?,
        bot: r.get(7)?,
        me: r.get(8)?,
        gone: r.get(9)?,
        partial: false,
        flags: r.get(10)?,
        admin: r.get(11)?,
        banned: r.get(12)?,
        banned_until: r.get(13)?,
        default_banned: r.get(14)?,
        members: r.get(15)?,
        status: match (r.get(16)?, r.get(17)?) {
            (Some(kind), Some(number)) => Status::from_code(kind, number),
            _ => None,
        },
        emoji_status: r.get(18)?,
        emoji_until: r.get(19)?,
        first: r.get(20)?,
        last: r.get(21)?,
        names: r.get::<_, Option<String>>(22)?.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
        created: r.get(23)?,
    })
}

fn read_sticker(r: &Row) -> rusqlite::Result<Record> {
    Ok(Record {
        doc: r.get(0)?,
        access_hash: r.get(1)?,
        reference: r.get(2)?,
        dc: r.get(3)?,
        size: r.get(4)?,
        set: match (r.get(5)?, r.get(6)?) {
            (Some(id), Some(hash)) => Some((id, hash)),
            _ => None,
        },
        favorite: r.get(7)?,
        used_ts: r.get(8)?,
        pack: r.get(9)?,
        keywords: r.get::<_, String>(10)?.lines().map(str::to_string).collect(),
        hash: r.get(11)?,
        path: r.get(12)?,
        mime: r.get(13)?,
    })
}

impl SideStore {
    pub fn open(path: &Path, account: &str) -> Result<Self> {
        // Created first: SQLite gives its companion files the same mode.
        std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        Self::with(db, account)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with(Connection::open_in_memory().unwrap(), "tg-1").unwrap()
    }

    fn with(mut db: Connection, account: &str) -> Result<Self> {
        db.execute_batch(SCHEMA)?;
        climb(&mut db, STEPS)?;
        let version = env!("CARGO_PKG_VERSION");
        if db.execute(
            "INSERT INTO state(key, value) VALUES('version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = ?1 WHERE value != ?1",
            [version],
        )? > 0
        {
            db.execute("UPDATE stickers SET tries = 0 WHERE path IS NULL", [])?;
        }
        // Written with the whole hash by earlier versions.
        db.execute("UPDATE OR REPLACE mirrored SET hash = substr(hash, 1, ?1) WHERE length(hash) > ?1", [MARK as i64])?;
        let known = SessionData::default();
        let mut dcs = known.dc_options;
        let stored = db
            .prepare("SELECT id, ipv4, ipv6, auth_key FROM dcs")?
            .query_map([], |r| {
                Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<Vec<u8>>>(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, ipv4, ipv6, key) in stored {
            let option = DcOption {
                id,
                ipv4: ipv4.parse().context(words::BAD_SERVER_ADDRESS)?,
                ipv6: ipv6.parse().context(words::BAD_SERVER_ADDRESS)?,
                auth_key: key.and_then(|k| k.try_into().ok()),
            };
            dcs.insert(id, option);
        }
        let store = SideStore {
            db: Mutex::new(db),
            account: account.to_string(),
            home_dc: Mutex::new(known.home_dc),
            dcs: Mutex::new(dcs),
        };
        if let Some(dc) = store.number("home_dc")? {
            *lock(&store.home_dc) = dc as i32;
        }
        Ok(store)
    }

    // Loose values

    pub fn number(&self, key: &str) -> Result<Option<i64>> {
        let text: Option<String> =
            lock(&self.db).query_row("SELECT value FROM state WHERE key = ?1", [key], |r| r.get(0)).optional()?;
        Ok(text.and_then(|t| t.parse().ok()))
    }

    pub fn set_number(&self, key: &str, value: i64) -> Result<()> {
        lock(&self.db)
            .execute("INSERT OR REPLACE INTO state(key, value) VALUES(?1, ?2)", params![key, value.to_string()])?;
        Ok(())
    }

    /// The same for an answer of the server, kept as it came.
    pub fn answer(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(lock(&self.db)
            .query_row("SELECT value FROM state WHERE key = ?1", [key], |r| {
                r.get_ref(0).map(|v| v.as_bytes().map(<[u8]>::to_vec))
            })
            .optional()?
            .transpose()?)
    }

    pub fn set_answer(&self, key: &str, value: &[u8]) -> Result<()> {
        lock(&self.db).execute("INSERT OR REPLACE INTO state(key, value) VALUES(?1, ?2)", params![key, value])?;
        Ok(())
    }

    /// Drops either of them.
    pub fn forget(&self, key: &str) -> Result<()> {
        lock(&self.db).execute("DELETE FROM state WHERE key = ?1", [key])?;
        Ok(())
    }

    // Session

    pub fn home_dc(&self) -> i32 {
        *lock(&self.home_dc)
    }

    pub fn set_home_dc(&self, dc: i32) -> Result<()> {
        *lock(&self.home_dc) = dc;
        self.set_number("home_dc", dc.into())
    }

    pub fn dc(&self, id: i32) -> Option<DcOption> {
        lock(&self.dcs).get(&id).cloned()
    }

    pub fn set_dc(&self, dc: &DcOption) -> Result<()> {
        if lock(&self.dcs).insert(dc.id, dc.clone()).as_ref() == Some(dc) {
            return Ok(());
        }
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO dcs(id, ipv4, ipv6, auth_key) VALUES(?1, ?2, ?3, ?4)",
            params![dc.id, dc.ipv4.to_string(), dc.ipv6.to_string(), dc.auth_key.as_ref().map(|k| k.as_slice())],
        )?;
        Ok(())
    }

    pub fn updates_state(&self) -> Result<UpdatesState> {
        let get = |key| Ok::<_, anyhow::Error>(self.number(key)?.unwrap_or(0) as i32);
        Ok(UpdatesState {
            pts: get("pts")?,
            qts: get("qts")?,
            date: get("date")?,
            seq: get("seq")?,
            // What channels missed is found by comparing the chat list, which
            // costs one request instead of one for every channel.
            channels: Vec::new(),
        })
    }

    pub fn set_updates_state(&self, state: &UpdatesState) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for (key, value) in [("pts", state.pts), ("qts", state.qts), ("date", state.date), ("seq", state.seq)] {
            tx.execute("INSERT OR REPLACE INTO state(key, value) VALUES(?1, ?2)", params![key, value.to_string()])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether a user is signed in, as far as known here.
    pub fn signed_in(&self) -> Result<bool> {
        Ok(self.me()?.is_some() && self.dc(self.home_dc()).is_some_and(|dc| dc.auth_key.is_some()))
    }

    /// Drops the keys of a session the server no longer accepts, and with them
    /// what was asked once for all of it.
    pub fn forget_session(&self) -> Result<()> {
        for dc in lock(&self.dcs).values_mut() {
            dc.auth_key = None;
        }
        lock(&self.db).execute_batch(
            "DELETE FROM dcs; UPDATE peers SET me = 0;
             DELETE FROM state WHERE key IN ('pts', 'qts', 'date', 'seq', 'walked', 'sync_offset_0',
                 'sync_offset_1', 'drafts', 'folders_suggested_at', 'left_on_screen', 'contacts_hash',
                 'contacts_seen');",
        )?;
        Ok(())
    }

    // Peers

    pub fn peer(&self, id: i64) -> Result<Option<Peer>> {
        Ok(lock(&self.db)
            .prepare_cached(&format!("SELECT {PEER} FROM peers WHERE id = ?1"))?
            .query_row([id], read_peer)
            .optional()?)
    }

    pub fn me(&self) -> Result<Option<Peer>> {
        Ok(lock(&self.db).query_row(&format!("SELECT {PEER} FROM peers WHERE me"), [], read_peer).optional()?)
    }

    /// Merges what an answer said about a peer. Returns what was known before
    /// and what is now, or `None` when nothing changed.
    pub fn learn(&self, new: &Peer) -> Result<Option<(Option<Peer>, Peer)>> {
        let old = self.peer(new.id)?;
        let mut next = Peer { partial: false, ..new.clone() };
        if let Some(old) = &old {
            next.hash = new.hash.or(old.hash);
            next.me |= old.me;
            // Left out more often than not.
            next.members = new.members.or(old.members);
            next.status = new.status.or(old.status);
            if new.partial {
                next = Peer { hash: next.hash, ..old.clone() };
                if old.name.is_empty() {
                    next.name = new.name.clone();
                }
            }
            if next == *old {
                return Ok(None);
            }
        }
        let p = &next;
        let status = p.status.map(Status::code).unzip();
        let names = if p.names.is_empty() { None } else { Some(serde_json::to_string(&p.names)?) };
        lock(&self.db)
            .prepare_cached(&format!(
                "INSERT OR REPLACE INTO peers({PEER}) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                     ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)"
            ))?
            .execute(params![
                p.id,
                p.kind.code(),
                p.hash,
                p.name,
                p.username,
                p.phone,
                p.photo,
                p.bot,
                p.me,
                p.gone,
                p.flags,
                p.admin,
                p.banned,
                p.banned_until,
                p.default_banned,
                p.members,
                status.0,
                status.1,
                p.emoji_status,
                p.emoji_until,
                p.first,
                p.last,
                names,
                p.created
            ])?;
        Ok(Some((old, next)))
    }

    /// The people in my address book.
    pub fn contacts(&self) -> Result<Vec<Peer>> {
        Ok(lock(&self.db)
            .prepare(&format!("SELECT {PEER} FROM peers WHERE kind = ?1 AND flags & ?2 AND NOT flags & ?3"))?
            .query_map(params![Kind::User.code(), flag::CONTACT, flag::DELETED], read_peer)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Notes that these people and nobody else are in my address book. Returns
    /// who was and is no more.
    pub fn set_contacts(&self, people: &[i64]) -> Result<Vec<i64>> {
        let before = self.contacts()?.into_iter().map(|p| p.id);
        let gone: Vec<i64> = before.filter(|id| !people.contains(id)).collect();
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for id in &gone {
            let mine = flag::CONTACT | flag::MUTUAL;
            tx.execute("UPDATE peers SET flags = flags & ~?2 WHERE id = ?1", params![id, mine])?;
        }
        tx.commit()?;
        Ok(gone)
    }

    /// Whoever has this phone number, written with its `+`.
    pub fn with_phone(&self, phone: &str) -> Result<Option<i64>> {
        Ok(lock(&self.db)
            .query_row("SELECT id FROM peers WHERE phone = ?1 AND NOT flags & ?2", params![phone, flag::DELETED], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Everybody who had this public name when last heard of.
    pub fn with_username(&self, name: &str) -> Result<Vec<i64>> {
        Ok(lock(&self.db)
            .prepare("SELECT id FROM peers WHERE username = ?1 COLLATE NOCASE")?
            .query_map([name], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The one who has this public name, when nobody else is known to have had
    /// it.
    pub fn username(&self, name: &str) -> Result<Option<i64>> {
        Ok(match self.with_username(name)?.as_slice() {
            [one] => Some(*one),
            _ => None,
        })
    }

    /// Whoever had this public name when it was asked last, unless that was
    /// before `since`.
    pub fn resolved(&self, name: &str, since: Timestamp) -> Result<Option<i64>> {
        Ok(lock(&self.db)
            .query_row(
                "SELECT peer FROM resolved WHERE name = ?1 AND at >= ?2",
                params![name.to_lowercase(), since],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Notes whose name it is. What was noted before `since` is not needed any
    /// more.
    pub fn set_resolved(&self, name: &str, peer: i64, now: Timestamp, since: Timestamp) -> Result<()> {
        let db = lock(&self.db);
        db.execute("DELETE FROM resolved WHERE at < ?1", [since])?;
        db.execute(
            "INSERT OR REPLACE INTO resolved(name, peer, at) VALUES(?1, ?2, ?3)",
            params![name.to_lowercase(), peer, now],
        )?;
        Ok(())
    }

    /// Notes when somebody was last there, and tells whether that is news.
    pub fn set_status(&self, id: i64, status: Status) -> Result<bool> {
        let (kind, number) = status.code();
        Ok(lock(&self.db)
            .prepare_cached(
                "UPDATE peers SET status_kind = ?2, status_ts = ?3
                 WHERE id = ?1 AND (status_kind IS NOT ?2 OR status_ts IS NOT ?3)",
            )?
            .execute(params![id, kind, number])?
            > 0)
    }

    // What was asked about a peer

    pub fn full(&self, peer: i64) -> Result<Option<KeptFull>> {
        Ok(lock(&self.db)
            .prepare_cached("SELECT fetched, stale, body FROM full WHERE peer = ?1")?
            .query_row([peer], |r| Ok(KeptFull { fetched: r.get(0)?, stale: r.get(1)?, body: r.get(2)? }))
            .optional()?)
    }

    pub fn set_full(&self, peer: i64, body: &[u8], fetched: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO full(peer, fetched, stale, body) VALUES(?1, ?2, 0, ?3)",
            params![peer, fetched, body],
        )?;
        Ok(())
    }

    pub fn mark_stale(&self, peer: i64) -> Result<()> {
        lock(&self.db).execute("UPDATE full SET stale = 1 WHERE peer = ?1", [peer])?;
        Ok(())
    }

    // Chats

    /// Every chat something is known about.
    pub fn chats(&self) -> Result<Vec<i64>> {
        self.ids("SELECT id FROM chats")
    }

    // A group that became a supergroup

    /// Notes which group a supergroup was before. What is known of it already
    /// stays when less is said later. Returns whether anything is new.
    pub fn note_origin(&self, chat: i64, origin: Origin) -> Result<bool> {
        Ok(lock(&self.db).execute(
            "INSERT INTO chats(id, old_peer, old_max) VALUES(?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET old_peer = ?2, old_max = coalesce(?3, old_max)
             WHERE old_peer IS NOT ?2 OR old_max IS NOT coalesce(?3, old_max)",
            params![chat, origin.peer, origin.last],
        )? > 0)
    }

    pub fn origin(&self, chat: i64) -> Result<Option<Origin>> {
        Ok(lock(&self.db)
            .prepare_cached("SELECT old_peer, old_max FROM chats WHERE id = ?1 AND old_peer IS NOT NULL")?
            .query_row([chat], |r| Ok(Origin { peer: r.get(0)?, last: r.get(1)? }))
            .optional()?)
    }

    /// The supergroup that a group became.
    pub fn successor(&self, group: i64) -> Result<Option<i64>> {
        Ok(lock(&self.db)
            .prepare_cached("SELECT id FROM chats WHERE old_peer = ?1")?
            .query_row([group], |r| r.get(0))
            .optional()?)
    }

    pub fn successors(&self) -> Result<Vec<i64>> {
        self.ids("SELECT id FROM chats WHERE old_peer IS NOT NULL")
    }

    /// Whether a chat has messages of its own here.
    pub fn has_any(&self, chat: i64) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT EXISTS(SELECT 1 FROM msgs WHERE chat = ?1 AND old = 0)", [chat], |r| r.get(0))?)
    }

    /// Files the messages of a group under the supergroup it became, all of
    /// them or none, with the names they have from then on, and notes how far
    /// they were read and counted.
    pub fn take_over(&self, group: i64, chat: i64) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE chats SET old_max = coalesce(old_max, (SELECT max(id) FROM msgs WHERE chat = ?1 AND old = 0))
             WHERE id = ?2",
            params![group, chat],
        )?;
        tx.execute(
            "UPDATE chats SET old_read = max(chats.old_read, g.read_in), old_counted = max(chats.old_counted, g.counted)
             FROM (SELECT read_in, counted FROM chats WHERE id = ?1) AS g WHERE chats.id = ?2",
            params![group, chat],
        )?;
        tx.execute("UPDATE OR REPLACE msgs SET chat = ?2, old = 1 WHERE chat = ?1 AND old = 0", params![group, chat])?;
        tx.execute("UPDATE OR REPLACE pages SET chat = ?2, old = 1 WHERE chat = ?1 AND old = 0", params![group, chat])?;
        // What waits for its hour keeps the name it has.
        tx.execute(
            "UPDATE tokens SET chat = ?2, sent_id = CASE WHEN sent_id GLOB '[0-9]*' THEN 'g' || sent_id ELSE sent_id END
             WHERE chat = ?1",
            params![group.to_string(), chat.to_string()],
        )?;
        tx.execute("DELETE FROM full WHERE peer = ?1", [group])?;
        tx.execute("DELETE FROM chats WHERE id = ?1", [group])?;
        tx.commit()?;
        Ok(())
    }

    pub fn chat(&self, id: i64) -> Result<ChatState> {
        Ok(lock(&self.db)
            .prepare_cached(
                "SELECT read_in, read_out, counted, gap_from, avatar, filled, old_read, old_counted
                 FROM chats WHERE id = ?1",
            )?
            .query_row([id], |r| {
                Ok(ChatState {
                    read_in: r.get(0)?,
                    read_out: r.get(1)?,
                    counted: r.get(2)?,
                    gap_from: r.get(3)?,
                    avatar: r.get(4)?,
                    filled: r.get(5)?,
                    old_read: r.get(6)?,
                    old_counted: r.get(7)?,
                })
            })
            .optional()?
            .unwrap_or_default())
    }

    /// Sets one column of a chat, creating its row when missing.
    fn set_chat(&self, id: i64, column: &str, value: impl rusqlite::ToSql) -> Result<()> {
        lock(&self.db).execute(
            &format!("INSERT INTO chats(id, {column}) VALUES(?1, ?2) ON CONFLICT(id) DO UPDATE SET {column} = ?2"),
            params![id, value],
        )?;
        Ok(())
    }

    pub fn set_counted(&self, id: i64, counted: i32) -> Result<()> {
        self.set_chat(id, "counted", counted)
    }

    /// Same, for a message of the group it was before.
    pub fn set_old_counted(&self, id: i64, counted: i32) -> Result<()> {
        self.set_chat(id, "old_counted", counted)
    }

    pub fn set_avatar(&self, id: i64, photo: Option<i64>) -> Result<()> {
        self.set_chat(id, "avatar", photo)
    }

    pub fn set_filled(&self, id: i64) -> Result<()> {
        self.set_chat(id, "filled", true)
    }

    // What the chat list says

    pub fn listed(&self, id: i64) -> Result<Listed> {
        Ok(lock(&self.db)
            .prepare_cached(
                "SELECT mentions, reactions, marked, pin_order, folder, ttl, notify, draft FROM chats WHERE id = ?1",
            )?
            .query_row([id], |r| {
                Ok(Listed {
                    mentions: r.get(0)?,
                    reactions: r.get(1)?,
                    marked: r.get(2)?,
                    pin_order: r.get(3)?,
                    folder: r.get(4)?,
                    ttl: r.get(5)?,
                    notify: r.get(6)?,
                    draft: r.get(7)?,
                })
            })
            .optional()?
            .unwrap_or_default())
    }

    /// Takes over a line of the chat list. What was seen here and not told yet
    /// is newer, and a chat pinned meanwhile goes behind the others until their
    /// order is known.
    pub fn list_chat(&self, id: i64, line: &Line) -> Result<()> {
        lock(&self.db)
            .prepare_cached(
                "INSERT INTO chats(id, top, top_date, folder, marked, mentions, reactions, ttl, notify, pin_order)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, CASE WHEN ?10 THEN
                     (SELECT coalesce(max(pin_order) + 1, 0) FROM chats WHERE folder = ?4) END)
                 ON CONFLICT(id) DO UPDATE SET top = ?2, top_date = coalesce(?3, top_date), folder = ?4,
                     marked = CASE WHEN unsent_seen & 4 THEN marked ELSE ?5 END,
                     mentions = CASE WHEN unsent_seen & 1 THEN mentions ELSE ?6 END,
                     reactions = CASE WHEN unsent_seen & 2 THEN reactions ELSE ?7 END, ttl = ?8, notify = ?9,
                     pin_order = CASE WHEN ?10 THEN coalesce(CASE WHEN chats.folder = ?4 THEN chats.pin_order END,
                         (SELECT coalesce(max(o.pin_order) + 1, 0) FROM chats AS o WHERE o.folder = ?4)) END",
            )?
            .execute(params![
                id,
                line.top,
                line.top_date,
                line.folder,
                line.marked,
                line.mentions,
                line.reactions,
                line.ttl,
                line.notify,
                line.pinned
            ])?;
        Ok(())
    }

    /// Whether the user marked the chat as unread by hand, from now on and as
    /// the server has it too.
    pub fn set_marked(&self, id: i64, marked: bool) -> Result<()> {
        self.set_chat(id, "marked", marked)?;
        self.seen_sent(id, seen::MARK)
    }

    pub fn set_ttl(&self, id: i64, seconds: u32) -> Result<()> {
        self.set_chat(id, "ttl", seconds)
    }

    pub fn set_notify(&self, id: i64, settings: &[u8]) -> Result<()> {
        self.set_chat(id, "notify", settings)
    }

    /// The notification settings of every chat that has any.
    pub fn all_notify(&self) -> Result<Vec<(i64, Vec<u8>)>> {
        Ok(lock(&self.db)
            .prepare("SELECT id, notify FROM chats WHERE notify IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Counts messages that mention me and reactions I have not seen, up or
    /// down; never below none.
    pub fn count_waiting(&self, id: i64, mentions: i32, reactions: i32) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(id, mentions, reactions) VALUES(?1, max(?2, 0), max(?3, 0))
             ON CONFLICT(id) DO UPDATE SET mentions = max(mentions + ?2, 0), reactions = max(reactions + ?3, 0)",
            params![id, mentions, reactions],
        )?;
        Ok(())
    }

    /// The pinned chats of a folder, the one on top first.
    pub fn pins(&self, folder: i32) -> Result<Vec<i64>> {
        Ok(lock(&self.db)
            .prepare("SELECT id FROM chats WHERE pin_order IS NOT NULL AND folder = ?1 ORDER BY pin_order")?
            .query_map([folder], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Same, from now on: these and no others.
    pub fn set_pins(&self, folder: i32, chats: &[i64]) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        tx.execute("UPDATE chats SET pin_order = NULL WHERE folder = ?1", [folder])?;
        for (place, chat) in chats.iter().enumerate() {
            tx.execute(
                "INSERT INTO chats(id, folder, pin_order) VALUES(?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET folder = ?2, pin_order = ?3",
                params![chat, folder, place as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Moves a chat to another folder, where nothing keeps it on top.
    pub fn set_folder(&self, id: i64, folder: i32) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(id, folder) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET folder = ?2, pin_order = NULL WHERE folder != ?2",
            params![id, folder],
        )?;
        Ok(())
    }

    /// When the draft of a chat was saved from here last.
    pub fn draft_saved(&self, id: i64) -> Result<Option<Timestamp>> {
        let saved: Option<Option<Timestamp>> = lock(&self.db)
            .query_row("SELECT draft_saved FROM chats WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        Ok(saved.flatten())
    }

    /// Notes the draft of a chat and its date; `saved` when it was saved from
    /// here.
    pub fn set_draft(&self, id: i64, text: Option<&str>, at: Timestamp, saved: bool) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(id, draft, draft_ts, draft_saved) VALUES(?1, ?2, ?3, CASE WHEN ?4 THEN ?3 END)
             ON CONFLICT(id) DO UPDATE SET draft = ?2, draft_ts = ?3,
                 draft_saved = CASE WHEN ?4 THEN ?3 ELSE draft_saved END",
            params![id, text, at, saved],
        )?;
        Ok(())
    }

    /// Everything that was said in a chat up to this message is gone; the chat
    /// stays. Returns how many of the later ones are not read.
    pub fn clear_chat(&self, id: i64, last: i32) -> Result<u32> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        tx.execute("DELETE FROM msgs WHERE chat = ?1 AND (old OR id <= ?2)", [id, last.into()])?;
        tx.execute("DELETE FROM pages WHERE chat = ?1 AND (old OR msg <= ?2)", [id, last.into()])?;
        // What is missing after the last one is still missing.
        tx.execute(
            "UPDATE chats SET gap_from = CASE WHEN gap_from >= ?2 THEN gap_from END, mentions = 0, reactions = 0,
                 marked = 0, unsent_seen = 0 WHERE id = ?1",
            [id, last.into()],
        )?;
        let unread = tx.query_row(
            "SELECT count(*) FROM msgs WHERE chat = ?1 AND NOT out
                 AND id > coalesce((SELECT read_in FROM chats WHERE id = ?1), 0)",
            [id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(unread)
    }

    /// The messages of a chat up to this one, without those of the group it was
    /// before.
    pub fn until(&self, chat: i64, last: i32) -> Result<Vec<MessageRef>> {
        Ok(lock(&self.db)
            .prepare("SELECT id FROM msgs WHERE chat = ?1 AND old = 0 AND id <= ?2")?
            .query_map(params![chat, last], |r| r.get(0).map(MessageRef::Plain))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // The folders of the account

    /// Encoded, in their order.
    pub fn folders(&self) -> Result<Vec<Vec<u8>>> {
        Ok(lock(&self.db)
            .prepare("SELECT body FROM folders ORDER BY position")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Same, from now on: these and no others.
    pub fn set_folders(&self, folders: &[(i32, Vec<u8>)]) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        tx.execute("DELETE FROM folders", [])?;
        for (position, (id, body)) in folders.iter().enumerate() {
            tx.execute(
                "INSERT OR REPLACE INTO folders(id, position, body) VALUES(?1, ?2, ?3)",
                params![id, position as i64, body],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remembers where a gap starts; an older one still open wins.
    pub fn open_gap(&self, id: i64, from: i32) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(id, gap_from) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET gap_from = coalesce(gap_from, ?2)",
            params![id, from],
        )?;
        Ok(())
    }

    pub fn close_gap(&self, id: i64) -> Result<()> {
        self.set_chat(id, "gap_from", None::<i32>)
    }

    pub fn gaps(&self) -> Result<Vec<i64>> {
        self.ids("SELECT id FROM chats WHERE gap_from IS NOT NULL")
    }

    fn ids(&self, sql: &str) -> Result<Vec<i64>> {
        Ok(lock(&self.db).prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Moves the point up to which the chat was read here; never backwards.
    /// Whatever is here of the group it was before is read with it.
    pub fn read_in(&self, id: i64, until: i32) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(id, read_in) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET read_in = max(read_in, ?2), old_read = max(old_read, old_counted)",
            params![id, until],
        )?;
        Ok(())
    }

    /// Same, for the messages of the group it was before only. Returns how many
    /// of those in the unread count became read with it.
    pub fn read_old(&self, id: i64, until: i32) -> Result<u32> {
        let (read, counted) = self.chat(id)?.marks(true);
        self.set_chat(id, "old_read", until.max(read))?;
        Ok(lock(&self.db).query_row(
            "SELECT count(*) FROM msgs WHERE chat = ?1 AND old = 1 AND NOT out AND id > ?2 AND id <= ?3",
            params![id, read, until.min(counted)],
            |r| r.get(0),
        )?)
    }

    /// Same for what the others read. Returns the own messages that became
    /// read with it.
    pub fn read_out(&self, id: i64, until: i32) -> Result<Vec<i32>> {
        let before = self.chat(id)?.read_out;
        if until <= before {
            return Ok(Vec::new());
        }
        self.set_chat(id, "read_out", until)?;
        Ok(lock(&self.db)
            .prepare("SELECT id FROM msgs WHERE chat = ?1 AND old = 0 AND out AND id > ?2 AND id <= ?3")?
            .query_map(params![id, before, until], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Marks everything known in the chat as read, to be told to the server.
    /// With it go the mark set by hand and what waited to be seen.
    pub fn owe_read(&self, id: i64) -> Result<()> {
        let newest = self.newest(id)?.unwrap_or(0).max(self.chat(id)?.counted);
        self.read_in(id, newest)?;
        if newest > 0 {
            self.set_chat(id, "unsent_read", newest)?;
        }
        lock(&self.db).execute(
            "UPDATE chats SET mentions = 0, reactions = 0, marked = 0, unsent_seen = unsent_seen
                 | CASE WHEN mentions > 0 THEN 1 ELSE 0 END | CASE WHEN reactions > 0 THEN 2 ELSE 0 END
                 | CASE WHEN marked THEN 4 ELSE 0 END
             WHERE id = ?1 AND (mentions > 0 OR reactions > 0 OR marked)",
            [id],
        )?;
        Ok(())
    }

    /// The chats where something was seen that the server has to hear of, and
    /// what: bits of `seen`.
    pub fn owed_seen(&self) -> Result<Vec<(i64, u32)>> {
        Ok(lock(&self.db)
            .prepare("SELECT id, unsent_seen FROM chats WHERE unsent_seen != 0")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// It has heard of this.
    pub fn seen_sent(&self, id: i64, what: u32) -> Result<()> {
        lock(&self.db).execute("UPDATE chats SET unsent_seen = unsent_seen & ~?2 WHERE id = ?1", params![id, what])?;
        Ok(())
    }

    pub fn owed_reads(&self) -> Result<Vec<(i64, i32)>> {
        Ok(lock(&self.db)
            .prepare("SELECT id, unsent_read FROM chats WHERE unsent_read IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn read_sent(&self, id: i64, until: i32) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE chats SET unsent_read = NULL WHERE id = ?1 AND unsent_read <= ?2", params![id, until])?;
        Ok(())
    }

    pub fn delete_chat(&self, id: i64) -> Result<()> {
        let db = lock(&self.db);
        db.execute("DELETE FROM msgs WHERE chat = ?1", [id])?;
        db.execute("DELETE FROM pages WHERE chat = ?1", [id])?;
        db.execute("DELETE FROM chats WHERE id = ?1", [id])?;
        db.execute("DELETE FROM full WHERE peer = ?1", [id])?;
        // With those of its parts.
        db.execute("DELETE FROM tokens WHERE chat = ?1 OR chat LIKE ?1 || '/%'", [id.to_string()])?;
        Ok(())
    }

    // Numbers of messages on their way

    /// The number to send this part of a message under: always the same one,
    /// however often it is tried and even if this store got lost in between.
    pub fn token(
        &self,
        local_id: &str,
        part: u32,
        chat: &str,
        at: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<Token> {
        let digest = Sha256::digest(format!("confluence-send\0{}\0{local_id}\0{part}", self.account));
        let random_id = match i64::from_le_bytes(digest[..8].try_into()?) {
            // Stands for "none".
            0 => 1,
            id => id,
        };
        let db = lock(&self.db);
        // As long as nothing left, the next try is the first one. The hour may
        // change until it is there.
        db.execute(
            "INSERT INTO tokens(local_id, part, random_id, chat, first_try, at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(local_id, part) DO UPDATE SET chat = ?4, at = ?6,
                 first_try = CASE WHEN \"left\" THEN first_try ELSE ?5 END
             WHERE sent_id IS NULL",
            params![local_id, part, random_id, chat, now, at],
        )?;
        let known = format!("SELECT {TOKEN} FROM tokens WHERE local_id = ?1 AND part = ?2");
        Ok(db.query_row(&known, params![local_id, part], read_token)?)
    }

    fn one_token(&self, which: &str, value: impl rusqlite::ToSql) -> Result<Option<Token>> {
        Ok(lock(&self.db)
            .prepare_cached(&format!("SELECT {TOKEN} FROM tokens WHERE {which} ORDER BY part"))?
            .query_row([value], read_token)
            .optional()?)
    }

    /// What is known of a message that was to be sent before.
    pub fn known_token(&self, local_id: &str) -> Result<Option<Token>> {
        self.one_token("local_id = ?1", local_id)
    }

    pub fn token_by_random(&self, random_id: i64) -> Result<Option<Token>> {
        self.one_token("random_id = ?1", random_id)
    }

    /// The one that became this message of the chat or of a part of it, by the
    /// name it has for the daemon.
    pub fn token_of(&self, chat: i64, sent_id: &str) -> Result<Option<Token>> {
        Ok(lock(&self.db)
            .prepare_cached(&format!(
                "SELECT {TOKEN} FROM tokens WHERE sent_id = ?2 AND (chat = ?1 OR chat LIKE ?1 || '/%')"
            ))?
            .query_row(params![chat.to_string(), sent_id], read_token)
            .optional()?)
    }

    /// Notes that all of it is about to leave.
    pub fn mark_left(&self, local_id: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE tokens SET \"left\" = 1 WHERE local_id = ?1", [local_id])?;
        Ok(())
    }

    /// Records which message it became.
    pub fn settle(&self, local_id: &str, part: u32, sent_id: &str) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE tokens SET sent_id = ?3, \"left\" = 1 WHERE local_id = ?1 AND part = ?2",
            params![local_id, part, sent_id],
        )?;
        Ok(())
    }

    pub fn drop_tokens_older_than(&self, ts: Timestamp) -> Result<()> {
        lock(&self.db).execute("DELETE FROM tokens WHERE max(first_try, coalesce(at, 0)) < ?1", [ts])?;
        Ok(())
    }

    /// Forgets the numbers nobody will ask for any more.
    pub fn drop_old_tokens(&self, now: Timestamp) -> Result<()> {
        self.drop_tokens_older_than(now - TOKEN_LIFETIME)
    }

    /// The newest own messages of a chat, oldest first.
    pub fn newest_out(&self, chat: i64, count: u32) -> Result<Vec<i32>> {
        let mut ids: Vec<i32> = lock(&self.db)
            .prepare("SELECT id FROM msgs WHERE chat = ?1 AND old = 0 AND out ORDER BY id DESC LIMIT ?2")?
            .query_map(params![chat, count], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.reverse();
        Ok(ids)
    }

    // Messages

    /// Records messages, bringing the media of known ones up to date, and
    /// returns whether each one is new. One that only a search had brought is
    /// new once it comes with the others.
    pub fn add(&self, entries: &[Entry]) -> Result<Vec<bool>> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let mut fresh = Vec::with_capacity(entries.len());
        for e in entries {
            let mut new = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO msgs(chat, id, out, media, old, apart, body, markup, album, flags, chosen,
                         edited, forwards)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                )?
                .execute(params![
                    e.chat, e.id, e.out, e.media, e.old, e.apart, e.body, e.markup, e.album, e.flags, e.chosen,
                    e.edited, e.forwards
                ])?
                > 0;
            if !new {
                tx.prepare_cached(
                    "UPDATE msgs SET media = ?3, body = ?5, markup = ?6, album = ?7, flags = ?8,
                         chosen = coalesce(?9, chosen), edited = ?10, forwards = ?11
                     WHERE chat = ?1 AND old = ?4 AND id = ?2",
                )?
                .execute(params![
                    e.chat, e.id, e.media, e.old, e.body, e.markup, e.album, e.flags, e.chosen, e.edited, e.forwards
                ])?;
                new = !e.apart
                    && tx
                        .prepare_cached("UPDATE msgs SET apart = 0 WHERE chat = ?1 AND old = ?3 AND id = ?2 AND apart")?
                        .execute(params![e.chat, e.id, e.old])?
                        > 0;
            }
            fresh.push(new);
        }
        tx.commit()?;
        Ok(fresh)
    }

    pub fn has(&self, chat: i64, id: impl Into<MessageRef>) -> Result<bool> {
        let (old, id) = id.into().filed()?;
        Ok(lock(&self.db)
            .query_row(
                "SELECT 1 FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3",
                params![chat, old, id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn media(&self, chat: i64, id: impl Into<MessageRef>) -> Result<Option<Vec<u8>>> {
        self.blob("media", chat, id.into())
    }

    /// What a message carries besides its file.
    pub fn body(&self, chat: i64, id: impl Into<MessageRef>) -> Result<Option<Vec<u8>>> {
        self.blob("body", chat, id.into())
    }

    fn blob(&self, column: &str, chat: i64, id: MessageRef) -> Result<Option<Vec<u8>>> {
        let (old, id) = id.filed()?;
        Ok(lock(&self.db)
            .prepare_cached(&format!("SELECT {column} FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3"))?
            .query_row(params![chat, old, id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn set_body(&self, chat: i64, id: impl Into<MessageRef>, body: Option<&[u8]>) -> Result<()> {
        let (old, id) = id.into().filed()?;
        lock(&self.db).execute(
            "UPDATE msgs SET body = ?4 WHERE chat = ?1 AND old = ?2 AND id = ?3",
            params![chat, old, id, body],
        )?;
        Ok(())
    }

    /// What `bit` says about a message; nothing about one that is not here.
    pub fn flags(&self, chat: i64, id: impl Into<MessageRef>) -> Result<u32> {
        let (old, id) = id.into().filed()?;
        Ok(lock(&self.db)
            .prepare_cached("SELECT flags FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3")?
            .query_row(params![chat, old, id], |r| r.get(0))
            .optional()?
            .unwrap_or_default())
    }

    /// Somebody listened to a message, or looked at it.
    pub fn set_opened(&self, chat: i64, id: impl Into<MessageRef>) -> Result<()> {
        self.set_flag(chat, id, bit::UNOPENED, false)
    }

    /// Sets or takes back one of `bit`.
    pub fn set_flag(&self, chat: i64, id: impl Into<MessageRef>, bit: u32, on: bool) -> Result<()> {
        let (old, id) = id.into().filed()?;
        lock(&self.db).execute(
            "UPDATE msgs SET flags = (flags & ~?4) | ?5 WHERE chat = ?1 AND old = ?2 AND id = ?3",
            params![chat, old, id, bit, if on { bit } else { 0 }],
        )?;
        Ok(())
    }

    /// When a message was edited and how often it was passed on.
    pub fn facts(&self, chat: i64, id: impl Into<MessageRef>) -> Result<(Option<i32>, Option<i32>)> {
        let (old, id) = id.into().filed()?;
        Ok(lock(&self.db)
            .prepare_cached("SELECT edited, forwards FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3")?
            .query_row(params![chat, old, id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .unwrap_or_default())
    }

    pub fn set_forwards(&self, chat: i64, id: i32, forwards: i32) -> Result<()> {
        let set = "UPDATE msgs SET forwards = ?3 WHERE chat = ?1 AND old = 0 AND id = ?2";
        lock(&self.db).execute(set, params![chat, id, forwards])?;
        Ok(())
    }

    /// The messages of a chat with one of `bit`, the newest first.
    pub fn flagged(&self, chat: i64, bit: u32) -> Result<Vec<MessageRef>> {
        self.names(
            "SELECT old, id FROM msgs WHERE chat = ?1 AND flags & ?2 ORDER BY old, id DESC",
            params![chat, bit],
        )
    }

    /// The newest messages of a chat, the newest first.
    pub fn latest(&self, chat: i64, count: u32) -> Result<Vec<MessageRef>> {
        self.names(
            "SELECT old, id FROM msgs WHERE chat = ?1 AND NOT apart ORDER BY old, id DESC LIMIT ?2",
            params![chat, count],
        )
    }

    fn names(&self, sql: &str, which: impl rusqlite::Params) -> Result<Vec<MessageRef>> {
        let name = |r: &rusqlite::Row| {
            let (old, id) = (r.get(0)?, r.get(1)?);
            Ok(if old { MessageRef::Old(id) } else { MessageRef::Plain(id) })
        };
        Ok(lock(&self.db).prepare_cached(sql)?.query_map(which, name)?.collect::<rusqlite::Result<_>>()?)
    }

    /// See `Entry::chosen`.
    pub fn chosen(&self, chat: i64, id: impl Into<MessageRef>) -> Result<Option<String>> {
        let (old, id) = id.into().filed()?;
        Ok(lock(&self.db)
            .prepare_cached("SELECT chosen FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3")?
            .query_row(params![chat, old, id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn set_chosen(&self, chat: i64, id: impl Into<MessageRef>, chosen: &str) -> Result<()> {
        let (old, id) = id.into().filed()?;
        lock(&self.db).execute(
            "UPDATE msgs SET chosen = ?4 WHERE chat = ?1 AND old = ?2 AND id = ?3",
            params![chat, old, id, chosen],
        )?;
        Ok(())
    }

    // Web pages the server has not read yet

    /// Notes that a message waits for this page.
    pub fn await_page(&self, page: i64, chat: i64, id: MessageRef, now: Timestamp) -> Result<()> {
        let (old, id) = id.filed()?;
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO pages(id, chat, old, msg, at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![page, chat, old, id, now],
        )?;
        Ok(())
    }

    /// The messages that wait for this page.
    pub fn awaiting_page(&self, page: i64) -> Result<Vec<(i64, MessageRef)>> {
        Ok(lock(&self.db)
            .prepare("SELECT chat, old, msg FROM pages WHERE id = ?1")?
            .query_map([page], |r| {
                let id = r.get(2)?;
                Ok((r.get(0)?, if r.get(1)? { MessageRef::Old(id) } else { MessageRef::Plain(id) }))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn page_came(&self, page: i64) -> Result<()> {
        lock(&self.db).execute("DELETE FROM pages WHERE id = ?1", [page])?;
        Ok(())
    }

    /// Forgets the pages that never came.
    pub fn drop_old_pages(&self, now: Timestamp) -> Result<()> {
        lock(&self.db).execute("DELETE FROM pages WHERE at < ?1", [now - PAGE_LIFETIME])?;
        Ok(())
    }

    /// The oldest message that is here with all that came after it. What a
    /// search brought does not count.
    pub fn oldest(&self, chat: i64) -> Result<Option<i32>> {
        self.end_of(chat, "SELECT min(id) FROM msgs WHERE chat = ?1 AND old = 0 AND NOT apart")
    }

    /// Same, of those from the group the chat was before.
    pub fn oldest_before(&self, chat: i64) -> Result<Option<i32>> {
        self.end_of(chat, "SELECT min(id) FROM msgs WHERE chat = ?1 AND old = 1 AND NOT apart")
    }

    pub fn newest(&self, chat: i64) -> Result<Option<i32>> {
        self.end_of(chat, "SELECT max(id) FROM msgs WHERE chat = ?1 AND old = 0 AND NOT apart")
    }

    fn end_of(&self, chat: i64, sql: &str) -> Result<Option<i32>> {
        Ok(lock(&self.db).query_row(sql, [chat], |r| r.get(0))?)
    }

    /// The chat of a message known by its number only, and its name there.
    /// Users and basic groups share one numbering, also after a group became a
    /// supergroup; channels have their own.
    pub fn chat_of(&self, id: i32) -> Result<Option<(i64, MessageRef)>> {
        Ok(lock(&self.db)
            .query_row("SELECT chat, old FROM msgs WHERE id = ?1 AND (old OR chat > -1000000000000)", [id], |r| {
                Ok((r.get(0)?, if r.get(1)? { MessageRef::Old(id) } else { MessageRef::Plain(id) }))
            })
            .optional()?)
    }

    pub fn delete_message(&self, chat: i64, id: impl Into<MessageRef>) -> Result<()> {
        let (old, id) = id.into().filed()?;
        lock(&self.db).execute("DELETE FROM msgs WHERE chat = ?1 AND old = ?2 AND id = ?3", params![chat, old, id])?;
        Ok(())
    }

    // Stickers

    /// Adds what a record says to what is known: stars are only set, the last
    /// use only moves forward, keywords add up and the newest reference wins.
    /// Returns whether the sticker got a star, a later use, a pack or a
    /// keyword.
    pub fn note_sticker(&self, r: &Record) -> Result<bool> {
        let known = self.sticker(r.doc)?.unwrap_or_default();
        let (set_id, set_hash) = r.set.unzip();
        let mut keywords = known.keywords.clone();
        for word in r.keywords.iter().filter(|w| !w.is_empty() && !w.contains('\n')) {
            if !keywords.contains(word) {
                keywords.push(word.clone());
            }
        }
        lock(&self.db).prepare_cached(&format!(
            "INSERT INTO stickers({STICKER}) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(doc) DO UPDATE SET
                 access_hash = excluded.access_hash, reference = excluded.reference,
                 dc = excluded.dc, size = excluded.size, mime = excluded.mime,
                 set_id = coalesce(excluded.set_id, set_id), set_hash = coalesce(excluded.set_hash, set_hash),
                 favorite = max(favorite, excluded.favorite), used_ts = max(used_ts, excluded.used_ts),
                 pack = coalesce(excluded.pack, pack), keywords = excluded.keywords,
                 hash = coalesce(excluded.hash, hash), path = coalesce(excluded.path, path)"
        ))?
        .execute(params![
            r.doc,
            r.access_hash,
            r.reference,
            r.dc,
            r.size,
            set_id,
            set_hash,
            r.favorite,
            r.used_ts,
            r.pack,
            keywords.join("\n"),
            r.hash,
            r.path,
            r.mime
        ])?;
        Ok((r.favorite && !known.favorite)
            || r.used_ts > known.used_ts
            || (r.pack.is_some() && r.pack != known.pack)
            || keywords != known.keywords)
    }

    pub fn sticker(&self, doc: i64) -> Result<Option<Record>> {
        Ok(lock(&self.db)
            .prepare_cached(&format!("SELECT {STICKER} FROM stickers WHERE doc = ?1"))?
            .query_row([doc], read_sticker)
            .optional()?)
    }

    /// Stickers whose file has this SHA-256, in hexadecimal.
    pub fn stickers_with(&self, hash: &str) -> Result<Vec<Record>> {
        Ok(lock(&self.db)
            .prepare(&format!("SELECT {STICKER} FROM stickers WHERE hash = ?1 ORDER BY favorite DESC, used_ts DESC"))?
            .query_map([hash], read_sticker)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn favorite_stickers(&self) -> Result<Vec<Record>> {
        Ok(lock(&self.db)
            .prepare(&format!("SELECT {STICKER} FROM stickers WHERE favorite"))?
            .query_map([], read_sticker)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_sticker_file(&self, doc: i64, hash: &str, path: &str) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET hash = ?2, path = ?3, tries = 0 WHERE doc = ?1", params![doc, hash, path])?;
        Ok(())
    }

    /// Leaves a sticker for later: it stays among those to download, which
    /// finds the file where it is.
    pub fn hold_sticker(&self, doc: i64) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET path = NULL WHERE doc = ?1", [doc])?;
        Ok(())
    }

    /// Counts an attempt to download a sticker, or takes it back when the
    /// network was to blame.
    pub fn sticker_tried(&self, doc: i64, failed: bool) -> Result<()> {
        let change = if failed { 1 } else { -1 };
        lock(&self.db).execute("UPDATE stickers SET tries = max(0, tries + ?2) WHERE doc = ?1", params![doc, change])?;
        Ok(())
    }

    /// Leaves a sticker alone until there is a new version of the program,
    /// which may know better.
    pub fn give_up_sticker(&self, doc: i64) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET tries = ?2 WHERE doc = ?1", params![doc, STICKER_TRIES])?;
        Ok(())
    }

    /// The library's next sticker to download: favourites, then recents, then
    /// the packs.
    pub fn next_sticker(&self) -> Result<Option<i64>> {
        Ok(lock(&self.db)
            .query_row(
                "SELECT doc FROM stickers
                 WHERE path IS NULL AND (favorite OR used_ts > 0 OR pack IS NOT NULL) AND tries < ?1
                 ORDER BY tries, favorite DESC, used_ts DESC, pack LIMIT 1",
                [STICKER_TRIES],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Stars or unstars a sticker, with `unsent` when the server has yet to be
    /// told.
    pub fn star_sticker(&self, doc: i64, favorite: bool, unsent: bool) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE stickers SET favorite = ?2, unsent = ?3 WHERE doc = ?1",
            params![doc, favorite, unsent],
        )?;
        Ok(())
    }

    pub fn star_unsent(&self, doc: i64) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT unsent FROM stickers WHERE doc = ?1", [doc], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// Records that the server knows about this state of the star.
    pub fn star_sent(&self, doc: i64, favorite: bool) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET unsent = 0 WHERE doc = ?1 AND favorite = ?2", params![doc, favorite])?;
        Ok(())
    }

    pub fn unsent_stars(&self) -> Result<Vec<i64>> {
        self.ids("SELECT doc FROM stickers WHERE unsent")
    }

    /// Keeps a favourite Telegram has never seen until it is uploaded, or
    /// drops it with no path.
    pub fn owe_upload(&self, hash: &str, path: Option<&str>) -> Result<()> {
        let db = lock(&self.db);
        match path {
            Some(path) => db.execute("INSERT OR REPLACE INTO uploads(hash, path) VALUES(?1, ?2)", params![hash, path])?,
            None => db.execute("DELETE FROM uploads WHERE hash = ?1", [hash])?,
        };
        Ok(())
    }

    pub fn owed_uploads(&self) -> Result<Vec<(String, String)>> {
        Ok(lock(&self.db)
            .prepare("SELECT hash, path FROM uploads")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // The account's own sets, which hold what came from other networks

    pub fn own_sets(&self) -> Result<Vec<OwnSet>> {
        Ok(lock(&self.db)
            .prepare("SELECT id, access_hash, number, count FROM own_sets ORDER BY number")?
            .query_map([], |r| Ok(OwnSet { id: r.get(0)?, access_hash: r.get(1)?, number: r.get(2)?, count: r.get(3)? }))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_own_set(&self, s: &OwnSet) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO own_sets(id, access_hash, number, count) VALUES(?1, ?2, ?3, ?4)",
            params![s.id, s.access_hash, s.number, s.count],
        )?;
        Ok(())
    }

    /// The address chosen for an own set, kept from before asking for it so
    /// that a set whose creation was never confirmed can be found.
    pub fn set_name(&self, number: i32) -> Result<Option<String>> {
        Ok(lock(&self.db)
            .query_row("SELECT name FROM set_names WHERE number = ?1", [number], |r| r.get(0))
            .optional()?)
    }

    pub fn save_set_name(&self, number: i32, name: &str) -> Result<()> {
        lock(&self.db)
            .execute("INSERT OR REPLACE INTO set_names(number, name) VALUES(?1, ?2)", params![number, name])?;
        Ok(())
    }

    /// Forgets a set that is gone, with everything that was in it.
    pub fn drop_own_set(&self, id: i64) -> Result<()> {
        let db = lock(&self.db);
        db.execute("DELETE FROM mirrored WHERE set_id = ?1", [id])?;
        db.execute("DELETE FROM set_names WHERE number IN (SELECT number FROM own_sets WHERE id = ?1)", [id])?;
        db.execute("DELETE FROM own_sets WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Remembers which document of which own set stands for a library file.
    pub fn set_mirrored(&self, hash: &str, doc: i64, set: i64) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO mirrored(hash, doc, set_id) VALUES(?1, ?2, ?3)",
            params![mark(hash), doc, set],
        )?;
        Ok(())
    }

    /// Brings what is known of an own set in line with what it holds now: the
    /// documents that left it are forgotten and those that tell their file,
    /// given with its hash or the start of it, are learned. What was recorded
    /// here about the others stays.
    pub fn set_mirrors(&self, set: i64, documents: &[i64], marked: &[(String, i64)]) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let known: Vec<i64> = tx
            .prepare("SELECT doc FROM mirrored WHERE set_id = ?1")?
            .query_map([set], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for doc in known.iter().filter(|doc| !documents.contains(doc)) {
            tx.execute("DELETE FROM mirrored WHERE set_id = ?1 AND doc = ?2", params![set, doc])?;
        }
        for (hash, doc) in marked.iter().filter(|(_, doc)| documents.contains(doc)) {
            tx.execute(
                "INSERT OR IGNORE INTO mirrored(hash, doc, set_id) VALUES(?1, ?2, ?3)",
                params![mark(hash), doc, set],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether an own set holds documents nobody here can tell the file of.
    pub fn has_untraced_copies(&self) -> Result<bool> {
        Ok(lock(&self.db).query_row(
            "SELECT EXISTS(SELECT 1 FROM own_sets s
                           WHERE s.count > (SELECT count(DISTINCT doc) FROM mirrored m WHERE m.set_id = s.id))",
            [],
            |r| r.get(0),
        )?)
    }

    /// The still stickers of this size that were seen in an own set without
    /// anything here telling which file they are.
    pub fn untraced_copies(&self, size: i64) -> Result<Vec<Record>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {STICKER} FROM stickers
                 WHERE size = ?1 AND mime = 'image/webp' AND set_id IN (SELECT id FROM own_sets)
                   AND doc NOT IN (SELECT doc FROM mirrored)"
            ))?
            .query_map([size], read_sticker)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Document and set of a mirrored file.
    pub fn mirrored(&self, hash: &str) -> Result<Option<(i64, i64)>> {
        Ok(lock(&self.db)
            .query_row("SELECT doc, set_id FROM mirrored WHERE hash = ?1", [mark(hash)], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn is_mirror(&self, doc: i64) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT 1 FROM mirrored WHERE doc = ?1", [doc], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn drop_mirrored(&self, hash: &str) -> Result<()> {
        lock(&self.db).execute("DELETE FROM mirrored WHERE hash = ?1", [mark(hash)])?;
        Ok(())
    }

    /// Records an installed set; one that is new or has changed is to be read.
    pub fn note_pack(&self, p: &Pack) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO packs(id, access_hash, title, version) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 synced = synced AND version = excluded.version, access_hash = excluded.access_hash,
                 title = excluded.title, version = excluded.version",
            params![p.id, p.access_hash, p.title, p.version],
        )?;
        Ok(())
    }

    pub fn pack(&self, id: i64) -> Result<Option<Pack>> {
        Ok(lock(&self.db)
            .query_row("SELECT id, access_hash, title, version FROM packs WHERE id = ?1", [id], |r| {
                Ok(Pack { id: r.get(0)?, access_hash: r.get(1)?, title: r.get(2)?, version: r.get(3)? })
            })
            .optional()?)
    }

    pub fn pack_synced(&self, id: i64) -> Result<()> {
        lock(&self.db).execute("UPDATE packs SET synced = 1 WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn unread_packs(&self) -> Result<Vec<i64>> {
        self.ids("SELECT id FROM packs WHERE NOT synced ORDER BY rowid")
    }

    /// Records a use from here, so that hearing of it from the server later is
    /// no news.
    pub fn sticker_used(&self, doc: i64, now: Timestamp) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET used_ts = max(used_ts, ?2) WHERE doc = ?1", params![doc, now])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::scratch;

    #[test]
    fn the_session_survives_and_is_private() {
        let dir = scratch("store");
        let path = dir.path().join("telegram.db");
        let store = SideStore::open(&path, "tg-1").unwrap();
        assert!(!store.signed_in().unwrap());
        store.set_home_dc(4).unwrap();
        let dc = DcOption { auth_key: Some([9; 256]), ..store.dc(4).unwrap() };
        store.set_dc(&dc).unwrap();
        store.learn(&Peer { id: 1, me: true, hash: Some(5), ..Peer::default() }).unwrap();
        let state = UpdatesState { pts: 10, qts: 2, date: 3, seq: 4, channels: Vec::new() };
        store.set_updates_state(&state).unwrap();
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let mode = file.as_ref().unwrap().metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{:?}", file.unwrap().path());
        }
        drop(store);

        let store = SideStore::open(&path, "tg-1").unwrap();
        assert_eq!((store.home_dc(), store.dc(4), store.updates_state().unwrap()), (4, Some(dc), state));
        assert!(store.signed_in().unwrap());
        store.forget_session().unwrap();
        assert!(!store.signed_in().unwrap());
        assert_eq!(store.dc(4).unwrap().auth_key, None);
    }

    #[test]
    fn a_new_session_reads_the_whole_list_again() {
        let s = SideStore::in_memory();
        for key in ["walked", "sync_offset_0", "sync_offset_1", "drafts", "synced"] {
            s.set_number(key, 7).unwrap();
        }
        s.forget_session().unwrap();
        for key in ["walked", "sync_offset_0", "sync_offset_1", "drafts"] {
            assert_eq!(s.number(key).unwrap(), None, "{key}");
        }
        assert_eq!(s.number("synced").unwrap(), Some(7));
        s.forget("synced").unwrap();
        assert_eq!(s.number("synced").unwrap(), None);
    }

    #[test]
    fn ladder_runs_once() {
        let dir = scratch("ladder");
        let path = dir.path().join("telegram.db");
        let version = |db: &Connection| db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap();
        let store = SideStore::open(&path, "tg-1").unwrap();
        assert_eq!(version(&lock(&store.db)), STEPS.len() as i64);
        drop(store);
        let store = SideStore::open(&path, "tg-1").unwrap();
        assert_eq!(climb(&mut lock(&store.db), STEPS).unwrap(), 0);

        // A step that is new, one that finds its work done, and a store from a
        // later version of the program.
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE a(x INTEGER)").unwrap();
        let steps = ["ALTER TABLE a ADD COLUMN x INTEGER; ALTER TABLE a ADD COLUMN y INTEGER;", "CREATE TABLE b(z)"];
        assert_eq!(climb(&mut db, &steps[..1]).unwrap(), 1);
        assert_eq!(climb(&mut db, &steps).unwrap(), 1);
        db.execute("INSERT INTO a(x, y) VALUES(1, 2)", []).unwrap();
        assert_eq!((climb(&mut db, &steps[..1]).unwrap(), version(&db)), (0, 2));
        // One that fails leaves nothing behind.
        let broken = [steps[0], steps[1], "CREATE TABLE c(z); CREATE TABLE b(z)"];
        assert!(climb(&mut db, &broken).is_err());
        assert_eq!(version(&db), 2);
        assert!(db.execute("INSERT INTO c(z) VALUES(1)", []).is_err());
    }

    #[test]
    fn ladder_keeps_rows() {
        let db = Connection::open_in_memory().unwrap();
        // As the first versions left it.
        db.execute_batch(SCHEMA).unwrap();
        db.execute("INSERT INTO chats(id, read_in, marked) VALUES(5, 12, 1)", []).unwrap();
        let store = SideStore::with(db, "tg-1").unwrap();
        assert_eq!((store.chat(5).unwrap().read_in, store.listed(5).unwrap().marked), (12, true));
        assert_eq!(store.token("local-1", 0, "5", None, 7).unwrap().first_try, 7);
    }

    #[test]
    fn messages_survive_the_second_step() {
        let mut db = Connection::open_in_memory().unwrap();
        // As version 1 left it.
        db.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut db, &STEPS[..1]).unwrap(), 1);
        db.execute_batch(
            "INSERT INTO msgs(chat, id, out, media) VALUES(5, 7, 1, x'01'), (-20, 8, 0, NULL);
             INSERT INTO peers(id, kind, hash, name, me) VALUES(5, 0, 50, 'Ana', 0);",
        )
        .unwrap();
        let s = SideStore::with(db, "tg-1").unwrap();
        assert_eq!((s.media(5, 7).unwrap(), s.newest_out(5, 9).unwrap()), (Some(vec![1]), vec![7]));
        assert_eq!(s.chat_of(8).unwrap(), Some((-20, MessageRef::Plain(8))));
        let ana = s.peer(5).unwrap().unwrap();
        assert_eq!((ana.name.as_str(), ana.hash, ana.flags, ana.status), ("Ana", Some(50), 0, None));
    }

    #[test]
    fn chats_survive_the_third_step() {
        let mut db = Connection::open_in_memory().unwrap();
        // As version 2 left it.
        db.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut db, &STEPS[..2]).unwrap(), 2);
        db.execute("INSERT INTO chats(id, read_in, marked, old_peer) VALUES(5, 12, 1, -20)", []).unwrap();
        let s = SideStore::with(db, "tg-1").unwrap();
        assert_eq!((s.chat(5).unwrap().read_in, s.origin(5).unwrap().unwrap().peer), (12, -20));
        // Nothing is made up about what was never asked.
        assert_eq!(s.listed(5).unwrap(), Listed { marked: true, ..Listed::default() });
        assert!(s.folders().unwrap().is_empty() && s.owed_seen().unwrap().is_empty());
    }

    #[test]
    fn people_and_messages_survive_the_fourth_step() {
        let mut db = Connection::open_in_memory().unwrap();
        // As version 3 left it.
        db.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut db, &STEPS[..3]).unwrap(), 3);
        db.execute_batch(
            "INSERT INTO peers(id, kind, hash, name, username, flags) VALUES(5, 0, 50, 'Ana Ruiz', 'ana', 2);
             INSERT INTO msgs(chat, id, out, media, old) VALUES(5, 7, 1, x'01', 0), (5, 9, 0, NULL, 0)",
        )
        .unwrap();
        // One that has a part of it already.
        db.execute_batch("ALTER TABLE peers ADD COLUMN created INTEGER").unwrap();
        let s = SideStore::with(db, "tg-1").unwrap();
        let ana = s.peer(5).unwrap().unwrap();
        assert_eq!((ana.name.as_str(), ana.username.as_deref(), ana.hash), ("Ana Ruiz", Some("ana"), Some(50)));
        // Nothing is made up about what was never asked.
        assert_eq!((ana.first, ana.last, ana.names.len(), ana.created), (None, None, 0, None));
        assert_eq!((s.oldest(5).unwrap(), s.newest(5).unwrap()), (Some(7), Some(9)));
        assert_eq!(s.media(5, 7).unwrap(), Some(vec![1]));
        assert_eq!(s.contacts().unwrap().len(), 1);
    }

    #[test]
    fn messages_survive_the_fifth_step() {
        let mut db = Connection::open_in_memory().unwrap();
        // As version 4 left it.
        db.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut db, &STEPS[..4]).unwrap(), 4);
        db.execute_batch("INSERT INTO msgs(chat, id, out, media, old, apart) VALUES(5, 7, 1, x'01', 0, 1)").unwrap();
        // One that has a part of it already.
        db.execute_batch("ALTER TABLE msgs ADD COLUMN album INTEGER").unwrap();
        let s = SideStore::with(db, "tg-1").unwrap();
        assert_eq!((s.media(5, 7).unwrap(), s.body(5, 7).unwrap(), s.flags(5, 7).unwrap()), (Some(vec![1]), None, 0));
        assert_eq!((s.oldest(5).unwrap(), s.newest_out(5, 9).unwrap()), (None, vec![7]));
        let e = Entry { chat: 5, id: 7, body: Some(vec![2]), flags: bit::UNOPENED | bit::ONCE, ..Entry::default() };
        s.add(&[e]).unwrap();
        s.set_opened(5, 7).unwrap();
        assert_eq!((s.body(5, 7).unwrap(), s.flags(5, 7).unwrap()), (Some(vec![2]), bit::ONCE));
        assert_eq!((s.flags(5, 8).unwrap(), s.body(5, 8).unwrap()), (0, None));
    }

    #[test]
    fn pages_wait_with_their_messages() {
        let s = SideStore::in_memory();
        let waiting = |page| s.awaiting_page(page).unwrap();
        let wait = |page, chat, id| s.await_page(page, chat, MessageRef::Plain(id), 1000).unwrap();
        wait(70, 5, 7);
        wait(70, 5, 7);
        wait(70, -20, 8);
        wait(71, 6, 9);
        assert_eq!(waiting(70), [(-20, MessageRef::Plain(8)), (5, MessageRef::Plain(7))]);
        // A group that became a supergroup takes them along.
        s.take_over(-20, -1000000000009).unwrap();
        assert_eq!(waiting(70)[0], (-1000000000009, MessageRef::Old(8)));
        s.clear_chat(-1000000000009, 1).unwrap();
        s.delete_chat(6).unwrap();
        assert_eq!((waiting(70), waiting(71)), (vec![(5, MessageRef::Plain(7))], vec![]));
        s.page_came(70).unwrap();
        assert!(waiting(70).is_empty());
        wait(72, 5, 7);
        s.drop_old_pages(1000 + PAGE_LIFETIME).unwrap();
        assert_eq!(waiting(72).len(), 1);
        s.drop_old_pages(1001 + PAGE_LIFETIME).unwrap();
        assert!(waiting(72).is_empty());
    }

    #[test]
    fn what_a_search_brought_is_no_part_of_the_history() {
        let s = SideStore::in_memory();
        let e = |id, apart| Entry { chat: 5, id, apart, ..Entry::default() };
        let ends = || (s.oldest(5).unwrap(), s.newest(5).unwrap());
        assert_eq!(s.add(&[e(3, true), e(40, true)]).unwrap(), [true, true]);
        assert_eq!((ends(), s.has(5, 3).unwrap()), ((None, None), true));
        s.add(&[e(20, false), e(21, false)]).unwrap();
        assert_eq!(ends(), (Some(20), Some(21)));
        // Found once more, one of the history stays part of it.
        assert_eq!(s.add(&[e(20, true)]).unwrap(), [false]);
        assert_eq!(ends(), (Some(20), Some(21)));
        // One that comes with the others at last is new to it, once.
        assert_eq!((s.add(&[e(40, false)]).unwrap(), s.add(&[e(40, false)]).unwrap()), (vec![true], vec![false]));
        assert_eq!(ends(), (Some(20), Some(40)));
    }

    #[test]
    fn contacts_and_names_are_kept() {
        let s = SideStore::in_memory();
        let person = |id: i64, flags| {
            let (phone, username) = (Some(format!("+3460000{id}")), Some("Ana_R".into()));
            Peer { id, hash: Some(id), name: "Ana".into(), username, phone, flags, ..Peer::default() }
        };
        let gone = flag::CONTACT | flag::DELETED;
        for (id, flags) in [(5, flag::CONTACT | flag::VERIFIED), (6, flag::CONTACT), (7, 0), (8, gone)] {
            s.learn(&person(id, flags)).unwrap();
        }
        assert_eq!(s.contacts().unwrap().iter().map(|p| p.id).collect::<Vec<_>>(), [5, 6]);
        assert_eq!(s.set_contacts(&[6]).unwrap(), [5]);
        assert_eq!(s.peer(5).unwrap().unwrap().flags, flag::VERIFIED);
        assert_eq!((s.with_phone("+34600005").unwrap(), s.with_phone("+34600008").unwrap()), (Some(5), None));
        assert_eq!(s.with_username("ana_r").unwrap(), [5, 6, 7, 8]);
        s.set_resolved("Trips", 9, 1_000, 0).unwrap();
        assert_eq!((s.resolved("tRIPS", 1_000).unwrap(), s.resolved("trips", 1_001).unwrap()), (Some(9), None));
        s.set_resolved("news", 8, 5_000, 2_000).unwrap();
        assert_eq!(s.resolved("trips", 0).unwrap(), None);
        // Another account has another address book.
        s.set_number("contacts_hash", 7).unwrap();
        s.forget_session().unwrap();
        assert_eq!(s.number("contacts_hash").unwrap(), None);
    }

    #[test]
    fn a_line_of_the_list_does_not_undo_what_was_seen_here() {
        let s = SideStore::in_memory();
        let line = Line { top: 9, mentions: 2, reactions: 1, marked: true, notify: vec![1], ..Line::default() };
        s.list_chat(5, &line).unwrap();
        s.count_waiting(5, 1, -4).unwrap();
        let listed = s.listed(5).unwrap();
        assert_eq!((listed.mentions, listed.reactions, listed.marked, listed.ttl), (3, 0, true, Some(0)));
        s.owe_read(5).unwrap();
        assert_eq!(s.owed_seen().unwrap(), [(5, seen::MENTIONS | seen::MARK)]);
        // The server has not heard of it: its reactions are news, the rest not.
        s.list_chat(5, &line).unwrap();
        let listed = s.listed(5).unwrap();
        assert_eq!((listed.mentions, listed.reactions, listed.marked), (0, 1, false));
        s.seen_sent(5, seen::MENTIONS).unwrap();
        assert_eq!(s.owed_seen().unwrap(), [(5, seen::MARK)]);
        // A mark set again takes the place of the word about the old one.
        s.set_marked(5, true).unwrap();
        assert!(s.owed_seen().unwrap().is_empty() && s.listed(5).unwrap().marked);
        assert_eq!(s.clear_chat(5, 9).unwrap(), 0);
        assert_eq!(s.listed(5).unwrap(), Listed { ttl: Some(0), notify: Some(vec![1]), ..Listed::default() });
    }

    #[test]
    fn pins_keep_their_places_by_folder() {
        let s = SideStore::in_memory();
        let line = |folder, pinned| Line { folder, pinned, ..Line::default() };
        for chat in [5, 6] {
            s.list_chat(chat, &line(0, true)).unwrap();
        }
        s.list_chat(7, &line(1, true)).unwrap();
        s.list_chat(8, &line(0, false)).unwrap();
        // Told again, each keeps its place.
        s.list_chat(5, &line(0, true)).unwrap();
        assert_eq!((s.pins(0).unwrap(), s.pins(1).unwrap()), (vec![5, 6], vec![7]));
        s.set_pins(0, &[8, 5]).unwrap();
        assert_eq!((s.pins(0).unwrap(), s.listed(6).unwrap().pin_order), (vec![8, 5], None));
        // In the other folder it starts without a place, in its own it stays.
        s.set_folder(8, 0).unwrap();
        s.set_folder(5, 1).unwrap();
        assert_eq!((s.pins(0).unwrap(), s.pins(1).unwrap()), (vec![8], vec![7]));
        s.list_chat(8, &line(1, true)).unwrap();
        assert_eq!((s.pins(0).unwrap(), s.pins(1).unwrap()), (vec![], vec![7, 8]));
        s.delete_chat(7).unwrap();
        assert_eq!(s.pins(1).unwrap(), [8]);
    }

    #[test]
    fn the_supergroup_keeps_its_own_line_when_it_takes_over() {
        let s = SideStore::in_memory();
        let trip = crate::peers::channel(9);
        s.list_chat(-20, &Line { pinned: true, mentions: 3, ..Line::default() }).unwrap();
        s.set_draft(-20, Some("old"), 5, true).unwrap();
        s.list_chat(trip, &Line { mentions: 1, ..Line::default() }).unwrap();
        s.set_draft(trip, Some("new"), 6, false).unwrap();
        s.take_over(-20, trip).unwrap();
        // The server counts each of them apart, and the group is no chat any
        // more.
        let listed = s.listed(trip).unwrap();
        assert_eq!((listed.mentions, listed.draft.as_deref(), listed.pin_order), (1, Some("new"), None));
        assert!(s.pins(0).unwrap().is_empty() && s.draft_saved(trip).unwrap().is_none());
        assert_eq!(s.listed(-20).unwrap(), Listed::default());
    }

    #[test]
    fn two_numberings_share_one_chat() {
        let s = SideStore::in_memory();
        let trip = crate::peers::channel(9);
        let e = |chat, id| Entry { chat, id, out: true, media: Some(vec![id as u8]), ..Entry::default() };
        s.add(&[e(-20, 3), e(-20, 7), e(trip, 7)]).unwrap();
        s.note_origin(trip, Origin { peer: -20, last: None }).unwrap();
        assert!(!s.note_origin(trip, Origin { peer: -20, last: None }).unwrap());
        s.read_in(-20, 3).unwrap();
        s.set_counted(-20, 7).unwrap();
        s.set_counted(trip, 2).unwrap();
        assert_eq!((s.successor(-20).unwrap(), s.successors().unwrap()), (Some(trip), vec![trip]));
        s.take_over(-20, trip).unwrap();
        // How far each of them was read and counted is kept apart, also when
        // this is done again after it was cut short.
        s.take_over(-20, trip).unwrap();
        let state = s.chat(trip).unwrap();
        assert_eq!((state.marks(true), state.marks(false)), ((3, 7), (0, 2)));
        // Its last message is the last one that was here.
        assert_eq!(s.origin(trip).unwrap(), Some(Origin { peer: -20, last: Some(7) }));
        assert!(!s.has_any(-20).unwrap() && s.has(trip, 7).unwrap() && s.has(trip, MessageRef::Old(7)).unwrap());
        assert_eq!((s.oldest(trip).unwrap(), s.oldest_before(trip).unwrap()), (Some(7), Some(3)));
        assert_eq!((s.newest_out(trip, 9).unwrap(), s.read_out(trip, 9).unwrap()), (vec![7], vec![7]));
        // A number without a chat never means one of a channel.
        assert_eq!(s.chat_of(7).unwrap(), Some((trip, MessageRef::Old(7))));
        s.delete_message(trip, MessageRef::Old(7)).unwrap();
        assert!(s.has(trip, 7).unwrap() && s.chat_of(7).unwrap().is_none());
        assert!(s.has(trip, MessageRef::Scheduled(7)).is_err());
        // What is known already is not taken back by news that say less.
        s.note_origin(trip, Origin { peer: -20, last: None }).unwrap();
        assert_eq!(s.origin(trip).unwrap().unwrap().last, Some(7));
        s.delete_chat(trip).unwrap();
        assert!(s.origin(trip).unwrap().is_none() && s.oldest_before(trip).unwrap().is_none());
    }

    #[test]
    fn a_chat_is_read_with_the_group_it_was() {
        let s = SideStore::in_memory();
        let e = |id, out| Entry { chat: 1, id, out, old: true, ..Entry::default() };
        s.add(&[e(3, false), e(4, false), e(5, true), e(6, false), e(8, false)]).unwrap();
        s.set_old_counted(1, 6).unwrap();
        // 4 and 5 are read, and 5 is an own one.
        assert_eq!((s.read_old(1, 3).unwrap(), s.read_old(1, 5).unwrap(), s.read_old(1, 4).unwrap()), (1, 1, 0));
        assert_eq!(s.chat(1).unwrap().marks(true), (5, 6));
        // With nothing of its own yet there is nothing to tell the server.
        s.owe_read(1).unwrap();
        assert_eq!((s.chat(1).unwrap().marks(true), s.owed_reads().unwrap()), ((6, 6), vec![]));
        // 8 was never in the count.
        assert_eq!(s.read_old(1, 9).unwrap(), 0);
    }

    #[test]
    fn the_same_local_id_gives_the_same_token() {
        let s = SideStore::in_memory();
        let first = s.token("local-1", 0, "5", None, 100).unwrap();
        assert!(first.random_id != 0 && !first.left && first.sent_id.is_none());
        // Nothing left yet, so this is the first try.
        assert_eq!(s.token("local-1", 0, "5", None, 200).unwrap(), Token { first_try: 200, ..first.clone() });
        s.mark_left("local-1").unwrap();
        let again = s.token("local-1", 0, "5", None, 300).unwrap();
        assert_eq!(again, Token { first_try: 200, left: true, ..first.clone() });
        // Also for a store that lost everything.
        assert_eq!(SideStore::in_memory().token("local-1", 0, "5", None, 1).unwrap().random_id, first.random_id);
    }

    #[test]
    fn parts_differ() {
        let s = SideStore::in_memory();
        let number = |id: &str, part| s.token(id, part, "5", None, 1).unwrap().random_id;
        let all = [number("local-1", 0), number("local-1", 1), number("local-2", 0), number("local-10", 0)];
        assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), 4);
    }

    #[test]
    fn two_accounts_differ() {
        let of = |account| {
            let s = SideStore::with(Connection::open_in_memory().unwrap(), account).unwrap();
            s.token("local-1", 0, "5", None, 1).unwrap().random_id
        };
        assert_ne!(of("tg-1"), of("tg-2"));
    }

    #[test]
    fn settled_token_remembers_its_message() {
        let s = SideStore::in_memory();
        let token = s.token("local-1", 0, "-1000000000009/77", None, 100).unwrap();
        assert!(s.token_of(-1_000_000_000_009, "12").unwrap().is_none());
        s.settle("local-1", 0, "12").unwrap();
        let settled = s.token("local-1", 0, "-1000000000009/77", None, 200).unwrap();
        assert_eq!((settled.sent_id.as_deref(), settled.first_try), (Some("12"), 100));
        assert_eq!(s.token_by_random(token.random_id).unwrap().as_ref(), Some(&settled));
        assert_eq!(s.known_token("local-1").unwrap().as_ref(), Some(&settled));
        assert_eq!(s.token_of(-1_000_000_000_009, "12").unwrap(), Some(settled));
        // The same number in another chat is another message.
        assert!(s.token_of(-1_000_000_000, "12").unwrap().is_none() && s.token_of(5, "12").unwrap().is_none());
        assert!(s.token_by_random(token.random_id ^ 1).unwrap().is_none());

        s.token("local-2", 0, "5", Some(900), 100).unwrap();
        s.settle("local-2", 0, "s12").unwrap();
        assert_eq!(s.token_of(5, "s12").unwrap().unwrap().at, Some(900));
        assert!(s.token_of(5, "12").unwrap().is_none());

        // They go with their chat, or when they are too old.
        s.delete_chat(-1_000_000_000_009).unwrap();
        assert!(s.known_token("local-1").unwrap().is_none() && s.known_token("local-2").unwrap().is_some());
        // Counted from its hour, when it has one.
        s.drop_old_tokens(900 + TOKEN_LIFETIME).unwrap();
        assert!(s.known_token("local-2").unwrap().is_some());
        s.drop_old_tokens(901 + TOKEN_LIFETIME).unwrap();
        assert!(s.known_token("local-2").unwrap().is_none());
    }

    #[test]
    fn partial_peers_do_not_spoil_full_ones() {
        let s = SideStore::in_memory();
        let ana = Peer { id: 1, name: "Ana".into(), hash: Some(5), photo: Some(8), ..Peer::default() };
        assert!(s.learn(&ana).unwrap().is_some());
        assert!(s.learn(&ana).unwrap().is_none());
        assert!(s.learn(&Peer { id: 1, name: "A".into(), partial: true, ..Peer::default() }).unwrap().is_none());
        // The other way around the full one completes it.
        s.learn(&Peer { id: 2, name: "B".into(), partial: true, ..Peer::default() }).unwrap();
        let (old, new) = s.learn(&Peer { id: 2, name: "Bea".into(), hash: Some(3), ..Peer::default() }).unwrap().unwrap();
        assert_eq!((old.unwrap().hash, new.hash, new.name.as_str()), (None, Some(3), "Bea"));
    }

    #[test]
    fn reading_moves_forward_only() {
        let s = SideStore::in_memory();
        let e = |id, out| Entry { chat: 1, id, out, ..Entry::default() };
        assert_eq!(s.add(&[e(1, true), e(2, false), e(3, true), e(4, true)]).unwrap(), [true; 4]);
        assert_eq!(s.add(&[e(4, true)]).unwrap(), [false]);
        assert_eq!(s.read_out(1, 3).unwrap(), [1, 3]);
        assert!(s.read_out(1, 2).unwrap().is_empty());
        assert_eq!(s.read_out(1, 9).unwrap(), [4]);

        s.owe_read(1).unwrap();
        assert_eq!((s.chat(1).unwrap().read_in, s.owed_reads().unwrap()), (4, vec![(1, 4)]));
        s.add(&[e(5, false)]).unwrap();
        s.owe_read(1).unwrap();
        s.read_sent(1, 4).unwrap();
        assert_eq!(s.owed_reads().unwrap(), [(1, 5)]);
        s.read_sent(1, 5).unwrap();
        assert!(s.owed_reads().unwrap().is_empty());
    }

    #[test]
    fn deletions_find_their_chat() {
        let s = SideStore::in_memory();
        let e = |chat| Entry { chat, id: 7, ..Entry::default() };
        s.add(&[e(crate::peers::channel(5))]).unwrap();
        assert_eq!(s.chat_of(7).unwrap(), None);
        s.add(&[e(-20)]).unwrap();
        assert_eq!(s.chat_of(7).unwrap(), Some((-20, MessageRef::Plain(7))));
    }

    #[test]
    fn the_oldest_gap_is_the_one_to_fill() {
        let s = SideStore::in_memory();
        s.open_gap(1, 10).unwrap();
        s.open_gap(1, 20).unwrap();
        assert_eq!((s.chat(1).unwrap().gap_from, s.gaps().unwrap()), (Some(10), vec![1]));
        s.close_gap(1).unwrap();
        assert!(s.gaps().unwrap().is_empty());
    }

    #[test]
    fn only_news_about_a_sticker_count() {
        let s = SideStore::in_memory();
        let r = |favorite, used_ts, pack: Option<&str>| Record {
            doc: 1,
            favorite,
            used_ts,
            pack: pack.map(str::to_string),
            ..Record::default()
        };
        assert!(!s.note_sticker(&r(false, 0, None)).unwrap());
        assert!(s.note_sticker(&r(true, 0, None)).unwrap());
        assert!(!s.note_sticker(&r(true, 0, None)).unwrap());
        assert!(s.note_sticker(&r(false, 5, None)).unwrap());
        assert!(!s.note_sticker(&r(true, 4, None)).unwrap());
        assert!(s.note_sticker(&r(false, 0, Some("Cats"))).unwrap());
        assert!(!s.note_sticker(&r(false, 0, Some("Cats"))).unwrap());
        let words = |k: &[&str]| Record { keywords: k.iter().map(|k| k.to_string()).collect(), ..r(false, 0, None) };
        assert!(s.note_sticker(&words(&["😺"])).unwrap());
        assert!(!s.note_sticker(&words(&["😺", ""])).unwrap());
        assert!(s.note_sticker(&words(&["😺", "🎉"])).unwrap());
        let known = s.sticker(1).unwrap().unwrap();
        assert_eq!((known.favorite, known.used_ts, known.pack.as_deref()), (true, 5, Some("Cats")));
        assert_eq!(known.keywords, ["😺", "🎉"]);
    }

    #[test]
    fn downloads_go_favourites_first_and_give_up() {
        let s = SideStore::in_memory();
        s.note_sticker(&Record { doc: 1, pack: Some("Cats".into()), ..Record::default() }).unwrap();
        s.note_sticker(&Record { doc: 2, used_ts: 9, ..Record::default() }).unwrap();
        s.note_sticker(&Record { doc: 3, favorite: true, ..Record::default() }).unwrap();
        s.note_sticker(&Record { doc: 4, ..Record::default() }).unwrap();
        assert_eq!(s.next_sticker().unwrap(), Some(3));
        s.set_sticker_file(3, "aa", "/x").unwrap();
        assert_eq!(s.next_sticker().unwrap(), Some(2));
        s.sticker_tried(2, true).unwrap();
        assert_eq!(s.next_sticker().unwrap(), Some(1));
        s.sticker_tried(2, false).unwrap();
        assert_eq!(s.next_sticker().unwrap(), Some(2));
        for doc in [1, 2] {
            (0..STICKER_TRIES).for_each(|_| s.sticker_tried(doc, true).unwrap());
        }
        s.note_sticker(&Record { doc: 5, favorite: true, ..Record::default() }).unwrap();
        s.give_up_sticker(5).unwrap();
        assert_eq!(s.next_sticker().unwrap(), None);
    }

    #[test]
    fn copies_are_known_by_the_start_of_their_files_hash() {
        let dir = scratch("marks");
        let path = dir.path().join("telegram.db");
        let hash = "0123456789abcdef".repeat(4);
        let store = SideStore::open(&path, "tg-1").unwrap();
        // As earlier versions wrote it.
        lock(&store.db).execute("INSERT INTO mirrored(hash, doc, set_id) VALUES(?1, 8, 77)", [&hash]).unwrap();
        assert_eq!(store.mirrored(&hash).unwrap(), None);
        drop(store);
        let store = SideStore::open(&path, "tg-1").unwrap();
        assert_eq!(store.mirrored(&hash).unwrap(), Some((8, 77)));
        assert_eq!(store.mirrored(mark(&hash)).unwrap(), Some((8, 77)));
        assert_eq!(mark(&hash).len(), 32);

        // The set as it is now: 8 left it, 9 says which file it is, and
        // nothing is said about 10, which was put there from here.
        let other = "f".repeat(64);
        store.set_mirrored(&other, 10, 77).unwrap();
        store.save_own_set(&OwnSet { id: 77, access_hash: 1, number: 1, count: 2 }).unwrap();
        store.set_mirrors(77, &[9, 10], &[("aa".repeat(16), 9), ("bb".repeat(16), 11)]).unwrap();
        assert_eq!(store.mirrored(&hash).unwrap(), None);
        assert_eq!(store.mirrored(&"aa".repeat(32)).unwrap(), Some((9, 77)));
        assert_eq!(store.mirrored(&other).unwrap(), Some((10, 77)));
        assert!(!store.is_mirror(11).unwrap() && !store.has_untraced_copies().unwrap());
        // A second copy of a file known already changes nothing.
        store.set_mirrors(77, &[9, 10, 12], &[("aa".repeat(16), 12)]).unwrap();
        assert_eq!(store.mirrored(&"aa".repeat(32)).unwrap(), Some((9, 77)));
        store.save_own_set(&OwnSet { id: 77, access_hash: 1, number: 1, count: 3 }).unwrap();
        assert!(store.has_untraced_copies().unwrap());
        store.drop_mirrored(&other).unwrap();
        assert_eq!(store.mirrored(&other).unwrap(), None);

        // Only a still one of the very size can be the file looked for.
        let copy = |doc, size, mime: &str, set| {
            let (mime, set) = (mime.to_string(), Some((set, 1)));
            Record { doc, size, mime, set, ..Record::default() }
        };
        for r in [copy(9, 500, "image/webp", 77), copy(10, 500, "image/webp", 77), copy(12, 500, "video/webm", 77)] {
            store.note_sticker(&r).unwrap();
        }
        store.note_sticker(&copy(13, 500, "image/webp", 5)).unwrap();
        store.note_sticker(&copy(14, 501, "image/webp", 77)).unwrap();
        let found = |size| store.untraced_copies(size).unwrap().iter().map(|r| r.doc).collect::<Vec<_>>();
        assert_eq!(found(500), [10]);
        assert_eq!(found(7), [0i64; 0]);
    }

    #[test]
    fn packs_are_read_once_per_version() {
        let s = SideStore::in_memory();
        let mut p = Pack { id: 1, access_hash: 2, title: "Cats".into(), version: 3 };
        s.note_pack(&p).unwrap();
        assert_eq!(s.unread_packs().unwrap(), [1]);
        s.pack_synced(1).unwrap();
        s.note_pack(&p).unwrap();
        assert!(s.unread_packs().unwrap().is_empty());
        p.version = 4;
        s.note_pack(&p).unwrap();
        assert_eq!(s.unread_packs().unwrap(), [1]);
        assert_eq!(s.pack(1).unwrap(), Some(p));
    }
}
