//! What the user is doing in a chat, told the way the network expects: again
//! every five seconds as long as it goes on, and not to everybody.

use std::sync::Arc;
use std::time::{Duration, Instant};

use confluence_core::model::MediaKind;
use grammers_client::InvocationError;
use grammers_tl_types as tl;
use tl::enums::SendMessageAction as Action;
use tokio::task::AbortHandle;

use crate::ids::{ChatRef, Thread};
use crate::link::Link;
use crate::peers::{Kind, Peer, Status};
use crate::shared::{Shared, lock, now_ms};

const AGAIN: Duration = Duration::from_secs(5);
/// The daemon says it is over, but may not get to it.
const FORGOTTEN: Duration = Duration::from_secs(6);
/// Who left this many seconds ago does not look at the chat.
const LEFT: i64 = 30;

/// Something the user is doing now.
pub struct Doing {
    chat: ChatRef,
    recording: bool,
    /// When that was last said.
    last: Instant,
    task: AbortHandle,
}

impl Drop for Doing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Whether anybody there would see it. `now` in seconds.
fn reaches(me: i64, peer: &Peer, now: i64) -> bool {
    let gone = match peer.status {
        Some(Status::Offline { since }) => now - i64::from(since) > LEFT,
        Some(Status::Online { until }) => now - i64::from(until) > LEFT,
        _ => false,
    };
    peer.id != me && !peer.bot && peer.kind != Kind::Channel && !gone
}

fn is_seen(shared: &Shared, chat: ChatRef) -> bool {
    shared.privacy().typing && shared.peer(chat.peer).is_some_and(|p| reaches(shared.me(), &p, now_ms() / 1000))
}

/// One that comes late is wrong, so it does not wait for the server.
async fn say(shared: &Shared, link: &Link, chat: ChatRef, action: Action) -> Result<(), InvocationError> {
    let Ok(peer) = shared.input(chat.peer) else { return Ok(()) };
    let top_msg_id = match chat.thread {
        Some(Thread::Message(root)) => Some(root),
        _ => None,
    };
    link.call_now(&tl::functions::messages::SetTyping { peer, top_msg_id, action }).await.map(|_| ())
}

async fn say_or_log(shared: &Shared, chat: ChatRef, action: Action) {
    let Ok(link) = shared.online() else { return };
    if let Err(e) = say(shared, &link, chat, action).await {
        log::info!("[telegram] telling what goes on in a chat: {e}");
    }
}

/// The user writes or records in a chat, or does not any more.
pub fn set(shared: &Arc<Shared>, chat: ChatRef, recording: bool, active: bool) {
    let mut doing = lock(&shared.typing);
    let same = |d: &Doing| (d.chat, d.recording) == (chat, recording);
    if !active {
        // Nothing to take back of what nobody was told, or of the other thing.
        if doing.take_if(|d| same(d)).is_some() {
            let shared = shared.clone();
            shared.runtime.clone().spawn(async move {
                say_or_log(&shared, chat, Action::SendMessageCancelAction).await;
            });
        }
        return;
    }
    if shared.online().is_err() || !is_seen(shared, chat) {
        *doing = None;
        return;
    }
    if let Some(d) = doing.as_mut().filter(|d| same(d)) {
        d.last = Instant::now();
        return;
    }
    let teller = shared.clone();
    let task = shared.runtime.spawn(async move {
        loop {
            let action =
                if recording { Action::SendMessageRecordAudioAction } else { Action::SendMessageTypingAction };
            say_or_log(&teller, chat, action).await;
            tokio::time::sleep(AGAIN).await;
            if lock(&teller.typing).take_if(|d| d.last.elapsed() > FORGOTTEN).is_some() {
                return;
            }
        }
    });
    *doing = Some(Doing { chat, recording, last: Instant::now(), task: task.abort_handle() });
}

/// Something is sent to the chat, which says enough.
pub fn over(shared: &Shared, chat: ChatRef) {
    lock(&shared.typing).take_if(|d| d.chat == chat);
}

/// Stops telling, for good or until the next time.
pub fn stop(shared: &Shared) {
    *lock(&shared.typing) = None;
}

/// What the others see while a file goes up.
fn upload_action(kind: MediaKind, round: bool, percent: i32) -> Option<Action> {
    let progress = percent.clamp(0, 100);
    Some(match kind {
        MediaKind::Image => tl::types::SendMessageUploadPhotoAction { progress }.into(),
        MediaKind::Video if round => tl::types::SendMessageUploadRoundAction { progress }.into(),
        MediaKind::Video => tl::types::SendMessageUploadVideoAction { progress }.into(),
        MediaKind::Voice | MediaKind::Audio => tl::types::SendMessageUploadAudioAction { progress }.into(),
        MediaKind::File => tl::types::SendMessageUploadDocumentAction { progress }.into(),
        MediaKind::Sticker => return None,
    })
}

/// What goes up, and where.
#[derive(Clone, Copy)]
pub struct Upload {
    pub chat: ChatRef,
    pub kind: MediaKind,
    pub round: bool,
}

/// Tells a chat that a file for it is on its way, until this is given up. It
/// only ends by itself when there is nobody to tell.
pub async fn while_uploading(shared: &Shared, link: &Link, upload: Option<Upload>, percent: impl Fn() -> i32) {
    while let Some(Upload { chat, kind, round }) = upload {
        if is_seen(shared, chat)
            && let Some(action) = upload_action(kind, round, percent())
            && let Err(e) = say(shared, link, chat, action).await
        {
            log::info!("[telegram] telling of a file on its way: {e}");
        }
        tokio::time::sleep(AGAIN).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_typing_to_channels_or_bots() {
        let now = 1_700_000_000;
        let seconds = now as i32;
        let ana = Peer { id: 5, ..Peer::default() };
        let at = |status| Peer { status: Some(status), ..ana.clone() };
        assert!(reaches(1, &ana, now));
        assert!(reaches(1, &Peer { id: -20, kind: Kind::Group, ..Peer::default() }, now));
        assert!(reaches(1, &Peer { kind: Kind::Supergroup, ..ana.clone() }, now));
        assert!(!reaches(1, &Peer { kind: Kind::Channel, ..ana.clone() }, now));
        assert!(!reaches(1, &Peer { bot: true, ..ana.clone() }, now));
        // Nor to oneself, nor to somebody who left a while ago.
        assert!(!reaches(5, &ana, now));
        assert!(reaches(1, &at(Status::Offline { since: seconds - 30 }), now));
        assert!(!reaches(1, &at(Status::Offline { since: seconds - 31 }), now));
        assert!(reaches(1, &at(Status::Online { until: seconds + 60 }), now));
        assert!(!reaches(1, &at(Status::Online { until: seconds - 31 }), now));
        // Nobody knows about these.
        assert!(reaches(1, &at(Status::Recently { hidden: true }), now));
    }

    #[test]
    fn upload_action_matches_the_kind() {
        use Action as A;
        let of = |kind, round| upload_action(kind, round, 40);
        assert!(matches!(of(MediaKind::Image, false), Some(A::SendMessageUploadPhotoAction(a)) if a.progress == 40));
        assert!(matches!(of(MediaKind::Video, false), Some(A::SendMessageUploadVideoAction(_))));
        assert!(matches!(of(MediaKind::Video, true), Some(A::SendMessageUploadRoundAction(_))));
        assert!(matches!(of(MediaKind::Voice, false), Some(A::SendMessageUploadAudioAction(_))));
        assert!(matches!(of(MediaKind::Audio, false), Some(A::SendMessageUploadAudioAction(_))));
        assert!(matches!(of(MediaKind::File, false), Some(A::SendMessageUploadDocumentAction(_))));
        assert_eq!(of(MediaKind::Sticker, false), None);
        // More than all of it is all of it.
        let over = upload_action(MediaKind::File, false, 180);
        assert!(matches!(over, Some(A::SendMessageUploadDocumentAction(a)) if a.progress == 100));
    }
}
