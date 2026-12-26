//! What the user is told of something that failed: what did not happen, and why
//! when that is known. The whole of the error goes to the log. Nothing here
//! knows of widgets.

use anyhow::Error;
use confluence_core::network::NETWORKS;

use crate::i18n::{self, tr};

/// Parts of the errors that come from having no connection, in lower case. What
/// stands around them says nothing to the user. Each is long enough to leave out
/// what says more: a proxy that does not answer, a call or a bridge that is not
/// connected.
const NO_CONNECTION: [&str; 16] = [
    "no connection",
    "connection lost",
    "the account is not connected",
    "whatsapp is not connected",
    "is offline",
    "the server does not answer",
    "telegram does not answer",
    "the network did not answer in time",
    "deadline has elapsed",
    "timed out",
    "error sending request",
    "network is unreachable",
    "no route to host",
    "connection refused",
    "connection reset",
    "dns error",
];

/// The same for the service of this program, which its client is not connected
/// to.
const NO_SERVICE: [&str; 3] =
    ["not connected to the background service", "the background service went away", "background service: "];

/// Why something failed, as far as the user can do something with it.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Reason {
    NoService,
    NoConnection,
    /// In the words of the service or of the network, in the user's language.
    Said(String),
    Unknown,
}

fn reason(error: &str) -> Reason {
    if NO_SERVICE.iter().any(|part| error.contains(part)) {
        return Reason::NoService;
    }
    // This comes before the words of the service: they say no more than that.
    let small = error.to_lowercase();
    if NO_CONNECTION.iter().any(|part| small.contains(part)) || small.split(": ").any(is_of_an_account) {
        return Reason::NoConnection;
    }
    i18n::known(error).map_or(Reason::Unknown, Reason::Said)
}

/// Whether the service says that an account is not connected, by its id.
fn is_of_an_account(small: &str) -> bool {
    let id = small.strip_prefix("account ").and_then(|rest| rest.strip_suffix(" is not connected"));
    id.is_some_and(|id| !id.is_empty() && !id.contains(' '))
}

/// A sentence as it goes on after a colon. A name keeps its capital.
fn going_on(sentence: &str) -> String {
    let sentence = sentence.trim_end_matches('.');
    let word = sentence.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
    let is_name = ["Confluence", "Beeper", "Android"].contains(&word) || NETWORKS.iter().any(|network| network.name == word);
    // So does what is written in capitals.
    if is_name || word.chars().skip(1).any(char::is_uppercase) {
        return sentence.to_string();
    }
    let mut rest = sentence.chars();
    rest.next().map(|first| first.to_lowercase().chain(rest).collect()).unwrap_or_default()
}

/// What the service or a network says as it stands alone: much of it goes on
/// after something else and begins with a small letter.
pub fn alone(text: &str) -> String {
    let mut rest = text.chars();
    rest.next().map(|first| first.to_uppercase().chain(rest).collect()).unwrap_or_default()
}

fn told(action: &str, reason: &Reason) -> String {
    match reason {
        Reason::NoService => format!("{action}: {}", going_on(tr("Confluence is not running"))),
        Reason::NoConnection => format!("{action}: {}", tr("no connection")),
        Reason::Said(why) => format!("{action}: {}", going_on(why)),
        Reason::Unknown => action.to_string(),
    }
}

/// What to tell of `error`, which kept something from being done. `action` is
/// the sentence for that, as in "Could not start the call".
pub fn explain(error: &Error, action: &'static str) -> String {
    explain_text(&format!("{error:#}"), action)
}

/// The same of an error that was only kept as its text.
pub fn explain_text(error: &str, action: &'static str) -> String {
    log::warn!("[ui] {action}: {error}");
    told(tr(action), &reason(error))
}

/// Whether one more try can end in another way: once there is a connection
/// again. Not where the service or the network said why it does not do it, and
/// what nobody knows may say just that.
pub fn may_pass(error: &Error) -> bool {
    matches!(reason(&format!("{error:#}")), Reason::NoService | Reason::NoConnection)
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;

    use super::*;

    const ACTION: &str = "Could not start the call";

    /// What is told of an error, in the language of the test.
    fn of(error: &str) -> String {
        let all = explain(&anyhow!("{error}"), ACTION);
        let rest = all.strip_prefix(tr(ACTION)).expect("it begins with what did not happen");
        rest.strip_prefix(": ").unwrap_or(rest).to_string()
    }

    #[test]
    fn no_connection_is_told_in_two_words() {
        for error in [
            "no connection",
            "No connection to the server",
            "Connection lost",
            "account telegram-1 is not connected",
            "sending: account telegram-1 is not connected",
            "The account is not connected",
            "WhatsApp is not connected",
            "WhatsApp is offline",
            "Telegram is offline",
            "the server does not answer",
            "Telegram does not answer; check the network and try again",
            "The network did not answer in time",
            // In the words of the system and of the libraries.
            "deadline has elapsed",
            "Connection timed out (os error 110)",
            "error sending request for url (https://example.org/)",
            "Network is unreachable (os error 101)",
            "No route to host (os error 113)",
            "Connection refused (os error 111)",
            "Connection reset by peer (os error 104)",
            "dns error: failed to lookup address information: Name or service not known",
            // And with what comes after them.
            "could not load older messages: the server does not answer: error sending request",
            "Telegram does not answer; check the network and try again: deadline has elapsed",
        ] {
            assert_eq!(of(error), tr("no connection"), "{error}");
            assert!(may_pass(&anyhow!("{error}")), "{error}");
        }
    }

    #[test]
    fn what_says_more_than_no_connection_is_told_as_it_is() {
        for error in ["the call is not connected yet", "The bridge is not connected", "The proxy does not answer"] {
            assert_eq!(of(error), going_on(&i18n::tr_dyn(error)), "{error}");
            assert!(!may_pass(&anyhow!("{error}")), "{error}");
        }
    }

    #[test]
    fn a_service_that_is_away_is_told_apart() {
        for error in [
            "not connected to the background service",
            "background service: Connection refused (os error 111)",
            "the background service went away",
        ] {
            assert_eq!(of(error), tr("Confluence is not running"), "{error}");
        }
    }

    #[test]
    fn what_the_service_says_is_the_reason() {
        for error in [
            "This chat does not allow that reaction",
            "Only an administrator can do that",
            "Only your own text messages can be edited",
            "The sender does not allow forwarding this",
            "You cannot send messages here",
            "This person is in too many groups and channels",
            "no such folder",
        ] {
            let said = going_on(&i18n::tr_dyn(error));
            assert_eq!(of(error), said, "{error}");
            assert!(!may_pass(&anyhow!("{error}")), "{error}");
            // Of a longer one, what is known.
            assert_eq!(of(&format!("{error}: rpc error 400: REACTION_INVALID")), said);
            assert_eq!(of(&format!("starting: {error}")), said);
        }
    }

    #[test]
    fn an_error_nobody_knows_is_only_for_the_log() {
        assert_eq!(explain(&anyhow!("rpc error 500: CALL_OCCUPY_FAILED"), ACTION), tr(ACTION));
        assert_eq!(explain(&anyhow!(""), ACTION), tr(ACTION));
        // It has nothing to do with the network.
        assert_eq!(explain(&anyhow!("the sound server does not answer"), ACTION), tr(ACTION));
        // It may be a refusal: nothing says that another try helps.
        assert!(!may_pass(&anyhow!("rpc error 500: CALL_OCCUPY_FAILED")));
    }

    #[test]
    fn a_sentence_goes_on_after_a_colon() {
        assert_eq!(going_on("The file is gone."), "the file is gone");
        assert_eq!(going_on("Telegram does not allow it"), "Telegram does not allow it");
        assert_eq!(going_on("WhatsApp: try again"), "WhatsApp: try again");
        assert_eq!(going_on("GIFs are too large"), "GIFs are too large");
        assert_eq!(going_on("Él no está"), "él no está");
        assert_eq!(going_on(""), "");
        assert_eq!([alone("él no está"), alone("The file is gone."), alone("")], ["Él no está", "The file is gone.", ""]);
    }
}
