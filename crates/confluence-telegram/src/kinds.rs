//! What a message brings besides its text and is no file of its own: for now
//! the page behind a link.
//!
//! The page itself is never asked for anything. What is shown of it, picture
//! included, comes from Telegram.

use std::path::PathBuf;

use anyhow::Result;
use confluence_core::model::*;
use grammers_tl_types as tl;
use tl::Serializable;
use tl::enums::MessageMedia;

use crate::background::Errand;
use crate::convert::Size;
use crate::ids::MessageRef;
use crate::link::{Link, is};
use crate::shared::{Shared, check, now_ms};
use crate::{convert, focus, media, updates};

/// The picture of a page in a message older than this waits until somebody
/// looks at it.
const RECENT: i64 = 24 * 3600 * 1000;

fn some(text: &Option<String>) -> Option<String> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

/// The picture of a page in the size that is shown, and where it goes.
fn picture(shared: &Shared, page: &tl::types::WebPage) -> Option<(tl::types::Photo, Size, PathBuf)> {
    let Some(tl::enums::Photo::Photo(photo)) = &page.photo else { return None };
    let sizes = convert::sizes(&photo.sizes);
    let named = |name: &str| sizes.iter().find(|s| s.name == name);
    let size = named("x").or_else(|| named("m")).cloned().or_else(|| convert::largest(&photo.sizes))?;
    let path = shared.media_dir().join(format!("thumb-page-{}.jpg", photo.id));
    Some((photo.clone(), size, path))
}

/// The page behind a link, as far as it is here.
pub fn page(shared: &Shared, m: &tl::types::MessageMediaWebPage) -> Option<LinkPreview> {
    let tl::enums::WebPage::Page(page) = &m.webpage else { return None };
    let image = picture(shared, page).map(|(_, _, path)| path).filter(|path| path.exists());
    Some(LinkPreview {
        url: page.url.clone(),
        site: some(&page.site_name),
        title: some(&page.title).or_else(|| some(&page.author)),
        description: some(&page.description),
        image: image.map(|path| path.to_string_lossy().into_owned()),
    })
}

/// Same for a message from this time. What is not here yet arrives later.
pub fn preview(
    shared: &Shared,
    chat: i64,
    id: MessageRef,
    ts: Timestamp,
    media: Option<&MessageMedia>,
) -> Option<LinkPreview> {
    let Some(MessageMedia::WebPage(m)) = media else { return None };
    if let tl::enums::WebPage::Pending(page) = &m.webpage {
        check("saving a web page", shared.store.await_page(page.id, chat, id, now_ms()));
    }
    let preview = page(shared, m)?;
    let seen = || ts > now_ms() - RECENT || focus::focused(shared) == Some(chat);
    if preview.image.is_none() && has_picture(shared, m) && seen() {
        shared.errand(Errand::Preview { chat, id });
    }
    Some(preview)
}

fn has_picture(shared: &Shared, m: &tl::types::MessageMediaWebPage) -> bool {
    matches!(&m.webpage, tl::enums::WebPage::Page(page) if picture(shared, page).is_some())
}

/// The page of a message that is here.
fn stored(shared: &Shared, chat: i64, id: MessageRef) -> Result<Option<tl::types::MessageMediaWebPage>> {
    let media = shared.store.body(chat, id)?.map(|body| convert::decode(&body)).transpose()?;
    Ok(match media {
        Some(MessageMedia::WebPage(m)) => Some(m),
        _ => None,
    })
}

/// Fetches the pictures that these messages still lack, now that somebody
/// looks at them.
pub fn complete(shared: &Shared, chat: i64, messages: &[MessageRef]) {
    for id in messages {
        let shown = shared.host.get_message(&shared.account, &chat.to_string(), &id.to_string());
        let lacks = shown.is_some_and(|m| m.preview.is_some_and(|p| p.image.is_none()));
        let page = lacks.then(|| check("reading a message", stored(shared, chat, *id))).flatten();
        if page.is_some_and(|page| has_picture(shared, &page)) {
            shared.errand(Errand::Preview { chat, id: *id });
        }
    }
}

/// The poll in a message, as it was last told.
pub fn poll(shared: &Shared, chat: i64, id: MessageRef) -> Option<tl::types::MessageMediaPoll> {
    let body = check("reading a message", shared.store.body(chat, id))?;
    match check("reading a message", convert::decode(&body).map(Some))? {
        MessageMedia::Poll(poll) => Some(*poll),
        _ => None,
    }
}

/// Somebody voted, or a poll came to its end.
pub fn poll_changed(shared: &Shared, chat: i64, id: MessageRef, news: &tl::types::UpdateMessagePoll) {
    let Some(mut known) = poll(shared, chat, id) else { return };
    let tl::enums::Poll::Poll(before) = &known.poll;
    if before.id != news.poll_id {
        return;
    }
    if let Some(poll) = &news.poll {
        known.poll = poll.clone();
    }
    let tl::enums::PollResults::Results(results) = &news.results;
    // Told to many at once, they leave out what I voted for.
    if !results.min {
        known.results = news.results.clone();
    }
    check("saving a poll", shared.store.set_body(chat, id, Some(&MessageMedia::from(known).to_bytes())));
}

/// The server has read a page that messages were waiting for.
pub fn arrived(shared: &Shared, news: &tl::enums::WebPage) {
    let number = |page: &tl::enums::WebPage| match page {
        tl::enums::WebPage::Page(p) => Some(p.id),
        tl::enums::WebPage::Pending(p) => Some(p.id),
        tl::enums::WebPage::Empty(p) => Some(p.id),
        tl::enums::WebPage::NotModified(_) => None,
    };
    let Some(page) = number(news).filter(|_| !matches!(news, tl::enums::WebPage::Pending(_))) else { return };
    for (chat, id) in check("reading a web page", shared.store.awaiting_page(page)) {
        // An edit may have brought another one since.
        let waiting = check("reading a message", stored(shared, chat, id)).filter(|m| number(&m.webpage) == Some(page));
        let Some(waiting) = waiting else { continue };
        let media = MessageMedia::from(tl::types::MessageMediaWebPage { webpage: news.clone(), ..waiting });
        check("saving a web page", shared.store.set_body(chat, id, Some(&media.to_bytes())));
        updates::change(shared, chat, id, |m| m.preview = preview(shared, chat, id, m.ts, Some(&media)));
    }
    check("saving a web page", shared.store.page_came(page));
}

/// Fetches the picture of the page in a message.
pub async fn fetch_picture(shared: &Shared, link: &Link, chat: i64, id: MessageRef) -> Result<()> {
    let mut renewed = false;
    loop {
        let Some(m) = stored(shared, chat, id)? else { return Ok(()) };
        let tl::enums::WebPage::Page(read) = &m.webpage else { return Ok(()) };
        let Some((photo, size, path)) = picture(shared, read) else { return Ok(()) };
        if !path.exists() {
            match media::fetch_photo(link, &photo, &size, &path).await {
                Err(e) if is(&e, "FILE_REFERENCE_*") && !renewed => {
                    updates::read_again(shared, link, chat, id).await?;
                    renewed = true;
                    continue;
                }
                done => done?,
            }
        }
        updates::change(shared, chat, id, |shown| shown.preview = page(shared, &m));
        return Ok(());
    }
}
