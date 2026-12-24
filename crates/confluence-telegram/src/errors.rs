//! What went wrong, in the terms the daemon acts on: a send that failed says
//! why and when it may be tried again, anything else says how long to wait.

use std::io;
use std::time::Duration;

use anyhow::Error;
use confluence_core::backend::{RetryAfter, SendFailed};
use confluence_core::model::{Timestamp, fail};
use grammers_client::InvocationError;

use crate::link::{cause, flood, flood_wait, is_network, offline, reason};

/// Why the server's answer, or the lack of one, ends a send.
pub fn send_failed(e: &InvocationError, now: Timestamp) -> SendFailed {
    let after = |seconds: u32| Some(now + i64::from(seconds) * 1000);
    let (code, retry_at) = match e {
        InvocationError::Rpc(r) if r.is("SLOWMODE_WAIT") => (fail::SLOW_MODE, after(r.value.unwrap_or(1))),
        // Trying again makes this one worse.
        InvocationError::Rpc(r) if r.is("PEER_FLOOD") => (fail::ACCOUNT, None),
        e if unanswered(e) => (fail::UNCONFIRMED, None),
        e => match flood(e) {
            Some(seconds) => (fail::RATE, after(seconds)),
            None => (fail::OTHER, None),
        },
    };
    SendFailed { code, detail: Some(reason(e).unwrap_or_else(|| e.to_string())), retry_at }
}

/// Whether nobody can tell what became of the request.
fn unanswered(e: &InvocationError) -> bool {
    is_network(e) || matches!(e, InvocationError::Rpc(r) if r.code >= 500 || r.code < 0)
}

/// Gives a failed send its reason, unless it has one. The error it came from
/// stays below.
pub fn of_send(e: Error, now: Timestamp) -> Error {
    if e.is::<SendFailed>() {
        return e;
    }
    let failed = match cause(&e) {
        Some(cause) => send_failed(cause, now),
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
        _ => of_send(e, now),
    }
}

/// The server took the message but did not say which one it became.
pub fn unconfirmed() -> Error {
    let detail = Some("Telegram did not confirm the message".into());
    SendFailed { code: fail::UNCONFIRMED, detail, retry_at: None }.into()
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

#[cfg(test)]
mod tests {
    use anyhow::{Context, anyhow};

    use super::*;
    use crate::link::explain;
    use crate::link::tests::rpc;

    const NOW: Timestamp = 1_700_000_000_000;

    fn told(e: InvocationError) -> (&'static str, Option<Timestamp>, String) {
        let failed = send_failed(&e, NOW);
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
        assert_eq!(detail, "Telegram limited this account for writing to too many strangers");
        assert!(or_wait(explain(rpc(400, "PEER_FLOOD"))).downcast_ref::<RetryAfter>().is_none());
    }

    #[test]
    fn a_lost_answer_is_not_a_refusal() {
        assert_eq!(told(InvocationError::Dropped("x")).0, fail::UNCONFIRMED);
        assert_eq!(told(rpc(500, "RPC_CALL_FAIL")).0, fail::UNCONFIRMED);
        let (code, _, detail) = told(rpc(400, "SOMETHING_NEW"));
        assert_eq!(code, fail::OTHER);
        assert!(detail.contains("SOMETHING_NEW"), "{detail}");
    }

    #[test]
    fn every_failed_send_has_a_reason_and_keeps_its_cause() {
        let code = |e: &Error| e.downcast_ref::<SendFailed>().unwrap().code;
        let e = of_send(rpc(420, "FLOOD_WAIT_30").into(), NOW);
        assert_eq!((code(&e), flood_wait(&e)), (fail::RATE, Some(30)));
        // What has a reason keeps it.
        assert_eq!(code(&of_send(unconfirmed(), NOW)), fail::UNCONFIRMED);
        let e = of_send(anyhow!("the file is empty"), NOW);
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
