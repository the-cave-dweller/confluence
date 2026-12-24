//! Sentences this crate hands to the user, in English. The interfaces look the
//! whole sentence up to translate it, so none has a name, an address or a
//! number in it: `TEXTS.md` beside the sources has the Spanish of each.

macro_rules! sentences {
    ($($name:ident = $text:literal;)*) => {
        $(pub const $name: &str = $text;)*
        #[cfg(test)]
        const ALL: &[&str] = &[$($name),*];
    };
}

sentences! {
    // Signing in

    SIGNING_IN = "Signing in…";
    LOOKING_FOR_SERVER = "Looking for the server…";
    ENTER_SERVER = "enter the homeserver, or a full user id such as @name:example.org";
    NO_SERVER = "could not find a Matrix server with that address";
    SERVER_SILENT = "the server does not answer";
    NO_PASSWORD_LOGIN = "this server has no password login; sign in with the browser";
    NO_BROWSER_LOGIN = "this server has no browser login; use a user name and password";
    WRONG_PASSWORD = "the server rejected the user name or password";
    DEACTIVATED = "this account has been deactivated";
    TOO_MANY_ATTEMPTS = "too many attempts; wait a few minutes";
    CANCELLED = "cancelled";
    NOT_SIGNED_IN = "could not sign in";
    NOT_MATRIX = "not a Matrix login";
    NO_NETWORKS = "connecting a network is not supported here";

    // The session

    NOT_CLEARED = "could not clear the previous session";
    NO_DIRECTORY = "could not create the account's directory";
    NOT_SET_UP = "could not set up the session";
    NO_SESSION = "the server did not return a session";
    NOT_STORED = "the account has no stored session";
    DAMAGED = "the stored session is damaged";
    DATA_CLOSED = "could not open the account's data";
    INDEX_CLOSED = "could not open the account's message index";
    NOT_RESTORED = "could not restore the session";

    // Beeper

    CONTACTING_BEEPER = "Contacting Beeper…";
    ENTER_EMAIL = "enter the e-mail address of the Beeper account";
    ENTER_CODE = "Enter the code Beeper sent to your e-mail";
    CODE_NOT_VALID = "That code is not valid. Enter the code Beeper sent to your e-mail";
    CHECKING_CODE = "Checking the code…";
    WRONG_CODE = "wrong code";
    NO_BEEPER = "could not reach Beeper";
    BEEPER_UNREADABLE = "could not read Beeper's answer";
    NO_LOGIN_REQUEST = "Beeper did not return a login request";
    NO_LOGIN_TOKEN = "Beeper did not return a login token";

    // Everything else

    REFUSED = "The network refused it";
    NOT_MARKED_READ = "could not mark the chat as read";
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn every_sentence_has_a_translation() {
        let lines = include_str!("../TEXTS.md").lines().map(|line| line.split_once('\t').expect(line));
        let mut spanish: HashMap<&str, &str> = HashMap::new();
        for (english, translated) in lines {
            assert!(!translated.trim().is_empty() && !translated.contains('\t'), "{english}");
            assert!(spanish.insert(english, translated).is_none(), "twice: {english}");
        }
        for text in ALL {
            assert!(spanish.contains_key(text), "no translation: {text}");
            assert!(!text.contains('{'), "holds a value: {text}");
        }
    }
}
