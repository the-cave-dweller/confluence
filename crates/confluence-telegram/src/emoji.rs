//! Custom emoji: small pictures in texts and reactions, which Telegram keeps as
//! documents and names by their number.
//!
//! Those of the chat on screen are asked for, many at once, and downloaded.
//! Whatever showed the plain character meanwhile is told again when the picture
//! is here. The daemon calls one `emoji:<number>`, and one of a pack in the
//! library `emoji:<hash of its file>`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use confluence_core::model::*;
use grammers_tl_types as tl;

use crate::background::{PAUSE, retry_after};
use crate::ids::MessageRef;
use crate::link::Link;
use crate::shared::{Shared, check};
use crate::stickers::{self, Errand};
use crate::store::EMOJI_TRIES;
use crate::{focus, updates};

/// How many of the newest messages of a chat are looked through.
const MESSAGES: u32 = 50;
/// What is wanted within this time is asked for together.
const GATHER: Duration = Duration::from_millis(200);
/// Documents the server gives for one request.
const BATCH: usize = 100;

/// Whether an `Errand::Emoji` is on its way.
pub type Gathering = AtomicBool;

/// The number in the name of a custom emoji.
fn number(name: &str) -> Option<i64> {
    name.strip_prefix("emoji:")?.parse().ok()
}

/// The document that a name of the daemon stands for.
pub fn document(shared: &Shared, name: &str) -> Option<i64> {
    let hash = name.strip_prefix("emoji:").filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    match hash {
        Some(hash) => check("reading the custom emoji", shared.store.emoji_with(hash)),
        None => number(name),
    }
}

/// The picture of a custom emoji, when it is here.
pub fn file(shared: &Shared, id: i64) -> Option<String> {
    let kept = check("reading the custom emoji", shared.store.emoji_file(id));
    // One of a pack may have come with it.
    let kept = kept.or_else(|| check("reading a sticker", shared.store.sticker(id))?.path);
    kept.filter(|path| Path::new(path).exists())
}

/// Same, by its name.
pub fn picture(shared: &Shared, name: &str) -> Option<String> {
    file(shared, number(name)?)
}

/// Puts the pictures that are here into what a message shows. The others stay
/// characters.
pub fn dress(shared: &Shared, message: &mut Message) {
    for entity in message.entities.iter_mut().filter(|e| e.value.is_none()) {
        entity.value = entity.emoji.as_deref().and_then(|name| picture(shared, name));
    }
    for reaction in message.reactions.iter_mut().filter(|r| r.picture.is_none()) {
        reaction.picture = picture(shared, &reaction.emoji);
    }
}

/// The custom emoji that a message shows without their picture.
fn missing(message: &Message) -> Vec<i64> {
    let written = message.entities.iter().filter(|e| e.value.is_none()).filter_map(|e| number(e.emoji.as_deref()?));
    let reacted = message.reactions.iter().filter(|r| r.picture.is_none()).filter_map(|r| number(&r.emoji));
    written.chain(reacted).collect()
}

/// These messages, the oldest first, are shown: when their chat is the one on
/// screen, the pictures that they lack are fetched.
pub fn shown(shared: &Shared, chat: i64, messages: &[Message]) {
    if focus::focused(shared) != Some(chat) {
        return;
    }
    let mut wanted = Vec::new();
    for message in messages.iter().rev().take(MESSAGES as usize) {
        let Ok(id) = MessageRef::parse(&message.id) else { continue };
        for doc in missing(message) {
            check("saving a custom emoji", shared.store.await_emoji(doc, chat, Some(id)));
            wanted.push(doc);
        }
    }
    want(shared, &wanted);
}

/// A chat came on screen.
pub fn opened(shared: &Shared, chat: i64) {
    let read = |id: &MessageRef| shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string());
    let mut messages = Vec::new();
    for id in check("reading the messages", shared.store.latest(chat, MESSAGES)) {
        let Some(mut message) = read(&id) else { continue };
        if !missing(&message).is_empty() {
            // Some may have come for another chat.
            updates::change(shared, chat, id, |m| {
                dress(shared, m);
                message = m.clone();
            });
        }
        messages.push(message);
    }
    messages.reverse();
    shown(shared, chat, &messages);
    let Some(known) = shared.host.get_chat(&shared.account, &chat.to_string()) else { return };
    let allowed = known.limits.iter().flat_map(|l| l.reactions.iter().flatten());
    let wanted: Vec<i64> = allowed.chain(&known.emoji).filter_map(|name| number(name)).collect();
    let wanted: Vec<i64> = wanted.into_iter().filter(|doc| file(shared, *doc).is_none()).collect();
    for doc in &wanted {
        check("saving a custom emoji", shared.store.await_emoji(*doc, chat, None));
    }
    want(shared, &wanted);
}

/// Has the pictures of these brought here, unless they were asked for too often.
fn want(shared: &Shared, wanted: &[i64]) {
    let mut any = false;
    for doc in wanted {
        any |= check("saving a custom emoji", shared.store.want_emoji(*doc));
    }
    if any && !shared.gathering_emoji.swap(true, Ordering::Relaxed) {
        shared.sticker_errand_after(GATHER, Errand::Emoji);
    }
}

/// Asks which documents the wanted ones are.
pub async fn ask(shared: &Shared, link: &Link) -> Result<()> {
    // What is wanted from here on is for the next time.
    shared.gathering_emoji.store(false, Ordering::Relaxed);
    for batch in shared.store.unknown_emoji()?.chunks(BATCH) {
        let request = tl::functions::messages::GetCustomEmojiDocuments { document_id: batch.to_vec() };
        let answer = link.call_now(&request).await?;
        for sticker in stickers::records(&answer) {
            shared.store.note_sticker(&sticker)?;
        }
        for document in &answer {
            let tl::enums::Document::Document(d) = document else { continue };
            let emoji = d.attributes.iter().find_map(|a| match a {
                tl::enums::DocumentAttribute::CustomEmoji(e) => Some(e),
                _ => None,
            });
            if let Some(emoji) = emoji {
                shared.store.note_emoji(d.id, &emoji.alt, emoji.text_color)?;
            }
        }
        for doc in batch {
            if shared.store.sticker(*doc)?.is_none() {
                shared.store.emoji_tried(*doc, true)?;
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    Ok(())
}

/// Downloads the picture of one, and shows it wherever it is waited for.
pub async fn fetch(shared: &Shared, link: Arc<Link>, doc: i64) -> Result<()> {
    let Some(sticker) = shared.store.sticker(doc)? else { return Ok(()) };
    // Counted first, so that a file that breaks us is not tried forever.
    shared.store.emoji_tried(doc, true)?;
    match stickers::get(shared, &link, sticker).await {
        Ok(path) => {
            shared.store.set_emoji_file(doc, &path.to_string_lossy())?;
            arrived(shared, doc);
            // It may be in a pack of the library too.
            stickers::deliver(shared, doc, &path)
        }
        Err(e) => {
            if retry_after(&e).is_some() {
                shared.store.emoji_tried(doc, false)?;
            } else if stickers::is_unconvertible(&e) {
                for _ in 0..EMOJI_TRIES {
                    shared.store.emoji_tried(doc, true)?;
                }
            }
            Err(e)
        }
    }
}

/// The picture of a custom emoji is here.
fn arrived(shared: &Shared, doc: i64) {
    for (chat, message) in check("reading the custom emoji", shared.store.take_emoji_waits(doc)) {
        match message {
            Some(id) => updates::change(shared, chat, id, |m| dress(shared, m)),
            None => shared.update_known_chat(chat, |c| {
                if c.emoji_picture.is_none() {
                    c.emoji_picture = c.emoji.as_deref().and_then(|name| picture(shared, name));
                }
            }),
        }
    }
}

