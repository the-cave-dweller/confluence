//! What went wrong, in the terms the daemon acts on.

use std::time::{Duration, SystemTime};

use anyhow::anyhow;
use matrix_sdk::ruma::api::error::{ErrorKind, RetryAfter as Wait};
use confluence_core::backend::{Refused, RetryAfter};

use crate::say;

/// Wait when the server asks for one without saying how long.
const UNTOLD_WAIT: Duration = Duration::from_secs(30);

/// The error of a request, telling a refusal that no repetition changes and a
/// wait the server asks for from everything else. What the server says in its
/// own words is not for the user.
pub fn refused(error: matrix_sdk::Error) -> anyhow::Error {
    match error.client_api_error_kind() {
        Some(ErrorKind::Forbidden) => Refused(say::REFUSED.into()).into(),
        Some(ErrorKind::LimitExceeded(limit)) => RetryAfter(wait(limit.retry_after, SystemTime::now())).into(),
        _ => anyhow!(error),
    }
}

fn wait(asked: Option<Wait>, now: SystemTime) -> Duration {
    match asked {
        Some(Wait::Delay(wait)) => wait,
        // The clocks may differ.
        Some(Wait::DateTime(until)) => until.duration_since(now).unwrap_or_default(),
        None => UNTOLD_WAIT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
