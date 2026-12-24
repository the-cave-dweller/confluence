//! What went wrong, in the terms the daemon acts on: a send that failed says
//! why and when it may be tried again, anything else says how long to wait.

use std::io;
use std::time::Duration;

use anyhow::Error;
use confluence_core::backend::{Refused, RetryAfter, SendFailed};
use confluence_core::model::{Timestamp, fail};
use grammers_client::InvocationError;

use crate::link::{cause, explain, flood, flood_wait, is_network, offline, reason};
use crate::words;

/// Why the server's answer, or the lack of one, ends a send. In a group that
/// only its members can see, `private`, somebody who may not write is out of
/// it; anywhere else it is the account that Telegram limited.
///
/// `RANDOM_ID_DUPLICATE` is none of these: it says that the message is there.
pub fn send_failed(e: &InvocationError, now: Timestamp, private: bool) -> SendFailed {
    let detail = match e {
        // What the same answer means depends on what was asked for.
        InvocationError::Rpc(r) if r.is("CHAT_ADMIN_REQUIRED") => words::ONLY_ADMINS_WRITE.into(),
        e => reason(e).unwrap_or_else(|| e.to_string()),
    };
    let failed = |code| SendFailed { code, detail: Some(detail.clone()), retry_at: None };
    if unanswered(e) {
        return failed(fail::UNCONFIRMED);
    }
    let InvocationError::Rpc(r) = e else { return failed(fail::OTHER) };
    let later = |code| SendFailed { retry_at: Some(now + i64::from(r.value.unwrap_or(1)) * 1000), ..failed(code) };
    match r.name.as_str() {
        "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => later(fail::RATE),
        "SLOWMODE_WAIT" => later(fail::SLOW_MODE),
        "USER_NOT_PARTICIPANT" | "CHAT_FORBIDDEN" => failed(fail::NOT_MEMBER),
        "USER_BANNED_IN_CHANNEL" if private => failed(fail::NOT_MEMBER),
        // Trying again makes the first one worse.
        "PEER_FLOOD" | "USER_BANNED_IN_CHANNEL" | "AUTH_KEY_UNREGISTERED" | "SESSION_REVOKED" | "USER_DEACTIVATED"
        | "USER_DEACTIVATED_BAN" | "AUTH_KEY_DUPLICATED" => failed(fail::ACCOUNT),
        "CHAT_WRITE_FORBIDDEN" | "CHAT_ADMIN_REQUIRED" | "CHAT_RESTRICTED" | "CHAT_SEND_PLAIN_FORBIDDEN"
        | "CHAT_GUEST_SEND_FORBIDDEN" | "TOPIC_CLOSED" | "CHAT_FORWARDS_RESTRICTED" => failed(fail::NOT_ALLOWED),
        "CHAT_SEND_MEDIA_FORBIDDEN" | "CHAT_SEND_PHOTOS_FORBIDDEN" | "CHAT_SEND_VIDEOS_FORBIDDEN"
        | "CHAT_SEND_DOCS_FORBIDDEN" | "CHAT_SEND_AUDIOS_FORBIDDEN" | "CHAT_SEND_VOICES_FORBIDDEN"
        | "CHAT_SEND_ROUNDVIDEOS_FORBIDDEN" | "CHAT_SEND_STICKERS_FORBIDDEN" | "CHAT_SEND_GIFS_FORBIDDEN"
        | "CHAT_SEND_POLL_FORBIDDEN" | "CHAT_SEND_GAME_FORBIDDEN" | "CHAT_SEND_INLINE_FORBIDDEN"
        | "TTL_MEDIA_INVALID" => {
            failed(fail::KIND_NOT_ALLOWED)
        }
        "USER_IS_BLOCKED" | "VOICE_MESSAGES_FORBIDDEN" | "ALLOW_PAYMENT_REQUIRED" => failed(fail::REFUSED_BY_PEER),
        "YOU_BLOCKED_USER" => failed(fail::BLOCKED),
        "PREMIUM_ACCOUNT_REQUIRED" | "PRIVACY_PREMIUM_REQUIRED" => failed(fail::NEEDS_PLAN),
        "CHANNEL_PRIVATE" | "CHANNEL_INVALID" | "CHAT_ID_INVALID" | "PEER_ID_INVALID" | "INPUT_USER_DEACTIVATED" => {
            failed(fail::CHAT_GONE)
        }
        "MESSAGE_TOO_LONG" | "MEDIA_CAPTION_TOO_LONG" => failed(fail::TOO_LONG),
        name if is_part_lost(name) => failed(fail::UPLOAD),
        "PHOTO_INVALID_DIMENSIONS" | "PHOTO_SAVE_FILE_INVALID" | "PHOTO_EXT_INVALID" | "IMAGE_PROCESS_FAILED"
        | "MEDIA_INVALID" | "MEDIA_EMPTY" | "VIDEO_CONTENT_TYPE_INVALID" | "WEBPAGE_CURL_FAILED"
        | "WEBPAGE_MEDIA_EMPTY" => failed(fail::BAD_MEDIA),
        // Only once a new permit did not help either.
        name if name.starts_with("FILE_REFERENCE_") || name.starts_with("STICKER") => failed(fail::BAD_MEDIA),
        // Pauses nobody has heard of yet.
        _ if flood(e).is_some() => later(fail::RATE),
        _ => failed(fail::OTHER),
    }
}

/// Whether the server no longer has all the parts of a file.
fn is_part_lost(name: &str) -> bool {
    matches!(name, "FILE_PARTS_INVALID" | "FILE_PART_INVALID" | "FILE_PART_MISSING" | "FILE_PART_SIZE_INVALID")
}

/// Same, of a send.
pub fn lost_parts(e: &InvocationError) -> bool {
    matches!(e, InvocationError::Rpc(r) if is_part_lost(&r.name))
}

/// Whether nobody can tell what became of the request.
pub fn unanswered(e: &InvocationError) -> bool {
    is_network(e) || matches!(e, InvocationError::Rpc(r) if r.code >= 500 || r.code < 0)
}

/// Gives a failed send its reason, unless it has one. The error it came from
/// stays below.
pub fn of_send(e: Error, now: Timestamp, private: bool) -> Error {
    if e.is::<SendFailed>() {
        return e;
    }
    let failed = match cause(&e) {
        Some(cause) => send_failed(cause, now, private),
        // Something here, before anything left.
        None => {
            let missing = |c: &(dyn std::error::Error + 'static)| {
                c.downcast_ref::<io::Error>().is_some_and(|c| c.kind() == io::ErrorKind::NotFound)
            };
            let code = if e.chain().any(missing) { fail::FILE_MISSING } else { fail::OTHER };
            SendFailed { code, detail: Some(format!("{e:#}")), retry_at: None }
        }
    };
    e.context(failed)
}

/// Same, while the file was still on its way up: the message had not left, so
/// a second try cannot make it arrive twice.
pub fn of_upload(e: Error, now: Timestamp) -> Error {
    match cause(&e) {
        Some(cause) if unanswered(cause) => {
            let detail = Some(reason(cause).unwrap_or_else(|| cause.to_string()));
            e.context(SendFailed { code: fail::UPLOAD, detail, retry_at: None })
        }
        _ => of_send(e, now, false),
    }
}

/// A send that is refused here, before anything leaves.
pub fn not_sent(code: &'static str, detail: &str) -> Error {
    SendFailed { code, detail: Some(detail.into()), retry_at: None }.into()
}

/// The server took the message but did not say which one it became.
pub fn unconfirmed() -> Error {
    not_sent(fail::UNCONFIRMED, words::NOT_CONFIRMED)
}

/// The server has the message already and it is not found in the chat. A new
/// number would send it twice, so this is where it ends.
pub fn lost_sight() -> Error {
    not_sent(fail::OTHER, words::SENT_BUT_NOT_FOUND)
}

/// Whether that is what happened, which says nothing about other messages.
pub fn is_lost_sight(e: &Error) -> bool {
    let detail = e.downcast_ref::<SendFailed>().and_then(|failed| failed.detail.as_deref());
    detail == Some(words::SENT_BUT_NOT_FOUND)
}

/// A send without a connection, and when the next one is tried.
pub fn no_connection(next_attempt: Option<Timestamp>) -> Error {
    let e = offline();
    let detail = Some(e.to_string());
    e.context(SendFailed { code: fail::OFFLINE, detail, retry_at: next_attempt })
}

/// Marks a pause the server asks for as one, for the daemon to wait that long
/// before it tries again.
pub fn or_wait(e: Error) -> Error {
    match flood_wait(&e) {
        Some(seconds) => e.context(RetryAfter(Duration::from_secs(u64::from(seconds)))),
        None => e,
    }
}

/// Why anything but a send did not work, in words, marked for the daemon when
/// it is a pause or when asking again cannot help. The user reads the whole
/// chain, so each link says something that no other one does.
pub fn refused(e: InvocationError) -> Error {
    if flood(&e).is_some() {
        // The mark names the pause.
        return or_wait(e.into());
    }
    let refusal = matches!(&e, InvocationError::Rpc(r) if (400..500).contains(&r.code) && r.code != 420);
    match reason(&e) {
        Some(sentence) if refusal => Error::from(e).context(Refused(sentence)),
        None if refusal => Refused(e.to_string()).into(),
        _ => explain(e),
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Context, anyhow};

    use super::*;
    use crate::link::tests::rpc;

    const NOW: Timestamp = 1_700_000_000_000;

    fn told(e: InvocationError) -> (&'static str, Option<Timestamp>, String) {
        let failed = send_failed(&e, NOW, false);
        (failed.code, failed.retry_at, failed.detail.unwrap())
    }

    #[test]
    fn waits_say_when_a_send_may_be_tried_again() {
        let detail = |span: &str| format!("Telegram asks to wait {span} before trying again");
        assert_eq!(told(rpc(420, "FLOOD_WAIT_30")), (fail::RATE, Some(NOW + 30_000), detail("30 seconds")));
        assert_eq!(told(rpc(420, "FLOOD_PREMIUM_WAIT_60")), (fail::RATE, Some(NOW + 60_000), detail("1 minute")));
        let slow = (fail::SLOW_MODE, Some(NOW + 45_000), "this group is in slow mode, wait 45 seconds".to_string());
        assert_eq!(told(rpc(420, "SLOWMODE_WAIT_45")), slow);
    }

    #[test]
    fn a_limited_account_is_not_tried_again() {
        let (code, retry_at, detail) = told(rpc(400, "PEER_FLOOD"));
        assert_eq!((code, retry_at), (fail::ACCOUNT, None));
        assert_eq!(detail, "Telegram limited this account: for now it can only write to people who have its number");
        assert!(or_wait(explain(rpc(400, "PEER_FLOOD"))).downcast_ref::<RetryAfter>().is_none());
    }

    #[test]
    fn a_lost_answer_is_not_a_refusal() {
        assert_eq!(told(InvocationError::Dropped("x")).0, fail::UNCONFIRMED);
        assert_eq!(told(rpc(500, "RPC_CALL_FAIL")).0, fail::UNCONFIRMED);
    }

    #[test]
    fn unknown_name_is_other_with_its_sentence() {
        for name in ["SOMETHING_NEW", "MESSAGE_EMPTY", "SCHEDULE_TOO_MUCH", "SCHEDULE_DATE_TOO_LATE",
            "SCHEDULE_STATUS_PRIVATE", "ENTITY_BOUNDS_INVALID"]
        {
            let (code, at, detail) = told(rpc(400, name));
            assert_eq!((code, at), (fail::OTHER, None), "{name}");
            assert!(detail.contains(name), "{detail}");
        }
    }

    #[test]
    fn every_refusal_has_its_code() {
        let rows: [(&str, &[&str]); 11] = [
            (
                fail::ACCOUNT,
                &["PEER_FLOOD", "USER_BANNED_IN_CHANNEL", "AUTH_KEY_UNREGISTERED", "SESSION_REVOKED",
                    "USER_DEACTIVATED", "USER_DEACTIVATED_BAN", "AUTH_KEY_DUPLICATED"],
            ),
            (
                fail::NOT_ALLOWED,
                &["CHAT_WRITE_FORBIDDEN", "CHAT_ADMIN_REQUIRED", "CHAT_RESTRICTED", "CHAT_SEND_PLAIN_FORBIDDEN",
                    "CHAT_GUEST_SEND_FORBIDDEN", "TOPIC_CLOSED", "CHAT_FORWARDS_RESTRICTED"],
            ),
            (
                fail::KIND_NOT_ALLOWED,
                &["CHAT_SEND_MEDIA_FORBIDDEN", "CHAT_SEND_PHOTOS_FORBIDDEN", "CHAT_SEND_VIDEOS_FORBIDDEN",
                    "CHAT_SEND_DOCS_FORBIDDEN", "CHAT_SEND_AUDIOS_FORBIDDEN", "CHAT_SEND_VOICES_FORBIDDEN",
                    "CHAT_SEND_ROUNDVIDEOS_FORBIDDEN", "CHAT_SEND_STICKERS_FORBIDDEN", "CHAT_SEND_GIFS_FORBIDDEN",
                    "CHAT_SEND_POLL_FORBIDDEN", "CHAT_SEND_GAME_FORBIDDEN", "CHAT_SEND_INLINE_FORBIDDEN",
                    "TTL_MEDIA_INVALID"],
            ),
            (fail::REFUSED_BY_PEER, &["USER_IS_BLOCKED", "VOICE_MESSAGES_FORBIDDEN", "ALLOW_PAYMENT_REQUIRED"]),
            (fail::BLOCKED, &["YOU_BLOCKED_USER"]),
            (fail::NEEDS_PLAN, &["PREMIUM_ACCOUNT_REQUIRED", "PRIVACY_PREMIUM_REQUIRED"]),
            (fail::NOT_MEMBER, &["USER_NOT_PARTICIPANT", "CHAT_FORBIDDEN"]),
            (
                fail::CHAT_GONE,
                &["CHANNEL_PRIVATE", "CHANNEL_INVALID", "CHAT_ID_INVALID", "PEER_ID_INVALID", "INPUT_USER_DEACTIVATED"],
            ),
            (fail::TOO_LONG, &["MESSAGE_TOO_LONG", "MEDIA_CAPTION_TOO_LONG"]),
            (
                fail::UPLOAD,
                &["FILE_PARTS_INVALID", "FILE_PART_INVALID", "FILE_PART_3_MISSING", "FILE_PART_MISSING",
                    "FILE_PART_SIZE_INVALID"],
            ),
            (
                fail::BAD_MEDIA,
                &["PHOTO_INVALID_DIMENSIONS", "PHOTO_SAVE_FILE_INVALID", "PHOTO_EXT_INVALID", "IMAGE_PROCESS_FAILED",
                    "MEDIA_INVALID", "MEDIA_EMPTY", "VIDEO_CONTENT_TYPE_INVALID", "WEBPAGE_CURL_FAILED",
                    "WEBPAGE_MEDIA_EMPTY", "STICKER_INVALID", "STICKERSET_INVALID", "FILE_REFERENCE_EXPIRED"],
            ),
        ];
        for (code, names) in rows {
            for name in names {
                assert_eq!((told(rpc(400, name)).0, *name), (code, *name));
            }
        }
        // Out of a group that nobody finds from outside.
        assert_eq!(send_failed(&rpc(400, "USER_BANNED_IN_CHANNEL"), NOW, true).code, fail::NOT_MEMBER);
        for lost in [InvocationError::Dropped("x"), InvocationError::Io(io::Error::other("x")), rpc(500, "INTERNAL"),
            rpc(503, "TIMEOUT"), rpc(-503, "TIMEOUT")]
        {
            assert_eq!(told(lost).0, fail::UNCONFIRMED);
        }
        assert!(lost_parts(&rpc(400, "FILE_PART_3_MISSING")) && !lost_parts(&rpc(400, "MEDIA_INVALID")));
    }

    #[test]
    fn a_refusal_says_what_was_refused() {
        let detail = |name| told(rpc(403, name)).2;
        assert_eq!(detail("CHAT_SEND_VOICES_FORBIDDEN"), "This chat does not allow voice messages");
        assert_eq!(detail("CHAT_SEND_INLINE_FORBIDDEN"), "This chat does not allow results of bots");
        assert_eq!(detail("VOICE_MESSAGES_FORBIDDEN"), "This person does not accept voice messages");
        assert_eq!(detail("TOPIC_CLOSED"), "This topic is closed");
        assert_eq!(detail("CHAT_ADMIN_REQUIRED"), "Only administrators can write in this chat");
        // Of anything else it is about something else.
        assert_eq!(refused(rpc(400, "CHAT_ADMIN_REQUIRED")).to_string(), "Only an administrator can do that");
    }

    #[test]
    fn what_cannot_help_is_not_asked_again() {
        let e = refused(rpc(400, "MESSAGE_ID_INVALID"));
        assert!(e.downcast_ref::<Refused>().is_some_and(|r| r.0.contains("MESSAGE_ID_INVALID")));
        let e = refused(rpc(420, "FLOOD_WAIT_300"));
        assert_eq!(e.downcast_ref::<RetryAfter>(), Some(&RetryAfter(Duration::from_secs(300))));
        assert_eq!((e.to_string().as_str(), flood_wait(&e)), ("The network asks to wait 5 minutes", Some(300)));
        assert!(e.downcast_ref::<Refused>().is_none());
        // Nobody refused anything.
        for e in [refused(InvocationError::Dropped("x")), refused(rpc(500, "INTERNAL"))] {
            assert!(e.downcast_ref::<Refused>().is_none() && e.downcast_ref::<RetryAfter>().is_none());
            assert!(cause(&e).is_some());
        }
    }

    #[test]
    fn a_reason_is_told_once() {
        // As the daemon passes it on.
        let told = |e| format!("{:#}", refused(e));
        for (e, sentence) in [
            (rpc(400, "REACTION_INVALID"), words::NOT_THIS_REACTION),
            (rpc(400, "CHAT_ADMIN_REQUIRED"), words::ONLY_ADMINS_DO),
            (rpc(400, "MESSAGE_ID_INVALID"), "MESSAGE_ID_INVALID"),
            (rpc(500, "INTERNAL"), "INTERNAL"),
            (rpc(420, "FLOOD_WAIT_300"), "asks to wait"),
            (rpc(420, "SLOWMODE_WAIT_5"), "this group is in slow mode, wait 5 seconds"),
            (InvocationError::Dropped("x"), words::NO_CONNECTION),
        ] {
            let told = told(e);
            assert_eq!((told.matches(sentence).count(), told.matches("request error").count()), (1, 1), "{told}");
        }
    }

    #[test]
    fn every_failed_send_has_a_reason_and_keeps_its_cause() {
        let code = |e: &Error| e.downcast_ref::<SendFailed>().unwrap().code;
        let e = of_send(rpc(420, "FLOOD_WAIT_30").into(), NOW, false);
        assert_eq!((code(&e), flood_wait(&e)), (fail::RATE, Some(30)));
        // What has a reason keeps it.
        assert_eq!(code(&of_send(unconfirmed(), NOW, false)), fail::UNCONFIRMED);
        let e = of_send(anyhow!("the file is empty"), NOW, false);
        let failed = e.downcast_ref::<SendFailed>().unwrap();
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::OTHER, Some("the file is empty")));
        let lost = Err::<(), _>(io::Error::from(io::ErrorKind::NotFound)).context("/photo.jpg").unwrap_err();
        assert_eq!(code(&of_upload(lost, NOW)), fail::FILE_MISSING);

        // Uploads wrap the server's error.
        let upload = |e| Err::<(), _>(io::Error::other(e)).context("uploading the file").unwrap_err();
        assert_eq!(code(&of_upload(upload(InvocationError::Dropped("x")), NOW)), fail::UPLOAD);
        let e = of_upload(upload(rpc(420, "FLOOD_WAIT_300")), NOW);
        assert_eq!(e.downcast_ref::<SendFailed>().unwrap().retry_at, Some(NOW + 300_000));
    }

    #[test]
    fn a_pause_is_marked_for_whoever_tries_again() {
        let e = or_wait(explain(rpc(420, "FLOOD_WAIT_30")));
        assert_eq!(e.downcast_ref::<RetryAfter>(), Some(&RetryAfter(Duration::from_secs(30))));
        assert_eq!(flood_wait(&e), Some(30));
        assert!(or_wait(explain(InvocationError::Dropped("x"))).downcast_ref::<RetryAfter>().is_none());
    }
}
