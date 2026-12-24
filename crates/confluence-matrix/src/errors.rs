//! What went wrong, in the terms the daemon acts on.

use std::time::{Duration, SystemTime};

use anyhow::anyhow;
use matrix_sdk::HttpError;
use matrix_sdk::event_cache::EventCacheError;
use matrix_sdk::media::MediaError;
use matrix_sdk::room::edit::EditError;
use matrix_sdk::room::reply::ReplyError;
use matrix_sdk::ruma::api::error::{ErrorBody, ErrorKind, RetryAfter as Wait};
use confluence_core::backend::{Refused, RetryAfter, SendFailed};
use confluence_core::model::{Timestamp, fail};

use crate::say;

/// Wait when the server asks for one without saying how long.
pub const UNTOLD_WAIT: Duration = Duration::from_secs(30);
/// The longest wait that is believed. A number without sense may not even fit
/// in a time.
pub const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// The error of a request, telling a refusal that no repetition changes and a
/// wait the server asks for from everything else. What the server says in its
/// own words is not for the user.
pub fn refused(error: matrix_sdk::Error) -> anyhow::Error {
    typed(&error).unwrap_or_else(|| anyhow!(error))
}

/// The error in the terms the daemon acts on, when it has one of them.
pub fn typed(error: &matrix_sdk::Error) -> Option<anyhow::Error> {
    match error.client_api_error_kind()? {
        ErrorKind::Forbidden => Some(Refused(say::REFUSED.into()).into()),
        ErrorKind::LimitExceeded(limit) => Some(RetryAfter(wait(limit.retry_after, SystemTime::now())).into()),
        _ => None,
    }
}

/// Whether the server does not have the address of a request, as it answers or
/// as its version tells.
pub fn unrecognized(error: &matrix_sdk::Error) -> bool {
    let unknown = matches!(error, matrix_sdk::Error::Http(e) if matches!(**e, HttpError::IntoHttp(_)));
    unknown || matches!(error.client_api_error_kind(), Some(ErrorKind::Unrecognized))
}

/// Whether what a request is about is not there, or not for this account.
pub fn absent(error: &matrix_sdk::Error) -> bool {
    error.as_client_api_error().is_some_and(|answer| matches!(answer.status_code.as_u16(), 403 | 404))
}

/// The same for an edit, whose original may have to be fetched first.
pub fn edit_refused(error: EditError) -> anyhow::Error {
    match error {
        EditError::Fetch(error) => refused(*error),
        EditError::NotAuthor => Refused(say::NOT_OWN.into()).into(),
        EditError::StateEvent | EditError::IncompatibleEditType { .. } => Refused(say::NOT_TEXT.into()).into(),
        error => anyhow!(error),
    }
}

/// The same for a page of older messages.
pub fn page_refused(error: EventCacheError) -> anyhow::Error {
    let EventCacheError::PaginationError(cause) = &error else { return anyhow!(error) };
    match typed(cause) {
        Some(typed) => typed,
        None => anyhow!(error),
    }
}

/// A send that ends here: this kind of thing cannot go, or not to this chat.
pub fn not_sent(code: &'static str, detail: Option<String>) -> anyhow::Error {
    SendFailed { code, detail, retry_at: None }.into()
}

/// Why a message did not leave. `uploading` says that its file had not reached
/// the server whole, so that no message can have gone out.
pub fn send_failed(error: &matrix_sdk::Error, uploading: bool) -> SendFailed {
    use matrix_sdk::Error;

    let failed = |code, detail| SendFailed { code, detail, retry_at: None };
    let unanswered = failed(if uploading { fail::UPLOAD } else { fail::UNCONFIRMED }, None);
    if let Some(answer) = error.as_client_api_error() {
        let said = match &answer.body {
            ErrorBody::Standard(body) => Some(body.message.clone()).filter(|text| !text.is_empty()),
            _ => None,
        };
        return match (answer.error_kind(), answer.status_code.as_u16()) {
            (Some(ErrorKind::LimitExceeded(limit)), _) => rate(limit.retry_after),
            (Some(ErrorKind::Forbidden), _) => failed(fail::NOT_ALLOWED, said),
            (Some(ErrorKind::TooLarge), _) => failed(fail::TOO_LARGE, None),
            (Some(ErrorKind::UnknownToken(_) | ErrorKind::UserDeactivated), _) => failed(fail::ACCOUNT, None),
            (Some(ErrorKind::NotFound), _) => failed(fail::CHAT_GONE, None),
            // What stands before the server answers without its words.
            (_, 413) => failed(fail::TOO_LARGE, None),
            (_, 429) => rate(None),
            (_, 408 | 500..) => unanswered,
            _ => failed(fail::OTHER, said.or_else(|| Some(error.to_string()))),
        };
    }
    match error {
        Error::WrongRoomState(_) => failed(fail::NOT_MEMBER, None),
        Error::OlmError(_) | Error::MegolmError(_) | Error::CryptoStoreError(_) | Error::NoOlmMachine => {
            failed(fail::ENCRYPTION, None)
        }
        Error::Http(http) => match http.as_ref() {
            HttpError::Reqwest(e) if e.is_connect() => failed(fail::OFFLINE, None),
            _ => unanswered,
        },
        Error::Timeout => unanswered,
        Error::Media(MediaError::MediaTooLargeToUpload { max, .. }) => failed(fail::TOO_LARGE, Some(max.to_string())),
        Error::ReplyError(error) => reply_failed(error),
        _ => failed(fail::OTHER, Some(error.to_string())),
    }
}

/// Why a message did not leave when the one it answers could not be read.
pub fn reply_failed(error: &ReplyError) -> SendFailed {
    match error {
        ReplyError::Fetch(error) if !matches!(error.client_api_error_kind(), Some(ErrorKind::NotFound)) => {
            send_failed(error, false)
        }
        _ => SendFailed { code: fail::OTHER, detail: Some(say::NO_REPLY_TARGET.into()), retry_at: None },
    }
}

fn rate(asked: Option<Wait>) -> SendFailed {
    let now = SystemTime::now();
    let at = now + wait(asked, now);
    let at = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |at| at.as_millis() as Timestamp);
    SendFailed { code: fail::RATE, detail: None, retry_at: Some(at) }
}

fn wait(asked: Option<Wait>, now: SystemTime) -> Duration {
    let wait = match asked {
        Some(Wait::Delay(wait)) => wait,
        // The clocks may differ.
        Some(Wait::DateTime(until)) => until.duration_since(now).unwrap_or_default(),
        None => UNTOLD_WAIT,
    };
    wait.min(LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use matrix_sdk::Error;
    use matrix_sdk::encryption::OlmError;
    use matrix_sdk::reqwest::StatusCode;
    use matrix_sdk::ruma::UInt;
    use matrix_sdk::ruma::api::client::uiaa::UiaaResponse;
    use matrix_sdk::ruma::api::error::{
        Error as ApiError, FromHttpResponseError, LimitExceededErrorData, StandardErrorBody, UnknownTokenErrorData,
    };

    use super::*;
    use crate::sync::now;

    fn answer(status: StatusCode, body: ErrorBody) -> Error {
        let answer = UiaaResponse::MatrixError(ApiError::new(status, body));
        HttpError::Api(Box::new(FromHttpResponseError::Server(answer))).into()
    }

    fn says(kind: ErrorKind) -> Error {
        let body = StandardErrorBody::new(kind, "in its words".into());
        answer(StatusCode::BAD_REQUEST, ErrorBody::Standard(body))
    }

    /// The answer of something that does not speak Matrix.
    fn plain(status: StatusCode) -> Error {
        answer(status, ErrorBody::Json("no".into()))
    }

    fn code(error: &Error) -> &'static str {
        send_failed(error, false).code
    }

    #[test]
    fn a_limit_says_when_to_try_again() {
        let limited = |wait| {
            let mut limit = LimitExceededErrorData::new();
            limit.retry_after = wait;
            says(ErrorKind::LimitExceeded(limit))
        };
        let asked = Duration::from_secs(60);
        for wait in [Wait::Delay(asked), Wait::DateTime(SystemTime::now() + asked)] {
            let before = now();
            let failed = send_failed(&limited(Some(wait)), false);
            assert_eq!(failed.code, fail::RATE);
            assert!((before + 59_000..=now() + 60_000).contains(&failed.retry_at.unwrap()), "{failed:?}");
        }
        assert!(send_failed(&limited(None), true).retry_at.is_some_and(|at| at > now()));
        assert_eq!(code(&plain(StatusCode::TOO_MANY_REQUESTS)), fail::RATE);
    }

    #[test]
    fn a_wait_without_sense_is_cut_short() {
        for wait in [Duration::MAX, Duration::from_millis(u64::MAX)] {
            let limited = || {
                let mut limit = LimitExceededErrorData::new();
                limit.retry_after = Some(Wait::Delay(wait));
                says(ErrorKind::LimitExceeded(limit))
            };
            let at = send_failed(&limited(), false).retry_at.unwrap();
            assert!(at <= now() + LONGEST_WAIT.as_millis() as Timestamp, "{at}");
            assert_eq!(refused(limited()).downcast_ref::<RetryAfter>().map(|wait| wait.0), Some(LONGEST_WAIT));
        }
    }

    #[test]
    fn a_refusal_carries_the_words_of_the_server() {
        let failed = send_failed(&says(ErrorKind::Forbidden), false);
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::NOT_ALLOWED, Some("in its words")));
    }

    #[test]
    fn a_file_the_server_does_not_take_is_too_large() {
        assert_eq!(code(&says(ErrorKind::TooLarge)), fail::TOO_LARGE);
        assert_eq!(code(&plain(StatusCode::PAYLOAD_TOO_LARGE)), fail::TOO_LARGE);
        let sizes = MediaError::MediaTooLargeToUpload { max: UInt::from(10u32), current: UInt::from(20u32) };
        let failed = send_failed(&sizes.into(), true);
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::TOO_LARGE, Some("10")));
    }

    #[test]
    fn an_ended_session_is_about_the_account() {
        assert_eq!(code(&says(ErrorKind::UnknownToken(UnknownTokenErrorData::new()))), fail::ACCOUNT);
        assert_eq!(code(&says(ErrorKind::UserDeactivated)), fail::ACCOUNT);
    }

    #[test]
    fn a_room_the_server_does_not_know_is_gone() {
        assert_eq!(code(&says(ErrorKind::NotFound)), fail::CHAT_GONE);
    }

    #[test]
    fn missing_keys_are_about_encryption() {
        assert_eq!(code(&Error::NoOlmMachine), fail::ENCRYPTION);
        assert_eq!(code(&OlmError::MissingSession.into()), fail::ENCRYPTION);
    }

    #[tokio::test]
    async fn a_server_out_of_reach_is_offline() {
        // A port that nothing listens on: the one of a listener just closed.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let refused = matrix_sdk::reqwest::get(format!("http://127.0.0.1:{port}/")).await.unwrap_err();
        assert_eq!(code(&HttpError::Reqwest(refused).into()), fail::OFFLINE);
    }

    #[test]
    fn without_an_answer_nothing_is_certain() {
        for error in [Error::Timeout, plain(StatusCode::BAD_GATEWAY), plain(StatusCode::REQUEST_TIMEOUT)] {
            assert_eq!(send_failed(&error, false).code, fail::UNCONFIRMED);
            assert_eq!(send_failed(&error, true).code, fail::UPLOAD);
        }
    }

    #[test]
    fn anything_else_says_what_it_was() {
        let failed = send_failed(&Error::InsufficientData, false);
        assert_eq!((failed.code, failed.detail), (fail::OTHER, Some(Error::InsufficientData.to_string())));
        // An answer that is a no, whatever its reason, was not a lost one.
        let failed = send_failed(&says(ErrorKind::BadJson), true);
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::OTHER, Some("in its words")));
    }

    #[test]
    fn a_reply_needs_the_message_it_answers() {
        let fetch = |error| ReplyError::Fetch(Box::new(error));
        let failed = reply_failed(&fetch(says(ErrorKind::NotFound)));
        assert_eq!((failed.code, failed.detail.as_deref()), (fail::OTHER, Some(say::NO_REPLY_TARGET)));
        assert_eq!(code(&Error::from(fetch(Error::Timeout))), fail::UNCONFIRMED);
        assert_eq!(reply_failed(&ReplyError::StateEvent).code, fail::OTHER);
    }

    #[test]
    fn waits_are_told_apart() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let second = Duration::from_secs(1);
        assert_eq!(wait(Some(Wait::Delay(second)), now), second);
        assert_eq!(wait(Some(Wait::DateTime(now + second)), now), second);
        assert_eq!(wait(Some(Wait::DateTime(now - second)), now), Duration::ZERO);
        assert_eq!(wait(None, now), UNTOLD_WAIT);
    }
}
