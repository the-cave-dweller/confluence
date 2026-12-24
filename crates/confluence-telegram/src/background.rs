//! Slow work on chats, one piece at a time so that nothing floods the server.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Error, Result};
use tokio::sync::mpsc;

use crate::ids::MessageRef;
use crate::link::{Link, cause, flood_wait, is_network, is_revoked};
use crate::shared::Shared;
use crate::{config, dialogs, drafts, focus, folders, kinds, media, messages, pages, replies, screen};

/// Between two pieces of work.
pub const PAUSE: Duration = Duration::from_millis(250);
/// Before trying again after a network failure.
const NETWORK_PAUSE: Duration = Duration::from_secs(5);
const TRIES: u32 = 4;
const LONGEST_FLOOD: u32 = 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Errand {
    /// Ask what the server allows.
    Config,
    /// Read the chat list again.
    Sync,
    /// Read one more page of the whole list, of this folder.
    Walk(i32),
    /// Ask for the pinned chats of this folder.
    Pins(i32),
    /// Ask for the folders the user made.
    Folders,
    /// Ask for what was written and not sent.
    Drafts,
    /// Fetch what a chat got while away.
    CatchUp(i64),
    /// Fetch the first page of a chat.
    Fill(i64),
    /// Read a single chat again.
    Refresh(i64),
    /// Fetch the picture of a chat.
    Avatar(i64),
    /// Same, as large as there is, for the page about the chat.
    Picture(i64),
    /// Fetch the still picture of a sticker that moves.
    Thumbnail { chat: i64, id: MessageRef },
    /// Fetch the picture of the page a message links to.
    Preview { chat: i64, id: MessageRef },
    /// Ask for what the messages of a chat answer.
    Originals(i64),
    /// Ask which messages of a chat are pinned.
    Pinned(i64),
    /// Tell which posts of a channel were on screen.
    Views(i64),
    /// Tell that a message is here, to whoever paid to know.
    Delivered { chat: i64, id: i32 },
    /// Tell that what can be seen only once was looked at.
    Opened { chat: i64, id: MessageRef },
}

impl Errand {
    /// Pictures wait until the messages are here, but for the one somebody
    /// looks at.
    fn slow(&self) -> bool {
        matches!(self, Errand::Avatar(_) | Errand::Thumbnail { .. } | Errand::Preview { .. })
    }
}

/// Waits for a connection.
pub async fn connection(shared: &Shared) -> Arc<Link> {
    let mut link = shared.watch_link();
    loop {
        if let Ok(link) = link.wait_for(Option::is_some).await
            && let Some(link) = link.clone()
        {
            return link;
        }
        tokio::time::sleep(NETWORK_PAUSE).await;
    }
}

/// How long to wait before trying again, or `None` when it would not help.
pub fn retry_after(e: &Error) -> Option<Duration> {
    if let Some(seconds) = flood_wait(e) {
        return (seconds <= LONGEST_FLOOD).then(|| Duration::from_secs(u64::from(seconds) + 1));
    }
    let cause = cause(e)?;
    (is_network(cause) || is_revoked(cause)).then_some(NETWORK_PAUSE)
}

/// Does something with the connection, again after failures that pass.
pub async fn persist<T, F: Future<Output = Result<T>>>(shared: &Shared, work: impl Fn(Arc<Link>) -> F) -> Result<T> {
    let mut tries = 1;
    loop {
        let link = connection(shared).await;
        match work(link).await {
            Err(e) => match retry_after(&e).filter(|_| tries < TRIES) {
                Some(wait) => tokio::time::sleep(wait).await,
                None => return Err(e),
            },
            done => return done,
        }
        tries += 1;
    }
}

pub async fn run(shared: Arc<Shared>, mut todo: mpsc::UnboundedReceiver<Errand>) {
    focus::restore(&shared);
    let mut quick = VecDeque::new();
    let mut slow = VecDeque::new();
    loop {
        if quick.is_empty() && slow.is_empty() {
            let Some(errand) = todo.recv().await else { return };
            sort(errand, &mut quick, &mut slow);
        }
        while let Ok(errand) = todo.try_recv() {
            sort(errand, &mut quick, &mut slow);
        }
        let Some(errand) = quick.pop_front().or_else(|| slow.pop_front()) else { continue };
        let shared = &shared;
        let result = persist(shared, |link| {
            let errand = errand.clone();
            async move {
                match errand {
                    Errand::Config => config::fetch(shared, &link).await,
                    Errand::Sync => dialogs::sync(shared, &link).await,
                    Errand::Walk(folder) => dialogs::walk(shared, &link, folder).await,
                    Errand::Pins(folder) => dialogs::fetch_pins(shared, &link, folder).await,
                    Errand::Folders => folders::fetch(shared, &link).await,
                    Errand::Drafts => drafts::fetch(shared, &link).await,
                    Errand::CatchUp(chat) => dialogs::catch_up(shared, &link, chat).await,
                    Errand::Fill(chat) => dialogs::fill(shared, &link, chat).await,
                    Errand::Refresh(chat) => dialogs::refresh(shared, &link, chat).await,
                    Errand::Avatar(id) => media::fetch_avatar(shared, &link, id).await,
                    Errand::Picture(id) => media::fetch_picture(shared, &link, id).await,
                    Errand::Thumbnail { chat, id } => media::fetch_thumbnail(shared, &link, chat, id).await,
                    Errand::Preview { chat, id } => kinds::fetch_picture(shared, &link, chat, id).await,
                    Errand::Originals(chat) => replies::fetch(shared, &link, chat).await,
                    Errand::Pinned(chat) => pages::find_pinned(shared, &link, chat).await,
                    Errand::Views(chat) => screen::tell_views(shared, &link, chat).await,
                    Errand::Delivered { chat, id } => screen::tell_delivery(shared, &link, chat, id).await,
                    Errand::Opened { chat, id } => messages::open(shared, &link, chat.into(), id).await,
                }
            }
        })
        .await;
        if let Err(e) = result {
            log::warn!("[telegram] {errand:?}: {e:#}");
        }
        tokio::time::sleep(PAUSE).await;
    }
}

fn sort(errand: Errand, quick: &mut VecDeque<Errand>, slow: &mut VecDeque<Errand>) {
    let queue = if errand.slow() { slow } else { quick };
    if !queue.contains(&errand) {
        queue.push_back(errand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_wait_and_repeated_work_is_done_once() {
        let (mut quick, mut slow) = (VecDeque::new(), VecDeque::new());
        for e in [Errand::Avatar(1), Errand::Sync, Errand::Avatar(1), Errand::Sync, Errand::CatchUp(1)] {
            sort(e, &mut quick, &mut slow);
        }
        assert_eq!(quick, [Errand::Sync, Errand::CatchUp(1)]);
        assert_eq!(slow, [Errand::Avatar(1)]);
    }
}
