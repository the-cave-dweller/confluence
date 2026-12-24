//! Sentences this crate hands to the user, in English. The interfaces look the
//! whole sentence up to translate it, so none has a name or a number that
//! changes in it: `TEXTS.md` beside the sources has the Spanish of each.

macro_rules! sentences {
    ($($name:ident = $text:literal;)*) => {
        $(pub const $name: &str = $text;)*
        #[cfg(test)]
        const ALL: &[&str] = &[$($name),*];
    };
}

sentences! {
    // Why something was not sent or done

    NO_CLIENT = "WhatsApp is not connected";
    OFFLINE = "WhatsApp is offline";
    UNCONFIRMED = "The network did not confirm it. It may have arrived";
    ENCRYPTION = "Could not encrypt it for every device";
    NOT_ON_WHATSAPP = "This number is not on WhatsApp";
    RATE = "The network asks to wait before sending more";
    NOT_ALLOWED = "You cannot send messages here";
    REFUSED = "The network refused it";
    NOT_MEMBER = "You are no longer in this chat";
    CHAT_GONE = "This chat no longer exists";
    REFUSED_BY_PEER = "The other side does not accept this message";
    TOO_LONG = "The text is too long";
    TOO_LARGE = "The file is too large for this network";
    UPLOAD = "The file could not be uploaded";
    FILE_MISSING = "The file is no longer on this device";
    BAD_MEDIA = "The network did not accept this file as media";
    PHONE_ONLY = "To send and receive new messages in this chat, use your primary phone.";
    LOOK_FIRST = "It could not be confirmed. Look at your chats before trying again";
    TOO_OLD = "This message is too old to do that here; use the phone";
    KIND_NOT_ALLOWED = "This kind of message is not allowed here";
    RESTRICTED = "Your account on linked devices is restricted. You can't start new chats right now.";

    PINS_FULL = "The limit of pinned chats is reached";
    CLEARED_FOR_ME = "Here a chat can only be emptied for yourself";
    NOT_LEFT = "Couldn't exit group.";
    NOTHING_TO_REPORT = "There is no received message to report yet";
    NOT_MINE = "Only your own messages can be deleted for everyone";

    // In a chat

    NEW_NUMBER = "This person has a new phone number";
    ONLY_ON_PHONE = "This message can only be viewed on your primary phone.";
    OPEN_AGAIN = "Messages can be written here from linked devices again";
    BY_ADMIN = "This message was deleted by an admin";
    LEFT = "You left the group";

    // The account

    STILL_LOADING = "WhatsApp is still loading the account; try again in a moment";
    PROXY_INVALID = "This proxy address is not valid";
    PROXY_SILENT = "The proxy does not answer";
    PROXY_REFUSED = "The proxy refused the connection";
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn every_sentence_has_its_spanish() {
        let rows = include_str!("../TEXTS.md").lines().filter_map(|line| line.split_once('\t'));
        let mut spanish: HashMap<&str, &str> = HashMap::new();
        for (english, translated) in rows {
            assert!(!translated.trim().is_empty() && !translated.contains('\t'), "{english}");
            assert!(spanish.insert(english, translated).is_none(), "twice: {english}");
        }
        for text in ALL {
            assert!(spanish.contains_key(text), "no translation: {text}");
            assert!(!text.contains(['{', '}']) && !text.contains(|c: char| c.is_ascii_digit()), "holds a value: {text}");
        }
    }
}
