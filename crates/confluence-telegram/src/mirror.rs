//! Keeps stickers of other networks on the account, in sticker sets of its
//! own, so that the user's other Telegram devices have them.
//!
//! Favourites would not do: only five fit. Sets take 120 stickers each, still
//! and moving ones together.
//!
//! Every copy carries the start of its file's hash as a keyword. That is what
//! tells this device once it was linked anew, and any other device of the
//! account running this program, which file a document of a set is.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, bail};
use grammers_client::InvocationError;
use grammers_tl_types as tl;

use crate::background::PAUSE;
use crate::link::{Link, cause, explain, is};
use crate::media;
use crate::shared::Shared;
use crate::stickers::{self, Record, file_hash};
use crate::store::{MARK, OwnSet, mark};

/// Stickers that fit in one set.
const SET_SIZE: i32 = 120;
/// Sets the account may end up with.
const MAX_SETS: i32 = 100;
const TITLE: &str = "Confluence";
/// Kept once the own sets were read for what they hold.
const SURVEYED: &str = "own_sets_read";
/// "confluence_" and 24 random letters and digits. Telegram takes up to 64,
/// starting with a letter and without two underscores in a row.
const NAME_LENGTH: usize = 33;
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
    let mut source = std::fs::File::open("/dev/urandom").context("the system's random source")?;
    let mut name = String::from("confluence_");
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

fn is_mark(word: &str) -> bool {
    word.len() == MARK && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The documents of a set that say which file they are, each with its mark.
fn marks(answer: &tl::types::messages::StickerSet) -> Vec<(String, i64)> {
    let mut found = Vec::new();
    for tl::enums::StickerKeyword::Keyword(k) in &answer.keywords {
        let words = k.keyword.iter().flat_map(|w| w.split(',')).map(|w| w.trim().to_ascii_lowercase());
        found.extend(words.filter(|w| is_mark(w)).take(1).map(|mark| (mark, k.document_id)));
    }
    found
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
        tl::enums::messages::StickerSet::NotModified => bail!("Telegram did not return the sticker pack"),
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
    if known.iter().any(|s| s.pack.is_some()) {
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
    let number = (1..=MAX_SETS).find(|n| !used.contains(n)).context("there is no room for more sticker packs")?;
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
    bail!("Telegram did not take a name for the sticker pack")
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
        let request = tl::functions::messages::GetStickerSet { stickerset: input(&set), hash: 0 };
        match link.call_now(&request).await {
            Ok(answer) => learn(shared, &contents(answer)?)?,
            Err(e) if e.is("STICKERSET_INVALID") => shared.store.drop_own_set(set.id)?,
            Err(e) => return Err(explain(e)),
        }
        tokio::time::sleep(PAUSE).await;
    }
    shared.store.set_number(SURVEYED, 1)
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
    if let Some(set) = shared.store.own_sets()?.into_iter().find(|s| s.id == info.id) {
        shared.store.save_own_set(&OwnSet { count: documents.len() as i32, ..set })?;
    }
    Ok(())
}

/// Looks for own sets among the installed ones. Returns whether there were
/// any new.
async fn seek(shared: &Shared, link: &Link) -> Result<bool> {
    match link.call_now(&tl::functions::messages::GetAllStickers { hash: 0 }).await.map_err(explain)? {
        tl::enums::messages::AllStickers::Stickers(s) => adopt(shared, &s.sets),
        tl::enums::messages::AllStickers::NotModified => Ok(false),
    }
}

/// Takes over the sets this account made under our title.
pub fn adopt(shared: &Shared, sets: &[tl::enums::StickerSet]) -> Result<bool> {
    let known = shared.store.own_sets()?;
    let mut found = false;
    for tl::enums::StickerSet::Set(s) in sets {
        let Some(number) = number_of(&s.title).filter(|_| s.creator && !s.masks && !s.emojis) else { continue };
        if !known.iter().any(|k| k.id == s.id) {
            shared.store.save_own_set(&OwnSet { id: s.id, access_hash: s.access_hash, number, count: s.count })?;
            found = true;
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
    let doc = if ids.contains(&record.doc) { record.doc } else { *ids.last().context("the sticker pack is empty")? };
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
            bail!("the account's own sticker packs hold copies that cannot be told apart; this one may be among them");
        }
        return Ok(());
    };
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
    fn emojis_are_picked_among_the_words() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(emoji(&words(&["cat", "gato", "猫", "😺", "🎉"])), "😺");
        assert_eq!(emoji(&words(&["❤️"])), "❤️");
        assert_eq!(emoji(&words(&["cat"])), DEFAULT_EMOJI);
        assert_eq!(emoji(&[]), DEFAULT_EMOJI);
    }
}
