//! Keeps stickers of other networks on the account, in sticker sets of its
//! own, so that the user's other Telegram devices have them.
//!
//! Favourites would not do: only five fit. Sets take 120 stickers each, still
//! and moving ones together. A pack of another network becomes a set of its
//! own, or several when it is larger; single stickers share numbered ones.
//!
//! Every copy carries the start of its file's hash as a keyword. That is what
//! tells this device once it was linked anew, and any other device of the
//! account running this program, which file a document of a set is. The first
//! copy of a pack also tells which pack that was.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Error, Result, bail};
use confluence_core::backend::{Refused, RetryAfter};
use confluence_core::model::*;
use grammers_client::InvocationError;
use grammers_tl_types as tl;

use crate::background::PAUSE;
use crate::errors::{self, or_wait, unanswered};
use crate::link::{Link, cause, explain, flood, flood_wait, is, reason};
use crate::media;
use crate::shared::{Shared, lock, now_ms};
use crate::stickers::{self, Record, file_hash};
use crate::store::{MARK, OwnPack, OwnSet, mark};
use crate::words;

/// Stickers that fit in one set.
const SET_SIZE: i32 = 120;
/// Sets the account may end up with.
const MAX_SETS: i32 = 100;
const TITLE: &str = "Confluence";
/// Characters of a title.
const TITLE_LENGTH: usize = 64;
/// Kept once the own sets were read for what they hold.
const SURVEYED: &str = "own_copies_read";
/// In front of the mark of the pack a set was made from.
const SOURCE: &str = "src";
const SOURCE_LENGTH: usize = 16;
/// In front of the number of a set nobody has read yet, in place of that mark.
const UNREAD: &str = "set:";

// How fast packs are copied. The limits of the server are not known: these are
// guesses on the safe side.

/// Packs that may be copied at full speed: while more of them wait, or were
/// made in the last minutes, the numbers below hold.
const CROWD: usize = 3;
const CROWD_AGE: Timestamp = 10 * MINUTE;
const SETS_A_MINUTE: usize = 1;
const UPLOADS_A_MINUTE: usize = 20;
/// After the server asked for a pause longer than this, in seconds, nothing is
/// copied until it is over.
const LONG_PAUSE: u32 = 3600;
const MINUTE: Timestamp = 60 * 1000;
/// "confluence_" and 24 random letters and digits. Telegram takes up to 64,
/// starting with a letter and without two underscores in a row.
const NAME_LENGTH: usize = 33;
const NAME_START: &str = "confluence_";
/// For stickers nobody described.
const DEFAULT_EMOJI: &str = "🙂";

fn title(number: i32) -> String {
    if number == 1 { TITLE.into() } else { format!("{TITLE} {number}") }
}

/// Which of the own sets has this title, if any.
fn number_of(title: &str) -> Option<i32> {
    match title.strip_prefix(TITLE)? {
        "" => Some(1),
        rest => rest.strip_prefix(' ')?.parse().ok().filter(|n| *n > 1),
    }
}

/// A new address for a set. Anyone who has it can open the set and see what
/// the user collects, so it says nothing about whose it is.
fn random_name() -> Result<String> {
    const LETTERS: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut source = std::fs::File::open("/dev/urandom").context(words::NO_RANDOM_SOURCE)?;
    let mut name = String::from(NAME_START);
    let mut byte = [0u8];
    while name.len() < NAME_LENGTH {
        source.read_exact(&mut byte)?;
        // The last few values would make some letters more likely.
        if byte[0] < 252 {
            name.push(char::from(LETTERS[usize::from(byte[0] % 36)]));
        }
    }
    Ok(name)
}

/// The address kept for a set, or a new one.
fn short_name(shared: &Shared, number: i32) -> Result<String> {
    if let Some(name) = shared.store.set_name(number)? {
        return Ok(name);
    }
    let name = random_name()?;
    shared.store.save_set_name(number, &name)?;
    Ok(name)
}

/// The first keyword that is an emoji; the others are words.
fn emoji(keywords: &[String]) -> &str {
    let is_emoji = |w: &&str| {
        let first = w.chars().next();
        w.chars().count() <= 10 && first.is_some_and(|c| c >= '\u{203c}' && !c.is_alphabetic())
    };
    keywords.iter().map(|w| w.trim()).find(is_emoji).unwrap_or(DEFAULT_EMOJI)
}

fn input(set: &OwnSet) -> tl::enums::InputStickerSet {
    tl::types::InputStickerSetId { id: set.id, access_hash: set.access_hash }.into()
}

fn item(record: &Record, emoji: &str, mark: Option<&str>) -> tl::enums::InputStickerSetItem {
    tl::types::InputStickerSetItem {
        document: record.input(),
        emoji: emoji.into(),
        mask_coords: None,
        keywords: mark.map(str::to_string),
    }
    .into()
}

fn is_hex(word: &str) -> bool {
    word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_mark(word: &str) -> bool {
    word.len() == MARK && is_hex(word)
}

/// The words of each document of a set.
fn keywords(answer: &tl::types::messages::StickerSet) -> impl Iterator<Item = (i64, String)> {
    answer.keywords.iter().flat_map(|tl::enums::StickerKeyword::Keyword(k)| {
        let words = k.keyword.iter().flat_map(|w| w.split(','));
        words.map(|w| (k.document_id, w.trim().to_ascii_lowercase()))
    })
}

/// The documents of a set that say which file they are, each with its mark.
fn marks(answer: &tl::types::messages::StickerSet) -> Vec<(String, i64)> {
    let mut seen = HashSet::new();
    keywords(answer).filter(|(doc, word)| is_mark(word) && seen.insert(*doc)).map(|(doc, mark)| (mark, doc)).collect()
}

/// What tells a pack of another network, by its `StickerPack::id`, on the
/// account.
pub fn source_of(pack: &str) -> String {
    file_hash(pack.as_bytes())[..SOURCE_LENGTH].to_string()
}

/// The pack a set says it was made from.
fn source_in(answer: &tl::types::messages::StickerSet) -> Option<String> {
    keywords(answer).filter(|(doc, _)| permit(answer, *doc).is_some()).find_map(|(_, word)| {
        let source = word.strip_prefix(SOURCE)?;
        (source.len() == SOURCE_LENGTH && is_hex(source)).then(|| source.to_string())
    })
}

/// Whether an address was made up by `random_name`.
fn is_our_name(name: &str) -> bool {
    name.len() == NAME_LENGTH
        && name.strip_prefix(NAME_START).is_some_and(|rest| {
            rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// What the server wants to be told to do something with a document of a set.
fn permit(answer: &tl::types::messages::StickerSet, doc: i64) -> Option<tl::types::InputDocument> {
    answer.documents.iter().find_map(|d| match d {
        tl::enums::Document::Document(d) if d.id == doc => Some(tl::types::InputDocument {
            id: d.id,
            access_hash: d.access_hash,
            file_reference: d.file_reference.clone(),
        }),
        _ => None,
    })
}

/// Whether the server answered and would not have it.
fn refused(e: &anyhow::Error) -> bool {
    matches!(cause(e), Some(InvocationError::Rpc(r)) if r.code == 400)
}

fn contents(answer: tl::enums::messages::StickerSet) -> Result<tl::types::messages::StickerSet> {
    match answer {
        tl::enums::messages::StickerSet::Set(s) => Ok(s),
        tl::enums::messages::StickerSet::NotModified => bail!(words::PACK_NOT_RETURNED),
    }
}

/// Adds a library file to a set of the account.
pub async fn add(shared: &Shared, link: &Link, file: &Path, keywords: &[String]) -> Result<()> {
    let bytes = tokio::fs::read(file).await.with_context(|| file.display().to_string())?;
    let (hash, size) = (file_hash(&bytes), bytes.len());
    drop(bytes);
    let _guard = shared.own_sets.lock().await;
    if shared.store.mirrored(&hash)?.is_some() {
        return Ok(());
    }
    // It may be there from before this device was linked anew, or from
    // another one.
    survey(shared, link).await?;
    if shared.store.mirrored(&hash)?.is_some() {
        return Ok(());
    }
    let known = shared.store.stickers_with(&hash)?;
    if shared.store.is_in_a_pack(&hash)? {
        // Already in a pack the account has.
        return Ok(());
    }
    if trace(shared, link, &hash, size).await?.is_some() {
        return Ok(());
    }
    let mut fresh = known.is_empty();
    let mut record = match known.into_iter().next() {
        Some(record) => record,
        None => stickers::document(shared, link, file, &hash).await?,
    };
    let mut emoji = emoji(keywords);
    let mut mark = Some(mark(&hash));
    loop {
        match place(shared, link, &record, emoji, mark).await {
            Ok((set, answer)) => {
                record_added(shared, &hash, file, &record, set, &answer)?;
                return undouble(shared, link, &hash, &answer).await;
            }
            // An old permit, or a document that sets do not take.
            Err(e) if !fresh && (is(&e, "FILE_REFERENCE_*") || is(&e, "STICKER_*")) => {
                record = stickers::document(shared, link, file, &hash).await?;
                fresh = true;
            }
            Err(e) if is(&e, "STICKER_EMOJI_INVALID") && emoji != DEFAULT_EMOJI => emoji = DEFAULT_EMOJI,
            // The mark is a help for later: a sticker the server only takes
            // without it goes there all the same.
            Err(e) if mark.is_some() && refused(&e) => mark = None,
            Err(e) => return Err(e),
        }
    }
}

/// Takes the copy just added out again when the set already had one of the
/// same file: another device put it there in the meantime. The copy counts as
/// made from here on, so nobody would ask for this again: it may take a while.
async fn undouble(shared: &Shared, link: &Link, hash: &str, answer: &tl::types::messages::StickerSet) -> Result<()> {
    let Some((ours, _)) = shared.store.mirrored(hash)? else { return Ok(()) };
    let twin = marks(answer).iter().any(|(theirs, doc)| *doc != ours && theirs == mark(hash));
    let Some(sticker) = permit(answer, ours).filter(|_| twin) else { return Ok(()) };
    let request = tl::functions::stickers::RemoveStickerFromSet { sticker: sticker.into() };
    learn(shared, &contents(link.call(&request).await.map_err(explain)?)?)
}

type Placed = (OwnSet, tl::types::messages::StickerSet);

/// Puts a document in the first set with room, making one when needed.
async fn place(shared: &Shared, link: &Link, record: &Record, emoji: &str, mark: Option<&str>) -> Result<Placed> {
    if let Some(placed) = place_in_known(shared, link, record, emoji, mark).await? {
        return Ok(placed);
    }
    // There may be others, made before this device was linked again or by
    // another one.
    if seek(shared, link).await?
        && let Some(placed) = place_in_known(shared, link, record, emoji, mark).await?
    {
        return Ok(placed);
    }
    let used: Vec<i32> = shared.store.own_sets()?.iter().map(|s| s.number).collect();
    let number = (1..=MAX_SETS).find(|n| !used.contains(n)).context(words::NO_ROOM_FOR_PACKS)?;
    for _ in 0..3 {
        let name = short_name(shared, number)?;
        let request = tl::functions::stickers::CreateStickerSet {
            masks: false,
            emojis: false,
            text_color: false,
            user_id: tl::enums::InputUser::UserSelf,
            title: title(number),
            short_name: name.clone(),
            thumb: None,
            stickers: vec![item(record, emoji, mark)],
            software: None,
        };
        match link.call_now(&request).await {
            Ok(answer) => {
                let answer = contents(answer)?;
                let set = own(&answer, number);
                shared.store.save_own_set(&set)?;
                install(link, &set).await;
                return Ok((set, answer));
            }
            Err(e) if e.is("PACK_SHORT_NAME_OCCUPIED") => {
                // Ours if the answer to an earlier attempt got lost.
                if let Some(set) = find(shared, link, name, number).await?
                    && let Some(answer) = extend(shared, link, &set, record, emoji, mark).await?
                {
                    return Ok((set, answer));
                }
                shared.store.save_set_name(number, &random_name()?)?;
            }
            Err(e) => return Err(explain(e)),
        }
    }
    bail!(words::PACK_NAME_REFUSED)
}

/// Puts a document in the first known set that takes it.
async fn place_in_known(
    shared: &Shared,
    link: &Link,
    record: &Record,
    emoji: &str,
    mark: Option<&str>,
) -> Result<Option<Placed>> {
    for set in shared.store.own_sets()?.into_iter().filter(|s| s.count < SET_SIZE) {
        if let Some(answer) = extend(shared, link, &set, record, emoji, mark).await? {
            return Ok(Some((set, answer)));
        }
    }
    Ok(None)
}

/// Reads what the own sets hold, the first time anything is asked about them:
/// once this device was linked anew, and where another one fills them too,
/// that is only known from the sets themselves. What changes later comes with
/// the packs.
async fn survey(shared: &Shared, link: &Link) -> Result<()> {
    if shared.store.number(SURVEYED)?.is_some() {
        return Ok(());
    }
    seek(shared, link).await?;
    for set in shared.store.own_sets()? {
        read(shared, link, (set.id, set.access_hash)).await?;
        tokio::time::sleep(PAUSE).await;
    }
    read_strange(shared, link).await?;
    shared.store.set_number(SURVEYED, 1)
}

/// Reads a set of the account and takes note of what it holds; `None` when it
/// is gone.
async fn read(shared: &Shared, link: &Link, set: (i64, i64)) -> Result<Option<tl::types::messages::StickerSet>> {
    let stickerset = tl::types::InputStickerSetId { id: set.0, access_hash: set.1 }.into();
    match link.call_now(&tl::functions::messages::GetStickerSet { stickerset, hash: 0 }).await {
        Ok(answer) => {
            let answer = contents(answer)?;
            learn(shared, &answer)?;
            Ok(Some(answer))
        }
        Err(e) if e.is("STICKERSET_INVALID") => {
            shared.store.drop_own_set(set.0)?;
            Ok(None)
        }
        Err(e) => Err(explain(e)),
    }
}

/// Reads the sets that another device made from a pack, to learn which one.
async fn read_strange(shared: &Shared, link: &Link) -> Result<()> {
    for part in shared.store.own_packs()?.into_iter().filter(|p| p.source.starts_with(UNREAD)) {
        let Some(set) = part.set else { continue };
        read(shared, link, set).await?;
        tokio::time::sleep(PAUSE).await;
    }
    Ok(())
}

/// Looks for the copy of a file among those that do not tell which file they
/// are, as the ones made by earlier versions. A still copy is the file itself
/// and has its size, so reading those of that size settles it. A moving one
/// was converted, and nothing tells it from another.
async fn trace(shared: &Shared, link: &Link, hash: &str, size: usize) -> Result<Option<(i64, i64)>> {
    for candidate in shared.store.untraced_copies(i64::try_from(size)?)? {
        let own = shared.store.own_sets()?;
        let Some(set) = own.into_iter().find(|s| candidate.set.is_some_and(|(id, _)| id == s.id)) else { continue };
        // Read first, for a fresh permit and to see whether it is still there.
        let request = tl::functions::messages::GetStickerSet { stickerset: input(&set), hash: 0 };
        let now = match link.call_now(&request).await {
            Ok(answer) => contents(answer)?,
            Err(e) if e.is("STICKERSET_INVALID") => {
                shared.store.drop_own_set(set.id)?;
                continue;
            }
            Err(e) => return Err(explain(e)),
        };
        learn(shared, &now)?;
        let Some(record) = shared.store.sticker(candidate.doc)?.filter(|_| permit(&now, candidate.doc).is_some())
        else {
            continue;
        };
        stickers::obtain(shared, link, &record, &media::unheard).await?;
        let Some(read) = shared.store.sticker(record.doc)?.and_then(|s| s.hash) else { continue };
        shared.store.set_mirrored(&read, record.doc, set.id)?;
        if read == hash {
            return Ok(Some((record.doc, set.id)));
        }
    }
    Ok(None)
}

/// Takes note of what an own set holds: the permits of its documents and
/// which file each of them is, as far as it tells.
pub fn learn(shared: &Shared, answer: &tl::types::messages::StickerSet) -> Result<()> {
    let tl::enums::StickerSet::Set(info) = &answer.set;
    let documents: Vec<i64> = answer.documents.iter().map(tl::enums::Document::id).collect();
    let mut marked = marks(answer);
    for document in &answer.documents {
        let tl::enums::Document::Document(d) = document else { continue };
        let Some(record) = stickers::from_document(d) else { continue };
        // Put there from the library; only its permit is news.
        shared.store.note_sticker(&Record { keywords: Vec::new(), ..record })?;
        // A still one is the very file it was made from, so one that was
        // downloaded tells as much as a mark.
        if d.mime_type == "image/webp"
            && let Some(hash) = shared.store.sticker(d.id)?.and_then(|s| s.hash)
        {
            marked.push((hash, d.id));
        }
    }
    shared.store.set_mirrors(info.id, &documents, &marked)?;
    let count = documents.len() as i32;
    let (part, others): (Vec<_>, Vec<_>) =
        shared.store.own_packs()?.into_iter().partition(|p| p.set.is_some_and(|(id, _)| id == info.id));
    if let Some(part) = part.into_iter().next() {
        let source = source_in(answer).filter(|_| part.source.starts_with(UNREAD));
        let part = OwnPack { title: info.title.clone(), count, ..part };
        return match source {
            None => shared.store.save_own_pack(&part),
            Some(source) => {
                shared.store.drop_own_part(&part.source, part.part)?;
                let number = free_part(&others, &source, &info.title);
                shared.store.save_own_pack(&OwnPack { source, part: number, ..part })
            }
        };
    }
    if let Some(set) = shared.store.own_sets()?.into_iter().find(|s| s.id == info.id) {
        shared.store.save_own_set(&OwnSet { count, ..set })?;
    }
    Ok(())
}

/// Which part of a pack a set found on the account is: its title says so,
/// unless that one is known already.
fn free_part(known: &[OwnPack], source: &str, title: &str) -> i32 {
    let is_free = |n: &i32| !known.iter().any(|p| p.source == source && p.part == *n);
    let said = title.rsplit_once(' ').and_then(|(_, n)| n.parse().ok()).filter(|n| (2..=MAX_SETS).contains(n));
    said.filter(is_free).or_else(|| (1..).find(is_free)).unwrap_or(1)
}

/// Looks for own sets among the installed ones. Returns whether there were
/// any new.
async fn seek(shared: &Shared, link: &Link) -> Result<bool> {
    match link.call_now(&tl::functions::messages::GetAllStickers { hash: 0 }).await.map_err(explain)? {
        tl::enums::messages::AllStickers::Stickers(s) => adopt(shared, &s.sets),
        tl::enums::messages::AllStickers::NotModified => Ok(false),
    }
}

/// Takes over the sets this account made from here: those under our title, and
/// the copies of packs, which have an address like ours. Returns whether there
/// were any of the first ones.
pub fn adopt(shared: &Shared, sets: &[tl::enums::StickerSet]) -> Result<bool> {
    let mut found = false;
    for tl::enums::StickerSet::Set(s) in sets {
        if !s.creator || s.masks || s.emojis || shared.store.is_own_copy(s.id)? {
            continue;
        }
        let set = Some((s.id, s.access_hash));
        let asked = shared.store.own_packs()?.into_iter().find(|p| p.set.is_none() && p.short_name == s.short_name);
        if let Some(part) = asked {
            // The answer to our request comes later than this, or not at all.
            shared.store.save_own_pack(&OwnPack { set, count: s.count, ..part })?;
        } else if let Some(number) = number_of(&s.title) {
            shared.store.save_own_set(&OwnSet { id: s.id, access_hash: s.access_hash, number, count: s.count })?;
            found = true;
        } else if is_our_name(&s.short_name) {
            // Only its contents tell which pack it was made from.
            let (short_name, title) = (s.short_name.clone(), s.title.clone());
            let source = format!("{UNREAD}{}", s.id);
            shared.store.save_own_pack(&OwnPack { source, part: 1, set, short_name, title, count: s.count })?;
        }
    }
    Ok(found)
}

fn own(answer: &tl::types::messages::StickerSet, number: i32) -> OwnSet {
    let tl::enums::StickerSet::Set(s) = &answer.set;
    OwnSet { id: s.id, access_hash: s.access_hash, number, count: answer.documents.len() as i32 }
}

/// Adds to a set; `None` when it is full or gone.
async fn extend(
    shared: &Shared,
    link: &Link,
    set: &OwnSet,
    record: &Record,
    emoji: &str,
    mark: Option<&str>,
) -> Result<Option<tl::types::messages::StickerSet>> {
    let request =
        tl::functions::stickers::AddStickerToSet { stickerset: input(set), sticker: item(record, emoji, mark) };
    match link.call_now(&request).await {
        Ok(answer) => Ok(Some(contents(answer)?)),
        Err(e) if e.is("STICKERSET_INVALID") => {
            shared.store.drop_own_set(set.id)?;
            Ok(None)
        }
        Err(e) if e.is("STICKERS_TOO_MUCH") || e.is("STICKERPACK_STICKERS_TOO_MUCH") => {
            shared.store.save_own_set(&OwnSet { count: SET_SIZE, ..set.clone() })?;
            Ok(None)
        }
        Err(e) => Err(explain(e)),
    }
}

/// Looks up a name we asked for; `None` when somebody else has it.
async fn find(shared: &Shared, link: &Link, short_name: String, number: i32) -> Result<Option<OwnSet>> {
    let stickerset = tl::types::InputStickerSetShortName { short_name }.into();
    let answer = match link.call_now(&tl::functions::messages::GetStickerSet { stickerset, hash: 0 }).await {
        Ok(answer) => contents(answer)?,
        Err(e) if e.is("STICKERSET_INVALID") => return Ok(None),
        Err(e) => return Err(explain(e)),
    };
    let tl::enums::StickerSet::Set(s) = &answer.set;
    if !s.creator {
        return Ok(None);
    }
    let set = own(&answer, number);
    shared.store.save_own_set(&set)?;
    install(link, &set).await;
    Ok(Some(set))
}

/// Shows the set in the user's apps. Nobody would ask for this again either.
async fn install(link: &Link, set: &OwnSet) {
    let request = tl::functions::messages::InstallStickerSet { stickerset: input(set), archived: false };
    if let Err(e) = link.call(&request).await {
        log::warn!("[telegram] installing the own sticker pack: {e}");
    }
}

/// Records what a file became. A set may give its copy another number.
pub fn record_added(
    shared: &Shared,
    hash: &str,
    file: &Path,
    record: &Record,
    set: OwnSet,
    answer: &tl::types::messages::StickerSet,
) -> Result<()> {
    let ids: Vec<i64> = answer.documents.iter().map(tl::enums::Document::id).collect();
    // New ones go at the end.
    let doc = if ids.contains(&record.doc) { record.doc } else { *ids.last().context(words::PACK_EMPTY)? };
    shared.store.set_mirrored(hash, doc, set.id)?;
    let copy = answer.documents.iter().find_map(|d| match d {
        tl::enums::Document::Document(d) if d.id == doc => stickers::from_document(d),
        _ => None,
    });
    if let Some(copy) = copy {
        shared.store.note_sticker(&Record {
            hash: Some(hash.to_string()),
            path: Some(file.to_string_lossy().into_owned()),
            keywords: Vec::new(),
            ..copy
        })?;
    }
    shared.store.save_own_set(&OwnSet { count: ids.len() as i32, ..set })
}

/// Takes a library file out of the account's sets.
pub async fn remove(shared: &Shared, link: &Link, file: &Path) -> Result<()> {
    let bytes = tokio::fs::read(file).await.with_context(|| file.display().to_string())?;
    let (hash, size) = (file_hash(&bytes), bytes.len());
    drop(bytes);
    let _guard = shared.own_sets.lock().await;
    let mut copy = shared.store.mirrored(&hash)?;
    if copy.is_none() {
        // It may be there from before this device was linked anew, or from
        // another one.
        survey(shared, link).await?;
        copy = shared.store.mirrored(&hash)?;
    }
    if copy.is_none() {
        copy = trace(shared, link, &hash, size).await?;
    }
    let Some((doc, set)) = copy else {
        if shared.store.has_untraced_copies()? {
            bail!(words::COPIES_UNKNOWN);
        }
        return Ok(());
    };
    if let Some(part) = shared.store.own_packs()?.into_iter().find(|p| p.set.is_some_and(|(id, _)| id == set)) {
        return remove_from_copy(shared, link, &part, doc).await;
    }
    let Some(set) = shared.store.own_sets()?.into_iter().find(|s| s.id == set) else {
        return shared.store.drop_mirrored(&hash);
    };
    // Read first, for a fresh permit and to see whether it is still there.
    let request = tl::functions::messages::GetStickerSet { stickerset: input(&set), hash: 0 };
    let now = match link.call_now(&request).await {
        Ok(answer) => contents(answer)?,
        Err(e) if e.is("STICKERSET_INVALID") => return shared.store.drop_own_set(set.id),
        Err(e) => return Err(explain(e)),
    };
    let mut left = now.documents.len() as i32;
    if let Some(sticker) = permit(&now, doc) {
        left -= 1;
        if left > 0 {
            let request = tl::functions::stickers::RemoveStickerFromSet { sticker: sticker.into() };
            link.call_now(&request).await.map_err(explain)?;
        }
    }
    if left > 0 {
        shared.store.drop_mirrored(&hash)?;
        return shared.store.save_own_set(&OwnSet { count: left, ..set });
    }
    // Nothing else is in it.
    match link.call_now(&tl::functions::stickers::DeleteStickerSet { stickerset: input(&set) }).await {
        Err(e) if !e.is("STICKERSET_INVALID") => Err(explain(e)),
        _ => shared.store.drop_own_set(set.id),
    }
}

// Whole packs

/// How fast packs are copied, and what is known of the server's patience.
#[derive(Debug, Default)]
pub struct Pace {
    /// The sources of the packs that somebody waits for.
    waiting: Vec<String>,
    /// When a set of each pack was made last, by the source of the pack.
    made: HashMap<String, Timestamp>,
    /// When sets were made and files went up, the oldest first.
    sets: VecDeque<Timestamp>,
    uploads: VecDeque<Timestamp>,
    /// Until when the server wants to hear nothing.
    rest: Timestamp,
}

impl Pace {
    /// Whether this is one pack of many, as when all of them are switched on. A
    /// large one is one, however many sets it takes.
    fn is_crowded(&self, now: Timestamp) -> bool {
        let made = self.made.iter().filter(|(_, at)| **at > now - CROWD_AGE).map(|(source, _)| source);
        self.waiting.iter().chain(made).collect::<HashSet<_>>().len() > CROWD
    }

    /// A set of the pack from this source was made.
    fn note_set(&mut self, source: &str, now: Timestamp) {
        Self::note(&mut self.sets, now);
        self.made.retain(|_, at| *at > now - CROWD_AGE);
        self.made.insert(source.to_string(), now);
    }

    /// How long the next one has to wait when `done` are the last ones.
    fn before(&self, done: &VecDeque<Timestamp>, a_minute: usize, now: Timestamp) -> Duration {
        let first = done.len().checked_sub(a_minute).filter(|_| self.is_crowded(now)).map(|at| done[at]);
        Duration::from_millis(first.map_or(0, |at| (at + MINUTE - now).max(0)) as u64)
    }

    fn before_set(&self, now: Timestamp) -> Duration {
        self.before(&self.sets, SETS_A_MINUTE, now)
    }

    fn before_upload(&self, now: Timestamp) -> Duration {
        self.before(&self.uploads, UPLOADS_A_MINUTE, now)
    }

    fn note(done: &mut VecDeque<Timestamp>, now: Timestamp) {
        done.retain(|at| *at > now - CROWD_AGE);
        done.push_back(now);
    }

    /// The server asked for a pause of so many seconds.
    fn paused(&mut self, seconds: u32, now: Timestamp) {
        if seconds > LONG_PAUSE {
            self.rest = now + i64::from(seconds) * 1000;
        }
    }

    /// What is left of a long pause.
    fn rest(&self, now: Timestamp) -> Option<Duration> {
        u64::try_from(self.rest - now).ok().filter(|left| *left > 0).map(Duration::from_millis)
    }
}

/// Somebody waits for the copy of the pack from this source, for as long as
/// this lives.
struct Waiting<'a>(&'a Shared, String);

impl<'a> Waiting<'a> {
    fn one(shared: &'a Shared, source: String) -> Self {
        lock(&shared.packs.pace).waiting.push(source.clone());
        Waiting(shared, source)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let waiting = &mut lock(&self.0.packs.pace).waiting;
        if let Some(at) = waiting.iter().position(|source| *source == self.1) {
            waiting.swap_remove(at);
        }
    }
}

/// Waits until it is time for the next set or the next upload.
async fn take_turn(shared: &Shared, before: impl Fn(&Pace, Timestamp) -> Duration) {
    loop {
        let wait = before(&lock(&shared.packs.pace), now_ms());
        if wait.is_zero() {
            return;
        }
        tokio::time::sleep(wait).await;
    }
}

/// Whether the account takes another set from here.
pub fn has_room(shared: &Shared) -> bool {
    shared.store.own_copies().is_ok_and(|count| count < i64::from(MAX_SETS))
}

/// A file of the library to be copied with its pack.
struct File {
    /// SHA-256, and the start of it that goes with the copy.
    hash: String,
    mark: String,
    path: PathBuf,
    emoji: String,
}

/// The files of a pack in its order, each of them once.
fn files(stickers: &[Sticker]) -> Vec<File> {
    let mut seen = HashSet::new();
    let new = stickers.iter().filter(|s| seen.insert(s.id.as_str()));
    let file = |s: &Sticker| File {
        hash: s.id.clone(),
        mark: mark(&s.id).to_string(),
        path: s.path.clone().into(),
        emoji: emoji(&s.keywords).to_string(),
    };
    new.map(file).collect()
}

/// The title of a part of a pack, cut to what Telegram takes.
fn titled(title: &str, part: i32) -> String {
    let number = if part > 1 { format!(" {part}") } else { String::new() };
    let title = Some(title.trim()).filter(|t| !t.is_empty()).unwrap_or(words::PACK_TITLE);
    let title: String = title.chars().take(TITLE_LENGTH - number.len()).collect();
    format!("{}{number}", title.trim_end())
}

fn no_pack_copied() -> Error {
    Refused(words::PACK_NOT_TAKEN.into()).into()
}

/// What to answer when the server would not have something of a pack: its own
/// sentence, or that it did not accept the pack.
fn not_taken(e: Error) -> Error {
    let sentence = match cause(&e) {
        Some(why @ InvocationError::Rpc(r)) if r.code == 400 => reason(why),
        _ => return or_wait(e),
    };
    log::warn!("[telegram] copying a sticker pack: {e:#}");
    Refused(sentence.unwrap_or_else(|| words::PACK_NOT_TAKEN.into())).into()
}

/// Whether asking again later may work.
pub fn passes(e: &Error) -> bool {
    cause(e).is_some_and(|c| flood(c).is_some() || unanswered(c))
}

/// Makes the copy of a pack of another network, or brings the one that is
/// there up to date. Returns what `remove_pack` takes: the numbers of its sets
/// with "+" between.
pub async fn copy_pack(shared: &Shared, pack: &StickerPack, stickers: &[Sticker]) -> Result<String> {
    if matches!(pack.kind.as_str(), "emoji" | "masks") {
        // Another kind of set.
        bail!(Refused(words::PACK_NOT_COPIED.into()));
    }
    if pack.origin == Some(Protocol::Telegram)
        && let Some(id) = pack.id.strip_prefix("telegram:").and_then(|id| id.parse().ok())
        && shared.store.pack(id)?.is_some_and(|p| p.is_had())
    {
        bail!(Refused(words::PACK_IS_HERE.into()));
    }
    let files = files(stickers);
    if files.is_empty() {
        bail!(Refused(words::PACK_EMPTY.into()));
    }
    let _waiting = Waiting::one(shared, source_of(&pack.id));
    let _one = shared.packs.copying.lock().await;
    if let Some(left) = lock(&shared.packs.pace).rest(now_ms()) {
        bail!(RetryAfter(left));
    }
    let link = shared.online()?;
    let had_room = has_room(shared);
    let done = copy(shared, &link, pack, &files).await;
    if let Some(seconds) = done.as_ref().err().and_then(flood_wait) {
        lock(&shared.packs.pace).paused(seconds, now_ms());
    }
    if has_room(shared) != had_room {
        shared.account_changed();
    }
    done.map_err(not_taken)
}

async fn copy(shared: &Shared, link: &Link, pack: &StickerPack, files: &[File]) -> Result<String> {
    let source = source_of(&pack.id);
    let known = || -> Result<Vec<OwnPack>> {
        Ok(shared.store.own_packs()?.into_iter().filter(|p| p.source == source).collect())
    };
    if known()?.is_empty() {
        // Another device may have made it, or this one before it was linked
        // anew.
        let _guard = shared.own_sets.lock().await;
        if shared.store.number(SURVEYED)?.is_none() {
            survey(shared, link).await?;
        } else {
            seek(shared, link).await?;
            read_strange(shared, link).await?;
        }
    }
    let mut parts = VecDeque::from(known()?);
    let mut last = parts.back().map_or(0, |p| p.part);
    let mut left: VecDeque<&File> = files.iter().collect();
    let mut made = Vec::new();
    for number in 1.. {
        let wanted: Vec<&File> = left.drain(..left.len().min(SET_SIZE as usize)).collect();
        if wanted.is_empty() {
            break;
        }
        let part = parts.pop_front().unwrap_or_else(|| {
            last += 1;
            OwnPack { source: source.clone(), part: last, ..OwnPack::default() }
        });
        let done = copy_part(shared, link, part, &titled(&pack.title, number), &wanted).await?;
        made.extend(done.set);
        // What did not fit goes into the next one.
        done.over.into_iter().rev().for_each(|file| left.push_front(file));
    }
    // The pack has become smaller.
    for part in parts {
        delete(shared, link, &part).await?;
    }
    if made.is_empty() {
        return Err(no_pack_copied());
    }
    Ok(made.iter().map(i64::to_string).collect::<Vec<_>>().join("+"))
}

/// What became of a part.
struct Done<'a> {
    /// The number of its set, unless nothing could be put in one.
    set: Option<i64>,
    /// What did not fit.
    over: Vec<&'a File>,
}

async fn copy_part<'a>(
    shared: &Shared,
    link: &Link,
    part: OwnPack,
    title: &str,
    wanted: &[&'a File],
) -> Result<Done<'a>> {
    if let Some(set) = part.set {
        let now = {
            let _guard = shared.own_sets.lock().await;
            read(shared, link, set).await?
        };
        if let Some(now) = now {
            return bring_up(shared, link, &part, now, title, wanted).await;
        }
    }
    // Deleted by hand, or never made.
    create(shared, link, OwnPack { set: None, ..part }, title, wanted).await
}

/// A document on its way into a set.
struct Item<'a> {
    file: &'a File,
    record: Record,
    /// Uploaded just now, so that another one would be no better.
    fresh: bool,
}

/// Gets the document of a file, uploading it when Telegram has none; `None`
/// when it cannot become a sticker there.
async fn item_of<'a>(shared: &Shared, link: &Link, file: &'a File, fresh: bool) -> Result<Option<Item<'a>>> {
    if !fresh && let Some(record) = shared.store.stickers_with(&file.hash)?.into_iter().next() {
        return Ok(Some(Item { file, record, fresh: false }));
    }
    take_turn(shared, Pace::before_upload).await;
    let result = stickers::document(shared, link, &file.path, &file.hash).await;
    Pace::note(&mut lock(&shared.packs.pace).uploads, now_ms());
    match result {
        Ok(record) => Ok(Some(Item { file, record, fresh: true })),
        Err(e) if passes(&e) => Err(e),
        Err(e) => {
            log::warn!("[telegram] a sticker is left out of the copy of its pack: {}: {e:#}", file.path.display());
            Ok(None)
        }
    }
}

/// Where a sticker of a pack goes.
#[derive(Clone, Copy)]
enum Target<'a> {
    New { part: &'a OwnPack, title: &'a str },
    /// Into the set of this part, by its number and permit.
    Known { part: &'a OwnPack, set: (i64, i64) },
}

impl Target<'_> {
    fn part(&self) -> &OwnPack {
        match self {
            Target::New { part, .. } | Target::Known { part, .. } => part,
        }
    }
}

/// How a document is told to a set.
fn packed(item: &Item, emoji: &str, marked: bool, source: Option<&str>) -> tl::enums::InputStickerSetItem {
    let source = source.map(|s| format!(",{SOURCE}{s}")).unwrap_or_default();
    let words = marked.then(|| format!("{}{source}", item.file.mark));
    self::item(&item.record, emoji, words.as_deref())
}

/// Makes a set with these, or adds the only one of them to the one there is,
/// and records what it holds then.
async fn send(
    shared: &Shared,
    link: &Link,
    target: Target<'_>,
    stickers: Vec<tl::enums::InputStickerSetItem>,
    items: &[Item<'_>],
) -> Result<tl::types::messages::StickerSet> {
    if let Target::New { .. } = target {
        take_turn(shared, Pace::before_set).await;
    }
    // Per request: a star does not wait for a whole pack.
    let _guard = shared.own_sets.lock().await;
    let answer = match target {
        Target::New { part, title } => {
            // Kept before it is asked for: the answer may get lost.
            shared.store.save_own_pack(part)?;
            let request = tl::functions::stickers::CreateStickerSet {
                masks: false,
                emojis: false,
                text_color: false,
                user_id: tl::enums::InputUser::UserSelf,
                title: title.to_string(),
                short_name: part.short_name.clone(),
                thumb: None,
                stickers,
                software: None,
            };
            let answer = link.call_now(&request).await?;
            lock(&shared.packs.pace).note_set(&part.source, now_ms());
            answer
        }
        Target::Known { set: (id, access_hash), .. } => {
            let stickerset = tl::types::InputStickerSetId { id, access_hash }.into();
            let sticker = stickers.into_iter().next().context(words::PACK_EMPTY)?;
            link.call_now(&tl::functions::stickers::AddStickerToSet { stickerset, sticker }).await?
        }
    };
    let answer = contents(answer)?;
    record_copies(shared, target.part(), &answer, items)?;
    Ok(answer)
}

/// Records which documents of a set these files became. The set may give them
/// other numbers.
fn record_copies(
    shared: &Shared,
    part: &OwnPack,
    answer: &tl::types::messages::StickerSet,
    items: &[Item],
) -> Result<()> {
    let tl::enums::StickerSet::Set(set) = &answer.set;
    let ids: Vec<i64> = answer.documents.iter().map(tl::enums::Document::id).collect();
    shared.store.save_own_pack(&OwnPack {
        set: Some((set.id, set.access_hash)),
        short_name: Some(set.short_name.clone()).filter(|n| !n.is_empty()).unwrap_or(part.short_name.clone()),
        ..part.clone()
    })?;
    learn(shared, answer)?;
    let marked: HashMap<String, i64> = marks(answer).into_iter().collect();
    // New ones go at the end, in their order.
    let first = ids.len().saturating_sub(items.len());
    for (i, item) in items.iter().enumerate() {
        let known = marked.get(&item.file.mark).or(Some(&item.record.doc)).filter(|doc| ids.contains(doc)).copied();
        let Some(doc) = known.or_else(|| ids.get(first + i).copied()) else { continue };
        shared.store.add_mirrored(&item.file.hash, doc, set.id)?;
        let copy = answer.documents.iter().find_map(|d| match d {
            tl::enums::Document::Document(d) if d.id == doc => stickers::from_document(d),
            _ => None,
        });
        if let Some(copy) = copy {
            shared.store.note_sticker(&Record {
                hash: Some(item.file.hash.clone()),
                path: Some(item.file.path.to_string_lossy().into_owned()),
                keywords: Vec::new(),
                ..copy
            })?;
        }
    }
    Ok(())
}

/// What the server said about a single sticker.
enum Put {
    Done(Box<tl::types::messages::StickerSet>),
    /// It takes this one in no way.
    LeftOut,
    Full,
}

fn is_full(e: &Error) -> bool {
    is(e, "STICKERS_TOO_MUCH") || is(e, "STICKERPACK_STICKERS_TOO_MUCH")
}

/// Puts one sticker where it belongs, with less said about it, or uploaded
/// anew, when the server does not take it as it is.
async fn put(
    shared: &Shared,
    link: &Link,
    target: Target<'_>,
    item: &mut Item<'_>,
    first: Option<&str>,
) -> Result<Put> {
    loop {
        for (emoji, marked) in [(item.file.emoji.as_str(), true), (DEFAULT_EMOJI, true), (DEFAULT_EMOJI, false)] {
            if marked && emoji == DEFAULT_EMOJI && item.file.emoji == DEFAULT_EMOJI {
                continue;
            }
            let sticker = packed(item, emoji, marked, first);
            match send(shared, link, target, vec![sticker], std::slice::from_ref(item)).await {
                Ok(answer) => return Ok(Put::Done(Box::new(answer))),
                Err(e) if is_full(&e) => return Ok(Put::Full),
                Err(e) if is(&e, "STICKER_*") => {
                    log::info!("[telegram] a sticker for the copy of its pack: {e:#}");
                    tokio::time::sleep(PAUSE).await;
                }
                Err(e) if is(&e, "FILE_REFERENCE_*") && !item.fresh => break,
                Err(e) => return Err(e),
            }
        }
        // An old permit, or a document that sets do not take.
        let again = if item.fresh { None } else { item_of(shared, link, item.file, true).await? };
        let Some(again) = again else {
            log::warn!("[telegram] a sticker is left out of the copy of its pack: {}", item.file.path.display());
            return Ok(Put::LeftOut);
        };
        *item = again;
    }
}

/// Makes the set of a part, with all its stickers at once if the server takes
/// them so.
async fn create<'a>(
    shared: &Shared,
    link: &Link,
    mut part: OwnPack,
    title: &str,
    wanted: &[&'a File],
) -> Result<Done<'a>> {
    if part.short_name.is_empty() && !has_room(shared) {
        bail!(Refused(words::NO_ROOM_FOR_PACKS.into()));
    }
    let source = part.source.clone();
    let mut items = Vec::new();
    for file in wanted {
        items.extend(item_of(shared, link, file, false).await?);
    }
    let mut title = title.to_string();
    let mut names = 3;
    let mut together = true;
    let made = loop {
        if items.is_empty() {
            shared.store.drop_own_part(&part.source, part.part)?;
            return Ok(Done { set: None, over: Vec::new() });
        }
        if part.short_name.is_empty() {
            part.short_name = random_name()?;
        }
        let target = Target::New { part: &part, title: &title };
        let result = if together {
            let first = |i| (i == 0).then_some(source.as_str());
            let stickers = items.iter().enumerate().map(|(i, item)| packed(item, &item.file.emoji, true, first(i)));
            send(shared, link, target, stickers.collect(), &items).await.map(Some)
        } else {
            put(shared, link, target, &mut items[0], Some(&source)).await.map(|put| {
                items.remove(0);
                match put {
                    Put::Done(answer) => Some(*answer),
                    Put::LeftOut | Put::Full => None,
                }
            })
        };
        match result {
            Ok(Some(answer)) => break answer,
            Ok(None) => {}
            Err(e) if is(&e, "PACK_SHORT_NAME_OCCUPIED") && names > 0 => {
                // Ours if the answer to an earlier attempt got lost.
                if let Some(set) = find_copy(shared, link, &part).await? {
                    tokio::time::sleep(PAUSE).await;
                    return bring_up(shared, link, &part, set, &title, wanted).await;
                }
                names -= 1;
                part.short_name.clear();
            }
            Err(e) if is(&e, "PACK_SHORT_NAME_*") => {
                log::warn!("[telegram] copying a sticker pack: {e:#}");
                return Err(Refused(words::PACK_NAME_REFUSED.into()).into());
            }
            Err(e) if is(&e, "PACK_TITLE_INVALID") && title != titled("", part.part) => title = titled("", part.part),
            // One of them is at fault; which one shows when they go one by one.
            Err(e) if together && (is(&e, "STICKER_*") || is(&e, "FILE_REFERENCE_*") || is_full(&e)) => {
                together = false;
            }
            Err(e) => return Err(e),
        }
        tokio::time::sleep(PAUSE).await;
    };
    let tl::enums::StickerSet::Set(set) = &made.set;
    let set = OwnSet { id: set.id, access_hash: set.access_hash, number: 0, count: set.count };
    install(link, &set).await;
    let mut over = Vec::new();
    if !together {
        let target = Target::Known { part: &part, set: (set.id, set.access_hash) };
        for mut item in items {
            let file = item.file;
            if !over.is_empty() {
                over.push(file);
                continue;
            }
            tokio::time::sleep(PAUSE).await;
            if let Put::Full = put(shared, link, target, &mut item, None).await? {
                over.push(file);
            }
        }
    }
    Ok(Done { set: Some(set.id), over })
}

/// Looks up the address that was asked for; `None` when somebody else has it.
async fn find_copy(shared: &Shared, link: &Link, part: &OwnPack) -> Result<Option<tl::types::messages::StickerSet>> {
    let _guard = shared.own_sets.lock().await;
    let stickerset = tl::types::InputStickerSetShortName { short_name: part.short_name.clone() }.into();
    let answer = match link.call_now(&tl::functions::messages::GetStickerSet { stickerset, hash: 0 }).await {
        Ok(answer) => contents(answer)?,
        Err(e) if e.is("STICKERSET_INVALID") => return Ok(None),
        Err(e) => return Err(explain(e)),
    };
    let tl::enums::StickerSet::Set(s) = &answer.set;
    if !s.creator {
        return Ok(None);
    }
    record_copies(shared, part, &answer, &[])?;
    install(link, &OwnSet { id: s.id, access_hash: s.access_hash, number: 0, count: s.count }).await;
    Ok(Some(answer))
}

/// Which file each document of a copy is, by its mark: what it says, or else
/// what was recorded when it went there. Another document says nothing.
fn files_in(shared: &Shared, answer: &tl::types::messages::StickerSet) -> Result<HashMap<i64, String>> {
    let mut files: HashMap<i64, String> = marks(answer).into_iter().map(|(mark, doc)| (doc, mark)).collect();
    for doc in answer.documents.iter().map(tl::enums::Document::id) {
        if !files.contains_key(&doc)
            && let Some(hash) = shared.store.sticker(doc)?.and_then(|s| s.hash)
        {
            files.insert(doc, mark(&hash).to_string());
        }
    }
    Ok(files)
}

/// Asks for a change of a set of the account and takes note of what it holds
/// then.
async fn change<R>(shared: &Shared, link: &Link, request: &R) -> Result<tl::types::messages::StickerSet>
where
    R: tl::RemoteCall<Return = tl::enums::messages::StickerSet>,
{
    tokio::time::sleep(PAUSE).await;
    let _guard = shared.own_sets.lock().await;
    let answer = contents(link.call_now(request).await?)?;
    learn(shared, &answer)?;
    Ok(answer)
}

/// Makes the set of a part what it should be, with no more requests than it
/// takes.
async fn bring_up<'a>(
    shared: &Shared,
    link: &Link,
    part: &OwnPack,
    mut now: tl::types::messages::StickerSet,
    title: &str,
    wanted: &[&'a File],
) -> Result<Done<'a>> {
    let set = {
        let tl::enums::StickerSet::Set(s) = &now.set;
        (s.id, s.access_hash)
    };
    let is_wanted = |mark: &String| wanted.iter().any(|f| f.mark == *mark);
    let mut have = files_in(shared, &now)?;
    // The last one out would take the set with it, so those that leave wait for
    // the new ones when nothing else stays.
    let stays = have.values().any(is_wanted);
    if stays {
        now = remove_gone(shared, link, now, is_wanted).await?;
        have = files_in(shared, &now)?;
    }
    let mut over = Vec::new();
    for file in wanted.iter().filter(|f| !have.values().any(|mark| *mark == f.mark)) {
        if !over.is_empty() {
            over.push(*file);
            continue;
        }
        let Some(mut item) = item_of(shared, link, file, false).await? else { continue };
        tokio::time::sleep(PAUSE).await;
        match put(shared, link, Target::Known { part, set }, &mut item, None).await? {
            Put::Done(answer) => now = *answer,
            Put::LeftOut => {}
            Put::Full => over.push(*file),
        }
    }
    if !stays {
        let have = files_in(shared, &now)?;
        if have.len() == now.documents.len() && !have.values().any(is_wanted) {
            // Nothing of it is wanted any more, and nothing could take its place.
            delete(shared, link, &OwnPack { set: Some(set), ..part.clone() }).await?;
            return Ok(Done { set: None, over });
        }
        now = remove_gone(shared, link, now, is_wanted).await?;
    }
    let titles = [title.to_string(), titled("", part.part)];
    for title in &titles {
        let tl::enums::StickerSet::Set(s) = &now.set;
        if s.title == *title {
            break;
        }
        let stickerset = tl::types::InputStickerSetId { id: set.0, access_hash: set.1 }.into();
        let request = tl::functions::stickers::RenameStickerSet { stickerset, title: title.clone() };
        match change(shared, link, &request).await {
            Ok(answer) => {
                now = answer;
                break;
            }
            Err(e) if is(&e, "PACK_TITLE_INVALID") => {}
            Err(e) => return Err(e),
        }
    }
    now = arrange(shared, link, now, wanted).await?;
    say_source(shared, link, &now, &part.source).await?;
    Ok(Done { set: Some(set.0), over })
}

/// Takes out what its pack has no more, and second copies.
async fn remove_gone(
    shared: &Shared,
    link: &Link,
    mut now: tl::types::messages::StickerSet,
    is_wanted: impl Fn(&String) -> bool,
) -> Result<tl::types::messages::StickerSet> {
    let files = files_in(shared, &now)?;
    let mut seen = HashSet::new();
    let ids: Vec<i64> = now.documents.iter().map(tl::enums::Document::id).collect();
    for doc in ids {
        // One that nobody can tell the file of may be the user's own.
        let Some(mark) = files.get(&doc) else { continue };
        if is_wanted(mark) && seen.insert(mark) {
            continue;
        }
        let Some(sticker) = permit(&now, doc) else { continue };
        now = change(shared, link, &tl::functions::stickers::RemoveStickerFromSet { sticker: sticker.into() }).await?;
    }
    Ok(now)
}

/// Puts the stickers of a set in the order of its pack.
async fn arrange(
    shared: &Shared,
    link: &Link,
    mut now: tl::types::messages::StickerSet,
    wanted: &[&File],
) -> Result<tl::types::messages::StickerSet> {
    let files = files_in(shared, &now)?;
    let mut order: Vec<i64> = now.documents.iter().map(tl::enums::Document::id).collect();
    let place = |doc: &i64| files.get(doc).and_then(|mark| wanted.iter().position(|f| f.mark == *mark));
    let mut target = order.clone();
    // Those nobody knows stay behind the others.
    target.sort_by_key(|doc| place(doc).unwrap_or(usize::MAX));
    for (position, doc) in target.into_iter().enumerate() {
        let Some(at) = order.iter().position(|d| *d == doc).filter(|at| *at != position) else { continue };
        let Some(sticker) = permit(&now, doc) else { continue };
        let request =
            tl::functions::stickers::ChangeStickerPosition { sticker: sticker.into(), position: position as i32 };
        now = change(shared, link, &request).await?;
        order.remove(at);
        order.insert(position, doc);
    }
    Ok(now)
}

/// Makes the first sticker tell which pack this is a copy of, when the one that
/// did has left.
async fn say_source(
    shared: &Shared,
    link: &Link,
    now: &tl::types::messages::StickerSet,
    source: &str,
) -> Result<()> {
    if source_in(now).is_some() || marks(now).is_empty() {
        return Ok(());
    }
    let files = files_in(shared, now)?;
    let first = now.documents.iter().map(tl::enums::Document::id).find_map(|doc| Some((doc, files.get(&doc)?)));
    let Some((sticker, mark)) = first.and_then(|(doc, mark)| Some((permit(now, doc)?, mark))) else { return Ok(()) };
    let request = tl::functions::stickers::ChangeSticker {
        sticker: sticker.into(),
        emoji: None,
        mask_coords: None,
        keywords: Some(format!("{mark},{SOURCE}{source}")),
    };
    match change(shared, link, &request).await {
        Err(e) if passes(&e) => Err(e),
        // It only helps other devices.
        Err(e) => {
            log::info!("[telegram] marking the copy of a sticker pack: {e:#}");
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

/// Deletes a set that was made from here, for everybody who has it. It cannot
/// be brought back.
async fn delete(shared: &Shared, link: &Link, part: &OwnPack) -> Result<()> {
    let Some((id, access_hash)) = part.set else {
        return shared.store.drop_own_part(&part.source, part.part);
    };
    tokio::time::sleep(PAUSE).await;
    let _guard = shared.own_sets.lock().await;
    let stickerset = tl::types::InputStickerSetId { id, access_hash }.into();
    match link.call_now(&tl::functions::stickers::DeleteStickerSet { stickerset }).await {
        // Deleted by hand.
        Err(e) if !e.is("STICKERSET_INVALID") => Err(e.into()),
        _ => shared.store.drop_own_set(id),
    }
}

/// Takes one sticker out of the copy of a pack, and the copy away with the
/// last one.
async fn remove_from_copy(shared: &Shared, link: &Link, part: &OwnPack, doc: i64) -> Result<()> {
    let Some(set) = part.set else { return Ok(()) };
    let Some(now) = read(shared, link, set).await? else { return Ok(()) };
    let Some(sticker) = permit(&now, doc) else { return Ok(()) };
    if now.documents.len() > 1 {
        let request = tl::functions::stickers::RemoveStickerFromSet { sticker: sticker.into() };
        return learn(shared, &contents(link.call_now(&request).await.map_err(explain)?)?);
    }
    let stickerset = tl::types::InputStickerSetId { id: set.0, access_hash: set.1 }.into();
    match link.call_now(&tl::functions::stickers::DeleteStickerSet { stickerset }).await {
        Err(e) if !e.is("STICKERSET_INVALID") => Err(explain(e)),
        _ => shared.store.drop_own_set(set.0),
    }
}

/// Deletes the copy of a pack, by what `copy_pack` returned. What is gone
/// already, as after a pause between two of its sets, is no obstacle.
pub async fn remove_pack(shared: &Shared, remote: &str) -> Result<()> {
    let not_ours = || Error::from(Refused(words::PACK_NOT_OURS.into()));
    let ids: Vec<i64> = remote.split('+').map(str::parse).collect::<Result<_, _>>().map_err(|_| not_ours())?;
    let link = shared.online()?;
    let _one = shared.packs.copying.lock().await;
    // The sets that are there, unless one of them was never made from here.
    let known = || -> Result<Option<Vec<OwnPack>>> {
        let mut parts = shared.store.own_packs()?;
        parts.retain(|p| p.set.is_some_and(|(id, _)| ids.contains(&id)));
        for id in &ids {
            if !parts.iter().any(|p| p.set.is_some_and(|(set, _)| set == *id)) && !shared.store.is_gone_copy(*id)? {
                return Ok(None);
            }
        }
        Ok(Some(parts))
    };
    let parts = match known()? {
        Some(parts) => parts,
        None => {
            // This device may have been linked anew since.
            let _guard = shared.own_sets.lock().await;
            seek(shared, &link).await.map_err(or_wait)?;
            // Everybody who added a set loses it, so none is deleted that was
            // not made here, whoever asks.
            known()?.ok_or_else(not_ours)?
        }
    };
    let had_room = has_room(shared);
    let mut done = Ok(());
    for part in parts {
        done = delete(shared, &link, &part).await;
        if done.is_err() {
            break;
        }
    }
    if has_room(shared) != had_room {
        shared.account_changed();
    }
    done.map_err(|e| match e.downcast::<InvocationError>() {
        Ok(e) => errors::refused(e),
        Err(e) => e,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_random_and_follow_telegrams_rules() {
        let (a, b) = (random_name().unwrap(), random_name().unwrap());
        assert_ne!(a, b);
        for name in [a, b] {
            let random = name.strip_prefix("confluence_").unwrap();
            assert!(random.len() >= 16 && name.len() <= 64);
            assert!(random.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()), "{name}");
        }
    }

    #[test]
    fn titles_tell_the_own_sets() {
        for n in [1, 2, 30] {
            assert_eq!(number_of(&title(n)), Some(n));
        }
        for other in ["Confluences", "Confluence dos", "Confluence 1", "Confluence -2", "Cats", ""] {
            assert_eq!(number_of(other), None, "{other}");
        }
    }

    #[test]
    fn copies_tell_which_file_they_are() {
        let hash = "0123456789abcdef".repeat(4);
        let record = Record { doc: 4, ..Record::default() };
        let tl::enums::InputStickerSetItem::Item(sent) = item(&record, "🙂", Some(mark(&hash)));
        let said = sent.keywords.unwrap();
        // Telegram takes 64 characters of keywords for a sticker.
        assert!(is_mark(&said) && said.len() < 64 && hash.starts_with(&said));
        let tl::enums::InputStickerSetItem::Item(plain) = item(&record, "🙂", None);
        assert_eq!(plain.keywords, None);
        assert!(!is_mark("cat") && !is_mark(&hash) && !is_mark(&"g".repeat(said.len())));

        let word = |document_id, words: &[&str]| {
            tl::types::StickerKeyword { document_id, keyword: words.iter().map(|w| w.to_string()).collect() }.into()
        };
        let answer = tl::types::messages::StickerSet {
            set: crate::tests::sticker_set(77, TITLE, true),
            packs: Vec::new(),
            keywords: vec![
                word(4, &["cat", &said.to_uppercase()]),
                word(5, &["dog"]),
                word(6, &[&format!("cat,{said}")]),
            ],
            documents: vec![crate::tests::sticker_doc(4, "image/webp").into()],
        };
        assert_eq!(marks(&answer), [(said.clone(), 4), (said, 6)]);
        assert_eq!(permit(&answer, 4).map(|p| (p.id, p.access_hash)), Some((4, 40)));
        assert!(permit(&answer, 5).is_none());
    }

    #[test]
    fn only_what_the_server_would_not_have_is_tried_without_the_mark() {
        use grammers_mtsender::RpcError;
        let rpc = |code, message: &str| {
            let e = RpcError::from(tl::types::RpcError { error_code: code, error_message: message.into() });
            explain(InvocationError::Rpc(e))
        };
        assert!(refused(&rpc(400, "STICKER_KEYWORDS_INVALID")));
        assert!(!refused(&rpc(420, "FLOOD_WAIT_30")));
        assert!(!refused(&explain(InvocationError::Dropped("x"))));
    }

    #[test]
    fn a_long_first_run_is_paced() {
        const NOW: Timestamp = 1_800_000_000_000;
        const SECOND: Timestamp = 1000;
        let seconds = |wait: Duration| wait.as_secs();
        // A few packs go at full speed, however large.
        let packs = |numbers: std::ops::Range<i32>| numbers.map(|n| n.to_string()).collect::<Vec<_>>();
        let mut pace = Pace { waiting: packs(0..3), ..Pace::default() };
        for i in 0..50 {
            Pace::note(&mut pace.uploads, NOW + i);
        }
        assert_eq!((pace.before_set(NOW + 50), pace.before_upload(NOW + 50)), (Duration::ZERO, Duration::ZERO));
        // With all of them switched on it is one set a minute,
        pace.waiting = packs(0..40);
        assert_eq!(pace.before_set(NOW), Duration::ZERO);
        pace.note_set("0", NOW);
        assert_eq!(seconds(pace.before_set(NOW + 20 * SECOND)), 40);
        assert_eq!(pace.before_set(NOW + MINUTE), Duration::ZERO);
        // and twenty files.
        pace.uploads.clear();
        for i in 0..19 {
            assert_eq!(pace.before_upload(NOW + i * SECOND), Duration::ZERO);
            Pace::note(&mut pace.uploads, NOW + i * SECOND);
        }
        Pace::note(&mut pace.uploads, NOW + 19 * SECOND);
        assert_eq!(seconds(pace.before_upload(NOW + 20 * SECOND)), 40);
        assert_eq!(pace.before_upload(NOW + MINUTE), Duration::ZERO);
        // The last ones of a long run are still part of it.
        pace.waiting = packs(3..4);
        for (i, source) in (1..3).zip(["1", "2"]) {
            pace.note_set(source, NOW + i * MINUTE);
        }
        assert_eq!(seconds(pace.before_set(NOW + 2 * MINUTE + SECOND)), 59);
        assert_eq!(pace.before_set(NOW + 2 * MINUTE + CROWD_AGE), Duration::ZERO);

        // One pack that takes several sets is no long run.
        let mut large = Pace { waiting: packs(0..1), ..Pace::default() };
        for i in 0..4 {
            assert_eq!((large.before_set(NOW + i), large.before_upload(NOW + i)), (Duration::ZERO, Duration::ZERO));
            large.note_set("0", NOW + i);
            (0..120).for_each(|_| Pace::note(&mut large.uploads, NOW + i));
        }
        // Nor is it when another one follows.
        large.waiting = packs(1..2);
        assert_eq!(large.before_set(NOW + 5), Duration::ZERO);

        // Only a long pause stops everything until it is over.
        pace.paused(LONG_PAUSE, NOW);
        assert_eq!(pace.rest(NOW), None);
        pace.paused(7200, NOW);
        assert_eq!(pace.rest(NOW + MINUTE).map(seconds), Some(7140));
        assert_eq!(pace.rest(NOW + 120 * MINUTE), None);
    }

    #[test]
    fn titles_are_cut_with_their_number() {
        assert_eq!((titled(" Cats ", 1), titled("Cats", 2)), ("Cats".to_string(), "Cats 2".to_string()));
        assert_eq!((titled("", 1), titled(" ", 3)), ("Stickers".to_string(), "Stickers 3".to_string()));
        let long = titled(&"é".repeat(80), 12);
        assert!(long.chars().count() == TITLE_LENGTH && long.ends_with("é 12"));
    }

    #[test]
    fn a_pack_tells_where_it_came_from() {
        let source = source_of("whatsapp:cats");
        assert!(source.len() == SOURCE_LENGTH && is_hex(&source) && source != source_of("signal:cats"));
        let said = |words: &str| {
            let keyword = tl::types::StickerKeyword { document_id: 4, keyword: vec![words.into()] };
            source_in(&tl::types::messages::StickerSet {
                set: crate::tests::sticker_set(77, "Cats", true),
                packs: Vec::new(),
                keywords: vec![keyword.into()],
                documents: vec![crate::tests::sticker_doc(4, "image/webp").into()],
            })
        };
        assert_eq!(said(&format!("cat, {SOURCE}{source}")), Some(source));
        assert!(said("src").is_none() && said("srcabc").is_none() && said("cat").is_none());
        assert!(is_our_name(&random_name().unwrap()) && !is_our_name("confluence_cats") && !is_our_name("cats"));
    }

    #[test]
    fn emojis_are_picked_among_the_words() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(emoji(&words(&["cat", "gato", "猫", "😺", "🎉"])), "😺");
        assert_eq!(emoji(&words(&["❤️"])), "❤️");
        assert_eq!(emoji(&words(&["cat"])), DEFAULT_EMOJI);
        assert_eq!(emoji(&[]), DEFAULT_EMOJI);
    }
}
