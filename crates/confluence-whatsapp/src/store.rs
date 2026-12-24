//! Side store: what the protocol needs to remember about each message and the
//! daemon's archive has no place for, such as who to send receipts to, media
//! keys, who reacted with what, and which addresses are the same person.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anyhow::{Result, anyhow};
use confluence_core::backend::Refused;
use confluence_core::model::{Delivery, MemberRole, Membership, Reaction, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::codec;

use crate::convert::Link;
use crate::stickers::Record;
use crate::texts;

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
    /// Encoded message, as `convert::encode_kept` leaves it. `None` for what
    /// cannot be kept, and for text stored by older versions.
    pub proto: Option<Vec<u8>>,
    /// Place among the messages of the chat with the same `ts`, larger later;
    /// zero when it is not known.
    pub order: i64,
    /// What votes, answers and comments on the message are encrypted with.
    pub secret: Option<[u8; 32]>,
    /// What it is, as `convert::kind` names it. `None` where `proto` is
    /// missing only because the row is an old one.
    pub kind: Option<String>,
    /// The number a channel gives its post.
    pub server_id: Option<i64>,
    pub edited_ts: Option<Timestamp>,
    /// Deleted, for everybody or only here: the row stays, so that a late copy
    /// does not bring it back.
    pub gone: bool,
    /// The message this one belongs to, and what it is of it.
    pub parent: Option<String>,
    pub link: Option<Link>,
    /// Which copy of the picture or film the file here was made of. `None` is
    /// the message's own.
    pub have: Option<String>,
}

impl Entry {
    /// The message this one is a part of and is never shown beside.
    pub fn part_of(&self) -> Option<&str> {
        self.parent.as_deref().filter(|_| self.link != Some(Link::Album))
    }

    /// The album this one is a picture of.
    pub fn album(&self) -> Option<&str> {
        self.parent.as_deref().filter(|_| self.link == Some(Link::Album))
    }

    /// Shown for a message that has not come, under its id. One that was
    /// deleted there stands for nothing any more.
    pub fn stands_in(&self) -> bool {
        self.kind.as_deref() == Some(STAND_IN) && !self.gone
    }
}

/// `Entry::kind` of what names the album its pictures belong to.
pub const ALBUM: &str = "album";
/// `Entry::kind` of a better copy that took the id of a message that is not
/// here.
pub const STAND_IN: &str = "stand-in";

/// A change that came before the message it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub target: String,
    pub kind: String,
    /// Who made it, or `ME`.
    pub sender: String,
    pub ts: Timestamp,
    /// The change as it came, encoded.
    pub proto: Vec<u8>,
}

/// What every try to send one message has in common.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub chat: String,
    /// The message's id on the network.
    pub id: String,
    pub secret: [u8; 32],
    /// The server has it.
    pub acked: bool,
    /// What the message needs besides, such as a file already uploaded. May
    /// hold a key: never in a log line.
    pub extra: Option<String>,
}

/// What is known of a chat apart from its messages.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ChatRow {
    /// Address the phone used in the last change of the chat's settings.
    pub sync_jid: Option<String>,
    /// Address the phone's history gave the chat.
    pub history_jid: Option<String>,
    /// When it was last pinned, muted or archived on any device.
    pub pin_ts: Option<Timestamp>,
    pub mute_ts: Option<Timestamp>,
    pub archive_ts: Option<Timestamp>,
    /// Time of the last service line.
    pub last_system_ts: Option<Timestamp>,
    /// Only the account's phone may write here.
    pub phone_only: bool,
    /// What the account's devices last said of it.
    pub archived: bool,
    pub pinned: bool,
    pub marked_unread: bool,
    /// When the mute ends, zero for never. `None`: it is not muted.
    pub muted_until: Option<Timestamp>,
    /// The same for mentions of everybody.
    pub everyone_until: Option<Timestamp>,
    /// Emptied: what is older than this does not come back.
    pub cleared_ts: Option<Timestamp>,
    /// The same for the starred messages, which may have been left in it.
    pub starred_cleared_ts: Option<Timestamp>,
    /// When it was last marked as unread, or as read.
    pub unread_ts: Option<Timestamp>,
    /// When the user last read it.
    pub seen_ts: Option<Timestamp>,
    /// What the phone said of the older messages of the chat.
    pub history_end: Option<HistoryEnd>,
}

/// What is left on the phone of the messages of a chat that are older than
/// those here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryEnd {
    More,
    Nothing,
    /// More, that the phone does not give to this device.
    NoAccess,
}

const ENDS: [(HistoryEnd, &str); 3] =
    [(HistoryEnd::More, "more"), (HistoryEnd::Nothing, "nothing"), (HistoryEnd::NoAccess, "no access")];

/// What `chats` keeps the last time of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dated {
    Pin,
    Mute,
    Archive,
    /// Marked as unread, or as read.
    Unread,
    /// Left to the account's phone alone, or no longer.
    PhoneOnly,
    /// A line nobody wrote: "Ana joined".
    ServiceLine,
}

/// What `chats` keeps a yes or a no of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Archived,
    Pinned,
    MarkedUnread,
    PhoneOnly,
}

/// What `chats` keeps the end of: `None` for what is off, zero for no end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Muted,
    EveryoneMuted,
}

/// What is known of a group apart from its name and its size. `None` is what
/// nobody has said yet.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GroupRow {
    /// Whether the account is in it.
    pub standing: Option<Membership>,
    /// What the account is there: a member, an admin or the owner.
    pub role: Option<MemberRole>,
    /// Only admins change its name, its picture and its settings.
    pub locked: Option<bool>,
    /// Only admins write.
    pub announce: Option<bool>,
    /// New members wait for an admin.
    pub approval: Option<bool>,
    /// Every member may add people.
    pub all_add: Option<bool>,
    /// Members can report messages to the admins.
    pub admin_reports: Option<bool>,
    /// The community it is part of.
    pub parent: Option<String>,
    /// It is a community, or the group of one where its news are posted.
    pub community: Option<bool>,
    pub announcements: Option<bool>,
    /// The network closed it.
    pub ended: Option<bool>,
    /// What it is about, the name the network has for that text, and who wrote
    /// it when.
    pub description: Option<String>,
    pub description_id: Option<String>,
    pub description_by: Option<String>,
    pub description_ts: Option<Timestamp>,
    pub creator: Option<String>,
    pub created: Option<Timestamp>,
    /// Every member may see the invitation link.
    pub all_link: Option<bool>,
    /// Every member may give the recent messages to those they add.
    pub all_share: Option<bool>,
    /// New members get the recent messages.
    pub history_for_new: Option<bool>,
    /// Messages forwarded many times are not taken.
    pub no_many_forwards: Option<bool>,
    /// Nothing of it may be exported.
    pub limited_sharing: Option<bool>,
    /// It is the group of a community where everybody is, or one that only its
    /// members and the admins see.
    pub general: Option<bool>,
    pub hidden: Option<bool>,
    /// The code of its invitation link.
    pub link: Option<String>,
}

/// One person of a group.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MemberRow {
    pub user: String,
    /// The address that hides the number, as far as it is known.
    pub lid: Option<String>,
    pub role: MemberRole,
    /// What they, or an admin, call them in this group.
    pub tag: Option<String>,
    pub joined: Option<Timestamp>,
}

/// An invitation to a group that somebody has not answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub user: String,
    pub code: String,
    pub expires: Timestamp,
}

/// One message of a chat, for whoever empties it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub ts: Timestamp,
    /// Nobody wrote it.
    pub line: bool,
}

/// Unread messages that share one receipt stanza.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptGroup {
    pub wire_chat: String,
    pub sender: String,
    pub ids: Vec<String>,
}

/// What is known of a person apart from their messages.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Names {
    /// How the account's address book has them, whole and only the first name.
    pub contact: Option<String>,
    pub first: Option<String>,
    /// The name of a business, and whether WhatsApp vouches for it.
    pub business: Option<String>,
    pub verified: bool,
    /// The name they gave themselves.
    pub push: Option<String>,
    /// Their public name, without its `@`.
    pub username: Option<String>,
    /// What they say about themselves.
    pub about: Option<String>,
}

impl Names {
    /// The best of the names. One that only its owner answers for has a `~`
    /// before it.
    pub fn shown(&self) -> Option<String> {
        let known = self.contact.as_ref().or(self.business.as_ref()).cloned();
        known.or_else(|| self.push.as_ref().map(|name| format!("~{name}"))).or_else(|| self.address())
    }

    /// The public name as it is written.
    pub fn address(&self) -> Option<String> {
        self.username.as_ref().map(|name| format!("@{name}"))
    }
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

/// Changes to the store, oldest first; `PRAGMA user_version` counts those it
/// has. One that is here is never edited: whatever comes next goes after it.
const STEPS: &[&str] = &[
    // 1: every message is kept, and what the phone says about a chat.
    "ALTER TABLE msgs ADD COLUMN secret BLOB;
     ALTER TABLE msgs ADD COLUMN kind TEXT;
     ALTER TABLE msgs ADD COLUMN server_id INTEGER;
     ALTER TABLE msgs ADD COLUMN edited_ts INTEGER;
     ALTER TABLE msgs ADD COLUMN starred INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE msgs ADD COLUMN expires INTEGER;
     ALTER TABLE msgs ADD COLUMN failed TEXT;
     ALTER TABLE msgs ADD COLUMN gone INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE msgs ADD COLUMN gone_by TEXT;
     CREATE INDEX IF NOT EXISTS msgs_server ON msgs(chat, server_id);
     CREATE TABLE IF NOT EXISTS chats(
         jid TEXT PRIMARY KEY, sync_jid TEXT, history_jid TEXT, pin_ts INTEGER, mute_ts INTEGER,
         archived INTEGER, archive_ts INTEGER, marked_unread INTEGER, locked INTEGER,
         phone_only INTEGER NOT NULL DEFAULT 0, phone_only_ts INTEGER, history_end TEXT,
         cleared_ts INTEGER, last_system_ts INTEGER, everyone_until INTEGER,
         stranger_closed INTEGER NOT NULL DEFAULT 0, look TEXT, agent TEXT, note TEXT);
     ALTER TABLE stickers ADD COLUMN copy INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE stickers ADD COLUMN old_star INTEGER NOT NULL DEFAULT 0;
     UPDATE stickers SET old_star = 1 WHERE favorite AND NOT copy;
     CREATE TABLE IF NOT EXISTS times(what TEXT PRIMARY KEY, ts INTEGER NOT NULL);
     INSERT OR IGNORE INTO done(what) SELECT 'app state' WHERE EXISTS (SELECT 1 FROM msgs)",
    // 2: what belongs to another message, what waits for one, and what sends keep.
    "ALTER TABLE msgs ADD COLUMN parent TEXT;
     ALTER TABLE msgs ADD COLUMN link INTEGER;
     ALTER TABLE msgs ADD COLUMN have TEXT;
     CREATE INDEX IF NOT EXISTS msgs_parent ON msgs(chat, parent);
     CREATE TABLE IF NOT EXISTS pending(
         chat TEXT NOT NULL, target TEXT NOT NULL, kind TEXT NOT NULL, sender TEXT NOT NULL,
         ts INTEGER NOT NULL, proto BLOB NOT NULL, since INTEGER NOT NULL,
         PRIMARY KEY(chat, target, kind, sender));
     CREATE TABLE IF NOT EXISTS pins(
         chat TEXT NOT NULL, id TEXT NOT NULL, by TEXT NOT NULL, ts INTEGER NOT NULL,
         until INTEGER NOT NULL, PRIMARY KEY(chat, id));
     CREATE TABLE IF NOT EXISTS tokens(
         local_id TEXT PRIMARY KEY, chat TEXT NOT NULL, id TEXT NOT NULL, secret BLOB NOT NULL,
         first_ts INTEGER NOT NULL, acked INTEGER NOT NULL DEFAULT 0, extra TEXT);
     ALTER TABLE lids ADD COLUMN told INTEGER NOT NULL DEFAULT 1;
     ALTER TABLE groups ADD COLUMN lids INTEGER",
    // 3: what the account's devices say of a chat, my place in each group, and
    // the people I blocked.
    "ALTER TABLE chats ADD COLUMN pinned INTEGER;
     ALTER TABLE chats ADD COLUMN muted_until INTEGER;
     ALTER TABLE chats ADD COLUMN unread_ts INTEGER;
     ALTER TABLE chats ADD COLUMN starred_cleared_ts INTEGER;
     ALTER TABLE groups ADD COLUMN standing INTEGER;
     ALTER TABLE groups ADD COLUMN role INTEGER;
     ALTER TABLE groups ADD COLUMN locked INTEGER;
     ALTER TABLE groups ADD COLUMN announce INTEGER;
     ALTER TABLE groups ADD COLUMN approval INTEGER;
     ALTER TABLE groups ADD COLUMN all_add INTEGER;
     ALTER TABLE groups ADD COLUMN admin_reports INTEGER;
     ALTER TABLE groups ADD COLUMN parent TEXT;
     ALTER TABLE groups ADD COLUMN community INTEGER;
     ALTER TABLE groups ADD COLUMN announcements INTEGER;
     ALTER TABLE groups ADD COLUMN ended INTEGER;
     CREATE TABLE IF NOT EXISTS blocked(jid TEXT PRIMARY KEY)",
    // 4: who people are, who is in each group and what the group is like, and
    // how far back the phone goes.
    "ALTER TABLE names ADD COLUMN first TEXT;
     ALTER TABLE names ADD COLUMN business TEXT;
     ALTER TABLE names ADD COLUMN verified INTEGER;
     ALTER TABLE names ADD COLUMN username TEXT;
     ALTER TABLE names ADD COLUMN about TEXT;
     ALTER TABLE groups ADD COLUMN description TEXT;
     ALTER TABLE groups ADD COLUMN description_id TEXT;
     ALTER TABLE groups ADD COLUMN description_by TEXT;
     ALTER TABLE groups ADD COLUMN description_ts INTEGER;
     ALTER TABLE groups ADD COLUMN creator TEXT;
     ALTER TABLE groups ADD COLUMN created INTEGER;
     ALTER TABLE groups ADD COLUMN link_mode INTEGER;
     ALTER TABLE groups ADD COLUMN history_mode INTEGER;
     ALTER TABLE groups ADD COLUMN history_for_new INTEGER;
     ALTER TABLE groups ADD COLUMN no_many_forwards INTEGER;
     ALTER TABLE groups ADD COLUMN limited_sharing INTEGER;
     ALTER TABLE groups ADD COLUMN general INTEGER;
     ALTER TABLE groups ADD COLUMN hidden INTEGER;
     ALTER TABLE groups ADD COLUMN link TEXT;
     ALTER TABLE groups ADD COLUMN checked INTEGER;
     CREATE TABLE IF NOT EXISTS members(
         chat TEXT NOT NULL, user TEXT NOT NULL, lid TEXT, role INTEGER NOT NULL DEFAULT 0, tag TEXT,
         joined_ts INTEGER, PRIMARY KEY(chat, user));
     CREATE INDEX IF NOT EXISTS members_user ON members(user);
     CREATE TABLE IF NOT EXISTS past_members(
         chat TEXT NOT NULL, user TEXT NOT NULL, reason TEXT, ts INTEGER NOT NULL, PRIMARY KEY(chat, user));
     CREATE TABLE IF NOT EXISTS invites(
         chat TEXT NOT NULL, user TEXT NOT NULL, code TEXT NOT NULL, expires INTEGER NOT NULL,
         PRIMARY KEY(chat, user));
     ALTER TABLE reactions ADD COLUMN ts INTEGER;
     ALTER TABLE chats ADD COLUMN seen_ts INTEGER;
     CREATE INDEX IF NOT EXISTS msgs_sender ON msgs(sender, chat, ts)",
];

/// Applies the steps a store does not have yet, all or none, and returns how
/// many there were.
fn climb(db: &mut Connection, steps: &[&str]) -> Result<usize> {
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    // A store of a newer version has more steps than these and is left alone.
    let new = steps.get(version as usize..).unwrap_or_default();
    if new.is_empty() {
        return Ok(0);
    }
    let tx = db.transaction()?;
    for statement in new.iter().flat_map(|step| step.split(';')) {
        match tx.execute_batch(statement) {
            // SQLite has no IF NOT EXISTS for columns.
            Err(e) if e.to_string().contains("duplicate column name") => {}
            done => done?,
        }
    }
    tx.pragma_update(None, "user_version", steps.len() as i64)?;
    tx.commit()?;
    Ok(new.len())
}

/// Columns of `names` in the order `read_name` takes them.
const NAMES: &str = "contact, first, business, verified, push, username, about";

/// Columns of `msgs` in the order `read_entry` takes them.
const ENTRY: &str = "chat, id, wire_chat, sender, from_me, ts, unread, proto, ord,
                     secret, kind, server_id, edited_ts, gone, parent, link, have";

/// Rows of `msgs` that are messages of their own, as an album's pictures are
/// (link 1) and parts of another message are not.
const SHOWN: &str = "(parent IS NULL OR link = 1) AND kind IS NOT 'album'";

/// Tables with rows of single messages and members, by chat.
const BY_CHAT: [&str; 9] =
    ["msgs", "reactions", "receipts", "pending", "pins", "tokens", "members", "past_members", "invites"];
/// Those of them with a row for each person.
const BY_USER: [&str; 3] = ["members", "past_members", "invites"];
/// Columns of `groups` that name a person.
const GROUP_PEOPLE: [&str; 2] = ["creator", "description_by"];
/// How long it is remembered who left a group.
const PAST_LASTS: Timestamp = 60 * 24 * 3600 * 1000;

/// `msgs.gone`: 0 here, 1 deleted for everybody, 2 taken away only from this
/// account's devices, where nothing shows that it was there.
const REMOVED: i64 = 2;

/// Columns of `chats` that hold a time, where the newest one wins.
const CHAT_TIMES: [&str; 9] = [
    "pin_ts",
    "mute_ts",
    "archive_ts",
    "unread_ts",
    "phone_only_ts",
    "cleared_ts",
    "starred_cleared_ts",
    "last_system_ts",
    "seen_ts",
];
/// Those that were said at one of these times, where what was said last wins,
/// and where that is not known what the new address has.
const CHAT_SAID: [(&str, &str); 5] = [
    ("archived", "archive_ts"),
    ("pinned", "pin_ts"),
    ("muted_until", "mute_ts"),
    ("everyone_until", "mute_ts"),
    ("marked_unread", "unread_ts"),
];
/// The rest of them, where what the new address has wins.
const CHAT_FACTS: [&str; 7] = ["sync_jid", "history_jid", "locked", "history_end", "look", "agent", "note"];

/// What `groups.standing` and `groups.role` number. New ones go at the end.
const STANDINGS: [Membership; 5] =
    [Membership::Member, Membership::Left, Membership::Removed, Membership::Requested, Membership::Visitor];
const ROLES: [MemberRole; 3] = [MemberRole::Member, MemberRole::Admin, MemberRole::Owner];

fn number<T: PartialEq>(names: &[T], name: Option<T>) -> Option<i64> {
    names.iter().position(|n| Some(n) == name.as_ref()).and_then(|at| i64::try_from(at).ok())
}

fn numbered<T: Copy>(names: &[T], number: Option<i64>) -> Option<T> {
    names.get(usize::try_from(number?).ok()?).copied()
}

/// Entry of `done`: favourites synced before stickers were kept came again.
pub const FAVORITES_REPLAYED: &str = "favorites replayed";
/// Entry of `done`: the first sync of the account's settings brought something,
/// or there was nothing to bring.
pub const APP_STATE: &str = "app state";
/// Entry of `done`: the pins, mutes and archived chats that an older version
/// left with the service alone are here.
pub const CHATS_KNOWN: &str = "chats known";
/// Entry of `done`: what the account's devices say of its chats came again,
/// for an account whose first sync an older version did not take all of.
pub const CHATS_REPLAYED: &str = "chats replayed";
/// Kind in `pending` of a line that stands for a message nobody here can read.
pub const UNREADABLE: &str = "unreadable";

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

    fn with(mut db: Connection) -> Result<Self> {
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
            for what in [FAVORITES_REPLAYED, CHATS_REPLAYED, CHATS_KNOWN] {
                db.execute("INSERT OR IGNORE INTO done(what) VALUES(?1)", [what])?;
            }
        }
        climb(&mut db, STEPS)?;
        let lids = db
            .prepare("SELECT lid, pn FROM lids WHERE told")?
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
        lock(&self.db).execute("INSERT OR REPLACE INTO lids(lid, pn, told) VALUES(?1, ?2, 1)", [lid, pn])?;
        lock(&self.lids).insert(lid.to_string(), pn.to_string());
        Ok(true)
    }

    /// Whether a pair is in use: both addresses are one person here.
    pub fn knows_lid(&self, lid: &str) -> bool {
        lock(&self.lids).contains_key(lid)
    }

    /// Records a pair that the service cannot be told yet, and that is not
    /// used until it is.
    pub fn hold_lid(&self, lid: &str, pn: &str) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO lids(lid, pn, told) VALUES(?1, ?2, 0)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn, told = 0 WHERE told OR pn != excluded.pn",
            [lid, pn],
        )?;
        Ok(())
    }

    pub fn forget_lid(&self, lid: &str) -> Result<()> {
        lock(&self.db).execute("DELETE FROM lids WHERE lid = ?1", [lid])?;
        lock(&self.lids).remove(lid);
        Ok(())
    }

    /// Pairs, as (lid, phone number), that the service was not told.
    pub fn held_lids(&self) -> Result<Vec<(String, String)>> {
        Ok(lock(&self.db)
            .prepare("SELECT lid, pn FROM lids WHERE NOT told ORDER BY rowid")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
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
        for table in BY_CHAT {
            // A row already filed under the new address wins.
            tx.execute(&format!("UPDATE OR IGNORE {table} SET chat = ?2 WHERE chat = ?1"), [from, to])?;
            tx.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [from])?;
        }
        for table in BY_USER {
            tx.execute(&format!("UPDATE OR IGNORE {table} SET user = ?2 WHERE user = ?1"), [from, to])?;
            tx.execute(&format!("DELETE FROM {table} WHERE user = ?1"), [from])?;
        }
        for who in GROUP_PEOPLE {
            tx.execute(&format!("UPDATE groups SET {who} = ?2 WHERE {who} = ?1"), [from, to])?;
        }
        tx.execute(
            "INSERT INTO names(jid, contact, first, business, verified, push, username, about)
             SELECT ?2, contact, first, business, verified, push, username, about FROM names WHERE jid = ?1
             ON CONFLICT(jid) DO UPDATE SET
                 first = CASE WHEN contact IS NULL THEN excluded.first ELSE first END,
                 contact = coalesce(contact, excluded.contact),
                 verified = CASE WHEN business IS NULL THEN excluded.verified ELSE verified END,
                 business = coalesce(business, excluded.business), push = coalesce(push, excluded.push),
                 username = coalesce(username, excluded.username), about = coalesce(about, excluded.about)",
            [from, to],
        )?;
        let old = |c: &str| format!("(SELECT {c} FROM chats WHERE jid = ?1)");
        let newest = CHAT_TIMES.map(|c| {
            let old = old(c);
            format!("{c} = nullif(max(coalesce({c}, -1), coalesce({old}, -1)), -1)")
        });
        // Of a newer time under the old address, and of one of the same time.
        let later = |time: &str| format!("coalesce({}, -1) > coalesce({time}, -1)", old(time));
        let said = CHAT_SAID.map(|(c, time)| {
            let old = old(c);
            format!("{c} = CASE WHEN {} THEN coalesce({old}, {c}) ELSE coalesce({c}, {old}) END", later(time))
        });
        let known = CHAT_FACTS.map(|c| format!("{c} = coalesce({c}, {})", old(c)));
        let (closed, since) = (old("phone_only"), old("phone_only_ts"));
        let flags = [
            format!(
                "phone_only = CASE WHEN {} THEN {closed} WHEN phone_only_ts > coalesce({since}, -1) THEN phone_only
                                   ELSE max(phone_only, {closed}) END",
                later("phone_only_ts")
            ),
            format!("stranger_closed = max(stranger_closed, {})", old("stranger_closed")),
        ];
        let set = newest.into_iter().chain(said).chain(known).chain(flags).collect::<Vec<_>>().join(", ");
        tx.execute(
            &format!("UPDATE chats SET {set} WHERE jid = ?2 AND EXISTS (SELECT 1 FROM chats WHERE jid = ?1)"),
            [from, to],
        )?;
        for table in ["names", "timers", "avatars", "chats", "blocked"] {
            tx.execute(&format!("UPDATE OR IGNORE {table} SET jid = ?2 WHERE jid = ?1"), [from, to])?;
            tx.execute(&format!("DELETE FROM {table} WHERE jid = ?1"), [from])?;
        }
        tx.commit()?;
        Ok(ids)
    }

    // Messages

    /// Records messages and returns whether each one is new. Known ones only
    /// get what they lacked: an older version did not keep it.
    pub fn add(&self, entries: &[Entry]) -> Result<Vec<bool>> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let mut fresh = Vec::with_capacity(entries.len());
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO msgs(chat, id, wire_chat, sender, from_me, ts, unread, proto, ord,
                                            secret, kind, server_id, edited_ts, parent, link)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            // The message a copy stood in for takes its row and leaves it where it is.
            let mut replace = tx.prepare_cached(
                "UPDATE msgs SET wire_chat = ?3, sender = ?4, from_me = ?5, ts = ?6, proto = ?7, secret = ?8, kind = ?9,
                                 server_id = ?10, edited_ts = ?11, parent = ?12, link = ?13
                 WHERE chat = ?1 AND id = ?2 AND kind = 'stand-in' AND NOT gone",
            )?;
            let mut complete = tx.prepare_cached(
                "UPDATE msgs SET proto = coalesce(proto, ?3), secret = coalesce(secret, ?4),
                                 kind = coalesce(kind, ?5), server_id = coalesce(server_id, ?6)
                 WHERE chat = ?1 AND id = ?2 AND NOT gone",
            )?;
            for e in entries {
                let n = st.execute(params![
                    e.chat, e.id, e.wire_chat, e.sender, e.from_me, e.ts, e.unread, e.proto, e.order, e.secret, e.kind,
                    e.server_id, e.edited_ts, e.parent, e.link.map(Link::code)
                ])?;
                if n == 0 && !e.stands_in() {
                    replace.execute(params![
                        e.chat, e.id, e.wire_chat, e.sender, e.from_me, e.ts, e.proto, e.secret, e.kind, e.server_id,
                        e.edited_ts, e.parent, e.link.map(Link::code)
                    ])?;
                    complete.execute(params![e.chat, e.id, e.proto, e.secret, e.kind, e.server_id])?;
                }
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
            secret: r.get(9)?,
            kind: r.get(10)?,
            server_id: r.get(11)?,
            edited_ts: r.get(12)?,
            gone: r.get(13)?,
            parent: r.get(14)?,
            link: r.get::<_, Option<i64>>(15)?.map(Link::of),
            have: r.get(16)?,
        })
    }

    pub fn entry(&self, chat: &str, id: &str) -> Result<Option<Entry>> {
        Ok(lock(&self.db)
            .query_row(
                &format!("SELECT {ENTRY} FROM msgs WHERE chat = ?1 AND id = ?2"),
                [chat, id],
                Self::read_entry,
            )
            .optional()?)
    }

    /// The message itself, to quote it, pass it on or answer it. `None` when
    /// it is unknown, deleted or of a kind that is not kept.
    pub fn message(&self, chat: &str, id: &str) -> Result<Option<wa::Message>> {
        let Some(entry) = self.entry(chat, id)?.filter(|e| !e.gone) else { return Ok(None) };
        match (entry.proto, entry.kind) {
            (Some(proto), _) => codec::message_decode(&proto).map(Some).map_err(|e| anyhow!("stored message: {e}")),
            (None, None) => Err(Refused(texts::TOO_OLD.into()).into()),
            (None, Some(_)) => Ok(None),
        }
    }

    /// The messages of the chat's newest second, up to `most`. Service lines
    /// are none, nor are the parts of another message and what was taken away
    /// from here.
    pub fn newest(&self, chat: &str, most: u32) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs
                 WHERE chat = ?1 AND kind IS NOT 'notice' AND {SHOWN} AND gone != {REMOVED} AND ts >= (
                     SELECT max(ts) / 1000 * 1000 FROM msgs
                     WHERE chat = ?1 AND kind IS NOT 'notice' AND {SHOWN} AND gone != {REMOVED})
                 ORDER BY ts DESC, ord DESC, rowid DESC LIMIT ?2"
            ))?
            .query_map(params![chat, most], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The last messages others wrote in a chat, newest first.
    pub fn last_received(&self, chat: &str, most: u32) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs
                 WHERE chat = ?1 AND NOT from_me AND NOT gone AND proto IS NOT NULL AND kind IS NOT 'notice' AND {SHOWN}
                 ORDER BY ts DESC, ord DESC, rowid DESC LIMIT ?2"
            ))?
            .query_map(params![chat, most], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Files a row of an older version, which did not say what it is, as the
    /// service line it turned out to be.
    pub fn found_line(&self, chat: &str, id: &str) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE msgs SET kind = 'notice' WHERE chat = ?1 AND id = ?2 AND kind IS NULL", [chat, id])?;
        Ok(())
    }

    pub fn has(&self, chat: &str, id: &str) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT 1 FROM msgs WHERE chat = ?1 AND id = ?2", [chat, id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// The oldest message of a chat that the phone knows too: not the lines
    /// made here, nor what was taken away.
    pub fn oldest(&self, chat: &str) -> Result<Option<Entry>> {
        Ok(lock(&self.db)
            .query_row(
                &format!(
                    "SELECT {ENTRY} FROM msgs
                     WHERE chat = ?1 AND {SHOWN} AND gone != {REMOVED} AND id NOT LIKE 'notice-%' AND id NOT LIKE 'call-%'
                       AND kind IS NOT 'notice'
                     ORDER BY ts, ord, rowid LIMIT 1"
                ),
                [chat],
                Self::read_entry,
            )
            .optional()?)
    }

    /// The first message of a chat that was sent at a time or after it, as the
    /// chat shows it.
    pub fn first_since(&self, chat: &str, ts: Timestamp) -> Result<Option<String>> {
        Ok(lock(&self.db)
            .query_row(
                &format!(
                    "SELECT id FROM msgs WHERE chat = ?1 AND ts >= ?2 AND {SHOWN} AND gone != {REMOVED}
                     ORDER BY ts, ord, rowid LIMIT 1"
                ),
                params![chat, ts],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The messages of a chat the user has not read, oldest first.
    pub fn unread(&self, chat: &str) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs WHERE chat = ?1 AND unread = 1 AND NOT gone AND {SHOWN}
                 ORDER BY ts, ord, rowid"
            ))?
            .query_map([chat], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Own messages of a chat that somebody reacted to after `since`, oldest
    /// first.
    pub fn reacted_since(&self, chat: &str, since: Timestamp) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT id FROM msgs m WHERE chat = ?1 AND from_me AND NOT gone AND {SHOWN} AND EXISTS (
                     SELECT 1 FROM reactions r WHERE r.chat = m.chat AND r.id = m.id AND r.sender != ?2 AND r.ts > ?3)
                 ORDER BY ts, ord, rowid"
            ))?
            .query_map(params![chat, ME, since], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The newest messages somebody wrote in each chat, as (chat, id). `from`:
    /// the addresses of that person.
    pub fn written_by(&self, from: &[String], most: u32) -> Result<Vec<(String, String)>> {
        let any = vec!["?"; from.len()].join(", ");
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT chat, id FROM (
                     SELECT chat, id, row_number() OVER (PARTITION BY chat ORDER BY ts DESC, ord DESC) AS place FROM msgs
                     WHERE sender IN ({any}) AND NOT from_me AND NOT gone AND {SHOWN} AND kind IS NOT 'notice')
                 WHERE place <= {most}"
            ))?
            .query_map(rusqlite::params_from_iter(from), |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// What somebody wrote in a chat since a time and is still there, newest
    /// first.
    pub fn written_since(&self, chat: &str, from: &[String], since: Timestamp, most: u32) -> Result<Vec<Entry>> {
        let any = vec!["?"; from.len()].join(", ");
        let chat = chat.to_string();
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs
                 WHERE sender IN ({any}) AND chat = ? AND ts >= {since} AND NOT from_me AND NOT gone AND {SHOWN}
                   AND kind IS NOT 'notice'
                 ORDER BY ts DESC, ord DESC, rowid DESC LIMIT {most}"
            ))?
            .query_map(rusqlite::params_from_iter(from.iter().chain([&chat])), Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The last messages of a chat whose words are here, newest first.
    pub fn last_kept(&self, chat: &str, most: u32) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs
                 WHERE chat = ?1 AND NOT gone AND proto IS NOT NULL AND kind = 'text' AND {SHOWN}
                 ORDER BY ts DESC, ord DESC, rowid DESC LIMIT ?2"
            ))?
            .query_map(params![chat, most], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// When the last message of a chat was sent.
    pub fn last_ts(&self, chat: &str) -> Result<Option<Timestamp>> {
        Ok(lock(&self.db)
            .query_row(&format!("SELECT max(ts) FROM msgs WHERE chat = ?1 AND {SHOWN}"), [chat], |r| r.get(0))?)
    }

    /// Numbers a page of history, oldest first, that has only the order of its
    /// own list. A second can be split between two pages, and the one that
    /// comes later is the older one: its messages go before those the chat has
    /// of that second. Known ones keep their number.
    pub fn place_before(&self, page: &mut [Entry]) -> Result<()> {
        let db = lock(&self.db);
        let mut stored =
            db.prepare_cached(&format!("SELECT id, ord FROM msgs WHERE chat = ?1 AND ts = ?2 AND {SHOWN}"))?;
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
            &format!(
                "SELECT coalesce((SELECT ord FROM msgs WHERE chat = ?1 AND id = ?2),
                                 (SELECT max(ord) + 1 FROM msgs WHERE chat = ?1 AND {SHOWN}), 1)"
            ),
            [chat, id],
            |r| r.get(0),
        )?)
    }

    pub fn set_proto(&self, chat: &str, id: &str, proto: &[u8]) -> Result<()> {
        lock(&self.db).execute("UPDATE msgs SET proto = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, proto])?;
        Ok(())
    }

    /// Files the new form of an edited message. `None` for one that says less
    /// than what is kept.
    pub fn edited(&self, chat: &str, id: &str, proto: Option<&[u8]>, ts: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE msgs SET proto = coalesce(?3, proto), edited_ts = ?4 WHERE chat = ?1 AND id = ?2 AND NOT gone",
            params![chat, id, proto, ts],
        )?;
        Ok(())
    }

    /// Empties a deleted message and its parts. What stays names nothing it
    /// said: the id, who sent it and when, for its place and against a late
    /// copy of it.
    pub fn wipe(&self, chat: &str, id: &str) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE msgs SET proto = NULL, secret = NULL, gone = max(gone, 1)
             WHERE chat = ?1 AND (id = ?2 OR (parent = ?2 AND link != 1))",
            [chat, id],
        )?;
        tx.execute("DELETE FROM reactions WHERE chat = ?1 AND id = ?2", [chat, id])?;
        tx.execute("DELETE FROM pending WHERE chat = ?1 AND target = ?2", [chat, id])?;
        tx.execute("DELETE FROM pins WHERE chat = ?1 AND id = ?2", [chat, id])?;
        tx.commit()?;
        Ok(())
    }

    /// Records who deleted a message for everybody.
    pub fn set_gone_by(&self, chat: &str, id: &str, by: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE msgs SET gone_by = ?3 WHERE chat = ?1 AND id = ?2", [chat, id, by])?;
        Ok(())
    }

    #[cfg(test)]
    pub fn gone_by(&self, chat: &str, id: &str) -> Option<String> {
        let sql = "SELECT gone_by FROM msgs WHERE chat = ?1 AND id = ?2";
        lock(&self.db).query_row(sql, [chat, id], |r| r.get(0)).unwrap()
    }

    pub fn is_gone(&self, chat: &str, id: &str) -> Result<bool> {
        Ok(self.entry(chat, id)?.is_some_and(|e| e.gone))
    }

    /// Takes messages and their parts away from this account. Nothing they
    /// said stays; that they were here does, against a late copy, and so does
    /// a receipt that waits to leave.
    pub fn remove(&self, chat: &str, ids: &[String]) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for id in ids {
            tx.prepare_cached(&format!(
                "UPDATE msgs SET proto = NULL, secret = NULL, have = NULL, gone = {REMOVED},
                                 unread = CASE unread WHEN 1 THEN 0 ELSE unread END
                 WHERE chat = ?1 AND (id = ?2 OR (parent = ?2 AND link != 1))"
            ))?
            .execute([chat, id])?;
            for (table, column) in [("reactions", "id"), ("receipts", "id"), ("pins", "id"), ("pending", "target")] {
                tx.prepare_cached(&format!("DELETE FROM {table} WHERE chat = ?1 AND {column} = ?2"))?
                    .execute([chat, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// What a chat shows, oldest first.
    pub fn listed(&self, chat: &str) -> Result<Vec<Listed>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT id, ts, kind IS 'notice' FROM msgs WHERE chat = ?1 AND {SHOWN} AND gone != {REMOVED}
                 ORDER BY ts, ord, rowid"
            ))?
            .query_map([chat], |r| Ok(Listed { id: r.get(0)?, ts: r.get(1)?, line: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?)
    }

    #[cfg(test)]
    pub fn ids(&self, chat: &str) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT id FROM msgs WHERE chat = ?1")?
            .query_map([chat], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // Parts of a message, and albums

    /// The message an id is shown as: its own, or the one it is a part of.
    pub fn parent_of(&self, chat: &str, id: &str) -> Result<String> {
        let parent = lock(&self.db)
            .query_row(
                "SELECT parent FROM msgs WHERE chat = ?1 AND id = ?2 AND parent IS NOT NULL AND link != 1",
                [chat, id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(parent.unwrap_or_else(|| id.to_string()))
    }

    /// The parts of a message that are not deleted, in the order they came.
    pub fn parts(&self, chat: &str, id: &str) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare_cached(&format!(
                "SELECT {ENTRY} FROM msgs WHERE chat = ?1 AND parent = ?2 AND link != 1 AND NOT gone ORDER BY rowid"
            ))?
            .query_map([chat, id], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// What stands in for messages of a chat that have not come, by their id.
    pub fn stand_ins(&self, chat: &str) -> Result<HashMap<String, Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!("SELECT {ENTRY} FROM msgs WHERE chat = ?1 AND kind = 'stand-in' AND NOT gone"))?
            .query_map([chat], Self::read_entry)?
            .map(|e| e.map(|e| (e.id.clone(), e)))
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The first picture of an album.
    pub fn first_of_album(&self, chat: &str, album: &str) -> Result<Option<String>> {
        Ok(lock(&self.db)
            .query_row(
                "SELECT id FROM msgs WHERE chat = ?1 AND parent = ?2 AND link = 1 AND NOT gone
                 ORDER BY ts, ord, rowid LIMIT 1",
                [chat, album],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Makes a message of its own a part of another one, or with `None` a
    /// part one of its own.
    pub fn set_link(&self, chat: &str, id: &str, of: Option<(&str, Link)>) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE msgs SET parent = ?3, link = ?4 WHERE chat = ?1 AND id = ?2",
            params![chat, id, of.map(|(parent, _)| parent), of.map(|(_, link)| link.code())],
        )?;
        Ok(())
    }

    /// Gives a message what was said about one of its parts: how far it got
    /// and the reactions to it.
    pub fn hand_over(&self, chat: &str, part: &str, to: &str) -> Result<()> {
        let db = lock(&self.db);
        for table in ["reactions", "receipts"] {
            db.execute(&format!("UPDATE OR IGNORE {table} SET id = ?3 WHERE chat = ?1 AND id = ?2"), [chat, part, to])?;
            db.execute(&format!("DELETE FROM {table} WHERE chat = ?1 AND id = ?2"), [chat, part])?;
        }
        Ok(())
    }

    /// Records which copy the file of a message was made of.
    pub fn set_have(&self, chat: &str, id: &str, copy: Option<&str>) -> Result<()> {
        lock(&self.db).execute("UPDATE msgs SET have = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, copy])?;
        Ok(())
    }

    /// Better copies whose message is not here, as (chat, id), of those that
    /// came before `until`.
    pub fn lone_copies(&self, until: Timestamp) -> Result<Vec<(String, String)>> {
        Ok(lock(&self.db)
            .prepare(
                "SELECT c.chat, c.id FROM msgs c LEFT JOIN msgs p ON p.chat = c.chat AND p.id = c.parent
                 WHERE c.link IN (2, 3) AND NOT c.gone AND c.ts <= ?1 AND p.id IS NULL ORDER BY c.ts, c.ord, c.rowid",
            )?
            .query_map([until], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The chats that have messages.
    pub fn chats(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT DISTINCT chat FROM msgs")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The files of a chat that are messages of their own, oldest first.
    pub fn files(&self, chat: &str) -> Result<Vec<Entry>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT {ENTRY} FROM msgs
                 WHERE chat = ?1 AND parent IS NULL AND NOT gone AND proto IS NOT NULL
                   AND (kind IS NULL OR kind = 'media')
                 ORDER BY ts, ord, rowid"
            ))?
            .query_map([chat], Self::read_entry)?
            .collect::<rusqlite::Result<_>>()?)
    }

    // Changes that came before their message

    /// Keeps a change for when its message comes. Of two of a kind by one
    /// person the newer one stays.
    pub fn put_aside(&self, chat: &str, w: &Waiting, now: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO pending(chat, target, kind, sender, ts, proto, since) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(chat, target, kind, sender) DO UPDATE SET ts = excluded.ts, proto = excluded.proto
             WHERE excluded.ts >= ts",
            params![chat, w.target, w.kind, w.sender, w.ts, w.proto, now],
        )?;
        Ok(())
    }

    /// What waits for a message, oldest first. It stays until `waited`.
    pub fn waiting(&self, chat: &str, target: &str) -> Result<Vec<Waiting>> {
        Ok(lock(&self.db)
            .prepare_cached(
                "SELECT target, kind, sender, ts, proto FROM pending WHERE chat = ?1 AND target = ?2
                 ORDER BY ts, rowid",
            )?
            .query_map([chat, target], |r| {
                Ok(Waiting { target: r.get(0)?, kind: r.get(1)?, sender: r.get(2)?, ts: r.get(3)?, proto: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Drops a change that was made, or that nobody may make.
    pub fn waited(&self, chat: &str, w: &Waiting) -> Result<()> {
        lock(&self.db).execute(
            "DELETE FROM pending WHERE chat = ?1 AND target = ?2 AND kind = ?3 AND sender = ?4",
            [chat, &w.target, &w.kind, &w.sender],
        )?;
        Ok(())
    }

    /// Drops changes whose message did not come since `until`.
    pub fn stop_waiting(&self, until: Timestamp) -> Result<()> {
        lock(&self.db).execute("DELETE FROM pending WHERE since < ?1", [until])?;
        Ok(())
    }

    /// Notes that a line stands for a message that could not be read, so that
    /// it goes when its chat is emptied. It stays for as long as that takes.
    pub fn put_line(&self, line: &Entry) -> Result<()> {
        // The other devices are told of it by the addresses it came with.
        let mut key = wa::MessageKey::default();
        (key.remote_jid, key.participant) = (Some(line.wire_chat.clone()), Some(line.sender.clone()));
        key.from_me = Some(line.from_me);
        let waiting = Waiting {
            target: line.id.clone(),
            kind: UNREADABLE.into(),
            sender: String::new(),
            ts: line.ts,
            proto: codec::message_key_to_vec(&key),
        };
        self.put_aside(&line.chat, &waiting, Timestamp::MAX)
    }

    /// The lines of `put_line`, with what is known of their messages.
    pub fn unreadable(&self, chat: &str) -> Result<Vec<Entry>> {
        let db = lock(&self.db);
        let mut st =
            db.prepare("SELECT target, ts, proto FROM pending WHERE chat = ?1 AND kind = ?2 ORDER BY ts, rowid")?;
        let rows = st.query_map([chat, UNREADABLE], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        rows.map(|row| {
            let (id, ts, key) = row?;
            let key = codec::message_key_decode(&key).map_err(|e| anyhow!("stored key: {e}"))?;
            Ok(Entry {
                chat: chat.to_string(),
                id,
                wire_chat: key.remote_jid.unwrap_or_default(),
                sender: key.participant.unwrap_or_default(),
                from_me: key.from_me == Some(true),
                ts,
                ..Entry::default()
            })
        })
        .collect()
    }

    pub fn drop_line(&self, chat: &str, id: &str) -> Result<()> {
        lock(&self.db)
            .execute("DELETE FROM pending WHERE chat = ?1 AND target = ?2 AND kind = ?3", [chat, id, UNREADABLE])?;
        Ok(())
    }

    // Pinned messages

    /// Records a pin that holds until `until`, or its end with `None`.
    pub fn pin(&self, chat: &str, id: &str, by: &str, ts: Timestamp, until: Option<Timestamp>) -> Result<()> {
        let db = lock(&self.db);
        match until {
            Some(until) => db.execute(
                "INSERT OR REPLACE INTO pins(chat, id, by, ts, until) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![chat, id, by, ts, until],
            )?,
            None => db.execute("DELETE FROM pins WHERE chat = ?1 AND id = ?2", [chat, id])?,
        };
        Ok(())
    }

    /// Pins that are over, as (chat, id).
    pub fn ended_pins(&self, now: Timestamp) -> Result<Vec<(String, String)>> {
        Ok(lock(&self.db)
            .prepare("SELECT chat, id FROM pins WHERE until <= ?1")?
            .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    // Sending

    /// What the tries to send one message share: made the first time, and the
    /// same ever after.
    pub fn token(
        &self,
        local: &str,
        chat: &str,
        now: Timestamp,
        make: impl FnOnce() -> (String, [u8; 32]),
    ) -> Result<Token> {
        if let Some(token) = self.known_token(local)? {
            return Ok(token);
        }
        let (id, secret) = make();
        lock(&self.db).execute(
            "INSERT INTO tokens(local_id, chat, id, secret, first_ts) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![local, chat, id, secret, now],
        )?;
        Ok(Token { chat: chat.to_string(), id, secret, acked: false, extra: None })
    }

    pub fn known_token(&self, local: &str) -> Result<Option<Token>> {
        Ok(lock(&self.db)
            .query_row("SELECT chat, id, secret, acked, extra FROM tokens WHERE local_id = ?1", [local], |r| {
                Ok(Token { chat: r.get(0)?, id: r.get(1)?, secret: r.get(2)?, acked: r.get(3)?, extra: r.get(4)? })
            })
            .optional()?)
    }

    /// The local id of a message sent from here, with its token.
    pub fn token_of(&self, id: &str) -> Result<Option<(String, Token)>> {
        let local = lock(&self.db)
            .query_row("SELECT local_id FROM tokens WHERE id = ?1", [id], |r| r.get::<_, String>(0))
            .optional()?;
        match local {
            Some(local) => Ok(self.known_token(&local)?.map(|token| (local, token))),
            None => Ok(None),
        }
    }

    /// The server has the message: nothing that was kept to send it is needed.
    pub fn token_acked(&self, local: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE tokens SET acked = 1, extra = NULL WHERE local_id = ?1", [local])?;
        Ok(())
    }

    /// The server does not have all of it after all: the next try is a real one.
    pub fn token_refused(&self, local: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE tokens SET acked = 0, extra = NULL WHERE local_id = ?1", [local])?;
        Ok(())
    }

    pub fn set_token_extra(&self, local: &str, extra: Option<&str>) -> Result<()> {
        lock(&self.db).execute("UPDATE tokens SET extra = ?2 WHERE local_id = ?1", params![local, extra])?;
        Ok(())
    }

    /// Forgets the tokens made before `until`.
    pub fn drop_tokens(&self, until: Timestamp) -> Result<()> {
        lock(&self.db).execute("DELETE FROM tokens WHERE first_ts < ?1", [until])?;
        Ok(())
    }

    /// What is left of a chat whose messages were taken away goes too: what
    /// waits for others, what sends keep, and where it was in the list, unless
    /// that was said after `ts`, when it was deleted. When it was emptied and
    /// until when it is muted stay, for the day it comes back.
    pub fn delete_chat(&self, chat: &str, ts: Timestamp) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for table in ["pending", "pins", "tokens"].iter().chain(&BY_USER) {
            tx.execute(&format!("DELETE FROM {table} WHERE chat = ?1"), [chat])?;
        }
        for (flag, said) in [("archived", "archive_ts"), ("pinned", "pin_ts"), ("marked_unread", "unread_ts")] {
            let sql = format!("UPDATE chats SET {flag} = 0 WHERE jid = ?1 AND coalesce({said}, 0) <= ?2");
            tx.execute(&sql, params![chat, ts])?;
        }
        tx.commit()?;
        Ok(())
    }

    // Chats

    pub fn chat(&self, chat: &str) -> Result<ChatRow> {
        // Less than zero is off, which is not the same as never said.
        let until = |r: &rusqlite::Row, at: usize| {
            r.get::<_, Option<Timestamp>>(at).map(|until| until.filter(|until| *until >= 0))
        };
        Ok(lock(&self.db)
            .query_row(
                "SELECT sync_jid, history_jid, pin_ts, mute_ts, archive_ts, last_system_ts, phone_only,
                        coalesce(archived, 0), coalesce(pinned, 0), coalesce(marked_unread, 0), muted_until,
                        everyone_until, cleared_ts, unread_ts, starred_cleared_ts, seen_ts, history_end
                 FROM chats WHERE jid = ?1",
                [chat],
                |r| {
                    Ok(ChatRow {
                        sync_jid: r.get(0)?,
                        history_jid: r.get(1)?,
                        pin_ts: r.get(2)?,
                        mute_ts: r.get(3)?,
                        archive_ts: r.get(4)?,
                        last_system_ts: r.get(5)?,
                        phone_only: r.get(6)?,
                        archived: r.get(7)?,
                        pinned: r.get(8)?,
                        marked_unread: r.get(9)?,
                        muted_until: until(r, 10)?,
                        everyone_until: until(r, 11)?,
                        cleared_ts: r.get(12)?,
                        unread_ts: r.get(13)?,
                        starred_cleared_ts: r.get(14)?,
                        seen_ts: r.get(15)?,
                        history_end: {
                            let word: Option<String> = r.get(16)?;
                            ENDS.iter().find(|(_, known)| Some(*known) == word.as_deref()).map(|(end, _)| *end)
                        },
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Sets one column of a chat, whose row is made when there is none.
    fn set_chat(&self, chat: &str, column: &str, value: impl rusqlite::ToSql) -> Result<()> {
        lock(&self.db).execute(
            &format!(
                "INSERT INTO chats(jid, {column}) VALUES(?1, ?2) ON CONFLICT(jid) DO UPDATE SET {column} = excluded.{column}"
            ),
            params![chat, value],
        )?;
        Ok(())
    }

    pub fn set_flag(&self, chat: &str, what: Flag, on: bool) -> Result<()> {
        let column = match what {
            Flag::Archived => "archived",
            Flag::Pinned => "pinned",
            Flag::MarkedUnread => "marked_unread",
            Flag::PhoneOnly => "phone_only",
        };
        self.set_chat(chat, column, on)
    }

    pub fn set_until(&self, chat: &str, what: Until, until: Option<Timestamp>) -> Result<()> {
        let column = match what {
            Until::Muted => "muted_until",
            Until::EveryoneMuted => "everyone_until",
        };
        self.set_chat(chat, column, until.unwrap_or(-1))
    }

    /// Records that a chat was emptied up to a time, with its starred messages
    /// or without them. It never moves back.
    pub fn set_cleared(&self, chat: &str, until: Timestamp, keep_starred: bool) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(jid, cleared_ts, starred_cleared_ts) VALUES(?1, ?2, ?3)
             ON CONFLICT(jid) DO UPDATE SET
                 cleared_ts = max(coalesce(cleared_ts, ?2), ?2),
                 starred_cleared_ts = coalesce(max(starred_cleared_ts, ?3), starred_cleared_ts, ?3)",
            params![chat, until, (!keep_starred).then_some(until)],
        )?;
        Ok(())
    }

    /// The chats that are pinned on the account's devices, the last one first.
    pub fn pinned_chats(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT jid FROM chats WHERE pinned ORDER BY coalesce(pin_ts, 0) DESC, jid")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Records what the phone said of the older messages of a chat.
    pub fn set_history_end(&self, chat: &str, end: HistoryEnd) -> Result<()> {
        self.set_chat(chat, "history_end", ENDS.iter().find(|(known, _)| *known == end).map(|(_, word)| *word))
    }

    /// Records when the user read a chat. It never moves back.
    pub fn seen(&self, chat: &str, ts: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO chats(jid, seen_ts) VALUES(?1, ?2)
             ON CONFLICT(jid) DO UPDATE SET seen_ts = max(coalesce(seen_ts, ?2), ?2)",
            params![chat, ts],
        )?;
        Ok(())
    }

    /// Records the address the phone used for a chat in its settings.
    pub fn saw_sync_jid(&self, chat: &str, address: &str) -> Result<()> {
        self.set_chat(chat, "sync_jid", address)
    }

    /// Records the address the phone's history has a chat under.
    pub fn saw_history_jid(&self, chat: &str, address: &str) -> Result<()> {
        self.set_chat(chat, "history_jid", address)
    }

    /// Records when something of the chat last happened. Older news, which a
    /// full sync repeats, does not move it back; returns whether this is none.
    pub fn saw_change(&self, chat: &str, what: Dated, ts: Timestamp) -> Result<bool> {
        let column = match what {
            Dated::Pin => "pin_ts",
            Dated::Mute => "mute_ts",
            Dated::Archive => "archive_ts",
            Dated::Unread => "unread_ts",
            Dated::PhoneOnly => "phone_only_ts",
            Dated::ServiceLine => "last_system_ts",
        };
        let moved = lock(&self.db).execute(
            &format!(
                "INSERT INTO chats(jid, {column}) VALUES(?1, ?2)
                 ON CONFLICT(jid) DO UPDATE SET {column} = ?2 WHERE ?2 >= coalesce({column}, 0)"
            ),
            params![chat, ts],
        )?;
        Ok(moved > 0)
    }

    // People I blocked

    pub fn is_blocked(&self, person: &str) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT 1 FROM blocked WHERE jid = ?1", [person], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn set_blocked(&self, person: &str, blocked: bool) -> Result<()> {
        let sql = if blocked {
            "INSERT OR IGNORE INTO blocked(jid) VALUES(?1)"
        } else {
            "DELETE FROM blocked WHERE jid = ?1"
        };
        lock(&self.db).execute(sql, [person])?;
        Ok(())
    }

    /// Takes the list of the network for ours and returns whom that changes.
    pub fn replace_blocked(&self, people: &[String]) -> Result<Vec<String>> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let before = tx
            .prepare("SELECT jid FROM blocked ORDER BY jid")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        tx.execute("DELETE FROM blocked", [])?;
        for person in people {
            tx.execute("INSERT OR IGNORE INTO blocked(jid) VALUES(?1)", [person])?;
        }
        tx.commit()?;
        let freed = before.iter().filter(|p| !people.contains(p)).cloned();
        let news = people.iter().filter(|p| !before.contains(p)).cloned();
        Ok(freed.chain(news).collect())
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

    /// Leaves a chat to the account's phone, as WhatsApp does with some.
    #[cfg(test)]
    pub fn close_chat(&self, chat: &str) {
        self.set_flag(chat, Flag::PhoneOnly, true).unwrap();
    }

    /// Marks one message as unread, or as nothing the user has to read.
    pub fn set_unread(&self, chat: &str, id: &str, unread: bool) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE msgs SET unread = ?3 WHERE chat = ?1 AND id = ?2", params![chat, id, unread])?;
        Ok(())
    }

    /// Drops the receipts that wait to leave, of one chat or of all of them.
    pub fn forget_receipts(&self, chat: Option<&str>) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE msgs SET unread = 0 WHERE unread = ?2 AND (?1 IS NULL OR chat = ?1)",
            params![chat, RECEIPT_PENDING],
        )?;
        Ok(())
    }

    pub fn unread_count(&self, chat: &str) -> Result<u32> {
        let count = format!("SELECT count(*) FROM msgs WHERE chat = ?1 AND unread = 1 AND {SHOWN}");
        Ok(lock(&self.db).query_row(&count, [chat], |r| r.get(0))?)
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

    /// Sets or, with an empty emoji, removes one person's reaction. `ts`: when
    /// it was given, where that is known.
    pub fn react(&self, chat: &str, id: &str, sender: &str, emoji: &str, ts: Option<Timestamp>) -> Result<()> {
        let db = lock(&self.db);
        if emoji.is_empty() {
            db.execute("DELETE FROM reactions WHERE chat = ?1 AND id = ?2 AND sender = ?3", [chat, id, sender])?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO reactions(chat, id, sender, emoji, ts) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![chat, id, sender, emoji, ts],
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
        if [contact, push].into_iter().flatten().all(|name| clean(name).is_none()) {
            return Ok(false);
        }
        self.change_names(jid, |names| {
            names.contact = contact.and_then(clean).or(names.contact.take());
            names.push = push.and_then(clean).or(names.push.take());
        })
    }

    /// Changes what is known of a person and returns whether that is news.
    pub fn change_names(&self, jid: &str, change: impl FnOnce(&mut Names)) -> Result<bool> {
        let db = lock(&self.db);
        let before = Self::read_names(&db, jid)?;
        let mut now = before.clone();
        change(&mut now);
        if now == before {
            return Ok(false);
        }
        db.execute(
            "INSERT INTO names(jid, contact, first, business, verified, push, username, about)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(jid) DO UPDATE SET contact = ?2, first = ?3, business = ?4, verified = ?5, push = ?6,
                                            username = ?7, about = ?8",
            params![jid, now.contact, now.first, now.business, now.verified, now.push, now.username, now.about],
        )?;
        Ok(true)
    }

    pub fn names(&self, jid: &str) -> Result<Names> {
        Self::read_names(&lock(&self.db), jid)
    }

    fn read_names(db: &Connection, jid: &str) -> Result<Names> {
        Ok(db
            .query_row(&format!("SELECT {NAMES} FROM names WHERE jid = ?1"), [jid], |r| Self::read_name(r, 0))
            .optional()?
            .unwrap_or_default())
    }

    fn read_name(r: &rusqlite::Row, at: usize) -> rusqlite::Result<Names> {
        Ok(Names {
            contact: r.get(at)?,
            first: r.get(at + 1)?,
            business: r.get(at + 2)?,
            verified: r.get::<_, Option<bool>>(at + 3)? == Some(true),
            push: r.get(at + 4)?,
            username: r.get(at + 5)?,
            about: r.get(at + 6)?,
        })
    }

    /// Everybody whose name is here, by their address.
    pub fn people(&self) -> Result<Vec<(String, Names)>> {
        Ok(lock(&self.db)
            .prepare(&format!("SELECT jid, {NAMES} FROM names ORDER BY jid"))?
            .query_map([], |r| Ok((r.get(0)?, Self::read_name(r, 1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_group(&self, jid: &str, subject: Option<&str>, size: Option<u32>) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO groups(jid, subject, size) VALUES(?1, ?2, ?3)
             ON CONFLICT(jid) DO UPDATE SET subject = coalesce(?2, subject), size = coalesce(?3, size)",
            params![jid, subject.filter(|s| !s.is_empty()), size],
        )?;
        Ok(())
    }

    /// Records whether a group knows its members by lid.
    pub fn set_addressing(&self, jid: &str, lids: bool) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO groups(jid, lids) VALUES(?1, ?2) ON CONFLICT(jid) DO UPDATE SET lids = ?2",
            params![jid, lids],
        )?;
        Ok(())
    }

    /// Whether a group knows its members by lid, where that is known.
    pub fn addressing(&self, jid: &str) -> Result<Option<bool>> {
        let known = lock(&self.db).query_row("SELECT lids FROM groups WHERE jid = ?1", [jid], |r| r.get(0));
        Ok(known.optional()?.flatten())
    }

    /// The lid of a person known by their number.
    pub fn lid_of(&self, pn: &str) -> Option<String> {
        lock(&self.lids).iter().find(|(_, known)| *known == pn).map(|(lid, _)| lid.clone())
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

    /// What is known of a group apart from its name and size.
    pub fn group_row(&self, jid: &str) -> Result<GroupRow> {
        Self::read_group(&lock(&self.db), jid)
    }

    fn read_group(db: &Connection, jid: &str) -> Result<GroupRow> {
        Ok(db
            .query_row(
                "SELECT standing, role, locked, announce, approval, all_add, admin_reports, parent, community,
                        announcements, ended, description, description_id, description_by, description_ts, creator,
                        created, link_mode, history_mode, history_for_new, no_many_forwards, limited_sharing, general,
                        hidden, link
                 FROM groups WHERE jid = ?1",
                [jid],
                |r| {
                    Ok(GroupRow {
                        standing: numbered(&STANDINGS, r.get(0)?),
                        role: numbered(&ROLES, r.get(1)?),
                        locked: r.get(2)?,
                        announce: r.get(3)?,
                        approval: r.get(4)?,
                        all_add: r.get(5)?,
                        admin_reports: r.get(6)?,
                        parent: r.get(7)?,
                        community: r.get(8)?,
                        announcements: r.get(9)?,
                        ended: r.get(10)?,
                        description: r.get(11)?,
                        description_id: r.get(12)?,
                        description_by: r.get(13)?,
                        description_ts: r.get(14)?,
                        creator: r.get(15)?,
                        created: r.get(16)?,
                        all_link: r.get(17)?,
                        all_share: r.get(18)?,
                        history_for_new: r.get(19)?,
                        no_many_forwards: r.get(20)?,
                        limited_sharing: r.get(21)?,
                        general: r.get(22)?,
                        hidden: r.get(23)?,
                        link: r.get(24)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Changes what is known of a group and returns whether that is news.
    pub fn change_group(&self, jid: &str, change: impl FnOnce(&mut GroupRow)) -> Result<bool> {
        let db = lock(&self.db);
        let before = Self::read_group(&db, jid)?;
        let mut now = before.clone();
        change(&mut now);
        if now == before {
            return Ok(false);
        }
        let (standing, role) = (number(&STANDINGS, now.standing), number(&ROLES, now.role));
        db.execute(
            "INSERT INTO groups(jid, standing, role, locked, announce, approval, all_add, admin_reports, parent,
                                community, announcements, ended, description, description_id, description_by,
                                description_ts, creator, created, link_mode, history_mode, history_for_new,
                                no_many_forwards, limited_sharing, general, hidden, link)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26)
             ON CONFLICT(jid) DO UPDATE SET
                 standing = ?2, role = ?3, locked = ?4, announce = ?5, approval = ?6, all_add = ?7, admin_reports = ?8,
                 parent = ?9, community = ?10, announcements = ?11, ended = ?12, description = ?13,
                 description_id = ?14, description_by = ?15, description_ts = ?16, creator = ?17, created = ?18,
                 link_mode = ?19, history_mode = ?20, history_for_new = ?21, no_many_forwards = ?22,
                 limited_sharing = ?23, general = ?24, hidden = ?25, link = ?26",
            params![
                jid, standing, role, now.locked, now.announce, now.approval, now.all_add, now.admin_reports, now.parent,
                now.community, now.announcements, now.ended, now.description, now.description_id, now.description_by,
                now.description_ts, now.creator, now.created, now.all_link, now.all_share, now.history_for_new,
                now.no_many_forwards, now.limited_sharing, now.general, now.hidden, now.link
            ],
        )?;
        Ok(true)
    }

    /// When all of a group was last asked for.
    pub fn group_checked(&self, jid: &str) -> Result<Option<Timestamp>> {
        let known = lock(&self.db).query_row("SELECT checked FROM groups WHERE jid = ?1", [jid], |r| r.get(0));
        Ok(known.optional()?.flatten())
    }

    pub fn set_group_checked(&self, jid: &str, now: Timestamp) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO groups(jid, checked) VALUES(?1, ?2) ON CONFLICT(jid) DO UPDATE SET checked = ?2",
            params![jid, now],
        )?;
        Ok(())
    }


    // Members

    /// Files the people of a group. `whole`: nobody else is in it. What the
    /// list does not say of somebody who was there stays.
    pub fn set_members(&self, chat: &str, members: &[MemberRow], whole: bool) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        if whole {
            let kept: Vec<&str> = members.iter().map(|m| m.user.as_str()).collect();
            let before = tx
                .prepare("SELECT user FROM members WHERE chat = ?1")?
                .query_map([chat], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            for gone in before.iter().filter(|user| !kept.contains(&user.as_str())) {
                tx.execute("DELETE FROM members WHERE chat = ?1 AND user = ?2", [chat, gone])?;
            }
        }
        for m in members {
            tx.prepare_cached(
                "INSERT INTO members(chat, user, lid, role, tag, joined_ts) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(chat, user) DO UPDATE SET lid = coalesce(?3, lid), role = ?4, tag = coalesce(?5, tag),
                                                       joined_ts = coalesce(?6, joined_ts)",
            )?
            .execute(params![chat, m.user, m.lid, number(&ROLES, Some(m.role)).unwrap_or(0), m.tag, m.joined])?;
            // Whoever is in it did not leave, and has no invitation to answer.
            for table in ["past_members", "invites"] {
                tx.prepare_cached(&format!("DELETE FROM {table} WHERE chat = ?1 AND user = ?2"))?
                    .execute([chat, &m.user])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Takes people out of a group and remembers for a while that they were
    /// in it.
    pub fn drop_members(&self, chat: &str, users: &[String], reason: &str, ts: Timestamp) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        for user in users {
            tx.execute("DELETE FROM members WHERE chat = ?1 AND user = ?2", [chat, user])?;
            tx.execute(
                "INSERT OR REPLACE INTO past_members(chat, user, reason, ts) VALUES(?1, ?2, ?3, ?4)",
                params![chat, user, reason, ts],
            )?;
        }
        tx.execute("DELETE FROM past_members WHERE ts < ?1", [ts - PAST_LASTS])?;
        tx.commit()?;
        Ok(())
    }

    /// Changes what somebody is in a group. Nobody becomes a member by it.
    pub fn set_role(&self, chat: &str, user: &str, role: MemberRole) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE members SET role = ?3 WHERE chat = ?1 AND user = ?2",
            params![chat, user, number(&ROLES, Some(role)).unwrap_or(0)],
        )?;
        Ok(())
    }

    /// The same for what they are called there; `None` takes it away. Returns
    /// whether that is news.
    pub fn set_tag(&self, chat: &str, user: &str, tag: Option<&str>) -> Result<bool> {
        let changed = lock(&self.db).execute(
            "UPDATE members SET tag = ?3 WHERE chat = ?1 AND user = ?2 AND tag IS NOT ?3",
            params![chat, user, tag],
        )?;
        Ok(changed > 0)
    }

    fn read_member(r: &rusqlite::Row) -> rusqlite::Result<MemberRow> {
        Ok(MemberRow {
            user: r.get(0)?,
            lid: r.get(1)?,
            role: numbered(&ROLES, r.get(2)?).unwrap_or_default(),
            tag: r.get(3)?,
            joined: r.get(4)?,
        })
    }

    pub fn members(&self, chat: &str) -> Result<Vec<MemberRow>> {
        Ok(lock(&self.db)
            .prepare_cached("SELECT user, lid, role, tag, joined_ts FROM members WHERE chat = ?1 ORDER BY user")?
            .query_map([chat], Self::read_member)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn member(&self, chat: &str, user: &str) -> Result<Option<MemberRow>> {
        Ok(lock(&self.db)
            .prepare_cached("SELECT user, lid, role, tag, joined_ts FROM members WHERE chat = ?1 AND user = ?2")?
            .query_row([chat, user], Self::read_member)
            .optional()?)
    }

    /// Who left a group, as (person, why).
    #[cfg(test)]
    pub fn past_members(&self, chat: &str) -> Vec<(String, String)> {
        let db = lock(&self.db);
        let mut st = db.prepare("SELECT user, reason FROM past_members WHERE chat = ?1 ORDER BY user").unwrap();
        st.query_map([chat], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    // Invitations to a group

    /// Keeps what an invitation for one person needs.
    pub fn set_invitation(&self, chat: &str, invitation: &Invitation) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR REPLACE INTO invites(chat, user, code, expires) VALUES(?1, ?2, ?3, ?4)",
            params![chat, invitation.user, invitation.code, invitation.expires],
        )?;
        Ok(())
    }

    /// The invitations to a group that still hold.
    pub fn invitations(&self, chat: &str, now: Timestamp) -> Result<Vec<Invitation>> {
        Ok(lock(&self.db)
            .prepare("SELECT user, code, expires FROM invites WHERE chat = ?1 AND expires > ?2 ORDER BY user")?
            .query_map(params![chat, now], |r| {
                Ok(Invitation { user: r.get(0)?, code: r.get(1)?, expires: r.get(2)? })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn drop_invitation(&self, chat: &str, user: &str) -> Result<()> {
        lock(&self.db).execute("DELETE FROM invites WHERE chat = ?1 AND user = ?2", [chat, user])?;
        Ok(())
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

    /// Chats whose picture, member count or my place in them was never fetched,
    /// newest first.
    pub fn not_looked_up(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare(&format!(
                "SELECT chat FROM msgs
                 WHERE gone != {REMOVED} AND (chat NOT IN (SELECT jid FROM avatars)
                    OR chat IN (SELECT jid FROM groups WHERE size IS NULL OR (role IS NULL AND standing IS NULL)))
                 GROUP BY chat ORDER BY max(ts) DESC"
            ))?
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
        // The star of a copy the sticker sync made comes back from the phone
        // like any other. It says nothing about what the user likes.
        let favorite = r.favorite && (known.favorite || !known.copy);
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
                 old_star = old_star AND NOT excluded.favorite,
                 used_ts = max(used_ts, excluded.used_ts), path = coalesce(excluded.path, path), keywords = excluded.keywords",
            params![r.hash, r.proto, favorite, r.used_ts, r.path, keywords.join("\n")],
        )?;
        Ok((favorite && !known.favorite) || r.used_ts > known.used_ts || keywords.len() > known.keywords.len())
    }

    /// Whether a file is that of a sticker the user keeps.
    pub fn is_file_of_sticker(&self, path: &str) -> Result<bool> {
        Ok(lock(&self.db)
            .query_row("SELECT 1 FROM stickers WHERE path = ?1 AND (favorite OR copy)", [path], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn sticker(&self, hash: &str) -> Result<Option<Record>> {
        Ok(lock(&self.db)
            .query_row("SELECT hash, proto, favorite, used_ts, path, keywords, copy FROM stickers WHERE hash = ?1", [hash], |r| {
                Ok(Record {
                    hash: r.get(0)?,
                    proto: r.get(1)?,
                    favorite: r.get(2)?,
                    used_ts: r.get(3)?,
                    path: r.get(4)?,
                    keywords: r.get::<_, String>(5)?.lines().map(str::to_string).collect(),
                    copy: r.get(6)?,
                })
            })
            .optional()?)
    }

    pub fn set_sticker_path(&self, hash: &str, path: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET path = ?2, tries = 0 WHERE hash = ?1", [hash, path])?;
        Ok(())
    }

    /// Counts a sticker as not here yet, so that it comes when the user wants
    /// those of the account in the library. One WhatsApp does not know has
    /// only its file.
    pub fn hold_sticker(&self, hash: &str) -> Result<()> {
        lock(&self.db).execute("UPDATE stickers SET path = NULL, tries = 0 WHERE hash = ?1 AND proto != x''", [hash])?;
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
        // A copy of the sticker sync keeps the star it has on the server.
        let n = lock(&self.db).execute(
            "UPDATE stickers SET favorite = ?2, old_star = 0,
                                 unsent = CASE WHEN ?3 AND copy AND NOT ?2 THEN unsent ELSE ?3 END
             WHERE hash = ?1",
            params![hash, favorite, unsent],
        )?;
        Ok(n > 0)
    }

    /// Marks a known sticker as a copy made by the sticker sync, or takes the
    /// mark away. The server only hears of it when that changes the star,
    /// which a favourite keeps. Returns whether the sticker is known.
    pub fn copy_sticker(&self, hash: &str, copy: bool) -> Result<bool> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        if !copy {
            // Version 0.1.0 took its copies for favourites. A star that is
            // still the one it left is the copy the sync asks back; one set
            // since, here or on the phone, is the user's.
            tx.execute("UPDATE stickers SET favorite = 0, copy = 1 WHERE hash = ?1 AND old_star AND NOT copy", [hash])?;
        }
        let n = tx.execute(
            "UPDATE stickers SET copy = ?2, old_star = 0,
                                 unsent = CASE WHEN favorite OR copy = ?2 THEN unsent ELSE 1 END
             WHERE hash = ?1",
            params![hash, copy],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// The star went away on the phone, whoever had set it.
    pub fn unstarred(&self, hash: &str) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET favorite = 0, copy = 0, old_star = 0, unsent = 0 WHERE hash = ?1", [hash])?;
        Ok(())
    }

    /// Stars a file WhatsApp has never seen, for the user or as a `copy` of
    /// the sticker sync. Its keys come with the upload.
    pub fn star_unknown_sticker(&self, hash: &str, path: &str, copy: bool) -> Result<()> {
        lock(&self.db).execute(
            "INSERT OR IGNORE INTO stickers(hash, proto, favorite, copy, path, unsent) VALUES(?1, x'', ?2, ?3, ?4, 1)",
            params![hash, !copy, copy, path],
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
    pub fn star_sent(&self, hash: &str, starred: bool) -> Result<()> {
        lock(&self.db).execute(
            "UPDATE stickers SET unsent = 0 WHERE hash = ?1 AND (favorite OR copy) = ?2",
            params![hash, starred],
        )?;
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

    pub fn undo(&self, what: &str) -> Result<()> {
        lock(&self.db).execute("DELETE FROM done WHERE what = ?1", [what])?;
        Ok(())
    }

    /// When something that must not be done too often was last done.
    pub fn last_time(&self, what: &str) -> Result<Option<Timestamp>> {
        Ok(lock(&self.db).query_row("SELECT ts FROM times WHERE what = ?1", [what], |r| r.get(0)).optional()?)
    }

    pub fn set_last_time(&self, what: &str, ts: Timestamp) -> Result<()> {
        lock(&self.db).execute("INSERT OR REPLACE INTO times(what, ts) VALUES(?1, ?2)", params![what, ts])?;
        Ok(())
    }

    /// Stickers sent some time, the last one first.
    pub fn recent_stickers(&self) -> Result<Vec<String>> {
        Ok(lock(&self.db)
            .prepare("SELECT hash FROM stickers WHERE used_ts > 0 ORDER BY used_ts DESC")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Takes a sticker off the recents unless it was used after `until`.
    pub fn forget_sticker_use(&self, hash: &str, until: Timestamp) -> Result<()> {
        lock(&self.db)
            .execute("UPDATE stickers SET used_ts = 0 WHERE hash = ?1 AND used_ts <= ?2", params![hash, until])?;
        Ok(())
    }
}

/// A name with something in it. Some programs send a dash for none.
pub fn clean(name: &str) -> Option<String> {
    Some(name.trim()).filter(|name| !name.is_empty() && *name != "-").map(str::to_string)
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
    use whatsapp_rust::prelude::MessageBuilderExt;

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

    /// Columns of a table, by name.
    fn columns(db: &Connection, table: &str) -> Vec<String> {
        let mut st = db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')")).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    fn version(db: &Connection) -> usize {
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap() as usize
    }

    #[test]
    fn ladder_runs_once() {
        let s = SideStore::in_memory();
        let mut db = s.db.into_inner().unwrap();
        assert_eq!((version(&db), climb(&mut db, STEPS).unwrap()), (STEPS.len(), 0));
        // Opened again, there is nothing to do and nothing is said twice.
        let before = columns(&db, "msgs");
        let s = SideStore::with(db).unwrap();
        let mut db = s.db.into_inner().unwrap();
        assert_eq!((version(&db), columns(&db, "msgs")), (STEPS.len(), before));

        // A step that finds its column there already does the rest.
        let more = [STEPS, &["ALTER TABLE msgs ADD COLUMN kind TEXT; ALTER TABLE msgs ADD COLUMN extra TEXT"]].concat();
        assert_eq!(climb(&mut db, &more).unwrap(), 1);
        assert!(columns(&db, "msgs").contains(&"extra".to_string()));
        // An older version leaves a newer store as it is.
        assert_eq!(climb(&mut db, STEPS).unwrap(), 0);
        assert_eq!(version(&db), more.len());
        // One that fails leaves nothing behind.
        let broken = [&more[..], &["ALTER TABLE msgs ADD COLUMN half TEXT; NOT A STATEMENT"]].concat();
        assert!(climb(&mut db, &broken).is_err());
        assert!(!columns(&db, "msgs").contains(&"half".to_string()));
        assert_eq!(version(&db), more.len());
    }

    #[test]
    fn a_store_of_the_version_before_gets_parts_and_tokens() {
        let mut old = Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut old, &STEPS[..1]).unwrap(), 1);
        old.execute_batch(
            "INSERT INTO msgs(chat, id, wire_chat, sender, from_me, ts, unread) VALUES('c', '1', 'w', 'a', 0, 10, 1);
             INSERT INTO lids VALUES('9@lid', '34@s.whatsapp.net');
             INSERT INTO groups VALUES('g', 'Us', 3);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        assert_eq!(version(&lock(&s.db)), STEPS.len());
        let kept = s.entry("c", "1").unwrap().unwrap();
        assert!(kept.unread && kept.parent.is_none() && kept.link.is_none() && kept.have.is_none());
        assert_eq!(s.parent_of("c", "1").unwrap(), "1");
        // The service knows of this pair since long ago.
        assert_eq!(s.canonical("9@lid"), "34@s.whatsapp.net");
        // How a group names its members is not known until somebody asks.
        assert_eq!(s.addressing("g").unwrap(), None);
        s.set_addressing("g", true).unwrap();
        assert_eq!(s.addressing("g").unwrap(), Some(true));
        assert!(s.known_token("local-1").unwrap().is_none());
    }

    #[test]
    fn a_store_of_the_version_before_keeps_its_names() {
        let mut old = Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut old, &STEPS[..3]).unwrap(), 3);
        old.execute_batch(
            "INSERT INTO names(jid, contact, push) VALUES('a', 'Ana López', 'Ana'), ('b', NULL, 'Bea');
             INSERT INTO groups(jid, subject, size, role) VALUES('g', 'Us', 3, 1);
             INSERT INTO reactions(chat, id, sender, emoji) VALUES('g', '1', 'a', '👍');
             INSERT INTO chats(jid, history_end) VALUES('g', NULL);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        assert_eq!(version(&lock(&s.db)), 4);
        let shown = |who: &str| s.names(who).unwrap().shown();
        assert_eq!((shown("a").as_deref(), shown("b").as_deref(), shown("c")), (Some("Ana López"), Some("~Bea"), None));
        // Who is in it has to be asked for.
        assert_eq!((s.members("g").unwrap(), s.group_checked("g").unwrap()), (Vec::new(), None));
        assert_eq!(s.group_row("g").unwrap(), GroupRow { role: Some(MemberRole::Admin), ..GroupRow::default() });
        assert_eq!((s.reactions("g", "1").unwrap().len(), s.chat("g").unwrap().history_end), (1, None));
    }

    #[test]
    fn a_person_with_two_addresses_is_one_member() {
        let s = SideStore::in_memory();
        let row = |user: &str| MemberRow { user: user.into(), ..MemberRow::default() };
        s.set_members("g", &[row("9@lid"), row("b")], true).unwrap();
        s.set_members("h", &[row("9@lid"), MemberRow { tag: Some("Boss".into()), ..row("34") }], true).unwrap();
        s.set_invitation("i", &Invitation { user: "9@lid".into(), code: "x".into(), expires: 9 }).unwrap();
        s.change_names("9@lid", |n| (n.business, n.verified) = (Some("Ana's".into()), true)).unwrap();
        s.set_names("34", None, Some("Ana")).unwrap();
        s.rename_chat("9@lid", "34").unwrap();
        let of = |chat: &str| s.members(chat).unwrap().into_iter().map(|m| (m.user, m.tag)).collect::<Vec<_>>();
        assert_eq!(of("g"), [("34".to_string(), None), ("b".to_string(), None)]);
        assert_eq!(of("h"), [("34".to_string(), Some("Boss".to_string()))]);
        assert_eq!(s.invitations("i", 5).unwrap()[0].user, "34");
        // One that is over is none.
        assert!(s.invitations("i", 9).unwrap().is_empty());
        let names = s.names("34").unwrap();
        assert_eq!((names.shown().as_deref(), names.verified, names.push.as_deref()), (Some("Ana's"), true, Some("Ana")));

        // They go with their chat.
        s.drop_members("h", &["34".into()], "left", 5).unwrap();
        assert_eq!(s.past_members("h"), [("34".to_string(), "left".to_string())]);
        for chat in ["g", "h", "i"] {
            s.delete_chat(chat, 9).unwrap();
        }
        assert!(s.members("g").unwrap().is_empty() && s.past_members("h").is_empty());
        assert!(s.invitations("i", 5).unwrap().is_empty());
    }

    #[test]
    fn a_store_of_the_version_before_does_not_know_the_chats() {
        let mut old = Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        assert_eq!(climb(&mut old, &STEPS[..2]).unwrap(), 2);
        old.execute_batch(
            "INSERT INTO chats(jid, pin_ts, phone_only) VALUES('c', 7, 1);
             INSERT INTO groups(jid, subject, size, lids) VALUES('g', 'Us', 3, 1);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        assert_eq!(version(&lock(&s.db)), STEPS.len());
        let row = ChatRow { pin_ts: Some(7), phone_only: true, ..ChatRow::default() };
        assert_eq!(s.chat("c").unwrap(), row);
        assert_eq!((s.group_row("g").unwrap(), s.addressing("g").unwrap()), (GroupRow::default(), Some(true)));
        assert!(!s.is_blocked("c").unwrap());
        // What was only told to the service is taken from there, and the rest
        // is asked for again. A new account has nothing of either.
        assert!(!s.is_done(CHATS_KNOWN).unwrap() && !s.is_done(CHATS_REPLAYED).unwrap());
        let new = SideStore::in_memory();
        assert!(new.is_done(CHATS_KNOWN).unwrap() && new.is_done(CHATS_REPLAYED).unwrap());
    }

    #[test]
    fn ladder_keeps_rows() {
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch(
            "INSERT INTO msgs(chat, id, wire_chat, sender, from_me, ts, proto) VALUES('c', '1', 'w', 'a', 0, 10, x'0A');
             INSERT INTO stickers(hash, proto, favorite) VALUES('s', x'01', 1);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        let row = s.entry("c", "1").unwrap().unwrap();
        assert_eq!((row.wire_chat.as_str(), row.ts, row.proto.as_deref()), ("w", 10, Some(&[10u8][..])));
        assert_eq!((row.kind, row.secret, row.server_id, row.gone), (None, None, None, false));
        let sticker = s.sticker("s").unwrap().unwrap();
        assert!(sticker.favorite && !sticker.copy);
        // It was linked by an older version, so its settings came long ago.
        assert!(s.is_done(APP_STATE).unwrap());
        assert!(!SideStore::in_memory().is_done(APP_STATE).unwrap());
    }

    #[test]
    fn only_a_star_of_an_older_version_goes_with_its_copy() {
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch(
            "INSERT INTO stickers(hash, proto, favorite) VALUES
                 ('left', x'01', 1), ('here', x'01', 1), ('phone', x'01', 1), ('again', x'01', 1), ('copied', x'01', 1),
                 ('gone', x'01', 1), ('used', x'01', 0);",
        )
        .unwrap();
        let s = SideStore::with(old).unwrap();
        let state = |hash: &str| {
            let r = s.sticker(hash).unwrap().unwrap();
            (r.favorite, r.copy, s.sticker_unsent(hash).unwrap())
        };
        let starred = |hash: &str| Record { hash: hash.into(), proto: vec![1], favorite: true, ..Record::default() };
        // It may have been a copy: the sync asks for it back and gets it.
        s.copy_sticker("left", false).unwrap();
        assert_eq!(state("left"), (false, false, true));
        // Starred since, here or there, it is the user's.
        s.star_sticker("here", true, false).unwrap();
        s.note_sticker(&starred("phone")).unwrap();
        s.unstarred("again").unwrap();
        s.note_sticker(&starred("again")).unwrap();
        for hash in ["here", "phone", "again"] {
            s.copy_sticker(hash, false).unwrap();
            assert_eq!(state(hash), (true, false, false), "{hash}");
        }
        // Copied once more, nobody can tell any longer: the star stays.
        s.copy_sticker("copied", true).unwrap();
        assert_eq!(state("copied"), (true, true, false));
        for _ in 0..2 {
            s.copy_sticker("copied", false).unwrap();
            assert_eq!(state("copied"), (true, false, false));
        }
        // One without a star, or no longer with one, has nothing to give back.
        s.unstarred("gone").unwrap();
        for hash in ["gone", "used"] {
            s.copy_sticker(hash, false).unwrap();
            assert_eq!(state(hash), (false, false, false), "{hash}");
        }
    }

    #[test]
    fn old_rows_answer_a_sentence() {
        let s = SideStore::in_memory();
        let text = codec::message_to_vec(&wa::Message::text("hello"));
        s.add(&[
            entry("c", "old", "a", 1, false),
            Entry { kind: Some("text".into()), proto: Some(text.clone()), ..entry("c", "new", "a", 2, false) },
            // What is not kept on purpose is not old.
            Entry { kind: Some("notice".into()), ..entry("c", "line", "a", 3, false) },
        ])
        .unwrap();
        let why = s.message("c", "old").unwrap_err().downcast::<Refused>().unwrap();
        assert_eq!(why.0, "This message is too old to do that here; use the phone");
        assert_eq!(s.message("c", "new").unwrap().unwrap().conversation.as_deref(), Some("hello"));
        assert!(s.message("c", "line").unwrap().is_none() && s.message("c", "none").unwrap().is_none());
        // The phone's history can still bring what was missing.
        let again = Entry { kind: Some("text".into()), proto: Some(text), ..entry("c", "old", "a", 9, true) };
        assert_eq!(s.add(&[again]).unwrap(), [false]);
        assert!(s.message("c", "old").unwrap().is_some());
        let row = s.entry("c", "old").unwrap().unwrap();
        assert_eq!((row.ts, row.unread), (1, false));
    }

    #[test]
    fn a_wiped_message_keeps_its_place_only() {
        let s = SideStore::in_memory();
        let whole = Entry {
            proto: Some(vec![1]),
            secret: Some([7; 32]),
            kind: Some("text".into()),
            order: 4,
            ..entry("c", "1", "a", 10, true)
        };
        s.add(std::slice::from_ref(&whole)).unwrap();
        s.react("c", "1", "b", "👍", None).unwrap();
        s.wipe("c", "1").unwrap();
        let left = s.entry("c", "1").unwrap().unwrap();
        assert_eq!(left, Entry { proto: None, secret: None, gone: true, ..whole.clone() });
        assert!(s.reactions("c", "1").unwrap().is_empty() && s.is_gone("c", "1").unwrap());
        // Neither a copy that comes late nor an edit brings it back.
        s.add(&[whole]).unwrap();
        s.edited("c", "1", Some(&[2]), 20).unwrap();
        assert_eq!(s.entry("c", "1").unwrap().unwrap(), left);
        assert!(s.message("c", "1").unwrap().is_none());
    }

    #[test]
    fn rename_moves_the_chat_row() {
        let s = SideStore::in_memory();
        s.saw_sync_jid("9@lid", "9@lid").unwrap();
        s.saw_change("9@lid", Dated::Pin, 50).unwrap();
        s.rename_chat("9@lid", "34@pn").unwrap();
        let moved = ChatRow { sync_jid: Some("9@lid".into()), pin_ts: Some(50), ..ChatRow::default() };
        assert_eq!((s.chat("34@pn").unwrap(), s.chat("9@lid").unwrap()), (moved, ChatRow::default()));

        // With a row on both sides, what the new address has stays, and the
        // newest of the times.
        s.saw_history_jid("8@lid", "8@lid").unwrap();
        s.saw_sync_jid("8@lid", "8@lid").unwrap();
        s.saw_change("8@lid", Dated::Pin, 70).unwrap();
        s.saw_change("8@lid", Dated::Archive, 5).unwrap();
        s.saw_change("34@pn", Dated::Mute, 3).unwrap();
        lock(&s.db).execute_batch("UPDATE chats SET phone_only = 1, note = 'n' WHERE jid = '8@lid'").unwrap();
        s.rename_chat("8@lid", "34@pn").unwrap();
        let joined = ChatRow {
            sync_jid: Some("9@lid".into()),
            history_jid: Some("8@lid".into()),
            pin_ts: Some(70),
            mute_ts: Some(3),
            archive_ts: Some(5),
            last_system_ts: None,
            phone_only: true,
            ..ChatRow::default()
        };
        assert_eq!(s.chat("34@pn").unwrap(), joined);
    }

    #[test]
    fn what_was_said_last_of_a_chat_wins_a_rename() {
        let s = SideStore::in_memory();
        let say = |chat: &str, ts, archived, until| {
            assert!(s.saw_change(chat, Dated::Archive, ts).unwrap());
            s.set_flag(chat, Flag::Archived, archived).unwrap();
            assert!(s.saw_change(chat, Dated::Mute, ts).unwrap());
            s.set_until(chat, Until::Muted, until).unwrap();
        };
        for (n, (old, new)) in [(9, 5), (5, 9)].into_iter().enumerate() {
            let (lid, pn) = (format!("{n}@lid"), format!("{n}@pn"));
            say(&lid, old, true, Some(0));
            say(&pn, new, false, None);
            s.rename_chat(&lid, &pn).unwrap();
            let row = s.chat(&pn).unwrap();
            assert_eq!((row.archived, row.muted_until, row.archive_ts), (old > new, (old > new).then_some(0), Some(9)));
        }
    }

    #[test]
    fn a_deleted_chat_keeps_only_when_it_was_emptied_and_its_mute() {
        let s = SideStore::in_memory();
        s.saw_sync_jid("c", "c").unwrap();
        for (what, flag) in [(Dated::Pin, Flag::Pinned), (Dated::Archive, Flag::Archived)] {
            s.saw_change("c", what, 5).unwrap();
            s.set_flag("c", flag, true).unwrap();
        }
        s.set_until("c", Until::Muted, Some(70)).unwrap();
        s.set_cleared("c", 60, true).unwrap();
        s.set_cleared("c", 40, true).unwrap();
        assert_eq!(s.chat("c").unwrap().starred_cleared_ts, None);
        s.set_cleared("c", 30, false).unwrap();
        s.set_cleared("c", 50, true).unwrap();
        assert_eq!(s.pinned_chats().unwrap(), ["c"]);
        s.token("local-1", "c", 1, || ("T".into(), [0; 32])).unwrap();
        // What was said of it later than that stays.
        s.delete_chat("c", 4).unwrap();
        assert_eq!((s.pinned_chats().unwrap().len(), s.chat("c").unwrap().archived), (1, true));
        s.delete_chat("c", 5).unwrap();
        assert!(s.pinned_chats().unwrap().is_empty() && s.known_token("local-1").unwrap().is_none());
        let row = s.chat("c").unwrap();
        assert!(!row.archived && !row.pinned && row.pin_ts == Some(5));
        assert_eq!((row.cleared_ts, row.starred_cleared_ts), (Some(60), Some(30)));
        assert_eq!((row.muted_until, row.everyone_until), (Some(70), None));
        // Taking a mute away is not the same as never having had one.
        s.set_until("c", Until::Muted, None).unwrap();
        assert_eq!(s.chat("c").unwrap().muted_until, None);
    }

    #[test]
    fn what_is_taken_out_leaves_a_mark_against_late_copies() {
        let s = SideStore::in_memory();
        let whole = Entry { proto: Some(vec![1]), secret: Some([7; 32]), ..entry("c", "1", "a", 10, true) };
        let part = Entry { parent: Some("1".into()), link: Some(Link::of(2)), ..entry("c", "1b", "a", 10, false) };
        let line = Entry { kind: Some("notice".into()), ..entry("c", "n", "c", 12, false) };
        s.add(&[whole.clone(), Entry { proto: Some(vec![2]), ..part }, line]).unwrap();
        s.react("c", "1", "b", "👍", None).unwrap();
        let waits = Entry { wire_chat: "9@lid".into(), from_me: true, ..entry("c", "u", "8@lid", 11, false) };
        s.put_line(&waits).unwrap();
        let listed = |id: &str, ts, line| Listed { id: id.into(), ts, line };
        assert_eq!(s.listed("c").unwrap(), [listed("1", 10, false), listed("n", 12, true)]);
        s.remove("c", &["1".into(), "n".into()]).unwrap();
        assert!(s.listed("c").unwrap().is_empty() && s.reactions("c", "1").unwrap().is_empty());
        assert_eq!((s.unread_count("c").unwrap(), s.oldest("c").unwrap()), (0, None));
        assert!(s.newest("c", 9).unwrap().is_empty());
        for id in ["1", "1b"] {
            let left = s.entry("c", id).unwrap().unwrap();
            assert!(left.gone && left.proto.is_none() && left.secret.is_none(), "{id}");
        }
        assert_eq!(s.add(&[whole]).unwrap(), [false]);
        assert!(s.message("c", "1").unwrap().is_none());
        // What stands for a message nobody can read has no row, and waits for
        // as long as it takes.
        s.stop_waiting(i64::MAX).unwrap();
        assert_eq!(s.unreadable("c").unwrap(), [waits]);
        s.remove("c", &["u".into()]).unwrap();
        assert!(s.unreadable("c").unwrap().is_empty());
    }

    #[test]
    fn the_list_of_the_blocked_says_what_it_changes() {
        let s = SideStore::in_memory();
        s.set_blocked("a", true).unwrap();
        s.set_blocked("b", true).unwrap();
        s.set_blocked("b", false).unwrap();
        s.set_blocked("9@lid", true).unwrap();
        assert_eq!(s.replace_blocked(&["9@lid".into(), "c".into()]).unwrap(), ["a", "c"]);
        s.rename_chat("9@lid", "34@pn").unwrap();
        let blocked = ["34@pn", "c", "a", "9@lid"].map(|p| s.is_blocked(p).unwrap());
        assert_eq!(blocked, [true, true, false, false]);
    }

    #[test]
    fn a_group_says_when_something_of_it_is_news() {
        let s = SideStore::in_memory();
        assert!(!s.change_group("g", |_| {}).unwrap());
        s.set_group("g", Some("Us"), Some(3)).unwrap();
        let leave = |group: &mut GroupRow| {
            (group.standing, group.role) = (Some(Membership::Left), Some(MemberRole::Owner));
            (group.announce, group.parent) = (Some(false), Some("p".into()));
        };
        assert!(s.change_group("g", leave).unwrap() && !s.change_group("g", leave).unwrap());
        let row = s.group_row("g").unwrap();
        assert_eq!((row.standing, row.role), (Some(Membership::Left), Some(MemberRole::Owner)));
        assert_eq!((row.announce, row.locked, row.parent.as_deref()), (Some(false), None, Some("p")));
        assert_eq!(s.group("g").unwrap(), (Some("Us".into()), Some(3)));
        for (at, standing) in STANDINGS.into_iter().enumerate() {
            s.change_group("g", |group| group.standing = Some(standing)).unwrap();
            assert_eq!(s.group_row("g").unwrap().standing, Some(standing), "{at}");
        }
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
        // Of another chat, it is not touched.
        s.forget_receipts(Some("other")).unwrap();
        assert_eq!(s.pending_receipts().unwrap().len(), 1);
        s.forget_receipts(None).unwrap();
        assert!(s.pending_receipts().unwrap().is_empty());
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
        s.react("c", "1", "a", "👍", None).unwrap();
        s.react("c", "1", ME, "👍", None).unwrap();
        s.react("c", "1", "b", "🎉", None).unwrap();
        let got = s.reactions("c", "1").unwrap();
        assert_eq!(got[0], Reaction { emoji: "👍".into(), count: 2, mine: true, ..Default::default() });
        assert_eq!(got[1], Reaction { emoji: "🎉".into(), count: 1, mine: false, ..Default::default() });
        s.react("c", "1", ME, "🎉", None).unwrap();
        s.react("c", "1", "a", "", None).unwrap();
        let both = Reaction { emoji: "🎉".into(), count: 2, mine: true, ..Default::default() };
        assert_eq!(s.reactions("c", "1").unwrap(), [both]);
    }

    #[test]
    fn lids_rename_chats() {
        let s = SideStore::in_memory();
        s.add(&[entry("9@lid", "1", "9@lid", 1, true), entry("9@lid", "2", "9@lid", 2, false)]).unwrap();
        s.add(&[entry("34@s.whatsapp.net", "2", "x", 2, false)]).unwrap();
        s.react("9@lid", "1", "a", "👍", None).unwrap();
        s.set_names("9@lid", None, Some("Ana")).unwrap();
        s.set_names("34@s.whatsapp.net", Some("Ana López"), None).unwrap();
        let by = |who: &str| Some(who.to_string());
        for (group, who) in [("g", "9@lid"), ("h", "7@lid")] {
            s.change_group(group, |row| (row.creator, row.description_by) = (by(who), by(who))).unwrap();
        }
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
        // So do the groups she made and described, and nobody else's.
        for (group, who) in [("g", "34@s.whatsapp.net"), ("h", "7@lid")] {
            let row = s.group_row(group).unwrap();
            assert_eq!((row.creator, row.description_by), (by(who), by(who)));
        }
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
        s.star_unknown_sticker("a", "/library/a.webp", false).unwrap();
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
